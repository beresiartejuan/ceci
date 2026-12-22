<script lang="ts">
  // Progreso de un escaneo en curso: fases, pasos, fotos de la red y pruebas del agente en vivo.
  import { formatDuration, STEP_LABEL } from "./securityUi";
  import Icon from "./Icon.svelte";
  import ToolCallCard from "./ToolCallCard.svelte";
  import type { SecurityScan, StepState } from "./types";

  let { scan }: { scan: SecurityScan } = $props();

  const NET_GAP_MS = 60_000;

  let now = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(t);
  });

  let analyzing = $derived(scan.status === "analyzing");
  let analysis = $derived(scan.analysis ?? null);
  let finished = $derived(scan.steps.filter((s) => s.state !== "pending" && s.state !== "running").length);
  let percent = $derived(scan.steps.length ? Math.round((finished / scan.steps.length) * 100) : 0);

  /** Cuándo toca la próxima foto de la red (si se sabe). */
  let nextShot = $derived.by(() => {
    if (analyzing) return null;
    const net = scan.steps.filter((s) => s.key.startsWith("network-"));
    const done = net.filter((s) => s.state !== "pending" && s.state !== "running").length;
    const next = net.find((s) => s.state === "pending" || s.state === "running");
    if (!next || done === 0) return null;
    const shots = scan.data.network?.snapshots ?? [];
    const last = shots.at(-1)?.at;
    return { label: next.label, n: done + 1, total: net.length, at: last ? last + NET_GAP_MS : null };
  });

  let phase2Since = $derived(analysis?.startedAt ?? null);

  const ICON: Record<StepState, string> = {
    pending: "circle",
    running: "loader",
    done: "check",
    skipped: "minus",
    failed: "x",
  };
</script>

<section class="card progress-card">
  <div class="phases">
    <div class={["phase", analyzing ? "done" : "active"]}>
      <span class="num">{#if analyzing}<Icon name="check" size={12} />{:else}1{/if}</span>
      <div>
        <strong>Relevamiento</strong>
        <span class="faint">mecánico, sin IA</span>
      </div>
    </div>
    <span class="arrow"><Icon name="chevron" size={14} /></span>
    <div class={["phase", analyzing ? "active" : "todo"]}>
      <span class="num">2</span>
      <div>
        <strong>Análisis</strong>
        <span class="faint">agente de seguridad</span>
      </div>
    </div>
  </div>

  {#if !analyzing}
    <div class="bar-row">
      <div class="progress"><div style:width="{percent}%"></div></div>
      <span class="faint small">{finished}/{scan.steps.length} · lleva {formatDuration(now - scan.startedAt)} · suele tardar 2–3 min</span>
    </div>

    {#if nextShot}
      <p class="net-hint">
        <Icon name="clock" size={13} />
        {#if nextShot.at && nextShot.at > now}
          Foto {nextShot.n} de {nextShot.total} de la red en ~{formatDuration(nextShot.at - now)}.
        {:else}
          Sacando la foto {nextShot.n} de {nextShot.total} de la red…
        {/if}
        <span class="faint">Se sacan con un minuto de diferencia para ver qué aparece y qué se va.</span>
      </p>
    {/if}

    <ol class="steps">
      {#each scan.steps as s (s.key)}
        <li class={s.state} title={STEP_LABEL[s.state]}>
          <span class="st"><Icon name={ICON[s.state]} size={13} class={s.state === "running" ? "spin" : ""} /></span>
          <span class="label">{s.label}</span>
          {#if s.note}<span class="note faint">{s.note}</span>{/if}
        </li>
      {/each}
    </ol>
  {:else}
    <div class="bar-row">
      <div class="progress indeterminate"><div></div></div>
      <span class="faint small">
        {#if analysis}<span class="mono">{analysis.model}</span> ·{/if}
        {#if phase2Since}analizando hace {formatDuration(now - phase2Since)}{:else}arrancando…{/if}
      </span>
    </div>
    <p class="faint small agent-note">
      El agente de seguridad lee el relevamiento y hace sus propias pruebas de sólo lectura. Cada una pasa por el juez,
      igual que en el chat.
    </p>
    {#if analysis?.checks.length}
      <div class="checks">
        {#each analysis.checks as call (call.id)}
          <ToolCallCard {call} />
        {/each}
      </div>
    {/if}
  {/if}
</section>

<style>
  .progress-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding: 16px;
  }
  .phases {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 10px;
  }
  .phase {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 14px 8px 8px;
    border-radius: var(--radius);
    border: 1px solid var(--border);
  }
  .phase > div {
    display: flex;
    flex-direction: column;
    font-size: 12px;
  }
  .phase strong {
    font-size: 13.5px;
  }
  .num {
    width: 24px;
    height: 24px;
    display: grid;
    place-items: center;
    border-radius: 50%;
    font-size: 12px;
    font-weight: 700;
    background: var(--bg-hover);
    color: var(--text-faint);
  }
  .phase.active {
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  .phase.active .num {
    background: var(--accent-fill);
    color: var(--on-accent);
  }
  .phase.done .num {
    color: var(--accent);
    background: var(--accent-soft);
  }
  .phase.todo {
    opacity: 0.6;
  }
  .arrow {
    color: var(--text-faint);
    display: inline-flex;
  }
  .bar-row {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .small {
    font-size: 12px;
  }
  .net-hint {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    margin: 0;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    font-size: 13px;
  }
  .net-hint :global(svg) {
    color: var(--accent);
  }
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(250px, 1fr));
    gap: 4px 16px;
  }
  .steps li {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 2px 8px;
    padding: 4px 0;
    font-size: 13px;
    min-width: 0;
  }
  .st {
    display: inline-flex;
    align-self: center;
    color: var(--text-faint);
  }
  .label {
    flex: 1;
    min-width: 0;
  }
  .note {
    flex-basis: 100%;
    padding-left: 21px;
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  .pending .label {
    color: var(--text-faint);
  }
  .running .st,
  .running .label {
    color: var(--accent);
  }
  .done .st {
    color: var(--accent);
  }
  .skipped .st {
    color: var(--warn);
  }
  .failed .st,
  .failed .label {
    color: var(--danger);
  }
  .agent-note {
    margin: 0;
  }
  .checks {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
</style>
