<script lang="ts">
  import { config } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import Result from "$lib/Result.svelte";
  import Appearance from "$lib/workspace/Appearance.svelte";

  let result: Result;
  const ru = $derived($config.ui_language === "ru");
  const closeLabel = $derived(ru ? "Закрыть" : "Close");
</script>

<svelte:head>
  <title>Voice Dictator - {ru ? "Результат" : "Result"}</title>
</svelte:head>

<svelte:window
  onkeydown={(event) => {
    if (event.key === "Escape" && !event.defaultPrevented) void result.closeWindow();
  }}
/>

<main>
  <header data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      <img src="/rhythm.svg" alt="" width="24" height="24" draggable="false" />
      <span><strong>Voice</strong> Dictator</span>
    </div>
    <Appearance />
    <div class="title-keys">
      <button type="button" data-act="close" title={closeLabel} aria-label={closeLabel} onclick={() => result.closeWindow()}>
        <Icon name="x" size={17} />
      </button>
    </div>
  </header>
  <Result {ru} manual bind:this={result} />
</main>

<style>
  main {
    display: flex;
    flex-direction: column;
    height: 100vh;
    padding: 0 14px 10px;
    background: var(--canvas);
    border: 1px solid var(--edge);
    border-radius: var(--outer-radius);
    box-shadow: var(--lift);
  }

  header, .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    user-select: none;
  }

  header {
    min-height: 53px;
    padding: 0 2px;
  }

  .brand { margin-right: auto; font-size: 15px; letter-spacing: -.3px; }
  .brand > * { pointer-events: none; }
  .brand img { box-shadow: var(--lift); border-radius: var(--control-radius); }

  @media (max-width: 360px) {
    main { padding-inline: 8px; }
    .brand span { display: none; }
  }
  @media (pointer: coarse) and (max-width: 250px) {
    .brand { display: none; }
    header { gap: 4px; justify-content: space-between; }
  }
</style>
