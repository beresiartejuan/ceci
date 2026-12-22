<script lang="ts">
  // Seguridad: escaneo manual del worker (relevamiento + análisis del agente de seguridad).
  import { untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { security } from "./security.svelte";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import SecurityHistory from "./SecurityHistory.svelte";
  import SecurityScanView from "./SecurityScanView.svelte";

  let analyze = $state(true);
  let startError = $state<string | null>(null);

  $effect(() => {
    if (app.connected && !security.loaded) untrack(() => security.refreshList());
  });

  // Si no hay nada abierto (o se borró), se abre el que corre o el más reciente.
  $effect(() => {
    const id = security.selectedId;
    if (id && (security.scans[id] || security.list.some((s) => s.id === id))) return;
    const pick = security.running ?? security.list[0] ?? null;
    untrack(() => security.select(pick?.id ?? null));
  });

  let busy = $derived(!!security.running || security.starting);

  async function start() {
    startError = null;
    try {
      await security.start(analyze);
    } catch (e) {
      startError = errorMessage(e);
      app.toast("error", startError);
    }
  }
</script>

<header class="page-head head">
  <div class="head-text">
    <h1>Seguridad</h1>
    <p class="dim intro">
      Revisá qué tan expuesta está la máquina del worker en dos fases. Primero un <strong>relevamiento</strong> sin IA
      (unos 2–3 minutos): CPU y memoria, procesos, la red fotografiada tres veces con un minuto de diferencia, usuarios,
      SSH, arranque, paquetes, kernel y permisos. Después, el <strong>análisis</strong>: un agente de seguridad aparte
      interpreta todo, hace sus propias pruebas de sólo lectura y te deja un informe con prioridades. No se cambia nada
      en la máquina.
    </p>
    <p class="manual faint">
      <Icon name="lock" size={12} /> Sólo corre cuando lo lanzás vos: ni {chat.agentName} ni las rutinas pueden dispararlo.
    </p>
  </div>
  <div class="start">
    <div class="start-row">
      <button
        class="btn icon"
        title="Actualizar"
        onclick={() => security.resync()}
        disabled={security.listLoading || !app.connected}
      >
        <Icon name="refresh" size={14} class={security.listLoading ? "spin" : ""} />
      </button>
      <button class="btn primary" onclick={start} disabled={busy || !app.connected}>
        {#if security.starting}
          <Icon name="loader" size={14} class="spin" />
        {:else}
          <Icon name="shield" size={14} />
        {/if}
        Escanear ahora
      </button>
    </div>
    <label class="toggle" title="Si lo desmarcás, sólo se hace el relevamiento (lo podés analizar después)">
      <input type="checkbox" bind:checked={analyze} disabled={busy} /> Analizar con IA al terminar
    </label>
    {#if security.running}<span class="faint small">Ya hay un escaneo en curso.</span>{/if}
  </div>
</header>

{#if startError}
  <div class="start-error">
    <Icon name="alert" size={14} />
    <span>{startError}</span>
    <button class="btn ghost sm icon" title="Cerrar" onclick={() => (startError = null)}><Icon name="x" size={13} /></button>
  </div>
{/if}

{#if security.listError && !security.list.length}
  <div class="empty card">
    <Icon name="alert" size={36} />
    <h3>No se pudieron leer los escaneos</h3>
    <p>{security.listError}</p>
  </div>
{:else if security.loaded && !security.list.length && !security.selected}
  <div class="empty card">
    <Icon name="shield" size={36} />
    <h3>Todavía no escaneaste el worker</h3>
    <p>
      Tocá <strong>Escanear ahora</strong> para relevar la máquina. Mientras tanto podés seguir usando la app: el progreso
      se ve acá y te avisamos cuando termine.
    </p>
  </div>
{:else if !security.loaded}
  <div class="empty"><Icon name="loader" size={24} class="spin" /></div>
{:else}
  <div class="layout">
    <SecurityHistory />
    <div class="detail">
      {#if security.selected}
        {#key security.selected.id}
          <SecurityScanView scan={security.selected} />
        {/key}
      {:else if security.scanError}
        <div class="empty card">
          <Icon name="alert" size={32} />
          <h3>No se pudo abrir el escaneo</h3>
          <p>{security.scanError}</p>
          {#if security.selectedId}
            {const id = $derived(security.selectedId)}
            <button class="btn sm" onclick={() => security.fetchScan(id)}><Icon name="refresh" size={13} /> Reintentar</button>
          {/if}
        </div>
      {:else}
        <div class="empty"><Icon name="loader" size={24} class="spin" /></div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .head {
    flex-wrap: wrap;
  }
  .head-text {
    flex: 1 1 420px;
    min-width: 0;
  }
  .intro {
    max-width: 700px;
    line-height: 1.55;
  }
  .manual {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
  }
  .start {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 8px;
    flex-shrink: 0;
  }
  .start-row {
    display: flex;
    gap: 8px;
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 13px;
    color: var(--text-dim);
    cursor: pointer;
  }
  .small {
    font-size: 12px;
  }
  .start-error {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 8px 8px 14px;
    margin-bottom: 16px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 13px;
  }
  .start-error span {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(220px, 270px) minmax(0, 1fr);
    gap: 16px;
    align-items: start;
  }
  .detail {
    min-width: 0;
  }
  @media (max-width: 1050px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
