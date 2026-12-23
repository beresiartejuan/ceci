<script lang="ts">
  // Tareas en segundo plano: lo que se delegó a pi o los procesos largos que
  // dejó corriendo el agente (o vos), con el registro de cada una.
  import { onDestroy, onMount, tick, untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import DecisionMeta from "./DecisionMeta.svelte";
  import TaskForm from "./TaskForm.svelte";
  import { KIND_LABEL, STATE_LABEL, STATE_STYLE, formatCost, formatDuration, shortPath, tasks } from "./tasks.svelte";
  import type { Task } from "./types";

  let showForm = $state(false);
  let confirmDelete = $state<string | null>(null);
  let pending = $state<string | null>(null);

  // Reloj para el tiempo transcurrido de las que corren.
  let now = $state(Date.now() / 1000);
  const timer = setInterval(() => {
    if (tasks.running) now = Date.now() / 1000;
  }, 1000);

  onMount(() => {
    tasks.visible = true;
    tasks.refresh();
    if (tasks.selected) tasks.refreshDetail();
  });
  onDestroy(() => {
    tasks.visible = false;
    clearInterval(timer);
  });

  let list = $derived(tasks.list ?? []);
  let current = $derived(list.find((t) => t.id === tasks.selected) ?? null);
  let detail = $derived(tasks.detail?.task.id === tasks.selected ? tasks.detail : null);
  /** La versión más nueva de la seleccionada (la del detalle si ya llegó). */
  let task = $derived(detail?.task ?? current);

  // Si no hay ninguna elegida, se abre la primera.
  $effect(() => {
    if (!tasks.selected && list.length) untrack(() => tasks.select(list[0].id));
  });

  const ago = (unix: number) => timeAgo(new Date(unix * 1000).toISOString());
  function elapsed(t: Task) {
    const end = t.finishedAt ?? (t.state === "running" ? now : t.createdAt);
    return formatDuration(end - t.createdAt);
  }

  async function cancel(t: Task) {
    pending = t.id;
    await app.run(() => api.cancelTask(t.id), `Cancelando «${t.title}»…`);
    pending = null;
    tasks.refresh();
  }

  async function remove(t: Task) {
    confirmDelete = null;
    pending = t.id;
    const ok = await app.run(() => api.deleteTask(t.id).then(() => true), `Tarea «${t.title}» borrada`);
    pending = null;
    if (ok) tasks.remove(t.id);
    tasks.refresh();
  }

  function started(t: Task) {
    showForm = false;
    tasks.upsert(t);
    tasks.select(t.id);
    app.toast("info", `Tarea «${t.title}» lanzada`);
  }

  function copyLog() {
    if (!detail) return;
    navigator.clipboard.writeText(detail.log).then(() => app.toast("info", "Registro copiado"));
  }

  // Registro: se queda abajo mientras corre, salvo que hayas subido a leer.
  let logEl = $state<HTMLPreElement | null>(null);
  let stick = true;
  function onLogScroll() {
    if (!logEl) return;
    stick = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 40;
  }
  $effect(() => {
    void detail?.log;
    void tasks.selected;
    untrack(async () => {
      await tick();
      if (logEl && stick) logEl.scrollTop = logEl.scrollHeight;
    });
  });
  $effect(() => {
    // Al cambiar de tarea, se vuelve a pegar al final.
    void tasks.selected;
    stick = true;
  });
</script>

<header class="page-head">
  <div>
    <h1>Tareas</h1>
    <p class="dim intro">
      Trabajo que queda corriendo de fondo: lo que {chat.agentName} le delega al agente de código pi o los procesos largos
      (builds, scripts…). Al terminar te avisa en el chat desde donde se pidió.
    </p>
  </div>
  <div class="head-actions">
    <button class="btn icon" title="Actualizar" onclick={() => tasks.refresh()} disabled={tasks.loading}>
      <Icon name="refresh" size={14} class={tasks.loading ? "spin" : ""} />
    </button>
    <button class="btn primary" onclick={() => (showForm = true)} disabled={!app.connected}>
      <Icon name="plus" size={14} /> Nueva tarea
    </button>
  </div>
</header>

{#if tasks.error && !list.length}
  <div class="empty card">
    <Icon name="alert" size={36} />
    <h3>No se pudieron leer las tareas</h3>
    <p>{tasks.error}</p>
  </div>
{:else if !list.length}
  <div class="empty card">
    <Icon name="layers" size={36} />
    <h3>{tasks.list ? "Todavía no hay tareas" : "Cargando…"}</h3>
    {#if tasks.list}
      <p>
        Pedile a {chat.agentName} algo como <em>«delegale a pi que agregue tests al parser de ~/code/mi-repo»</em> o
        <em>«corré el build de release en segundo plano»</em>, o lanzá una vos.
      </p>
    {/if}
  </div>
{:else}
  <div class="layout">
    <div class="list" role="listbox" aria-label="Tareas">
      {#each list as t (t.id)}
        {const st = $derived(STATE_STYLE[t.state])}
        <div
          class={["task card", { selected: t.id === tasks.selected }]}
          role="option"
          aria-selected={t.id === tasks.selected}
          tabindex="0"
          onclick={() => tasks.select(t.id)}
          onkeydown={(e) => {
            if (e.target === e.currentTarget && (e.key === "Enter" || e.key === " ")) {
              e.preventDefault();
              tasks.select(t.id);
            }
          }}
        >
          <span class={["state", st.kind]} title={STATE_LABEL[t.state]}>
            <Icon name={st.icon} size={15} class={t.state === "running" ? "spin" : ""} />
          </span>
          <div class="body">
            <div class="title">
              <strong>{t.title}</strong>
              <span class="badge">{KIND_LABEL[t.kind]}</span>
              {#if t.channel === "telegram"}
                <span class="badge" title="Avisa en Telegram"><Icon name="send" size={11} /> Telegram</span>
              {/if}
            </div>
            <div class="meta faint">
              <span>{t.origin === "agent" ? "la pidió el agente" : "vos"}</span>
              <span>· {ago(t.createdAt)}</span>
              <span>· {t.state === "running" ? `hace ${elapsed(t)}` : elapsed(t)}</span>
              {#if t.kind === "pi" && t.steps}<span>· {t.steps} {t.steps === 1 ? "paso" : "pasos"}</span>{/if}
              {#if t.costUsd != null}<span>· {formatCost(t.costUsd)}</span>{/if}
            </div>
            <div class="cwd mono faint" title={t.cwd}>{shortPath(t.cwd)}</div>
          </div>
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="actions" onclick={(e) => e.stopPropagation()}>
            {#if t.state === "running"}
              <button class="btn sm icon danger" title="Cancelar" onclick={() => cancel(t)} disabled={pending === t.id}>
                <Icon name="square" size={12} />
              </button>
            {:else if confirmDelete === t.id}
              <button class="btn sm solid-danger" onclick={() => remove(t)}><Icon name="check" size={13} /> Borrar</button>
              <button class="btn sm icon" title="No borrar" onclick={() => (confirmDelete = null)}>
                <Icon name="x" size={13} />
              </button>
            {:else}
              <button class="btn sm icon danger" title="Borrar" onclick={() => (confirmDelete = t.id)} disabled={pending === t.id}>
                <Icon name="trash" size={13} />
              </button>
            {/if}
          </div>
        </div>
      {/each}
    </div>

    {#if task}
      {const st = $derived(STATE_STYLE[task.state])}
      <section class="detail card" aria-label="Detalle de la tarea">
        <header class="d-head">
          <div class="d-title">
            <h2>{task.title}</h2>
            <span class={["badge", st.kind]}>
              <Icon name={st.icon} size={11} class={task.state === "running" ? "spin" : ""} />
              {STATE_LABEL[task.state]}{task.exitCode != null && task.state !== "running" ? ` · exit ${task.exitCode}` : ""}
            </span>
          </div>
          <div class="d-meta faint">
            <span>{task.kind === "pi" ? "Delegada a pi" : "Proceso"}</span>
            {#if task.model}<span>· <span class="mono">{task.model}</span></span>{/if}
            <span>· {task.state === "running" ? `corriendo hace ${elapsed(task)}` : `duró ${elapsed(task)}`}</span>
            <span>· máximo {task.timeoutMinutes} min</span>
            {#if task.kind === "pi"}<span>· {task.steps} {task.steps === 1 ? "paso" : "pasos"}</span>{/if}
            {#if task.costUsd != null}<span>· {formatCost(task.costUsd)}</span>{/if}
          </div>
          <div class="d-cwd mono faint" title={task.cwd}><Icon name="folder" size={12} /> {task.cwd}</div>
        </header>

        <div class="block">
          <span class="label">{task.kind === "pi" ? "Pedido" : "Comando"}</span>
          <pre class="input-text">{task.input}</pre>
        </div>

        {#if task.decision}
          <div class="block">
            <span class="label">Revisión antes de lanzar</span>
            <DecisionMeta decision={task.decision} />
          </div>
        {/if}

        {#if task.error}
          <p class="error"><Icon name="alert" size={13} /> {task.error}</p>
        {/if}

        {#if task.summary}
          <div class="block">
            <span class="label">{task.kind === "pi" ? "Respuesta de pi" : "Final de la salida"}</span>
            {#if task.kind === "pi"}
              <div class="summary"><Markdown source={task.summary} /></div>
            {:else}
              <pre class="out">{task.summary}</pre>
            {/if}
          </div>
        {/if}

        {#if task.changes}
          <div class="block">
            <span class="label">Cambios en la carpeta</span>
            <pre class="out">{task.changes}</pre>
          </div>
        {/if}

        <div class="block">
          <div class="log-head">
            <span class="label">
              Registro
              {#if detail?.truncated}<span class="faint">(se muestra el final)</span>{/if}
            </span>
            <button class="btn sm" onclick={copyLog} disabled={!detail?.log}>
              <Icon name="copy" size={12} /> Copiar registro
            </button>
          </div>
          {#if tasks.detailError && !detail}
            <p class="error"><Icon name="alert" size={13} /> {tasks.detailError}</p>
          {:else if !detail}
            <p class="faint small"><Icon name="loader" size={12} class="spin" /> Cargando…</p>
          {:else}
            <pre class="log" bind:this={logEl} onscroll={onLogScroll}>{detail.log || "(sin salida todavía)"}</pre>
          {/if}
        </div>
      </section>
    {/if}
  </div>
  <p class="faint note">
    pi no tiene juez propio: cada tarea la revisa el juez antes de arrancar y corre aislada, escribiendo sólo en su
    carpeta. Revisá el registro y los cambios antes de subirlos.
  </p>
{/if}

{#if showForm}
  <TaskForm onclose={() => (showForm = false)} onstarted={started} />
{/if}

<style>
  .intro {
    max-width: 680px;
    line-height: 1.55;
  }
  .head-actions {
    display: flex;
    gap: 8px;
    flex-shrink: 0;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
    align-items: start;
  }
  @media (min-width: 1100px) {
    .layout {
      grid-template-columns: minmax(0, 2fr) minmax(0, 3fr);
    }
    .detail {
      position: sticky;
      top: 0;
    }
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    min-width: 0;
  }
  .task {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 10px 12px;
    cursor: pointer;
    min-width: 0;
    transition: background 0.12s, border-color 0.12s;
  }
  .task:hover {
    background: var(--bg-hover);
  }
  .task.selected {
    border-color: var(--accent-ring);
    background: var(--accent-soft);
  }
  .task:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }
  .state {
    padding-top: 2px;
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .state.info,
  .state.accent {
    color: var(--accent);
  }
  .state.danger {
    color: var(--danger);
  }
  .state.warn {
    color: var(--warn);
  }
  .body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
  }
  .title strong {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .meta,
  .d-meta {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    font-size: 12px;
  }
  .cwd {
    font-size: 11.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .detail {
    min-width: 0;
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .d-head {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .d-title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
    overflow-wrap: anywhere;
  }
  .d-cwd {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 11.5px;
    overflow-wrap: anywhere;
    word-break: break-all;
  }
  .d-cwd :global(svg) {
    flex-shrink: 0;
  }
  .block {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .label {
    font-size: 11.5px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-faint);
  }
  .label .faint {
    font-weight: 400;
    text-transform: none;
    letter-spacing: 0;
  }
  pre {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg);
    border: 1px solid var(--border);
    font-family: var(--mono);
    font-size: 11.5px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    word-break: break-word;
  }
  .input-text {
    max-height: 220px;
    overflow: auto;
    font-size: 12px;
  }
  .out {
    max-height: 260px;
    overflow: auto;
  }
  .summary {
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg);
    border: 1px solid var(--border);
    font-size: 13px;
    max-height: 420px;
    overflow: auto;
  }
  .log-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
  }
  .log {
    height: 360px;
    resize: vertical;
    overflow: auto;
    word-break: break-all;
  }
  .error {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 12.5px;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .error :global(svg) {
    flex-shrink: 0;
    margin-top: 3px;
  }
  .small {
    margin: 0;
    font-size: 12px;
  }
  .note {
    margin: 14px 2px 0;
    font-size: 12px;
    max-width: 760px;
    line-height: 1.5;
  }
</style>
