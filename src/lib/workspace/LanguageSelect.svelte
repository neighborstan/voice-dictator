<script module lang="ts">
  const languages = ["auto", "ru", "en", "de", "es"];
</script>

<script lang="ts">
  import { tick } from "svelte";
  import Icon from "$lib/Icon.svelte";
  import { speechLanguage } from "$lib/app";

  let { ru, value, disabled = false, onchange }: {
    ru: boolean;
    value: string;
    disabled?: boolean;
    onchange: (value: string) => unknown;
  } = $props();

  const id = $props.id();
  let custom = $state("");
  $effect(() => {
    if (value && !languages.includes(value)) custom = value;
  });

  async function change(field: HTMLSelectElement) {
    await onchange(field.value);
    await tick();
    // A rejected save must not leave the uncommitted option in the DOM.
    if (field.value !== value) field.value = value;
  }
</script>

<div class="item" data-item="language">
  <span class="ic"><Icon name="lang" /></span>
  <label for={id} class="item-label">{ru ? "Язык речи" : "Speech language"}</label>
  <span class="choice">
    <select {id} {value} {disabled} title={speechLanguage(value, ru ? "ru" : "en")}
      onchange={(e) => change(e.currentTarget)}>
      {#each languages as language}
        <option value={language}>{speechLanguage(language, ru ? "ru" : "en")}</option>
      {/each}
      {#if custom}
        <option value={custom}>{custom}</option>
      {/if}
    </select>
    <span class="drop"><Icon name="down" size={15} /></span>
  </span>
</div>
