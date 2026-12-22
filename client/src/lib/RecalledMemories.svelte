<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { MemoryHit } from "./types";

  let { hits }: { hits: MemoryHit[] } = $props();
</script>

<details class="recalled">
  <summary>
    <Icon name="brain" size={13} />
    Recordó {hits.length === 1 ? "1 cosa" : `${hits.length} cosas`}
  </summary>
  <ul>
    {#each hits as h (h.id)}
      <li><span class="mono faint">{h.score.toFixed(2)}</span> {h.text}</li>
    {/each}
  </ul>
</details>

<style>
  .recalled {
    margin-bottom: 8px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  summary {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    cursor: pointer;
    color: var(--text-faint);
    list-style: none;
  }
  summary:hover {
    color: var(--accent);
  }
  ul {
    margin: 6px 0 0;
    padding: 6px 12px 6px 22px;
    border-left: 2px solid var(--border-strong);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .mono {
    font-size: 11px;
    margin-right: 4px;
  }
</style>
