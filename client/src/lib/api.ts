import { invoke } from "@tauri-apps/api/core";
import type {
  AiProviderInput,
  AiSettings,
  Conversation,
  ConversationSummary,
  ConversationUpdate,
  FileSearchRequest,
  FileSearchResponse,
  Job,
  LocalRepo,
  RemoteRepo,
  SearchRootsInfo,
  Settings,
  WorkerConfig,
  WorkerStatus,
} from "./types";

export const api = {
  getSettings: () => invoke<Settings>("get_settings"),
  setWorkerUrl: (url: string) => invoke<Settings>("set_worker_url", { url }),
  status: () => invoke<WorkerStatus>("worker_status"),
  setGithubRoot: (path: string) => invoke<WorkerConfig>("set_github_root", { path }),
  listRepos: () => invoke<LocalRepo[]>("list_repos"),
  listOwners: () => invoke<string[]>("list_owners"),
  listRemoteRepos: (owner?: string) => invoke<RemoteRepo[]>("list_remote_repos", { owner: owner ?? null }),
  cloneRepo: (owner: string, name: string) => invoke<Job>("clone_repo", { owner, name }),
  pullRepo: (owner: string, name: string) => invoke<Job>("pull_repo", { owner, name }),
  deleteRepo: (owner: string, name: string) => invoke<void>("delete_repo", { owner, name }),
  loginDevice: () => invoke<Job>("gh_login_device"),
  loginToken: (token: string) => invoke<void>("gh_login_token", { token }),
  logout: () => invoke<void>("gh_logout"),
  listJobs: () => invoke<Job[]>("list_jobs"),
  fileRoots: () => invoke<SearchRootsInfo>("file_roots"),
  searchFiles: (request: FileSearchRequest) => invoke<FileSearchResponse>("search_files", { request }),

  aiSettings: () => invoke<AiSettings>("ai_settings"),
  aiUpsertProvider: (input: AiProviderInput) => invoke<AiSettings>("ai_upsert_provider", { input }),
  aiDeleteProvider: (id: string) => invoke<AiSettings>("ai_delete_provider", { id }),
  aiSetDefaults: (defaultProvider: string | null, systemPrompt: string | null) =>
    invoke<AiSettings>("ai_set_defaults", { defaults: { defaultProvider, systemPrompt } }),
  aiModels: (providerId: string) => invoke<string[]>("ai_models", { providerId }),
  listConversations: () => invoke<ConversationSummary[]>("list_conversations"),
  createConversation: (providerId: string | null, model: string | null) =>
    invoke<Conversation>("create_conversation", { request: { providerId, model } }),
  getConversation: (id: string) => invoke<Conversation>("get_conversation", { id }),
  updateConversation: (id: string, update: ConversationUpdate) =>
    invoke<Conversation>("update_conversation", { id, update }),
  deleteConversation: (id: string) => invoke<void>("delete_conversation", { id }),
  chatSend: (
    requestId: string,
    conversationId: string,
    message: { content: string; providerId: string; model: string; temperature: number | null },
  ) => invoke<void>("chat_send", { requestId, conversationId, message }),
  chatCancel: (requestId: string) => invoke<void>("chat_cancel", { requestId }),
};
