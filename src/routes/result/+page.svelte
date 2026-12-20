<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import "../controls.css";

  const AUTO_CLOSE_SECONDS = 10;

  type DictationResult = { text: string; reason: string };
  let result = $state<DictationResult | null>(null);
  let loadStatus = $state<"loading" | "ready" | "failed">("loading");
  let copyStatus = $state<"idle" | "copying" | "copied" | "failed">("idle");
  let closeStatus = $state<"idle" | "closing" | "failed">("idle");
  let listenFailed = $state(false);
  let autoClose = $state(true);
  let countdown = $state(AUTO_CLOSE_SECONDS);
  let timer: ReturnType<typeof setInterval> | null = null;
  let copyTimer: ReturnType<typeof setTimeout> | undefined;
  let revision = 0;
  let disposed = false;

  async function loadText() {
    if (disposed) return;
    const request = ++revision;
    stopTimer();
    clearTimeout(copyTimer);
    // Пока старый запрос записи в буфер не завершился, не отправляем следующий.
    if (copyStatus !== "copying") copyStatus = "idle";
    loadStatus = "loading";

    const latest = await invoke<DictationResult | null>("get_result_text").catch(() => null);
    // Новая диктовка могла прийти до ответа на предыдущий запрос.
    if (disposed || request !== revision) return;
    if (!latest?.text) {
      loadStatus = "failed";
      return;
    }

    result = latest;
    loadStatus = "ready";
    resetCountdown();
  }

  function resetCountdown() {
    stopTimer();
    countdown = AUTO_CLOSE_SECONDS;
    if (!autoClose || loadStatus !== "ready" || closeStatus === "closing") return;
    if (copyStatus === "copying") return;
    timer = setInterval(() => {
      countdown -= 1;
      if (countdown <= 0) void closeWindow();
    }, 1000);
  }

  function stopTimer() {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  }

  async function copyText() {
    if (!result || loadStatus !== "ready" || closeStatus === "closing") return;
    if (copyStatus === "copying") return;
    const request = revision;
    stopTimer();
    clearTimeout(copyTimer);
    copyStatus = "copying";
    const copied = await invoke<void>("copy_to_clipboard", { text: result.text }).then(
      () => true,
      () => false,
    );
    if (disposed) return;
    if (request !== revision) {
      copyStatus = "idle";
    } else if (copied) {
      copyStatus = "copied";
      copyTimer = setTimeout(() => {
        copyStatus = "idle";
      }, 2000);
    } else {
      copyStatus = "failed";
      autoClose = false;
    }
    resetCountdown();
  }

  async function closeWindow() {
    if (disposed || closeStatus === "closing") return;
    stopTimer();
    closeStatus = "closing";
    try {
      await getCurrentWindow().close();
    } catch {
      if (disposed) return;
      closeStatus = "failed";
      autoClose = false;
    }
  }

  function handleAutoCloseChange(e: Event) {
    const target = e.target as HTMLInputElement;
    autoClose = target.checked;
    if (autoClose) closeStatus = "idle";
    resetCountdown();
  }

  onMount(() => {
    // Подписываемся до первого чтения, чтобы не пропустить обновление.
    const subscription = listen("result-text-updated", loadText).catch(() => {
      if (!disposed) listenFailed = true;
    });
    void subscription.then(loadText);

    return () => {
      disposed = true;
      stopTimer();
      clearTimeout(copyTimer);
      // Окно может закрыться до подтверждения подписки.
      void subscription.then((unlisten) => unlisten?.()).catch(() => {
        // При уничтожении окна IPC уже может быть недоступен.
      });
    };
  });
</script>

<div class="result">
  <h2>Dictation Result</h2>
  <p id="result-reason" role="status">{result?.reason ?? ""}</p>
  <textarea
    readonly
    class="text-area"
    aria-label="Dictation result"
    aria-describedby="result-reason"
    value={result?.text ?? ""}
  ></textarea>
  <div class="controls">
    <button
      class="btn btn-primary"
      onclick={copyText}
      disabled={loadStatus !== "ready" || copyStatus === "copying" || closeStatus === "closing"}
    >
      {copyStatus === "copied" ? "Copied!" : copyStatus === "copying" ? "Copying…" : "Copy"}
    </button>
    <button
      class="btn btn-secondary"
      onclick={closeWindow}
      disabled={closeStatus === "closing"}
    >
      Close
    </button>
  </div>
  {#if closeStatus === "failed"}
    <div class="error" role="alert">Could not close the window. Try Close again.</div>
  {/if}
  {#if copyStatus === "failed"}
    <div class="error" role="alert">Could not copy the text. Try Copy again.</div>
  {/if}
  {#if loadStatus === "failed"}
    <div class="error" role="alert">
      Could not load the latest result. {result ? "The previous text is still shown." : ""}
      <button class="btn btn-small" onclick={loadText}>Retry</button>
    </div>
  {/if}
  {#if listenFailed}
    <div class="error" role="alert">Close this window before the next dictation to get new results.</div>
  {/if}
  <div class="auto-close">
    <label>
      <input
        type="checkbox"
        checked={autoClose}
        disabled={closeStatus === "closing"}
        onchange={handleAutoCloseChange}
      />
      Auto-close after {autoClose && loadStatus === "ready" ? countdown : AUTO_CLOSE_SECONDS}s
    </label>
  </div>
</div>

<style>
  .result {
    font-family: -apple-system, system-ui, "Segoe UI", sans-serif;
    padding: 16px;
    display: flex;
    flex-direction: column;
    min-height: 100vh;
    box-sizing: border-box;
  }

  h2 {
    font-size: 16px;
    font-weight: 600;
    margin: 0 0 8px;
  }

  #result-reason {
    margin: 0 0 10px;
    font-size: 13px;
    line-height: 1.4;
    color: var(--muted);
    overflow-wrap: anywhere;
  }

  .text-area {
    flex: 1 1 auto;
    min-height: 5em;
    width: 100%;
    resize: none;
    border: 1px solid var(--border);
    border-radius: 4px;
    padding: 10px;
    font-size: 14px;
    line-height: 1.5;
    font-family: inherit;
    background: var(--field);
    box-sizing: border-box;
    color: var(--text);
  }

  .controls {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin-top: 12px;
  }

  .auto-close {
    margin-top: 8px;
    font-size: 13px;
    color: var(--muted);
  }

  .auto-close label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }

  .error {
    margin-top: 8px;
    padding: 6px 10px;
    background: var(--error-bg);
    color: var(--error);
    border: 1px solid var(--error);
    border-radius: 4px;
    font-size: 13px;
    line-height: 1.4;
  }

  @media (max-height: 240px) {
    .result {
      padding: 10px 12px;
    }

    h2 {
      margin-bottom: 6px;
    }

    .text-area {
      padding: 6px 8px;
    }

    .controls {
      margin-top: 8px;
    }
  }
</style>
