<script lang="ts">
  import Icon from "$lib/Icon.svelte";
  import { config, errorText, setAppearance, type Language, type Theme } from "$lib/app";

  let { onerror }: { onerror?: (message: string) => void } = $props();
  const languages = ["en", "ru"] as const;
  const ru = $derived($config.ui_language === "ru");
  const dark = $derived($config.theme === "dark");
  const themeLabel = $derived(dark
    ? (ru ? "Светлая тема" : "Light theme")
    : (ru ? "Тёмная тема" : "Dark theme"));
  let saving = $state(false);
  let error = $state("");

  async function change(language: Language, theme: Theme) {
    if (saving || (language === $config.ui_language && theme === $config.theme)) return;
    saving = true;
    error = "";
    try {
      await setAppearance(language, theme);
    } catch (e) {
      if (onerror) onerror(errorText(e));
      else error = errorText(e);
    } finally {
      saving = false;
    }
  }
</script>

<div class="appearance">
  <div class="locale" role="group" aria-label={ru ? "Язык интерфейса" : "Interface language"}>
    {#each languages as language}
      {@const name = language === "ru" ? "Русский" : "English"}
      <button
        type="button"
        data-locale={language}
        lang={language}
        title={name}
        aria-label={name}
        aria-pressed={$config.ui_language === language}
        aria-disabled={saving}
        onclick={() => change(language, $config.theme)}
      >{language.toUpperCase()}</button>
    {/each}
  </div>
  <button
    type="button"
    class="icon"
    data-act="theme"
    title={themeLabel}
    aria-label={themeLabel}
    aria-disabled={saving}
    onclick={() => change($config.ui_language, dark ? "light" : "dark")}
  >
    <Icon name={dark ? "sun" : "moon"} />
  </button>
  {#if error}
    <span role="alert">{error}</span>
  {/if}
</div>

<style>
  .appearance { display: flex; align-items: center; gap: 11px; position: relative; }
  .locale {
    display: flex;
    gap: 2px;
    padding: 3px;
    background: var(--well);
    border-radius: var(--panel-radius);
    box-shadow: var(--push);
  }
  .locale button {
    width: 31px;
    min-height: 26px;
    padding: 3px 6px;
    border-radius: var(--small-radius);
    color: var(--sub);
    font: 500 12px/18px var(--font);
  }
  .locale button[aria-pressed="true"] {
    background: var(--bevel), var(--face);
    box-shadow: var(--lift);
    color: var(--ink);
    font-weight: 650;
  }
  .locale button:active { box-shadow: var(--push); }
  .icon :global([data-glyph="sun"]) { color: var(--yellow); }
  .icon :global([data-glyph="moon"]) { color: var(--blue); }
  [role="alert"] {
    position: absolute;
    top: calc(100% + 6px);
    right: 0;
    z-index: 3;
    width: max-content;
    max-width: 230px;
    padding: 8px;
    border-radius: var(--control-radius);
    box-shadow: var(--float);
    background-color: var(--well);
    color: var(--live);
    font-size: 13px;
  }
  @media (pointer: coarse) {
    .locale button { min-height: 38px; width: 38px; }
    .icon { width: 44px; height: 44px; }
  }
</style>
