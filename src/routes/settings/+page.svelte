<script lang="ts">
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import "../controls.css";

  interface AppConfig {
    config_version: number;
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

  type ApiKeyStatus = "idle" | "checking" | "valid" | "invalid" | "error";
  type StoredKey =
    | { state: "missing" | "checking" | "accepted" | "rejected" }
    | { state: "unverified"; message: string };
  const accountPages = {
    billing: { label: "Open API billing", url: "https://platform.openai.com/settings/organization/billing" },
    limits: { label: "View API limits", url: "https://platform.openai.com/settings/organization/limits" },
    keys: { label: "Manage API keys", url: "https://platform.openai.com/settings/organization/api-keys" },
    project: { label: "Open project settings", url: "https://platform.openai.com/settings/" },
  };
  type Issue = { title: string; detail: string; action: keyof typeof accountPages | null };
  type Feedback = { key: StoredKey; issue: Issue | null };
  type Operation = "save" | "reset" | "key";

  let config = $state<AppConfig | null>(null);
  let appliedHotkey = "";
  let pending = $state<Operation | null>(null);
  let settingsError = $state("");
  let settingsMessage = $state("");
  let invalidField = $state("");
  let storedKey = $state<StoredKey>({ state: "checking" });
  let hasApiKey = $derived(storedKey.state !== "missing");
  let issue = $state<Issue | null>(null);
  let pageError = $state("");
  let feedbackRevision = 0;
  let apiKeyInput = $state("");
  let editingApiKey = $state(false);
  let apiKeyStatus = $state<ApiKeyStatus>("idle");
  let apiKeyError = $state("");
  let validationRevision = 0;
  let isOnboarding = $state(false);
  let loading = $state(true);

  // Обновление статуса не меняет черновик настроек и проверку вводимого ключа.
  async function refreshFeedback() {
    const revision = ++feedbackRevision;
    try {
      const feedback = await invoke<Feedback>("get_feedback");
      if (revision !== feedbackRevision) return;
      storedKey = feedback.key;
      issue = feedback.issue;
      pageError = "";
    } catch {
      if (revision !== feedbackRevision) return;
      storedKey = { state: "unverified", message: "Could not read the key status. Try again." };
    }
  }

  onMount(() => {
    const subscription = listen("feedback-changed", () => void refreshFeedback()).catch(() => null);
    window.addEventListener("focus", refreshFeedback);
    void loadSettings(subscription);
    return () => {
      window.removeEventListener("focus", refreshFeedback);
      feedbackRevision++;
      void subscription.then((unlisten) => unlisten?.());
    };
  });

  // Если событие потеряно, повторно читаем только локальное состояние.
  // Через этот обработчик сетевых запросов нет.
  $effect(() => {
    if (loading || storedKey.state !== "checking") return;
    const timer = setTimeout(() => void refreshFeedback(), 1500);
    return () => clearTimeout(timer);
  });

  async function loadSettings(subscription: Promise<unknown>) {
    try {
      const applied = await invoke<AppConfig>("get_config");
      await subscription;
      await refreshFeedback();
      useAppliedConfig(applied);
      editingApiKey = !hasApiKey;
      isOnboarding =
        new URLSearchParams(window.location.search).has("onboarding") && !hasApiKey;
    } catch (e) {
      settingsError = `Could not load settings. ${e}`;
    } finally {
      loading = false;
    }
  }

  async function checkStoredKey() {
    if (pending || storedKey.state === "checking") return;
    storedKey = { state: "checking" };
    try {
      await invoke("recheck_api_key");
      await refreshFeedback();
    } catch {
      storedKey = { state: "unverified", message: "Could not start the check. Try again." };
    }
  }

  async function openAccountPage(action: keyof typeof accountPages) {
    const page = accountPages[action];
    pageError = "";
    try {
      await openUrl(page.url);
    } catch {
      pageError = `Open this page in your browser: ${page.url}`;
    }
  }

  function useAppliedConfig(applied: AppConfig) {
    appliedHotkey = applied.hotkey;
    config = applied;
  }

  async function focusControl(id: string) {
    await tick();
    document.getElementById(id)?.focus();
  }

  function resetKeyCheck() {
    validationRevision++;
    apiKeyStatus = "idle";
    apiKeyError = "";
  }

  async function validateApiKey() {
    const key = apiKeyInput.trim();
    if (pending || !key || apiKeyStatus === "checking") return;
    const revision = ++validationRevision;
    apiKeyStatus = "checking";
    apiKeyError = "";
    try {
      const valid = await invoke<boolean>("validate_api_key", { key });
      if (revision !== validationRevision) return;
      apiKeyStatus = valid ? "valid" : "invalid";
    } catch (e) {
      if (revision !== validationRevision) return;
      apiKeyStatus = "error";
      apiKeyError = typeof e === "string" ? e : "API key check failed. Try again.";
    }
  }

  async function saveApiKey() {
    const key = apiKeyInput.trim();
    if (pending || !key) return;
    pending = "key";
    resetKeyCheck();
    try {
      await invoke("save_api_key", { key });
      await refreshFeedback();
      editingApiKey = false;
      apiKeyInput = "";
      isOnboarding = false;
    } catch {
      apiKeyStatus = "error";
      apiKeyError = "Could not save your API key. Check your system keychain and try again.";
    } finally {
      pending = null;
    }
    await focusControl(editingApiKey ? "api-key" : "change-key");
  }

  function editKey(editing: boolean) {
    if (pending) return;
    editingApiKey = editing;
    apiKeyInput = "";
    pageError = "";
    resetKeyCheck();
    void focusControl(editing ? "api-key" : "change-key");
  }

  function checkSettings(draft: AppConfig): [string, string] | undefined {
    if (!draft.hotkey.trim()) return ["hotkey", "Enter a hotkey. The previous hotkey was restored."];
    const duration = draft.max_recording_duration_sec;
    if (!Number.isInteger(duration) || duration < 10 || duration > 120) {
      return ["max-duration", "Max Recording Duration must be a whole number from 10 to 120 seconds."];
    }
    if (!draft.language?.trim()) return ["language", "Choose a language."];
    if (!draft.stt_model.trim()) return ["stt-model", "Enter an STT model name."];
    if (!draft.enhance_model.trim()) return ["enhance-model", "Enter an enhancement model name."];
    const threshold = draft.vad_silence_threshold_sec;
    if (!Number.isFinite(threshold) || threshold < 1 || threshold > 30) {
      return ["vad-threshold", "Silence Threshold must be between 1 and 30 seconds."];
    }
  }

  function clearFeedback() {
    settingsError = "";
    settingsMessage = "";
  }

  function fieldState(id: string) {
    const invalid = !!settingsError && invalidField === id;
    return {
      "aria-invalid": invalid,
      "aria-describedby": invalid ? "settings-error" : undefined,
    };
  }

  async function applySettings(action: "save" | "reset") {
    if (pending || !config) return;
    clearFeedback();
    invalidField = "";
    if (action === "save") {
      const problem = checkSettings(config);
      if (problem) {
        [invalidField, settingsError] = problem;
        if (invalidField === "hotkey") config.hotkey = appliedHotkey;
        await focusControl(invalidField);
        return;
      }
    }

    pending = action;
    try {
      const applied = action === "save"
        ? await invoke<AppConfig>("save_config", { updatedConfig: $state.snapshot(config) })
        : await invoke<AppConfig>("reset_config");
      useAppliedConfig(applied);
      settingsMessage = action === "save" ? "Dictation settings saved." : "Dictation defaults restored.";
    } catch (e) {
      config.hotkey = appliedHotkey;
      const reason = typeof e === "string" ? e : "Try again.";
      settingsError = `Could not ${action} settings. ${reason}`;
    } finally {
      pending = null;
    }
    await focusControl(action);
  }
</script>

{#if loading}
  <div class="settings">
    <p class="loading" role="status">Loading settings...</p>
  </div>
{:else if config}
  <div class="settings">
    <div class="scroll-area">
      {#if isOnboarding}
        <div class="onboarding-banner">
          <h1>Welcome to VoiceDictator!</h1>
          <p>Enter your OpenAI API key to get started.</p>
        </div>
      {:else}
        <h1>Settings</h1>
      {/if}

      {#if issue}
        <div class="dictation-issue status-error" role="alert">
          <strong>{issue.title}</strong>
          <p>{issue.detail}</p>
          {#if issue.action}
            {@const action = issue.action}
            <button type="button" class="btn btn-small" onclick={() => openAccountPage(action)}>
              {accountPages[action].label} ↗
            </button>
          {/if}
        </div>
      {/if}

      <fieldset class="section" disabled={pending !== null} aria-label="API Key">
        <h2>API Key</h2>
        {#if hasApiKey && !editingApiKey}
          <div class="actions">
            <span
              class="badge"
              class:status-success={storedKey.state === "accepted"}
              class:status-error={storedKey.state === "rejected" || storedKey.state === "unverified"}
              role="status"
            >
              {#if storedKey.state === "accepted"}API key verified
              {:else if storedKey.state === "checking"}Checking API key…
              {:else if storedKey.state === "rejected"}API key rejected
              {:else}Could not verify key{/if}
            </span>
            <button id="change-key" class="btn btn-small" onclick={() => editKey(true)}>
              {storedKey.state === "rejected" ? "Replace key" : "Change"}
            </button>
            <button class="btn btn-small" onclick={checkStoredKey} disabled={storedKey.state === "checking"}>
              Check again
            </button>
          </div>
          {#if storedKey.state === "rejected"}
            <p class="status-text status-error" role="alert">
              Check the saved key or replace it before recording. Revoked keys cannot be used.
            </p>
          {:else if storedKey.state === "unverified"}
            <p class="status-text status-error" role="alert">{storedKey.message}</p>
          {:else if storedKey.state === "accepted"}
            <p class="key-hint">Key verification confirms access to the model list. It does not check your balance or access to specific models.</p>
          {/if}
        {:else}
          <div class="field">
            <label for="api-key">OpenAI API Key</label>
            <input
              id="api-key"
              type="password"
              bind:value={apiKeyInput}
              oninput={resetKeyCheck}
              placeholder="sk-..."
              autocomplete="off"
              aria-invalid={apiKeyStatus === "invalid"}
            />
          </div>
          <div class="actions">
            <button
              class="btn btn-secondary"
              onclick={validateApiKey}
              disabled={!apiKeyInput.trim()}
              aria-disabled={apiKeyStatus === "checking" ? true : undefined}
            >
              {apiKeyStatus === "checking" ? "Checking..." : "Validate"}
            </button>
            <button
              class="btn btn-primary"
              onclick={saveApiKey}
              disabled={!apiKeyInput.trim()}
            >
              {pending === "key" ? "Saving..." : "Save Key"}
            </button>
            {#if hasApiKey}
              <button class="btn btn-small" onclick={() => editKey(false)}>Cancel</button>
            {/if}
            <button type="button" class="btn btn-small" onclick={() => openAccountPage("keys")}>
              Manage API keys ↗
            </button>
          </div>
          {#if apiKeyStatus === "valid"}
            <p class="status-text status-success" role="status">API key verified. This check does not confirm your balance.</p>
          {:else if apiKeyStatus === "invalid"}
            <p class="status-text status-error" role="alert">API key is invalid (HTTP 401)</p>
          {:else if apiKeyStatus === "error"}
            <p class="status-text status-error" role="alert">{apiKeyError}</p>
          {/if}
        {/if}
        {#if pageError}<p class="status-text status-error" role="alert">{pageError}</p>{/if}
      </fieldset>

      <fieldset disabled={pending !== null} oninput={clearFeedback} aria-label="Dictation settings">
        <section class="section">
          <h2>Recording</h2>
          <div class="field">
            <label for="hotkey">Hotkey</label>
            <input
              id="hotkey"
              type="text"
              bind:value={config.hotkey}
              placeholder="Ctrl+Shift+S"
              {...fieldState("hotkey")}
            />
          </div>
          <fieldset class="field">
            <legend>Recording Mode</legend>
            <div class="radio-group">
              <label>
                <input type="radio" bind:group={config.recording_mode} value="toggle" />
                Toggle
              </label>
              <label>
                <input type="radio" bind:group={config.recording_mode} value="push_to_talk" />
                Push-to-talk
              </label>
            </div>
          </fieldset>
          <div class="field">
            <label for="max-duration">Max Recording Duration (sec)</label>
            <input
              id="max-duration"
              type="number"
              bind:value={config.max_recording_duration_sec}
              min="10"
              max="120"
              step="1"
              {...fieldState("max-duration")}
            />
          </div>
        </section>

        <section class="section">
          <h2>Speech Recognition</h2>
          <div class="field">
            <label for="language">Language</label>
            <select id="language" bind:value={config.language} {...fieldState("language")}>
              <option value="auto">Auto</option>
              <option value="ru">Russian</option>
              <option value="en">English</option>
              {#if config.language && !["auto", "ru", "en"].includes(config.language)}
                <option value={config.language}>{config.language}</option>
              {/if}
            </select>
          </div>
          <div class="field">
            <label for="stt-model">STT Model</label>
            <input
              id="stt-model"
              type="text"
              bind:value={config.stt_model}
              {...fieldState("stt-model")}
            />
          </div>
        </section>

        <section class="section">
          <h2>Text Enhancement</h2>
          <div class="field checkbox">
            <label>
              <input type="checkbox" bind:checked={config.enhance_enabled} />
              Enable text enhancement
            </label>
          </div>
          {#if config.enhance_enabled || invalidField === "enhance-model"}
            <div class="field">
              <label for="enhance-model">Enhance Model</label>
              <input
                id="enhance-model"
                type="text"
                bind:value={config.enhance_model}
                {...fieldState("enhance-model")}
              />
            </div>
          {/if}
        </section>

        <section class="section">
          <h2>Voice Activity Detection</h2>
          <div class="field checkbox">
            <label>
              <input
                type="checkbox"
                bind:checked={config.vad_auto_stop}
                disabled={config.recording_mode !== "toggle"}
              />
              Auto-stop on silence (Toggle only)
            </label>
          </div>
          {#if (config.recording_mode === "toggle" && config.vad_auto_stop) || invalidField === "vad-threshold"}
            <div class="field">
              <label for="vad-threshold">Silence Threshold (sec)</label>
              <input
                id="vad-threshold"
                type="number"
                bind:value={config.vad_silence_threshold_sec}
                min="1"
                max="30"
                step="any"
                {...fieldState("vad-threshold")}
              />
            </div>
          {/if}
          <div class="field checkbox">
            <label>
              <input type="checkbox" bind:checked={config.vad_trim_silence} />
              Trim silence from audio
            </label>
          </div>
        </section>

        <section class="section">
          <h2>Notifications</h2>
          <div class="field checkbox">
            <label>
              <input type="checkbox" bind:checked={config.show_notifications} />
              Show notifications
            </label>
          </div>
        </section>
      </fieldset>
    </div>

    <div class="footer">
      {#if settingsError}
        <p id="settings-error" class="status-text status-error" role="alert">{settingsError}</p>
      {:else if settingsMessage}
        <p class="status-text status-success" role="status">{settingsMessage}</p>
      {/if}
      <div class="actions">
        <button
          id="save"
          class="btn btn-primary"
          onclick={() => applySettings("save")}
          disabled={pending !== null}
        >
          {pending === "save" ? "Saving..." : "Save"}
        </button>
        <button
          id="reset"
          class="btn btn-secondary"
          onclick={() => applySettings("reset")}
          disabled={pending !== null}
        >
          {pending === "reset" ? "Resetting..." : "Reset to Defaults"}
        </button>
      </div>
    </div>
  </div>
{:else}
  <div class="settings">
    <p class="status-text status-error" role="alert">{settingsError}</p>
  </div>
{/if}

<style>
  .settings {
    --gutter: clamp(12px, 4.8vw, 24px);
    display: flex;
    flex-direction: column;
    height: 100vh;
    max-width: 528px;
    margin: 0 auto;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Oxygen, sans-serif;
    font-size: 14px;
    line-height: 1.4;
    overflow-wrap: anywhere;
  }

  .scroll-area {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    scroll-padding-block: 12px;
    padding: 20px var(--gutter) 0;
  }

  .footer {
    flex: none;
    max-height: 40vh;
    overflow-y: auto;
    padding: 12px var(--gutter);
    border-top: 1px solid var(--secondary-hover);
  }

  h1 {
    font-size: 20px;
    font-weight: 600;
    margin: 0 0 20px;
  }

  .onboarding-banner {
    background: var(--info-bg);
    color: var(--info);
    border-radius: 6px;
    padding: 16px;
    margin-bottom: 20px;
  }

  .onboarding-banner h1 {
    font-size: 18px;
    margin: 0 0 4px;
  }

  .onboarding-banner p {
    margin: 0;
  }

  .dictation-issue {
    padding: 12px 14px;
    border-left: 3px solid currentColor;
    border-radius: 6px;
    margin-bottom: 18px;
  }

  .dictation-issue p,
  .key-hint {
    margin: 6px 0 0;
    font-size: 13px;
  }

  .dictation-issue button {
    margin-top: 10px;
  }

  .key-hint {
    color: var(--muted);
  }

  fieldset {
    border: 0;
    padding: 0;
    margin: 0;
    min-width: 0;
  }

  .section {
    margin-bottom: 16px;
  }

  .section:not(:last-child) {
    padding-bottom: 16px;
    border-bottom: 1px solid var(--secondary-hover);
  }

  h2 {
    font-size: 12px;
    font-weight: 600;
    color: var(--muted);
    text-transform: uppercase;
    letter-spacing: 0.8px;
    margin: 0 0 10px;
  }

  .field:not(:last-child) {
    margin-bottom: 12px;
  }

  .field > label,
  legend {
    display: block;
    font-size: 13px;
    padding: 0;
    margin-bottom: 4px;
    font-weight: 500;
  }

  input[type="text"],
  input[type="password"],
  input[type="number"],
  select {
    width: 100%;
    padding: 7px 10px;
    border: 1px solid var(--border);
    border-radius: 4px;
    font: inherit;
    font-size: 13px;
    color: var(--text);
    background: var(--field);
    box-sizing: border-box;
  }

  input::placeholder,
  input:disabled,
  select:disabled {
    color: var(--muted);
    opacity: 1;
  }

  input[aria-invalid="true"],
  select[aria-invalid="true"] {
    border-color: var(--error);
  }

  .checkbox label,
  .radio-group label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    font-size: 13px;
  }

  .radio-group,
  .actions {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
  }

  .radio-group {
    column-gap: 20px;
  }

  .badge {
    padding: 4px 10px;
    border-radius: 12px;
    font-size: 12px;
    font-weight: 500;
  }

  .status-text {
    font-size: 13px;
    border-radius: 4px;
    padding: 8px 10px;
    margin: 10px 0 0;
  }

  .footer .status-text {
    margin: 0 0 10px;
  }

  .status-success {
    color: var(--success);
    background: var(--success-bg);
  }

  .status-error {
    color: var(--error);
    background: var(--error-bg);
  }

  .loading {
    color: var(--muted);
    text-align: center;
    padding: 40px 0;
  }
</style>
