<script lang="ts">
  import { tick } from "svelte";
  import Icon from "$lib/Icon.svelte";
  import type { AppConfig } from "$lib/app";

  let { ru, value, disabled = false, onchange }: {
    ru: boolean;
    value: AppConfig["recording_mode"];
    disabled?: boolean;
    onchange: (value: AppConfig["recording_mode"]) => unknown;
  } = $props();

  const id = $props.id();

  async function change(field: HTMLSelectElement) {
    await onchange(field.value === "toggle" ? "toggle" : "push_to_talk");
    await tick();
    if (field.value !== value) field.value = value;
  }
</script>

<div class="item" data-item="mode">
  <span class="ic"><Icon name="mouse" /></span>
  <label for={id} class="item-label">{ru ? "Режим записи" : "Recording mode"}</label>
  <span class="choice">
    <select {id} {value} {disabled} onchange={(e) => change(e.currentTarget)}>
      <option value="toggle">{ru ? "По нажатию" : "Toggle"}</option>
      <option value="push_to_talk">{ru ? "Удержание" : "Hold to record"}</option>
    </select>
    <span class="drop"><Icon name="down" size={15} /></span>
  </span>
</div>
