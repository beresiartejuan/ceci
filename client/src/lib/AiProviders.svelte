<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import type { AiProviderInfo, AiSettings } from "./types";

  // URLs base de APIs compatibles con OpenAI.
  const PRESETS = [
    { id: "openrouter", name: "OpenRouter", baseUrl: "https://openrouter.ai/api/v1", key: true },
    { id: "openai", name: "OpenAI", baseUrl: "https://api.openai.com/v1", key: true },
    { id: "groq", name: "Groq", baseUrl: "https://api.groq.com/openai/v1", key: true },
    { id: "gemini", name: "Google Gemini", baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai", key: true },
    { id: "deepseek", name: "DeepSeek", baseUrl: "https://api.deepseek.com/v1", key: true },
    { id: "mistral", name: "Mistral", baseUrl: "https://api.mistral.ai/v1", key: true },
    { id: "together", name: "Together AI", baseUrl: "https://api.together.xyz/v1", key: true },
    { id: "ollama", name: "Ollama", baseUrl: "http://localhost:11434/v1", key: false },
    { id: "lmstudio", name: "LM Studio", baseUrl: "http://localhost:1234/v1", key: false },
  ];

  let settings = $state<AiSettings | null>(null);
  let loadError = $state<string | null>(null);
  let editing = $state<null | { isNew: boolean; original: AiProviderInfo | null }>(null);
  let form = $state({ id: "", name: "", baseUrl: "", apiKey: "", clearKey: false, defaultModel: "" });
  let formModels = $state<string[]>([]);
  let testing = $state(false);
  let saving = $state(false);
  let confirmDelete = $state<string | null>(null);
  let systemPrompt = $state("");

  $effect(() => {
    if (app.connected && !settings) load();
  });

  async function load() {
    try {
      apply(await api.aiSettings());
      loadError = null;
    } catch (e) {
      loadError = errorMessage(e);
    }
  }

  function apply(s: AiSettings) {
    settings = s;
    systemPrompt = s.systemPrompt ?? "";
    chat.settings = s; // el chat usa la misma info
    if (!chat.current) chat.useDefaults();
  }

  function startNew(preset?: (typeof PRESETS)[number]) {
    let id = preset?.id ?? "";
    // Evitar chocar con un id existente (por ej. dos cuentas de OpenRouter).
    let n = 2;
    while (id && settings?.providers.some((p) => p.id === id)) id = `${preset!.id}-${n++}`;
    form = { id, name: preset?.name ?? "", baseUrl: preset?.baseUrl ?? "", apiKey: "", clearKey: false, defaultModel: "" };
    formModels = [];
    editing = { isNew: true, original: null };
  }

  function startEdit(p: AiProviderInfo) {
    form = { id: p.id, name: p.name, baseUrl: p.baseUrl, apiKey: "", clearKey: false, defaultModel: p.defaultModel ?? "" };
    formModels = chat.models[p.id] ?? [];
    editing = { isNew: false, original: p };
  }

  async function save(): Promise<boolean> {
    saving = true;
    const s = await app.run(() =>
      api.aiUpsertProvider({
        id: form.id,
        name: form.name,
        baseUrl: form.baseUrl,
        apiKey: form.clearKey ? "" : form.apiKey.trim() ? form.apiKey.trim() : null,
        defaultModel: form.defaultModel.trim() || null,
      }),
    );
    saving = false;
    if (!s) return false;
    apply(s);
    form.apiKey = "";
    return true;
  }

  /** Guarda y prueba listar modelos: confirma URL y clave de una vez. */
  async function saveAndTest() {
    testing = true;
    if (await save()) {
      try {
        formModels = await api.aiModels(form.id.trim().toLowerCase());
        chat.models[form.id] = formModels;
        app.toast("ok", `Conexión OK: ${formModels.length} modelos disponibles`);
        editing = { isNew: false, original: settings?.providers.find((p) => p.id === form.id) ?? null };
      } catch (e) {
        app.toast("error", `Guardado, pero falló la prueba: ${errorMessage(e)}`);
      }
    }
    testing = false;
  }

  async function saveAndClose() {
    if (await save()) {
      app.toast("ok", "Proveedor guardado");
      editing = null;
    }
  }

  async function remove(id: string) {
    confirmDelete = null;
    const s = await app.run(() => api.aiDeleteProvider(id), "Proveedor borrado");
    if (s) apply(s);
  }

  async function setDefault(id: string) {
    const s = await app.run(() => api.aiSetDefaults(id, settings?.systemPrompt ?? null));
    if (s) apply(s);
  }

  async function savePrompt() {
    const s = await app.run(
      () => api.aiSetDefaults(settings?.defaultProvider ?? null, systemPrompt.trim() || null),
      "Instrucciones guardadas",
    );
    if (s) apply(s);
  }
</script>

<section class="card section">
  <div class="sec-head">
    <Icon name="sparkles" size={18} />
    <div>
      <h2>IA</h2>
      <p class="dim">
        Proveedores compatibles con la API de OpenAI. Se guardan en el <span class="mono">worker.json</span> del worker;
        las claves nunca vuelven a esta compu.
      </p>
    </div>
  </div>

  {#if !app.status}
    <p class="faint">Conectate al worker para configurar la IA.</p>
  {:else if loadError}
    <p class="error"><Icon name="alert" size={14} /> {loadError}</p>
  {:else if settings}
    {#if settings.providers.length}
      <div class="providers">
        {#each settings.providers as p (p.id)}
          <div class="provider">
            <button
              class={["radio", { on: settings.defaultProvider === p.id }]}
              title="Usar por defecto"
              onclick={() => setDefault(p.id)}
              aria-label="Usar {p.name} por defecto"
            ></button>
            <div class="info">
              <div>
                <strong>{p.name}</strong>
                {#if settings.defaultProvider === p.id}<span class="badge accent">por defecto</span>{/if}
                {#if p.hasApiKey}
                  <span class="badge"><Icon name="key" size={10} />{p.apiKeyEnv ? `$${p.apiKeyEnv}` : "clave"}</span>
                {/if}
              </div>
              <div class="mono faint small">{p.baseUrl}{p.defaultModel ? ` · ${p.defaultModel}` : ""}</div>
            </div>
            {#if confirmDelete === p.id}
              <span class="dim small">¿Borrar?</span>
              <button class="btn sm" onclick={() => (confirmDelete = null)}>No</button>
              <button class="btn sm solid-danger" onclick={() => remove(p.id)}>Borrar</button>
            {:else}
              <button class="btn sm" onclick={() => startEdit(p)}>Editar</button>
              <button class="btn sm icon danger" title="Borrar" onclick={() => (confirmDelete = p.id)}>
                <Icon name="trash" size={13} />
              </button>
            {/if}
          </div>
        {/each}
      </div>
    {/if}

    {#if editing}
      <form class="editor" onsubmit={(e) => { e.preventDefault(); saveAndClose(); }}>
        <h3>{editing.isNew ? "Nuevo proveedor" : `Editar ${editing.original?.name}`}</h3>
        <div class="grid">
          <label>
            <span>Id</span>
            <input class="input mono" bind:value={form.id} disabled={!editing.isNew} placeholder="openrouter" required />
          </label>
          <label>
            <span>Nombre</span>
            <input class="input" bind:value={form.name} placeholder="OpenRouter" />
          </label>
          <label class="wide">
            <span>URL base (sin <span class="mono">/chat/completions</span>)</span>
            <input class="input mono" bind:value={form.baseUrl} placeholder="https://openrouter.ai/api/v1" required />
          </label>
          <label class="wide">
            <span>
              Clave de API
              {#if editing.original?.apiKeyEnv}
                <span class="faint">(se lee de <span class="mono">${editing.original.apiKeyEnv}</span> en el worker)</span>
              {:else if editing.original?.hasApiKey}
                <span class="faint">(guardada: dejala vacía para mantenerla)</span>
              {:else}
                <span class="faint">(opcional para Ollama / LM Studio)</span>
              {/if}
            </span>
            <input class="input mono" type="password" bind:value={form.apiKey} placeholder="sk-…" disabled={form.clearKey} autocomplete="off" />
          </label>
          {#if editing.original?.hasApiKey && !editing.original.apiKeyEnv}
            <label class="check wide"><input type="checkbox" bind:checked={form.clearKey} /> Borrar la clave guardada</label>
          {/if}
          <label class="wide">
            <span>Modelo por defecto</span>
            <input class="input mono" list="provider-models" bind:value={form.defaultModel} placeholder="por ejemplo openai/gpt-4o-mini" />
            <datalist id="provider-models">
              {#each formModels as m}<option value={m}></option>{/each}
            </datalist>
          </label>
        </div>
        <div class="actions">
          <button type="button" class="btn" onclick={() => (editing = null)}>Cancelar</button>
          <button type="button" class="btn" onclick={saveAndTest} disabled={testing || saving || !form.id || !form.baseUrl}>
            {#if testing}<Icon name="loader" size={14} class="spin" />{/if} Guardar y probar
          </button>
          <button class="btn primary" disabled={saving || !form.id || !form.baseUrl}>Guardar</button>
        </div>
      </form>
    {:else}
      <div class="presets">
        <span class="faint small">Agregar:</span>
        {#each PRESETS as p}
          <button class="btn sm" onclick={() => startNew(p)}>{p.name}</button>
        {/each}
        <button class="btn sm" onclick={() => startNew()}><Icon name="plus" size={13} /> Otro</button>
      </div>
    {/if}

    <div class="prompt">
      <label for="global-prompt"><span>Instrucciones de sistema globales</span>
        <span class="faint">(cada conversación las puede reemplazar)</span></label>
      <textarea id="global-prompt" class="input area" rows="3" bind:value={systemPrompt} placeholder="Respondé en español, de forma concisa."></textarea>
      <div class="actions">
        <button class="btn sm primary" onclick={savePrompt} disabled={systemPrompt === (settings.systemPrompt ?? "")}>Guardar instrucciones</button>
      </div>
    </div>
  {/if}
</section>

<style>
  .section {
    padding: 20px;
  }
  .sec-head {
    display: flex;
    gap: 12px;
    align-items: flex-start;
    margin-bottom: 14px;
  }
  .sec-head > :global(svg) {
    margin-top: 3px;
    color: var(--accent);
  }
  h2 {
    margin: 0;
    font-size: 15px;
  }
  h3 {
    margin: 0 0 12px;
    font-size: 14px;
  }
  .sec-head p {
    margin: 2px 0 0;
    font-size: 13px;
  }
  .small {
    font-size: 12px;
  }
  .error {
    color: var(--danger);
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .providers {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    margin-bottom: 14px;
  }
  .provider {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
  }
  .provider + .provider {
    border-top: 1px solid var(--border);
  }
  .info {
    flex: 1;
    min-width: 0;
  }
  .info > div:first-child {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .info .mono {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .radio {
    width: 16px;
    height: 16px;
    border-radius: 50%;
    border: 2px solid var(--border-strong);
    background: transparent;
    cursor: pointer;
    padding: 0;
    flex-shrink: 0;
  }
  .radio.on {
    border-color: var(--accent);
    background: radial-gradient(var(--accent) 45%, transparent 50%);
  }
  .presets {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin-bottom: 16px;
  }
  .editor {
    padding: 16px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-hover);
    margin-bottom: 16px;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .grid label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .grid .wide {
    grid-column: 1 / -1;
  }
  .check {
    flex-direction: row !important;
    align-items: center;
  }
  .check input {
    accent-color: var(--danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  .prompt {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 13px;
  }
  .prompt .actions {
    margin-top: 4px;
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font-family: inherit;
  }
</style>
