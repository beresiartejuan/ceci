<script lang="ts">
  import Icon from "./Icon.svelte";
  import { app } from "./store.svelte";
  import Markdown from "./Markdown.svelte";
  import type { ToolCallRecord } from "./types";

  let { call }: { call: ToolCallRecord } = $props();

  const RISK = ["solo lectura", "cambios menores", "cambios significativos", "peligroso"];

  let d = $derived(call.decision);
  let r = $derived(call.result);
  /**
   * Tareas en segundo plano (`delegate_task`, `start_process`): pasan por el
   * juez como los comandos, pero su resultado es texto (`output`).
   */
  const LAUNCH: Record<string, { icon: string; label: string; input: string; mono: boolean }> = {
    delegate_task: { icon: "layers", label: "Le delegó a pi", input: "prompt", mono: false },
    start_process: { icon: "layers", label: "Arrancó en segundo plano", input: "command", mono: true },
  };
  let launch = $derived(LAUNCH[call.name] ?? null);
  let finished = $derived(launch ? !!call.output : !!r);
  let running = $derived(!!d?.approved && !finished);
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
    if (running) return { text: launch ? "lanzando…" : "ejecutando…", kind: "info" };
    if (launch) return outputFailed ? { text: "no se lanzó", kind: "danger" } : { text: "en segundo plano", kind: "accent" };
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

  /**
   * Herramientas internas (no son comandos): se muestran como una línea con lo
   * que hizo. `arg` es el argumento que se muestra; `inline` lo pone en la misma
   * línea (en mono), si no va debajo.
   */
  interface Internal {
    icon: string;
    label: string;
    arg?: string;
    inline?: boolean;
    mono?: boolean;
  }
  const INTERNAL: Record<string, Internal> = {
    remember: { icon: "brain", label: "Guardó en la memoria", arg: "text" },
    recall: { icon: "brain", label: "Buscó en la memoria", arg: "query" },
    forget: { icon: "brain", label: "Olvidó un recuerdo", arg: "id" },
    read_skill: { icon: "book", label: "Leyó la skill", arg: "name", inline: true },
    save_skill: { icon: "book", label: "Guardó la skill", arg: "name", inline: true },
    delete_skill: { icon: "book", label: "Borró la skill", arg: "name", inline: true },
    web_search: { icon: "globe", label: "Buscó en internet", arg: "query" },
    read_page: { icon: "globe", label: "Leyó una página", arg: "url", mono: true },
    create_routine: { icon: "clock", label: "Creó la rutina", arg: "name", inline: true },
    list_routines: { icon: "clock", label: "Revisó las rutinas" },
    update_routine: { icon: "clock", label: "Cambió la rutina", arg: "name", inline: true },
    delete_routine: { icon: "clock", label: "Borró una rutina" },
    list_tasks: { icon: "layers", label: "Revisó las tareas en segundo plano" },
    task_status: { icon: "layers", label: "Miró cómo va la tarea", arg: "id", inline: true },
    cancel_task: { icon: "layers", label: "Canceló la tarea", arg: "id", inline: true },
  };
  let internal = $derived(INTERNAL[call.name] ?? null);
  let args = $derived.by((): Record<string, unknown> => {
    try {
      const v = JSON.parse(call.arguments);
      return v && typeof v === "object" ? v : {};
    } catch {
      return {};
    }
  });
  const str = (v: unknown) => (typeof v === "string" ? v.trim() : v == null ? "" : String(v));
  let internalArg = $derived(internal?.arg ? str(args[internal.arg]) : "");
  /** Lo que escribió en la skill (sólo `save_skill`). */
  let skillDescription = $derived(call.name === "save_skill" ? str(args.description) : "");
  let skillContent = $derived(call.name === "save_skill" ? str(args.content) : "");
  let outputFailed = $derived(!!call.output && /^error\b/i.test(call.output.trim()));
  let launchTitle = $derived(launch ? str(args.title) : "");
  let launchInput = $derived(launch ? str(args[launch.input]) : "");
  let launchCwd = $derived(launch ? call.cwd || str(args.cwd) : "");
  let launchTimeout = $derived(launch ? Number(args.timeout_minutes) || null : null);
  let showContent = $state(false);

  function fmtMs(ms: number) {
    return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
  }
</script>

{#if internal}
  <div class="tool mem">
    <div class="head">
      <Icon name={internal.icon} size={14} />
      <span class="mem-label">
        {internal.label}
        {#if internal.inline && internalArg}<code class="inline-arg">{internalArg}</code>{/if}
      </span>
      {#if !call.output && d?.approved}<Icon name="loader" size={13} class="spin" />{/if}
      {#if d && !d.approved && d.by !== "pending"}<span class="badge danger">{d.reason}</span>{/if}
      {#if outputFailed}<span class="badge danger">falló</span>{/if}
    </div>
    {#if internalArg && !internal.inline}<p class={["mem-arg", { mono: internal.mono }]}>{internalArg}</p>{/if}
    {#if skillDescription}<p class="mem-arg faint">{skillDescription}</p>{/if}
    {#if skillContent}
      <button class="toggle faint" onclick={() => (showContent = !showContent)}>
        <Icon name="chevron" size={12} class={showContent ? "rot" : ""} />
        {showContent ? "Ocultar contenido" : "Ver contenido"}
      </button>
      {#if showContent}<div class="skill-md"><Markdown source={skillContent} /></div>{/if}
    {/if}
    {#if call.output}
      {#if outputFailed}
        <pre>{call.output}</pre>
      {:else}
        <button class="toggle faint" onclick={() => (open = !open)}>
          <Icon name="chevron" size={12} class={open ? "rot" : ""} />
          {open ? "Ocultar resultado" : "Ver resultado"}
        </button>
        {#if open}<pre>{call.output}</pre>{/if}
      {/if}
    {/if}
  </div>
{:else}
<div class={["tool", { denied }]}>
  <div class="head">
    {#if launch}
      <Icon name={launch.icon} size={14} />
      <span class="launch-label">
        {launch.label}
        {#if launchTitle}<strong>«{launchTitle}»</strong>{/if}
      </span>
    {:else}
      <Icon name="terminal" size={14} />
      <code class="cmd">{call.command ?? call.name}</code>
    {/if}
    {#if evaluating || running}<Icon name="loader" size={13} class="spin" />{/if}
    <span class={["badge", status.kind]}>{status.text}</span>
  </div>

  {#if launch && launchInput}
    <p class={["launch-input", { mono: launch.mono }]}>{launchInput}</p>
  {/if}

  <div class="meta">
    {#if launch ? launchCwd : call.cwd}<span class="mono faint">{launch ? launchCwd : call.cwd}</span>{/if}
    {#if launchTimeout}<span class="faint">· hasta {launchTimeout} min</span>{/if}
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

  {#if launch && call.output}
    <div class="launch-actions">
      <button class="toggle faint" onclick={() => (open = !open)}>
        <Icon name="chevron" size={12} class={open ? "rot" : ""} />
        {open ? "Ocultar respuesta" : "Ver respuesta"}
      </button>
      {#if !outputFailed}
        <button class="toggle link" onclick={() => (app.view = "tasks")}>
          <Icon name="layers" size={12} /> Ver en Tareas
        </button>
      {/if}
    </div>
    {#if open}<pre>{call.output}</pre>{/if}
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
  .mem-label {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .inline-arg {
    margin-left: 2px;
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-input);
    border: 1px solid var(--border);
    font-family: var(--mono);
    font-size: 11.5px;
    color: var(--text);
  }
  .mem-arg {
    margin: 4px 0 0 22px;
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .mem-arg.mono {
    font-family: var(--mono);
    font-size: 12px;
    word-break: break-all;
  }
  .mem .toggle,
  .mem pre,
  .skill-md {
    margin-left: 22px;
  }
  .skill-md {
    margin-top: 6px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--bg);
    border: 1px solid var(--border);
    font-size: 13px;
    max-height: 360px;
    overflow: auto;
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
  .launch-label {
    flex: 1;
    min-width: 0;
    font-size: 13px;
    color: var(--text-dim);
    overflow-wrap: anywhere;
  }
  .launch-label strong {
    color: var(--text);
    font-weight: 600;
  }
  .launch-input {
    margin: 6px 0 0 22px;
    font-size: 12.5px;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 160px;
    overflow: auto;
  }
  .launch-input.mono {
    font-family: var(--mono);
    font-size: 12px;
    word-break: break-all;
  }
  .launch-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 14px;
  }
  .toggle.link {
    color: var(--accent);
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
