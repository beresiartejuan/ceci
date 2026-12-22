<script lang="ts">
  // Relevamiento → Red: interfaces, puertos abiertos y conexiones de cada foto, cambios y destinos.
  import { EXPOSED_SCOPES, formatClock, SCOPE_LABEL } from "./securityUi";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import type { NetSocket, NetworkReport } from "./types";

  let { n }: { n: NetworkReport } = $props();

  const CONN_LIMIT = 40;

  let picked = $state<number | null>(null);
  let shotIndex = $derived(picked ?? Math.max(0, n.snapshots.length - 1));
  let shot = $derived(n.snapshots[shotIndex] ?? null);
  let showAllConns = $state(false);

  const exposed = (s: NetSocket) => EXPOSED_SCOPES.includes(s.scope);
  let listening = $derived(
    [...(shot?.listening ?? [])].sort(
      (a, b) => Number(exposed(b)) - Number(exposed(a)) || a.localPort - b.localPort || a.proto.localeCompare(b.proto),
    ),
  );
  let exposedCount = $derived(listening.filter(exposed).length);
  let conns = $derived(shot?.connections ?? []);
  let shownConns = $derived(showAllConns ? conns : conns.slice(0, CONN_LIMIT));

  const proc = (s: NetSocket) => (s.process ? `${s.process}${s.pid ? ` (${s.pid})` : ""}` : "—");
  const host = (addr: string, port: number | null | undefined) =>
    port == null ? addr : addr.includes(":") ? `[${addr}]:${port}` : `${addr}:${port}`;
</script>

<SettingsSection icon="network" title="Red">
  {#snippet description()}
    Tres fotos con un minuto de diferencia: qué escucha, con quién habla y qué cambió entre una y otra.
  {/snippet}

  <p class="fw"><Icon name="shield" size={13} /> <span class="faint">Firewall:</span> <span>{n.firewall || "—"}</span></p>

  {#if n.interfaces.length}
    <h4>Interfaces</h4>
    <div class="ifaces">
      {#each n.interfaces as i (i.name)}
        <div class="iface">
          <span class="mono name">{i.name}</span>
          <span class={["badge", { accent: i.state.toLowerCase() === "up" }]}>{i.state}</span>
          <span class="mono faint addrs">{i.addresses.join("  ") || "sin direcciones"}</span>
        </div>
      {/each}
    </div>
  {/if}

  {#if n.snapshots.length}
    <div class="shots">
      <h4>Foto</h4>
      <div class="seg">
        {#each n.snapshots as s, i (i)}
          <button class={{ active: i === shotIndex }} onclick={() => (picked = i)}>
            {i + 1} <span class="faint">· {formatClock(s.at)}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  {#if shot}
    <h4>
      Puertos abiertos <span class="faint">({listening.length})</span>
      {#if exposedCount}<span class="badge warn">{exposedCount} fuera de la máquina y Tailscale</span>{/if}
    </h4>
    {#if listening.length}
      <table>
        <thead>
          <tr><th class="proto">Proto</th><th>Dirección</th><th class="scope">Alcance</th><th>Proceso</th></tr>
        </thead>
        <tbody>
          {#each listening as s, i (i)}
            <tr class={{ exposed: exposed(s) }}>
              <td class="mono">{s.proto}</td>
              <td class="mono wrap">{host(s.localAddr, s.localPort)}</td>
              <td>
                <span class={["badge", s.scope === "loopback" || s.scope === "tailscale" ? "" : s.scope === "lan" ? "warn" : "danger"]}>
                  {SCOPE_LABEL[s.scope]}
                </span>
              </td>
              <td class="mono wrap">{proc(s)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="faint small">Nada escuchando.</p>
    {/if}

    <h4>Conexiones <span class="faint">({conns.length})</span></h4>
    {#if conns.length}
      <table>
        <thead>
          <tr><th class="proto">Proto</th><th>Local</th><th>Remoto</th><th class="state">Estado</th><th>Proceso</th></tr>
        </thead>
        <tbody>
          {#each shownConns as s, i (i)}
            <tr>
              <td class="mono">{s.proto}</td>
              <td class="mono wrap">{host(s.localAddr, s.localPort)}</td>
              <td class="mono wrap">{s.peerAddr ? host(s.peerAddr, s.peerPort) : "—"}</td>
              <td class="small">{s.state}</td>
              <td class="mono wrap">{proc(s)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      {#if conns.length > CONN_LIMIT}
        <button class="btn ghost sm more" onclick={() => (showAllConns = !showAllConns)}>
          {showAllConns ? "Mostrar menos" : `Ver las ${conns.length}`}
        </button>
      {/if}
    {:else}
      <p class="faint small">Sin conexiones establecidas.</p>
    {/if}
  {/if}

  <h4>Cambios entre fotos</h4>
  {#if n.changes.length}
    <ul class="changes">
      {#each n.changes as c, i (i)}<li>{c}</li>{/each}
    </ul>
  {:else}
    <p class="faint small">Nada cambió entre las fotos.</p>
  {/if}

  {#if n.remotePeers.length}
    <h4>Destinos remotos <span class="faint">({n.remotePeers.length})</span></h4>
    <div class="peers">
      {#each n.remotePeers as p, i (i)}<span class="peer mono">{p}</span>{/each}
    </div>
  {/if}
</SettingsSection>

<style>
  .fw {
    display: flex;
    align-items: flex-start;
    flex-wrap: wrap;
    gap: 6px;
    margin: 0;
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .fw :global(svg) {
    color: var(--accent);
    margin-top: 3px;
  }
  h4 {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    margin: 18px 0 8px;
    font-size: 13px;
  }
  .small {
    font-size: 12px;
  }
  .ifaces {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .iface {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px 10px;
    font-size: 12.5px;
  }
  .iface .name {
    min-width: 90px;
  }
  .addrs {
    overflow-wrap: anywhere;
    min-width: 0;
  }
  .shots {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 18px;
  }
  .shots h4 {
    margin: 0;
  }
  .seg {
    display: flex;
    flex-wrap: wrap;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    overflow: hidden;
    font-size: 12.5px;
  }
  .seg button {
    border: none;
    background: var(--bg-input);
    padding: 4px 12px;
    cursor: pointer;
    color: var(--text-dim);
  }
  .seg button + button {
    border-left: 1px solid var(--border-strong);
  }
  .seg button.active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    table-layout: fixed;
    font-size: 12.5px;
  }
  th {
    text-align: left;
    font-weight: 500;
    color: var(--text-faint);
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
  }
  th.proto {
    width: 58px;
  }
  th.scope {
    width: 170px;
  }
  th.state {
    width: 100px;
  }
  td {
    padding: 5px 8px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  td .badge {
    white-space: normal;
    height: auto;
    min-height: 20px;
  }
  .wrap {
    overflow-wrap: anywhere;
  }
  tr.exposed td:first-child {
    box-shadow: inset 2px 0 0 var(--warn);
  }
  .more {
    margin-top: 6px;
  }
  .changes {
    margin: 0;
    padding-left: 18px;
    font-size: 13px;
    display: flex;
    flex-direction: column;
    gap: 3px;
    overflow-wrap: anywhere;
  }
  .peers {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }
  .peer {
    padding: 2px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    font-size: 11.5px;
    overflow-wrap: anywhere;
    max-width: 100%;
  }
</style>
