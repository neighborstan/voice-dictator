<script lang="ts">
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import { formatTime, session, speechLanguage } from "./app";
  import Icon from "./Icon.svelte";
  import { compareText } from "./results/compare";
  import { editingWarning, manualNotice } from "./results/messages";

  type Version = "original" | "edited";
  type View = Version | "both";
  type Payload = {
    id: number;
    original: string;
    edited: string | null;
    reason: string | null;
    warning: string | null;
    elapsed_ms: number;
    language: string;
  };
  type Entry = { value: Payload; copied: boolean };
  type Props = {
    ru: boolean;
    manual?: boolean;
    visible?: boolean;
    onrecord?: () => Promise<number | undefined>;
    onresult?: (meta: { elapsed_ms?: number; language?: string }) => void;
  };

  let { ru, manual = false, visible = true, onrecord, onresult }: Props = $props();

  let shown = $state<Entry | null>(null);
  let other = $state<Entry | null>(null);
  let latestId = $state<number | null>(null);
  let view = $state<View>("original");
  let highlight = $state(true);
  let load = $state<"loading" | "ready" | "failed">("loading");
  let copy = $state<{ version: Version; status: "copying" | "copied" | "failed" } | null>(null);
  let close = $state<"idle" | "closing" | "failed">("idle");
  let noUpdates = $state(false);
  let starting = $state(false);
  let confirmation = $state<HTMLDialogElement>();
  let revision = 0;
  let expectedId: number | undefined;
  let disposed = false;
  let clearCopy: ReturnType<typeof setTimeout> | undefined;

  const data = $derived(shown?.value);
  const versions = $derived(!!data?.edited && data.original !== data.edited);
  const notice = $derived(data?.reason ? manualNotice(data.reason, ru) : null);
  const both = $derived(versions && view === "both");
  const parts = $derived(both && data?.edited ? compareText(data.original, data.edited) : null);
  const copying = $derived(copy?.status === "copying");
  const busy = $derived(starting || copying || close === "closing");
  const previous = $derived(data && data.id !== latestId);

  // A shortcut or tray action can navigate away while the modal is open.
  // A hidden modal would still block the recording controls.
  $effect(() => {
    if (!visible) confirmation?.close();
  });

  function t(en: string, russian: string) {
    return ru ? russian : en;
  }

  function announce() {
    onresult?.({ elapsed_ms: data?.elapsed_ms, language: data?.language });
  }

  function show(entry: Entry) {
    other = shown;
    shown = entry;
    view = versions ? (manual ? "edited" : "both") : "original";
    if (!copying) copy = null;
    announce();
  }

  async function loadResult(required: boolean) {
    if (disposed) return;
    const request = ++revision;
    const expectText = required || manual || !!shown || load === "failed";
    load = "loading";
    if (!copying) copy = null;
    const next = await invoke<Payload | null>("get_result_text", {
      visibleId: data?.id ?? null,
    }).catch(() => null);
    if (disposed || request !== revision) return;
    if (!next?.original) {
      // The main window also mounts before the first recording.
      if (expectText) {
        load = "failed";
        announce();
      } else {
        load = "ready";
      }
      return;
    }

    load = "ready";
    latestId = next.id;
    if (data?.id === next.id || other?.value.id === next.id) return;
    const entry = { value: next, copied: false };
    if (!shown || next.id === expectedId) {
      show(entry);
    } else {
      // Preserve the text and selection while the user is still reading it.
      other = entry;
      announce();
    }
    expectedId = undefined;
    confirmation?.close();
  }

  async function copyVersion(version: Version) {
    if (!shown || busy || load !== "ready" || latestId === null) return;
    clearTimeout(clearCopy);
    const request = revision;
    const entry = shown;
    copy = { version, status: "copying" };
    // Only the backend holds the canonical strings for clipboard writes.
    const outcome = await invoke<void>("copy_to_clipboard", {
      id: entry.value.id,
      version,
      latestId,
    }).then(
      () => "copied" as const,
      (error: unknown) => error === "Result unavailable" ? "stale" as const : "failed" as const,
    );
    if (disposed) return;
    if (request !== revision || shown !== entry) {
      copy = null;
      return;
    }
    if (outcome === "stale") {
      copy = null;
      await loadResult(true);
      return;
    }
    copy = { version, status: outcome };
    if (outcome === "copied") {
      entry.copied = true;
      clearCopy = setTimeout(() => { copy = null; }, 2000);
    }
  }

  export async function closeWindow() {
    if (!manual || disposed || busy) return;
    close = "closing";
    try {
      await getCurrentWindow().close();
    } catch {
      if (!disposed) close = "failed";
    }
  }

  async function record() {
    confirmation?.close();
    if (!onrecord || busy) return;
    starting = true;
    try {
      expectedId = await onrecord();
    } finally {
      starting = false;
    }
  }

  export async function startRecording() {
    if (!onrecord || busy) return;
    if ((shown && !shown.copied) || (previous && !other?.copied)) {
      announce();
      await tick();
      if (!disposed && visible && confirmation && !confirmation.open) confirmation.showModal();
      return;
    }
    await record();
  }

  function selectText(version: Version) {
    const field = document.getElementById("text-" + version);
    field?.focus();
    if (field) document.getSelection()?.selectAllChildren(field);
  }

  function selectShortcut(event: KeyboardEvent, version: Version) {
    if ((event.ctrlKey || event.metaKey) && event.code === "KeyA" && !event.altKey) {
      event.preventDefault();
      selectText(version);
    }
  }

  onMount(() => {
    let stopWatching: (() => void) | undefined;
    const refresh = () => {
      if (load !== "loading" && !copying) void loadResult(false);
    };
    // Listen before the first read so a result cannot arrive in the gap.
    const subscription = listen("result-updated", () => void loadResult(true)).catch(() => {
      if (disposed) return;
      noUpdates = true;
      window.addEventListener("focus", refresh);
      // If the listener failed before the first recording, the hidden
      // workspace panel has no visible refresh button yet.
      if (!manual) {
        let lastIdle: number | undefined;
        stopWatching = session.subscribe(({ id, stage }) => {
          if (stage === "idle" && lastIdle !== id) {
            lastIdle = id;
            refresh();
          }
        });
      }
    });
    void subscription.then(() => loadResult(false));
    return () => {
      disposed = true;
      clearTimeout(clearCopy);
      window.removeEventListener("focus", refresh);
      stopWatching?.();
      void subscription.then((off) => off?.()).catch(() => {});
    };
  });
</script>

{#snippet copyButton(version: Version, full = false)}
  {@const state = copy?.version === version ? copy.status : null}
  {@const name = state === "copying" ? t("Copying…", "Копирую…")
    : state === "copied" ? t("Copied", "Скопировано")
    : state === "failed" ? t("Retry", "Повторить") : t("Copy", "Копировать")}
  {@const label = state ? name : version === "original"
    ? t("Copy original", "Скопировать оригинал")
    : t("Copy edited text", "Скопировать правку")}
  <button
    class="copy-key"
    class:action={full}
    data-state={state}
    disabled={load !== "ready" || busy}
    title={label}
    aria-label={label}
    onmousedown={(event) => event.preventDefault()}
    onclick={() => copyVersion(version)}
  >
    <Icon name={state === "copied" ? "check" : state === "failed" ? "reset" : "copy"} size={15} />
    <span>{name}</span>
  </button>
{/snippet}

{#snippet pane(version: Version)}
  {@const title = version === "original" ? t("Original", "Оригинал") : t("Edited", "После правки")}
  {@const selectionLabel = t("Select all", "Выделить весь текст")}
  <section class="leaf" class:edited={version === "edited"} aria-label={title}>
    <div class="leaf-top">
      <h3>
        <Icon name={version === "original" ? "outline" : "sparkle"} size={16} />
        {title}
      </h3>
      {#if manual && !both}
        <button class="icon" title={selectionLabel} aria-label={selectionLabel} onclick={() => selectText(version)}>
          <Icon name="select" size={16} />
        </button>
      {:else}
        {@render copyButton(version)}
      {/if}
    </div>
    <div
      class="paper-text"
      lang={data?.language === "auto" ? undefined : data?.language}
      dir="auto"
      id={"text-" + version}
      role="textbox"
      aria-readonly="true"
      aria-multiline="true"
      aria-label={title}
      tabindex="0"
      onkeydown={(event) => selectShortcut(event, version)}
    >
      {#if parts && highlight}
        {#each parts[version] as part}
          {#if part.changed}<mark>{part.text}</mark>{:else}{part.text}{/if}
        {/each}
      {:else}
        {data?.[version] ?? ""}
      {/if}
    </div>
  </section>
{/snippet}

{#snippet versionButton(which: View, symbol: string, label: string)}
  <button title={label} aria-label={label} aria-pressed={view === which} onclick={() => (view = which)}>
    <Icon name={symbol} size={16} />
    <span>{label}</span>
  </button>
{/snippet}

<div class="result-panel">
  {#if load === "failed" || noUpdates}
    <div class="notice error" role="alert">
      <Icon name="circledX" />
      <div>
        <strong>{load === "failed"
          ? t("Could not load the latest result", "Не удалось загрузить результат")
          : t("Automatic updates unavailable", "Обновления недоступны")}</strong>
        {#if load === "failed" && shown}
          <p>{t("Showing the previous recording", "Показана предыдущая запись")}</p>
        {/if}
      </div>
      <button class="extra" onclick={() => loadResult(true)} disabled={busy || load === "loading"}>
        <Icon name="reset" size={15} />
        {load === "failed" ? t("Retry", "Повторить") : t("Refresh", "Обновить")}
      </button>
    </div>
  {/if}
  {#if close === "failed"}
    <div class="notice error" role="alert">
      <Icon name="circledX" />
      <strong>{t("Could not close the window", "Не удалось закрыть окно")}</strong>
    </div>
  {/if}
  {#if other && load === "ready"}
    <div class="notice info" role="status">
      <Icon name="files" />
      <strong>{previous ? t("New recording ready", "Есть новая запись") : t("Latest recording", "Последняя запись")}</strong>
      <button class="extra" disabled={busy} onclick={() => other && show(other)}>
        <Icon name={previous ? "right" : "back"} size={15} />
        {previous ? t("View new", "Показать новую") : t("Previous", "К предыдущей")}
      </button>
    </div>
  {/if}
  {#if data}
    {#if notice}
      <div class="notice" class:info={notice.icon === "info"} role="status">
        <Icon name={notice.icon} />
        <div>
          <strong>{notice.title}</strong>
          <p>{notice.help}</p>
          {#if data.warning}
            <p class="warning">{editingWarning(data.warning, ru)}</p>
          {/if}
        </div>
      </div>
    {:else if data.warning}
      <div class="notice" role="status">
        <Icon name="warn" />
        <div>
          <strong>{editingWarning(data.warning, ru)}</strong>
          <p>{t("Showing the complete original", "Показан полный оригинал")}</p>
        </div>
      </div>
    {/if}
    {#if versions}
      <div class="review-bar">
        <div class="versions" role="group" aria-label={t("Text version", "Вариант текста")}>
          {@render versionButton("original", "outline", t("Original", "Оригинал"))}
          {@render versionButton("edited", "sparkle", t("Edited", "Правка"))}
          {@render versionButton("both", "split", t("Compare", "Сравнение"))}
        </div>
        {#if both}
          {@const label = t("Highlight changes", "Подсветить изменения")}
          <button
            class="highlight"
            title={label}
            aria-label={label}
            aria-pressed={highlight}
            onclick={() => (highlight = !highlight)}
          >
            <Icon name="highlight" size={16} />
            <span>{t("Highlight", "Подсветка")}</span>
          </button>
        {/if}
      </div>
    {:else if !data.warning}
      <div class="solo">
        <Icon name={data.edited ? "checked" : "info"} size={16} />
        {data.edited ? t("No changes needed", "Текст не изменился")
          : t("Text editing is off", "Правка текста отключена")}
      </div>
    {/if}
    {#key data.id}
      <div class="sheet" class:both>
        {#if view !== "edited"}{@render pane("original")}{/if}
        {#if view !== "original"}{@render pane("edited")}{/if}
      </div>
    {/key}
  {:else}
    <div class="placeholder" role="status">
      {#if load === "loading"}
        <Icon name="files" size={26} />
        {t("Loading text…", "Загрузка текста…")}
      {/if}
    </div>
  {/if}

  <footer>
    <span role="status" class="status">
      {#if close === "closing"}
        {t("Closing…", "Закрытие…")}
      {:else if copy?.status === "failed"}
        <Icon name="warn" size={16} />
        {t("Copy failed", "Ошибка копирования")}
      {:else if copying}
        {t("Copying…", "Копирование…")}
      {:else if copy?.status === "copied"}
        <Icon name="checked" size={16} />
        {copy.version === "edited" ? t("Edited text copied", "Правка скопирована") : t("Original copied", "Оригинал скопирован")}
      {:else if load === "failed" || previous}
        <Icon name="info" size={16} />
        {data ? t("Previous text", "Предыдущий текст") : t("No text", "Нет текста")}
      {:else if data && manual}
        <Icon name="timer" size={16} />
        {@const language = speechLanguage(data.language, ru ? "ru" : "en")}
        <span title={language}>
          {formatTime(data.elapsed_ms)} · {language.length > 14 ? data.language : language}
        </span>
      {:else if data}
        <Icon name="checked" size={16} />
        {data.warning ? t("Original available", "Оригинал доступен") : t("Text ready", "Текст готов")}
      {/if}
    </span>
    {#if manual}
      <div class="pair">
        <button class="action" data-act="cancel" disabled={busy} onclick={closeWindow}>
          <Icon name="x" size={16} />
          {t("Close", "Закрыть")}
        </button>
        {#if data && view !== "both"}{@render copyButton(view, true)}{/if}
      </div>
    {:else}
      <button class="action primary" disabled={busy} onclick={startRecording}>
        <Icon name="mic" size={16} />
        {t("New recording", "Новая запись")}
      </button>
    {/if}
  </footer>

  {#if !manual}
    <dialog bind:this={confirmation} aria-labelledby="confirm-title" aria-describedby="confirm-detail">
      <h2 id="confirm-title">{t("Start a new recording?", "Начать новую запись?")}</h2>
      <p id="confirm-detail">{t("The new result will replace the current text", "Новый результат заменит текущий текст")}</p>
      <div class="pair">
        <button class="action" data-act="cancel" onclick={() => confirmation?.close()}>
          <Icon name="back" size={16} />
          {t("Keep text", "Оставить")}
        </button>
        <button class="action" onclick={record}>
          <Icon name="mic" size={16} />
          {t("Record", "Записать")}
        </button>
      </div>
    </dialog>
  {/if}
</div>

<style>
  .result-panel {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 11px;
    min-width: 0;
    min-height: 0;
    height: 100%;
    overflow-y: auto;
    container-type: inline-size;
    padding: 0 2px 4px;
  }

  .review-bar, .leaf-top, footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .versions {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 3px;
    width: 360px;
    max-width: 100%;
    padding: 3px;
    background: var(--well);
    box-shadow: var(--push);
    border-radius: var(--panel-radius);
  }

  .versions button {
    min-height: 30px;
    gap: 6px;
    padding: 5px 4px;
    line-height: 18px;
    white-space: nowrap;
    letter-spacing: -.08px;
  }

  .versions button[aria-pressed="true"] {
    background: var(--bevel), var(--face);
    box-shadow: var(--lift);
    font-weight: 650;
  }

  .highlight {
    flex: none;
    width: 116px;
    gap: 5px;
    padding: 5px;
    font: 500 12px/16px var(--font);
    background: var(--cap);
    color: var(--sub);
  }

  .highlight[aria-pressed="true"] {
    color: var(--lilac);
    box-shadow: var(--push);
    background-color: var(--well);
  }

  .solo, .status, h3 {
    display: flex;
    align-items: center;
    gap: 7px;
    font: 500 13px/18px var(--font);
    color: var(--sub);
  }

  .solo { min-height: 26px; }
  .status { font-size: 12.5px; overflow-wrap: anywhere; }
  .status :global([data-glyph="warn"]) { color: var(--peach); }
  .status :global([data-glyph="checked"]), .solo :global([data-glyph="checked"]) { color: var(--ok); }

  .versions :global([data-glyph="split"]) { color: var(--lilac); }
  .versions :global([data-glyph="sparkle"]) { color: var(--ok); }
  .versions :global([data-glyph="outline"]), .leaf-top :global([data-glyph="outline"]),
  .extra :global(svg), .solo :global(svg), .copy-key :global(svg) { color: var(--cyan); }

  .sheet {
    display: grid;
    min-height: 0;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    gap: 12px;
    flex: 1 0 126px;
  }

  .sheet.both { grid-template-columns: repeat(2, minmax(0, 1fr)); }

  .leaf, .placeholder {
    display: flex;
    flex-direction: column;
    gap: 12px;
    min-width: 0;
    min-height: 0;
    padding: 12px 15px 16px;
    background: color-mix(in srgb, var(--well), light-dark(#fff, #485562) 23%);
    box-shadow: var(--sink);
    border-radius: var(--panel-radius);
  }

  .placeholder { flex: 1; align-items: center; justify-content: center; color: var(--sub); }
  .leaf-top { gap: 6px; min-height: 30px; }
  .leaf-top button.icon { width: 26px; height: 26px; min-height: 26px; }
  .leaf-top h3 { font-weight: 600; letter-spacing: -.08px; color: var(--ink); }
  .edited .leaf-top h3 { color: var(--ok); }

  .leaf-top .copy-key, .extra {
    flex: none;
    gap: 5px;
    min-height: 29px;
    padding: 5px 8px;
    font: 550 12px/18px var(--font);
    white-space: nowrap;
    box-shadow: var(--lift);
    background: var(--bevel), var(--face);
  }

  .leaf-top .copy-key { width: 124px; }
  .leaf-top .copy-key:enabled:hover, .extra:enabled:hover { background-color: var(--face-hi); }
  .leaf-top .copy-key:enabled:active, .extra:enabled:active, .versions button:active { box-shadow: var(--push); }
  .copy-key[data-state="copied"], .copy-key[data-state="copied"] :global(svg) { color: var(--ok); }
  .copy-key[data-state="failed"] :global(svg) { color: var(--peach); }

  .paper-text {
    flex: 1;
    min-height: 0;
    overflow: auto;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    font: 400 15px/1.53 var(--font);
    letter-spacing: -.04px;
    user-select: text;
    cursor: text;
  }

  .paper-text::selection, mark::selection {
    background: light-dark(#234d82, #99d8ff);
    color: light-dark(white, #122430);
  }

  mark {
    -webkit-box-decoration-break: clone;
    box-decoration-break: clone;
    background: light-dark(#ffe3b6, #674823);
    color: light-dark(#452805, #ffedce);
    text-decoration: underline dotted var(--yellow) 1px;
    text-underline-offset: 3px;
  }

  .edited mark {
    background: light-dark(#bdebdc, #155646);
    color: light-dark(#063d33, #d4fff0);
    text-decoration: underline solid var(--ok) 1px;
  }

  .notice {
    --flag: var(--yellow);
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 11px;
    border-radius: var(--panel-radius);
    box-shadow: var(--push);
    background: color-mix(in srgb, var(--flag) 6%, var(--well));
  }

  .notice.info { --flag: var(--cyan); }
  .notice.error { --flag: var(--peach); }
  .notice > :global(svg) { color: var(--flag); }
  .notice strong { display: block; font: 600 13.5px/19px var(--font); text-wrap: pretty; }
  .notice p { margin-top: 2px; font-size: 12.5px; line-height: 18px; color: var(--sub); }
  .notice .warning { color: var(--yellow); }
  .extra { margin-inline-start: auto; }
  footer .pair { --pair: 132px; flex: none; max-width: 100%; flex-wrap: wrap; }
  footer .pair button { flex-grow: 1; }
  footer .primary { flex: none; min-width: min(150px, 100%); }

  dialog {
    max-width: min(390px, 94vw);
    padding: 20px;
    background: var(--canvas);
    color: var(--ink);
    box-shadow: var(--float);
    border: 1px solid var(--edge);
    border-radius: var(--outer-radius);
  }

  dialog::backdrop { background: #05111f66; }
  dialog h2 { font-size: 18px; line-height: 24px; }
  dialog p { color: var(--sub); margin: 8px 0 18px; }
  dialog .pair { justify-content: end; }

  @container (max-width: 588px) {
    .sheet { gap: 10px; }
    .leaf { padding: 10px 12px 13px; gap: 8px; }
    .paper-text { font-size: 14px; line-height: 1.5; }
    .both .leaf-top .copy-key { width: 32px; }
    .both .leaf-top .copy-key span { display: none; }
  }

  @container (max-width: 490px) {
    .highlight { width: 36px; }
    .highlight span { display: none; }
    footer .pair { --pair: 124px; }
    footer .status { font-size: 12px; }
  }

  @container (300px < width <= 405px) {
    .versions button :global(svg) { display: none; }
    .versions button { font-size: 12px; }
  }

  @container (max-width: 405px) {
    .sheet.both { grid-template-columns: minmax(0, 1fr); grid-template-rows: repeat(2, minmax(0, 1fr)); flex-basis: 226px; }
    footer { flex-wrap: wrap; }
  }

  @container (max-width: 300px) {
    .versions button span, .leaf-top .copy-key span { display: none; }
    .leaf-top .copy-key { width: 32px; }
    .notice { display: grid; grid-template-columns: auto minmax(0, 1fr); overflow-wrap: anywhere; }
    .extra { grid-column: 1 / -1; max-width: 100%; white-space: normal; }
  }

  @media (max-height: 240px) {
    dialog { max-height: calc(100vh - 16px); padding: 12px; }
    dialog h2 { font-size: 16px; line-height: 21px; }
    dialog p { margin: 4px 0 8px; }
  }

  @media (pointer: coarse) {
    .versions button, .highlight, .extra, .leaf-top .copy-key, .leaf-top button.icon { min-width: 44px; min-height: 44px; }
    @container (max-width: 200px) {
      .review-bar { flex-wrap: wrap; }
      .highlight { width: 100%; }
      .highlight span { display: inline; }
    }
  }

  @media (forced-colors: active) {
    .versions button, .leaf, .notice, .highlight { border: 1px solid ButtonText; }
    [aria-pressed="true"] { border-color: Highlight; }
  }
</style>
