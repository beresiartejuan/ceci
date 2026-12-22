<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage, timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import type { MemoryHit, MemoryItem, MemorySettings } from "./types";

  let form = $state<MemorySettings | null>(null);
  let saving = $state(false);
  let items = $state<MemoryItem[]>([]);
  let listError = $state<string | null>(null);
  let query = $state("");
  let hits = $state<MemoryHit[] | null>(null);
  let searching = $state(false);
  let newText = $state("");
  let adding = $state(false);
  let reindexing = $state(false);
  let embedModels = $state<string[]>([]);
  let modelsFor = "";

  let saved = $derived(chat.settings?.memory ?? null);
  $effect(() => {
    if (saved && !form) form = { ...saved };
  });
  $effect(() => {
    if (app.connected) loadItems();
  });
  // Modelos del proveedor elegido; primero los de embeddings.
  $effect(() => {
    const id = form?.providerId ?? "";
    if (id === modelsFor) return;
    modelsFor = id;
    embedModels = [];
    if (id)
      api
        .aiModels(id)
        .then((ms) => (embedModels = ms.filter((m) => /embed/i.test(m)).concat(ms.filter((m) => !/embed/i.test(m)))))
        .catch(() => {});
  });

  let dirty = $derived(!!form && !!saved && JSON.stringify(form) !== JSON.stringify(saved));
  let providers = $derived(chat.settings?.providers ?? []);
  let ready = $derived(!!saved?.providerId);
  let stale = $derived(saved ? items.filter((i) => i.model !== saved.model).length : 0);

  async function loadItems() {
    try {
      items = await api.listMemory();
      listError = null;
    } catch (e) {
      listError = errorMessage(e);
    }
  }

  async function save() {
    if (!form) return;
    saving = true;
    const s = await app.run(
      () =>
        api.aiSetMemory({
          ...form!,
          providerId: form!.providerId || null,
          model: form!.model.trim(),
          recallK: Number(form!.recallK),
          minScore: Number(form!.minScore),
        }),
      "Memoria guardada",
    );
    saving = false;
    if (s) {
      chat.settings = s;
      form = { ...s.memory };
    }
  }

  async function search() {
    if (!query.trim()) {
      hits = null;
      return;
    }
    searching = true;
    try {
      hits = await api.searchMemory(query.trim(), 10);
    } catch (e) {
      app.toast("error", errorMessage(e));
    } finally {
      searching = false;
    }
  }

  async function add() {
    if (!newText.trim()) return;
    adding = true;
    const item = await app.run(() => api.addMemory(newText.trim()), "Recuerdo guardado");
    adding = false;
    if (item) {
      newText = "";
      await loadItems();
    }
  }

  async function remove(id: string) {
    const ok = await app.run(() => api.deleteMemory(id).then(() => true));
    if (ok) {
      items = items.filter((i) => i.id !== id);
      if (hits) hits = hits.filter((h) => h.id !== id);
    }
  }

  async function reindex() {
    reindexing = true;
    const r = await app.run(() => api.reindexMemory());
    reindexing = false;
    if (r) {
      app.toast("ok", `${r.count} recuerdos reindexados`);
      await loadItems();
    }
  }
</script>

<section class="card section">
  <div class="sec-head">
    <Icon name="brain" size={18} />
    <div>
      <h2>Memoria</h2>
      <p class="dim">
        Memoria semántica de largo plazo: el agente guarda datos útiles con <span class="mono">remember</span> y antes de
        cada respuesta recibe los recuerdos más parecidos a tu mensaje. Los embeddings se calculan en el worker (por
        ejemplo con <span class="mono">embeddinggemma:300m</span> de Ollama) y nada sale de tu red.
      </p>
    </div>
  </div>

  {#if !form}
    <p class="faint">Conectate al worker para configurar la memoria.</p>
  {:else}
    <label class="switch">
      <input type="checkbox" bind:checked={form.enabled} />
      <span>Activar la memoria del agente</span>
    </label>

    <div class="grid">
      <label>
        <span>Proveedor de embeddings</span>
        <select class="input" bind:value={form.providerId}>
          <option value={null}>Elegí uno…</option>
          {#each providers as p}<option value={p.id}>{p.name}</option>{/each}
        </select>
      </label>
      <label>
        <span>Modelo de embeddings</span>
        <input class="input mono" list="embed-models" bind:value={form.model} placeholder="embeddinggemma:300m" />
        <datalist id="embed-models">
          {#each embedModels as m}<option value={m}></option>{/each}
        </datalist>
      </label>
      <label>
        <span>Recuerdos por respuesta</span>
        <input class="input mono" type="number" min="1" max="20" bind:value={form.recallK} />
      </label>
      <label>
        <span>Similitud mínima <span class="faint">({Number(form.minScore).toFixed(2)})</span></span>
        <input type="range" min="0" max="0.8" step="0.01" bind:value={form.minScore} />
      </label>
      <label class="switch wide">
        <input type="checkbox" bind:checked={form.autoRecall} />
        <span>Buscar recuerdos automáticamente antes de cada respuesta</span>
      </label>
      <p class="faint small wide">
        Con embeddinggemma, lo relevante suele puntuar entre 0,30 y 0,50 contra tu mensaje y lo que no tiene que ver queda
        por debajo de 0,30. Un recuerdo nuevo muy parecido a uno existente (≥ 0,82) lo reemplaza: así se actualizan los
        datos que cambian. Si cambiás de modelo, reindexá.
      </p>
    </div>

    <div class="actions">
      <button class="btn" onclick={() => (form = saved ? { ...saved } : form)} disabled={!dirty || saving}>Descartar</button>
      <button class="btn primary" onclick={save} disabled={!dirty || saving}>Guardar</button>
    </div>

    <div class="browser">
      <div class="browser-head">
        <h3>Recuerdos <span class="faint">({items.length})</span></h3>
        {#if stale}
          <button class="btn sm" onclick={reindex} disabled={reindexing || !ready}>
            <Icon name="refresh" size={13} class={reindexing ? "spin" : ""} />
            Reindexar {stale} con {saved?.model}
          </button>
        {/if}
      </div>

      <form class="row" onsubmit={(e) => { e.preventDefault(); search(); }}>
        <input class="input grow" bind:value={query} placeholder="Buscar por significado… (por ejemplo: ¿qué editor uso?)" disabled={!ready} />
        <button class="btn" disabled={!ready || searching}>
          <Icon name={searching ? "loader" : "search"} size={14} class={searching ? "spin" : ""} /> Buscar
        </button>
        {#if hits}<button type="button" class="btn ghost" onclick={() => ((hits = null), (query = ""))}>Ver todos</button>{/if}
      </form>

      <form class="row" onsubmit={(e) => { e.preventDefault(); add(); }}>
        <input class="input grow" bind:value={newText} maxlength="1000" placeholder="Agregar un recuerdo a mano… (por ejemplo: Uso Helix como editor)" disabled={!ready} />
        <button class="btn" disabled={!ready || adding || !newText.trim()}><Icon name="plus" size={14} /> Agregar</button>
      </form>

      {#if listError}
        <p class="err small">{listError}</p>
      {:else if hits}
        {#each hits as h (h.id)}
          <div class="item">
            <span class="score mono">{h.score.toFixed(2)}</span>
            <span class="text">{h.text}</span>
            <button class="btn ghost sm icon" title="Olvidar" onclick={() => remove(h.id)}><Icon name="trash" size={13} /></button>
          </div>
        {:else}
          <p class="faint small">Nada parecido.</p>
        {/each}
      {:else}
        {#each items as i (i.id)}
          <div class="item">
            <span class={["src", i.source]} title={i.source === "agent" ? "Lo guardó el agente" : "Lo agregaste vos"}>
              {i.source === "agent" ? "agente" : "vos"}
            </span>
            <span class="text">
              {i.text}
              {#if saved && i.model !== saved.model}<span class="badge warn" title={`Indexado con ${i.model}`}>otro modelo</span>{/if}
            </span>
            <span class="faint when">{timeAgo(new Date(i.updatedAt * 1000).toISOString())}</span>
            <button class="btn ghost sm icon" title="Olvidar" onclick={() => remove(i.id)}><Icon name="trash" size={13} /></button>
          </div>
        {:else}
          <p class="faint small">Todavía no hay recuerdos.</p>
        {/each}
      {/if}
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
    margin: 0;
    font-size: 14px;
  }
  .sec-head p {
    margin: 2px 0 0;
    font-size: 13px;
  }
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    margin-bottom: 14px;
    cursor: pointer;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .grid label:not(.switch) {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .grid .wide {
    grid-column: 1 / -1;
    margin: 0;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  .browser {
    margin-top: 18px;
    padding-top: 16px;
    border-top: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .browser-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .row {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    font-size: 13px;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .text {
    flex: 1;
    min-width: 0;
  }
  .score {
    font-size: 11.5px;
    color: var(--accent);
    width: 34px;
  }
  .src {
    font-size: 10.5px;
    padding: 1px 6px;
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .src.agent {
    color: var(--accent);
    border-color: color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .when {
    font-size: 11.5px;
    flex-shrink: 0;
  }
  .err {
    color: var(--danger);
  }
</style>
