<script lang="ts">
  // Ajustes → Carpeta de repos.
  import { app } from "./store.svelte";
  import { api } from "./api";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let root = $state(app.status?.githubRoot ?? "");
  let savingRoot = $state(false);

  // Rellenar cuando llegan los datos del worker (si el usuario no editó).
  let rootTouched = false;
  $effect(() => {
    const r = app.status?.githubRoot;
    if (!rootTouched && r) root = r;
  });

  async function saveRoot() {
    savingRoot = true;
    const cfg = await app.run(() => api.setGithubRoot(root), "Carpeta de repos actualizada");
    savingRoot = false;
    if (cfg) {
      root = cfg.githubRoot ?? "";
      rootTouched = false;
      await app.refreshStatus();
    }
  }
</script>

<SettingsSection icon="folder" title="Carpeta de repos">
  {#snippet description()}
    Ruta en el worker con la estructura <span class="mono">{"{carpeta}/{usuario}/{repo}"}</span>. Se crea si no existe. Podés usar <span class="mono">~</span>.
  {/snippet}
  <form class="field-row" onsubmit={(e) => { e.preventDefault(); saveRoot(); }}>
    <input
      class="input mono grow"
      bind:value={root}
      oninput={() => (rootTouched = true)}
      placeholder="~/github"
      disabled={!app.status}
    />
    <button class="btn primary" disabled={!app.status || savingRoot || !root.trim() || root === app.status?.githubRoot}>
      {#if savingRoot}<Icon name="loader" size={14} class="spin" />{/if} Guardar
    </button>
  </form>
  {#if !app.status}
    <p class="faint small">Conectate al worker para configurar la carpeta.</p>
  {:else if app.status.githubRoot}
    <p class="faint small">
      {app.repos.length}
      {app.repos.length === 1 ? "repo encontrado" : "repos encontrados"} en
      <span class="mono">{app.status.githubRoot}</span>.
    </p>
  {/if}
</SettingsSection>

<style>
  .field-row {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  .small {
    font-size: 12.5px;
    margin: 12px 0 0;
    overflow-wrap: anywhere;
  }
</style>
