<script lang="ts">
  // Hallazgos por gravedad ([info, low, medium, high, critical]) como puntos con número.
  import { SEVERITIES, SEVERITY_LABEL, sevStyle } from "./securityUi";

  let { counts }: { counts: number[] } = $props();

  let items = $derived(
    SEVERITIES.map((s, i) => ({ s, n: counts[i] ?? 0 }))
      .filter((x) => x.n > 0)
      .reverse(),
  );
  let total = $derived(items.reduce((a, x) => a + x.n, 0));
</script>

{#if total}
  <span class="counts" title={items.map((x) => `${x.n} ${SEVERITY_LABEL[x.s]}`).join(" · ")}>
    {#each items as x (x.s)}
      <span class="c" style={sevStyle(x.s)}><span class="dot"></span>{x.n}</span>
    {/each}
  </span>
{:else}
  <span class="faint none">sin hallazgos</span>
{/if}

<style>
  .counts {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .c {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--c);
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--c);
  }
  .none {
    font-size: 12px;
  }
</style>
