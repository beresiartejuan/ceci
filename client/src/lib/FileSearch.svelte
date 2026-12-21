<script module lang="ts">
  import type { FileKind, FileSearchResponse, SearchRootsInfo } from "./types";

  // Estado a nivel de módulo: sobrevive al cambiar de pestaña.
  const search = $state({
    query: "",
    within: "",
    roots: [] as string[],
    kind: "any" as FileKind,
    includeHidden: false,
    limit: 300,
    info: null as SearchRootsInfo | null,
    result: null as FileSearchResponse | null,
    lastQuery: "",
    error: null as string | null,
    loading: false,
  });
</script>

<script lang="ts">
  import { app } from "./store.svelte";
  import { api } from "./api";
  import { errorMessage, formatBytes, timeAgo } from "./format";
  import Icon from "./Icon.svelte";

  $effect(() => {
    if (app.connected && !search.info) {
      api.fileRoots().then((i) => (search.info = i)).catch(() => {});
    }
  });

  function toggleRoot(r: string) {
    search.roots = search.roots.includes(r) ? search.roots.filter((x) => x !== r) : [...search.roots, r];
  }

  async function run() {
    if (search.loading || search.query.trim().length < 2) return;
    search.loading = true;
    search.error = null;
    try {
      const within = search.within.trim();
      search.result = await api.searchFiles({
        query: search.query,
        roots: within ? [within] : search.roots,
        kind: search.kind,
        includeHidden: search.includeHidden,
        limit: search.limit,
      });
      search.lastQuery = search.query.trim();
    } catch (e) {
      search.error = errorMessage(e);
    } finally {
      search.loading = false;
    }
  }

  function parent(path: string) {
    return path.slice(0, path.lastIndexOf("/")) || "/";
  }

  /** Parte el nombre en segmentos para resaltar las palabras buscadas. */
  function highlight(name: string, query: string): { text: string; hit: boolean }[] {
    if (/[*?[]/.test(query)) return [{ text: name, hit: false }];
    const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
    const lower = name.toLowerCase();
    const marks = new Array(name.length).fill(false);
    for (const t of terms) {
      let i = lower.indexOf(t);
      while (i >= 0) {
        marks.fill(true, i, i + t.length);
        i = lower.indexOf(t, i + t.length);
      }
    }
    const out: { text: string; hit: boolean }[] = [];
    for (let i = 0; i < name.length; i++) {
      const last = out.at(-1);
      if (last && last.hit === marks[i]) last.text += name[i];
      else out.push({ text: name[i], hit: marks[i] });
    }
    return out;
  }

  function copy(path: string) {
    navigator.clipboard.writeText(path).then(() => app.toast("info", "Ruta copiada"));
  }

  function fmtModified(secs: number | null) {
    return secs ? timeAgo(new Date(secs * 1000).toISOString()) : "—";
  }
</script>

<header class="page-head">
  <div>
    <h1>Archivos</h1>
    <p class="dim">
      Buscar por nombre en el worker, dentro de
      {#each search.info?.roots ?? ["/home", "/mnt", "/opt", "/media"] as r, i}<span class="mono">{r}</span
        >{i < (search.info?.roots.length ?? 4) - 1 ? ", " : ""}{/each}
    </p>
  </div>
</header>

<form class="searchbar" onsubmit={(e) => { e.preventDefault(); run(); }}>
  <label class="search">
    <Icon name="search" />
    <input
      class="input"
      placeholder="Palabras del nombre, o un patrón como *.pdf"
      bind:value={search.query}
      disabled={!app.connected}
    />
  </label>
  <button class="btn primary" disabled={!app.connected || search.loading || search.query.trim().length < 2}>
    {#if search.loading}<Icon name="loader" size={14} class="spin" />{/if} Buscar
  </button>
</form>

<div class="filters">
  <div class="chips">
    <span class="faint">En:</span>
    {#each search.info?.roots ?? [] as r}
      <button
        class={["chip", { on: search.roots.includes(r) }]}
        onclick={() => toggleRoot(r)}
        disabled={!!search.within.trim()}
      >
        {r}
      </button>
    {/each}
    <span class="faint small">{search.roots.length ? "" : "(todas)"}</span>
  </div>
  <input class="input mono within" placeholder="o una subcarpeta: /home/usuario/proyectos" bind:value={search.within} />
  <div class="segmented">
    <button class={{ active: search.kind === "any" }} onclick={() => (search.kind = "any")}>Todo</button>
    <button class={{ active: search.kind === "file" }} onclick={() => (search.kind = "file")}>Archivos</button>
    <button class={{ active: search.kind === "dir" }} onclick={() => (search.kind = "dir")}>Carpetas</button>
  </div>
  <label class="toggle"><input type="checkbox" bind:checked={search.includeHidden} /> Ocultos</label>
  <select class="input" bind:value={search.limit}>
    <option value={100}>100 resultados</option>
    <option value={300}>300 resultados</option>
    <option value={1000}>1000 resultados</option>
    <option value={5000}>5000 resultados</option>
  </select>
</div>

{#if search.info}
  <details class="ignored faint">
    <summary>Se omiten {search.info.ignoredDirs.length} carpetas como node_modules, .git, target…</summary>
    <p class="mono">{search.info.ignoredDirs.join("  ")}</p>
  </details>
{/if}

{#if search.error}
  <div class="empty card">
    <Icon name="alert" size={32} />
    <h3>No se pudo buscar</h3>
    <p>{search.error}</p>
  </div>
{:else if search.result}
  {const res = $derived(search.result)}
  <div class="stats faint">
    <span><strong>{res.entries.length}</strong> resultado{res.entries.length === 1 ? "" : "s"}</span>
    <span>{res.scanned.toLocaleString("es")} entradas revisadas</span>
    <span>{res.elapsedMs} ms</span>
    {#if res.truncated}<span class="badge warn">límite alcanzado: afiná la búsqueda</span>{/if}
    {#if res.timedOut}<span class="badge warn">se cortó por tiempo</span>{/if}
  </div>
  {#if !res.entries.length}
    <div class="empty card"><Icon name="search" size={32} /><h3>Sin resultados</h3></div>
  {:else}
    <div class="list card">
      {#each res.entries as f (f.path)}
        <button class="row" title="Copiar ruta" onclick={() => copy(f.path)}>
          <Icon name={f.isDir ? "folder" : "file"} size={16} class={f.isDir ? "icon-dir" : "icon-file"} />
          <div class="name">
            <div class="fname">
              {#each highlight(f.name, search.lastQuery) as seg}
                {#if seg.hit}<mark>{seg.text}</mark>{:else}{seg.text}{/if}
              {/each}
            </div>
            <div class="mono faint fpath">{parent(f.path)}</div>
          </div>
          <span class="size">{f.sizeBytes != null ? formatBytes(f.sizeBytes) : ""}</span>
          <span class="when faint">{fmtModified(f.modified)}</span>
          <Icon name="copy" size={13} class="copy-icon" />
        </button>
      {/each}
    </div>
  {/if}
{:else}
  <div class="empty card">
    <Icon name="search" size={32} />
    <h3>Buscá archivos y carpetas en el worker</h3>
    <p>
      Escribí partes del nombre (todas tienen que aparecer, sin importar mayúsculas) o un patrón como
      <span class="mono">*.pdf</span> o <span class="mono">informe-202?.*</span>.
    </p>
  </div>
{/if}

<style>
  .searchbar {
    display: flex;
    gap: 10px;
    margin-bottom: 12px;
  }
  .search {
    position: relative;
    flex: 1;
    display: flex;
    align-items: center;
    color: var(--text-faint);
  }
  .search :global(svg) {
    position: absolute;
    left: 10px;
  }
  .search input {
    width: 100%;
    padding-left: 32px;
    height: 38px;
    font-size: 15px;
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 10px;
    margin-bottom: 10px;
  }
  .chips {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .chip {
    height: 28px;
    padding: 0 10px;
    border-radius: 99px;
    border: 1px solid var(--border-strong);
    background: var(--bg-input);
    font-family: var(--mono);
    font-size: 12.5px;
    cursor: pointer;
    color: var(--text-dim);
  }
  .chip.on {
    background: var(--accent-soft);
    border-color: transparent;
    color: var(--accent);
    font-weight: 600;
  }
  .chip:disabled {
    opacity: 0.4;
    cursor: default;
  }
  .within {
    flex: 1;
    min-width: 220px;
    height: 32px;
    font-size: 12.5px;
  }
  .segmented {
    display: flex;
    height: 32px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }
  .segmented button {
    border: none;
    background: var(--bg-input);
    padding: 0 12px;
    cursor: pointer;
    color: var(--text-dim);
  }
  .segmented button + button {
    border-left: 1px solid var(--border-strong);
  }
  .segmented button.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--text-dim);
    cursor: pointer;
  }
  .toggle input {
    accent-color: var(--accent);
  }
  select.input {
    height: 32px;
  }
  .small {
    font-size: 12px;
  }
  .ignored {
    font-size: 12.5px;
    margin-bottom: 14px;
  }
  .ignored summary {
    cursor: pointer;
  }
  .ignored p {
    margin: 6px 0 0;
    word-spacing: 4px;
    line-height: 1.7;
  }
  .stats {
    display: flex;
    align-items: center;
    gap: 16px;
    margin-bottom: 10px;
    font-size: 13px;
  }
  .stats strong {
    color: var(--text);
  }
  .list {
    overflow: hidden;
  }
  .row {
    all: unset;
    box-sizing: border-box;
    width: 100%;
    display: grid;
    grid-template-columns: 18px 1fr 80px 110px 16px;
    align-items: center;
    gap: 14px;
    padding: 9px 14px;
    border-bottom: 1px solid var(--border);
    cursor: pointer;
  }
  .row:last-child {
    border-bottom: none;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row :global(.icon-dir) {
    color: var(--accent);
  }
  .row :global(.icon-file) {
    color: var(--text-faint);
  }
  .row :global(.copy-icon) {
    color: var(--text-faint);
    opacity: 0;
  }
  .row:hover :global(.copy-icon) {
    opacity: 1;
  }
  .name {
    min-width: 0;
  }
  .fname,
  .fpath {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .fpath {
    font-size: 11.5px;
    margin-top: 1px;
  }
  mark {
    background: var(--accent-soft);
    color: var(--accent);
    border-radius: 3px;
    padding: 0 1px;
  }
  .size {
    text-align: right;
    font-variant-numeric: tabular-nums;
    font-size: 13px;
  }
  .when {
    font-size: 12.5px;
  }
</style>
