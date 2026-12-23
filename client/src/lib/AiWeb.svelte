<script lang="ts">
  // Ajustes → Búsqueda web: herramientas `web_search` y `read_page` del agente
  // principal, con qué proveedor busca y una búsqueda de prueba.
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { WebSearchProvider, WebSearchResult, WebSettings } from "./types";

  interface ProviderInfo {
    name: string;
    hint: string;
    /** Dónde sacar la clave (si hace falta). */
    keyUrl?: string;
  }

  const PROVIDERS: Record<WebSearchProvider, ProviderInfo> = {
    duckDuckGo: { name: "DuckDuckGo", hint: "Sin clave, pero puede bloquear búsquedas seguidas." },
    brave: {
      name: "Brave Search",
      hint: "Necesita una clave de la API de Brave Search (tiene un plan gratis).",
      keyUrl: "https://api-dashboard.search.brave.com/",
    },
    tavily: {
      name: "Tavily",
      hint: "Necesita una clave de Tavily (tiene créditos gratis por mes).",
      keyUrl: "https://app.tavily.com/",
    },
  };
  const IDS = Object.keys(PROVIDERS) as WebSearchProvider[];
  const DEFAULTS: WebSettings = { enabled: true, provider: "duckDuckGo", hasKey: false };

  let saved = $derived(chat.settings ? { ...DEFAULTS, ...chat.settings.tools.web } : null);

  let enabled = $state(true);
  let provider = $state<WebSearchProvider>("duckDuckGo");
  let keyInput = $state("");
  /** Se está escribiendo una clave nueva (en lugar de la guardada). */
  let replacing = $state(false);
  let confirmRemove = $state(false);
  let saving = $state(false);
  let loaded = false;

  function load(w: WebSettings) {
    enabled = w.enabled;
    provider = w.provider;
    keyInput = "";
    replacing = false;
    confirmRemove = false;
  }

  $effect(() => {
    if (saved && !loaded) {
      loaded = true;
      load(saved);
    }
  });

  let info = $derived(PROVIDERS[provider]);
  let needsKey = $derived(!!info.keyUrl);
  /** `hasKey` vale para el proveedor guardado; para otro no se sabe. */
  let sameProvider = $derived(saved?.provider === provider);
  let keySaved = $derived(sameProvider && !!saved?.hasKey);
  let showKeyInput = $derived(needsKey && (!keySaved || replacing));
  let dirty = $derived(
    !!saved && (enabled !== saved.enabled || provider !== saved.provider || !!keyInput.trim()),
  );
  let missingKey = $derived(!!saved && saved.enabled && saved.provider !== "duckDuckGo" && !saved.hasKey);

  async function save(apiKey?: string) {
    if (!saved) return;
    saving = true;
    const key = apiKey ?? (keyInput.trim() || undefined);
    const s = await app.run(
      () => api.aiSetWeb({ enabled, provider, ...(key !== undefined ? { apiKey: key } : {}) }),
      apiKey === "" ? "Clave borrada" : "Búsqueda web guardada",
    );
    saving = false;
    if (s) {
      chat.settings = s;
      load({ ...DEFAULTS, ...s.tools.web });
    }
  }

  function removeKey() {
    if (!saved) return;
    // Borra la clave del proveedor guardado sin tocar el resto.
    enabled = saved.enabled;
    provider = saved.provider;
    save("");
  }

  // ---------------------------------------------------------------- prueba
  let query = $state("");
  let testing = $state(false);
  let results = $state<WebSearchResult[] | null>(null);
  let testError = $state<string | null>(null);

  async function test() {
    if (!query.trim()) return;
    testing = true;
    results = null;
    testError = null;
    try {
      results = await api.aiTestWeb(query.trim());
    } catch (e) {
      testError = errorMessage(e);
    } finally {
      testing = false;
    }
  }

  const host = (url: string) => {
    try {
      return new URL(url).host.replace(/^www\./, "");
    } catch {
      return url;
    }
  };
</script>

<SettingsSection icon="globe" title="Búsqueda web">
  {#snippet description()}
    Le da a {chat.agentName} dos herramientas: buscar en internet y leer el texto de una página. Las usa cuando le hace falta
    información actualizada o le pasás un link.
  {/snippet}

  {#if !saved}
    <p class="faint">{app.connected ? "Cargando ajustes de la IA…" : "Conectate al worker para configurar la búsqueda web."}</p>
  {:else}
    <label class="switch">
      <input type="checkbox" bind:checked={enabled} />
      <span>{chat.agentName} puede buscar en internet y leer páginas</span>
    </label>

    <div class={["body", { off: !enabled }]}>
      <label class="field">
        <span>Proveedor de búsqueda</span>
        <select class="input" bind:value={provider}>
          {#each IDS as id}<option value={id}>{PROVIDERS[id].name}{PROVIDERS[id].keyUrl ? "" : " (sin clave)"}</option>{/each}
        </select>
      </label>
      <p class="faint small hint">
        {info.hint}
        {#if info.keyUrl}
          <button type="button" class="link" onclick={() => openUrl(info.keyUrl!)}>
            Conseguir una clave <Icon name="external" size={11} />
          </button>
        {/if}
      </p>

      {#if needsKey}
        <div class="key">
          <span class="key-label">Clave de {info.name}</span>
          {#if keySaved && !replacing}
            <div class="key-row">
              <span class="badge accent"><Icon name="check" size={11} /> Clave guardada</span>
              <span class="grow"></span>
              {#if confirmRemove}
                <button class="btn sm solid-danger" onclick={removeKey} disabled={saving}>
                  <Icon name="check" size={13} /> Quitar
                </button>
                <button class="btn sm icon" title="Cancelar" onclick={() => (confirmRemove = false)}>
                  <Icon name="x" size={13} />
                </button>
              {:else}
                <button class="btn sm" onclick={() => (replacing = true)}>Reemplazar</button>
                <button class="btn sm danger" onclick={() => (confirmRemove = true)}>Quitar</button>
              {/if}
            </div>
          {/if}
          {#if showKeyInput}
            <div class="key-row">
              <input
                class="input mono grow"
                type="password"
                bind:value={keyInput}
                placeholder={sameProvider ? "Pegá la clave" : "Pegá la clave (si ya guardaste una para este proveedor, dejalo vacío)"}
                autocomplete="off"
                spellcheck="false"
                aria-label="Clave de {info.name}"
              />
              {#if replacing}
                <button class="btn sm icon" title="Cancelar" onclick={() => ((replacing = false), (keyInput = ""))}>
                  <Icon name="x" size={13} />
                </button>
              {/if}
            </div>
            <p class="faint small">Se guarda en el worker y nunca vuelve a la app. Cada proveedor tiene su propia clave.</p>
          {/if}
        </div>
      {/if}
    </div>

    {#if missingKey && !dirty}
      <p class="warn-line"><Icon name="alert" size={13} /> Falta la clave de {PROVIDERS[saved.provider].name}: las búsquedas van a fallar.</p>
    {/if}

    <div class="actions">
      {#if dirty}<button class="btn" onclick={() => saved && load(saved)}>Descartar</button>{/if}
      <button class="btn primary" onclick={() => save()} disabled={!dirty || saving}>
        {#if saving}<Icon name="loader" size={14} class="spin" />{/if} Guardar
      </button>
    </div>
  {/if}
</SettingsSection>

{#if saved}
  <SettingsSection icon="search" title="Probar una búsqueda">
    {#snippet description()}
      Busca con la config guardada, sin pasar por el agente.
    {/snippet}
    <form class="test-row" onsubmit={(e) => { e.preventDefault(); test(); }}>
      <input class="input grow" bind:value={query} placeholder="clima en Buenos Aires" aria-label="Búsqueda de prueba" />
      <button class="btn" disabled={!query.trim() || testing}>
        {#if testing}<Icon name="loader" size={14} class="spin" />{/if} Probar
      </button>
    </form>
    {#if dirty}
      <p class="faint small note">Tenés cambios sin guardar: la prueba usa lo guardado.</p>
    {/if}
    {#if testError}
      <p class="err small note"><Icon name="alert" size={13} /> {testError}</p>
    {:else if results}
      {#if !results.length}
        <p class="faint small note">Sin resultados.</p>
      {:else}
        <ol class="results">
          {#each results as r (r.url)}
            <li>
              <button class="title" title={r.url} onclick={() => openUrl(r.url)}>{r.title || r.url}</button>
              <span class="faint url mono">{host(r.url)}</span>
              {#if r.snippet}<p class="dim snippet">{r.snippet}</p>{/if}
            </li>
          {/each}
        </ol>
      {/if}
    {/if}
  </SettingsSection>
{/if}

<style>
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-weight: 500;
    margin-bottom: 14px;
  }
  .switch input {
    accent-color: var(--accent);
    width: 16px;
    height: 16px;
    flex-shrink: 0;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .body.off {
    opacity: 0.55;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .hint {
    margin: -4px 0 0;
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
  .key {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }
  .key-label {
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .key-row {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }
  .key p {
    margin: 0;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .key-row .input.grow {
    min-width: 180px;
  }
  .warn-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 12px 0 0;
    font-size: 12.5px;
    color: var(--warn);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  .test-row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .test-row .grow {
    flex-basis: 200px;
  }
  .note {
    margin: 10px 0 0;
  }
  .err {
    color: var(--danger);
  }
  .err :global(svg) {
    vertical-align: -2px;
  }
  .results {
    list-style: none;
    margin: 12px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .results li {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
    padding-bottom: 10px;
    border-bottom: 1px solid var(--border);
  }
  .results li:last-child {
    border-bottom: 0;
    padding-bottom: 0;
  }
  .title {
    all: unset;
    font-size: 13.5px;
    font-weight: 500;
    color: var(--accent);
    cursor: pointer;
    overflow-wrap: anywhere;
  }
  .title:hover {
    text-decoration: underline;
  }
  .title:focus-visible {
    outline: 2px solid var(--accent);
  }
  .url {
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .snippet {
    margin: 2px 0 0;
    font-size: 12.5px;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
</style>
