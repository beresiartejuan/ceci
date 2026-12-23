<script lang="ts">
  import { onMount } from "svelte";
  import { app, type View } from "$lib/store.svelte";
  import Icon from "$lib/Icon.svelte";
  import LocalRepos from "$lib/LocalRepos.svelte";
  import RemoteRepos from "$lib/RemoteRepos.svelte";
  import SettingsView from "$lib/SettingsView.svelte";
  import FileSearch from "$lib/FileSearch.svelte";
  import Chat from "$lib/Chat.svelte";
  import Routines from "$lib/Routines.svelte";
  import Security from "$lib/Security.svelte";
  import Tasks from "$lib/Tasks.svelte";
  import { tasks } from "$lib/tasks.svelte";
  import { security } from "$lib/security.svelte";
  import Toasts from "$lib/Toasts.svelte";
  import { chat } from "$lib/chat.svelte";
  import PowerOffDialog from "$lib/PowerOffDialog.svelte";

  let showPowerOff = $state(false);

  onMount(() => {
    app.init();
  });

  // Ajustes de IA apenas hay conexión: el menú muestra el nombre del agente.
  $effect(() => {
    if (app.connected) chat.init();
  });

  let nav: { id: View; label: string; icon: string }[] = $derived([
    { id: "local", label: "Repos locales", icon: "folder" },
    { id: "github", label: "GitHub", icon: "github" },
    { id: "files", label: "Archivos", icon: "search" },
    { id: "chat", label: chat.agentName, icon: "sparkles" },
    { id: "routines", label: "Rutinas", icon: "clock" },
    { id: "tasks", label: "Tareas", icon: "layers" },
    { id: "security", label: "Seguridad", icon: "shield" },
    { id: "settings", label: "Ajustes", icon: "settings" },
  ]);

  // En Ajustes, tocar «Ajustes» otra vez vuelve a la grilla de secciones.
  function go(view: View) {
    if (view === "settings" && app.view === "settings") app.settingsTab = null;
    app.view = view;
  }

  let host = $derived(app.settings?.workerUrl?.replace(/^https?:\/\//, "") ?? "sin configurar");
</script>

<div class="shell">
  <aside>
    <div class="brand">
      <div class="logo">c</div>
      <span>ceci</span>
    </div>

    <nav>
      {#each nav as item}
        <button class={{ active: app.view === item.id }} onclick={() => go(item.id)}>
          <Icon name={item.icon} />
          {item.label}
          {#if item.id === "local" && app.repos.length}<span class="count">{app.repos.length}</span>{/if}
          {#if item.id === "chat" && chat.routine}<Icon name="loader" size={12} class="spin nav-busy" />{/if}
          {#if item.id === "routines" && app.routines.length}<span class="count">{app.routines.length}</span>{/if}
          {#if item.id === "tasks" && tasks.running}
            <span class="count busy" title="Tareas corriendo"><Icon name="loader" size={10} class="spin" /> {tasks.running}</span>
          {/if}
          {#if item.id === "security" && security.running}<Icon name="loader" size={12} class="spin nav-busy" />{/if}
        </button>
      {/each}
    </nav>

    <div class="worker card">
      <div class="conn">
        <span class={["dot", { on: app.connected, off: app.connected === false }]}></span>
        <strong>{app.status?.hostname ?? "worker"}</strong>
        <button
          class="btn ghost sm icon power"
          title="Apagar el worker"
          onclick={() => (showPowerOff = true)}
          disabled={!app.connected}
        >
          <Icon name="power" size={13} />
        </button>
      </div>
      <div class="faint mono small" title={app.settings?.workerUrl}>{host}</div>
      <div class="small">
        {#if !app.settings?.workerUrl}
          <span class="warn">Configurá el worker en Ajustes</span>
        {:else if app.connected === null}
          <span class="faint">Conectando…</span>
        {:else if !app.connected}
          <span class="err">Sin conexión</span>
        {:else if app.status?.gh.loggedIn}
          <span class="dim"><Icon name="github" size={12} /> {app.status.gh.account}</span>
        {:else}
          <span class="warn">GitHub sin configurar</span>
        {/if}
      </div>
    </div>
  </aside>

  {#if showPowerOff}<PowerOffDialog onclose={() => (showPowerOff = false)} />{/if}

  <main class={{ full: app.view === "chat" }}>
    {#if !app.settings?.workerUrl && app.view !== "settings"}
      <div class="banner">
        <Icon name="alert" size={15} />
        Todavía no configuraste la dirección del worker.
        <button class="btn sm" onclick={() => app.openSettings("worker")}>Ir a ajustes</button>
      </div>
    {:else if app.connected === false && app.view !== "settings"}
      <div class="banner">
        <Icon name="alert" size={15} />
        No se puede conectar con el worker en <span class="mono">{app.settings?.workerUrl}</span>. Verificá que
        <span class="mono">ceci-worker</span> esté corriendo y que Tailscale esté conectado. Reintentando…
      </div>
    {/if}
    {#if app.view === "local"}
      <LocalRepos />
    {:else if app.view === "github"}
      <RemoteRepos />
    {:else if app.view === "files"}
      <FileSearch />
    {:else if app.view === "chat"}
      <Chat />
    {:else if app.view === "routines"}
      <Routines />
    {:else if app.view === "tasks"}
      <Tasks />
    {:else if app.view === "security"}
      <Security />
    {:else}
      <SettingsView />
    {/if}
  </main>
</div>

<Toasts />

<style>
  .shell {
    display: grid;
    grid-template-columns: 232px 1fr;
    height: 100vh;
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: 18px;
    padding: 18px 14px;
    border-right: 1px solid var(--border);
    background: var(--bg-elev);
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 6px;
    font-size: 18px;
    font-weight: 700;
    letter-spacing: -0.02em;
  }
  .logo {
    width: 30px;
    height: 30px;
    border-radius: 8px;
    display: grid;
    place-items: center;
    background: var(--accent-fill);
    color: var(--on-accent);
    font-weight: 800;
  }
  nav {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  nav button {
    all: unset;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    color: var(--text-dim);
    cursor: pointer;
    font-weight: 500;
  }
  nav button:hover {
    background: var(--bg-hover);
    color: var(--text);
  }
  nav button.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  nav :global(.nav-busy) {
    margin-left: auto;
    color: var(--accent);
  }
  .count {
    margin-left: auto;
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--bg-hover);
    color: var(--text-dim);
  }
  .count.busy {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    background: var(--accent-soft);
    color: var(--accent);
  }
  .worker {
    margin-top: auto;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    background: var(--bg);
  }
  .conn {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .conn strong {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .power:hover:not(:disabled) {
    color: var(--danger);
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-faint);
  }
  .dot.on {
    background: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-soft);
  }
  .dot.off {
    background: var(--danger);
  }
  .small {
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .small :global(svg) {
    vertical-align: -2px;
  }
  .err {
    color: var(--danger);
  }
  .warn {
    color: var(--warn);
  }
  main {
    overflow: auto;
    padding: 26px 32px 90px;
  }
  main.full {
    display: flex;
    flex-direction: column;
    padding-bottom: 16px;
    overflow: hidden;
  }
  main :global(.page-head) {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    margin-bottom: 20px;
  }
  main :global(.page-head h1) {
    margin: 0;
    font-size: 22px;
    letter-spacing: -0.02em;
  }
  main :global(.page-head p) {
    margin: 4px 0 0;
  }
  .banner {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    padding: 10px 14px;
    margin-bottom: 18px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 13px;
  }
</style>
