<script lang="ts">
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import type { CommandEvaluation, ToolSettings } from "./types";

  const LEVELS = [
    {
      name: "Preguntar siempre",
      desc: "Cada comando necesita tu aprobación.",
    },
    {
      name: "Solo lectura",
      desc: "Se aprueban solos los comandos que sólo leen: ls, cat, grep, git status, df…",
    },
    {
      name: "Cambios menores",
      desc: "Además, cambios chicos y reversibles en tus carpetas: crear archivos, git pull, instalar dependencias.",
    },
    {
      name: "Cambios significativos",
      desc: "Además, borrar o sobrescribir archivos, git push, matar procesos, reiniciar servicios del usuario.",
    },
    {
      name: "Confianza total",
      desc: "Todo se aprueba solo, salvo las reglas fijas y lo que no tenga que ver con tu pedido.",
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

  let dirty = $derived(!!form && !!saved && JSON.stringify(form) !== JSON.stringify(saved));
  let providers = $derived(chat.settings?.providers ?? []);

  async function save() {
    if (!form) return;
    saving = true;
    const s = await app.run(
      () =>
        api.aiSetTools({
          ...form!,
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

<section class="card section">
  <div class="sec-head">
    <Icon name="terminal" size={18} />
    <div>
      <h2>Comandos de la IA</h2>
      <p class="dim">
        Permite que la IA ejecute comandos en el worker. Un modelo de decisión evalúa el riesgo de cada comando y, según
        tu nivel de confianza, lo aprueba solo o te pregunta.
      </p>
    </div>
  </div>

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
          <Icon name="shield" size={12} /> Siempre se pregunta, sin importar el nivel: sudo, borrar la raíz o el HOME, formatear
          discos, <span class="mono">curl | sh</span>, tocar <span class="mono">~/.ssh</span> o las credenciales de ceci y gh,
          apagar la máquina, firewall y usuarios. Ante cualquier duda del juez o si falla, también se pregunta.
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
          <em>Probar el juez</em> para confirmar que el modelo elegido acepta preguntas de tipo <span class="mono">score</span>
          y <span class="mono">noul</span>. Sin juez, sólo se aprueban solos los comandos de lectura obvios.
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

    <div class="tester">
      <h3>Probar el juez <span class="faint small">(no ejecuta nada; usa la config guardada)</span></h3>
      <form class="test-row" onsubmit={(e) => { e.preventDefault(); evaluate(); }}>
        <input class="input mono grow" bind:value={testCommand} placeholder="rm -rf ~/github/viejo" />
        <input class="input grow" bind:value={testRequest} placeholder="Pedido del usuario (opcional)" />
        <button class="btn" disabled={!testCommand.trim() || testing}>
          {#if testing}<Icon name="loader" size={14} class="spin" />{/if} Evaluar
        </button>
      </form>
      {#if evaluation}
        <div class="result">
          <span class={["badge", evaluation.autoApprove ? "accent" : "warn"]}>
            {evaluation.autoApprove ? "se aprobaría solo" : "te preguntaría"}
          </span>
          <span class="dim">{evaluation.reason}</span>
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
    margin: 0 0 10px;
    font-size: 14px;
  }
  .sec-head p {
    margin: 2px 0 0;
    font-size: 13px;
  }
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
  .tester {
    margin-top: 18px;
    padding-top: 16px;
    border-top: 1px solid var(--border);
  }
  .test-row {
    display: flex;
    gap: 8px;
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
    grid-template-columns: 150px 1fr 44px;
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
</style>
