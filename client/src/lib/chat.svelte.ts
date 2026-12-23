// Estado del chat con el agente principal. Hay un solo chat y vive en el
// worker; acá se guarda una copia y la respuesta que se está recibiendo.

import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { errorMessage } from "./format";
import type {
  AiSettings,
  ChatMessage,
  ChatStreamPayload,
  ContextInfo,
  Conversation,
  MemoryHit,
  ToolCallRecord,
} from "./types";

interface Streaming {
  requestId: string;
  content: string;
  reasoning: string;
  /** Comandos del paso actual (con decisión y resultado a medida que llegan). */
  calls: ToolCallRecord[];
  /** Recuerdos que se le dieron al modelo (hasta que se guarde el primer paso). */
  recalled: MemoryHit[];
  /** Se está resumiendo el historial. */
  compacting: boolean;
}

class ChatStore {
  settings = $state<AiSettings | null>(null);
  current = $state<Conversation | null>(null);
  providerId = $state("");
  model = $state("");
  models = $state<Record<string, string[]>>({});
  modelsLoading = $state(false);
  modelsError = $state<string | null>(null);
  streaming = $state<Streaming | null>(null);
  /** Tamaño estimado del contexto que recibe el modelo. */
  context = $state<ContextInfo | null>(null);
  compacting = $state(false);
  error = $state<string | null>(null);
  /** Permitir comandos en los mensajes que se envíen (si están habilitados). */
  allowTools = $state(true);
  /** Rutina que está corriendo en el chat: mientras tanto no se puede escribir. */
  routine = $state<{ id: string; name: string } | null>(null);
  private listening = false;

  toolsEnabled = $derived(!!this.settings?.tools.enabled);
  agentName = $derived(this.settings?.agent.name || "Ceci");

  provider = $derived(this.settings?.providers.find((p) => p.id === this.providerId) ?? null);

  async init() {
    if (!this.listening) {
      this.listening = true;
      await listen<ChatStreamPayload>("chat-stream", (e) => this.onStream(e.payload));
    }
    await Promise.all([this.loadSettings(), this.loadChat()]);
  }

  async loadSettings() {
    try {
      this.settings = await api.aiSettings();
      this.error = null;
      this.pickModel();
    } catch (e) {
      this.error = errorMessage(e);
    }
  }

  async loadChat() {
    if (this.streaming) return;
    try {
      this.current = await api.getChat();
      this.pickModel();
      this.loadContext();
    } catch (e) {
      this.error = errorMessage(e);
    }
  }

  /**
   * Arranca con el modelo del agente (el mismo en todos los canales) o, si no
   * hay, con el último proveedor/modelo usado en el chat, si sigue existiendo.
   */
  private pickModel() {
    if (this.providerId && this.settings?.providers.some((p) => p.id === this.providerId)) return;
    const agent = this.settings?.agent;
    if (agent?.providerId && this.settings?.providers.some((p) => p.id === agent.providerId)) {
      const p = this.settings.providers.find((x) => x.id === agent.providerId);
      this.providerId = agent.providerId;
      this.model = agent.model || p?.defaultModel || "";
      return;
    }
    const last = this.current?.providerId;
    if (last && this.settings?.providers.some((p) => p.id === last)) {
      this.providerId = last;
      this.model = this.current?.model ?? "";
    } else {
      this.useDefaults();
    }
  }

  /** Proveedor y modelo por defecto para una conversación nueva. */
  useDefaults() {
    const s = this.settings;
    if (!s?.providers.length) {
      this.providerId = "";
      this.model = "";
      return;
    }
    const p = s.providers.find((x) => x.id === s.defaultProvider) ?? s.providers[0];
    this.providerId = p.id;
    this.model = p.defaultModel ?? "";
  }

  selectProvider(id: string) {
    this.providerId = id;
    this.model = this.settings?.providers.find((p) => p.id === id)?.defaultModel ?? "";
    this.loadModels(id);
  }

  async loadModels(providerId = this.providerId, force = false) {
    if (!providerId || (this.models[providerId] && !force)) return;
    this.modelsLoading = true;
    this.modelsError = null;
    try {
      this.models[providerId] = await api.aiModels(providerId);
    } catch (e) {
      this.modelsError = errorMessage(e);
    } finally {
      this.modelsLoading = false;
    }
  }

  async loadContext() {
    try {
      this.context = await api.chatContext();
    } catch {
      /* no es crítico */
    }
  }

  /** Resume ya el historial viejo (sin esperar al umbral). */
  async compactNow() {
    if (this.streaming || this.routine || this.compacting) return;
    this.compacting = true;
    try {
      this.current = await api.compactChat();
      await this.loadContext();
    } finally {
      this.compacting = false;
    }
  }

  /** Borra el historial (en el worker). */
  async clear() {
    if (this.streaming || this.routine) return;
    await api.clearChat();
    if (this.current) this.current.messages = [];
    this.loadContext();
  }

  /** Devuelve false si no se pudo enviar (para no perder el texto). */
  async send(text: string): Promise<boolean> {
    const content = text.trim();
    if (!content || this.streaming || this.routine || !this.providerId || !this.model.trim()) return false;
    this.error = null;
    try {
      if (!this.current) this.current = { updatedAt: 0, providerId: null, model: null, messages: [] };
      const conv = this.current;
      const userMsg: ChatMessage = { role: "user", content, createdAt: Date.now() / 1000, incomplete: false };
      conv.messages.push(userMsg);

      const requestId = crypto.randomUUID();
      this.streaming = { requestId, content: "", reasoning: "", calls: [], recalled: [], compacting: false };
      try {
        await api.chatSend(requestId, {
          content,
          providerId: this.providerId,
          model: this.model.trim(),
          temperature: null,
          allowTools: this.toolsEnabled && this.allowTools,
        });
        // El worker adopta este modelo como el del agente (en todos los canales).
        if (this.settings) {
          this.settings.agent = { ...this.settings.agent, providerId: this.providerId, model: this.model.trim() };
        }
      } catch (e) {
        // El worker no aceptó el pedido: el mensaje no quedó guardado.
        this.streaming = null;
        conv.messages.pop();
        throw e;
      }
      return true;
    } catch (e) {
      this.error = errorMessage(e);
      return false;
    }
  }

  async cancel() {
    const s = this.streaming;
    if (!s) return;
    await api.chatCancel(s.requestId);
    this.streaming = null;
    // El worker guarda lo que llegó hasta el corte: recargamos para verlo.
    setTimeout(() => this.loadChat(), 600);
  }

  private upsertCall(s: Streaming, call: ToolCallRecord) {
    const i = s.calls.findIndex((c) => c.id === call.id);
    if (i >= 0) s.calls[i] = call;
    else s.calls.push(call);
  }

  private onStream(p: ChatStreamPayload) {
    const s = this.streaming;
    if (!s || p.requestId !== s.requestId) return;
    const ev = p.event;
    switch (ev.type) {
      case "delta":
        s.content += ev.content;
        break;
      case "reasoning":
        s.reasoning += ev.content;
        break;
      case "context":
        this.context = ev.info;
        s.compacting = false;
        break;
      case "compacting":
        s.compacting = true;
        break;
      case "compacted":
        s.compacting = false;
        this.current?.messages.splice(ev.index, 0, ev.message);
        break;
      case "recalled":
        s.recalled = ev.hits;
        break;
      case "toolCall":
        this.upsertCall(s, ev.call);
        break;
      case "stepDone":
        // Paso intermedio guardado: pasa al historial y arranca el siguiente.
        this.current?.messages.push(ev.message);
        s.content = "";
        s.reasoning = "";
        s.calls = [];
        s.recalled = [];
        break;
      case "done":
        this.current?.messages.push(ev.message);
        this.streaming = null;
        this.loadContext();
        break;
      case "error":
        this.error = ev.error;
        this.streaming = null;
        this.loadChat();
        break;
    }
  }
}

/** Separa el razonamiento que algunos modelos mandan como `<think>…</think>`. */
export function splitThink(content: string): { think: string | null; answer: string; thinking: boolean } {
  const m = content.match(/^\s*<think>([\s\S]*?)(<\/think>|$)([\s\S]*)$/);
  if (!m) return { think: null, answer: content, thinking: false };
  return { think: m[1].trim(), answer: m[3].trimStart(), thinking: m[2] === "" };
}

export const chat = new ChatStore();
