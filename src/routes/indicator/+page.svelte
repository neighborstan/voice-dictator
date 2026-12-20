<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";

  const titles = {
    startup: "Voice Dictator",
    recording: "Recording",
    transcribing: "Transcribing audio",
    enhancing: "Editing text",
    pasting: "Preparing to paste",
    pasteSent: "Paste command sent",
    result: "Text ready",
    clipboard: "Copied to clipboard",
    cancelled: "Processing cancelled",
  };
  type Stage = { kind: keyof typeof titles } | { kind: "error"; title: string; hint: string };
  type Frame = { revision: number; stage: Stage | null; elapsedMs: number };

  const hints: Partial<Record<Stage["kind"], string>> = {
    startup: "Running in the system tray",
    result: "Select Copy in the result window",
    clipboard: "Press Ctrl+V to paste",
  };

  let stage = $state<Stage | null>(null);
  let seconds = $state(0);

  function clock(total: number) {
    const pad = (n: number) => String(n).padStart(2, "0");
    return pad(Math.floor(total / 60)) + ":" + pad(total % 60);
  }

  onMount(() => {
    let disposed = false;
    let revision = 0;
    let timer: ReturnType<typeof setInterval> | undefined;

    function update(frame: Frame) {
      if (disposed || frame.revision <= revision) return;
      clearInterval(timer);
      stage = frame.stage;
      revision = frame.revision;
      if (stage?.kind === "recording") {
        const start = performance.now() - frame.elapsedMs;
        const tick = () => (seconds = Math.floor((performance.now() - start) / 1000));
        tick();
        timer = setInterval(tick, 250);
      }
    }

    // Rust хранит последний этап, пока WebView загружается.
    const subscription = listen<Frame>("indicator-changed", ({ payload }) => update(payload));
    void subscription
      .then(() => {
        if (!disposed) return invoke("get_indicator");
      })
      .catch(() => console.warn("Could not initialise the dictation indicator."));

    return () => {
      disposed = true;
      clearInterval(timer);
      void subscription.then((unlisten) => unlisten()).catch(() => {});
    };
  });
</script>

<div role="status" aria-atomic="true">
  {#if stage}
    <div class="panel" data-stage={stage.kind}>
      <div class="symbol" aria-hidden="true">
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor"
          stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          {#if stage.kind === "recording" || stage.kind === "startup"}
            <rect x="9" y="2" width="6" height="13" rx="3" />
            <path d="M5 10v2a7 7 0 0 0 14 0v-2m-7 9v3" />
          {:else if stage.kind === "pasteSent"}
            <path d="m4 12 5 5L20 6" />
          {:else if stage.kind === "clipboard" || stage.kind === "result"}
            <rect x="8" y="8" width="13" height="13" rx="3" />
            <path d="M16 5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2" />
          {:else if stage.kind === "cancelled"}
            <path d="M6 6l12 12M18 6 6 18" />
          {:else if stage.kind === "error"}
            <circle cx="12" cy="12" r="9" />
            <path d="M12 7v6m0 4h.01" />
          {:else}
            <circle cx="12" cy="12" r="9" opacity=".22" />
            <path class="spinner" d="M12 3a9 9 0 0 1 9 9" />
          {/if}
        </svg>
      </div>
      <div>
        <strong>{stage.kind === "error" ? stage.title : titles[stage.kind]}</strong>
        {#if stage.kind === "error"}
          <span>{stage.hint}</span>
        {:else if hints[stage.kind]}
          <span>{hints[stage.kind]}</span>
        {/if}
      </div>
      {#if stage.kind === "recording"}
        <span class="time" aria-hidden="true">{clock(seconds)}</span>
      {/if}
    </div>
  {/if}
</div>

<style>
  :global(html), :global(body) {
    background: transparent;
    margin: 0;
    overflow: hidden;
    pointer-events: none;
    user-select: none;
  }

  [role="status"] {
    display: grid;
    place-items: center;
    height: 100vh;
    font: 13px/1.35 "Segoe UI", system-ui, sans-serif;
  }

  .panel {
    --accent: #94c8ff;
    display: flex;
    align-items: center;
    gap: 12px;
    box-sizing: border-box;
    padding: 8px 18px 8px 12px;
    min-width: 220px;
    max-width: calc(100vw - 22px);
    min-height: 54px;
    color: #f7faff;
    background: rgb(23 28 36 / 96%);
    border: 1px solid rgb(255 255 255 / 17%);
    border-radius: 17px;
    box-shadow: 0 3px 10px rgb(0 0 0 / 26%);
  }

  [data-stage="recording"] { --accent: #ff858d; }
  [data-stage="pasteSent"], [data-stage="clipboard"] { --accent: #80e5b3; }
  [data-stage="cancelled"] { --accent: #c1ccdc; }
  [data-stage="error"] { --accent: #ffc372; }

  .symbol {
    display: grid;
    place-items: center;
    flex-shrink: 0;
    width: 34px;
    height: 34px;
    border-radius: 50%;
    background: color-mix(in srgb, var(--accent) 15%, transparent);
    color: var(--accent);
  }

  strong {
    display: block;
    font-size: 14px;
    font-weight: 600;
  }

  span {
    display: block;
    color: #c6d2e2;
  }

  .time {
    margin-left: auto;
    color: var(--accent);
    font-size: 15px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }

  @media (prefers-reduced-motion: no-preference) {
    .spinner {
      transform-origin: center;
      animation: spin 900ms linear infinite;
    }
  }

  @keyframes spin {
    to { transform: rotate(360deg); }
  }
</style>
