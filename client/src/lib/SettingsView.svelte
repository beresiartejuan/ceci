<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { api } from "./api";
  import { formatBytes } from "./format";
  import Icon from "./Icon.svelte";
  import AiAgent from "./AiAgent.svelte";
  import AiMemory from "./AiMemory.svelte";
  import AiProviders from "./AiProviders.svelte";
  import AiTools from "./AiTools.svelte";

  let workerUrl = $state(app.settings?.workerUrl ?? "");
  let root = $state(app.status?.githubRoot ?? "");
  let token = $state("");
  let savingRoot = $state(false);
  let loggingIn = $state(false);
  let showToken = $state(false);
  let confirmLogout = $state(false);

  // Rellenar cuando llegan los datos del worker (si el usuario no editó).
  let rootTouched = false;
  $effect(() => {
    const r = app.status?.githubRoot;
    if (!rootTouched && r) root = r;
  });

  let gh = $derived(app.status?.gh);
  let loginJob = $derived(app.loginJob);
  let disk = $derived(app.status?.disk);

  async function saveUrl() {
    const s = await app.run(() => api.setWorkerUrl(workerUrl), "Dirección del worker guardada");
    if (s) {
      app.settings = s;
      app.connected = null;
      app.refreshAll();
    }
  }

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

  async function startDeviceLogin() {
    const job = await app.run(() => api.loginDevice());
    if (job) app.upsertJob(job);
  }

  async function loginWithToken() {
    loggingIn = true;
    const ok = await app.run(() => api.loginToken(token), "Cuenta de GitHub configurada");
    loggingIn = false;
    if (ok !== undefined) {
      token = "";
      showToken = false;
    }
  }

  async function logout() {
    confirmLogout = false;
    await app.run(() => api.logout(), "Sesión de GitHub cerrada en el worker");
  }

  function copy(text: string) {
    navigator.clipboard.writeText(text).then(() => app.toast("info", "Código copiado"));
  }
</script>

<header class="page-head">
  <div>
    <h1>Ajustes</h1>
    <p class="dim">Conexión con el worker, carpeta de repos y cuenta de GitHub</p>
  </div>
</header>

<div class="sections">
  <!-- ------------------------------------------------ worker -->
  <section class="card section">
    <div class="sec-head">
      <Icon name="server" size={18} />
      <div>
        <h2>Worker</h2>
        <p class="dim">
          Dirección del worker dentro de tu tailnet (Tailscale / MagicDNS). Se guarda en
          <span class="mono">~/.config/ceci/client.json</span>.
        </p>
      </div>
    </div>
    <form class="field-row" onsubmit={(e) => { e.preventDefault(); saveUrl(); }}>
      <input class="input mono grow" bind:value={workerUrl} placeholder="http://mi-worker:7878" />
      <button class="btn primary" disabled={workerUrl === app.settings?.workerUrl}>Guardar</button>
    </form>
    {#if app.status}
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
    {:else if app.settings?.workerUrl}
      <p class="status-line error"><Icon name="alert" size={14} /> Sin conexión con el worker</p>
    {/if}
  </section>

  <!-- ------------------------------------------------ carpeta -->
  <section class="card section">
    <div class="sec-head">
      <Icon name="folder" size={18} />
      <div>
        <h2>Carpeta de repos</h2>
        <p class="dim">
          Ruta en el worker con la estructura <span class="mono">{"{carpeta}/{usuario}/{repo}"}</span>.
          Se crea si no existe. Podés usar <span class="mono">~</span>.
        </p>
      </div>
    </div>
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
  </section>

  <!-- ------------------------------------------------ github -->
  <section class="card section">
    <div class="sec-head">
      <Icon name="github" size={18} />
      <div>
        <h2>Cuenta de GitHub</h2>
        <p class="dim">Se configura con <span class="mono">gh</span> en el worker; el token nunca sale de esa máquina.</p>
      </div>
    </div>

    {#if !app.status}
      <p class="faint">Conectate al worker para ver el estado.</p>
    {:else if !gh?.installed}
      <p class="status-line error"><Icon name="alert" size={14} /> gh no está instalado en el worker</p>
    {:else if gh.loggedIn}
      <div class="account">
        <div class="avatar">{gh.account?.[0]?.toUpperCase() ?? "?"}</div>
        <div class="grow">
          <strong>{gh.account}</strong>
          <div class="faint small">Logueado en github.com · git por HTTPS</div>
        </div>
        {#if confirmLogout}
          <span class="dim small">¿Seguro?</span>
          <button class="btn sm" onclick={() => (confirmLogout = false)}>No</button>
          <button class="btn sm solid-danger" onclick={logout}>Cerrar sesión</button>
        {:else}
          <button class="btn sm danger" onclick={() => (confirmLogout = true)}>
            <Icon name="logout" size={14} /> Cerrar sesión
          </button>
        {/if}
      </div>
    {:else if loginJob}
      <div class="device">
        {#if loginJob.deviceCode}
          <p>Entrá a la página de GitHub e ingresá este código:</p>
          <div class="code-row">
            <span class="code mono">{loginJob.deviceCode.code}</span>
            <button class="btn sm icon" title="Copiar" onclick={() => copy(loginJob!.deviceCode!.code)}>
              <Icon name="copy" size={14} />
            </button>
          </div>
          <button class="btn primary" onclick={() => openUrl(loginJob!.deviceCode!.url)}>
            <Icon name="external" size={14} /> Abrir {loginJob.deviceCode.url.replace("https://", "")}
          </button>
          <p class="faint small"><Icon name="loader" size={12} class="spin" /> Esperando que autorices en GitHub…</p>
        {:else}
          <p class="faint"><Icon name="loader" size={14} class="spin" /> Pidiendo código a GitHub…</p>
        {/if}
      </div>
    {:else}
      <div class="login-options">
        <div class="option">
          <h3>Login con el navegador <span class="badge accent">recomendado</span></h3>
          <p class="dim small">El worker pide un código a GitHub y lo autorizás desde esta compu.</p>
          <button class="btn primary" onclick={startDeviceLogin}><Icon name="github" size={14} /> Iniciar login</button>
        </div>
        <div class="option">
          <h3>Token personal</h3>
          <p class="dim small">Un token con permisos <span class="mono">repo</span>, <span class="mono">read:org</span>.</p>
          {#if showToken}
            <form class="field-row" onsubmit={(e) => { e.preventDefault(); loginWithToken(); }}>
              <input class="input mono grow" type="password" bind:value={token} placeholder="ghp_…" />
              <button class="btn primary" disabled={!token.trim() || loggingIn}>Guardar</button>
            </form>
          {:else}
            <button class="btn" onclick={() => (showToken = true)}><Icon name="key" size={14} /> Usar token</button>
          {/if}
        </div>
      </div>
    {/if}
  </section>

  <!-- ------------------------------------------------ IA -->
  <AiAgent />
  <AiProviders />
  <AiMemory />
  <AiTools />
</div>

<style>
  .sections {
    display: flex;
    flex-direction: column;
    gap: 16px;
    max-width: 760px;
  }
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
  }
  h2 {
    margin: 0;
    font-size: 15px;
  }
  h3 {
    margin: 0 0 4px;
    font-size: 14px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .sec-head p {
    margin: 2px 0 0;
    font-size: 13px;
  }
  .field-row {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
  }
  .small {
    font-size: 12.5px;
  }
  .facts {
    display: grid;
    grid-template-columns: 90px 1fr;
    gap: 6px 12px;
    margin: 16px 0 0;
    font-size: 13px;
  }
  .facts dt {
    color: var(--text-faint);
  }
  .facts dd {
    margin: 0;
  }
  .disk {
    display: flex;
    align-items: center;
    gap: 10px;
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
  .account {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-hover);
  }
  .avatar {
    width: 36px;
    height: 36px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 700;
  }
  .login-options {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 12px;
  }
  .option {
    padding: 14px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 8px;
  }
  .option p {
    margin: 0;
  }
  .option .field-row {
    width: 100%;
  }
  .device {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 12px;
    padding: 16px;
    border-radius: var(--radius-sm);
    background: var(--bg-hover);
  }
  .device p {
    margin: 0;
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .code-row {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .code {
    font-size: 28px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: var(--accent);
  }
</style>
