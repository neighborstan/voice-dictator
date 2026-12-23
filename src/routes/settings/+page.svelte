<script lang="ts">
  import { onMount, tick } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import {
    config, control, errorText, feedback, formatTime, section, session, shortcutOpen, type Section,
  } from "$lib/app";
  import Dictation from "$lib/workspace/Dictation.svelte";
  import WindowHeader from "$lib/workspace/WindowHeader.svelte";
  import Icon from "$lib/Icon.svelte";
  import Result from "$lib/Result.svelte";
  import Settings from "$lib/Settings.svelte";

  type ResultMeta = { elapsed_ms?: number; language?: string };
  const sections: Section[] = ["home", "record", "models", "notifications", "api"];
  const ru = $derived($config.ui_language === "ru");
  const pages = $derived({
    home: { icon: "mic", title: ru ? "Диктовка" : "Dictation" },
    record: { icon: "sliders", title: ru ? "Запись" : "Recording" },
    models: { icon: "lang", title: ru ? "Язык и модели" : "Speech & models" },
    notifications: { icon: "bell", title: ru ? "Уведомления" : "Notifications" },
    api: { icon: "key", title: ru ? "Подключение" : "Connection" },
  });
  const keyStatus = $derived({
    missing: { icon: "warn", label: ru ? "Нужен ключ" : "Key required", tone: "yellow" },
    checking: { icon: "timer", label: ru ? "Проверка ключа" : "Checking key", tone: "cyan" },
    accepted: { icon: "checked", label: ru ? "Ключ проверен" : "Key verified", tone: "ok" },
    rejected: { icon: "circledX", label: ru ? "Ключ отклонён" : "Key rejected", tone: "live" },
    unverified: { icon: "alert", label: ru ? "Ключ не проверен" : "Key not verified", tone: "yellow" },
  }[$feedback.key.state]);

  let resultPane: Result;
  let resultMeta = $state<ResultMeta | null>(null);
  let showResult = $state(false);
  let pending = $state(false);
  let error = $state("");
  const recording = $derived($session.stage === "recording");
  const active = $derived(recording || $session.stage === "transcribing" || $session.stage === "editing");
  const status = $derived(recording ? (ru ? "Идёт запись" : "Recording")
    : $session.stage === "editing" ? (ru ? "Правка" : "Editing")
    : (ru ? "Распознавание" : "Transcribing"));
  const home = $derived($section === "home" && !$shortcutOpen);
  const review = $derived(home && showResult && !active && !!resultMeta);
  const title = $derived($shortcutOpen ? (ru ? "Сочетание клавиш" : "Keyboard shortcut")
    : review ? (ru ? "Результат" : "Result") : pages[$section].title);
  const dismiss = $derived(ru ? "Закрыть сообщение" : "Dismiss message");

  function select(target: Section) {
    $shortcutOpen = false;
    $section = target;
    error = "";
  }

  function back() {
    if ($shortcutOpen) $shortcutOpen = false;
    else showResult = false;
  }

  function navigate(event: KeyboardEvent, index: number) {
    if (event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey) return;
    let next: number;
    switch (event.key) {
      case "ArrowLeft":
      case "ArrowUp": next = (index + sections.length - 1) % sections.length; break;
      case "ArrowRight":
      case "ArrowDown": next = (index + 1) % sections.length; break;
      case "Home": next = 0; break;
      case "End": next = sections.length - 1; break;
      default: return;
    }
    event.preventDefault();
    document.querySelector<HTMLButtonElement>(`.nav[data-page="${sections[next]}"]`)?.focus();
  }

  async function send(action: "start" | "stop" | "cancel") {
    if (pending) return;
    if (action === "start" && ($feedback.rejected || ["missing", "rejected"].includes($feedback.key.state))) {
      select("api");
      return;
    }
    pending = true;
    error = "";
    try {
      await control(action);
      return $session.id;
    } catch (e) {
      error = errorText(e);
    } finally {
      pending = false;
    }
  }

  function revealResult() {
    select("home");
    showResult = true;
  }

  function receive(meta: ResultMeta) {
    resultMeta = meta;
    showResult = true;
  }

  function report(message: string) {
    error = message;
  }

  // Return keyboard focus to the launcher only when the editor closes in place.
  let editorOrigin: Section | null = null;
  $effect(() => {
    if ($shortcutOpen) {
      editorOrigin = $section;
    } else if (editorOrigin) {
      if (editorOrigin === $section) {
        void tick().then(() => document.querySelector<HTMLButtonElement>(
          '.panel:not([hidden]) button[data-act="shortcut"]'
        )?.focus());
      }
      editorOrigin = null;
    }
  });

  onMount(() => {
    const listener = listen("show-result", revealResult).catch(() => null);
    return () => { void listener.then((remove) => remove?.()); };
  });

  // The sections share their scroll container. Don't open the next one at the previous footer.
  onMount(() => section.subscribe(() => {
    for (const element of document.querySelectorAll("main, main > .panel")) element.scrollTop = 0;
  }));
</script>

<div class="workspace">
  <aside class="rail">
    <div class="brand" data-tauri-drag-region>
      <img src="/rhythm.svg" width="30" height="30" alt="" draggable="false" />
      <span>Voice <b>Dictator</b></span>
    </div>
    <nav aria-label={ru ? "Разделы" : "Sections"}>
      {#each sections as page, index}
        {@const name = page === "api" ? "OpenAI" : pages[page].title}
        {@const label = page === "api" ? name + " · " + keyStatus.label : name}
        <button
          type="button"
          class="nav"
          data-page={page}
          aria-label={label}
          title={label}
          aria-current={($shortcutOpen ? "record" : $section) === page ? "page" : undefined}
          onclick={() => select(page)}
          onkeydown={(event) => navigate(event, index)}
        >
          <Icon name={pages[page].icon} />
          <span class="name">{name}</span>
          {#if page === "api"}
            <span class="valid" style:color={`var(--${keyStatus.tone})`}>
              <Icon name={keyStatus.icon} size={16} />
            </span>
          {/if}
        </button>
      {/each}
    </nav>
  </aside>

  <main>
    <WindowHeader
      {home}
      {title}
      meta={review ? resultMeta : null}
      back={$shortcutOpen || review ? back : undefined}
      onerror={report}
    />
    {#if error}
      <div class="notice" role="alert">
        <Icon name="warn" size={16} />
        {error}
        <button type="button" aria-label={dismiss} title={dismiss} onclick={() => error = ""}>
          <Icon name="x" size={16} />
        </button>
      </div>
    {/if}

    <div class="panel home" hidden={!home || review}>
      <Dictation
        {active}
        {pending}
        {status}
        onstart={() => resultPane.startRecording()}
        oncontrol={send}
        onresult={resultMeta ? revealResult : undefined}
        onerror={report}
      />
    </div>
    <!-- Hidden panels retain the current result, selection and unsaved preferences. -->
    <div class="panel review" hidden={!review}>
      <Result bind:this={resultPane} {ru} visible={review} onrecord={() => send("start")} onresult={receive} />
    </div>
    <div class="panel settings" hidden={home}>
      <Settings />
    </div>

    {#if !home && active}
      <div class="dock">
        <button type="button" class="progress" onclick={() => select("home")}>
          {#if recording}<i></i>{:else}<Icon name="wave" size={16} />{/if}
          <span role="status">{status}</span>
          {formatTime($session.elapsed_ms)}
        </button>
        <button type="button" class="action"
          data-act={recording ? "stop" : "cancel"}
          disabled={pending || (!recording && !$session.can_cancel)}
          onclick={() => send(recording ? "stop" : "cancel")}>
          <Icon name={recording ? "stop" : "x"} size={16} />
          {recording ? (ru ? "Остановить" : "Stop") : (ru ? "Отмена" : "Cancel")}
        </button>
      </div>
    {/if}
  </main>
</div>

<style>
  :global(body:has(.workspace)) { background: var(--canvas); }
  .workspace {
    --title-height: 56px;
    --gap: clamp(16px, 2.4vw, 24px);
    display: grid;
    grid-template-columns: clamp(178px, 24.5vw, 196px) minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr);
    height: 100dvh;
    overflow: clip;
    color: var(--ink);
    background-color: var(--canvas);
    border: 1px solid var(--edge);
    border-radius: var(--outer-radius);
  }
  .rail {
    display: flex;
    flex-direction: column;
    padding: 0 12px 12px;
    overflow-y: auto;
    scrollbar-width: thin;
    scrollbar-color: var(--edge) transparent;
    background: var(--side);
    box-shadow: inset -1px 0 0 light-dark(#6f8cab44, #131d2b88), inset 1px 0 0 var(--sheen);
    user-select: none;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-inline: 2px;
    height: var(--title-height);
    flex: none;
    white-space: nowrap;
    font: 700 16px/22px var(--font);
    letter-spacing: -.55px;
  }
  .brand > * { pointer-events: none; }
  .brand img { border-radius: var(--control-radius); box-shadow: var(--lift); }
  .brand b { font-weight: 500; letter-spacing: -.45px; }
  nav {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 4px;
    border-radius: var(--panel-radius);
    background: var(--well);
    box-shadow: var(--push);
  }
  button.nav {
    position: relative;
    justify-content: flex-start;
    flex: none;
    width: 100%;
    min-height: 36px;
    gap: 8px;
    padding: 0 10px;
    font: 500 13px/20px var(--font);
    letter-spacing: -.12px;
    white-space: nowrap;
  }
  .nav :global(.vd-symbol) { color: var(--tone); stroke-width: 1.95; }
  .nav[aria-current="page"] {
    background: var(--bevel), var(--face);
    box-shadow: var(--lift);
    font-weight: 620;
  }
  .nav:active { box-shadow: var(--push); }
  .valid { display: grid; place-items: center; margin-inline-start: auto; }
  .valid :global(.vd-symbol) { color: inherit; stroke-width: 2; }
  main {
    min-width: 0;
    display: flex;
    flex-direction: column;
    container: content / inline-size;
    padding: 0 var(--gap) 12px;
    box-shadow: inset 1px 0 0 var(--sheen);
  }
  .panel {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    /* Leave room for keyboard focus rings and the shadows of edge controls. */
    margin: -5px;
    padding: 5px;
    overflow-y: auto;
    scrollbar-width: thin;
    scrollbar-color: var(--edge) transparent;
  }
  .notice, .dock {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px;
    background: var(--well);
    border-radius: var(--panel-radius);
    box-shadow: var(--push);
  }
  .notice { margin-bottom: 12px; padding: 4px 6px 4px 12px; color: var(--live); font-size: 13px; overflow-wrap: anywhere; }
  .notice button { flex: none; margin-inline-start: auto; }
  .dock { margin-top: 10px; flex-wrap: wrap; }
  .dock .action { width: var(--pair); margin-inline-start: auto; }
  .progress { font-variant-numeric: tabular-nums; white-space: nowrap; gap: 8px; }
  .progress i { width: 7px; height: 7px; border-radius: 3px; background: var(--live); }
  @media (max-width: 780px) {
    .rail { padding-inline: 9px; }
    .brand { margin: 0; font-size: 15px; }
    button.nav { padding: 0 8px; }
  }
  @media (max-height: 414px) and (pointer: fine) {
    .settings :global(.rows:not(.models) .item) { min-height: 46px; }
  }
  @media (max-width: 699px) {
    .workspace { grid-template-columns: 60px minmax(0, 1fr); }
    .rail { padding-inline: 4px; }
    .brand, button.nav { justify-content: center; }
    .brand span, .nav .name { display: none; }
    button.nav { min-height: 44px; padding: 0; }
    .valid { position: absolute; top: 3px; right: 1px; }
    .valid :global(.vd-symbol) { width: 13px; height: 13px; }
  }
  @media (min-width: 361px) and (max-width: 699px) and (max-height: 300px) {
    .rail { padding-block: 4px; }
    nav { flex: 1; }
    button.nav { flex: 1; min-height: 32px; }
    @media (max-height: 260px) {
      .brand { display: none; }
    }
  }
  @media (max-width: 360px) {
    .workspace {
      --gap: 12px;
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: auto minmax(0, 1fr);
    }
    .brand { display: none; }
    .rail { padding: 4px var(--gap); }
    nav { flex-direction: row; }
    button.nav { flex: 1; min-height: 36px; }
  }
  /* Keep a single scroll surface when the title and recording controls fill the window. */
  @media (max-height: 300px), (max-width: 360px) {
    main { overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--edge) transparent; }
    .panel:not(.review) { flex: 1 0 auto; overflow: visible; }
    .review { min-height: 110px; }
  }
  @container content (max-width: 330px) {
    .panel :global(.item) { flex-wrap: wrap; row-gap: 4px; }
    .panel :global(.item .choice), .panel :global(.item .shortcut) { flex: 0 0 100%; max-width: 100%; }
  }
  @container content (max-width: 270px) {
    .settings :global(footer .pair) { --pair: 100%; width: 100%; flex-wrap: wrap; }
  }
  @media (pointer: coarse) {
    .workspace { --title-height: 68px; }
    button.nav { min-height: 44px; }
  }
  @media (forced-colors: active) {
    nav, .dock { border: 1px solid ButtonText; }
    .nav[aria-current="page"] { outline: 1px solid Highlight; outline-offset: -2px; }
  }
</style>
