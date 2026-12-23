<script lang="ts">
  // Alta y edición de una rutina (diálogo modal).
  import { untrack } from "svelte";
  import { app } from "./store.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import {
    DEFAULT_SCHEDULE,
    EVENTS,
    EVENT_LABELS,
    WEEKDAYS,
    buildCron,
    formatWhen,
    fromLocalInput,
    parseCron,
    toLocalInput,
    type Schedule,
  } from "./routines";
  import type { AppEvent, Routine, Channel, RoutineInput, RoutinePreview, RoutineTrigger } from "./types";

  let {
    routine = null,
    initial = null,
    onclose,
  }: {
    /** Rutina a editar (null = nueva). */
    routine?: Routine | null;
    /** Valores para arrancar una nueva (ejemplos). */
    initial?: RoutineInput | null;
    onclose: () => void;
  } = $props();

  type Kind = RoutineTrigger["type"];

  // Valores iniciales: se leen una sola vez al abrir el diálogo.
  const start = untrack(() => routine ?? initial);
  const startTrigger = start?.trigger;
  let name = $state(start?.name ?? "");
  let task = $state(start?.task ?? "");
  let enabled = $state(start?.enabled ?? true);
  let channel = $state<Channel>(start?.channel ?? "app");
  let kind = $state<Kind>(startTrigger?.type ?? "schedule");
  let schedule = $state<Schedule>(
    startTrigger?.type === "schedule" ? parseCron(startTrigger.cron) : { ...DEFAULT_SCHEDULE },
  );
  let onceAt = $state(
    startTrigger?.type === "once" ? toLocalInput(startTrigger.at) : toLocalInput(Date.now() / 1000 + 3600),
  );
  let event = $state<AppEvent>(startTrigger?.type === "event" ? startTrigger.event : "firstOpenOfDay");

  let saving = $state(false);
  let error = $state<string | null>(null);
  let preview = $state<RoutinePreview | null>(null);
  let previewError = $state<string | null>(null);
  let previewing = $state(false);
  let nameInput = $state<HTMLInputElement | null>(null);

  $effect(() => {
    nameInput?.focus();
  });

  // Para saber si Telegram está vinculado.
  $effect(() => {
    if (app.connected) untrack(() => app.refreshTelegram());
  });
  let telegramReady = $derived(!!app.telegram?.paired);

  function openTelegramSettings() {
    onclose();
    app.openSettings("telegram");
  }

  let trigger = $derived.by((): RoutineTrigger | null => {
    if (kind === "schedule") {
      const cron = buildCron(schedule);
      return cron ? { type: "schedule", cron } : null;
    }
    if (kind === "once") {
      const at = fromLocalInput(onceAt);
      return at === null ? null : { type: "once", at };
    }
    return { type: "event", event };
  });

  // Vista previa en vivo (con una pausa para no consultar en cada tecla).
  let seq = 0;
  $effect(() => {
    const t = trigger;
    const id = ++seq;
    if (!t) {
      preview = null;
      previewError = kind === "once" ? "Elegí la fecha y la hora." : "Escribí la expresión cron.";
      return;
    }
    previewing = true;
    const timer = setTimeout(async () => {
      try {
        const p = await api.previewRoutine(t);
        if (id !== seq) return;
        preview = p;
        previewError = null;
      } catch (e) {
        if (id !== seq) return;
        preview = null;
        previewError = errorMessage(e);
      } finally {
        if (id === seq) previewing = false;
      }
    }, 350);
    return () => clearTimeout(timer);
  });

  function setPreset(preset: Schedule["preset"]) {
    // Al pasar a "avanzado" se arranca desde lo que ya estaba armado.
    if (preset === "cron" && schedule.preset !== "cron") schedule.cron = buildCron(schedule);
    schedule.preset = preset;
  }

  let canSave = $derived(!!name.trim() && !!task.trim() && !!trigger && !previewError && !saving);

  async function save() {
    if (!canSave || !trigger) return;
    saving = true;
    error = null;
    const input: RoutineInput = { name: name.trim(), task: task.trim(), trigger, enabled, channel };
    try {
      if (routine) await api.updateRoutine(routine.id, input);
      else await api.createRoutine(input);
      app.toast("ok", routine ? "Rutina guardada" : `Rutina «${input.name}» creada`);
      app.refreshRoutines();
      onclose();
    } catch (e) {
      error = errorMessage(e);
    } finally {
      saving = false;
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && !saving) onclose();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={() => !saving && onclose()}>
  <div class="dialog card" role="dialog" tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <h3><Icon name="clock" size={18} /> {routine ? "Editar rutina" : "Nueva rutina"}</h3>

    <form onsubmit={(e) => { e.preventDefault(); save(); }}>
      <label>
        <span>Nombre</span>
        <input bind:this={nameInput} class="input" bind:value={name} maxlength="80" placeholder="Resumen del día" />
      </label>

      <label>
        <span>Qué tiene que hacer</span>
        <textarea
          class="input area"
          bind:value={task}
          rows="4"
          placeholder="Contame el estado del servidor: espacio en disco, servicios caídos y repos con cambios sin subir."
        ></textarea>
      </label>

      <div class="field">
        <span class="label">Cuándo</span>
        <div class="tabs" role="tablist">
          <button type="button" role="tab" aria-selected={kind === "schedule"} class={{ active: kind === "schedule" }} onclick={() => (kind = "schedule")}>
            <Icon name="refresh" size={13} /> Horario
          </button>
          <button type="button" role="tab" aria-selected={kind === "once"} class={{ active: kind === "once" }} onclick={() => (kind = "once")}>
            <Icon name="clock" size={13} /> Una vez
          </button>
          <button type="button" role="tab" aria-selected={kind === "event"} class={{ active: kind === "event" }} onclick={() => (kind = "event")}>
            <Icon name="sparkles" size={13} /> Evento
          </button>
        </div>
      </div>

      {#if kind === "schedule"}
        <div class="row">
          <select class="input" value={schedule.preset} onchange={(e) => setPreset((e.target as HTMLSelectElement).value as Schedule["preset"])}>
            <option value="daily">Todos los días</option>
            <option value="weekdays">Días hábiles (lunes a viernes)</option>
            <option value="weekly">Una vez por semana</option>
            <option value="hours">Cada N horas</option>
            <option value="cron">Avanzado: expresión cron</option>
          </select>
          {#if schedule.preset === "weekly"}
            <select class="input" bind:value={schedule.weekday}>
              {#each WEEKDAYS as d, i}<option value={i}>{d}</option>{/each}
            </select>
          {/if}
          {#if schedule.preset === "daily" || schedule.preset === "weekdays" || schedule.preset === "weekly"}
            <span class="dim">a las</span>
            <input class="input time" type="time" bind:value={schedule.time} required />
          {:else if schedule.preset === "hours"}
            <span class="dim">cada</span>
            <input class="input num" type="number" min="1" max="23" bind:value={schedule.hours} />
            <span class="dim">horas</span>
          {/if}
        </div>
        {#if schedule.preset === "cron"}
          <input class="input mono" bind:value={schedule.cron} placeholder="0 9 * * 1-5" spellcheck="false" />
          <p class="faint small">
            Cinco campos: <span class="mono">minuto hora día mes día-de-semana</span> (0 = domingo). Por ejemplo
            <span class="mono">30 8 * * 1-5</span> = días hábiles a las 8:30.
          </p>
        {/if}
        <p class="faint small">Los horarios son en la hora local del servidor.</p>
      {:else if kind === "once"}
        <input class="input" type="datetime-local" bind:value={onceAt} />
        <p class="faint small">Corre una sola vez y después queda desactivada.</p>
      {:else}
        <select class="input" bind:value={event}>
          {#each EVENTS as ev}<option value={ev}>{EVENT_LABELS[ev]}</option>{/each}
        </select>
        {#if event === "powerOff"}
          <p class="faint small">Corre antes de apagar el servidor desde la app (hasta ~3 minutos) y después se apaga.</p>
        {:else if event === "systemBoot"}
          <p class="faint small">
            Corre cuando el worker arranca en los primeros minutos después de prender la máquina; no cuando sólo se reinicia
            el worker.
          </p>
        {:else if event === "workerStarted"}
          <p class="faint small">Corre cada vez que arranca el worker: al prender la máquina y también al reiniciarlo.</p>
        {/if}
      {/if}

      <div class={["preview", { err: !!previewError }]}>
        {#if previewError}
          <Icon name="alert" size={13} /> <span>{previewError}</span>
        {:else if preview}
          <Icon name={previewing ? "loader" : "check"} size={13} class={previewing ? "spin" : ""} />
          <span>
            {preview.description}
            {#if preview.next.length}
              <span class="faint">· próximas: {preview.next.map(formatWhen).join(" · ")}</span>
            {/if}
          </span>
        {:else}
          <Icon name="loader" size={13} class="spin" /> <span class="faint">Revisando…</span>
        {/if}
      </div>

      <div class="field">
        <span class="label">Dónde responde</span>
        <div class="tabs" role="radiogroup" aria-label="Dónde responde">
          <button type="button" role="radio" aria-checked={channel === "app"} class={{ active: channel === "app" }} onclick={() => (channel = "app")}>
            <Icon name="sparkles" size={13} /> App
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={channel === "telegram"}
            class={{ active: channel === "telegram" }}
            onclick={() => (channel = "telegram")}
            disabled={!telegramReady && channel !== "telegram"}
            title={telegramReady ? undefined : "Primero vinculá tu cuenta de Telegram"}
          >
            <Icon name="send" size={13} /> Telegram
          </button>
        </div>
        {#if channel === "telegram"}
          {#if telegramReady}
            <p class="faint small">Corre en la conversación de Telegram y la respuesta te llega al teléfono.</p>
          {:else}
            <p class="err small">
              <Icon name="alert" size={13} /> Telegram no está vinculado: la rutina va a fallar hasta que lo vincules.
              <button type="button" class="link" onclick={openTelegramSettings}>Ir a Ajustes → Telegram</button>
            </p>
          {/if}
        {:else if !telegramReady}
          <p class="faint small">
            Para que responda por Telegram, vinculá tu cuenta en
            <button type="button" class="link" onclick={openTelegramSettings}>Ajustes → Telegram</button>.
          </p>
        {:else}
          <p class="faint small">Corre en el chat de la app y el resultado aparece ahí.</p>
        {/if}
      </div>

      <label class="switch">
        <input type="checkbox" bind:checked={enabled} />
        <span>Activa</span>
      </label>

      {#if error}<p class="err small"><Icon name="alert" size={13} /> {error}</p>{/if}

      <div class="dialog-actions">
        <button type="button" class="btn" onclick={onclose} disabled={saving}>Cancelar</button>
        <button class="btn primary" disabled={!canSave}>
          <Icon name={saving ? "loader" : "check"} size={14} class={saving ? "spin" : ""} />
          {routine ? "Guardar" : "Crear rutina"}
        </button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dialog {
    width: min(560px, 94vw);
    max-height: 92vh;
    overflow-y: auto;
    padding: 22px;
    box-shadow: var(--shadow);
  }
  h3 {
    margin: 0 0 14px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  h3 :global(svg) {
    color: var(--accent);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  label:not(.switch),
  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font: inherit;
    line-height: 1.5;
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    width: fit-content;
  }
  .tabs button {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 12px;
    border-radius: var(--radius-sm);
    font-size: 13px;
    color: var(--text-dim);
    cursor: pointer;
  }
  .tabs button:hover {
    color: var(--text);
  }
  .tabs button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .tabs button:disabled:hover {
    color: var(--text-dim);
  }
  .link {
    all: unset;
    color: var(--accent);
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
  }
  .tabs button.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tabs button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .time {
    width: 110px;
  }
  .num {
    width: 72px;
  }
  .preview {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    color: var(--text);
    font-size: 12.5px;
    line-height: 1.5;
  }
  .preview :global(svg) {
    flex-shrink: 0;
    margin-top: 3px;
    color: var(--accent);
  }
  .preview.err {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .preview.err :global(svg) {
    color: var(--danger);
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 13.5px;
    cursor: pointer;
  }
  .small {
    margin: 0;
    font-size: 12px;
    line-height: 1.5;
  }
  .err {
    color: var(--danger);
  }
  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 6px;
  }
</style>
