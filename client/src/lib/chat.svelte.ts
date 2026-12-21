// Estado del chat con IA. Las conversaciones viven en el worker; acá sólo
// se guarda la que está abierta y la respuesta que se está recibiendo.

import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { errorMessage } from "./format";
import type { AiSettings, ChatMessage, ChatStreamPayload, Conversation, ConversationSummary } from "./types";

interface Streaming {
  requestId: string;
  conversationId: string;
  content: string;
  reasoning: string;
}

class ChatStore {
  settings = $state<AiSettings | null>(null);
  conversations = $state<ConversationSummary[]>([]);
  current = $state<Conversation | null>(null);
  providerId = $state("");
  model = $state("");
  models = $state<Record<string, string[]>>({});
  modelsLoading = $state(false);
  modelsError = $state<string | null>(null);
  streaming = $state<Streaming | null>(null);
  error = $state<string | null>(null);
  private listening = false;

  provider = $derived(this.settings?.providers.find((p) => p.id === this.providerId) ?? null);

  async init() {
    if (!this.listening) {
      this.listening = true;
      await listen<ChatStreamPayload>("chat-stream", (e) => this.onStream(e.payload));
    }
    await Promise.all([this.loadSettings(), this.loadConversations()]);
  }

  async loadSettings() {
    try {
      this.settings = await api.aiSettings();
      this.error = null;
      if (!this.current) this.useDefaults();
    } catch (e) {
      this.error = errorMessage(e);
    }
  }

  async loadConversations() {
    try {
      this.conversations = await api.listConversations();
    } catch {
      /* el error se ve en loadSettings */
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

  newChat() {
    if (this.streaming) return;
    this.current = null;
    this.useDefaults();
  }

  async open(id: string) {
    if (this.streaming) return;
    try {
      this.current = await api.getConversation(id);
      const providers = this.settings?.providers ?? [];
      if (this.current.providerId && providers.some((p) => p.id === this.current!.providerId)) {
        this.providerId = this.current.providerId;
        this.model = this.current.model ?? "";
      } else {
        this.useDefaults();
      }
    } catch (e) {
      this.error = errorMessage(e);
    }
  }

  async remove(id: string) {
    await api.deleteConversation(id);
    if (this.current?.id === id) this.newChat();
    await this.loadConversations();
  }

  async rename(title: string) {
    if (!this.current || !title.trim()) return;
    this.current = await api.updateConversation(this.current.id, { title });
    await this.loadConversations();
  }

  async setSystemPrompt(prompt: string) {
    if (!this.current) return;
    this.current = await api.updateConversation(this.current.id, { systemPrompt: prompt });
  }

  /** Devuelve false si no se pudo enviar (para no perder el texto). */
  async send(text: string): Promise<boolean> {
    const content = text.trim();
    if (!content || this.streaming || !this.providerId || !this.model.trim()) return false;
    this.error = null;
    try {
      if (!this.current) {
        this.current = await api.createConversation(this.providerId, this.model);
      }
      const conv = this.current;
      const userMsg: ChatMessage = { role: "user", content, createdAt: Date.now() / 1000, incomplete: false };
      conv.messages.push(userMsg);

      const requestId = crypto.randomUUID();
      this.streaming = { requestId, conversationId: conv.id, content: "", reasoning: "" };
      try {
        await api.chatSend(requestId, conv.id, {
          content,
          providerId: this.providerId,
          model: this.model.trim(),
          temperature: null,
        });
      } catch (e) {
        // El worker no aceptó el pedido: el mensaje no quedó guardado.
        this.streaming = null;
        conv.messages.pop();
        throw e;
      }
      this.loadConversations();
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
    setTimeout(() => this.reload(s.conversationId), 600);
  }

  private async reload(id: string) {
    if (this.current?.id !== id) return;
    try {
      this.current = await api.getConversation(id);
    } catch {
      /* ignorar */
    }
    this.loadConversations();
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
      case "done":
        if (this.current?.id === p.conversationId) this.current.messages.push(ev.message);
        this.streaming = null;
        this.loadConversations();
        break;
      case "error":
        this.error = ev.error;
        this.streaming = null;
        this.reload(p.conversationId);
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
