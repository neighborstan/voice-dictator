<script lang="ts">
  import { onMount, tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import Icon from "$lib/Icon.svelte";
  import { fitPopup } from "$lib/popup-size";
  import { clock } from "../indicator/Toast.svelte";

  type Item = {
    action: string;
    label: string;
    icon: string;
    tone: string;
    shortcut?: string;
    disabled: boolean;
  };

  type Frame = {
    revision: number;
    language: string;
    theme: string;
    status: string;
    tone: string;
    recording: boolean;
    elapsedMs: number | null;
    items: Item[];
    issue: { title: string; detail: string } | null;
    confirm: string | null;
  };

  let frame = $state<Frame>();
  let ru = $derived(frame?.language === "ru");
  let seconds = $state(0);
  let panel: HTMLDivElement;

  function buttons() {
    return Array.from(panel.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"));
  }

  function run(action: string) {
    if (!frame) return;
    void invoke("tray_action", { revision: frame.revision, action })
      .catch(() => console.warn("Could not run tray action"));
  }

  function navigate(event: KeyboardEvent) {
    if (!frame || event.ctrlKey || event.altKey || event.metaKey) return;
    if (event.key === "Escape") {
      event.preventDefault();
      run("close");
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      if (!event.repeat && document.activeElement instanceof HTMLButtonElement) {
        document.activeElement.click();
      }
      return;
    }
    const items = buttons();
    if (!items.length) return;
    const index = items.findIndex((item) => item === document.activeElement);
    let next: number;
    switch (event.key) {
      case "Home": next = 0; break;
      case "End": next = items.length - 1; break;
      case "ArrowUp":
      case "ArrowLeft": next = index - 1; break;
      case "ArrowDown":
      case "ArrowRight": next = index + 1; break;
      case "Tab": next = index + (event.shiftKey ? -1 : 1); break;
      default: return;
    }
    event.preventDefault();
    items[(next + items.length) % items.length].focus();
  }

  onMount(() => {
    let disposed = false;
    let timer: ReturnType<typeof setInterval> | undefined;
    async function update(next: Frame) {
      if (disposed || next.revision <= (frame?.revision ?? 0)) return;
      clearInterval(timer);
      document.documentElement.lang = next.language;
      document.documentElement.dataset.theme = next.theme;
      const active = document.activeElement instanceof HTMLButtonElement
        ? document.activeElement.dataset.action : undefined;
      frame = next;
      seconds = Math.floor((next.elapsedMs ?? 0) / 1000);
      if (next.recording) {
        const start = performance.now() - (next.elapsedMs ?? 0);
        timer = setInterval(() => {
          seconds = Math.floor((performance.now() - start) / 1000);
        }, 200);
      }
      await tick();
      if (disposed || frame?.revision !== next.revision) return;
      const items = buttons();
      const preferred = next.confirm ? "close" : active;
      const selected = items.find((item) => item.dataset.action === preferred)
        ?? items.find((item) => item.classList.contains("control"))
        ?? items[0];
      selected?.focus({ preventScroll: true });
      selected?.scrollIntoView({ block: "nearest", inline: "nearest" });
    }

    const subscription = listen<Frame>("tray-changed", ({ payload }) => void update(payload));
    void subscription
      .then(() => { if (!disposed) return invoke("get_tray"); })
      .catch(() => console.warn("Could not initialise tray menu"));

    return () => {
      disposed = true;
      clearInterval(timer);
      void subscription.then((unlisten) => unlisten()).catch(() => {});
    };
  });
</script>

<svelte:window onkeydown={navigate} />

<div class="panel" bind:this={panel}>
  {#if frame?.confirm}
    <div role="alertdialog" aria-modal="true" aria-labelledby="question" aria-describedby="reason" class="confirm"
      use:fitPopup={{ revision: frame.revision, width: 298 }}>
      <h2 id="question"><Icon name="alert" />{ru ? "Выйти из приложения?" : "Exit Voice Dictator?"}</h2>
      <p id="reason">{frame.confirm}</p>
      <div class="commands">
        <button type="button" class="action" data-action="confirm" onclick={() => run("confirm")}>
          <Icon name="quit" />{ru ? "Выйти" : "Exit"}
        </button>
        <button type="button" class="action" data-action="close" onclick={() => run("close")}>
          <Icon name="check" />{ru ? "Продолжить" : "Continue"}
        </button>
      </div>
    </div>
  {:else if frame}
    <div class="menu" role="dialog" aria-label={ru ? "Меню трея" : "Tray menu"}
      use:fitPopup={{ revision: frame.revision, width: 298 }}>
      <header>
        <img src="/rhythm.svg" width="32" height="32" alt="" />
        <div>
          <h1>Voice <span>Dictator</span></h1>
          <p><i aria-hidden="true" style:background={"var(--" + frame.tone + ")"}></i>{frame.status}</p>
        </div>
        {#if frame.elapsedMs != null}<span class="time">{clock(seconds)}</span>{/if}
      </header>
      {#if frame.issue}
        <div class="problem">
          <button type="button" class="details" data-action="details" onclick={() => run("details")}>
            <strong>{frame.issue.title}</strong>
            <span>{frame.issue.detail}</span>
          </button>
          <button type="button" class="dismiss" data-action="dismiss" onclick={() => run("dismiss")}
            aria-label={ru ? "Убрать" : "Dismiss"} title={ru ? "Убрать" : "Dismiss"}>
            <Icon name="cancel" />
          </button>
        </div>
      {/if}
      <div class="items">
        {#each frame.items as item, index (item.action)}
          <button type="button" class:control={index === 0} disabled={item.disabled} data-action={item.action}
            style:--tone={"var(--" + item.tone + ")"} onclick={() => run(item.action)}>
            <Icon name={item.icon} />
            <span>{item.label}</span>
            {#if item.shortcut}<small title={item.shortcut}>{item.shortcut}</small>{/if}
          </button>
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  :global(html), :global(body) {
    margin: 0;
    background: transparent;
    overflow: hidden;
  }
  .panel {
    height: 100vh;
    overflow: auto;
    scrollbar-width: thin;
    overscroll-behavior: contain;
    user-select: none;
    border-radius: 6px;
  }
  .menu, .confirm {
    background: var(--canvas);
    color: var(--ink);
    box-shadow: var(--float);
    border: 1px solid var(--edge);
    border-radius: 6px;
    min-width: 240px;
  }
  .menu { padding: 0 9px 7px; }
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 4px;
    height: 63px;
  }
  img { border-radius: 6px; box-shadow: var(--cast); }
  h1 { font: 700 16px/21px var(--font); letter-spacing: -.5px; }
  h1 span { font-weight: 400; }
  header p {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--sub);
    margin-top: 1px;
    font: 500 12px/17px var(--font);
  }
  i { width: 6px; height: 6px; border-radius: 50%; }
  .time {
    margin-left: auto;
    font: 500 13px/18px var(--font);
    font-variant-numeric: tabular-nums;
    color: var(--sub);
  }
  .items { display: grid; grid-template-columns: minmax(0, 1fr); gap: 2px; }
  .items button {
    justify-content: flex-start;
    gap: 10px;
    font-weight: 500;
    height: 35px;
    text-align: left;
  }
  .items button :global(svg) { color: var(--tone); flex: none; }
  .items button span { white-space: nowrap; }
  .items button.control {
    background: var(--bevel), var(--face);
    box-shadow: var(--lift);
    height: 38px;
    font-weight: 600;
    margin-bottom: 5px;
  }
  .items button.control:hover:enabled { background-color: var(--face-hi); }
  .items button:active:enabled { box-shadow: var(--push); background: var(--well); }
  button:focus-visible { outline-offset: -2px; }
  small {
    margin-left: auto;
    color: var(--sub);
    font: 400 11.5px/17px var(--font);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .problem {
    display: flex;
    align-items: center;
    gap: 5px;
    padding: 4px;
    min-height: 93px;
    margin-bottom: 9px;
    background: var(--well);
    box-shadow: var(--push);
    border-radius: 6px;
  }
  .details {
    overflow-wrap: anywhere;
    text-align: left;
    flex: 1;
    flex-direction: column;
    align-items: flex-start;
    padding: 4px 6px;
    gap: 2px;
    color: var(--sub);
    font: 400 12px/16px var(--font);
  }
  .details strong { color: var(--yellow); font: 600 13px/18px var(--font); }
  .dismiss { width: 32px; padding: 6px; }
  .confirm { display: flex; flex-direction: column; padding: 16px; min-height: 152px; }
  h2 { display: flex; align-items: center; gap: 8px; font: 600 16px/21px var(--font); }
  h2 :global(svg) { color: var(--yellow); }
  .confirm p { margin: 6px 0; color: var(--sub); font: 400 13px/18px var(--font); }
  .commands { display: grid; gap: 8px; grid-template-columns: 1fr 1fr; margin-top: auto; }
  .commands .action { width: 100%; min-width: 0; padding: 6px; }
  .commands button:first-child :global(svg) { color: var(--peach); }
  .commands button:last-child :global(svg) { color: var(--ok); }
</style>
