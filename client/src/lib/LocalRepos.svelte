<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { formatBytes, formatDate, timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import type { LocalRepo } from "./types";

  type Sort = "name" | "size" | "recent";
  let query = $state("");
  let sort = $state<Sort>("name");
  let ownerFilter = $state("");
  let expanded = $state<string | null>(null);
  let confirmDelete = $state<LocalRepo | null>(null);

  const key = (r: LocalRepo) => `${r.owner}/${r.name}`;

  let owners = $derived([...new Set(app.repos.map((r) => r.owner))].sort());
  let totalSize = $derived(app.repos.reduce((s, r) => s + r.sizeBytes, 0));
  let maxSize = $derived(Math.max(1, ...app.repos.map((r) => r.sizeBytes)));
  let dirtyCount = $derived(app.repos.filter((r) => r.changedFiles > 0).length);

  let filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    const list = app.repos.filter(
      (r) => (!ownerFilter || r.owner === ownerFilter) && (!q || key(r).toLowerCase().includes(q)),
    );
    return list.sort((a, b) => {
      if (sort === "size") return b.sizeBytes - a.sizeBytes;
      if (sort === "recent") return (b.head?.date ?? "").localeCompare(a.head?.date ?? "");
      return key(a).localeCompare(key(b), undefined, { sensitivity: "base" });
    });
  });

  function webUrl(remote: string | null): string | null {
    if (!remote) return null;
    const m = remote.match(/github\.com[:/](.+?)(\.git)?$/);
    return m ? `https://github.com/${m[1]}` : null;
  }

  async function doDelete() {
    const r = confirmDelete;
    confirmDelete = null;
    if (r) await app.remove(r.owner, r.name);
  }
</script>

<header class="page-head">
  <div>
    <h1>Repos en el worker</h1>
    <p class="dim mono path">{app.status?.githubRoot ?? "sin carpeta configurada"}</p>
  </div>
  <button class="btn" onclick={() => app.refreshRepos()} disabled={app.reposLoading}>
    <Icon name="refresh" class={app.reposLoading ? "spin" : ""} /> Actualizar lista
  </button>
</header>

{#if !app.status?.githubRoot}
  <div class="empty card">
    <Icon name="folder" size={36} />
    <h3>Configurá la carpeta de repos</h3>
    <p>Indicá en qué carpeta del worker viven tus repos con la estructura <span class="mono">carpeta/usuario/repo</span>.</p>
    <button class="btn primary" onclick={() => (app.view = "settings")}>Ir a ajustes</button>
  </div>
{:else if app.reposError}
  <div class="empty card">
    <Icon name="alert" size={36} />
    <h3>No se pudo leer la lista</h3>
    <p>{app.reposError}</p>
  </div>
{:else}
  <section class="stats">
    <div class="stat card">
      <span class="faint">Repos</span>
      <strong>{app.repos.length}</strong>
    </div>
    <div class="stat card">
      <span class="faint">Espacio usado</span>
      <strong>{formatBytes(totalSize)}</strong>
    </div>
    <div class="stat card">
      <span class="faint">Con cambios locales</span>
      <strong class={{ warn: dirtyCount > 0 }}>{dirtyCount}</strong>
    </div>
    <div class="stat card">
      <span class="faint">Disco libre</span>
      <strong>{app.status?.disk ? formatBytes(app.status.disk.availableBytes) : "—"}</strong>
    </div>
  </section>

  <div class="toolbar">
    <label class="search">
      <Icon name="search" />
      <input class="input" placeholder="Buscar repo…" bind:value={query} />
    </label>
    <select class="input" bind:value={ownerFilter}>
      <option value="">Todos los usuarios</option>
      {#each owners as o}<option value={o}>{o}</option>{/each}
    </select>
    <select class="input" bind:value={sort}>
      <option value="name">Ordenar por nombre</option>
      <option value="size">Ordenar por tamaño</option>
      <option value="recent">Último commit</option>
    </select>
  </div>

  {#if app.reposLoading && !app.repos.length}
    <div class="empty"><Icon name="loader" size={28} class="spin" /><p>Escaneando repos y calculando tamaños…</p></div>
  {:else if !filtered.length}
    <div class="empty card">
      <Icon name="folder" size={36} />
      <h3>{app.repos.length ? "Sin resultados" : "No hay repos todavía"}</h3>
      <p>
        {app.repos.length
          ? "Probá con otra búsqueda."
          : "Descargá repos desde la pestaña GitHub o copialos en la carpeta configurada."}
      </p>
    </div>
  {:else}
    <div class="list card">
      {#each filtered as repo (key(repo))}
        {const job = $derived(app.jobFor(repo.owner, repo.name))}
        {const open = $derived(expanded === key(repo))}
        <div class={["row", { open }]}>
          <button class="row-main" onclick={() => (expanded = open ? null : key(repo))}>
            <Icon name="chevron" class="chev" />
            <div class="name">
              <div><span class="faint">{repo.owner}/</span><strong>{repo.name}</strong></div>
              <div class="meta">
                {#if repo.branch}<span class="badge"><Icon name="branch" size={11} />{repo.branch}</span>{/if}
                {#if repo.changedFiles > 0}
                  <span class="badge warn">{repo.changedFiles} cambio{repo.changedFiles === 1 ? "" : "s"}</span>
                {/if}
                {#if repo.behind}<span class="badge info">↓ {repo.behind} atrás</span>{/if}
                {#if repo.ahead}<span class="badge accent">↑ {repo.ahead} adelante</span>{/if}
                {#if !repo.upstream}<span class="badge">sin upstream</span>{/if}
              </div>
            </div>
            <div class="commit">
              {#if repo.head}
                <div class="subject" title={repo.head.subject}>{repo.head.subject}</div>
                <div class="faint small">{timeAgo(repo.head.date)} · <span class="mono">{repo.head.shortHash}</span></div>
              {:else}
                <span class="faint">sin commits</span>
              {/if}
            </div>
            <div class="size">
              <span>{formatBytes(repo.sizeBytes)}</span>
              <div class="progress"><div style="width: {(repo.sizeBytes / maxSize) * 100}%"></div></div>
            </div>
          </button>
          <div class="actions">
            {#if job}
              <div class="job-mini" title={job.log.at(-1) ?? ""}>
                <div class={["progress", { indeterminate: job.progress == null }]}>
                  <div style="width: {job.progress ?? 0}%"></div>
                </div>
              </div>
            {:else}
              <button class="btn sm" title="git pull --ff-only" onclick={() => app.pull(repo.owner, repo.name)}>
                <Icon name="pull" size={14} /> Actualizar
              </button>
              <button class="btn sm icon danger" title="Borrar del worker" onclick={() => (confirmDelete = repo)}>
                <Icon name="trash" size={14} />
              </button>
            {/if}
          </div>
          {#if open}
            <dl class="details">
              <dt>Ruta</dt><dd class="mono">{repo.path}</dd>
              <dt>Remoto</dt>
              <dd class="mono">
                {repo.remoteUrl ?? "—"}
                {#if webUrl(repo.remoteUrl)}
                  <button class="btn ghost sm icon" title="Abrir en GitHub" onclick={() => openUrl(webUrl(repo.remoteUrl)!)}>
                    <Icon name="external" size={13} />
                  </button>
                {/if}
              </dd>
              <dt>Upstream</dt><dd class="mono">{repo.upstream ?? "—"}</dd>
              {#if repo.head}
                <dt>Último commit</dt>
                <dd><span class="mono">{repo.head.hash}</span></dd>
                <dt>Autor</dt><dd>{repo.head.author} · {formatDate(repo.head.date)}</dd>
              {/if}
              <dt>Tamaño</dt><dd>{formatBytes(repo.sizeBytes)} <span class="faint">(incluye .git)</span></dd>
            </dl>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
{/if}

{#if confirmDelete}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="overlay" onclick={() => (confirmDelete = null)}>
    <div class="dialog card" role="dialog" tabindex="-1" onclick={(e) => e.stopPropagation()}>
      <h3>¿Borrar {confirmDelete.owner}/{confirmDelete.name}?</h3>
      <p class="dim">
        Se borra la carpeta <span class="mono">{confirmDelete.path}</span> del worker
        ({formatBytes(confirmDelete.sizeBytes)}). El repo en GitHub no se toca.
      </p>
      {#if confirmDelete.changedFiles > 0 || confirmDelete.ahead}
        <p class="warn-box">
          <Icon name="alert" size={15} />
          Este repo tiene
          {#if confirmDelete.changedFiles > 0}{confirmDelete.changedFiles} cambio(s) sin commitear{/if}
          {#if confirmDelete.changedFiles > 0 && confirmDelete.ahead} y {/if}
          {#if confirmDelete.ahead}{confirmDelete.ahead} commit(s) sin pushear{/if}. Se van a perder.
        </p>
      {/if}
      <div class="dialog-actions">
        <button class="btn" onclick={() => (confirmDelete = null)}>Cancelar</button>
        <button class="btn solid-danger" onclick={doDelete}><Icon name="trash" size={14} /> Borrar</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .path {
    margin: 2px 0 0;
    font-size: 12.5px;
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    gap: 12px;
    margin-bottom: 18px;
  }
  .stat {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .stat span {
    font-size: 12px;
  }
  .stat strong {
    font-size: 22px;
    font-weight: 650;
    letter-spacing: -0.02em;
  }
  .stat strong.warn {
    color: var(--warn);
  }
  .toolbar {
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
  }
  .list {
    overflow: hidden;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr auto;
    border-bottom: 1px solid var(--border);
  }
  .row:last-child {
    border-bottom: none;
  }
  .row:hover,
  .row.open {
    background: var(--bg-hover);
  }
  .row-main {
    all: unset;
    display: grid;
    grid-template-columns: 16px minmax(200px, 1.1fr) minmax(160px, 1.4fr) 110px;
    align-items: center;
    gap: 14px;
    padding: 12px 8px 12px 14px;
    cursor: pointer;
    min-width: 0;
  }
  .row-main :global(.chev) {
    color: var(--text-faint);
    transition: transform 0.15s;
  }
  .row.open .row-main :global(.chev) {
    transform: rotate(90deg);
  }
  .name {
    min-width: 0;
  }
  .name > div:first-child {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
    margin-top: 5px;
  }
  .commit {
    min-width: 0;
  }
  .subject {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .small {
    font-size: 12px;
  }
  .size {
    display: flex;
    flex-direction: column;
    gap: 5px;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    padding-right: 14px;
  }
  .job-mini {
    width: 136px;
  }
  .details {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: 120px 1fr;
    gap: 6px 14px;
    margin: 0;
    padding: 4px 20px 16px 44px;
    font-size: 13px;
  }
  .details dt {
    color: var(--text-faint);
  }
  .details dd {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 6px;
    word-break: break-all;
  }
  .overlay {
    position: fixed;
    inset: 0;
    background: rgba(0, 0, 0, 0.5);
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dialog {
    width: min(480px, 92vw);
    padding: 22px;
    box-shadow: var(--shadow);
  }
  .dialog h3 {
    margin: 0 0 8px;
  }
  .dialog p {
    margin: 0 0 12px;
    word-break: break-word;
  }
  .warn-box {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--warn);
  }
  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 18px;
  }
  @media (max-width: 1050px) {
    .stats {
      grid-template-columns: repeat(2, 1fr);
    }
  }
</style>
