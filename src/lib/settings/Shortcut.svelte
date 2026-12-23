<script lang="ts">
  import { onMount } from "svelte";
  import { get } from "svelte/store";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { config, errorText, saveConfig, shortcutOpen, type AppConfig } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import { fromKeyboard, groups, inList, keyName, modifiers, parseShortcut, windows } from "./shortcut";

  let { disabled, mode }: { disabled: boolean; mode: AppConfig["recording_mode"] } = $props();
  let ru = $derived($config.ui_language === "ru");
  let draft = $state(parseShortcut(get(config).hotkey));
  let value = $derived([...draft.mods, draft.key].join("+"));
  let problem = $state<"unsupported" | "equal" | "capture" | null>(null);
  let failed = $state<unknown>(null);
  let saving = $state(false);
  let capture = $state<"off" | "starting" | "listening">("off");
  let captureButton: HTMLButtonElement;
  let locked = $derived(disabled || saving);
  const preset = "Ctrl+Shift+S";

  const warning = $derived.by(() => {
    if (disabled) return ru ? "Смена после диктовки" : "Finish dictation to change";
    if (problem === "equal") return ru ? "Numpad Equal недоступна в Windows" : "Numpad Equal is unavailable on Windows";
    if (problem === "unsupported") return ru ? "Выберите доступную клавишу из списка" : "Choose an available key from the list";
    if (problem === "capture") return ru ? "Не удалось включить ввод с клавиатуры" : "Keyboard input unavailable";
    if (windows && value === "Ctrl+V") return ru ? "Ctrl + V используется для вставки" : "Ctrl + V is reserved for pasting";
    return "";
  });
  const plain = $derived(!draft.mods.length && /^([A-Z0-9]|Space)$/.test(draft.key));

  onMount(() => {
    captureButton.focus();
    // Windows may consume the currently registered combination before the webview sees it.
    const subscribed = listen<string>("shortcut-captured", event => {
      if (capture !== "off" && !locked) updateDraft(parseShortcut(event.payload));
    }).catch(() => null);
    return () => {
      stopCapture();
      void subscribed.then(unlisten => unlisten?.());
    };
  });

  $effect(() => {
    if (disabled) stopCapture();
  });

  function stopCapture() {
    if (capture === "off") return;
    capture = "off";
    void invoke("set_shortcut_capture", { active: false }).catch(() => {
      problem = "capture";
    });
  }

  async function toggleCapture() {
    if (locked) return;
    if (capture !== "off") {
      stopCapture();
      return;
    }
    problem = null;
    failed = null;
    captureButton.focus();
    capture = "starting";
    try {
      await invoke("set_shortcut_capture", { active: true });
      if (capture === "starting") capture = "listening";
    } catch {
      capture = "off";
      problem = "capture";
    }
  }

  function updateDraft(next: typeof draft) {
    stopCapture();
    problem = null;
    failed = null;
    draft = next;
  }

  function toggleModifier(mod: string) {
    const mods = modifiers.filter(m => m === mod ? !draft.mods.includes(m) : draft.mods.includes(m));
    updateDraft({ mods, key: draft.key });
  }

  function close() {
    if (saving) return;
    stopCapture();
    $shortcutOpen = false;
  }

  function keydown(event: KeyboardEvent) {
    if (event.isComposing || event.defaultPrevented) return;
    if (event.key === "Escape") {
      if (event.target instanceof HTMLSelectElement && CSS.supports("selector(:open)") && event.target.matches(":open")) return;
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (capture !== "off") stopCapture();
      else close();
      return;
    }
    if (capture === "off" || event.target !== captureButton || event.key === "Tab") return;
    event.preventDefault();
    event.stopPropagation();
    if (locked || event.repeat || ["Control", "Alt", "AltGraph", "Shift", "Meta", "OS"].includes(event.key)) return;
    const next = fromKeyboard(event);
    if (!inList(next.key) && !(next.key === "NumpadEqual" && !windows)) {
      stopCapture();
      problem = next.key === "NumpadEqual" ? "equal" : "unsupported";
      return;
    }
    updateDraft(next);
  }

  async function apply() {
    if (locked || warning || capture !== "off") return;
    saving = true;
    failed = null;
    try {
      await saveConfig({ hotkey: value });
      $shortcutOpen = false;
    } catch (error) {
      failed = error;
    } finally {
      saving = false;
    }
  }
</script>

<svelte:window onkeydowncapture={keydown} onblur={stopCapture} />

<section class="binding" aria-label={ru ? "Сочетание клавиш" : "Keyboard shortcut"}>
  <div class="top" class:listening={capture !== "off"}>
    <div class="line">
      <div aria-live="polite">
        {#if capture !== "off"}
          <span class="waiting">{ru ? "Нажмите клавиши…" : "Press a shortcut…"}</span>
        {:else}
          <span class="keys">
            {#each [...draft.mods, draft.key] as key, i}
              {#if i}<span class="plus" aria-hidden="true">+</span>{/if}
              <kbd>{keyName(key, ru)}</kbd>
            {/each}
          </span>
        {/if}
      </div>
      <button class="listen" aria-pressed={capture !== "off"} disabled={locked}
        bind:this={captureButton} onclick={toggleCapture} onblur={stopCapture}>
        <Icon name={capture === "off" ? "keyboard" : "x"} />
        {#if capture !== "off"}
          {ru ? "Отменить ввод" : "Cancel input"}
        {:else}
          {ru ? "Ввести с клавиатуры" : "Use keyboard"}
        {/if}
      </button>
    </div>
    <p>
      {#if capture !== "off"}
        {ru ? "Esc отменит ввод" : "Press Esc to cancel"}
      {:else if mode === "toggle"}
        {ru ? "Одно нажатие для запуска или остановки" : "Press to start or stop recording"}
      {:else}
        {ru ? "Запись идёт, пока клавиши нажаты" : "Record while the keys are held"}
      {/if}
    </p>
  </div>

  <div class="controls">
    <div class="group" role="group" aria-labelledby="modifier-label">
      <span id="modifier-label">{ru ? "Модификаторы" : "Modifiers"}</span>
      <div class="modifiers">
        {#each modifiers as mod}
          <button class="mod" disabled={locked} aria-pressed={draft.mods.includes(mod)} onclick={() => toggleModifier(mod)}>
            {keyName(mod, ru)}
          </button>
        {/each}
      </div>
    </div>
    <span class="plus" aria-hidden="true">+</span>
    <label class="group">
      {ru ? "Основная клавиша" : "Main key"}
      <span class="choice">
        <select value={draft.key} disabled={locked} aria-label={ru ? "Основная клавиша" : "Main key"}
          onchange={(e) => updateDraft({ mods: draft.mods, key: e.currentTarget.value })}>
          {#if !inList(draft.key)}
            <option value={draft.key}>{keyName(draft.key, ru)}</option>
          {/if}
          {#each groups as group}
            <optgroup label={ru ? group.ru : group.en}>
              {#each group.keys as key}
                <option value={key}>{keyName(key, ru)}</option>
              {/each}
            </optgroup>
          {/each}
        </select>
        <span class="drop"><Icon name="down" size={15} /></span>
      </span>
    </label>
  </div>

  <div class="note" role="status" class:warn={!!warning || !!failed}>
    <Icon name={warning || failed ? "warn" : "info"} size={16} />
    {#if warning}
      {warning}
    {:else if failed}
      {errorText(failed, $config.ui_language)}
    {:else if plain}
      {ru ? "Одна клавиша может включить запись при наборе текста" : "A single key may start recording while typing"}
    {:else}
      {ru ? "По сочетанию текст вставляется в активное поле" : "Dictation goes into the active field"}
    {/if}
  </div>

  <footer>
    <button class="preset" onclick={() => updateDraft(parseShortcut(preset))} title="Ctrl + Shift + S"
      disabled={locked || (value === preset && !problem && !failed)}>
      <Icon name="reset" size={16} />{ru ? "По умолчанию" : "Restore default"}
    </button>
    <div class="pair">
      <button class="action cancel" onclick={close} disabled={saving}>
        <Icon name="x" size={16} />{ru ? "Отмена" : "Cancel"}
      </button>
      <button class="action apply" onclick={apply} disabled={locked || !!warning || capture !== "off"}>
        <Icon name="check" size={16} />{ru ? "Сохранить" : "Save"}
      </button>
    </div>
  </footer>
</section>

<style>
  .binding { flex: 1 0 auto; display: flex; flex-direction: column; min-width: 0; gap: 17px }
  .top {
    padding: 17px 18px 16px;
    background: var(--well);
    box-shadow: var(--sink);
    display: flex;
    flex-direction: column;
    gap: 13px;
    border-radius: 6px;
  }
  .top.listening { box-shadow: var(--sink), inset 3px 0 0 var(--cyan) }
  .line, footer { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap }
  .line { gap: 15px; min-height: 36px }
  .line .keys { gap: 7px; flex-wrap: wrap; min-width: 0 }
  .line kbd { font: 600 15px/21px var(--font); padding: 6px 11px; min-width: 35px }
  .keys:has(kbd:nth-of-type(4)) kbd { font-size: 13px; padding: 5px 7px; min-width: 23px }
  .keys:has(kbd:nth-of-type(4)) { gap: 4px }
  .plus, p, .note { color: var(--sub); font-size: 13px; line-height: 20px; text-wrap: pretty }
  .listen, .mod {
    border-radius: 4px;
    min-height: 36px;
    box-shadow: var(--lift);
    background: var(--bevel),var(--face);
    font-weight: 500;
    padding: 7px 12px;
    gap: 8px;
    white-space: nowrap;
  }
  .mod { padding: 6px 4px; font-size: 13px; min-width: 0 }
  .listen:hover:enabled, .mod:hover:enabled { background-color: var(--face-hi) }
  .listen[aria-pressed=true], .mod[aria-pressed=true] {
    box-shadow: var(--push);
    background: var(--well2);
    color: var(--cyan);
  }
  .waiting { color: var(--cyan); font-size: 14px; font-weight: 600 }
  .listen :global(svg), .note :global(svg) { color: var(--cyan) }
  .controls { display: grid; grid-template-columns: minmax(0,1.35fr) auto minmax(140px,1fr); align-items: end; gap: 14px }
  .controls > .plus { margin-bottom: 8px }
  .group { display: grid; gap: 8px; min-width: 0; font: 500 13px/18px var(--font); color: var(--sub) }
  .modifiers { display: grid; grid-template-columns: repeat(4, minmax(0,1fr)); gap: 7px }
  .group .choice { width: 100%; max-width: 100%; min-height: 36px }
  .group select { font-size: 14px }
  optgroup { font: 600 12px/22px var(--font); color: var(--sub) }
  option { font: 400 14px/20px var(--font); color: var(--ink) }
  .note { display: flex; align-items: flex-start; gap: 8px }
  .note :global(svg) { flex: none; margin-top: 2px }
  .note.warn, .note.warn :global(svg) { color: var(--peach) }
  footer { margin-top: auto; padding: 2px 0 4px; gap: 8px }
  .preset { gap: 6px; font-size: 13px; color: var(--sub); padding-left: 0 }
  .preset :global(svg) { color: var(--blue) }
  .pair { margin-left: auto }
  .cancel :global(svg) { color: var(--sub) }
  .apply :global(svg) { color: var(--ok) }
  @container (max-width: 540px) {
    .top { padding: 14px; gap: 10px }
    .controls { gap: 10px }
    .line { gap: 10px }
    .line kbd { font-size: 14px; padding: 5px 8px; min-width: 28px }
  }
  @container (max-width: 380px) {
    .controls { grid-template-columns: 1fr; gap: 12px }
    .controls > .plus { display: none }
    .preset { width: 100%; justify-content: flex-start }
    .listen { white-space: normal }
  }
  @media (pointer: coarse) {
    .mod, .listen, .preset, .group .choice { min-height: 44px }
  }
</style>
