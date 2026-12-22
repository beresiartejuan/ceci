<script lang="ts">
  import { app } from "./store.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";

  let { onclose }: { onclose: () => void } = $props();

  // La contraseña sólo vive en este campo mientras el diálogo está abierto:
  // se manda una vez al worker y se borra, pase lo que pase.
  let password = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);
  let input = $state<HTMLInputElement | null>(null);
  let powerOffRoutines = $derived(
    app.routines.filter((r) => r.enabled && r.trigger.type === "event" && r.trigger.event === "powerOff").length,
  );

  $effect(() => {
    input?.focus();
  });

  function close() {
    password = "";
    onclose();
  }

  async function submit() {
    if (!password || busy) return;
    busy = true;
    error = null;
    const pw = password;
    password = "";
    try {
      await api.workerPoweroff(pw);
      app.toast("ok", `Apagando ${app.status?.hostname ?? "el worker"}…`);
      close();
    } catch (e) {
      error = errorMessage(e);
      input?.focus();
    } finally {
      busy = false;
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && !busy) close();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={() => !busy && close()}>
  <div class="dialog card" role="dialog" tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <h3><Icon name="power" size={18} /> ¿Apagar {app.status?.hostname ?? "el worker"}?</h3>
    <p class="dim">
      Se ejecuta <span class="mono">sudo poweroff</span> en el worker. Para volver a prenderlo vas a tener que hacerlo a
      mano.
    </p>
    <p class="faint small">
      <Icon name="clock" size={12} />
      {#if powerOffRoutines}
        Antes de apagarse corre{powerOffRoutines === 1 ? "" : "n"} {powerOffRoutines === 1 ? "tu rutina" : `tus ${powerOffRoutines} rutinas`}
        «al apagar el servidor» (hasta ~3 minutos); el resultado queda en el chat.
      {:else}
        Si tenés rutinas «al apagar el servidor», corren primero (hasta ~3 minutos) y después se apaga.
      {/if}
    </p>
    <form onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <label>
        <span>Contraseña de sudo del worker</span>
        <input
          bind:this={input}
          class="input"
          type="password"
          autocomplete="off"
          spellcheck="false"
          bind:value={password}
          disabled={busy}
        />
      </label>
      <p class="faint small">
        <Icon name="lock" size={12} /> No se guarda en ningún lado: viaja por Tailscale en este pedido, se le pasa a sudo
        por stdin y se borra.
      </p>
      {#if busy && powerOffRoutines}
        <p class="faint small"><Icon name="loader" size={12} class="spin" /> Esperando que terminen las rutinas de apagado…</p>
      {/if}
      {#if error}<p class="err small"><Icon name="alert" size={13} /> {error}</p>{/if}
      <div class="dialog-actions">
        <button type="button" class="btn" onclick={close} disabled={busy}>Cancelar</button>
        <button class="btn solid-danger" disabled={!password || busy}>
          <Icon name={busy ? "loader" : "power"} size={14} class={busy ? "spin" : ""} /> Apagar
        </button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    background: var(--overlay);
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dialog {
    width: min(440px, 92vw);
    padding: 22px;
    box-shadow: var(--shadow);
  }
  h3 {
    margin: 0 0 8px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  h3 :global(svg) {
    color: var(--danger);
  }
  p {
    margin: 0 0 12px;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
    margin-bottom: 8px;
  }
  .small {
    font-size: 12px;
    line-height: 1.5;
  }
  .small :global(svg) {
    vertical-align: -2px;
  }
  .err {
    color: var(--danger);
  }
  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 16px;
  }
</style>
