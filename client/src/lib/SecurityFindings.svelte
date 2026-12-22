<script lang="ts">
  // Hallazgos agrupados por gravedad (más graves primero), como tarjetas desplegables.
  import { CATEGORY_LABEL, SEVERITIES, SEVERITY_LABEL, sevStyle, sortFindings } from "./securityUi";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import SeverityBadge from "./SeverityBadge.svelte";
  import type { SecurityFinding } from "./types";

  let { findings, empty = "No hay hallazgos." }: { findings: SecurityFinding[]; empty?: string } = $props();

  let groups = $derived.by(() => {
    const sorted = sortFindings(findings);
    return [...SEVERITIES]
      .reverse()
      .map((sev) => ({ sev, items: sorted.filter((f) => f.severity === sev) }))
      .filter((g) => g.items.length);
  });

  const PLURAL: Record<string, string> = {
    info: "Informativos",
    low: "Bajos",
    medium: "Medios",
    high: "Altos",
    critical: "Críticos",
  };
</script>

{#if !findings.length}
  <p class="faint none"><Icon name="check" size={13} /> {empty}</p>
{:else}
  <div class="groups">
    {#each groups as g (g.sev)}
      <div class="group">
        <h4 style={sevStyle(g.sev)}><span class="dot"></span>{PLURAL[g.sev]} <span class="faint">({g.items.length})</span></h4>
        {#each g.items as f, i (`${f.id}-${i}`)}
          <details class="finding" style={sevStyle(f.severity)} open={f.severity === "critical" || f.severity === "high"}>
            <summary>
              <Icon name="chevron" size={13} class="chev" />
              <span class="f-title">{f.title}</span>
              <span class="f-meta">
                <span class="cat faint">{CATEGORY_LABEL[f.category] ?? f.category}</span>
                <SeverityBadge severity={f.severity} />
              </span>
            </summary>
            <div class="body">
              <div class="detail"><Markdown source={f.detail} /></div>
              {#if f.evidence}
                <div class="block">
                  <span class="lbl faint">Evidencia</span>
                  <pre class="evidence">{f.evidence}</pre>
                </div>
              {/if}
              {#if f.recommendation}
                <div class="block reco">
                  <span class="lbl faint"><Icon name="sparkles" size={11} /> Qué hacer</span>
                  <Markdown source={f.recommendation} />
                </div>
              {/if}
              <span class="fid faint mono" title="Clave estable del hallazgo">{f.id} · {SEVERITY_LABEL[f.severity]}</span>
            </div>
          </details>
        {/each}
      </div>
    {/each}
  </div>
{/if}

<style>
  .none {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    font-size: 13px;
  }
  .groups {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 7px;
    margin: 0 0 2px;
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--c);
  }
  h4 .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--c);
  }
  .finding {
    border: 1px solid var(--border);
    border-left: 3px solid var(--c);
    border-radius: var(--radius-sm);
    background: var(--bg);
    min-width: 0;
  }
  summary {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 10px;
    padding: 9px 12px;
    cursor: pointer;
    list-style: none;
  }
  summary::-webkit-details-marker {
    display: none;
  }
  summary:hover {
    background: var(--bg-hover);
  }
  summary :global(.chev) {
    color: var(--text-faint);
    transition: transform 0.12s;
    flex-shrink: 0;
  }
  details[open] summary :global(.chev) {
    transform: rotate(90deg);
  }
  .f-title {
    flex: 1 1 240px;
    min-width: 0;
    font-weight: 500;
    overflow-wrap: anywhere;
  }
  .f-meta {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-left: auto;
  }
  .cat {
    font-size: 12px;
  }
  .body {
    display: flex;
    flex-direction: column;
    gap: 10px;
    padding: 4px 14px 12px 33px;
    font-size: 13.5px;
    min-width: 0;
  }
  .detail {
    color: var(--text-dim);
  }
  .block {
    display: flex;
    flex-direction: column;
    gap: 4px;
    min-width: 0;
  }
  .lbl {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: 11.5px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  .evidence {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 260px;
    overflow-y: auto;
  }
  .reco {
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
  }
  .reco .lbl {
    color: var(--accent);
  }
  .fid {
    font-size: 11px;
    overflow-wrap: anywhere;
  }
</style>
