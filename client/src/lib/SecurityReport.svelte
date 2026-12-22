<script lang="ts">
  // Pestaña «Informe»: el del agente si lo hay; si no, los hallazgos por reglas.
  import { isRunning, sevStyle } from "./securityUi";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import SecurityFindings from "./SecurityFindings.svelte";
  import SeverityBadge from "./SeverityBadge.svelte";
  import type { SecurityScan } from "./types";

  let { scan, onanalyze, busy }: { scan: SecurityScan; onanalyze: () => void; busy: boolean } = $props();

  let analysis = $derived(scan.analysis ?? null);
  let report = $derived(analysis?.report ?? null);
  let running = $derived(isRunning(scan.status));
</script>

{#if analysis?.error}
  <div class="error card">
    <Icon name="alert" size={16} />
    <div>
      <strong>El análisis no pudo terminar</strong>
      <p>{analysis.error}</p>
    </div>
    {#if !running}
      <button class="btn sm" onclick={onanalyze} disabled={busy}><Icon name="refresh" size={13} /> Reintentar</button>
    {/if}
  </div>
{/if}

{#if report}
  <section class="card risk" style={sevStyle(report.risk)}>
    <div class="risk-head">
      <span class="faint lbl">Riesgo general</span>
      <SeverityBadge severity={report.risk} big />
    </div>
    <div class="summary"><Markdown source={report.summary} /></div>
  </section>

  {#if report.actions.length}
    <section class="card block">
      <h3><Icon name="list" size={15} /> Próximos pasos</h3>
      <ol class="actions">
        {#each report.actions as a, i (i)}
          <li><Markdown source={a} /></li>
        {/each}
      </ol>
    </section>
  {/if}

  <section class="card block">
    <h3><Icon name="shield" size={15} /> Hallazgos del agente</h3>
    <SecurityFindings findings={report.findings} empty="El agente no encontró problemas." />
  </section>
{:else}
  {#if !analysis?.error}
    <div class="hint card">
      <Icon name="sparkles" size={16} />
      <div>
        {#if scan.status === "collecting"}
          <strong>El informe aparece cuando termine el escaneo</strong>
          <p class="dim">Por ahora, los hallazgos por reglas que ya salieron (si hay).</p>
        {:else if scan.status === "analyzing"}
          <strong>El agente de seguridad está escribiendo el informe</strong>
          <p class="dim">Mientras tanto, estos son los hallazgos por reglas del relevamiento.</p>
        {:else}
          <strong>Este escaneo no tiene análisis de IA</strong>
          <p class="dim">
            Abajo están los hallazgos por reglas fijas. El agente de seguridad puede interpretarlos, hacer sus propias
            pruebas y priorizar qué hacer.
          </p>
        {/if}
      </div>
      {#if !running}
        <button class="btn sm primary" onclick={onanalyze} disabled={busy}><Icon name="sparkles" size={13} /> Analizar con IA</button>
      {/if}
    </div>
  {/if}

  <section class="card block">
    <h3><Icon name="list" size={15} /> Hallazgos por reglas</h3>
    <SecurityFindings findings={scan.data.findings} empty="Las reglas fijas no encontraron nada." />
  </section>
{/if}

{#if report && scan.data.findings.length}
  {const serious = $derived(scan.data.findings.filter((f) => f.severity === "high" || f.severity === "critical").length)}
  <p class="faint foot">
    Las reglas fijas del relevamiento marcaron {scan.data.findings.length} hallazgo{scan.data.findings.length === 1 ? "" : "s"}{serious
      ? ` (${serious} alto${serious === 1 ? "" : "s"} o crítico${serious === 1 ? "" : "s"})`
      : ""}: están en la pestaña Relevamiento.
  </p>
{/if}

<style>
  .card {
    padding: 16px 18px;
    min-width: 0;
  }
  .risk {
    border-left: 3px solid var(--c);
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .risk-head {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .lbl {
    font-size: 12px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .summary {
    font-size: 14px;
  }
  .block {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  h3 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0;
    font-size: 15px;
  }
  h3 :global(svg) {
    color: var(--accent);
  }
  .actions {
    margin: 0;
    padding-left: 22px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .actions li::marker {
    color: var(--accent);
    font-weight: 700;
  }
  .hint,
  .error {
    display: flex;
    align-items: flex-start;
    flex-wrap: wrap;
    gap: 12px;
  }
  .hint > div,
  .error > div {
    flex: 1 1 260px;
    min-width: 0;
  }
  .hint > :global(svg) {
    color: var(--accent);
    margin-top: 2px;
  }
  .hint p,
  .error p {
    margin: 4px 0 0;
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .error {
    border-color: var(--danger);
    background: var(--danger-soft);
    color: var(--danger);
  }
  .error > :global(svg) {
    margin-top: 2px;
  }
  .foot {
    margin: 0 2px;
    font-size: 12px;
  }
</style>
