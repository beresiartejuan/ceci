<script lang="ts">
  // Relevamiento → grupos de datos (Sistema, Usuarios y acceso, SSH…), cada uno con sus controles.
  import { CHECK_LABEL } from "./securityUi";
  import Icon from "./Icon.svelte";
  import type { CheckStatus, ScanSection } from "./types";

  let { sections }: { sections: ScanSection[] } = $props();

  const ICON: Record<CheckStatus, string> = { ok: "check", warn: "alert", bad: "x", info: "minus" };
  const worst = (s: ScanSection) =>
    s.checks.some((c) => c.status === "bad") ? "bad" : s.checks.some((c) => c.status === "warn") ? "warn" : null;
</script>

<div class="grid">
  {#each sections as s (s.key)}
    {const w = $derived(worst(s))}
    <section class="card sec">
      <h3>
        {s.title}
        {#if w === "bad"}<span class="badge danger">{s.checks.filter((c) => c.status === "bad").length} mal</span>{/if}
        {#if s.checks.some((c) => c.status === "warn")}
          <span class="badge warn">{s.checks.filter((c) => c.status === "warn").length} a revisar</span>
        {/if}
      </h3>
      <ul>
        {#each s.checks as c, i (i)}
          <li class={c.status} title={CHECK_LABEL[c.status]}>
            <span class="st"><Icon name={ICON[c.status]} size={12} /></span>
            <span class="label">{c.label}</span>
            <span class="value">{c.value}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/each}
</div>

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(320px, 1fr));
    gap: 12px;
    align-items: start;
  }
  .sec {
    padding: 14px 16px;
    min-width: 0;
  }
  h3 {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    margin: 0 0 10px;
    font-size: 14px;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  li {
    display: grid;
    grid-template-columns: 18px minmax(0, 0.9fr) minmax(0, 1.1fr);
    gap: 8px;
    padding: 5px 0;
    border-top: 1px solid var(--border);
    font-size: 12.5px;
  }
  li:first-child {
    border-top: none;
  }
  .st {
    display: inline-flex;
    padding-top: 2px;
    color: var(--text-faint);
  }
  .label {
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }
  .value {
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .ok .st {
    color: var(--accent);
  }
  .warn .st,
  .warn .value {
    color: var(--warn);
  }
  .bad .st,
  .bad .value {
    color: var(--danger);
  }
</style>
