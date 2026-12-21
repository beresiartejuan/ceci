<script lang="ts">
  import { tick } from "svelte";
  import { app } from "./store.svelte";
  import { chat, splitThink } from "./chat.svelte";
  import { timeAgo } from "./format";
  import Icon from "./Icon.svelte";
  import Markdown from "./Markdown.svelte";
  import type { ChatMessage } from "./types";

  let draft = $state("");
  let scroller = $state<HTMLDivElement | null>(null);
  let input = $state<HTMLTextAreaElement | null>(null);
  let stick = true; // seguir el final mientras llega la respuesta
  let showPrompt = $state(false);
  let promptDraft = $state("");
  let editingTitle = $state(false);
  let titleDraft = $state("");
  let confirmDelete = $state<string | null>(null);

  $effect(() => {
    if (app.connected) chat.init();
  });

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

  function openPrompt() {
    promptDraft = chat.current?.systemPrompt ?? "";
    showPrompt = !showPrompt;
  }

  async function savePrompt() {
    await app.run(() => chat.setSystemPrompt(promptDraft), "Instrucciones guardadas");
    showPrompt = false;
  }

  async function saveTitle() {
    editingTitle = false;
    if (titleDraft.trim() && titleDraft !== chat.current?.title) await app.run(() => chat.rename(titleDraft));
  }

  async function doDelete(id: string) {
    confirmDelete = null;
    await app.run(() => chat.remove(id), "Conversación borrada");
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
  let canSend = $derived(!!draft.trim() && !chat.streaming && !!chat.providerId && !!chat.model.trim());
  let live = $derived(chat.streaming && chat.streaming.conversationId === chat.current?.id ? chat.streaming : null);
  let liveParts = $derived(live ? splitThink(live.content) : null);
</script>

<div class="chat">
  <!-- ------------------------------------------------ historial -->
  <aside class="history">
    <button class="btn primary new" onclick={() => chat.newChat()} disabled={!!chat.streaming || noProviders}>
      <Icon name="plus" size={15} /> Nueva conversación
    </button>
    <div class="convs">
      {#each chat.conversations as c (c.id)}
        <div class={["conv", { active: chat.current?.id === c.id }]}>
          <button class="conv-main" onclick={() => chat.open(c.id)} disabled={!!chat.streaming}>
            <span class="conv-title">{c.title}</span>
            <span class="faint conv-meta">{timeAgo(new Date(c.updatedAt * 1000).toISOString())}</span>
          </button>
          {#if confirmDelete === c.id}
            <button class="btn sm icon solid-danger" title="Confirmar" onclick={() => doDelete(c.id)}>
              <Icon name="check" size={13} />
            </button>
            <button class="btn sm icon" title="Cancelar" onclick={() => (confirmDelete = null)}>
              <Icon name="x" size={13} />
            </button>
          {:else}
            <button class="btn ghost sm icon del" title="Borrar" onclick={() => (confirmDelete = c.id)}>
              <Icon name="trash" size={13} />
            </button>
          {/if}
        </div>
      {:else}
        <p class="faint small pad">Todavía no hay conversaciones.</p>
      {/each}
    </div>
  </aside>

  <!-- ------------------------------------------------ conversación -->
  <section class="main">
    <header class="bar">
      {#if chat.current && editingTitle}
        <input
          class="input title-input"
          bind:value={titleDraft}
          onblur={saveTitle}
          onkeydown={(e) => e.key === "Enter" && saveTitle()}
        />
      {:else}
        <button
          class="title"
          title={chat.current ? "Renombrar" : ""}
          onclick={() => {
            if (!chat.current) return;
            titleDraft = chat.current.title;
            editingTitle = true;
          }}
        >
          {chat.current?.title ?? "Nueva conversación"}
        </button>
      {/if}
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
          class={["btn icon", { on: !!chat.current?.systemPrompt }]}
          title="Instrucciones de esta conversación"
          onclick={openPrompt}
          disabled={!chat.current}
        >
          <Icon name="sliders" size={14} />
        </button>
      </div>
    </header>

    {#if showPrompt && chat.current}
      <div class="prompt card">
        <label class="small dim" for="sys-prompt">
          Instrucciones de sistema para esta conversación (si está vacío se usan las globales de Ajustes)
        </label>
        <textarea id="sys-prompt" class="input area" rows="3" bind:value={promptDraft}></textarea>
        <div class="row-end">
          <button class="btn sm" onclick={() => (showPrompt = false)}>Cancelar</button>
          <button class="btn sm primary" onclick={savePrompt}>Guardar</button>
        </div>
      </div>
    {/if}

    <div class="messages" bind:this={scroller} onscroll={onScroll}>
      {#if noProviders}
        <div class="empty">
          <Icon name="sparkles" size={36} />
          <h3>Configurá un proveedor de IA</h3>
          <p>
            Cualquier API compatible con OpenAI: OpenRouter, Groq, Gemini, Ollama, OpenAI, DeepSeek… La clave queda
            guardada en el worker.
          </p>
          <button class="btn primary" onclick={() => (app.view = "settings")}>Ir a ajustes</button>
        </div>
      {:else if !chat.current?.messages.length && !live}
        <div class="empty">
          <Icon name="sparkles" size={36} />
          <h3>¿En qué te ayudo?</h3>
          <p>Las conversaciones se guardan en el worker y las podés retomar desde cualquier cliente.</p>
        </div>
      {:else}
        {#each chat.current?.messages ?? [] as m, i (i)}
          {#if m.role === "user"}
            <div class="msg user"><div class="bubble">{m.content}</div></div>
          {:else if m.role === "assistant"}
            {const parts = $derived(splitThink(m.content))}
            {const think = $derived(m.reasoning ?? parts.think)}
            <div class="msg assistant">
              {#if think}
                <details class="think">
                  <summary>Razonamiento</summary>
                  <div class="think-body">{think}</div>
                </details>
              {/if}
              {#if parts.answer}<Markdown source={parts.answer} />{/if}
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
          <div class="msg assistant">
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
            {:else if !think}
              <div class="typing"><span></span><span></span><span></span></div>
            {/if}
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

    <form class="composer card" onsubmit={(e) => { e.preventDefault(); submit(); }}>
      <textarea
        bind:this={input}
        bind:value={draft}
        oninput={autosize}
        onkeydown={onKeydown}
        rows="1"
        placeholder={noProviders ? "Configurá un proveedor primero" : "Escribí un mensaje… (Shift+Enter para nueva línea)"}
        disabled={noProviders || !app.connected}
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
  .chat {
    display: grid;
    grid-template-columns: 250px 1fr;
    gap: 18px;
    flex: 1;
    min-height: 0;
  }
  .history {
    display: flex;
    flex-direction: column;
    gap: 10px;
    min-height: 0;
  }
  .new {
    justify-content: center;
  }
  .convs {
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .conv {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: var(--radius-sm);
    padding-right: 4px;
  }
  .conv:hover,
  .conv.active {
    background: var(--bg-hover);
  }
  .conv.active {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .conv-main {
    all: unset;
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    padding: 8px 10px;
    cursor: pointer;
  }
  .conv-title {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 13.5px;
  }
  .conv-meta {
    font-size: 11.5px;
  }
  .conv .del {
    opacity: 0;
  }
  .conv:hover .del {
    opacity: 1;
  }
  .small {
    font-size: 12.5px;
  }
  .pad {
    padding: 4px 10px;
  }
  .main {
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
  .title {
    all: unset;
    flex: 1;
    min-width: 0;
    font-size: 17px;
    font-weight: 650;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    cursor: text;
  }
  .title-input {
    flex: 1;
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
  .prompt {
    margin-top: 10px;
    padding: 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .area {
    height: auto;
    padding: 8px 10px;
    resize: vertical;
    font-family: inherit;
  }
  .row-end {
    display: flex;
    justify-content: flex-end;
    gap: 6px;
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
  @media (max-width: 1000px) {
    .chat {
      grid-template-columns: 1fr;
    }
    .history {
      display: none;
    }
  }
</style>
