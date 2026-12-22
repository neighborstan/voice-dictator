<script lang="ts">
  import { tick } from "svelte";
  import Icon from "$lib/Icon.svelte";

  let { ru, value, disabled = false, detail = false, onchange }: {
    ru: boolean;
    value: boolean;
    disabled?: boolean;
    detail?: boolean;
    onchange: (value: boolean) => unknown;
  } = $props();
  const id = $props.id();

  async function change(field: HTMLInputElement) {
    await onchange(field.checked);
    await tick();
    if (field.checked !== value) field.checked = value;
  }
</script>

<div class="item" data-item="edit">
  <span class="ic"><Icon name="sparkle" /></span>
  <label for={id} class="item-label">
    {ru ? "Правка текста" : "Edit text"}
    {#if detail}
      <span class="minor">{ru ? "Пунктуация и абзацы" : "Punctuation and paragraphs"}</span>
    {/if}
  </label>
  <label class="toggle">
    <input {id} type="checkbox" role="switch" checked={value} {disabled} onchange={(e) => change(e.currentTarget)} />
  </label>
</div>
