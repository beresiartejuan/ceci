<script lang="ts">
  // Tarjeta de una sección de Ajustes: ícono, título, descripción opcional y contenido.
  import type { Snippet } from "svelte";
  import Icon from "./Icon.svelte";

  let {
    icon,
    title,
    description,
    children,
  }: { icon: string; title: string; description?: Snippet; children: Snippet } = $props();
</script>

<section class="card section">
  <header class="sec-head">
    <Icon name={icon} size={18} />
    <div>
      <h2>{title}</h2>
      {#if description}<p class="dim">{@render description()}</p>{/if}
    </div>
  </header>
  {@render children()}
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
    flex-shrink: 0;
  }
  h2 {
    margin: 0;
    font-size: 15px;
  }
  p {
    margin: 2px 0 0;
    font-size: 13px;
    line-height: 1.5;
  }
</style>
