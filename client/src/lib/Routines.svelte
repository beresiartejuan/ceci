<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import RoutineForm from "./RoutineForm.svelte";
  import { EXAMPLES, describeTrigger, formatWhen, parseCron } from "./routines";
  import type { Routine, RoutineInput } from "./types";

  /** Diálogo abierto: una rutina para editar, o valores para una nueva. */
  let editing = $state<{ routine: Routine | null; initial: RoutineInput | null } | null>(null);
  let confirmDelete = $state<string | null>(null);
  let pending = $state<string | null>(null);

  let list = $derived(
    [...app.routines].sort((a, b) => Number(b.enabled) - Number(a.enabled) || a.name.localeCompare(b.name)),
  );

  const ago = (unix: number) => timeAgo(new Date(unix * 1000).toISOString());
  const running = (r: Routine) => chat.routine?.id === r.id || (!!r.lastRun && !r.lastRun.finishedAt);

  async function toggle(r: Routine) {
    pending = r.id;
    const input: RoutineInput = {
      name: r.name,
      task: r.task,
      trigger: r.trigger,
      enabled: !r.enabled,
      channel: r.channel ?? "app",
    };
    await app.run(() => api.updateRoutine(r.id, input), r.enabled ? `«${r.name}» pausada` : `«${r.name}» activada`);
    pending = null;
    app.refreshRoutines();
  }

  async function runNow(r: Routine) {
    pending = r.id;
    const busy = r.channel !== "telegram" && (!!chat.streaming || !!chat.routine);
    const ok = await app.run(() => api.runRoutine(r.id).then(() => true));
    pending = null;
    if (ok && busy) app.toast("info", `«${r.name}» va a correr apenas el chat esté libre`);
  }

  async function remove(r: Routine) {
    confirmDelete = null;
    pending = r.id;
    await app.run(() => api.deleteRoutine(r.id), `Rutina «${r.name}» borrada`);
    pending = null;
    app.refreshRoutines();
  }
</script>

<header class="page-head">
  <div>
    <h1>Rutinas</h1>
    <p class="dim intro">
      Tareas que {chat.agentName} hace sola: con un horario, una vez en un momento dado o cuando pasa algo (al abrir la app,
      al apagar el servidor…). Corren en el chat principal y el resultado aparece ahí (o en Telegram, si así lo elegís).
      También las puede crear cuando se lo pedís: <em>«recordame mañana a las 10 que renueve el dominio»</em>, <em>«todos los lunes revisá los repos»</em>.
    </p>
  </div>
  <div class="head-actions">
    <button class="btn icon" title="Actualizar" onclick={() => app.refreshRoutines()} disabled={app.routinesLoading}>
      <Icon name="refresh" size={14} class={app.routinesLoading ? "spin" : ""} />
    </button>
    <button class="btn primary" onclick={() => (editing = { routine: null, initial: null })} disabled={!app.connected}>
      <Icon name="plus" size={14} /> Nueva rutina
    </button>
  </div>
</header>

{#if app.routinesError && !app.routines.length}
  <div class="empty card">
    <Icon name="alert" size={36} />
    <h3>No se pudieron leer las rutinas</h3>
    <p>{app.routinesError}</p>
  </div>
{:else if !app.routines.length}
  <div class="empty card">
    <Icon name="clock" size={36} />
    <h3>Todavía no hay rutinas</h3>
    <p>Creá una desde cero o arrancá con alguna de estas ideas (las podés cambiar antes de guardar):</p>
    <div class="examples">
      {#each EXAMPLES as ex (ex.name)}
        <button
          class="example card"
          onclick={() => (editing = { routine: null, initial: ex })}
          disabled={!app.connected}
        >
          <span class="ex-head"><Icon name={ex.icon} size={15} /> <strong>{ex.name}</strong></span>
          <span class="faint ex-when">{describeTrigger(ex.trigger)}</span>
          <span class="dim ex-task">{ex.task}</span>
        </button>
      {/each}
    </div>
  </div>
{:else}
  <div class="list">
    {#each list as r (r.id)}
      <div class={["routine card", { off: !r.enabled }]}>
        <label class="toggle" title={r.enabled ? "Activa (clic para pausar)" : "Pausada (clic para activar)"}>
          <input type="checkbox" checked={r.enabled} onchange={() => toggle(r)} disabled={pending === r.id} />
        </label>

        <div class="body">
          <div class="title">
            <strong>{r.name}</strong>
            {#if r.channel === "telegram"}
              <span class="badge" title="Responde en Telegram"><Icon name="send" size={11} /> Telegram</span>
            {/if}
            {#if r.createdBy === "agent"}<span class="badge accent">creada por {chat.agentName}</span>{/if}
            {#if !r.enabled}<span class="badge">pausada</span>{/if}
            {#if running(r)}
              <span class="badge info"><Icon name="loader" size={11} class="spin" /> corriendo</span>
            {/if}
          </div>
          <div class="when dim">
            <Icon name={r.trigger.type === "event" ? "sparkles" : "clock"} size={13} />
            <span>{describeTrigger(r.trigger)}</span>
            {#if r.trigger.type === "schedule" && parseCron(r.trigger.cron).preset !== "cron"}
              <span class="mono faint">{r.trigger.cron}</span>
            {/if}
            {#if r.enabled && r.nextRun}<span class="faint">· próxima: {formatWhen(r.nextRun)}</span>{/if}
          </div>
          <p class="task faint" title={r.task}>{r.task}</p>
          {#if r.lastRun && r.lastRun.finishedAt}
            <div class="last">
              {#if r.lastRun.ok}
                <span class="faint"><Icon name="check" size={12} /> Última vez: {ago(r.lastRun.startedAt)}</span>
              {:else}
                <span class="err" title={r.lastRun.error ?? ""}>
                  <Icon name="alert" size={12} /> Falló {ago(r.lastRun.startedAt)}{r.lastRun.error ? `: ${r.lastRun.error}` : ""}
                </span>
              {/if}
            </div>
          {/if}
        </div>

        <div class="actions">
          {#if confirmDelete === r.id}
            <button class="btn sm solid-danger" onclick={() => remove(r)}><Icon name="check" size={13} /> Borrar</button>
            <button class="btn sm icon" title="Cancelar" onclick={() => (confirmDelete = null)}>
              <Icon name="x" size={13} />
            </button>
          {:else}
            <button
              class="btn sm"
              title={r.channel === "telegram" ? "Ejecutar ahora (responde en Telegram)" : "Ejecutar ahora en el chat"}
              onclick={() => runNow(r)}
              disabled={pending === r.id || running(r) || !app.connected}
            >
              <Icon name="play" size={12} /> Ejecutar ahora
            </button>
            <button class="btn sm icon" title="Editar" onclick={() => (editing = { routine: r, initial: null })}>
              <Icon name="pencil" size={13} />
            </button>
            <button class="btn sm icon danger" title="Borrar" onclick={() => (confirmDelete = r.id)} disabled={pending === r.id}>
              <Icon name="trash" size={13} />
            </button>
          {/if}
        </div>
      </div>
    {/each}
  </div>
  <p class="faint note">
    Las rutinas corren sin que nadie esté mirando: los comandos pasan por la lista de vigilancia y el juez, igual que
    cuando la IA ejecuta algo sola.
  </p>
{/if}

{#if editing}
  <RoutineForm routine={editing.routine} initial={editing.initial} onclose={() => (editing = null)} />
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
  .examples {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
    gap: 10px;
    width: 100%;
    max-width: 760px;
    margin-top: 8px;
  }
  .example {
    all: unset;
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 12px 14px;
    text-align: left;
    background: var(--bg);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    cursor: pointer;
  }
  .example:hover:not(:disabled) {
    border-color: var(--accent);
    background: var(--bg-hover);
  }
  .example:focus-visible {
    outline: 2px solid var(--accent);
  }
  .example:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .ex-head {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .ex-head :global(svg) {
    color: var(--accent);
  }
  .ex-when {
    font-size: 12px;
  }
  .ex-task {
    font-size: 12.5px;
    line-height: 1.45;
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .routine {
    display: flex;
    align-items: flex-start;
    gap: 12px;
    padding: 12px 14px;
  }
  .routine.off .body {
    opacity: 0.65;
  }
  .toggle {
    padding-top: 2px;
    cursor: pointer;
  }
  .toggle input {
    cursor: pointer;
  }
  .body {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .title {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }
  .when {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    font-size: 12.5px;
  }
  .task {
    margin: 0;
    font-size: 12.5px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .last {
    font-size: 12px;
  }
  .last :global(svg) {
    vertical-align: -2px;
  }
  .err {
    color: var(--danger);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .note {
    margin: 14px 2px 0;
    font-size: 12px;
  }
</style>
