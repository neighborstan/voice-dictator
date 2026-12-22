<script lang="ts">
  import { page } from "$app/state";
  import { connectPage, loadConfig, loadError, ready } from "$lib/app";
  import "$lib/fonts.css";
  import "$lib/workspace.css";

  let { children } = $props();
  const workspace = $derived(page.route.id === "/settings");
  $effect(() => {
    if (workspace || page.route.id === "/result") return connectPage(workspace);
  });
</script>

{#if workspace && !$ready}
  <main class="loading" role="status">
    <img src="/rhythm.svg" width="32" height="32" alt="" />
    {#if $loadError}
      Could not open settings
      <button class="action" onclick={loadConfig}>Retry</button>
    {:else}
      Voice Dictator
    {/if}
  </main>
{:else}
  {@render children()}
{/if}

<style>
  .loading {
    height: 100dvh;
    display: flex;
    gap: 12px;
    align-items: center;
    justify-content: center;
    color: var(--ink);
    background: var(--canvas);
    font-weight: 650;
  }
</style>
