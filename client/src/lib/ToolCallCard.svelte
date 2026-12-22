<script lang="ts">
  import Icon from "./Icon.svelte";
  import type { ToolCallRecord } from "./types";

  let { call }: { call: ToolCallRecord } = $props();

  const RISK = ["solo lectura", "cambios menores", "cambios significativos", "peligroso"];

  let d = $derived(call.decision);
  let r = $derived(call.result);
  let running = $derived(!!d?.approved && !r);
  let evaluating = $derived(d?.by === "pending");
  let flags = $derived(d?.flags ?? []);
  let failed = $derived(!!r && (r.exitCode !== 0 || r.timedOut || r.cancelled));
  let open = $state(false);

  let status = $derived.by((): { text: string; kind: string } => {
    if (!d) return { text: "pedido", kind: "" };
    if (evaluating) return { text: "evaluando…", kind: "" };
    if (!d.approved) {
      const why: Record<string, string> = {
        judge: "bloqueado por el juez",
        blocked: "bloqueado",
        user: "rechazado por vos",
        timeout: "nadie lo aprobó a tiempo",
        cancelled: "cancelado",
        invalid: "inválido",
      };
      return { text: why[d.by] ?? "no ejecutado", kind: "danger" };
    }
    if (running) return { text: "ejecutando…", kind: "info" };
    if (r?.timedOut) return { text: "se cortó por tiempo", kind: "danger" };
    if (r?.cancelled) return { text: "cancelado", kind: "danger" };
    return {
      text: `exit ${r?.exitCode ?? "?"}`,
      kind: failed ? "danger" : "accent",
    };
  });

  /** Quién lo dejó correr (sólo si se aprobó). */
  const APPROVED_BY: Partial<Record<string, string>> = {
    screen: "sin riesgos detectados",
    judge: "aprobado por el juez",
    auto: "aprobado solo",
    user: "aprobado por vos",
  };
  let approvedBy = $derived(d?.approved ? (APPROVED_BY[d.by] ?? null) : null);
  // Bloqueado o rechazado (no se ejecutó).
  let denied = $derived(!!d && !d.approved && d.by !== "pending");
  // En chats viejos la regla fija obligaba a preguntar; ahora bloquea.
  let ruleLabel = $derived(d?.by === "user" || d?.by === "timeout" ? "Regla fija" : "Regla absoluta");

  const MEMORY: Record<string, { label: string; arg: string }> = {
    remember: { label: "Guardó en la memoria", arg: "text" },
    recall: { label: "Buscó en la memoria", arg: "query" },
    forget: { label: "Olvidó un recuerdo", arg: "id" },
  };
  let memory = $derived(MEMORY[call.name] ?? null);
  let memoryArg = $derived.by(() => {
    if (!memory) return "";
    try {
      return String(JSON.parse(call.arguments)?.[memory.arg] ?? "");
    } catch {
      return "";
    }
  });

  function fmtMs(ms: number) {
    return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
  }
</script>

{#if memory}
  <div class="tool mem">
    <div class="head">
      <Icon name="brain" size={14} />
      <span class="mem-label">{memory.label}</span>
      {#if !call.output && d?.approved}<Icon name="loader" size={13} class="spin" />{/if}
      {#if d && !d.approved && d.by !== "pending"}<span class="badge danger">{d.reason}</span>{/if}
    </div>
    {#if memoryArg}<p class="mem-arg">{memoryArg}</p>{/if}
    {#if call.output}
      <button class="toggle faint" onclick={() => (open = !open)}>
        <Icon name="chevron" size={12} class={open ? "rot" : ""} />
        {open ? "Ocultar resultado" : "Ver resultado"}
      </button>
      {#if open}<pre>{call.output}</pre>{/if}
    {/if}
  </div>
{:else}
<div class={["tool", { denied }]}>
  <div class="head">
    <Icon name="terminal" size={14} />
    <code class="cmd">{call.command ?? call.name}</code>
    {#if evaluating || running}<Icon name="loader" size={13} class="spin" />{/if}
    <span class={["badge", status.kind]}>{status.text}</span>
  </div>

  <div class="meta">
    {#if call.cwd}<span class="mono faint">{call.cwd}</span>{/if}
    {#if approvedBy}
      <span class="faint" title={d?.reason || undefined}>· {approvedBy}</span>
    {/if}
    {#if d?.risk}
      <span class="faint" title={`Probabilidades: ${d.risk.probabilities.map((p, i) => `${RISK[i]} ${(p * 100).toFixed(0)}%`).join(", ")}`}>
        · riesgo: <strong class={`risk risk-${d.risk.level}`}>{RISK[d.risk.level]}</strong>
        {#if d.risk.onTask != null}· relevancia {(d.risk.onTask * 100).toFixed(0)}%{/if}
      </span>
    {/if}
    {#if r}<span class="faint">· {fmtMs(r.durationMs)}</span>{/if}
  </div>

  {#if flags.length}
    <div class="flags" title="Por qué lo marcó la lista de vigilancia">
      <Icon name="shield" size={11} />
      {#each flags as f}<span class="badge warn flag">{f}</span>{/each}
    </div>
  {/if}

  {#if d && denied}
    <p class="reason">
      <strong>No se ejecutó.</strong>
      {d.reason}
      {#if d.rule && !d.reason.includes(d.rule)}<span class="rule">{ruleLabel}: <span class="mono">{d.rule}</span></span>{/if}
    </p>
  {/if}

  {#if r}
    <button class="toggle faint" onclick={() => (open = !open)}>
      <Icon name="chevron" size={12} class={open ? "rot" : ""} />
      {open ? "Ocultar salida" : "Ver salida"}{r.truncated ? " (recortada)" : ""}
    </button>
    {#if open}
      <pre>{r.output || "(sin salida)"}</pre>
    {/if}
  {/if}
</div>
{/if}

<style>
  .tool {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--bg-input);
    padding: 8px 12px;
    margin: 8px 0;
    font-size: 13px;
  }
  .tool.denied {
    border-left: 2px solid var(--danger);
  }
  .tool.mem {
    background: transparent;
    border-style: dashed;
  }
  .mem-label {
    flex: 1;
    color: var(--text-dim);
    font-size: 12.5px;
  }
  .mem-arg {
    margin: 4px 0 0 22px;
    font-size: 13px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .head > :global(svg:first-child) {
    color: var(--text-faint);
    flex-shrink: 0;
  }
  .cmd {
    flex: 1;
    min-width: 0;
    font-family: var(--mono);
    font-size: 12.5px;
    white-space: pre-wrap;
    word-break: break-all;
  }
  .meta {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: 4px;
    font-size: 11.5px;
  }
  .risk-0,
  .risk-1 {
    color: var(--accent);
  }
  .risk-2 {
    color: var(--warn);
  }
  .risk-3 {
    color: var(--danger);
  }
  .reason {
    margin: 6px 0 0;
    font-size: 12.5px;
    color: var(--text-dim);
  }
  .reason strong {
    color: var(--danger);
    font-weight: 600;
  }
  .rule {
    display: block;
    margin-top: 2px;
    font-size: 11.5px;
    color: var(--text-faint);
  }
  .flags {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    margin-top: 6px;
  }
  .flags > :global(svg) {
    color: var(--warn);
  }
  .flag {
    height: 18px;
    font-size: 11px;
    padding: 0 6px;
  }
  .toggle {
    all: unset;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin-top: 6px;
    font-size: 12px;
    cursor: pointer;
  }
  .toggle :global(.rot) {
    transform: rotate(90deg);
  }
  pre {
    margin: 6px 0 0;
    max-height: 300px;
    overflow: auto;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--bg);
    border: 1px solid var(--border);
    font-family: var(--mono);
    font-size: 11.5px;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-all;
  }
</style>
