<script lang="ts">
  import {
    config, errorText, feedback, formatTime, saveConfig, section as currentSection, session, shortcutOpen,
    type AppConfig,
  } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import { keyParts } from "$lib/settings/shortcut";
  import EditToggle from "./EditToggle.svelte";
  import LanguageSelect from "./LanguageSelect.svelte";
  import ModeSelect from "./ModeSelect.svelte";
  import Rhythm from "./Rhythm.svelte";
  import Waveform from "./Waveform.svelte";

  let { active, pending, status, onstart, oncontrol, onresult, onerror }: {
    active: boolean;
    pending: boolean;
    status: string;
    onstart: () => void;
    oncontrol: (action: "stop" | "cancel") => void;
    onresult?: () => void;
    onerror: (message: string) => void;
  } = $props();

  const ru = $derived($config.ui_language === "ru");
  const recording = $derived($session.stage === "recording");
  const rejected = $derived($feedback.rejected || $feedback.key.state === "rejected");
  const needsKey = $derived($feedback.key.state === "missing" || rejected);
  const shortcut = $derived(keyParts($config.hotkey, ru));
  const shortcutLabel = $derived(ru ? "Изменить сочетание клавиш" : "Change keyboard shortcut");
  let saving = $state(false);
  const disabled = $derived(saving || pending || active);

  async function apply(patch: Partial<AppConfig>) {
    if (disabled) return;
    saving = true;
    try {
      await saveConfig(patch);
    } catch (e) {
      onerror(errorText(e));
    } finally {
      saving = false;
    }
  }
</script>

<section class="display" class:ready={!active} class:long={shortcut.join("+").length > 14 || !!onresult}>
  <div class="graphic" class:quiet={active && !recording}>
    {#if active}
      {#key $session.id}
        <Waveform />
      {/key}
    {:else}
      <Rhythm />
    {/if}
  </div>
  <div class="lead">
    {#if active}
      <div class="live" role="status">
        {#if recording}
          <i></i>{status}
        {:else}
          <Icon name="timer" size={15} />{ru ? "Длительность" : "Duration"}
        {/if}
      </div>
      <span class="timer" role="timer">{formatTime($session.elapsed_ms)}</span>
      <div class="actions pair">
        {#if recording}
          <button type="button" class="action primary" data-act="stop"
            disabled={pending} onclick={() => oncontrol("stop")}>
            <Icon name="stop" />{ru ? "Остановить" : "Stop"}
          </button>
        {:else}
          <span class="progress" role="status"><Icon name="spin" size={16} />{status}</span>
        {/if}
        <button type="button" class="action" data-act="cancel"
          disabled={pending || (!recording && !$session.can_cancel)} onclick={() => oncontrol("cancel")}>
          <Icon name="x" />{ru ? "Отмена" : "Cancel"}
        </button>
      </div>
    {:else if needsKey}
      <h2>
        {#if rejected}
          {ru ? "Ключ отклонён" : "Key rejected"}
        {:else}
          {ru ? "Нужен ключ" : "API key required"}
        {/if}
      </h2>
      <div class="actions" class:pair={!!onresult}>
        <button type="button" class="action primary" onclick={() => $currentSection = "api"}>
          <Icon name="key" />{ru ? "Подключить" : "Connect"}
        </button>
        {#if onresult}{@render viewResult(onresult)}{/if}
      </div>
    {:else}
      <h2>{ru ? "Готово к записи" : "Ready to record"}</h2>
      <button type="button" class="shortcut" data-act="shortcut" {disabled}
        title={shortcutLabel} aria-label={shortcutLabel + " · " + shortcut.join("+")}
        onclick={() => $shortcutOpen = true}>
        <span class="keys">
          {#each shortcut as key}<kbd>{key}</kbd>{/each}
        </span>
        <span class="edit-link"><Icon name="pencil" size={14} />{ru ? "Изменить" : "Change"}</span>
      </button>
      <div class="actions" class:pair={!!onresult}>
        <button type="button" class="action primary" data-act="start" {disabled} onclick={onstart}>
          <Icon name="mic" />
          {#if onresult}
            {ru ? "Записать" : "Record"}
          {:else}
            {ru ? "Начать запись" : "Start recording"}
          {/if}
        </button>
        {#if onresult}{@render viewResult(onresult)}{/if}
      </div>
    {/if}
  </div>
</section>

{#snippet viewResult(open: () => void)}
  <button type="button" class="action" data-act="result" onclick={open}>
    <Icon name="outline" />{ru ? "Результат" : "View text"}
  </button>
{/snippet}

{#if $feedback.issue && !active && !needsKey}
  <button type="button" class="issue" title={$feedback.issue.detail} onclick={() => $currentSection = "api"}>
    <Icon name="warn" size={16} />{$feedback.issue.title}<Icon name="right" size={15} />
  </button>
{/if}

<div class="rows home-rows">
  <LanguageSelect {ru} value={$config.language} {disabled} onchange={(language) => apply({ language })} />
  <ModeSelect {ru} value={$config.recording_mode} {disabled} onchange={(recording_mode) => apply({ recording_mode })} />
  <EditToggle {ru} value={$config.enhance_enabled} {disabled} onchange={(enhance_enabled) => apply({ enhance_enabled })} />
</div>

<style>
  .display {
    --wire: light-dark(rgb(54 86 122 / .09), rgb(167 213 250 / .094));
    position: relative;
    isolation: isolate;
    overflow: clip;
    display: flex;
    align-items: center;
    flex: 1 0 auto;
    min-width: 0;
    min-height: 166px;
    background: radial-gradient(ellipse at 85% 50%, light-dark(#c6e5f576, #3e75854b), transparent 74%), var(--well);
    border-radius: var(--panel-radius);
  }
  .ready {
    --wire: light-dark(#2a4d7612, #b6d6f514);
    background-image: radial-gradient(ellipse at 79% 58%, light-dark(#cbdbef88, #47668883), transparent 70%);
  }
  .display::before, .display::after {
    content: "";
    position: absolute;
    inset: 0;
    border-radius: inherit;
    pointer-events: none;
  }
  .display::before {
    z-index: -2;
    background-image: linear-gradient(to bottom, var(--wire) 1px, transparent 1px),
      linear-gradient(to right, var(--wire) 1px, transparent 1px);
    background-size: 16px 16px;
    mask-image: linear-gradient(90deg, transparent 3%, #0002 24%, #000 62%);
  }
  .display::after { box-shadow: var(--sink); }
  .graphic {
    position: absolute;
    inset: 12% 0 12% auto;
    width: min(60%, calc(100% - 283px));
    z-index: -1;
    overflow: clip;
    pointer-events: none;
    mask-image: linear-gradient(90deg, transparent 1%, #000 26%);
  }
  .graphic.quiet { inset-block: 39%; opacity: .48; }
  .ready .graphic {
    width: min(64%, calc(100% - 216px));
    inset: 0 10px 0 auto;
    mask-image: linear-gradient(90deg, transparent, #000 14%, #000 90%, transparent);
  }
  .ready.long .graphic { width: min(59%, calc(100% - 285px)); }
  .lead {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    padding: 18px clamp(18px, 4cqi, 26px);
    max-width: min(100%, 370px);
  }
  .ready .lead { gap: 6px; }
  .shortcut {
    min-height: 31px;
    max-width: 100%;
    flex-wrap: wrap;
    justify-content: flex-start;
    padding: 4px 3px 4px 0;
    gap: 5px 11px;
  }
  .keys { flex-wrap: wrap; }
  .keys kbd { min-width: 20px; text-align: center; }
  .edit-link { display: inline-flex; gap: 5px; align-items: center; color: var(--cyan); font-size: 12.5px; line-height: 18px; }
  .shortcut:hover .edit-link { text-decoration: underline; text-underline-offset: 3px; }
  .live { display: flex; align-items: center; gap: 10px; font-size: 13px; font-weight: 550; }
  .live i { width: 7px; height: 7px; border-radius: 3px; background: var(--live); }
  .timer { font: 400 36px/46px var(--font); font-variant-numeric: tabular-nums; letter-spacing: -1.3px; }
  .actions { display: flex; align-items: center; margin: 6px 0 3px; --pair-height: 40px; }
  .actions:not(.pair) .action {
    min-width: 158px;
    padding: 8px 14px;
    font: 600 14px/20px var(--font);
    gap: 8px;
  }
  .progress { min-width: var(--pair); display: inline-flex; align-items: center; gap: 7px; color: var(--sub); font-size: 13px; }
  .progress :global(svg) { color: var(--cyan); }
  .issue { margin-top: 8px; align-self: flex-start; color: var(--yellow); }
  .home-rows { gap: 4px; margin-top: 12px; }
  .home-rows :global(.item) { min-height: 44px; }
  @container content (max-width: 486px) {
    .ready:not(.long) .graphic { width: calc(100% - 206px); right: 6px; }
    .actions { --pair: 116px; }
    .actions:not(.pair) .action { min-width: 148px; }
  }
  @container content (max-width: 300px) {
    .lead { width: 100%; padding: 14px; }
    .pair { width: 100%; flex-direction: column; --pair: 100%; }
    .pair button { flex: none; }
    .progress { justify-content: center; }
  }
  @media (pointer: coarse) {
    .actions { --pair-height: 44px; }
    .shortcut { min-height: 44px; }
    .lead { padding-block: 12px; }
  }
  @media (prefers-reduced-motion: no-preference) {
    .progress :global(svg) { animation: turn .95s linear infinite; }
    @keyframes turn { to { transform: rotate(1turn); } }
  }
</style>
