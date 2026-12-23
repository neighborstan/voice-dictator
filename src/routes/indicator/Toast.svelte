<script module lang="ts">
  export type Stage =
    | { kind: "startup" | "recording" | "transcribing" | "enhancing" | "done" | "clipboard" | "result" | "cancelled" }
    | { kind: "peek"; hint: string }
    | { kind: "error"; title: string; hint: string };

  function describe(stage: Stage, ru: boolean, hiddenIcon: boolean) {
    const t = (en: string, ruText: string) => ru ? ruText : en;
    switch (stage.kind) {
      case "startup": return ["logo", "cyan", t("Voice Dictator is running", "Voice Dictator запущен"),
        hiddenIcon ? t("Show hidden icons", "Откройте скрытые значки") : t("Right-click for the menu", "Меню по правому щелчку")];
      case "peek": return ["logo", "cyan", "Voice Dictator", stage.hint];
      case "recording": return ["mic", "live", t("Recording", "Запись")];
      case "transcribing": return ["transcript", "cyan", t("Transcribing", "Распознавание")];
      case "enhancing": return ["edit", "lilac", t("Editing", "Правка")];
      case "done": return ["success", "ok", t("Done", "Готово")];
      case "clipboard": return ["copy", "ok", t("Copied", "Скопировано"), t("Paste with Ctrl+V", "Вставьте через Ctrl+V")];
      case "result": return ["file", "yellow", t("Text ready", "Текст готов"), t("Copy from the result window", "Скопируйте текст из окна")];
      case "cancelled": return ["cancel", "sub", t("Cancelled", "Отменено")];
      case "error": return ["alert", "yellow", stage.title, stage.hint];
    }
  }

  export function clock(seconds: number) {
    const pad = (n: number) => String(n).padStart(2, "0");
    return pad(Math.floor(seconds / 60)) + ":" + pad(seconds % 60);
  }
</script>

<script lang="ts">
  import Icon from "$lib/Icon.svelte";
  import { fitPopup } from "$lib/popup-size";

  let { revision = 0, stage, language, seconds = 0, hiddenIcon = false, tip = null }: {
    revision?: number;
    stage: Stage;
    language: string;
    seconds?: number;
    hiddenIcon?: boolean;
    tip?: number | null;
  } = $props();

  let note = $derived(describe(stage, language === "ru", hiddenIcon));
</script>

<div class="toast" data-stage={stage.kind} style:--tone={"var(--" + note[1] + ")"}
  use:fitPopup={{ revision, width: 248 }}>
  <span class="glyph">
    {#if note[0] === "logo"}
      <img src="/rhythm.svg" width="28" height="28" alt="" />
    {:else}
      <Icon name={note[0]} />
    {/if}
  </span>
  <div class="copy">
    <strong>{note[2]}</strong>
    {#if note[3]}<span>{note[3]}</span>{/if}
  </div>
  {#if ["recording", "transcribing", "enhancing", "done"].includes(stage.kind)}
    <span class="time" aria-hidden="true">{clock(seconds)}</span>
  {/if}
  {#if tip != null}<i aria-hidden="true" style:left={tip + "px"}></i>{/if}
</div>

<style>
  .toast {
    display: flex;
    align-items: center;
    width: 248px;
    height: 46px;
    box-sizing: border-box;
    position: relative;
    gap: 9px;
    padding: 0 11px 0 8px;
    background: var(--side);
    border: 1px solid var(--edge);
    border-radius: 6px;
    box-shadow: inset 0 1px 0 #ffffff20, 0 2px 4px #07132333, 0 4px 10px #08152946;
    color: var(--ink);
    text-align: left;
    white-space: nowrap;
    user-select: none;
  }
  .glyph {
    color: var(--tone);
    display: grid;
    place-items: center;
    flex: 0 0 28px;
    height: 28px;
  }
  img { border-radius: 5px; box-shadow: var(--cast); }
  .copy { display: grid; min-width: 0; gap: 1px; }
  strong { font: 600 13px/18px var(--font); letter-spacing: -.11px; }
  .copy span { font: 400 12px/15px var(--font); color: var(--sub); }
  .time {
    margin-left: auto;
    font: 600 15px/20px var(--font);
    font-variant-numeric: tabular-nums;
    letter-spacing: -.15px;
  }
  i {
    width: 10px;
    height: 10px;
    position: absolute;
    bottom: -5px;
    background: var(--side);
    box-shadow: 1px 1px var(--edge);
    transform: translateX(-50%) rotate(45deg);
  }
</style>
