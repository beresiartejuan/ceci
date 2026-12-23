<script lang="ts">
  // Lanzar una tarea en segundo plano desde la app (diálogo modal).
  import { untrack } from "svelte";
  import { app } from "./store.svelte";
  import { chat } from "./chat.svelte";
  import { api } from "./api";
  import { errorMessage } from "./format";
  import Icon from "./Icon.svelte";
  import { tasks, shortPath } from "./tasks.svelte";
  import { DEFAULT_TASK_SETTINGS, type Task, type TaskKind } from "./types";

  let { onclose, onstarted }: { onclose: () => void; onstarted: (t: Task) => void } = $props();

  let settings = $derived({ ...DEFAULT_TASK_SETTINGS, ...chat.settings?.tools.tasks });

  let kind = $state<TaskKind>("pi");
  let title = $state("");
  let input = $state("");
  let cwd = $state(untrack(() => chat.settings?.tools.defaultCwd ?? ""));
  let timeout = $state(untrack(() => settings.defaultTimeoutMinutes));
  let saving = $state(false);
  let error = $state<string | null>(null);
  let titleInput = $state<HTMLInputElement | null>(null);

  $effect(() => {
    titleInput?.focus();
  });

  // Estado de pi (para avisar antes de lanzar) y repos locales para elegir carpeta.
  $effect(() => {
    if (app.connected)
      untrack(() => {
        tasks.refreshPi();
        if (!app.repos.length) app.refreshRepos();
      });
  });

  let repos = $derived([...app.repos].sort((a, b) => a.path.localeCompare(b.path)));
  let piBlocked = $derived(kind === "pi" && !!tasks.pi && !tasks.pi.ready);
  let timeoutOk = $derived(Number.isInteger(timeout) && timeout >= 1 && timeout <= settings.maxTimeoutMinutes);
  let canSave = $derived(!!title.trim() && !!input.trim() && !!cwd.trim() && timeoutOk && !saving && !piBlocked && !!app.connected);

  async function save() {
    if (!canSave) return;
    saving = true;
    error = null;
    try {
      const t = await api.startTask({ kind, title: title.trim(), input: input.trim(), cwd: cwd.trim(), timeoutMinutes: timeout });
      onstarted(t);
    } catch (e) {
      error = errorMessage(e);
    } finally {
      saving = false;
    }
  }

  function openSettings() {
    onclose();
    app.openSettings("tasks");
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Escape" && !saving) onclose();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div class="overlay" onclick={() => !saving && onclose()}>
  <div class="dialog card" role="dialog" aria-label="Nueva tarea" tabindex="-1" onclick={(e) => e.stopPropagation()}>
    <h3><Icon name="layers" size={18} /> Nueva tarea</h3>

    <form onsubmit={(e) => { e.preventDefault(); save(); }}>
      <div class="field">
        <span class="label">Qué tipo</span>
        <div class="tabs" role="tablist">
          <button type="button" role="tab" aria-selected={kind === "pi"} class={{ active: kind === "pi" }} onclick={() => (kind = "pi")}>
            <Icon name="sparkles" size={13} /> Delegar a pi
          </button>
          <button type="button" role="tab" aria-selected={kind === "command"} class={{ active: kind === "command" }} onclick={() => (kind = "command")}>
            <Icon name="terminal" size={13} /> Proceso
          </button>
        </div>
        <p class="faint small">
          {#if kind === "pi"}
            Un agente de código que trabaja solo en la carpeta: sólo puede escribir ahí y no ve tus claves.
          {:else}
            Un comando largo (build, script, pruebas…) que corre aislado, con los mismos límites que los comandos de la IA.
          {/if}
        </p>
      </div>

      {#if kind === "pi" && tasks.pi && !tasks.pi.ready}
        <div class="notice err">
          <Icon name="alert" size={14} />
          <span>
            pi no está listo{tasks.pi.problem ? `: ${tasks.pi.problem}` : "."}
            <button type="button" class="link" onclick={openSettings}>Ir a Tareas y pi</button>
          </span>
        </div>
      {:else if kind === "pi" && tasks.piError}
        <div class="notice err"><Icon name="alert" size={14} /> <span>No se pudo ver el estado de pi: {tasks.piError}</span></div>
      {/if}

      <label>
        <span>Título</span>
        <input bind:this={titleInput} class="input" bind:value={title} maxlength="80" placeholder={kind === "pi" ? "Agregar tests al parser" : "Build de release"} />
      </label>

      <label>
        <span>{kind === "pi" ? "Qué tiene que hacer" : "Comando"}</span>
        <textarea
          class={["input area", { mono: kind === "command" }]}
          bind:value={input}
          rows={kind === "pi" ? 5 : 3}
          spellcheck={kind === "pi"}
          placeholder={kind === "pi"
            ? "Agregá tests para src/parser.rs cubriendo los casos de error y corré cargo test hasta que pasen."
            : "cargo build --release"}
        ></textarea>
      </label>

      <label>
        <span>Carpeta</span>
        <input class="input mono" bind:value={cwd} placeholder="~/code/mi-repo" spellcheck="false" autocomplete="off" />
      </label>
      {#if repos.length}
        <select
          class="input repo-pick"
          aria-label="Elegir un repo local"
          value=""
          onchange={(e) => {
            const v = (e.target as HTMLSelectElement).value;
            if (v) cwd = v;
            (e.target as HTMLSelectElement).value = "";
          }}
        >
          <option value="">Elegir un repo local…</option>
          {#each repos as r (r.path)}<option value={r.path}>{r.owner}/{r.name} · {shortPath(r.path)}</option>{/each}
        </select>
      {/if}

      <label class="inline">
        <span>Tiempo máximo</span>
        <input class="input num" type="number" min="1" max={settings.maxTimeoutMinutes} bind:value={timeout} />
        <span class="faint">minutos (hasta {settings.maxTimeoutMinutes})</span>
      </label>

      <p class="faint small">
        Antes de arrancar la revisa el juez, igual que los comandos de {chat.agentName}. Te avisa en el chat cuando termina.
      </p>

      {#if error}<p class="err small"><Icon name="alert" size={13} /> {error}</p>{/if}

      <div class="dialog-actions">
        <button type="button" class="btn" onclick={onclose} disabled={saving}>Cancelar</button>
        <button class="btn primary" disabled={!canSave}>
          <Icon name={saving ? "loader" : "play"} size={13} class={saving ? "spin" : ""} />
          Lanzar
        </button>
      </div>
    </form>
  </div>
</div>

<style>
  .overlay {
    position: fixed;
    inset: 0;
    display: grid;
    place-items: center;
    z-index: 50;
  }
  .dialog {
    width: min(560px, 94vw);
    max-height: 92vh;
    overflow-y: auto;
    padding: 22px;
    box-shadow: var(--shadow);
  }
  h3 {
    margin: 0 0 14px;
    display: flex;
    align-items: center;
    gap: 8px;
  }
  h3 :global(svg) {
    color: var(--accent);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  label,
  .field {
    display: flex;
    flex-direction: column;
    gap: 5px;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  label.inline {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font: inherit;
    line-height: 1.5;
  }
  .area.mono {
    font-family: var(--mono);
    font-size: 12.5px;
  }
  .repo-pick {
    margin-top: -4px;
  }
  .num {
    width: 80px;
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    width: fit-content;
  }
  .tabs button {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 5px 12px;
    border-radius: var(--radius-sm);
    font-size: 13px;
    color: var(--text-dim);
    cursor: pointer;
  }
  .tabs button:hover {
    color: var(--text);
  }
  .tabs button.active {
    background: var(--accent-soft);
    color: var(--accent);
  }
  .tabs button:focus-visible {
    outline: 2px solid var(--accent);
  }
  .notice {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    font-size: 12.5px;
    line-height: 1.5;
  }
  .notice :global(svg) {
    flex-shrink: 0;
    margin-top: 3px;
  }
  .link {
    all: unset;
    margin-left: 4px;
    color: var(--accent);
    cursor: pointer;
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .link:focus-visible {
    outline: 2px solid var(--accent);
  }
  .small {
    margin: 0;
    font-size: 12px;
    line-height: 1.5;
  }
  .err {
    color: var(--danger);
    overflow-wrap: anywhere;
  }
  .dialog-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 6px;
  }
</style>
