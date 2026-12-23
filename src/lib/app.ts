import { get, writable } from "svelte/store";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Language = "en" | "ru";
export type Theme = "dark" | "light";
export type Section = "home" | "record" | "models" | "notifications" | "api";

export interface AppConfig {
  config_version: number;
  ui_language: Language;
  theme: Theme;
  hotkey: string;
  recording_mode: "toggle" | "push_to_talk";
  language: string;
  stt_model: string;
  enhance_model: string;
  enhance_enabled: boolean;
  vad_auto_stop: boolean;
  vad_silence_threshold_sec: number;
  vad_trim_silence: boolean;
  max_recording_duration_sec: number;
  min_recording_duration_ms: number;
  show_notifications: boolean;
  api_base_url: string;
  connect_timeout_sec: number;
  read_timeout_stt_sec: number;
  read_timeout_enhance_sec: number;
  retry_count: number;
  log_level: string;
  debug_save_audio: boolean;
}

export type StoredKey =
  | { state: "missing" | "checking" | "accepted" | "rejected" }
  | { state: "unverified"; message: string };
export type Issue = {
  title: string;
  detail: string;
  action: "billing" | "limits" | "keys" | "project" | null;
};
export type Feedback = { key: StoredKey; issue: Issue | null; rejected?: boolean };
export interface Session {
  id: number;
  stage: "idle" | "recording" | "transcribing" | "editing" | "error";
  elapsed_ms: number;
  level: number;
  can_cancel: boolean;
}

// The workspace mounts after the first real configuration is available.
// No frontend defaults for service endpoints or model names.
export const config = writable<AppConfig>({
  config_version: 1, ui_language: "en", theme: "dark",
  hotkey: "", recording_mode: "toggle", language: "auto",
  stt_model: "", enhance_model: "", enhance_enabled: true,
  vad_auto_stop: true, vad_silence_threshold_sec: 10, vad_trim_silence: true,
  max_recording_duration_sec: 60, min_recording_duration_ms: 300, show_notifications: true,
  api_base_url: "", connect_timeout_sec: 5, read_timeout_stt_sec: 30,
  read_timeout_enhance_sec: 30, retry_count: 3, log_level: "info", debug_save_audio: false,
});
export const ready = writable(false);
export const loadError = writable(false);
export const section = writable<Section>("home");
export const shortcutOpen = writable(false);
export const feedback = writable<Feedback>({ key: { state: "checking" }, issue: null });
export const session = writable<Session>({
  id: 0, stage: "idle", elapsed_ms: 0, level: 0, can_cancel: false,
});

let configRevision = 0;
let feedbackRevision = 0;
let sessionRevision = 0;
let pending: Promise<void> = Promise.resolve();

function applyConfig(next: AppConfig) {
  ++configRevision;
  document.documentElement.lang = next.ui_language;
  document.documentElement.dataset.theme = next.theme;
  config.set(next);
  ready.set(true);
  loadError.set(false);
}

export async function loadConfig() {
  const request = ++configRevision;
  try {
    const current = await invoke<AppConfig>("get_config");
    if (request === configRevision) applyConfig(current);
  } catch {
    if (request === configRevision && !get(ready)) loadError.set(true);
  }
}

export async function refreshFeedback() {
  const request = ++feedbackRevision;
  try {
    const current = await invoke<Feedback>("get_feedback");
    if (request === feedbackRevision) feedback.set(current);
  } catch {
    if (request === feedbackRevision) feedback.set({
      key: {state: "unverified", message: "Could not read the key status"}, issue: null,
    });
  }
}

// Serialise writes from quick actions and the preferences form. A second
// change starts from the last successful save even if the first one failed.
function persist(operation: () => Promise<AppConfig>) {
  const task = pending.then(async () => {
    if (!get(ready)) throw new Error("Settings are unavailable");
    applyConfig(await operation());
  });
  pending = task.catch(() => {});
  return task;
}

export function saveConfig(patch: Partial<AppConfig>, autostart?: boolean): Promise<void> {
  return persist(() => {
    const applied = get(config);
    const updatedConfig = { ...applied, ...patch, ui_language: applied.ui_language, theme: applied.theme };
    const args = autostart === undefined ? { updatedConfig } : { updatedConfig, autostart };
    return invoke<AppConfig>("save_config", args);
  });
}

export function resetConfig(): Promise<void> {
  return persist(() => invoke<AppConfig>("reset_config"));
}

export function setAppearance(language: Language, theme: Theme): Promise<void> {
  return persist(() => invoke<AppConfig>("set_appearance", { language, theme }));
}

async function refreshSession() {
  const request = ++sessionRevision;
  const snapshot = await invoke<Session>("get_session");
  if (request === sessionRevision) session.set(snapshot);
}

export async function control(action: "start" | "stop" | "cancel") {
  const expected = get(session);
  const updated = await invoke<Session>("control_session", { action, sessionId: expected.id });
  if (updated && updated.id >= get(session).id) {
    ++sessionRevision;
    session.set(updated);
  }
}

function navigate(value: string | null) {
  if (value === "home" || value === "record" || value === "models" ||
      value === "notifications" || value === "api") {
    shortcutOpen.set(false);
    section.set(value);
  }
}

export function formatTime(elapsed_ms: number): string {
  const seconds = Math.max(0, Math.floor(elapsed_ms / 1000));
  return [Math.floor(seconds / 60), seconds % 60].map(n => String(n).padStart(2, "0")).join(":");
}

export function speechLanguage(code: string, lang: Language): string {
  if (!code || code === "auto") return lang === "ru" ? "Авто" : "Auto-detect";
  if (code === "ru") return lang === "ru" ? "Русский" : "Russian";
  if (code === "en") return lang === "ru" ? "Английский" : "English";
  try {
    const name = new Intl.DisplayNames([lang], { type: "language", fallback: "none" }).of(code);
    if (name) return name[0].toLocaleUpperCase(lang) + name.slice(1);
  } catch { /* Custom language codes do not have to be recognised by Intl. */ }
  return code;
}

// Only the workspace observes key state and recording levels. A small,
// non-sensitive snapshot refreshes the waveform while the page is visible.
export function connectPage(workspace: boolean) {
  let disposed = false;
  let timer: ReturnType<typeof setTimeout>;
  const listeners: Promise<() => void>[] = [];
  function subscribe<T>(name: string, handler: (data: T) => void) {
    listeners.push(listen<T>(name, ({payload}) => {
      if (!disposed) handler(payload);
    }).catch(() => () => {}));
  }
  let polling = false;
  let again = false;
  async function poll() {
    clearTimeout(timer);
    if (disposed || document.hidden) return;
    if (polling) { again = true; return; }
    polling = true;
    try {
      await refreshSession();
      if (get(feedback).key.state === "checking" && get(session).stage === "idle") {
        await refreshFeedback();
      }
    } catch { /* Re-read on the next tick if a transition notification was missed. */ }
    polling = false;
    const delay = get(session).stage === "recording" ? 65 : 1500;
    if (!disposed) timer = setTimeout(poll, again ? 0 : delay);
    again = false;
  }
  function focus() {
    if (document.hidden) return;
    void loadConfig();
    if (workspace) { void refreshFeedback(); void poll(); }
  }

  if (workspace) {
    const query = new URLSearchParams(location.search);
    navigate(query.has("onboarding") ? "api" : query.get("section"));
    subscribe<string>("navigate", navigate);
    subscribe("session-changed", poll);
    subscribe("feedback-changed", refreshFeedback);
  }
  subscribe("config-changed", () => {
    void loadConfig();
    if (workspace) void refreshFeedback();
  });
  window.addEventListener("focus", focus);
  document.addEventListener("visibilitychange", focus);
  void Promise.all(listeners).then(() => {
    if (disposed) return;
    void loadConfig();
    if (workspace) { void refreshFeedback(); void poll(); }
  });
  return () => {
    disposed = true;
    clearTimeout(timer);
    for (const subscription of listeners) void subscription.then(remove => remove());
    window.removeEventListener("focus", focus);
    document.removeEventListener("visibilitychange", focus);
  };
}

export function errorText(error: unknown, language: Language = get(config).ui_language): string {
  const text = (error instanceof Error ? error.message : String(error)).trim().replace(/\.+$/, "");
  const ru = language === "ru";
  const code = text.match(/HTTP \d{3}/)?.[0];
  const http = code ? " (" + code + ")" : "";
  const messages: [RegExp, string, string][] = [
    [/^Could not change Windows startup/, "Не удалось изменить автозагрузку", "Could not change Windows startup"],
    [/^Windows startup shortcut is occupied/, "Имя ярлыка в автозагрузке занято", "Startup shortcut name already in use"],
    [/^Could not restore Windows startup$/, "Не удалось восстановить автозагрузку", "Could not restore Windows startup"],
    [/could not register|already in use/i, "Сочетание занято или недоступно", "Shortcut unavailable or already in use"],
    [/release the current/i, "Отпустите прежнее сочетание", "Release the current shortcut"],
    [/during dictation/i, "Дождитесь завершения диктовки", "Wait for dictation to finish"],
    [/release.*hotkey|still reserved/i, "Не удалось освободить сочетание", "Could not release the shortcut"],
    [/ctrl\+v/i, "Ctrl+V используется для вставки", "Ctrl+V is reserved for paste"],
    [/numpad equal/i, "Numpad Equal недоступна в Windows", "Numpad Equal is unavailable on Windows"],
    [/invalid hotkey/i, "Выберите другое сочетание", "Choose another shortcut"],
    [/max_recording_duration/i, "Длительность от 10 до 120 секунд", "Choose 10 to 120 seconds"],
    [/silence_threshold/i, "Пауза от 1 до 30 секунд", "Choose 1 to 30 seconds"],
    [/language|_model|invalid settings/i, "Проверьте значения полей", "Check the field values"],
    [/key store|keychain|credential|secret|store api key/i, "Проверьте доступ к хранилищу ключей", "Check access to the key store"],
    [/network|connect/i, "Нет соединения с OpenAI", "Cannot connect to OpenAI"],
    [/timeout|timed out/i, "Истекло время ожидания", "Request timed out"],
    [/401|invalid api key|authentication/i, "Ключ отклонён", "Key rejected"],
    [/api key check|key status|HTTP/i, "Не удалось проверить ключ", "Could not verify key"],
    [/clipboard|copy/i, "Не удалось скопировать текст", "Could not copy text"],
    [/outdated|expired|changed|stale/i, "Состояние изменилось", "State has changed"],
    [/config|setting|save/i, "Не удалось сохранить настройки", "Could not save settings"],
  ];
  const match = messages.find(([pattern]) => pattern.test(text));
  return (match ? match[ru ? 1 : 2] : ru ? "Не удалось выполнить действие" : "Action failed") + http;
}
