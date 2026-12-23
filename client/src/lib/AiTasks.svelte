<script lang="ts">
  // Ajustes → Tareas y pi: si el agente puede dejar trabajo de fondo, con qué
  // modelo corre pi y los topes de tiempo y cantidad.
  import { untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import { tasks } from "./tasks.svelte";
  import { DEFAULT_TASK_SETTINGS, type TaskSettings } from "./types";

  const THINKING = ["off", "minimal", "low", "medium", "high", "xhigh"];

  let saved = $derived(chat.settings ? { ...DEFAULT_TASK_SETTINGS, ...chat.settings.tools.tasks } : null);
  let form = $state<TaskSettings | null>(null);
  let saving = $state(false);

  $effect(() => {
    if (saved && !form) form = { ...saved };
  });

  $effect(() => {
    if (app.connected) untrack(() => tasks.refreshPi());
  });

  let providers = $derived(chat.settings?.providers ?? []);
  let providerId = $derived(form?.piProviderId ?? "");
  let provider = $derived(providers.find((p) => p.id === providerId) ?? null);
  let looksOpenRouter = $derived(!provider || /openrouter/i.test(`${provider.id} ${provider.name} ${provider.baseUrl}`));
  let models = $derived(providerId ? (chat.models[providerId] ?? []) : []);

  // Modelos del proveedor elegido (para sugerir en el campo).
  $effect(() => {
    const id = providerId;
    if (id) untrack(() => chat.loadModels(id));
  });

  const norm = (s: TaskSettings): TaskSettings => ({
    enabled: s.enabled,
    piProviderId: s.piProviderId || null,
    piModel: s.piModel?.trim() || null,
    piThinking: s.piThinking || null,
    maxRunning: Number(s.maxRunning),
    defaultTimeoutMinutes: Number(s.defaultTimeoutMinutes),
    maxTimeoutMinutes: Number(s.maxTimeoutMinutes),
    notify: s.notify,
  });
  let dirty = $derived(!!form && !!saved && JSON.stringify(norm(form)) !== JSON.stringify(norm(saved)));

  let problem = $derived.by((): string | null => {
    if (!form) return null;
    const n = norm(form);
    if (!Number.isInteger(n.maxRunning) || n.maxRunning < 1 || n.maxRunning > 5) return "Tareas a la vez: entre 1 y 5.";
    if (!Number.isInteger(n.maxTimeoutMinutes) || n.maxTimeoutMinutes < 1) return "El tiempo máximo tiene que ser al menos 1 minuto.";
    if (!Number.isInteger(n.defaultTimeoutMinutes) || n.defaultTimeoutMinutes < 1) return "El tiempo por defecto tiene que ser al menos 1 minuto.";
    if (n.defaultTimeoutMinutes > n.maxTimeoutMinutes) return "El tiempo por defecto no puede pasar el máximo.";
    return null;
  });

  async function save() {
    if (!form || problem) return;
    saving = true;
    const s = await app.run(() => api.setTaskSettings(norm(form!)), "Ajustes de tareas guardados");
    saving = false;
    if (s) {
      chat.settings = s;
      form = { ...DEFAULT_TASK_SETTINGS, ...s.tools.tasks };
      tasks.refreshPi();
    }
  }
</script>

<SettingsSection icon="layers" title="Tareas y pi">
  {#snippet description()}
    {chat.agentName} puede dejar trabajo corriendo de fondo: delegarle una tarea de código a <strong>pi</strong> (un agente de
    código de terminal instalado en el servidor) o arrancar un proceso largo. Cuando termina, te avisa por donde se lo pediste.
  {/snippet}

  <div class="pi card-inner">
    <div class="pi-head">
      <strong>pi en el servidor</strong>
      {#if tasks.piLoading && !tasks.pi}
        <Icon name="loader" size={13} class="spin" />
      {:else if tasks.pi}
        <span class={["badge", tasks.pi.ready ? "accent" : "warn"]}>
          <Icon name={tasks.pi.ready ? "check" : "alert"} size={11} />
          {tasks.pi.ready ? "listo" : tasks.pi.installed ? "no está listo" : "no está instalado"}
        </span>
      {/if}
      <span class="grow"></span>
      <button class="btn sm icon" title="Volver a revisar" onclick={() => tasks.refreshPi()} disabled={tasks.piLoading || !app.connected}>
        <Icon name="refresh" size={13} class={tasks.piLoading ? "spin" : ""} />
      </button>
    </div>
    {#if tasks.piError}
      <p class="err small"><Icon name="alert" size={12} /> {tasks.piError}</p>
    {:else if tasks.pi}
      <dl>
        {#if tasks.pi.path}<dt>Ruta</dt><dd class="mono">{tasks.pi.path}</dd>{/if}
        {#if tasks.pi.version}<dt>Versión</dt><dd class="mono">{tasks.pi.version}</dd>{/if}
        <dt>Node</dt><dd class="mono">{tasks.pi.node ?? "no encontrado"}</dd>
      </dl>
      {#if tasks.pi.problem}<p class="warn-line small"><Icon name="alert" size={12} /> {tasks.pi.problem}</p>{/if}
    {/if}
  </div>

  {#if !form}
    <p class="faint">{app.connected ? "Cargando ajustes de la IA…" : "Conectate al worker para configurar las tareas."}</p>
  {:else}
    <div class="switches">
      <label class="switch">
        <input type="checkbox" bind:checked={form.enabled} />
        <span>El agente puede lanzar tareas en segundo plano</span>
      </label>
      <label class="switch">
        <input type="checkbox" bind:checked={form.notify} />
        <span>Avisar al terminar</span>
      </label>
    </div>

    <h3 class="sub">Modelo de pi</h3>
    <div class="grid">
      <label class="field">
        <span>Proveedor</span>
        <select class="input" bind:value={form.piProviderId}>
          <option value={null}>Configuración propia de pi</option>
          {#each providers as p (p.id)}<option value={p.id}>{p.name}</option>{/each}
        </select>
        <span class="faint small">
          {#if form.piProviderId}
            Tiene que ser OpenRouter: usa la misma clave.
          {:else}
            pi usa lo que configuraste en el servidor (<span class="mono">pi</span> → <span class="mono">/login</span>).
          {/if}
        </span>
        {#if form.piProviderId && !looksOpenRouter}
          <span class="warn-line small"><Icon name="alert" size={12} /> Este proveedor no parece ser OpenRouter.</span>
        {/if}
      </label>
      <label class="field">
        <span>Modelo</span>
        <input
          class="input mono"
          bind:value={form.piModel}
          list="pi-models"
          placeholder="anthropic/claude-sonnet-4.5"
          spellcheck="false"
          autocomplete="off"
        />
        <datalist id="pi-models">
          {#each models as m}<option value={m}></option>{/each}
        </datalist>
        <span class="faint small">
          {#if form.piProviderId && chat.modelsLoading}Cargando modelos…{:else if models.length}{models.length} modelos para elegir (escribí para buscar).{:else}Vacío = el de pi por defecto.{/if}
        </span>
      </label>
      <label class="field">
        <span>Razonamiento</span>
        <select class="input" bind:value={form.piThinking}>
          <option value={null}>Por defecto</option>
          {#each THINKING as t}<option value={t}>{t}</option>{/each}
        </select>
      </label>
    </div>

    <h3 class="sub">Límites</h3>
    <div class="grid">
      <label class="field">
        <span>Tareas a la vez</span>
        <input class="input" type="number" min="1" max="5" bind:value={form.maxRunning} />
      </label>
      <label class="field">
        <span>Tiempo por defecto (min)</span>
        <input class="input" type="number" min="1" bind:value={form.defaultTimeoutMinutes} />
      </label>
      <label class="field">
        <span>Tiempo máximo (min)</span>
        <input class="input" type="number" min="1" bind:value={form.maxTimeoutMinutes} />
      </label>
    </div>

    <p class="note">
      <Icon name="shield" size={13} />
      <span>
        pi no tiene juez propio: al lanzar la tarea la revisa el juez, y pi corre en una caja donde sólo puede escribir en la
        carpeta de la tarea, sin ver tus claves (SSH, GitHub, ceci…). Revisá el registro y los cambios.
      </span>
    </p>

    {#if problem}<p class="err small"><Icon name="alert" size={12} /> {problem}</p>{/if}

    <div class="actions">
      {#if dirty}<button class="btn" onclick={() => saved && (form = { ...saved })}>Descartar</button>{/if}
      <button class="btn primary" onclick={save} disabled={!dirty || saving || !!problem}>
        {#if saving}<Icon name="loader" size={14} class="spin" />{/if} Guardar
      </button>
    </div>
  {/if}
</SettingsSection>

<style>
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .card-inner {
    padding: 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    margin-bottom: 16px;
  }
  .pi-head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  dl {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 4px 12px;
    margin: 10px 0 0;
    font-size: 12.5px;
  }
  dt {
    color: var(--text-faint);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .switches {
    display: flex;
    flex-direction: column;
    gap: 10px;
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
  .sub {
    margin: 18px 0 8px;
    font-size: 13px;
    font-weight: 600;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(190px, 1fr));
    gap: 12px;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .note {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin: 18px 0 0;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    font-size: 12.5px;
    line-height: 1.5;
  }
  .note :global(svg) {
    flex-shrink: 0;
    margin-top: 3px;
    color: var(--warn);
  }
  .warn-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 8px 0 0;
    color: var(--warn);
  }
  .err {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 10px 0 0;
    color: var(--danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
</style>
