<script lang="ts">
  import { onMount } from "svelte";
  import { isTauri } from "@tauri-apps/api/core";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { config, formatTime, speechLanguage } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import Appearance from "./Appearance.svelte";

  let { title, home, meta, back, onerror }: {
    title: string;
    home: boolean;
    meta: { elapsed_ms?: number; language?: string } | null;
    back?: () => void;
    onerror: (message: string) => void;
  } = $props();

  const ru = $derived($config.ui_language === "ru");
  let maximized = $state(false);
  const zoomLabel = $derived(maximized
    ? (ru ? "Обычный размер" : "Restore")
    : (ru ? "Развернуть" : "Maximize"));
  const hideLabel = $derived(ru ? "Скрыть в трее" : "Hide in tray");
  const closeLabel = $derived(ru ? "Скрыть в трее" : "Close to tray");
  const backLabel = $derived(meta
    ? (ru ? "Назад к диктовке" : "Back to dictation")
    : (ru ? "Назад без сохранения" : "Back without saving"));

  async function checkSize() {
    maximized = await getCurrentWindow().isMaximized().catch(() => maximized);
  }

  onMount(() => {
    if (!isTauri()) return;
    void checkSize();
    const listener = getCurrentWindow().onResized(checkSize).catch(() => null);
    return () => { void listener.then((remove) => remove?.()); };
  });

  async function windowAction(action: "hide" | "zoom") {
    try {
      const current = getCurrentWindow();
      if (action === "hide") await current.hide();
      else {
        await current.toggleMaximize();
        await checkSize();
      }
    } catch {
      onerror(ru ? "Не удалось изменить состояние окна" : "Could not update window");
    }
  }
</script>

<header data-tauri-drag-region>
  <div class="heading" data-tauri-drag-region>
    {#if back}
      <button type="button" class="icon" data-act="back" title={backLabel} aria-label={backLabel} onclick={back}>
        <Icon name="back" />
      </button>
    {/if}
    <h1 data-tauri-drag-region aria-live="polite">{title}</h1>
  </div>
  <div class="tools" data-tauri-drag-region>
    {#if home}
      {#if meta}
        {#if meta.elapsed_ms !== undefined}
          <span class="status">
            <Icon name="timer" size={16} />
            {formatTime(meta.elapsed_ms)}
            {#if meta.language}
              {@const language = speechLanguage(meta.language, $config.ui_language)}
              <span class="language">· {language.length > 14 ? meta.language : language}</span>
            {/if}
          </span>
        {/if}
      {:else}
        <span class="status"><i></i>{ru ? "Работает в трее" : "Running in tray"}</span>
      {/if}
    {/if}
    <Appearance {onerror} />
    <div class="title-keys">
      <button type="button" data-act="hide" title={hideLabel} aria-label={hideLabel} onclick={() => windowAction("hide")}>
        <Icon name="min" size={15} />
      </button>
      <button type="button" data-act="expand" title={zoomLabel} aria-label={zoomLabel} onclick={() => windowAction("zoom")}>
        <Icon name={maximized ? "shrink" : "box"} size={15} />
      </button>
      <button type="button" data-act="close" title={closeLabel} aria-label={closeLabel} onclick={() => windowAction("hide")}>
        <Icon name="x" size={17} />
      </button>
    </div>
  </div>
</header>

<style>
  header, .heading, .tools, .status {
    display: flex;
    align-items: center;
    gap: 11px;
  }
  header {
    justify-content: space-between;
    min-height: var(--title-height);
    padding-block: 8px;
    flex: none;
    user-select: none;
  }
  .heading { min-width: 0; }
  .tools { flex: none; max-width: 100%; flex-wrap: wrap; justify-content: flex-end; }
  .status {
    gap: 8px;
    color: var(--sub);
    pointer-events: none;
    font: 500 12px/18px var(--font);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .status i { width: 7px; height: 7px; background: var(--ok); border-radius: 3px; }
  .language { max-width: 110px; overflow: hidden; text-overflow: ellipsis; }

  @container content (max-width: 570px) {
    .status { display: none; }
    header, .heading, .tools { gap: 7px; }
    h1 { font-size: 17px; line-height: 22px; }
  }
  @container content (max-width: 405px) {
    header { flex-wrap: wrap; }
    .tools { margin-inline-start: auto; }
  }
  @media (pointer: coarse) {
    header { flex-wrap: wrap; }
    .tools { margin-inline-start: auto; }
    @container content (max-width: 270px) {
      header .tools :global(button) { width: 32px; }
    }
  }
</style>
