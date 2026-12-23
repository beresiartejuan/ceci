<script lang="ts">
  // Cómo se decidió lanzar algo (lista de vigilancia / juez), en el mismo
  // formato que las tarjetas de comandos del chat.
  import Icon from "./Icon.svelte";
  import type { ToolDecision } from "./types";

  let { decision: d }: { decision: ToolDecision } = $props();

  const RISK = ["solo lectura", "cambios menores", "cambios significativos", "peligroso"];
  const APPROVED_BY: Partial<Record<string, string>> = {
    screen: "sin riesgos detectados",
    judge: "aprobado por el juez",
    auto: "aprobado solo",
    user: "aprobado por vos",
  };
  const DENIED_BY: Partial<Record<string, string>> = {
    judge: "bloqueado por el juez",
    blocked: "bloqueado",
    user: "rechazado por vos",
    timeout: "nadie lo aprobó a tiempo",
    cancelled: "cancelado",
    invalid: "inválido",
  };

  let label = $derived(
    d.by === "pending"
      ? "evaluando…"
      : d.approved
        ? (APPROVED_BY[d.by] ?? "aprobado")
        : (DENIED_BY[d.by] ?? "no se lanzó"),
  );
  let flags = $derived(d.flags ?? []);
</script>

<div class="decision">
  <div class="line">
    <span class={["badge", d.by === "pending" ? "" : d.approved ? "accent" : "danger"]}>
      <Icon name="shield" size={11} /> {label}
    </span>
    {#if d.risk}
      <span
        class="faint"
        title={`Probabilidades: ${d.risk.probabilities.map((p, i) => `${RISK[i]} ${(p * 100).toFixed(0)}%`).join(", ")}`}
      >
        riesgo: <strong class={`risk risk-${d.risk.level}`}>{RISK[d.risk.level]}</strong>
        {#if d.risk.onTask != null}· relevancia {(d.risk.onTask * 100).toFixed(0)}%{/if}
      </span>
    {/if}
  </div>
  {#if flags.length}
    <div class="flags" title="Por qué lo marcó la lista de vigilancia">
      {#each flags as f}<span class="badge warn flag">{f}</span>{/each}
    </div>
  {/if}
  {#if d.reason}<p class="reason dim">{d.reason}</p>{/if}
  {#if d.rule && !d.reason.includes(d.rule)}
    <p class="reason faint">Regla absoluta: <span class="mono">{d.rule}</span></p>
  {/if}
</div>

<style>
  .decision {
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12.5px;
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .flags {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
  }
  .flag {
    height: 18px;
    font-size: 11px;
    padding: 0 6px;
  }
  .reason {
    margin: 0;
    line-height: 1.5;
    overflow-wrap: anywhere;
  }
  .risk-0,
  .risk-1 {
    color: var(--accent);
  }
  .risk-2 {
    color: var(--warn);
  }
  .risk-3 {
    color: var(--danger);
  }
</style>
