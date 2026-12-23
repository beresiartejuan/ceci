<script lang="ts">
  import { tick } from "svelte";
  import { app } from "./store.svelte";
  import { chat, splitThink } from "./chat.svelte";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import ToolCallCard from "./ToolCallCard.svelte";
  import RecalledMemories from "./RecalledMemories.svelte";
  import { STATE_LABEL, STATE_STYLE } from "./tasks.svelte";
  import type { ChatMessage } from "./types";

  let draft = $state("");
  let scroller = $state<HTMLDivElement | null>(null);
  let input = $state<HTMLTextAreaElement | null>(null);
  let stick = true; // seguir el final mientras llega la respuesta
  let confirmClear = $state(false);

  $effect(() => {
    if (chat.providerId) chat.loadModels(chat.providerId);
  });

  // Auto-scroll al final cuando cambian los mensajes o llega texto nuevo.
  $effect(() => {
    void chat.current?.messages.length;
    void chat.streaming?.content;
    void chat.streaming?.reasoning;
    if (stick) tick().then(() => scroller?.scrollTo({ top: scroller.scrollHeight }));
  });

  function onScroll() {
    if (!scroller) return;
    stick = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 80;
  }

  async function submit() {
    const text = draft;
    if (!text.trim()) return;
    draft = "";
    stick = true;
    const ok = await chat.send(text);
    if (!ok) draft = text;
    autosize();
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      submit();
    }
  }

  function autosize() {
    tick().then(() => {
      if (!input) return;
      input.style.height = "auto";
      input.style.height = Math.min(input.scrollHeight, 220) + "px";
    });
  }

  function k(n: number) {
    return n >= 1000 ? `${Math.round(n / 1000)}K` : `${n}`;
  }

  async function compactNow() {
    await app.run(() => chat.compactNow(), "Contexto compactado");
  }

  async function clearHistory() {
    confirmClear = false;
    await app.run(() => chat.clear(), "Historial borrado");
  }

  function copy(text: string) {
    navigator.clipboard.writeText(text).then(() => app.toast("info", "Copiado"));
  }

  function modelLabel(m: ChatMessage) {
    const provider = chat.settings?.providers.find((p) => p.id === m.providerId)?.name ?? m.providerId;
    return [m.model, provider].filter(Boolean).join(" · ");
  }

  let models = $derived(chat.models[chat.providerId] ?? []);
  let noProviders = $derived(chat.settings !== null && chat.settings.providers.length === 0);
  let canSend = $derived(
    !!draft.trim() && !chat.streaming && !chat.routine && !!chat.providerId && !!chat.model.trim(),
  );
  let busy = $derived(!!chat.streaming || !!chat.routine);
  let live = $derived(chat.streaming);
  let ctx = $derived(chat.context);
  let ctxPct = $derived(ctx ? Math.min(100, (ctx.tokens / ctx.limit) * 100) : 0);
  let ctxMark = $derived(ctx ? Math.min(100, (ctx.compactAt / ctx.limit) * 100) : 0);
  let initial = $derived(chat.agentName.trim().charAt(0).toUpperCase() || "C");
  let tagline = $derived(chat.settings?.agent.profile.split("\n").map((l) => l.trim()).find(Boolean) ?? "");
  let liveParts = $derived(live ? splitThink(live.content) : null);
</script>

<div class="chat">
  <section class="main">
    <header class="bar">
      <div class="who">
        <div class="avatar">{initial}</div>
        <div class="who-text">
          <strong>{chat.agentName}</strong>
          <span class="faint tagline" title={tagline}>{tagline || "Agente principal"}</span>
        </div>
      </div>
      <div class="pickers">
        <select
          class="input"
          value={chat.providerId}
          onchange={(e) => chat.selectProvider((e.target as HTMLSelectElement).value)}
          disabled={!!chat.streaming || noProviders}
        >
          {#each chat.settings?.providers ?? [] as p}<option value={p.id}>{p.name}</option>{/each}
        </select>
        <input
          class="input mono model"
          list="chat-models"
          placeholder="modelo"
          bind:value={chat.model}
          disabled={!!chat.streaming || noProviders}
        />
        <datalist id="chat-models">
          {#each models as m}<option value={m}></option>{/each}
        </datalist>
        <button
          class="btn icon"
          title={chat.modelsError ?? "Recargar modelos"}
          onclick={() => chat.loadModels(chat.providerId, true)}
          disabled={!chat.providerId}
        >
          <Icon name={chat.modelsError ? "alert" : "refresh"} size={14} class={chat.modelsLoading ? "spin" : ""} />
        </button>
        <button
          class={["btn icon", { on: chat.toolsEnabled && chat.allowTools }]}
          title={!chat.toolsEnabled
            ? "Activá los comandos en Ajustes → Comandos de la IA"
            : chat.allowTools
              ? "Puede ejecutar comandos en el worker (clic para desactivar)"
              : "Comandos desactivados (clic para activar)"}
          onclick={() => (chat.allowTools = !chat.allowTools)}
          disabled={!chat.toolsEnabled || !!chat.streaming}
        >
          <Icon name="terminal" size={14} />
        </button>
        {#if ctx}
          <div
            class={["ctx", { near: ctx.tokens > ctx.compactAt * 0.8 }]}
            title={`Contexto estimado: ~${ctx.tokens.toLocaleString()} tokens. Se compacta al pasar ${ctx.compactAt.toLocaleString()} y nunca se mandan más de ${ctx.limit.toLocaleString()}.`}
          >
            <span class="mono">~{k(ctx.tokens)} / {k(ctx.limit)}</span>
            <div class="ctx-bar"><span style:width="{ctxPct}%"></span><i style:left="{ctxMark}%"></i></div>
          </div>
        {/if}
        <button
          class="btn icon"
          title="Compactar ahora: resumir el historial viejo"
          onclick={compactNow}
          disabled={busy || chat.compacting || !chat.current?.messages.length}
        >
          <Icon name={chat.compacting ? "loader" : "compact"} size={14} class={chat.compacting ? "spin" : ""} />
        </button>
        <button class="btn icon" title="Nombre y perfil del agente" onclick={() => app.openSettings("agent")}>
          <Icon name="sliders" size={14} />
        </button>
        {#if confirmClear}
          <button class="btn sm solid-danger" onclick={clearHistory}><Icon name="check" size={13} /> Borrar</button>
          <button class="btn sm icon" title="Cancelar" onclick={() => (confirmClear = false)}>
            <Icon name="x" size={13} />
          </button>
        {:else}
          <button
            class="btn icon"
            title="Borrar el historial"
            onclick={() => (confirmClear = true)}
            disabled={busy || !chat.current?.messages.length}
          >
            <Icon name="trash" size={14} />
          </button>
        {/if}
      </div>
    </header>

    <div class="messages" bind:this={scroller} onscroll={onScroll}>
      {#if noProviders}
        <div class="empty">
          <Icon name="sparkles" size={36} />
          <h3>Configurá un proveedor de IA</h3>
          <p>
            Cualquier API compatible con OpenAI: OpenRouter, Groq, Gemini, Ollama, OpenAI, DeepSeek… La clave queda
            guardada en el worker.
          </p>
          <button class="btn primary" onclick={() => app.openSettings("providers")}>Ir a ajustes</button>
        </div>
      {:else if !chat.current?.messages.length && !live}
        <div class="empty">
          <Icon name="sparkles" size={36} />
          <h3>Hola, soy {chat.agentName}</h3>
          <p>
            Este chat se guarda en el worker y sigue donde lo dejaste. Mi nombre y mi perfil se cambian en
            <button class="link" onclick={() => app.openSettings("agent")}>Ajustes → Agente principal</button>.
          </p>
        </div>
      {:else}
        {#each chat.current?.messages ?? [] as m, i (i)}
          {#if m.compaction}
            <details class="msg compaction">
              <summary>
                <Icon name="compact" size={13} />
                Contexto compactado: {m.compaction.messages} mensajes resumidos
                (~{k(m.compaction.tokensBefore)} → ~{k(m.compaction.tokensAfter)} tokens)
              </summary>
              <div class="compaction-body"><Markdown source={m.content} /></div>
            </details>
          {:else if m.task}
            {const ts = $derived(STATE_STYLE[m.task.state] ?? STATE_STYLE.done)}
            <div class="msg routine task-msg">
              <div class="routine-head">
                <Icon name="layers" size={13} />
                <button class="task-link" title="Abrir en Tareas" onclick={() => m.task && app.openTask(m.task.id)}>
                  Tarea «{m.task.title}» terminó
                  <span class={["task-state", ts.kind]}>({STATE_LABEL[m.task.state] ?? m.task.state})</span>
                </button>
              </div>
              {#if m.content.trim()}
                <details class="task-note">
                  <summary class="faint">Ver el aviso</summary>
                  <div class="routine-task">{m.content}</div>
                </details>
              {/if}
            </div>
          {:else if m.role === "user" && m.routine}
            <div class="msg routine">
              <div class="routine-head">
                <Icon name="clock" size={13} />
                <span>Rutina «{m.routine.name}»</span>
                {#if m.routine.cause}<span class="faint">· {m.routine.cause}</span>{/if}
              </div>
              <div class="routine-task">{m.content}</div>
            </div>
          {:else if m.role === "user"}
            <div class="msg user"><div class="bubble">{m.content}</div></div>
          {:else if m.role === "assistant"}
            {const parts = $derived(splitThink(m.content))}
            {const think = $derived(m.reasoning ?? parts.think)}
            <div class="msg assistant">
              {#if m.recalled?.length}<RecalledMemories hits={m.recalled} />{/if}
              {#if think}
                <details class="think">
                  <summary>Razonamiento</summary>
                  <div class="think-body">{think}</div>
                </details>
              {/if}
              {#if parts.answer}<Markdown source={parts.answer} />{/if}
              {#each m.toolCalls ?? [] as call (call.id)}
                <ToolCallCard {call} />
              {/each}
              {#if m.error}
                <p class="msg-error"><Icon name="alert" size={14} /> {m.error}</p>
              {/if}
              <div class="meta faint">
                <span>{modelLabel(m)}</span>
                {#if m.incomplete && !m.error}<span class="badge">cortada</span>{/if}
                {#if parts.answer}
                  <button class="btn ghost sm icon" title="Copiar" onclick={() => copy(parts.answer)}>
                    <Icon name="copy" size={12} />
                  </button>
                {/if}
              </div>
            </div>
          {/if}
        {/each}

        {#if live}
          {const think = $derived(live.reasoning || liveParts?.think)}
          {#if live.compacting}
            <div class="msg compacting faint"><Icon name="loader" size={13} class="spin" /> Compactando el contexto…</div>
          {/if}
          <div class="msg assistant">
            {#if live.recalled.length}<RecalledMemories hits={live.recalled} />{/if}
            {#if think}
              <details class="think" open={!liveParts?.answer}>
                <summary>
                  {#if !liveParts?.answer}<Icon name="loader" size={12} class="spin" /> Pensando…{:else}Razonamiento{/if}
                </summary>
                <div class="think-body">{think}</div>
              </details>
            {/if}
            {#if liveParts?.answer}
              <Markdown source={liveParts.answer} />
            {:else if !think && !live.calls.length}
              <div class="typing"><span></span><span></span><span></span></div>
            {/if}
            {#each live.calls as call (call.id)}
              <ToolCallCard {call} />
            {/each}
          </div>
        {/if}
        {#if chat.routine && !live}
          <div class="msg compacting faint">
            <Icon name="loader" size={13} class="spin" /> {chat.agentName} está trabajando en la rutina «{chat.routine.name}»…
          </div>
        {/if}
      {/if}
    </div>

    {#if chat.error}
      <div class="error-bar">
        <Icon name="alert" size={14} />
        <span>{chat.error}</span>
        <button class="btn ghost sm icon" onclick={() => (chat.error = null)}><Icon name="x" size={13} /></button>
      </div>
    {/if}

    {#if chat.routine}
      <div class="routine-notice faint">
        <Icon name="clock" size={13} /> Corriendo la rutina «{chat.routine.name}»… Vas a poder escribir cuando termine.
      </div>
    {/if}

    <form class="composer card" onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <textarea
        bind:this={input}
        bind:value={draft}
        oninput={autosize}
        onkeydown={onKeydown}
        rows="1"
        placeholder={noProviders ? "Configurá un proveedor primero" : "Escribí un mensaje… (Shift+Enter para nueva línea)"}
        disabled={noProviders || !app.connected || !!chat.routine}
      ></textarea>
      {#if chat.streaming}
        <button type="button" class="btn icon stop" title="Detener" onclick={() => chat.cancel()}>
          <Icon name="square" size={14} />
        </button>
      {:else}
        <button class="btn primary icon" title="Enviar" disabled={!canSend}>
          <Icon name="send" size={15} />
        </button>
      {/if}
    </form>
  </section>
</div>

<style>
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
  .chat {
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .main {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 12px;
    padding-bottom: 12px;
    border-bottom: 1px solid var(--border);
  }
  .who {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .avatar {
    width: 34px;
    height: 34px;
    flex-shrink: 0;
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: var(--accent-soft);
    color: var(--accent);
    border: 1px solid color-mix(in srgb, var(--accent) 35%, transparent);
    font-weight: 700;
  }
  .who-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .who-text strong {
    font-size: 16px;
  }
  .tagline {
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pickers {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .pickers select {
    height: 32px;
    max-width: 170px;
  }
  .model {
    height: 32px;
    width: 230px;
    font-size: 12.5px;
  }
  .btn.on {
    color: var(--accent);
    border-color: var(--accent);
  }
  .ctx {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: 11px;
    color: var(--text-faint);
    min-width: 92px;
  }
  .ctx.near {
    color: var(--warn);
  }
  .ctx-bar {
    position: relative;
    height: 4px;
    border-radius: 2px;
    background: var(--border);
  }
  .ctx-bar span {
    position: absolute;
    inset: 0 auto 0 0;
    border-radius: 2px;
    background: var(--accent);
  }
  .ctx.near .ctx-bar span {
    background: var(--warn);
  }
  .ctx-bar i {
    position: absolute;
    top: -2px;
    bottom: -2px;
    width: 2px;
    background: var(--text-faint);
  }
  .compaction summary {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-faint);
    cursor: pointer;
    list-style: none;
  }
  .compaction summary::before,
  .compaction summary::after {
    content: "";
    flex: 1;
    border-top: 1px dashed var(--border-strong);
  }
  .compaction-body {
    margin-top: 8px;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    border: 1px dashed var(--border-strong);
    font-size: 13px;
  }
  .compacting {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12.5px;
  }
  .routine {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    font-size: 12.5px;
  }
  .routine-head {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 100%;
    color: var(--text-dim);
  }
  .routine-head :global(svg) {
    color: var(--accent);
    flex-shrink: 0;
  }
  .routine-head::before,
  .routine-head::after {
    content: "";
    flex: 1;
    border-top: 1px dashed var(--border-strong);
  }
  .routine-task {
    max-width: 640px;
    color: var(--text-faint);
    text-align: center;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .task-link {
    all: unset;
    cursor: pointer;
    overflow-wrap: anywhere;
    text-align: center;
  }
  .task-link:hover {
    color: var(--text);
    text-decoration: underline;
    text-underline-offset: 2px;
  }
  .task-link:focus-visible {
    outline: 2px solid var(--accent);
  }
  .task-state.danger {
    color: var(--danger);
  }
  .task-state.warn {
    color: var(--warn);
  }
  .task-note {
    max-width: 640px;
    text-align: center;
  }
  .task-note summary {
    cursor: pointer;
    font-size: 12px;
    text-align: center;
  }
  .routine-notice {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 4px 6px;
    font-size: 12.5px;
  }
  .messages {
    flex: 1;
    overflow-y: auto;
    padding: 18px 4px;
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .msg {
    max-width: 820px;
    width: 100%;
    margin: 0 auto;
  }
  .msg.user {
    display: flex;
    justify-content: flex-end;
  }
  .bubble {
    max-width: 80%;
    padding: 10px 14px;
    border-radius: 14px 14px 4px 14px;
    background: var(--accent-soft);
    border: 1px solid color-mix(in srgb, var(--accent) 25%, transparent);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .think {
    margin-bottom: 10px;
    font-size: 13px;
    color: var(--text-dim);
  }
  .think summary {
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--text-faint);
    list-style: none;
  }
  .think summary::before {
    content: "▸";
    font-size: 10px;
    transition: transform 0.15s;
  }
  .think[open] summary::before {
    transform: rotate(90deg);
  }
  .think-body {
    margin-top: 6px;
    padding: 8px 12px;
    border-left: 2px solid var(--border-strong);
    white-space: pre-wrap;
    max-height: 260px;
    overflow-y: auto;
  }
  .meta {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-top: 6px;
    font-size: 11.5px;
  }
  .msg-error {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    margin: 8px 0 0;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 13px;
  }
  .typing {
    display: flex;
    gap: 4px;
    padding: 8px 0;
  }
  .typing span {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--text-faint);
    animation: blink 1.2s infinite ease-in-out;
  }
  .typing span:nth-child(2) {
    animation-delay: 0.15s;
  }
  .typing span:nth-child(3) {
    animation-delay: 0.3s;
  }
  @keyframes blink {
    0%,
    80%,
    100% {
      opacity: 0.25;
    }
    40% {
      opacity: 1;
    }
  }
  .error-bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    margin-bottom: 8px;
    border-radius: var(--radius-sm);
    background: var(--danger-soft);
    color: var(--danger);
    font-size: 13px;
  }
  .error-bar span {
    flex: 1;
  }
  .composer {
    display: flex;
    align-items: flex-end;
    gap: 8px;
    padding: 8px 8px 8px 14px;
    margin-bottom: 4px;
  }
  .composer:focus-within {
    border-color: var(--accent);
  }
  .composer textarea {
    flex: 1;
    border: none;
    outline: none;
    background: transparent;
    resize: none;
    font: inherit;
    line-height: 1.5;
    padding: 6px 0;
    max-height: 220px;
  }
  .stop {
    color: var(--danger);
  }
</style>
