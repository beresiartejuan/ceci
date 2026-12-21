// Espejo en TypeScript de `crates/protocol` (serializado en camelCase).

export interface Settings {
  workerUrl: string | null;
}

export interface WorkerStatus {
  hostname: string;
  version: string;
  githubRoot: string | null;
  rootExists: boolean;
  gitVersion: string | null;
  gh: GhStatus;
  disk: DiskInfo | null;
}

export interface GhStatus {
  installed: boolean;
  version: string | null;
  loggedIn: boolean;
  account: string | null;
}

export interface DiskInfo {
  totalBytes: number;
  availableBytes: number;
}

export interface WorkerConfig {
  githubRoot: string | null;
}

export interface CommitInfo {
  hash: string;
  shortHash: string;
  subject: string;
  author: string;
  date: string;
}

export interface LocalRepo {
  owner: string;
  name: string;
  path: string;
  sizeBytes: number;
  branch: string | null;
  upstream: string | null;
  ahead: number | null;
  behind: number | null;
  changedFiles: number;
  remoteUrl: string | null;
  head: CommitInfo | null;
}

export interface RemoteRepo {
  owner: string;
  name: string;
  description: string | null;
  isPrivate: boolean;
  isFork: boolean;
  isArchived: boolean;
  diskUsageKb: number;
  updatedAt: string | null;
  url: string;
  language: string | null;
  cloned: boolean;
}

export type JobKind =
  | { type: "clone"; owner: string; name: string }
  | { type: "pull"; owner: string; name: string }
  | { type: "login" };

export type JobState =
  | { type: "running" }
  | { type: "succeeded" }
  | { type: "failed"; error: string };

export interface Job {
  id: number;
  kind: JobKind;
  state: JobState;
  log: string[];
  progress: number | null;
  deviceCode: { code: string; url: string } | null;
  startedAt: number;
  finishedAt: number | null;
}

export type FileKind = "any" | "file" | "dir";

export interface FileSearchRequest {
  query: string;
  roots: string[];
  kind: FileKind;
  includeHidden: boolean;
  limit: number | null;
}

export interface FileEntry {
  path: string;
  name: string;
  isDir: boolean;
  sizeBytes: number | null;
  modified: number | null;
}

export interface FileSearchResponse {
  entries: FileEntry[];
  truncated: boolean;
  timedOut: boolean;
  scanned: number;
  elapsedMs: number;
}

export interface SearchRootsInfo {
  roots: string[];
  ignoredDirs: string[];
}

export type WorkerEvent =
  | { type: "job"; job: Job }
  | { type: "reposChanged" }
  | { type: "authChanged" }
  | { type: "configChanged" };

// ---------------------------------------------------------------- IA

export interface AiProviderInfo {
  id: string;
  name: string;
  baseUrl: string;
  hasApiKey: boolean;
  apiKeyEnv: string | null;
  defaultModel: string | null;
}

export interface AiProviderInput {
  id: string;
  name: string;
  baseUrl: string;
  /** null = no tocar la clave guardada; "" = borrarla */
  apiKey: string | null;
  defaultModel: string | null;
}

export interface AiSettings {
  providers: AiProviderInfo[];
  defaultProvider: string | null;
  systemPrompt: string | null;
}

export type ChatRole = "system" | "user" | "assistant";

export interface ChatMessage {
  role: ChatRole;
  content: string;
  reasoning?: string | null;
  createdAt: number;
  providerId?: string | null;
  model?: string | null;
  incomplete: boolean;
  error?: string | null;
}

export interface Conversation {
  id: string;
  title: string;
  createdAt: number;
  updatedAt: number;
  providerId: string | null;
  model: string | null;
  systemPrompt: string | null;
  messages: ChatMessage[];
}

export interface ConversationSummary {
  id: string;
  title: string;
  updatedAt: number;
  messageCount: number;
  model: string | null;
}

export interface ConversationUpdate {
  title?: string | null;
  providerId?: string | null;
  model?: string | null;
  systemPrompt?: string | null;
}

export type ChatStreamEvent =
  | { type: "delta"; content: string }
  | { type: "reasoning"; content: string }
  | { type: "done"; message: ChatMessage }
  | { type: "error"; error: string };

export interface ChatStreamPayload {
  requestId: string;
  conversationId: string;
  event: ChatStreamEvent;
}
