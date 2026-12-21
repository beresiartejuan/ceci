<script lang="ts">
  import { app, jobLabel } from "./store.svelte";
  import Icon from "./Icon.svelte";

  let open = $state(false);
  let selected = $state<number | null>(null);

  let visible = $derived(app.jobs.filter((j) => j.kind.type !== "login" || j.state.type !== "running"));
  let running = $derived(app.runningJobs.length);
</script>

{#if visible.length}
  <div class={["jobs", { open }]}>
    <button class="head" onclick={() => (open = !open)}>
      {#if running}
        <Icon name="loader" size={14} class="spin" />
        <span>{running} operación{running === 1 ? "" : "es"} en curso</span>
      {:else}
        <Icon name="activity" size={14} />
        <span>Actividad</span>
      {/if}
      <span class="count">{visible.length}</span>
    </button>
    {#if open}
      <div class="body">
        {#each visible as job (job.id)}
          <div class="job">
            <button class="job-head" onclick={() => (selected = selected === job.id ? null : job.id)}>
              {#if job.state.type === "running"}
                <Icon name="loader" size={14} class="spin accent" />
              {:else if job.state.type === "succeeded"}
                <Icon name="check" size={14} class="accent" />
              {:else}
                <Icon name="x" size={14} class="danger" />
              {/if}
              <span class="label">{jobLabel(job)}</span>
              {#if job.state.type === "running" && job.progress != null}<span class="faint">{job.progress}%</span>{/if}
            </button>
            {#if job.state.type === "running"}
              <div class={["progress", { indeterminate: job.progress == null }]}>
                <div style="width: {job.progress ?? 0}%"></div>
              </div>
            {/if}
            {#if job.state.type === "failed"}
              <p class="error">{job.state.error}</p>
            {/if}
            {#if selected === job.id && job.log.length}
              <pre>{job.log.join("\n")}</pre>
            {/if}
          </div>
        {/each}
        {#if visible.length > running}
          <button class="btn ghost sm clear" onclick={() => app.clearFinishedJobs()}>Limpiar terminadas</button>
        {/if}
      </div>
    {/if}
  </div>
{/if}

<div class="toasts">
  {#each app.toasts as t (t.id)}
    <div class="toast {t.kind}">
      <Icon name={t.kind === "error" ? "alert" : "check"} size={15} />
      <span>{t.text}</span>
    </div>
  {/each}
</div>

<style>
  .jobs {
    position: fixed;
    right: 18px;
    bottom: 18px;
    width: 360px;
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius);
    box-shadow: var(--shadow);
    z-index: 30;
    overflow: hidden;
  }
  .head {
    all: unset;
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    box-sizing: border-box;
    padding: 10px 14px;
    cursor: pointer;
    font-weight: 600;
    font-size: 13px;
  }
  .count {
    margin-left: auto;
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 99px;
    background: var(--bg-hover);
    color: var(--text-dim);
  }
  .body {
    max-height: 50vh;
    overflow: auto;
    border-top: 1px solid var(--border);
    padding: 6px 0;
  }
  .job {
    padding: 8px 14px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .job-head {
    all: unset;
    display: flex;
    align-items: center;
    gap: 8px;
    cursor: pointer;
    font-size: 13px;
  }
  .label {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .job :global(.accent) {
    color: var(--accent);
  }
  .job :global(.danger) {
    color: var(--danger);
  }
  .error {
    margin: 0;
    font-size: 12px;
    color: var(--danger);
    word-break: break-word;
  }
  pre {
    margin: 0;
    max-height: 180px;
    overflow: auto;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    border: 1px solid var(--border);
    font-family: var(--mono);
    font-size: 11px;
    white-space: pre-wrap;
    word-break: break-all;
    color: var(--text-dim);
  }
  .clear {
    margin: 4px 10px;
  }
  .toasts {
    position: fixed;
    top: 16px;
    right: 18px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 60;
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    max-width: 380px;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    background: var(--bg-elev);
    border: 1px solid var(--border-strong);
    box-shadow: var(--shadow);
    font-size: 13px;
    animation: slide 0.18s ease-out;
    word-break: break-word;
  }
  .toast :global(svg) {
    flex-shrink: 0;
    margin-top: 2px;
  }
  .toast.ok :global(svg),
  .toast.info :global(svg) {
    color: var(--accent);
  }
  .toast.error {
    border-color: var(--danger);
  }
  .toast.error :global(svg) {
    color: var(--danger);
  }
  @keyframes slide {
    from {
      transform: translateY(-6px);
      opacity: 0;
    }
  }
</style>
