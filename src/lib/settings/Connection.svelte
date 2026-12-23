<script lang="ts">
  import { tick } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { config, feedback, refreshFeedback, section as currentSection } from "$lib/app";
  import Icon from "$lib/Icon.svelte";
  import Rhythm from "$lib/workspace/Rhythm.svelte";
  import { keyParts } from "./shortcut";

  let { disabled }: { disabled: boolean } = $props();
  const t = (en: string, ru: string) => $config.ui_language === "ru" ? ru : en;
  const pages = {
    billing: "https://platform.openai.com/settings/organization/billing",
    limits: "https://platform.openai.com/settings/organization/limits",
    keys: "https://platform.openai.com/settings/organization/api-keys",
    project: "https://platform.openai.com/settings/",
  };
  const pageLabels = $derived({
    billing: t("API billing", "Оплата API"),
    limits: t("API limits", "Лимиты API"),
    keys: t("API keys", "Ключи API"),
    project: t("Project settings", "Настройки проекта"),
  });
  let failedLink = $state("");
  async function openPage(page: keyof typeof pages) {
    failedLink = "";
    try {
      await openUrl(pages[page]);
    } catch {
      failedLink = pages[page];
    }
  }

  type Stage = "missing" | "checking" | "accepted" | "rejected" | "unverified"
    | "checked" | "offline" | "storage" | "unreadable" | "invalid";
  let replacing = $state(false);
  let input = $state("");
  let field = $state<HTMLInputElement>();
  let replaceButton = $state<HTMLButtonElement>();
  let pending = $state<"save" | "recheck" | null>(null);
  let checked = $state<Stage>("missing");
  let checkError = $state("");
  let recheckFailed = $state(false);
  let revision = 0;
  let stored = $derived($feedback.key);
  let form = $derived(replacing || stored.state === "missing");
  let checkMessage = $derived(form ? checkError : stored.state === "unverified" ? stored.message : "");
  let code = $derived(checkMessage.match(/HTTP \d{3}/)?.[0]);
  let stage: Stage = $derived.by(() => {
    const status = form ? checked : stored.state;
    if (status !== "unverified") return status;
    if (/network|timeout/i.test(checkMessage)) return "offline";
    if (/key store|keychain|read the key status/i.test(checkMessage)) return "unreadable";
    if (/invalid api key format/i.test(checkMessage)) return "invalid";
    return "unverified";
  });
  let rejected = $derived(stage === "rejected" || stage === "invalid");
  let invalid = $derived(rejected || stage === "storage");
  let ready = $derived(stage === "accepted");
  let waiting = $derived(stage === "checking");
  let locked = $derived(disabled || pending !== null);

  const headings = $derived({
    missing: replacing ? t("Replace API key", "Замена ключа") : t("Welcome to Voice Dictator", "Добро пожаловать в Voice Dictator"),
    checking: t("Checking the key…", "Проверяем ключ…"),
    accepted: t("Ready to dictate", "Можно диктовать"),
    checked: t("Key verified", "Ключ проверен"),
    rejected: t("Key rejected", "Ключ отклонён"),
    invalid: t("Invalid key format", "Неверный формат ключа"),
    offline: t("No connection", "Нет подключения"),
    unverified: t("Couldn’t verify access", "Не удалось проверить доступ"),
    storage: t("Couldn’t save the key", "Не удалось сохранить ключ"),
    unreadable: t("Couldn’t read the key", "Не удалось прочитать ключ"),
  });
  const descriptions = $derived({
    missing: replacing ? t("Current key stays saved until replaced", "Старый ключ сохранён до замены")
      : t("Connect OpenAI for speech recognition", "Подключите OpenAI для распознавания речи"),
    checking: t("Waiting for OpenAI", "Ждём ответа от OpenAI"),
    accepted: $config.recording_mode === "toggle" ? t("Start and stop", "Запуск и остановка") : t("Hold to record", "Запись при удержании"),
    checked: t("Save the key to start dictating", "Сохраните ключ для диктовки"),
    rejected: t("Use a different OpenAI key", "Укажите другой ключ OpenAI"),
    invalid: t("Check the key you entered", "Проверьте введённый ключ"),
    offline: t("Check your internet connection", "Проверьте подключение к интернету"),
    unverified: code === "HTTP 403" ? t("Check key permissions", "Проверьте разрешения ключа") : t("Try checking again later", "Повторите проверку позже"),
    storage: t("Device key storage unavailable", "Хранилище ключей недоступно"),
    unreadable: t("Check access to your key store", "Проверьте доступ к хранилищу ключей"),
  });
  const hint = $derived.by(() => {
    if (!form && $feedback.rejected && stage === "unverified") {
      return t("Previously rejected key · Replace or check again", "Ключ был отклонён · Замените или проверьте снова");
    }
    if (recheckFailed) return t("Couldn’t start a new check", "Не удалось запустить проверку");
    if (ready || stage === "checked") return t("Balance and model access not checked", "Баланс и доступ к моделям не проверялись");
    if (stage === "missing") return t("Your key will be stored on this device", "Ключ сохранится на этом устройстве");
    if (stage === "storage") return t("Your key is still in the field", "Ключ остался в поле ввода");
    if (stage === "unreadable") return t("Try checking again", "Повторите проверку");
    if (rejected) return form ? t("Check a different key", "Проверьте другой ключ")
      : t("Recording unavailable until you replace the key", "Запись недоступна до замены ключа");
    return form ? t("You can verify the key later", "Проверку можно отложить")
      : t("Your saved key is unchanged", "Сохранённый ключ не изменился");
  });

  // Responses belong to one revision of the draft, never to the saved key.
  function resetCheck() {
    revision++;
    checked = "missing";
    checkError = "";
    recheckFailed = false;
  }

  async function validate() {
    const key = input.trim();
    if (locked || !key || waiting) return;
    const request = ++revision;
    checked = "checking";
    checkError = "";
    try {
      const ok = await invoke<boolean>("validate_api_key", { key });
      if (request === revision) checked = ok ? "checked" : "rejected";
    } catch (error) {
      if (request !== revision) return;
      checked = "unverified";
      checkError = typeof error === "string" ? error : "";
    }
  }

  async function editKey(edit: boolean) {
    if (locked) return;
    resetCheck();
    input = "";
    replacing = edit;
    failedLink = "";
    await tick();
    (edit ? field : replaceButton)?.focus();
  }

  async function saveKey() {
    const key = input.trim();
    if (!key || locked || rejected) return;
    pending = "save";
    resetCheck();
    try {
      await invoke("save_api_key", { key });
    } catch {
      checked = "storage";
      pending = null;
      await tick();
      field?.focus();
      return;
    }
    input = "";
    replacing = false;
    await refreshFeedback();
    pending = null;
    await tick();
    replaceButton?.focus();
  }

  async function recheck() {
    if (locked || waiting) return;
    pending = "recheck";
    recheckFailed = false;
    try {
      await invoke("recheck_api_key");
      await refreshFeedback();
    } catch {
      // Failing to start a check cannot clear a previous HTTP 401.
      recheckFailed = true;
    } finally {
      pending = null;
    }
  }
</script>

<section class="plug" class:invalid class:verified={ready || stage === "checked"} class:waiting>
  <div class="intro" role="status" aria-live="polite">
    <div class="art" aria-hidden="true"><Rhythm /></div>
    <h2>{#if ready}<Icon name="checked" size={20} />{/if}{headings[stage]}</h2>
    <p class:shortcut={ready}>
      <span>{descriptions[stage]}</span>
      {#if ready}
        <span class="keys">
          {#each keyParts($config.hotkey, $config.ui_language === "ru") as part}
            <kbd>{part}</kbd>
          {/each}
        </span>
      {:else if code}
        <span> · {code}</span>
      {/if}
    </p>
  </div>

  <div class="keyline">
    <h3 id="key-name"><Icon name="key" size={16} />{t("OpenAI API key", "Ключ API OpenAI")}</h3>
    <div class="entry">
      {#if form}
        <input bind:this={field} bind:value={input} type="password" aria-labelledby="key-name"
          aria-invalid={rejected} aria-describedby="key-hint" placeholder="sk-…" autocomplete="off"
          autocapitalize="off" spellcheck="false" disabled={locked} oninput={resetCheck} />
        <button class="action" onclick={validate} disabled={locked || !input.trim() || waiting || stage === "checked"}>
          <Icon name={waiting ? "timer" : "checked"} size={16} />
          {waiting ? t("Checking…", "Проверка…") : t("Check", "Проверить")}
        </button>
      {:else}
        <div class="stored">
          <Icon name="lock" size={18} />
          {#if stage === "unreadable"}
            {t("Key status unknown", "Статус ключа неизвестен")}
          {:else if ready}
            {t("Verified and saved on this device", "Проверен и сохранён на устройстве")}
          {:else}
            {t("Key saved on this device", "Ключ сохранён на устройстве")}
          {/if}
        </div>
        <button class="action" bind:this={replaceButton} disabled={locked} onclick={() => editKey(true)}>
          <Icon name="pencil" size={16} />{t("Replace", "Заменить")}
        </button>
      {/if}
    </div>
    <div id="key-hint" class="hint" role="status">
      <Icon name={invalid || recheckFailed ? "warn" : "info"} size={16} />
      <span>{hint}</span>
    </div>
  </div>

  {#if $feedback.issue}
    {@const issue = $feedback.issue}
    <div class="issue" role="alert">
      <Icon name="warn" size={17} />
      <div>
        <strong>{issue.title}</strong>
        <p>{issue.detail}</p>
      </div>
      {#if issue.action}
        {@const action = issue.action}
        <button class="link" onclick={() => openPage(action)}>{pageLabels[action]} ↗</button>
      {/if}
    </div>
  {/if}

  {#if failedLink}
    <p class="link-error" role="alert">{t("Open in browser", "Откройте в браузере")} · {failedLink}</p>
  {/if}

  <footer>
    {#if $feedback.issue?.action !== "keys"}
      <button class="link" onclick={() => openPage("keys")}>{t("Manage API keys", "Ключи API")} ↗</button>
    {/if}
    <div class="pair">
      {#if form}
        {#if replacing}
          <button class="action secondary" onclick={() => editKey(false)} disabled={locked}>
            <Icon name="x" size={16} />{t("Cancel", "Отмена")}
          </button>
        {/if}
        <button class="action save" onclick={saveKey} disabled={locked || !input.trim() || rejected}>
          <Icon name="check" size={16} />
          {pending === "save" ? t("Saving…", "Сохранение…") : t("Save", "Сохранить")}
        </button>
      {:else}
        <button class="action secondary" onclick={recheck} disabled={locked || waiting}>
          <Icon name={waiting ? "timer" : "reset"} size={16} />
          {waiting ? t("Checking…", "Проверка…") : t("Check", "Проверить")}
        </button>
        {#if !rejected && !$feedback.rejected && !waiting && stage !== "unreadable"}
          <button class="action save" onclick={() => $currentSection = "home"}>
            <Icon name="connect" size={16} />{t("Dictation", "Диктовка")}
          </button>
        {/if}
      {/if}
    </div>
  </footer>
</section>

<style>
  .plug {
    --accent-key: var(--yellow);
    display: flex;
    flex: 1 0 auto;
    flex-direction: column;
    gap: 16px;
    padding-bottom: 3px;
  }
  .verified { --accent-key: var(--ok) }
  .waiting { --accent-key: var(--cyan) }
  .invalid { --accent-key: var(--peach) }
  .intro {
    position: relative;
    isolation: isolate;
    overflow: hidden;
    display: flex;
    min-height: 104px;
    flex-direction: column;
    justify-content: center;
    gap: 6px;
    padding: 17px 20px;
    border-radius: 6px;
    background: linear-gradient(112deg, var(--well), color-mix(in srgb, var(--well) 78%, var(--blue)));
    box-shadow: var(--sink);
  }
  .art {
    position: absolute;
    inset: 0 2% 0 auto;
    width: 38%;
    mask-image: linear-gradient(90deg, transparent, #0003 32%, #000 85%);
    opacity: .8;
    z-index: -1;
  }
  .intro h2 {
    font-size: 20px;
    line-height: 1.26;
    max-width: 90%;
    text-wrap: balance;
  }
  .intro h2 :global(svg) { color: var(--ok); vertical-align: -2px; margin-right: 8px; display: inline-block }
  .intro p { color: var(--sub); font: 400 13px/19px var(--font); text-wrap: balance }
  .intro p:not(.shortcut) { max-width: 77% }
  .shortcut { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; margin-top: 3px }
  .shortcut .keys { flex-wrap: wrap }
  .shortcut kbd { font: 500 12px/17px var(--font); padding: 3px 6px }
  .keyline { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px }
  h3 { display: flex; align-items: center; gap: 7px; font: 600 14px/19px var(--font) }
  h3 :global(svg), .issue :global(svg) { color: var(--yellow) }
  .entry { display: flex; align-items: center; gap: 8px }
  .entry :global(svg) { color: var(--cyan) }
  .entry .action { flex: 0 0 var(--pair); padding-inline: 6px; min-height: var(--pair-height) }
  input, .stored {
    flex: 1;
    min-width: 0;
    color: var(--sub);
    font: 400 13px/20px var(--font);
    overflow-wrap: anywhere;
  }
  input {
    min-height: var(--pair-height);
    background: var(--well);
    box-shadow: var(--push);
    padding: 8px 12px;
    color: var(--ink);
    border-radius: 4px;
    letter-spacing: .7px;
  }
  input::placeholder { color: var(--sub) }
  .stored { display: flex; align-items: center; gap: 9px }
  .stored :global(svg), .hint :global(svg) { color: var(--accent-key) }
  .hint, .issue {
    display: flex;
    align-items: start;
    gap: 8px;
    font: 400 12.5px/18px var(--font);
    color: var(--sub);
  }
  .invalid .hint, .link-error { color: var(--peach) }
  .issue { gap: 10px; align-items: center; flex-wrap: wrap }
  .issue > div { flex: 1 0 13em; overflow-wrap: anywhere }
  .issue strong { color: var(--ink) }
  .issue .link { margin-left: auto; flex: none }
  .link-error { overflow-wrap: anywhere }
  .link { color: var(--blue); font-size: 13px; white-space: nowrap; padding: 7px 0 }
  .link:hover { text-decoration: underline }
  footer { margin-top: auto; display: flex; align-items: center; gap: 8px; flex-wrap: wrap }
  .pair { margin-left: auto }
  .secondary :global(svg) { color: var(--sub) }
  .save :global(svg) { color: var(--ok) }
  .action:disabled :global(svg) { color: var(--sub) }
  @container (max-width: 540px) {
    .art { opacity: .4; width: 32% }
    .intro { padding: 14px }
    .intro h2 { font-size: 18px; max-width: 100% }
    .intro p:not(.shortcut) { max-width: 100% }
  }
  @container (max-width: 330px) {
    .entry { flex-wrap: wrap; justify-content: flex-end }
    input, .stored { flex-basis: 100% }
  }
</style>
