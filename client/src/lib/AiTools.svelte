<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage, formatGb } from "./format";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { CommandEvaluation, ToolSettings } from "./types";

  const LEVELS = [
    {
      name: "Bloquear",
      desc: "Todo lo que marque la lista de vigilancia se bloquea, sin consultar al juez. Lo demás corre directo.",
    },
    {
      name: "Solo lectura",
      desc: "De lo marcado, el juez sólo deja pasar lo que únicamente lee: listar, mirar archivos, ver estados…",
    },
    {
      name: "Cambios menores",
      desc: "El juez deja pasar también cambios chicos y reversibles: crear o editar archivos en tus carpetas, git pull, instalar dependencias.",
    },
    {
      name: "Cambios grandes",
      desc: "El juez deja pasar también cambios significativos: borrar o sobrescribir archivos, git push, matar procesos, reiniciar servicios del usuario.",
    },
    {
      name: "Todo lo pedido",
      desc: "El juez deja pasar cualquier cosa que tenga que ver con tu pedido, salvo las reglas absolutas.",
    },
  ];
  const RISK = ["solo lectura", "cambios menores", "cambios significativos", "peligroso"];

  let form = $state<ToolSettings | null>(null);
  let saving = $state(false);
  let testCommand = $state("");
  let testRequest = $state("");
  let testing = $state(false);
  let evaluation = $state<CommandEvaluation | null>(null);
  let decisionModels = $state<string[]>([]);
  let modelsLoading = $state(false);
  let modelsError = $state<string | null>(null);
  let modelsFor = "";

  // Al elegir proveedor, traer sus modelos de decisión (Decisions API).
  $effect(() => {
    const id = form?.decisionProviderId ?? "";
    if (id !== modelsFor) {
      modelsFor = id;
      loadDecisionModels(id);
    }
  });

  async function loadDecisionModels(id: string) {
    decisionModels = [];
    modelsError = null;
    if (!id) return;
    modelsLoading = true;
    try {
      decisionModels = await api.aiDecisionModels(id);
      if (!decisionModels.length) modelsError = "este proveedor no lista modelos de decisión";
    } catch (e) {
      modelsError = errorMessage(e);
    } finally {
      modelsLoading = false;
    }
  }

  // Copia editable de la config cuando llega (o cambia) desde el worker.
  let saved = $derived(chat.settings?.tools ?? null);
  $effect(() => {
    if (saved && !form) form = { ...saved };
  });

  // El aislamiento, la búsqueda web y las tareas se guardan aparte (en sus secciones): no cuentan acá.
  const own = ({ sandbox: _s, web: _w, tasks: _t, ...rest }: ToolSettings) => rest;
  let dirty = $derived(!!form && !!saved && JSON.stringify(own(form)) !== JSON.stringify(own(saved)));
  let sandbox = $derived(saved?.sandbox);
  let providers = $derived(chat.settings?.providers ?? []);

  async function save() {
    if (!form) return;
    saving = true;
    const s = await app.run(
      () =>
        api.aiSetTools({
          ...form!,
          sandbox: saved!.sandbox,
          web: saved!.web,
          tasks: saved!.tasks,
          decisionProviderId: form!.decisionProviderId || null,
          decisionModel: form!.decisionModel?.trim() || null,
          defaultCwd: form!.defaultCwd?.trim() || null,
          timeoutSecs: Number(form!.timeoutSecs),
        }),
      "Ajustes de comandos guardados",
    );
    saving = false;
    if (s) {
      chat.settings = s;
      form = { ...s.tools };
    }
  }

  let verdict = $derived.by((): { text: string; kind: string } => {
    const e = evaluation;
    if (!e) return { text: "", kind: "" };
    if (e.by === "screen") return { text: "correría directo", kind: "accent" };
    if (e.by === "judge") return e.approved
      ? { text: "el juez lo aprobaría", kind: "accent" }
      : { text: "el juez lo bloquearía", kind: "danger" };
    if (e.by === "blocked") return { text: "bloqueado", kind: "danger" };
    return e.approved ? { text: "correría", kind: "accent" } : { text: "no correría", kind: "danger" };
  });

  async function evaluate() {
    testing = true;
    evaluation = null;
    try {
      evaluation = await api.aiEvaluateCommand(testCommand, testRequest.trim() || null);
    } catch (e) {
      app.toast("error", errorMessage(e));
    } finally {
      testing = false;
    }
  }
</script>

<SettingsSection icon="terminal" title="Comandos de la IA">
  {#snippet description()}
    Permite que la IA ejecute comandos en el worker. Cada comando se revisa contra una lista de vigilancia (programas
    peligrosos y rutas sensibles): si no toca nada de la lista, corre directo; si la toca, un modelo juez decide solo si
    corre o se bloquea, según tu nivel de confianza. Nunca te pregunta.
  {/snippet}

  {#if !form}
    <p class="faint">Conectate al worker para configurar los comandos.</p>
  {:else}
    <label class="switch">
      <input type="checkbox" bind:checked={form.enabled} />
      <span>La IA puede ejecutar comandos en el worker</span>
    </label>

    <div class={["body", { off: !form.enabled }]}>
      <div class="trust">
        <div class="trust-head">
          <span>Nivel de confianza</span>
          <strong>{form.trustLevel} · {LEVELS[form.trustLevel].name}</strong>
        </div>
        <input type="range" min="0" max="4" step="1" bind:value={form.trustLevel} class={`lvl-${form.trustLevel}`} />
        <div class="ticks">
          {#each LEVELS as l, i}
            <button class={{ on: form.trustLevel === i }} onclick={() => (form!.trustLevel = i)}>{l.name}</button>
          {/each}
        </div>
        <p class="dim small">{LEVELS[form.trustLevel].desc}</p>
        <p class="faint small rules">
          <Icon name="shield" size={12} /> En todos los niveles, el juez bloquea lo que no tenga que ver con tu pedido, y
          algunas cosas catastróficas se bloquean siempre, sin consultarlo (por ejemplo borrar la raíz o el HOME, formatear
          discos o <span class="mono">curl | sh</span>). Si no hay juez configurado o falla, lo marcado se bloquea.
        </p>
      </div>

      <div class="grid">
        <label>
          <span>Proveedor del modelo de decisión</span>
          <select class="input" bind:value={form.decisionProviderId}>
            <option value={null}>Ninguno</option>
            {#each providers as p}<option value={p.id}>{p.name}</option>{/each}
          </select>
        </label>
        <label>
          <span>
            Modelo juez
            {#if decisionModels.length}<span class="faint">({decisionModels.length} de decisión)</span>{/if}
          </span>
          <div class="model-row">
            {#if decisionModels.length}
              <select class="input mono" bind:value={form.decisionModel} disabled={!form.decisionProviderId}>
                <option value={null}>Elegí un modelo…</option>
                {#if form.decisionModel && !decisionModels.includes(form.decisionModel)}
                  <option value={form.decisionModel}>{form.decisionModel} (no listado)</option>
                {/if}
                {#each decisionModels as m}<option value={m}>{m}</option>{/each}
              </select>
            {:else}
              <input
                class="input mono"
                bind:value={form.decisionModel}
                placeholder="liquid/d1.3"
                disabled={!form.decisionProviderId}
              />
            {/if}
            <button
              class="btn icon"
              title={modelsError ?? "Recargar modelos de decisión"}
              onclick={() => loadDecisionModels(form?.decisionProviderId ?? "")}
              disabled={!form.decisionProviderId}
            >
              <Icon name={modelsError ? "alert" : "refresh"} size={14} class={modelsLoading ? "spin" : ""} />
            </button>
          </div>
        </label>
        <p class="faint small wide">
          El juez siempre es un <strong>modelo de decisión</strong>: se consulta por la Decisions API
          (<span class="mono">{"{baseUrl}"}/decisions</span>) y no genera texto, devuelve probabilidades calibradas del
          nivel de riesgo y de si el comando tiene que ver con tu pedido. La lista sale de
          <span class="mono">/models?output_modalities=decisions</span> (por ejemplo <span class="mono">liquid/d1.3</span>,
          <span class="mono">liquid/d1.3-ultra</span>, <span class="mono">typesafe/jev-1.16</span>). Usá
          <em>Probar un comando</em> para confirmar que el modelo elegido acepta preguntas de tipo <span class="mono">score</span>
          y <span class="mono">noul</span>. Sin juez, todo lo que marque la lista de vigilancia se bloquea.
        </p>
        <label>
          <span>Carpeta de trabajo por defecto</span>
          <input class="input mono" bind:value={form.defaultCwd} placeholder="~ (HOME del worker)" />
        </label>
        <label>
          <span>Tiempo máximo por comando (segundos)</span>
          <input class="input" type="number" min="5" max="600" bind:value={form.timeoutSecs} />
        </label>
      </div>
    </div>

    <div class="actions">
      {#if dirty}<button class="btn" onclick={() => (form = saved ? { ...saved } : form)}>Descartar</button>{/if}
      <button class="btn primary" onclick={save} disabled={!dirty || saving}>Guardar</button>
    </div>
  {/if}
</SettingsSection>

<button class="card sandbox-link" onclick={() => (app.settingsTab = "sandbox")}>
  <Icon name="shield" size={16} />
  <span class="grow">
    <strong>Aislamiento y límites</strong>
    <span class="faint small">
      {#if sandbox}
        {sandbox.isolate ? "Cada comando corre aislado con bubblewrap" : "Sin aislar"}
        · {sandbox.limits ? `hasta ${formatGb(sandbox.memoryMaxMb)} y ${sandbox.cpuPercent} % de CPU` : "sin límites de recursos"}
      {:else}
        Dónde puede escribir cada comando y cuánta memoria y CPU puede usar
      {/if}
    </span>
  </span>
  <Icon name="chevron" size={16} />
</button>

{#if form}
  <SettingsSection icon="search" title="Probar un comando">
    {#snippet description()}
      No ejecuta nada: muestra qué haría la IA con ese comando según la config guardada.
    {/snippet}
    <div class="tester">
      <form class="test-row" onsubmit={(e) => { e.preventDefault(); evaluate(); }}>
        <input class="input mono grow" bind:value={testCommand} placeholder="rm -rf ~/github/viejo" />
        <input class="input grow" bind:value={testRequest} placeholder="Pedido del usuario (opcional)" />
        <button class="btn" disabled={!testCommand.trim() || testing}>
          {#if testing}<Icon name="loader" size={14} class="spin" />{/if} Evaluar
        </button>
      </form>
      {#if evaluation}
        <div class="result">
          <span class={["badge", verdict.kind]}>{verdict.text}</span>
          {#if evaluation.flags.length}
            <div class="flags">
              <span class="faint small">Marcado por:</span>
              {#each evaluation.flags as f}<span class="badge warn flag">{f}</span>{/each}
            </div>
          {/if}
          <span class="dim">{evaluation.reason}</span>
          {#if evaluation.rule}<p class="faint small">Regla absoluta: <span class="mono">{evaluation.rule}</span></p>{/if}
          {#if evaluation.risk}
            <div class="bars">
              {#each evaluation.risk.probabilities as p, i}
                <div class="bar">
                  <span class="faint">{RISK[i]}</span>
                  <div class="progress"><div class={`fill-${i}`} style="width: {p * 100}%"></div></div>
                  <span class="mono">{(p * 100).toFixed(0)}%</span>
                </div>
              {/each}
            </div>
            <p class="faint small">
              Relevancia para el pedido:
              {evaluation.risk.onTask != null ? `${(evaluation.risk.onTask * 100).toFixed(0)}%` : "—"} ·
              {evaluation.risk.model} · {evaluation.risk.latencyMs} ms
            </p>
          {/if}
          {#if evaluation.error}<p class="err small">{evaluation.error}</p>{/if}
        </div>
      {/if}
    </div>
  </SettingsSection>
{/if}

<style>
  .small {
    font-size: 12px;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-weight: 500;
    margin-bottom: 16px;
  }
  .switch input {
    accent-color: var(--accent);
    width: 16px;
    height: 16px;
  }
  .body.off {
    opacity: 0.55;
  }
  .trust {
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    margin-bottom: 16px;
  }
  .trust-head {
    display: flex;
    justify-content: space-between;
    font-size: 13px;
    color: var(--text-dim);
  }
  .trust-head strong {
    color: var(--text);
  }
  input[type="range"] {
    width: 100%;
    margin: 12px 0 4px;
    accent-color: var(--accent);
  }
  input.lvl-3 {
    accent-color: var(--warn);
  }
  input.lvl-4 {
    accent-color: var(--danger);
  }
  .ticks {
    display: grid;
    grid-template-columns: repeat(5, 1fr);
    gap: 4px;
  }
  .ticks button {
    all: unset;
    font-size: 11px;
    text-align: center;
    color: var(--text-faint);
    cursor: pointer;
  }
  .ticks button.on {
    color: var(--accent);
    font-weight: 600;
  }
  .trust p {
    margin: 10px 0 0;
  }
  .rules {
    display: block;
    line-height: 1.5;
  }
  .rules :global(svg) {
    vertical-align: -2px;
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 12px;
  }
  .grid label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .model-row {
    display: flex;
    gap: 6px;
  }
  .model-row :global(select),
  .model-row :global(input) {
    flex: 1;
    min-width: 0;
  }
  .grid .wide {
    grid-column: 1 / -1;
    margin: -4px 0 4px;
    line-height: 1.5;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 14px;
  }
  .sandbox-link {
    all: unset;
    box-sizing: border-box;
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 14px 20px;
    background: var(--bg-elev);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    cursor: pointer;
    transition: border-color 0.12s, background 0.12s;
  }
  .sandbox-link:hover {
    background: var(--bg-hover);
    border-color: var(--border-strong);
  }
  .sandbox-link:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .sandbox-link > :global(svg:first-child) {
    color: var(--accent);
    flex-shrink: 0;
  }
  .sandbox-link > :global(svg:last-child) {
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .sandbox-link .grow {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .test-row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .test-row .grow {
    flex-basis: 200px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .result {
    margin-top: 12px;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
    font-size: 13px;
  }
  .bars {
    width: 100%;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .bar {
    display: grid;
    grid-template-columns: minmax(90px, 150px) 1fr 44px;
    align-items: center;
    gap: 10px;
    font-size: 12px;
  }
  .bar .mono {
    text-align: right;
  }
  .fill-2 {
    background: var(--warn) !important;
  }
  .fill-3 {
    background: var(--danger) !important;
  }
  .result p {
    margin: 0;
  }
  .err {
    color: var(--danger);
  }
  .flags {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
  }
  .flag {
    height: 18px;
    font-size: 11px;
    padding: 0 6px;
  }
</style>
