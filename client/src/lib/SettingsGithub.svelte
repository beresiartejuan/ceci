<script lang="ts">
  // Ajustes → Cuenta de GitHub (gh en el worker).
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { app } from "./store.svelte";
  import { api } from "./api";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";

  let token = $state("");
  let loggingIn = $state(false);
  let showToken = $state(false);
  let confirmLogout = $state(false);

  let gh = $derived(app.status?.gh);
  let loginJob = $derived(app.loginJob);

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

<SettingsSection icon="github" title="Cuenta de GitHub">
  {#snippet description()}
    Se configura con <span class="mono">gh</span> en el worker; el token nunca sale de esa máquina.
  {/snippet}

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
      <div class="account-actions">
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
</SettingsSection>

<style>
  h3 {
    margin: 0 0 4px;
    font-size: 14px;
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
  }
  .field-row {
    display: flex;
    gap: 8px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .small {
    font-size: 12.5px;
  }
  .status-line {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
  }
  .status-line.error {
    color: var(--danger);
  }
  .account {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 12px;
    padding: 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-hover);
  }
  .account-actions {
    display: flex;
    align-items: center;
    gap: 8px;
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
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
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
    overflow-wrap: anywhere;
  }
</style>
