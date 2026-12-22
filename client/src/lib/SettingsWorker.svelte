<script lang="ts">
  // Ajustes → Worker: dirección del worker y estado de la máquina.
  import { app } from "./store.svelte";
  import { api } from "./api";
  import { formatBytes } from "./format";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let workerUrl = $state(app.settings?.workerUrl ?? "");

  let gh = $derived(app.status?.gh);
  let disk = $derived(app.status?.disk);

  async function saveUrl() {
    const s = await app.run(() => api.setWorkerUrl(workerUrl), "Dirección del worker guardada");
    if (s) {
      app.settings = s;
      app.connected = null;
      app.refreshAll();
    }
  }
</script>

<SettingsSection icon="server" title="Worker">
  {#snippet description()}
    Dirección del worker dentro de tu tailnet (Tailscale / MagicDNS). Se guarda en <span class="mono">~/.config/ceci/client.json</span>.
  {/snippet}
  <form class="field-row" onsubmit={(e) => { e.preventDefault(); saveUrl(); }}>
    <input class="input mono grow" bind:value={workerUrl} placeholder="http://mi-worker:7878" />
    <button class="btn primary" disabled={workerUrl === app.settings?.workerUrl}>Guardar</button>
  </form>
  {#if !app.status && app.settings?.workerUrl}
    <p class="status-line error"><Icon name="alert" size={14} /> Sin conexión con el worker</p>
  {/if}
</SettingsSection>

{#if app.status}
  <SettingsSection icon="sliders" title="Estado del worker">
    <dl class="facts">
      <dt>Host</dt><dd>{app.status.hostname}</dd>
      <dt>Versión</dt><dd>ceci-worker {app.status.version}</dd>
      <dt>git</dt><dd>{app.status.gitVersion ?? "no instalado"}</dd>
      <dt>gh</dt><dd>{gh?.version ?? "no instalado"}</dd>
      {#if disk}
        <dt>Disco</dt>
        <dd class="disk">
          <div class="progress">
            <div style="width: {(1 - disk.availableBytes / disk.totalBytes) * 100}%"></div>
          </div>
          {formatBytes(disk.availableBytes)} libres de {formatBytes(disk.totalBytes)}
        </dd>
      {/if}
    </dl>
  </SettingsSection>
{/if}

<style>
  .field-row {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  .facts {
    display: grid;
    grid-template-columns: 90px minmax(0, 1fr);
    gap: 6px 12px;
    margin: 0;
    font-size: 13px;
  }
  .facts dt {
    color: var(--text-faint);
  }
  .facts dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .disk {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px 10px;
  }
  .disk .progress {
    width: 140px;
  }
  .status-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 12px 0 0;
  }
  .status-line.error {
    color: var(--danger);
  }
</style>
