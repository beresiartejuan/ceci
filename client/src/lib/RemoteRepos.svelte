<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { formatBytes, timeAgo } from "./format";
  import Icon from "./Icon.svelte";

  type Visibility = "all" | "private" | "public";
  let query = $state("");
  let visibility = $state<Visibility>("all");
  let hideCloned = $state(false);
  let showArchived = $state(false);

  const isLocal = (owner: string, name: string) => app.localKeys.has(`${owner}/${name}`.toLowerCase());

  let filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return app.remote.filter((r) => {
      if (visibility === "private" && !r.isPrivate) return false;
      if (visibility === "public" && r.isPrivate) return false;
      if (hideCloned && isLocal(r.owner, r.name)) return false;
      if (!showArchived && r.isArchived) return false;
      if (q && !`${r.name} ${r.description ?? ""}`.toLowerCase().includes(q)) return false;
      return true;
    });
  });

  let clonedCount = $derived(app.remote.filter((r) => isLocal(r.owner, r.name)).length);

  $effect(() => {
    // Primera carga al entrar a la pestaña (o al loguearse).
    if (app.status?.gh.loggedIn && !app.remoteLoaded) {
      app.refreshRemote();
    }
  });

  function changeOwner(e: Event) {
    app.owner = (e.target as HTMLSelectElement).value;
    app.remote = [];
    app.refreshRemote();
  }
</script>

<header class="page-head">
  <div>
    <h1>GitHub</h1>
    <p class="dim">
      {#if app.status?.gh.loggedIn}
        Repos de la cuenta <strong>{app.status.gh.account}</strong> vistos desde el worker
        {#if app.remote.length}· {clonedCount}/{app.remote.length} descargados{/if}
      {:else}
        El worker no tiene una cuenta de GitHub configurada
      {/if}
    </p>
  </div>
  {#if app.status?.gh.loggedIn}
    <button class="btn" onclick={() => app.refreshRemote()} disabled={app.remoteLoading}>
      <Icon name="refresh" class={app.remoteLoading ? "spin" : ""} /> Actualizar
    </button>
  {/if}
</header>

{#if !app.status?.gh.installed}
  <div class="empty card">
    <Icon name="alert" size={36} />
    <h3>gh no está instalado en el worker</h3>
    <p>Instalalo con <span class="mono">sudo apt install gh</span> en el worker.</p>
  </div>
{:else if !app.status?.gh.loggedIn}
  <div class="empty card">
    <Icon name="github" size={36} />
    <h3>Conectá tu cuenta de GitHub</h3>
    <p>Para ver y descargar tus repos privados, el worker necesita estar logueado con <span class="mono">gh</span>.</p>
    <button class="btn primary" onclick={() => app.openSettings("github")}>Configurar cuenta</button>
  </div>
{:else}
  <div class="toolbar">
    <label class="search">
      <Icon name="search" />
      <input class="input" placeholder="Buscar por nombre o descripción…" bind:value={query} />
    </label>
    {#if app.owners.length > 1}
      <select class="input" value={app.owner} onchange={changeOwner}>
        {#each app.owners as o}<option value={o}>{o}</option>{/each}
      </select>
    {/if}
    <div class="segmented">
      <button class={{ active: visibility === "all" }} onclick={() => (visibility = "all")}>Todos</button>
      <button class={{ active: visibility === "private" }} onclick={() => (visibility = "private")}>Privados</button>
      <button class={{ active: visibility === "public" }} onclick={() => (visibility = "public")}>Públicos</button>
    </div>
  </div>
  <div class="toggles">
    <label><input type="checkbox" bind:checked={hideCloned} /> Ocultar descargados</label>
    <label><input type="checkbox" bind:checked={showArchived} /> Mostrar archivados</label>
  </div>

  {#if app.remoteError}
    <div class="empty card">
      <Icon name="alert" size={36} />
      <h3>Error consultando GitHub</h3>
      <p>{app.remoteError}</p>
    </div>
  {:else if app.remoteLoading && !app.remote.length}
    <div class="empty"><Icon name="loader" size={28} class="spin" /><p>Consultando GitHub…</p></div>
  {:else if !filtered.length}
    <div class="empty card"><h3>Sin resultados</h3></div>
  {:else}
    <div class="grid">
      {#each filtered as repo (repo.owner + "/" + repo.name)}
        {const local = $derived(isLocal(repo.owner, repo.name))}
        {const job = $derived(app.jobFor(repo.owner, repo.name))}
        <article class={["repo card", { local }]}>
          <div class="top">
            <button class="title" title="Abrir en GitHub" onclick={() => openUrl(repo.url)}>
              {repo.name}
            </button>
            <div class="badges">
              {#if repo.isPrivate}<span class="badge warn"><Icon name="lock" size={10} />privado</span>{/if}
              {#if repo.isFork}<span class="badge">fork</span>{/if}
              {#if repo.isArchived}<span class="badge">archivado</span>{/if}
            </div>
          </div>
          <p class={["desc", { faint: !repo.description }]}>{repo.description ?? "Sin descripción"}</p>
          <div class="foot">
            <div class="facts faint">
              {#if repo.language}<span>{repo.language}</span>{/if}
              <span>~{formatBytes(repo.diskUsageKb * 1024)}</span>
              <span>{timeAgo(repo.updatedAt)}</span>
            </div>
            {#if job}
              <div class="job">
                <div class={["progress", { indeterminate: job.progress == null }]}>
                  <div style="width: {job.progress ?? 0}%"></div>
                </div>
                <span class="faint">{job.progress ?? 0}%</span>
              </div>
            {:else if local}
              <span class="badge accent"><Icon name="check" size={11} />En el worker</span>
            {:else}
              <button class="btn sm primary" onclick={() => app.clone(repo.owner, repo.name)}>
                <Icon name="download" size={14} /> Descargar
              </button>
            {/if}
          </div>
        </article>
      {/each}
    </div>
  {/if}
{/if}

<style>
  .toolbar {
    display: flex;
    gap: 10px;
    margin-bottom: 10px;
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
  .segmented {
    display: flex;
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
  .toggles {
    display: flex;
    gap: 18px;
    margin-bottom: 14px;
    color: var(--text-dim);
    font-size: 13px;
  }
  .toggles label {
    display: flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
  }
  .toggles input {
    accent-color: var(--accent);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(300px, 1fr));
    gap: 12px;
  }
  .repo {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    transition: border-color 0.12s;
  }
  .repo:hover {
    border-color: var(--border-strong);
  }
  .repo.local {
    border-left: 3px solid var(--accent);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }
  .title {
    all: unset;
    font-weight: 600;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .title:hover {
    color: var(--accent);
    text-decoration: underline;
  }
  .badges {
    display: flex;
    gap: 4px;
    flex-shrink: 0;
  }
  .desc {
    margin: 0;
    font-size: 13px;
    color: var(--text-dim);
    display: -webkit-box;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    -webkit-box-orient: vertical;
    overflow: hidden;
    min-height: 2.9em;
  }
  .desc.faint {
    color: var(--text-faint);
  }
  .foot {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-top: auto;
  }
  .facts {
    display: flex;
    gap: 10px;
    font-size: 12px;
  }
  .job {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 140px;
    font-size: 12px;
  }
  .job .progress {
    flex: 1;
  }
</style>
