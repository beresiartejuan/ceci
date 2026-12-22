<script lang="ts">
  // Ajustes → Aislamiento y límites: cómo corren los comandos de la IA
  // (bubblewrap + cgroups vía systemd-run).
  import { untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { formatGb } from "./format";
  import Icon from "./Icon.svelte";
  import SettingsSection from "./SettingsSection.svelte";
  import { QUAD9_DNS, type SandboxSettings } from "./types";

  type Form = Required<Omit<SandboxSettings, "proxy">> & { proxy: string };
  type DnsMode = "quad9" | "system" | "custom";

  const DEFAULTS: Form = {
    isolate: true,
    writable: [],
    dns: [...QUAD9_DNS],
    proxy: "",
    noProxy: "localhost,127.0.0.1,::1",
    limits: true,
    memoryMaxMb: 4096,
    cpuPercent: 80,
    tasksMax: 1024,
  };

  function norm(s: SandboxSettings | null | undefined): Form {
    return {
      ...DEFAULTS,
      ...s,
      writable: [...(s?.writable ?? [])],
      dns: [...(s?.dns ?? DEFAULTS.dns)],
      proxy: s?.proxy ?? "",
    };
  }

  const sameList = (a: string[], b: string[]) => a.join(",") === b.join(",");
  const parseDns = (text: string) => text.split(/[\s,]+/).filter(Boolean);

  // El DNS se elige con un modo; el texto sólo cuenta en "propio".
  let dnsMode = $state<DnsMode>("quad9");
  let dnsText = $state("");

  /** Carga una config en el formulario. */
  function load(s: Form) {
    form = s;
    dnsMode = sameList(s.dns, QUAD9_DNS) ? "quad9" : s.dns.length ? "custom" : "system";
    dnsText = dnsMode === "custom" ? s.dns.join(", ") : "";
  }

  const nf = (n: number) => n.toLocaleString("es-AR", { maximumFractionDigits: 1 });

  let form = $state<Form | null>(null);
  let saving = $state(false);

  let saved = $derived(chat.settings ? norm(chat.settings.tools?.sandbox) : null);
  $effect(() => {
    if (saved && !form) load(norm(saved));
  });

  // El modo y el texto del DNS se reflejan en el formulario.
  $effect(() => {
    const dns = dnsMode === "quad9" ? [...QUAD9_DNS] : dnsMode === "system" ? [] : parseDns(dnsText);
    const f = untrack(() => form);
    if (f && !sameList(untrack(() => f.dns), dns)) f.dns = dns;
  });

  // Prueba real con la config guardada cada vez que se abre la sección.
  $effect(() => {
    if (app.connected) untrack(() => app.refreshSandbox());
  });

  let status = $derived(app.sandbox);
  let dirty = $derived(!!form && !!saved && JSON.stringify(form) !== JSON.stringify(saved));
  let badPaths = $derived(form ? form.writable.filter((p) => p.trim() && !p.trim().startsWith("/")) : []);

  let rangeError = $derived.by(() => {
    if (!form) return null;
    const mem = Number(form.memoryMaxMb);
    const cpu = Number(form.cpuPercent);
    const tasks = Number(form.tasksMax);
    if (!(mem >= 512)) return "La memoria tiene que ser de al menos 0,5 GB.";
    if (!(cpu >= 10 && cpu <= 100)) return "La CPU tiene que estar entre 10 y 100 %.";
    if (!(tasks >= 64 && tasks <= 32768)) return "Los procesos tienen que estar entre 64 y 32768.";
    if (dnsMode === "custom" && !form.dns.length) return "Escribí al menos un servidor DNS, o elegí otra opción.";
    if (form.dns.length > 3) return "Como máximo 3 servidores DNS.";
    const proxy = form.proxy.trim();
    if (proxy && !/^(https?|socks5h?):\/\/\S+$/.test(proxy))
      return "El proxy tiene que ser una URL como http://host:puerto o socks5h://host:puerto.";
    return null;
  });

  let totalGb = $derived(status ? status.memoryTotalMb / 1024 : 16);
  // Pasos de 0,5 GB hasta la RAM del worker (o el valor actual, si es mayor).
  let memMax = $derived(Math.max(0.5, Math.floor(totalGb * 2) / 2, form ? form.memoryMaxMb / 1024 : 0));
  let cores = $derived(form && status ? (form.cpuPercent / 100) * status.cpus : null);

  let isolateBroken = $derived(!!form?.isolate && !!status && !status.bwrap);
  let limitsBroken = $derived(!!form?.limits && !!status && !status.systemdRun);

  function addPath() {
    form?.writable.push("");
  }

  function removePath(i: number) {
    form?.writable.splice(i, 1);
  }

  async function save() {
    if (!form) return;
    saving = true;
    const s = await app.run(
      () =>
        api.aiSetSandbox({
          ...form!,
          writable: form!.writable.map((p) => p.trim()).filter(Boolean),
          proxy: form!.proxy.trim() || null,
          noProxy: form!.noProxy.trim(),
          memoryMaxMb: Math.round(Number(form!.memoryMaxMb)),
          cpuPercent: Math.round(Number(form!.cpuPercent)),
          tasksMax: Math.round(Number(form!.tasksMax)),
        }),
      "Aislamiento y límites guardados",
    );
    saving = false;
    if (s) {
      chat.settings = s;
      load(norm(s.tools.sandbox));
      app.refreshSandbox();
    }
  }
</script>

<SettingsSection icon="shield" title="Aislamiento y límites">
  {#snippet description()}
    Cada comando de la IA corre aislado: el sistema queda en sólo lectura, <span class="mono">/tmp</span> es propio,
    todos los procesos que arranca mueren con él y la config de Ceci (con las claves de API) queda oculta. Tu HOME —y las
    carpetas extra que agregues— siguen con escritura, y tiene red.
  {/snippet}

  {#if !app.connected}
    <p class="faint">Conectate al worker para ver qué soporta.</p>
  {:else if app.sandboxError && !status}
    <p class="err"><Icon name="alert" size={14} /> No se pudo consultar el worker: {app.sandboxError}</p>
    <div class="row-end">
      <button class="btn" onclick={() => app.refreshSandbox()} disabled={app.sandboxLoading}>
        <Icon name="refresh" size={14} class={app.sandboxLoading ? "spin" : ""} /> Probar de nuevo
      </button>
    </div>
  {:else if !status}
    <p class="faint"><Icon name="loader" size={14} class="spin" /> Probando el aislamiento en el worker…</p>
  {:else}
    <dl class="facts">
      <dt>bubblewrap</dt>
      <dd>
        {#if status.bwrap}
          <span class="ok"><Icon name="check" size={13} /></span> {status.bwrap}
        {:else}
          <span class="bad"><Icon name="x" size={13} /></span> no instalado
          <span class="faint">(instalalo con <span class="mono">sudo apt install bubblewrap</span>)</span>
        {/if}
      </dd>
      <dt>systemd-run</dt>
      <dd>
        {#if status.systemdRun}
          <span class="ok"><Icon name="check" size={13} /></span> sí
        {:else}
          <span class="bad"><Icon name="x" size={13} /></span> no
          <span class="faint">(hace falta para los límites)</span>
        {/if}
      </dd>
      <dt>Worker</dt>
      <dd>{status.cpus} {status.cpus === 1 ? "núcleo" : "núcleos"} · {formatGb(status.memoryTotalMb)} de RAM</dd>
      <dt>Prueba</dt>
      <dd>
        {#if app.sandboxLoading}
          <span class="faint"><Icon name="loader" size={13} class="spin" /> probando…</span>
        {:else if status.testError}
          <span class="bad"><Icon name="alert" size={13} /></span> falló
        {:else}
          <span class="ok"><Icon name="check" size={13} /></span> un comando de prueba corrió bien
        {/if}
        <span class="faint">(con la config guardada)</span>
      </dd>
      <dt>DNS</dt>
      <dd>
        {#if app.sandboxLoading}
          <span class="faint"><Icon name="loader" size={13} class="spin" /> probando…</span>
        {:else if status.dnsError}
          <span class="bad"><Icon name="alert" size={13} /></span> {status.dnsError}
        {:else}
          <span class="ok"><Icon name="check" size={13} /></span> resuelve bien desde adentro
        {/if}
      </dd>
    </dl>
    {#if status.testError && !app.sandboxLoading}
      <pre class="test-error mono">{status.testError}</pre>
    {/if}
    <div class="row-end">
      <button class="btn" onclick={() => app.refreshSandbox()} disabled={app.sandboxLoading}>
        <Icon name="refresh" size={14} class={app.sandboxLoading ? "spin" : ""} /> Probar de nuevo
      </button>
    </div>
  {/if}
</SettingsSection>

{#if !form}
  {#if app.connected}
    <p class="faint">Cargando ajustes de la IA…</p>
  {/if}
{:else}
  <SettingsSection icon="lock" title="Aislamiento">
    {#snippet description()}
      Si lo desactivás, los comandos corren con los mismos permisos que el worker: pueden escribir en cualquier lugar donde
      él pueda y ver su configuración.
    {/snippet}
    <label class="switch">
      <input type="checkbox" bind:checked={form.isolate} />
      <span>Aislar con bubblewrap</span>
    </label>
    {#if isolateBroken}
      <p class="warn-box">
        <Icon name="alert" size={14} />
        <span>
          bubblewrap no está instalado en el worker: los comandos van a fallar hasta que lo instales
          (<span class="mono">sudo apt install bubblewrap</span>) o desactives esta opción.
        </span>
      </p>
    {/if}

    <div class={["paths", { off: !form.isolate }]}>
      <div class="paths-head">
        <span>Carpetas extra con escritura</span>
        <span class="faint small">además de tu HOME; rutas absolutas</span>
      </div>
      {#each form.writable as _, i (i)}
        <div class="path-row">
          <input
            class={["input mono grow", { invalid: form.writable[i].trim() && !form.writable[i].trim().startsWith("/") }]}
            bind:value={form.writable[i]}
            placeholder="/mnt/datos"
            aria-label="Carpeta con escritura {i + 1}"
          />
          <button class="btn icon" title="Quitar" onclick={() => removePath(i)}>
            <Icon name="trash" size={14} />
          </button>
        </div>
      {:else}
        <p class="faint small">Ninguna: sólo el HOME tiene escritura.</p>
      {/each}
      {#if badPaths.length}
        <p class="err small">Las rutas tienen que ser absolutas (empezar con <span class="mono">/</span>).</p>
      {/if}
      <div>
        <button class="btn sm" onclick={addPath}><Icon name="plus" size={13} /> Agregar carpeta</button>
      </div>
    </div>
  </SettingsSection>

  <SettingsSection icon="globe" title="Red">
    {#snippet description()}
      Sólo para los comandos de la IA; el resto del servidor no cambia. El DNS necesita el aislamiento activado. Ninguno
      de los dos es infranqueable: un programa puede conectarse directo a una IP o ignorar el proxy.
    {/snippet}
    <div class={["net", { off: !form.isolate }]}>
      <label class="field">
        <span>DNS</span>
        <select class="input" bind:value={dnsMode}>
          <option value="quad9">Quad9 — bloquea dominios de malware (recomendado)</option>
          <option value="system">El del sistema</option>
          <option value="custom">Propio</option>
        </select>
      </label>
      {#if dnsMode === "custom"}
        <input class="input mono" bind:value={dnsText} placeholder="1.1.1.2, 1.0.0.2" aria-label="Servidores DNS propios" />
        <p class="faint small">Hasta 3 IPs, separadas por comas.</p>
      {:else if dnsMode === "quad9"}
        <p class="faint small mono">{QUAD9_DNS.join(" · ")}</p>
      {/if}
    </div>
    <label class="field">
      <span>Proxy <span class="faint small">opcional</span></span>
      <input class="input mono" bind:value={form.proxy} placeholder="http://127.0.0.1:3128" />
    </label>
    {#if form.proxy.trim()}
      <label class="field">
        <span>Sin proxy para</span>
        <input class="input mono" bind:value={form.noProxy} placeholder="localhost,127.0.0.1,::1" />
      </label>
      <p class="faint small">
        Se pasa en <span class="mono">HTTP_PROXY</span>, <span class="mono">HTTPS_PROXY</span> y
        <span class="mono">ALL_PROXY</span>: lo respetan curl, wget, pip, npm, git por https y apt.
      </p>
    {/if}
  </SettingsSection>

  <SettingsSection icon="sliders" title="Límites de recursos">
    {#snippet description()}
      Protegen al servidor: si un comando se descontrola no puede usar más de {formatGb(form!.memoryMaxMb)} de memoria (lo
      matan en vez de colgar el servidor) ni más del {form!.cpuPercent} % del procesador, ni pasar de
      {Number(form!.tasksMax).toLocaleString("es-AR")} procesos. Además, cada comando tiene el tiempo máximo de
      <button class="link" onclick={() => (app.settingsTab = "tools")}>Comandos de la IA</button>
      ({chat.settings?.tools.timeoutSecs ?? 60} s).
    {/snippet}
    <label class="switch">
      <input type="checkbox" bind:checked={form.limits} />
      <span>Limitar recursos</span>
    </label>
    {#if limitsBroken}
      <p class="warn-box">
        <Icon name="alert" size={14} />
        <span>
          El worker no tiene <span class="mono">systemd-run</span> con un manager de usuario: los comandos van a fallar
          hasta que esté disponible o desactives esta opción.
        </span>
      </p>
    {/if}

    <div class={["limits", { off: !form.limits }]}>
      <div class="limit">
        <div class="limit-head">
          <span>Memoria máxima</span>
          <span class="value">
            <input
              class="input mono num"
              type="number"
              min="0.5"
              max={memMax}
              step="0.5"
              bind:value={() => form!.memoryMaxMb / 1024, (v) => (form!.memoryMaxMb = Math.round(Number(v) * 1024))}
              aria-label="Memoria máxima en GB"
            />
            <span class="faint">GB de {nf(totalGb)} GB</span>
          </span>
        </div>
        <input
          type="range"
          min="0.5"
          max={memMax}
          step="0.5"
          bind:value={() => form!.memoryMaxMb / 1024, (v) => (form!.memoryMaxMb = Math.round(Number(v) * 1024))}
          aria-label="Memoria máxima"
        />
        <p class="faint small">Incluye todos los procesos hijos y no usa swap: al pasarse, el comando muere.</p>
      </div>

      <div class="limit">
        <div class="limit-head">
          <span>CPU</span>
          <span class="value">
            <strong class="mono">{form.cpuPercent} %</strong>
            {#if cores != null && status}
              <span class="faint">≈ {nf(cores)} de {status.cpus} {status.cpus === 1 ? "núcleo" : "núcleos"}</span>
            {/if}
          </span>
        </div>
        <input type="range" min="10" max="100" step="5" bind:value={form.cpuPercent} aria-label="Tope de CPU" />
        <p class="faint small">Porcentaje del procesador entero (todos los núcleos). Además corre con menos prioridad que el resto.</p>
      </div>

      <div class="limit">
        <div class="limit-head">
          <span>Procesos como máximo</span>
          <span class="value">
            <input
              class="input mono num wide"
              type="number"
              min="64"
              max="32768"
              step="64"
              bind:value={form.tasksMax}
              aria-label="Procesos como máximo"
            />
          </span>
        </div>
        <p class="faint small">Procesos e hilos simultáneos (entre 64 y 32768). Frena las bombas de procesos.</p>
      </div>
      {#if rangeError}<p class="err small">{rangeError}</p>{/if}
    </div>
  </SettingsSection>

  <div class="actions">
    {#if dirty}<button class="btn" onclick={() => saved && load(norm(saved))}>Descartar</button>{/if}
    <button class="btn primary" onclick={save} disabled={!dirty || saving || badPaths.length > 0 || !!rangeError}>
      {#if saving}<Icon name="loader" size={14} class="spin" />{/if} Guardar
    </button>
  </div>
{/if}

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 10px;
    font-size: 13px;
  }
  .net {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: 6px;
  }
  .net.off {
    opacity: 0.55;
  }
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .facts {
    display: grid;
    grid-template-columns: 100px minmax(0, 1fr);
    gap: 7px 12px;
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
  .facts :global(svg) {
    vertical-align: -2px;
  }
  .ok {
    color: var(--accent);
  }
  .bad {
    color: var(--danger);
  }
  .err {
    color: var(--danger);
    margin: 0;
  }
  .err :global(svg) {
    vertical-align: -2px;
  }
  .test-error {
    margin: 10px 0 0;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 12px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 180px;
    overflow: auto;
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    margin-top: 12px;
  }
  .switch {
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-weight: 500;
  }
  .switch input {
    width: 16px;
    height: 16px;
  }
  .warn-box {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    margin: 12px 0 0;
    padding: 10px 12px;
    border-radius: var(--radius-sm);
    background: var(--warn-soft);
    color: var(--warn);
    font-size: 13px;
    line-height: 1.5;
  }
  .warn-box :global(svg) {
    flex-shrink: 0;
    margin-top: 3px;
  }
  .off {
    opacity: 0.55;
  }
  .paths {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-top: 16px;
  }
  .paths p {
    margin: 0;
  }
  .paths-head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px 8px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .path-row {
    display: flex;
    gap: 6px;
  }
  .grow {
    flex: 1;
    min-width: 0;
  }
  .input.invalid {
    border-color: var(--danger);
  }
  .limits {
    display: flex;
    flex-direction: column;
    gap: 18px;
    margin-top: 16px;
  }
  .limit p {
    margin: 4px 0 0;
  }
  .limit-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 12px;
    font-size: 13px;
    color: var(--text-dim);
  }
  .value {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }
  .value strong {
    color: var(--text);
  }
  .num {
    width: 80px;
    height: 30px;
  }
  .num.wide {
    width: 100px;
  }
  input[type="range"] {
    width: 100%;
    margin: 10px 0 2px;
  }
  .link {
    all: unset;
    color: var(--accent);
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
