<script lang="ts">
  // Pestaña «Pruebas del agente»: los comandos de sólo lectura que pidió, con la decisión del juez.
  import { formatDuration, formatMs } from "./securityUi";
  import Icon from "./Icon.svelte";
  import ToolCallCard from "./ToolCallCard.svelte";
  import type { SecurityAnalysis } from "./types";

  let { analysis }: { analysis: SecurityAnalysis } = $props();

  let blocked = $derived(analysis.checks.filter((c) => c.decision && !c.decision.approved && c.decision.by !== "pending").length);
</script>

<section class="card info">
  <div class="row">
    <span class="faint">Modelo</span>
    <span class="mono val">{analysis.model}</span>
    <span class="faint">({analysis.providerId})</span>
  </div>
  <div class="row">
    <span class="faint">Empezó</span>
    <span>{formatMs(analysis.startedAt)}</span>
    {#if analysis.finishedAt}
      <span class="faint">· duró {formatDuration(analysis.finishedAt - analysis.startedAt)}</span>
    {:else}
      <span class="badge info"><Icon name="loader" size={11} class="spin" /> en curso</span>
    {/if}
  </div>
  <div class="row">
    <span class="faint">Pruebas</span>
    <span>{analysis.checks.length}</span>
    {#if blocked}<span class="badge danger">{blocked} bloqueada{blocked === 1 ? "" : "s"}</span>{/if}
  </div>
  <p class="faint note">
    Son comandos de sólo lectura que el agente decidió correr para confirmar o descartar lo que vio en el relevamiento.
    Cada uno pasa por la lista de vigilancia y el juez, igual que en el chat.
  </p>
</section>

{#if analysis.checks.length}
  <div class="checks">
    {#each analysis.checks as call (call.id)}
      <ToolCallCard {call} />
    {/each}
  </div>
{:else}
  <p class="faint empty-note">El agente no hizo pruebas extra: le alcanzó con el relevamiento.</p>
{/if}

<style>
  .info {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 14px 16px;
    font-size: 13px;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .row > .faint:first-child {
    width: 64px;
  }
  .val {
    overflow-wrap: anywhere;
  }
  .note {
    margin: 4px 0 0;
    font-size: 12px;
  }
  .checks {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .empty-note {
    margin: 0 2px;
    font-size: 13px;
  }
</style>
