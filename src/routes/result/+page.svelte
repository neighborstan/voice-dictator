<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";

  const AUTO_CLOSE_SECONDS = 10;

  let text = $state("");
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
    copyStatus = "idle";
    loadStatus = "loading";

    const result = await invoke<string | null>("get_result_text").catch(() => null);
    // Новая диктовка могла прийти до ответа на предыдущий запрос.
    if (disposed || request !== revision) return;
    if (!result) {
      loadStatus = "failed";
      return;
    }

    text = result;
    loadStatus = "ready";
    resetCountdown();
  }

  function resetCountdown() {
    stopTimer();
    countdown = AUTO_CLOSE_SECONDS;
    if (!autoClose || loadStatus !== "ready" || closeStatus === "closing") return;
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
    if (!text || loadStatus === "loading" || copyStatus === "copying") return;
    const request = revision;
    clearTimeout(copyTimer);
    copyStatus = "copying";
    try {
      await invoke("copy_to_clipboard", { text });
      if (disposed || request !== revision) return;
      copyStatus = "copied";
      copyTimer = setTimeout(() => {
        copyStatus = "idle";
      }, 2000);
    } catch {
      if (!disposed && request === revision) copyStatus = "failed";
    }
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
  <textarea readonly class="text-area" aria-label="Dictation result" value={text}></textarea>
  <div class="controls">
    <button
      class="btn btn-primary"
      onclick={copyText}
      disabled={!text || loadStatus === "loading" || copyStatus === "copying"}
    >
      {copyStatus === "copied" ? "Copied!" : "Copy"}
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
      Could not load the latest result. {text ? "The previous text is still shown." : ""}
      <button onclick={loadText}>Retry</button>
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
    height: 100vh;
    box-sizing: border-box;
  }

  h2 {
    font-size: 16px;
    font-weight: 600;
    margin: 0 0 12px;
    color: #333;
  }

  .text-area {
    flex: 1;
    width: 100%;
    resize: none;
    border: 1px solid #ccc;
    border-radius: 4px;
    padding: 10px;
    font-size: 14px;
    line-height: 1.5;
    font-family: inherit;
    background: #fafafa;
    box-sizing: border-box;
    color: #333;
  }

  .text-area:focus {
    outline: none;
    border-color: #4a9eff;
    box-shadow: 0 0 0 2px rgba(74, 158, 255, 0.2);
  }

  .controls {
    display: flex;
    gap: 8px;
    margin-top: 12px;
  }

  .auto-close {
    margin-top: 8px;
    font-size: 12px;
    color: #888;
  }

  .auto-close label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }

  .btn {
    padding: 8px 16px;
    border: 1px solid transparent;
    border-radius: 4px;
    cursor: pointer;
    font-size: 13px;
    font-weight: 500;
    transition: background 0.15s;
  }

  .btn-primary {
    background: #4a9eff;
    color: white;
  }

  .btn-primary:hover {
    background: #3a8eef;
  }

  .btn-secondary {
    background: #f0f0f0;
    color: #333;
    border-color: #ccc;
  }

  .btn-secondary:hover {
    background: #e4e4e4;
  }

  .error {
    margin-top: 8px;
    padding: 6px 10px;
    background: #fff0f0;
    color: #c00;
    border: 1px solid #fcc;
    border-radius: 4px;
    font-size: 12px;
  }
</style>
