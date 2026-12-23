<script lang="ts">
  import { tick } from "svelte";
  import { get } from "svelte/store";
  import { invoke } from "@tauri-apps/api/core";
  import {
    config, errorText, resetConfig, saveConfig, section, session, shortcutOpen, type AppConfig,
  } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import Connection from "$lib/settings/Connection.svelte";
  import Shortcut from "$lib/settings/Shortcut.svelte";
  import { keyParts } from "$lib/settings/shortcut";
  import EditToggle from "$lib/workspace/EditToggle.svelte";
  import LanguageSelect from "$lib/workspace/LanguageSelect.svelte";
  import ModeSelect from "$lib/workspace/ModeSelect.svelte";
  import Toast from "../routes/indicator/Toast.svelte";

  type Toggle = "vad_auto_stop" | "vad_trim_silence" | "show_notifications";
  type Autostart = "enabled" | "disabled" | "other" | "conflict" | "unavailable" | "unsupported";
  type Model = "stt_model" | "enhance_model";
  type Seconds = "max_recording_duration_sec" | "vad_silence_threshold_sec";
  type Field = Model | Seconds;

  // Stage only edited fields. Appearance and shortcut changes are independent
  // transactions and must not silently apply other drafts.
  let changes = $state<Partial<AppConfig>>({});
  let draft = $derived({ ...$config, ...changes });
  let ru = $derived($config.ui_language === "ru");
  let running = $derived($session.stage !== "idle" && $session.stage !== "error");
  let pending = $state(false);
  let disabled = $derived(running || pending);
  let confirmReset = $state(false);
  let invalid = $state<Field | null>(null);
  let revealed = $state<Field | null>(null);
  let failure = $state<unknown>(null);
  let saved = $state(false);
  let autostart = $state<Autostart>("unsupported");
  let autostartDraft = $state<boolean>();
  let checking = $state(false);
  let request = 0;
  const canChangeAutostart = $derived(!checking && ["enabled", "disabled", "other"].includes(autostart));
  const dirty = $derived(autostartDraft !== undefined || Object.keys(changes).length > 0);
  const autostartHint = $derived.by(() => {
    if (autostart === "other") {
      if (autostartDraft) return ru ? "Эта копия заменит другую в автозагрузке" : "This copy will replace the other at sign-in";
      return ru ? "В автозагрузке другая копия · Включите для замены" : "Another copy starts at sign-in · Turn on to replace it";
    }
    if (autostart === "conflict") return ru ? "Имя ярлыка в автозагрузке занято" : "Startup shortcut name already in use";
    if (autostart === "unavailable") return ru ? "Не удалось проверить автозагрузку" : "Could not check Windows startup";
    return "";
  });
  const errors = $derived({
    max_recording_duration_sec: ru ? "Укажите целое число от 10 до 120 секунд" : "Enter a whole number from 10 to 120 seconds",
    vad_silence_threshold_sec: ru ? "Укажите от 1 до 30 секунд" : "Enter between 1 and 30 seconds",
    stt_model: ru ? "Укажите модель распознавания" : "Enter a transcription model",
    enhance_model: ru ? "Укажите модель правки" : "Enter an editing model",
  });

  async function refreshAutostart() {
    const revision = ++request;
    checking = true;
    const state = await invoke<Autostart>("get_autostart").catch(() => "unavailable" as const);
    if (revision !== request) return;
    // An external change may have replaced the shortcut with a different copy.
    if (state !== autostart) autostartDraft = undefined;
    autostart = state;
    checking = false;
  }

  $effect(() => {
    if ($section !== "notifications" || $shortcutOpen) return;
    void refreshAutostart();
    const onFocus = () => { if (!pending) void refreshAutostart(); };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  });

  function clearFeedback() {
    invalid = null;
    failure = null;
    saved = false;
    confirmReset = false;
  }

  function change<K extends keyof AppConfig>(field: K, value: AppConfig[K]) {
    if (value === $config[field]) delete changes[field];
    else changes[field] = value;
    clearFeedback();
  }

  function changeToggle(field: Toggle | "autostart", value: boolean) {
    if (field !== "autostart") return change(field, value);
    autostartDraft = value === (autostart === "enabled") ? undefined : value;
    clearFeedback();
  }

  function invalidField(): Field | null {
    const limit = draft.max_recording_duration_sec;
    const silence = draft.vad_silence_threshold_sec;
    if (!Number.isInteger(limit) || limit < 10 || limit > 120) return "max_recording_duration_sec";
    if (!Number.isFinite(silence) || silence < 1 || silence > 30) return "vad_silence_threshold_sec";
    if (!draft.stt_model.trim()) return "stt_model";
    if (!draft.enhance_model.trim()) return "enhance_model";
    return null;
  }

  async function apply(reset = false) {
    if (disabled) return;
    confirmReset = false;
    saved = false;
    failure = null;
    invalid = reset ? null : invalidField();
    if (invalid) {
      const field = invalid;
      // Keep a normally hidden field visible until the correction is complete.
      revealed = field;
      $section = field === "stt_model" || field === "enhance_model" ? "models" : "record";
      await tick();
      document.getElementById(field)?.focus();
      return;
    }

    const current = $section;
    const write = reset || dirty;
    pending = true;
    try {
      if (reset) {
        await resetConfig();
        saved = true;
      } else if (dirty) {
        const patch = $state.snapshot(changes);
        if (patch.stt_model) patch.stt_model = patch.stt_model.trim();
        if (patch.enhance_model) patch.enhance_model = patch.enhance_model.trim();
        await saveConfig(patch, autostartDraft);
      }
      changes = {};
      autostartDraft = undefined;
      revealed = null;
      if (!reset && current === $section) $section = "home";
    } catch (error) {
      if (String(error).includes("Windows startup")) autostartDraft = undefined;
      failure = error;
    } finally {
      if (write && $section === "notifications") void refreshAutostart();
      pending = false;
    }
  }

  let previousPage = get(section);
  $effect(() => {
    if (running || $shortcutOpen || $section !== previousPage) confirmReset = false;
    previousPage = $section;
  });

  // The home screen also edits these three values. A later explicit change
  // there supersedes a draft for that field, leaving the other edits intact.
  let applied = get(config);
  $effect(() => {
    for (const key of ["language", "recording_mode", "enhance_enabled"] as const) {
      if (applied[key] !== $config[key]) delete changes[key];
    }
    applied = $config;
  });

  $effect(() => {
    if (!saved) return;
    const timer = setTimeout(() => saved = false, 2500);
    return () => clearTimeout(timer);
  });
</script>

{#snippet toggle(field: Toggle | "autostart", name: string, icon: string, label: string, detail = "")}
  <div class="item" data-item={name}>
    <span class="ic"><Icon name={icon} /></span>
    <label class="item-label" for={field}>{label}{#if detail}<span class="minor">{detail}</span>{/if}</label>
    <label class="toggle">
      <input id={field} type="checkbox" role="switch"
        checked={field === "autostart" ? autostartDraft ?? autostart === "enabled" : draft[field]}
        disabled={disabled || (field === "autostart" && !canChangeAutostart)}
        onchange={(e) => changeToggle(field, e.currentTarget.checked)} />
    </label>
  </div>
{/snippet}

{#snippet seconds(field: Seconds, name: string, label: string, minimum: number, maximum: number, presets: number[])}
  <div class="item" data-item={name}>
    <span class="ic"><Icon name="timer" /></span>
    <label class="item-label" for={field}>{label}</label>
    <span class="choice duration">
      <input id={field} type="number" {disabled}
        min={minimum} max={maximum} step={name === "limit" ? 1 : "any"}
        list={field + "-choices"} aria-invalid={invalid === field}
        aria-describedby={invalid === field ? "settings-error" : field + "-unit"}
        bind:value={() => Number.isFinite(draft[field]) ? draft[field] : null, (value: number | null) => change(field, value ?? Number.NaN)} />
      <span class="unit" id={field + "-unit"}>{ru ? "сек" : "sec"}</span>
      <datalist id={field + "-choices"}>
        {#each presets as preset}<option value={preset}></option>{/each}
      </datalist>
    </span>
  </div>
{/snippet}

{#snippet model(field: Model, name: string, label: string, description: string)}
  <div class="item" data-item={name}>
    <span class="ic"><Icon name="chip" /></span>
    <label class="item-label" for={field}>{label}<span class="minor">{description}</span></label>
    <span class="choice model">
      <input id={field} {disabled} type="text" spellcheck="false" autocapitalize="off" autocomplete="off"
        aria-invalid={invalid === field} aria-describedby={invalid === field ? "settings-error" : undefined}
        value={draft[field]} title={draft[field]} oninput={(e) => change(field, e.currentTarget.value)} />
    </span>
  </div>
{/snippet}

{#if $shortcutOpen}
  <Shortcut {disabled} mode={draft.recording_mode} />
{:else if $section === "api"}
  <Connection {disabled} />
{:else if $section !== "home"}
  <div class="settings">
    {#if $section === "record"}
      <div class="rows">
        <div class="item" data-item="hotkey">
          <span class="ic"><Icon name="keyboard" /></span>
          <span class="item-label">
            {ru ? "Сочетание клавиш" : "Keyboard shortcut"}
            <span class="minor">
              {#if running}
                {ru ? "Смена после диктовки" : "Finish dictation to change"}
              {:else if draft.recording_mode === "toggle"}
                {ru ? "Запуск и остановка" : "Start and stop recording"}
              {:else}
                {ru ? "Запись при удержании" : "Hold to record"}
              {/if}
            </span>
          </span>
          <button class="shortcut" data-act="shortcut" {disabled} onclick={() => $shortcutOpen = true}
            title={ru ? "Изменить сочетание клавиш" : "Change keyboard shortcut"}
            aria-label={(ru ? "Изменить сочетание клавиш" : "Change keyboard shortcut") + " · " + keyParts($config.hotkey, ru).join(" + ")}>
            <span class="keys">
              {#each keyParts($config.hotkey, ru) as part}<kbd>{part}</kbd>{/each}
            </span>
            {#if !running}
              <span class="edit"><Icon name="pencil" size={14} />{ru ? "Изменить" : "Change"}</span>
            {/if}
          </button>
        </div>
        <ModeSelect {ru} value={draft.recording_mode} {disabled} onchange={(v) => change("recording_mode", v)} />
        {@render seconds("max_recording_duration_sec", "limit", ru ? "Лимит записи" : "Time limit", 10, 120, [30, 60, 90, 120])}
        {#if draft.recording_mode === "toggle"}
          {@render toggle("vad_auto_stop", "auto", "mic", ru ? "Остановка по тишине" : "Stop on silence")}
        {/if}
        {#if (draft.recording_mode === "toggle" && draft.vad_auto_stop) || revealed === "vad_silence_threshold_sec"}
          {@render seconds("vad_silence_threshold_sec", "silence", ru ? "Порог тишины" : "Silence threshold", 1, 30, [3, 5, 10, 15])}
        {/if}
        {@render toggle("vad_trim_silence", "trim", "sliders", ru ? "Обрезать тишину" : "Trim silence")}
      </div>
    {:else if $section === "models"}
      <div class="rows models">
        <LanguageSelect {ru} value={draft.language} {disabled} onchange={(v) => change("language", v)} />
        {@render model("stt_model", "stt", ru ? "Распознавание" : "Transcription",
          ru ? "Аудио отправляется в OpenAI" : "Audio is sent to OpenAI")}
        <EditToggle {ru} value={draft.enhance_enabled} {disabled} detail={true} onchange={(v) => change("enhance_enabled", v)} />
        {#if draft.enhance_enabled || revealed === "enhance_model"}
          {@render model("enhance_model", "llm", ru ? "Модель правки" : "Editing model",
            ru ? "Текст отправляется отдельно" : "Text is sent separately")}
        {/if}
      </div>
    {:else if $section === "notifications"}
      <div class="rows">
        {#if autostart !== "unsupported"}
          {@render toggle("autostart", "autostart", "signin", ru ? "Запускать при входе в Windows" : "Start when I sign in to Windows", autostartHint)}
        {/if}
        {@render toggle("show_notifications", "notice", "bell", ru ? "Индикатор диктовки" : "Dictation indicator",
          ru ? "Время записи и этапы обработки" : "Recording time and processing steps")}
        <div class="preview">
          {#if draft.show_notifications}
            <Toast stage={{ kind: "recording" }} language={$config.ui_language} seconds={9} />
          {:else}
            <span class="minor">{ru ? "Индикатор выключен" : "Indicator off"}</span>
          {/if}
        </div>
        <p class="minor">
          {ru ? "Ошибки и подсказки для ручной вставки видны всегда" : "Errors and manual paste instructions always appear"}
        </p>
      </div>
    {/if}

    {#if invalid || failure}
      <p class="error" role="alert" id="settings-error">
        <Icon name="warn" size={16} />{invalid ? errors[invalid] : errorText(failure, $config.ui_language)}
      </p>
    {:else if saved}
      <p class="success" role="status">
        <Icon name="checked" size={16} />{ru ? "Настройки сброшены" : "Defaults restored"}
      </p>
    {/if}

    {#if !running}
      <footer>
        {#if confirmReset}
          <div class="question" role="alert">
            <strong>{ru ? "Сбросить настройки?" : "Reset settings?"}</strong>
            <span class="minor">{ru ? "Ключ останется на устройстве" : "Your API key stays saved"}</span>
          </div>
          <div class="pair">
            <button class="action" data-act="cancel" onclick={() => confirmReset = false}>
              <Icon name="x" size={16} />{ru ? "Отмена" : "Cancel"}
            </button>
            <button class="action" onclick={() => apply(true)}>
              <Icon name="reset" size={16} />{ru ? "Сбросить" : "Reset"}
            </button>
          </div>
        {:else}
          <button class="reset" disabled={pending} onclick={() => confirmReset = true}>
            <Icon name="reset" size={16} />{ru ? "Сбросить настройки" : "Reset settings"}
          </button>
          <div class="pair">
            <button class="action primary" disabled={pending || (checking && autostartDraft !== undefined)} onclick={() => apply()}>
              <Icon name="check" size={16} />
              {#if pending}{ru ? "Сохранение…" : "Saving…"}
              {:else if dirty}{ru ? "Сохранить" : "Save"}
              {:else}{ru ? "Готово" : "Done"}{/if}
            </button>
          </div>
        {/if}
      </footer>
    {/if}
  </div>
{/if}

<style>
  .settings { display: flex; flex: 1 0 auto; flex-direction: column; min-width: 0 }
  .models :global(.item) { min-height: 56px }
  .models :global(.choice) { width: clamp(207px, 42cqi, 236px) }
  .model input { text-overflow: ellipsis }
  .duration { align-items: center }
  .unit { font-size: 12px; color: var(--sub); margin: 0 9px 0 3px }
  .choice:has([aria-invalid=true]) { outline: 2px solid var(--peach); outline-offset: 1px }
  .shortcut { justify-content: flex-end; flex-wrap: wrap; gap: 7px 12px; padding: 5px 0; max-width: 61% }
  .keys { flex-wrap: wrap }
  .edit { display: flex; gap: 5px; align-items: center; color: var(--blue); font-size: 12.5px; font-weight: 500 }
  .shortcut:hover .edit { text-decoration: underline }
  .preview {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    place-items: center;
    min-height: 112px;
    margin: 16px 0 6px;
    background: linear-gradient(140deg, transparent 16%, color-mix(in srgb, var(--blue) 8%, transparent)), var(--well);
    box-shadow: var(--sink);
    border-radius: var(--panel-radius);
  }
  .preview :global(.toast) { max-width: 100% }
  footer { margin-top: auto; padding: 9px 0 4px; display: flex; align-items: center; gap: 8px; flex-wrap: wrap }
  .pair { margin-left: auto }
  .reset { color: var(--sub); padding-left: 0; font-weight: 500 }
  .reset :global(svg) { color: var(--blue) }
  .question { font-size: 13px }
  .error, .success { display: flex; gap: 7px; align-items: center; margin-top: 6px; font: 500 13px/18px var(--font) }
  .error { color: var(--peach) }
  .success { color: var(--ok) }
  @container (max-width: 540px) {
    .models :global(.choice) { width: 46% }
    .models :global(.minor) { text-wrap: balance }
  }
  @container (max-width: 330px) {
    .shortcut { justify-content: flex-start }
  }
  @media (pointer: coarse) {
    .shortcut, .reset { min-height: 44px }
  }
</style>
