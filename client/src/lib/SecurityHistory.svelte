<script lang="ts">
  // Escaneos anteriores: abrir, borrar (con confirmación en la app).
  import { app } from "./store.svelte";
  import { security } from "./security.svelte";
  import { formatMs, isRunning, STATUS_LABEL } from "./securityUi";
  import { timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import SeverityBadge from "./SeverityBadge.svelte";
  import SeverityCounts from "./SeverityCounts.svelte";
  import type { SecurityScanSummary } from "./types";

  let confirmDelete = $state<string | null>(null);
  let pending = $state<string | null>(null);

  async function remove(s: SecurityScanSummary) {
    confirmDelete = null;
    pending = s.id;
    await app.run(() => security.remove(s.id), "Escaneo borrado");
    pending = null;
  }
</script>

<section class="history card">
  <h2 class="faint">Historial</h2>
  <ul>
    {#each security.list as s (s.id)}
      {const running = $derived(isRunning(s.status))}
      <li class={{ active: security.selectedId === s.id }}>
        <button class="open" onclick={() => security.select(s.id)}>
          <span class="when">
            <strong>{formatMs(s.startedAt)}</strong>
            <span class="faint small">{timeAgo(new Date(s.startedAt).toISOString())}</span>
          </span>
          <span class="meta">
            {#if running}
              <span class="badge info"><Icon name="loader" size={11} class="spin" /> {STATUS_LABEL[s.status]}</span>
            {:else if s.status === "failed"}
              <span class="badge danger">{STATUS_LABEL[s.status]}</span>
            {:else if s.status === "cancelled"}
              <span class="badge">{STATUS_LABEL[s.status]}</span>
            {/if}
            {#if s.risk}<SeverityBadge severity={s.risk} prefix="riesgo " />{/if}
          </span>
          {#if !running}<SeverityCounts counts={s.counts} />{/if}
        </button>
        <div class="actions">
          {#if confirmDelete === s.id}
            <button class="btn sm solid-danger" onclick={() => remove(s)}>Borrar</button>
            <button class="btn sm icon" title="Cancelar" onclick={() => (confirmDelete = null)}>
              <Icon name="x" size={13} />
            </button>
          {:else}
            <button
              class="btn ghost sm icon danger"
              title={running ? "No se puede borrar mientras corre" : "Borrar"}
              onclick={() => (confirmDelete = s.id)}
              disabled={running || pending === s.id}
            >
              <Icon name="trash" size={13} />
            </button>
          {/if}
        </div>
      </li>
    {/each}
  </ul>
</section>

<style>
  .history {
    padding: 10px 8px;
    min-width: 0;
  }
  h2 {
    margin: 2px 8px 8px;
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
    max-height: calc(100vh - 260px);
    overflow-y: auto;
  }
  li {
    position: relative;
    display: flex;
    align-items: flex-start;
    border-radius: var(--radius-sm);
  }
  li:hover {
    background: var(--bg-hover);
  }
  li.active {
    background: var(--accent-soft);
  }
  li.active strong {
    color: var(--accent);
  }
  .open {
    all: unset;
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 5px;
    padding: 8px 4px 8px 10px;
    cursor: pointer;
  }
  .open:focus-visible {
    outline: 2px solid var(--accent);
    border-radius: var(--radius-sm);
  }
  .when {
    display: flex;
    flex-direction: column;
    gap: 1px;
  }
  .when strong {
    font-size: 13px;
    font-weight: 600;
  }
  .small {
    font-size: 11.5px;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .meta:empty {
    display: none;
  }
  .actions {
    display: flex;
    gap: 4px;
    padding: 6px 6px 0 0;
    flex-shrink: 0;
  }
  .actions .ghost {
    opacity: 0;
  }
  li:hover .actions .ghost,
  li.active .actions .ghost,
  .actions .ghost:focus-visible {
    opacity: 1;
  }
  @media (max-width: 1050px) {
    ul {
      max-height: 240px;
    }
  }
</style>
