<script lang="ts">
  // Relevamiento → Procesos: los que llaman la atención, los que más consumen y por usuario.
  import { formatMb, nf } from "./securityUi";
  import SettingsSection from "./SettingsSection.svelte";
  import type { ProcessInfo, ProcessReport } from "./types";

  let { p }: { p: ProcessReport } = $props();

  let table = $state<"cpu" | "mem">("cpu");
  let rows = $derived(table === "cpu" ? p.topCpu : p.topMemory);

  const since = (unix: number) =>
    unix ? new Date(unix * 1000).toLocaleString("es-AR", { dateStyle: "short", timeStyle: "short" }) : "—";
  const extra = (x: ProcessInfo) => (x.exe && !x.command.startsWith(x.exe) ? x.exe : null);
</script>

<SettingsSection icon="cpu" title="Procesos">
  {#snippet description()}
    {p.total} procesos en total. La CPU se mide durante el relevamiento, en % de un núcleo.
  {/snippet}

  {#if p.byUser.length}
    <div class="users">
      {#each p.byUser as [user, n] (user)}
        <span class="chip"><span class="mono">{user}</span> <strong>{n}</strong></span>
      {/each}
    </div>
  {/if}

  <h4>Llaman la atención {#if p.suspicious.length}<span class="badge warn">{p.suspicious.length}</span>{/if}</h4>
  {#if p.suspicious.length}
    <div class="sus">
      {#each p.suspicious as x (x.pid)}
        <div class="proc">
          <div class="proc-head">
            <strong>{x.name}</strong>
            <span class="faint small">PID {x.pid} · padre {x.ppid} · {x.user}</span>
            <span class="faint small right">{nf(x.cpuPercent)} % CPU · {formatMb(x.memMb)} · desde {since(x.startedAt)}</span>
          </div>
          <code class="cmd">{x.command}</code>
          {#if extra(x)}<span class="faint small mono path">ejecutable: {extra(x)}</span>{/if}
          {#if x.flags?.length}
            <div class="flags">
              {#each x.flags as f, i (i)}<span class="badge warn">{f}</span>{/each}
            </div>
          {/if}
        </div>
      {/each}
    </div>
  {:else}
    <p class="faint small none">Ningún proceso con marcas.</p>
  {/if}

  <div class="table-head">
    <h4>Los que más consumen</h4>
    <div class="seg">
      <button class={{ active: table === "cpu" }} onclick={() => (table = "cpu")}>CPU</button>
      <button class={{ active: table === "mem" }} onclick={() => (table = "mem")}>Memoria</button>
    </div>
  </div>
  {#if rows.length}
    <table>
      <thead>
        <tr>
          <th class="num">PID</th>
          <th>Usuario</th>
          <th>Proceso</th>
          <th class="num">CPU</th>
          <th class="num">Memoria</th>
        </tr>
      </thead>
      <tbody>
        {#each rows as x (x.pid)}
          <tr>
            <td class="num mono">{x.pid}</td>
            <td class="mono user">{x.user}</td>
            <td>
              <div class="name">
                <strong>{x.name}</strong>
                <span class="mono faint cmd-inline" title={x.command}>{x.command}</span>
              </div>
            </td>
            <td class={["num", { hot: table === "cpu" }]}>{nf(x.cpuPercent)} %</td>
            <td class={["num", { hot: table === "mem" }]}>{formatMb(x.memMb)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else}
    <p class="faint small none">Sin datos.</p>
  {/if}
</SettingsSection>

<style>
  .users {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .chip {
    padding: 2px 9px;
    border-radius: 99px;
    border: 1px solid var(--border-strong);
    font-size: 12px;
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }
  h4 {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 18px 0 8px;
    font-size: 13px;
  }
  .small {
    font-size: 12px;
  }
  .none {
    margin: 0;
  }
  .sus {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .proc {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
    border-left: 3px solid var(--warn);
    background: var(--bg);
    min-width: 0;
  }
  .proc-head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 10px;
  }
  .right {
    margin-left: auto;
  }
  .cmd {
    display: block;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    font-family: var(--mono);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .path {
    overflow-wrap: anywhere;
  }
  .flags {
    display: flex;
    flex-wrap: wrap;
    gap: 5px;
  }
  .flags .badge {
    white-space: normal;
    height: auto;
    min-height: 20px;
  }
  .table-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin-top: 18px;
  }
  .table-head h4 {
    margin: 0;
  }
  .seg {
    display: flex;
    height: 26px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    overflow: hidden;
    font-size: 12.5px;
  }
  .seg button {
    border: none;
    background: var(--bg-input);
    padding: 0 10px;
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
    margin-top: 8px;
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
  th:nth-child(1) {
    width: 70px;
  }
  th:nth-child(2) {
    width: 90px;
  }
  th:nth-child(4) {
    width: 70px;
  }
  th:nth-child(5) {
    width: 84px;
  }
  td {
    padding: 6px 8px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .user {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .cmd-inline {
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hot {
    color: var(--text);
    font-weight: 600;
  }
</style>
