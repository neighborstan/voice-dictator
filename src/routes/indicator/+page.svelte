<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import Toast, { type Stage } from "./Toast.svelte";

  type Frame = {
    revision: number;
    stage: Stage | null;
    elapsedMs: number;
    language: string;
    theme: string;
    hiddenIcon: boolean;
    tip: number | null;
  };

  let frame = $state<Frame>();
  let seconds = $state(0);

  onMount(() => {
    let disposed = false;
    let timer: ReturnType<typeof setInterval> | undefined;
    function update(next: Frame) {
      // Та же ревизия возможна при переключении языка или темы.
      if (disposed || next.revision < (frame?.revision ?? 0)) return;
      clearInterval(timer);
      document.documentElement.lang = next.language;
      document.documentElement.dataset.theme = next.theme;
      frame = next;
      seconds = Math.floor(next.elapsedMs / 1000);
      if (next.stage?.kind === "recording") {
        const start = performance.now() - next.elapsedMs;
        timer = setInterval(() => {
          seconds = Math.floor((performance.now() - start) / 1000);
        }, 200);
      }
    }

    const subscription = listen<Frame>("indicator-changed", ({ payload }) => update(payload));
    void subscription
      .then(() => { if (!disposed) return invoke("get_indicator"); })
      .catch(() => console.warn("Could not initialise the dictation indicator"));

    return () => {
      disposed = true;
      clearInterval(timer);
      void subscription.then((unlisten) => unlisten()).catch(() => {});
    };
  });
</script>

<div role="status" aria-atomic="true">
  {#if frame?.stage}
    <Toast revision={frame.revision} stage={frame.stage} language={frame.language} {seconds}
      hiddenIcon={frame.hiddenIcon} tip={frame.tip} />
  {/if}
</div>

<style>
  :global(html), :global(body) {
    background: transparent;
    margin: 0;
    overflow: hidden;
    pointer-events: none;
  }

  [role="status"] {
    display: grid;
    place-items: center;
    height: 100vh;
  }
</style>
