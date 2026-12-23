<script lang="ts">
  // Ajustes → Telegram: bot propio para hablar con el agente desde el teléfono.
  // Armado como guía: 1) el bot, 2) vincular la cuenta, 3) opciones.
  // La conversación de Telegram es aparte del chat de la app: acá no se muestra.
  import { untrack } from "svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage, timeAgo } from "./format";
  import { GOOD_MORNING, isGoodMorning } from "./routines";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { TelegramSettings, TelegramStatus } from "./types";

  const HOURS = Array.from({ length: 24 }, (_, h) => h);
  const hh = (h: number) => `${String(h).padStart(2, "0")}:00`;

  let tg = $derived(app.telegram);

  // Al abrir la sección, estado fresco.
  $effect(() => {
    if (app.connected) untrack(() => app.refreshTelegram());
  });

  /** Acción en curso (para deshabilitar botones y mostrar el spinner). */
  let busy = $state<string | null>(null);
  let confirming = $state<"token" | "unpair" | "chat" | null>(null);

  async function act(name: string, fn: () => Promise<TelegramStatus | void>, okText?: string) {
    busy = name;
    confirming = null;
    try {
      const st = await fn();
      if (st) app.telegram = st;
      if (okText) app.toast("ok", okText);
      return true;
    } catch (e) {
      app.toast("error", errorMessage(e));
      return false;
    } finally {
      busy = null;
    }
  }

  // ---------------------------------------------------------------- paso 1: bot
  let token = $state("");
  let tokenError = $state<string | null>(null);

  async function saveToken() {
    const t = token.trim();
    if (!t) return;
    busy = "token";
    tokenError = null;
    try {
      const st = await api.telegramSetToken(t);
      app.telegram = st;
      token = "";
      app.toast("ok", st.botUsername ? `Bot @${st.botUsername} conectado` : "Token guardado");
    } catch (e) {
      tokenError = errorMessage(e);
    } finally {
      busy = null;
    }
  }

  // ---------------------------------------------------------------- paso 2: vincular
  let now = $state(Date.now() / 1000);
  let pairing = $derived(tg && !tg.paired ? (tg.pairing ?? null) : null);
  let remaining = $derived(pairing ? Math.max(0, Math.round(pairing.expiresAt - now)) : 0);
  let expired = $derived(!!pairing && remaining <= 0);
  let waiting = $derived(!!pairing && !expired);
  const mmss = (s: number) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;

  // Cuenta regresiva y, por las dudas, un vistazo periódico mientras se espera
  // (el aviso normal llega por `telegramChanged`).
  $effect(() => {
    if (!waiting) return;
    const tick = setInterval(() => (now = Date.now() / 1000), 1000);
    const poll = setInterval(() => app.refreshTelegram(), 5000);
    return () => {
      clearInterval(tick);
      clearInterval(poll);
    };
  });

  // Aviso cuando la vinculación se completa mientras mirás.
  let wasWaiting = false;
  $effect(() => {
    const t = tg;
    if (!t) return;
    if (wasWaiting && t.paired) app.toast("ok", `Vinculado con ${t.pairedName ?? "tu cuenta de Telegram"}`);
    wasWaiting = !!t.pairing && !t.paired;
  });

  function startPairing() {
    now = Date.now() / 1000;
    act("pair", () => api.telegramStartPairing());
  }

  async function copyCode(code: string) {
    try {
      await navigator.clipboard.writeText(`/start ${code}`);
      app.toast("ok", "Copiado: pegalo en el chat con el bot");
    } catch {
      app.toast("error", "No se pudo copiar");
    }
  }

  // ---------------------------------------------------------------- paso 3: opciones
  let form = $state<TelegramSettings | null>(null);
  /** Lo que se cargó en el formulario (para saber si hay cambios). */
  let base = $state<TelegramSettings | null>(null);
  let dirty = $derived(!!form && !!base && JSON.stringify(form) !== JSON.stringify(base));

  function loadForm(s: TelegramSettings) {
    form = { ...s };
    base = { ...s };
  }

  // Si cambia desde otro lado y no hay cambios sin guardar, se refleja.
  $effect(() => {
    const s = tg?.settings;
    if (s) untrack(() => !dirty && loadForm(s));
  });

  let minutesError = $derived.by(() => {
    if (!form) return null;
    const m = Number(form.idleMinutes);
    return Number.isInteger(m) && m >= 10 && m <= 1440 ? null : "Entre 10 y 1440 minutos.";
  });

  async function saveSettings() {
    if (!form || minutesError) return;
    const settings: TelegramSettings = {
      ...form,
      idleMinutes: Number(form.idleMinutes),
      quietFrom: Number(form.quietFrom),
      quietTo: Number(form.quietTo),
    };
    const ok = await act("settings", () => api.telegramSetSettings(settings), "Ajustes de Telegram guardados");
    if (ok && app.telegram) loadForm(app.telegram.settings);
  }

  // ---------------------------------------------------------------- rutina de buenos días
  let hasGoodMorning = $derived(app.routines.some(isGoodMorning));
  let createdRoutine = $state(false);

  async function createGoodMorning() {
    busy = "routine";
    try {
      await api.createRoutine(GOOD_MORNING);
      app.toast("ok", `Rutina «${GOOD_MORNING.name}» creada`);
      createdRoutine = true;
      app.refreshRoutines();
    } catch (e) {
      app.toast("error", errorMessage(e));
    } finally {
      busy = null;
    }
  }

  // ---------------------------------------------------------------- estado
  let line = $derived.by((): { kind: "ok" | "warn" | "off" | "err"; text: string } | null => {
    const t = tg;
    if (!t) return null;
    if (!t.hasToken) return { kind: "off", text: "Sin configurar: seguí los pasos de abajo." };
    if (t.error) return { kind: "err", text: `Desconectado: ${t.error}` };
    if (!t.settings.enabled) return { kind: "off", text: "Desactivado: el bot no escucha mensajes (activalo en Opciones)." };
    if (t.connected) return { kind: "ok", text: "Conectado: el bot está recibiendo mensajes." };
    return { kind: "warn", text: "Conectando con Telegram…" };
  });
</script>

<SettingsSection icon="send" title="Telegram">
  {#snippet description()}
    Hablá con {chat.agentName} desde el teléfono con un bot de Telegram propio. Es el mismo agente —perfil, memoria, rutinas y
    herramientas—, pero la conversación de Telegram va aparte: no se mezcla con el chat de la app.
  {/snippet}

  {#if !app.connected}
    <p class="faint">Conectate al worker para configurar Telegram.</p>
  {:else if !tg}
    {#if app.telegramError}
      <p class="err"><Icon name="alert" size={14} /> No se pudo consultar el worker: {app.telegramError}</p>
      <div class="row-end">
        <button class="btn" onclick={() => app.refreshTelegram()}><Icon name="refresh" size={14} /> Probar de nuevo</button>
      </div>
    {:else}
      <p class="faint"><Icon name="loader" size={14} class="spin" /> Consultando el worker…</p>
    {/if}
  {:else if line}
    <p class={["state", line.kind]}>
      <span class="dot"></span>
      <span>{line.text}</span>
    </p>
    {#if tg.paired && tg.pairedName}
      <p class="faint small sub">Cuenta vinculada: {tg.pairedName}</p>
    {/if}
    {#if tg.lastActivityAt}
      <p class="faint small sub">Última actividad del servidor: {timeAgo(new Date(tg.lastActivityAt * 1000).toISOString())}</p>
    {/if}
  {/if}
</SettingsSection>

{#if tg && app.connected}
  <!-- Paso 1 -->
  <SettingsSection icon={tg.hasToken ? "check" : "key"} title="Paso 1 · Tu bot">
    {#snippet description()}
      {tg.hasToken ? "El bot está creado y el worker tiene su token." : "Creá un bot en Telegram y pegá su token acá."}
    {/snippet}

    {#if !tg.hasToken}
      <ol class="steps">
        <li>
          En Telegram, abrí
          <button class="link" onclick={() => openUrl("https://t.me/BotFather")}>
            @BotFather <Icon name="external" size={11} />
          </button>
          (el bot oficial para crear bots).
        </li>
        <li>Mandale <span class="mono">/newbot</span> y elegí un nombre y un usuario (tiene que terminar en «bot»).</li>
        <li>Copiá el token que te da (algo como <span class="mono">123456789:AAE…</span>) y pegalo acá.</li>
      </ol>
      <form class="field-row" onsubmit={(e) => { e.preventDefault(); saveToken(); }}>
        <input
          class="input mono grow"
          type="password"
          bind:value={token}
          placeholder="Token del bot"
          autocomplete="off"
          spellcheck="false"
          aria-label="Token del bot"
        />
        <button class="btn primary" disabled={!token.trim() || busy === "token"}>
          {#if busy === "token"}<Icon name="loader" size={14} class="spin" />{/if} Guardar
        </button>
      </form>
      {#if busy === "token"}
        <p class="faint small sub">Verificando el token con Telegram…</p>
      {:else if tokenError}
        <p class="err small sub"><Icon name="alert" size={13} /> {tokenError}</p>
      {/if}
      <p class="faint small sub">El token se guarda en el worker y nunca vuelve a la app.</p>
    {:else}
      <div class="row">
        <span class="dim">Bot</span>
        {#if tg.botUsername}
          <button class="link strong" onclick={() => openUrl(`https://t.me/${tg.botUsername}`)}>
            @{tg.botUsername} <Icon name="external" size={11} />
          </button>
        {:else}
          <span class="faint">(sin nombre todavía)</span>
        {/if}
        <span class="grow"></span>
        {#if confirming === "token"}
          <span class="faint small">Se desvincula tu cuenta y el bot deja de responder.</span>
          <button class="btn sm solid-danger" onclick={() => act("token", () => api.telegramRemoveToken(), "Token quitado")}>
            <Icon name="check" size={13} /> Quitar
          </button>
          <button class="btn sm icon" title="Cancelar" onclick={() => (confirming = null)}><Icon name="x" size={13} /></button>
        {:else}
          <button class="btn sm danger" onclick={() => (confirming = "token")} disabled={!!busy}>
            {#if busy === "token"}<Icon name="loader" size={13} class="spin" />{/if} Quitar token
          </button>
        {/if}
      </div>
    {/if}
  </SettingsSection>

  <!-- Paso 2 -->
  <SettingsSection icon={tg.paired ? "check" : "lock"} title="Paso 2 · Vincular tu cuenta">
    {#snippet description()}
      Así el bot sabe que sos vos: sólo la cuenta vinculada puede hablarle.
    {/snippet}

    {#if !tg.hasToken}
      <p class="faint small">Primero guardá el token del bot.</p>
    {:else if tg.paired}
      <div class="row">
        <span class="badge accent"><Icon name="check" size={11} /> Vinculado</span>
        <span>con <strong>{tg.pairedName ?? "tu cuenta"}</strong></span>
      </div>
      <div class="row actions-row">
        <button class="btn sm" onclick={() => act("test", () => api.telegramTest(), "Mensaje de prueba enviado: fijate en Telegram")} disabled={!!busy}>
          <Icon name={busy === "test" ? "loader" : "send"} size={13} class={busy === "test" ? "spin" : ""} /> Mandar mensaje de prueba
        </button>
        <span class="grow"></span>
        {#if confirming === "unpair"}
          <span class="faint small">El bot deja de responderle a esa cuenta.</span>
          <button class="btn sm solid-danger" onclick={() => act("unpair", () => api.telegramUnpair(), "Cuenta desvinculada")}>
            <Icon name="check" size={13} /> Desvincular
          </button>
          <button class="btn sm icon" title="Cancelar" onclick={() => (confirming = null)}><Icon name="x" size={13} /></button>
        {:else}
          <button class="btn sm danger" onclick={() => (confirming = "unpair")} disabled={!!busy}>Desvincular</button>
        {/if}
      </div>
    {:else if pairing && !expired}
      <div class="pairing">
        <p class="small">Desde el teléfono, abrí el link (se abre Telegram con el bot) y tocá <strong>Iniciar</strong>. O mandale al bot:</p>
        <div class="code-row">
          <span class="code mono">/start {pairing.code}</span>
          <button class="btn sm icon" title="Copiar" onclick={() => copyCode(pairing!.code)}><Icon name="copy" size={13} /></button>
        </div>
        <button class="link url mono" onclick={() => openUrl(pairing!.link)}>{pairing.link}</button>
        <p class="waiting">
          <Icon name="loader" size={13} class="spin" />
          <span>Esperando que mandes el código al bot… <span class="faint">vence en {mmss(remaining)}</span></span>
        </p>
        <div class="row actions-row">
          <button class="btn sm" onclick={() => openUrl(pairing!.link)}><Icon name="external" size={13} /> Abrir en Telegram</button>
          <span class="grow"></span>
          <button class="btn sm ghost" onclick={() => act("unpair", () => api.telegramUnpair())} disabled={!!busy}>Cancelar</button>
        </div>
      </div>
    {:else}
      {#if expired}
        <p class="warn-line small"><Icon name="alert" size={13} /> El código venció sin que llegara al bot.</p>
      {/if}
      <div class="row">
        <button class="btn primary" onclick={startPairing} disabled={!!busy}>
          {#if busy === "pair"}<Icon name="loader" size={14} class="spin" />{/if}
          {expired ? "Generar otro código" : "Vincular"}
        </button>
        <span class="faint small">Te da un código que dura unos minutos.</span>
      </div>
    {/if}
  </SettingsSection>

  <!-- Paso 3 -->
  {#if form}
    <SettingsSection icon="sliders" title="Paso 3 · Opciones">
      <div class="opts">
        <label class="switch">
          <input type="checkbox" bind:checked={form.enabled} />
          <span>Activado <span class="faint small">— el bot escucha y responde mensajes</span></span>
        </label>

        <div class="opt">
          <label class="switch">
            <input type="checkbox" bind:checked={form.allowTools} />
            <span>Puede ejecutar comandos desde Telegram</span>
          </label>
          <p class="faint small note">
            Pasan por la misma lista de vigilancia y el mismo juez que en la app.
            {#if !chat.toolsEnabled}
              Ahora los comandos de la IA están desactivados en
              <button class="link" onclick={() => app.openSettings("tools")}>Comandos de la IA</button>.
            {/if}
          </p>
        </div>

        <div class="opt">
          <label class="switch">
            <input type="checkbox" bind:checked={form.idleNudge} />
            <span>Aviso de inactividad</span>
          </label>
          <p class="faint small note">
            Si el servidor pasa un rato sin hacer nada, te escribe «Ey, ¿tenés alguna otra tarea?».
          </p>
          <div class={["nudge", { off: !form.idleNudge }]}>
            <div class="row">
              <span class="dim small">Después de</span>
              <input
                class={["input num", { invalid: !!minutesError }]}
                type="number"
                min="10"
                max="1440"
                bind:value={form.idleMinutes}
                aria-label="Minutos sin actividad"
              />
              <span class="dim small">minutos sin actividad</span>
            </div>
            {#if minutesError}<p class="err small note">{minutesError}</p>{/if}
            <div class="row">
              <span class="dim small">Sin avisos de</span>
              <select class="input hour" bind:value={form.quietFrom} aria-label="Silencio desde">
                {#each HOURS as h}<option value={h}>{hh(h)}</option>{/each}
              </select>
              <span class="dim small">a</span>
              <select class="input hour" bind:value={form.quietTo} aria-label="Silencio hasta">
                {#each HOURS as h}<option value={h}>{hh(h)}</option>{/each}
              </select>
            </div>
            <p class="faint small note">
              {#if Number(form.quietFrom) === Number(form.quietTo)}
                Avisa a cualquier hora (para silenciar, elegí dos horas distintas).
              {:else}
                Hora local del servidor. Si son iguales, avisa a cualquier hora.
              {/if}
            </p>
          </div>
        </div>
      </div>

      <div class="actions">
        {#if dirty}<button class="btn" onclick={() => tg && loadForm(tg.settings)}>Descartar</button>{/if}
        <button class="btn primary" onclick={saveSettings} disabled={!dirty || !!minutesError || busy === "settings"}>
          {#if busy === "settings"}<Icon name="loader" size={14} class="spin" />{/if} Guardar
        </button>
      </div>
    </SettingsSection>
  {/if}

  <SettingsSection icon="list" title="Conversación de Telegram">
    {#snippet description()}
      Se guarda aparte del chat de la app. Desde Telegram también podés empezar de cero mandándole
      <span class="mono">/nuevo</span> al bot.
    {/snippet}
    <div class="row">
      <span class="dim">{tg.messages === 1 ? "1 mensaje" : `${tg.messages} mensajes`}</span>
      <span class="grow"></span>
      {#if confirming === "chat"}
        <span class="faint small">No se puede deshacer.</span>
        <button
          class="btn sm solid-danger"
          onclick={() => act("chat", () => api.telegramClearChat().then(() => app.refreshTelegram()), "Conversación de Telegram borrada")}
        >
          <Icon name="check" size={13} /> Borrar
        </button>
        <button class="btn sm icon" title="Cancelar" onclick={() => (confirming = null)}><Icon name="x" size={13} /></button>
      {:else}
        <button class="btn sm danger" onclick={() => (confirming = "chat")} disabled={!tg.messages || !!busy}>
          <Icon name="trash" size={13} /> Borrar conversación de Telegram
        </button>
      {/if}
    </div>
  </SettingsSection>

  <SettingsSection icon="sparkles" title="Rutina de buenos días">
    {#snippet description()}
      Al prender la máquina del servidor, {chat.agentName} te escribe por Telegram: cómo está el servidor, si quedó algo
      pendiente y qué hay para hoy. Después la podés cambiar en Rutinas.
    {/snippet}
    {#if createdRoutine && hasGoodMorning}
      <div class="row">
        <span class="badge accent"><Icon name="check" size={11} /> Rutina creada</span>
        <button class="btn sm" onclick={() => (app.view = "routines")}>Ver rutinas <Icon name="chevron" size={13} /></button>
      </div>
    {:else}
      <div class="row">
        <button class="btn" onclick={createGoodMorning} disabled={hasGoodMorning || !tg.paired || !!busy}>
          <Icon name={busy === "routine" ? "loader" : "plus"} size={14} class={busy === "routine" ? "spin" : ""} />
          Crear rutina de buenos días
        </button>
        {#if hasGoodMorning}
          <span class="faint small">
            Ya tenés una rutina que te escribe por Telegram al prender el servidor.
            <button class="link" onclick={() => (app.view = "routines")}>Ver rutinas</button>
          </span>
        {:else if !tg.paired}
          <span class="faint small">Primero vinculá tu cuenta (paso 2).</span>
        {/if}
      </div>
    {/if}
  </SettingsSection>

  <section class="privacy card">
    <Icon name="shield" size={16} />
    <ul>
      <li>Sólo la cuenta vinculada puede hablar con el bot; los mensajes de cualquier otra se ignoran.</li>
      <li>Quien tenga acceso a tu cuenta de Telegram podría darle órdenes al agente: cuidala (verificación en dos pasos).</li>
      <li>Los mensajes pasan por los servidores de Telegram.</li>
    </ul>
  </section>
{/if}

<style>
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .sub {
    margin: 8px 0 0;
  }
  .err {
    color: var(--danger);
  }
  .err :global(svg),
  .faint :global(svg) {
    vertical-align: -2px;
  }
  .state {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin: 0;
    font-size: 13.5px;
    overflow-wrap: anywhere;
  }
  .state .dot {
    width: 8px;
    height: 8px;
    margin-top: 6px;
    flex-shrink: 0;
    border-radius: 50%;
    background: var(--text-faint);
  }
  .state.ok .dot {
    background: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .state.warn .dot {
    background: var(--warn);
    box-shadow: 0 0 0 3px var(--warn-soft);
  }
  .state.off .dot {
    background: transparent;
    border: 1.5px solid var(--text-faint);
  }
  .state.err {
    color: var(--danger);
  }
  .state.err .dot {
    background: var(--danger);
    box-shadow: 0 0 0 3px var(--danger-soft);
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    margin-top: 10px;
  }
  .steps {
    margin: 0 0 14px;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
    line-height: 1.5;
    color: var(--text-dim);
  }
  .link {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--accent);
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
  }
  .link.strong {
    font-weight: 600;
    text-decoration: none;
  }
  .link.strong:hover {
    text-decoration: underline;
  }
  .field-row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .field-row .grow {
    flex-basis: 200px;
  }
  .row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    min-width: 0;
  }
  .actions-row {
    margin-top: 12px;
  }
  .pairing {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 10px;
    min-width: 0;
  }
  .pairing p {
    margin: 0;
  }
  .pairing .actions-row {
    align-self: stretch;
    margin-top: 0;
  }
  .code-row {
    display: flex;
    align-items: center;
    gap: 8px;
    max-width: 100%;
  }
  .code {
    padding: 8px 14px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border-strong);
    font-size: 16px;
    letter-spacing: 0.04em;
    overflow-wrap: anywhere;
  }
  .url {
    display: inline;
    font-size: 12px;
    max-width: 100%;
    overflow-wrap: anywhere;
  }
  .waiting {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: var(--text-dim);
  }
  .waiting :global(svg) {
    color: var(--accent);
    flex-shrink: 0;
  }
  .warn-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0 0 10px;
    color: var(--warn);
  }
  .opts {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .opt {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-weight: 500;
  }
  .switch input {
    accent-color: var(--accent);
    width: 16px;
    height: 16px;
    flex-shrink: 0;
  }
  .note {
    margin: 0 0 0 24px;
  }
  .nudge {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin: 4px 0 0 24px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  .nudge.off {
    opacity: 0.55;
  }
  .nudge .note {
    margin: 0;
  }
  .num {
    width: 80px;
  }
  .hour {
    width: 90px;
  }
  .invalid {
    border-color: var(--danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  .privacy {
    display: flex;
    gap: 12px;
    padding: 14px 20px;
    font-size: 12.5px;
    line-height: 1.5;
    color: var(--text-dim);
  }
  .privacy > :global(svg) {
    color: var(--accent);
    flex-shrink: 0;
    margin-top: 2px;
  }
  .privacy ul {
    margin: 0;
    padding-left: 16px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
