<script lang="ts">
  // Relevamiento → Recursos: CPU y RAM durante el escaneo, carga, discos y temperaturas.
  import { formatDuration, formatMb, nf } from "./securityUi";
  import SettingsSection from "./SettingsSection.svelte";
  import Sparkline from "./Sparkline.svelte";
  import type { ResourceReport } from "./types";

  let { r }: { r: ResourceReport } = $props();

  let cpu = $derived(r.samples.map((s) => s.cpuPercent));
  let mem = $derived(r.samples.map((s) => s.memUsedMb));
  let span = $derived(r.samples.length > 1 ? r.samples.at(-1)!.at - r.samples[0].at : 0);
  let swapMax = $derived(Math.max(0, ...r.samples.map((s) => s.swapUsedMb)));
  let disks = $derived([...r.disks].sort((a, b) => use(b) - use(a)));

  function use(d: { sizeMb: number; usedMb: number }) {
    return d.sizeMb ? d.usedMb / d.sizeMb : 0;
  }
  const level = (frac: number) => (frac >= 0.9 ? "bad" : frac >= 0.8 ? "warn" : "");
  const tempLevel = (c: number) => (c >= 90 ? "bad" : c >= 75 ? "warn" : "");
</script>

<SettingsSection icon="activity" title="Recursos">
  {#snippet description()}
    {r.cpus} núcleos · {formatMb(r.memoryTotalMb)} de RAM{r.swapTotalMb ? ` · ${formatMb(r.swapTotalMb)} de swap` : ""} ·
    encendida hace {formatDuration(r.uptimeSecs * 1000)}
    {#if span}· {r.samples.length} mediciones en {formatDuration(span)}{/if}
  {/snippet}

  <div class="charts">
    <div class="chart">
      <div class="chart-head">
        <strong>CPU</strong>
        <span class="faint">prom. {nf(r.cpuAvg)} % · máx. {nf(r.cpuMax)} %</span>
      </div>
      <Sparkline values={cpu} max={100} label="Uso de CPU durante el relevamiento" />
    </div>
    <div class="chart">
      <div class="chart-head">
        <strong>RAM</strong>
        <span class="faint">prom. {formatMb(r.memAvgMb)} · máx. {formatMb(r.memMaxMb)} de {formatMb(r.memoryTotalMb)}</span>
      </div>
      <Sparkline values={mem} max={r.memoryTotalMb} label="Memoria usada durante el relevamiento" />
    </div>
  </div>

  <div class="stats">
    <div class="stat">
      <span class="faint">Carga 1 / 5 / 15 min</span>
      <span class={["mono", { warn: r.load[0] > r.cpus }]}>{r.load.map((l) => nf(l, 2)).join(" / ")}</span>
    </div>
    {#if r.swapTotalMb}
      <div class="stat">
        <span class="faint">Swap usada (máx.)</span>
        <span class="mono">{formatMb(swapMax)}</span>
      </div>
    {/if}
  </div>

  {#if disks.length}
    <h4>Discos</h4>
    <div class="disks">
      {#each disks as d (d.mount)}
        {const frac = $derived(use(d))}
        <div class="disk">
          <div class="disk-head">
            <span class="mono mount">{d.mount}</span>
            <span class="faint small">{d.device} · {d.fs}</span>
            <span class={["pct", level(frac)]}>{formatMb(d.usedMb)} de {formatMb(d.sizeMb)} ({nf(frac * 100, 0)} %)</span>
          </div>
          <div class={["bar", level(frac)]}><div style:width="{Math.min(100, frac * 100)}%"></div></div>
        </div>
      {/each}
    </div>
  {/if}

  {#if r.temperatures.length}
    <h4>Temperaturas</h4>
    <div class="temps">
      {#each r.temperatures as t, i (i)}
        <span class={["temp", tempLevel(t.celsius)]}>{t.label} <strong>{nf(t.celsius, 0)} °C</strong></span>
      {/each}
    </div>
  {/if}
</SettingsSection>

<style>
  .charts {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: 14px;
  }
  .chart {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .chart-head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: 4px 10px;
    font-size: 12.5px;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: 10px 28px;
    margin-top: 14px;
    font-size: 13px;
  }
  .stat {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  h4 {
    margin: 18px 0 8px;
    font-size: 13px;
  }
  .disks {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .disk-head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 10px;
    margin-bottom: 4px;
    font-size: 13px;
  }
  .mount {
    overflow-wrap: anywhere;
  }
  .small {
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  .pct {
    margin-left: auto;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .bar {
    height: 6px;
    border-radius: 99px;
    background: var(--border);
    overflow: hidden;
  }
  .bar > div {
    height: 100%;
    background: var(--accent);
    border-radius: 99px;
  }
  .bar.warn > div {
    background: var(--warn);
  }
  .bar.bad > div {
    background: var(--danger);
  }
  .temps {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .temp {
    padding: 3px 10px;
    border-radius: 99px;
    border: 1px solid var(--border-strong);
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .warn {
    color: var(--warn);
  }
  .bad {
    color: var(--danger);
  }
  .temp.warn {
    border-color: transparent;
    background: var(--warn-soft);
  }
  .temp.bad {
    border-color: transparent;
    background: var(--danger-soft);
  }
</style>
