<script lang="ts">
  // Un escaneo abierto: encabezado con acciones, progreso si corre y pestañas.
  import { app } from "./store.svelte";
  import { security } from "./security.svelte";
  import { formatDuration, formatMs, isRunning, STATUS_LABEL } from "./securityUi";
  import Icon from "./Icon.svelte";
  import SecurityProgress from "./SecurityProgress.svelte";
  import SecurityReport from "./SecurityReport.svelte";
  import SecuritySurvey from "./SecuritySurvey.svelte";
  import SecurityAgentChecks from "./SecurityAgentChecks.svelte";
  import type { SecurityScan } from "./types";

  let { scan }: { scan: SecurityScan } = $props();

  type Tab = "report" | "survey" | "agent";
  let tab = $state<Tab>("report");
  let acting = $state(false);

  let running = $derived(isRunning(scan.status));
  let analysis = $derived(scan.analysis ?? null);
  let hasSurvey = $derived(scan.status !== "collecting" || !!scan.data.resources || scan.data.sections.length > 0);

  async function reanalyze() {
    acting = true;
    await app.run(() => security.reanalyze(scan.id));
    acting = false;
    tab = "report";
  }

  async function cancel() {
    acting = true;
    await app.run(() => security.cancel(scan.id), "Escaneo cancelado");
    acting = false;
  }
</script>

<div class="scan">
  <header class="card head">
    <div class="title">
      <h2>Escaneo del {formatMs(scan.startedAt)}</h2>
      <div class="sub faint">
        {#if running}
          <span class="badge info"><Icon name="loader" size={11} class="spin" /> {STATUS_LABEL[scan.status]}</span>
        {:else if scan.status === "failed"}
          <span class="badge danger">{STATUS_LABEL[scan.status]}</span>
        {:else if scan.status === "cancelled"}
          <span class="badge">{STATUS_LABEL[scan.status]}</span>
        {:else}
          <span class="badge accent"><Icon name="check" size={11} /> {STATUS_LABEL[scan.status]}</span>
        {/if}
        {#if scan.finishedAt}<span>duró {formatDuration(scan.finishedAt - scan.startedAt)}</span>{/if}
        {#if analysis}<span class="mono" title="Modelo del agente de seguridad">{analysis.model}</span>{/if}
      </div>
    </div>
    <div class="actions">
      {#if running}
        <button class="btn sm danger" onclick={cancel} disabled={acting || !app.connected}>
          <Icon name="square" size={12} /> Cancelar
        </button>
      {:else if scan.status !== "failed" || scan.data.sections.length}
        <button
          class="btn sm"
          onclick={reanalyze}
          disabled={acting || !!security.running || !app.connected}
          title={security.running ? "Hay otro escaneo en curso" : "Vuelve a correr sólo la fase 2 sobre este relevamiento"}
        >
          {#if acting}<Icon name="loader" size={13} class="spin" />{:else}<Icon name="sparkles" size={13} />{/if}
          {analysis ? "Reanalizar" : "Analizar con IA"}
        </button>
      {/if}
    </div>
  </header>

  {#if scan.error}
    <div class="error"><Icon name="alert" size={14} /> <span>{scan.error}</span></div>
  {/if}

  {#if running}
    <SecurityProgress {scan} />
  {/if}

  {#if hasSurvey}
    <div class="tabs" role="tablist">
      <button role="tab" aria-selected={tab === "report"} class={{ active: tab === "report" }} onclick={() => (tab = "report")}>
        <Icon name="report" size={13} /> Informe
      </button>
      <button role="tab" aria-selected={tab === "survey"} class={{ active: tab === "survey" }} onclick={() => (tab = "survey")}>
        <Icon name="list" size={13} /> Relevamiento
      </button>
      {#if analysis}
        <button role="tab" aria-selected={tab === "agent"} class={{ active: tab === "agent" }} onclick={() => (tab = "agent")}>
          <Icon name="terminal" size={13} /> Pruebas del agente
          {#if analysis.checks.length}<span class="n">{analysis.checks.length}</span>{/if}
        </button>
      {/if}
    </div>

    {#if tab === "report"}
      <SecurityReport {scan} onanalyze={reanalyze} busy={acting || !!security.running || !app.connected} />
    {:else if tab === "survey"}
      <SecuritySurvey data={scan.data} />
    {:else if analysis}
      <SecurityAgentChecks {analysis} />
    {/if}
  {/if}
</div>

<style>
  .scan {
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 12px;
    padding: 14px 16px;
  }
  .title {
    min-width: 0;
  }
  h2 {
    margin: 0 0 6px;
    font-size: 16px;
  }
  .sub {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    font-size: 12.5px;
  }
  .sub .mono {
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    gap: 6px;
  }
  .error {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .error :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    width: fit-content;
    max-width: 100%;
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
  .tabs button.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tabs button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .n {
    font-size: 11px;
    padding: 0 6px;
    border-radius: 99px;
    background: var(--bg-hover);
    color: var(--text-dim);
  }
</style>
