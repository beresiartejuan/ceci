<script lang="ts">
  // Gráfico de área mínimo en SVG (sin dependencias): valores en el tiempo, de 0 a `max`.
  let {
    values,
    max,
    height = 56,
    label,
  }: { values: number[]; max: number; height?: number; label: string } = $props();

  const W = 300;

  let points = $derived.by(() => {
    const top = max > 0 ? max : Math.max(1, ...values);
    const n = values.length;
    return values.map((v, i) => {
      const x = n > 1 ? (i / (n - 1)) * W : W / 2;
      const y = height - Math.min(1, Math.max(0, v / top)) * (height - 2) - 1;
      return [x, y] as const;
    });
  });
  let line = $derived(points.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join(" "));
  let area = $derived(points.length ? `${line} L${points.at(-1)![0].toFixed(1)},${height} L${points[0][0].toFixed(1)},${height} Z` : "");
</script>

<svg viewBox="0 0 {W} {height}" preserveAspectRatio="none" style:height="{height}px" role="img" aria-label={label}>
  <line x1="0" x2={W} y1={height / 2} y2={height / 2} class="grid" />
  {#if points.length > 1}
    <path d={area} class="area" />
    <path d={line} class="line" />
  {:else if points.length === 1}
    <circle cx={points[0][0]} cy={points[0][1]} r="2" class="pt" />
  {/if}
</svg>

<style>
  svg {
    display: block;
    width: 100%;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
  }
  .grid {
    stroke: var(--border);
    stroke-dasharray: 3 3;
    vector-effect: non-scaling-stroke;
  }
  .area {
    fill: var(--accent-soft);
  }
  .line {
    fill: none;
    stroke: var(--accent);
    stroke-width: 1.5;
    stroke-linejoin: round;
    vector-effect: non-scaling-stroke;
  }
  .pt {
    fill: var(--accent);
  }
</style>
