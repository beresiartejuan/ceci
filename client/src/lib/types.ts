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
  agent: AgentProfile;
  memory: MemorySettings;
  tools: ToolSettings;
}

/** Memoria semántica del agente (embeddings en el worker). */
export interface MemorySettings {
  enabled: boolean;
  providerId: string | null;
  model: string;
  autoRecall: boolean;
  recallK: number;
  minScore: number;
}

export interface MemoryItem {
  id: string;
  text: string;
  source: "agent" | "user";
  createdAt: number;
  updatedAt: number;
  model: string;
}

export interface MemoryHit {
  id: string;
  text: string;
  score: number;
}

/** Identidad del agente principal (el único chat). */
export interface AgentProfile {
  name: string;
  /** Personalidad, rol e instrucciones. */
  profile: string;
  /** Tokens máximos de contexto por pedido. */
  contextLimit: number;
  /** A partir de cuántos tokens se compacta el historial. */
  compactAt: number;
}

export interface ToolSettings {
  enabled: boolean;
  /** 0 = preguntar siempre … 4 = aprobar todo salvo reglas fijas */
  trustLevel: number;
  decisionProviderId: string | null;
  decisionModel: string | null;
  defaultCwd: string | null;
  timeoutSecs: number;
}

export interface RiskAssessment {
  score: number;
  level: number;
  probabilities: number[];
  onTask: number | null;
  model: string;
  latencyMs: number;
}

export type DecisionBy = "pending" | "auto" | "user" | "timeout" | "cancelled" | "invalid";

export interface ToolDecision {
  approved: boolean;
  by: DecisionBy;
  reason: string;
  rule?: string | null;
  risk?: RiskAssessment | null;
}

export interface CommandResult {
  exitCode: number | null;
  output: string;
  truncated: boolean;
  timedOut: boolean;
  cancelled: boolean;
  durationMs: number;
}

export interface ToolCallRecord {
  id: string;
  name: string;
  arguments: string;
  command?: string | null;
  cwd?: string | null;
  decision?: ToolDecision | null;
  result?: CommandResult | null;
  /** Resultado de herramientas de memoria. */
  output?: string | null;
}

export interface CommandEvaluation {
  autoApprove: boolean;
  reason: string;
  rule: string | null;
  risk: RiskAssessment | null;
  error: string | null;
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
  toolCalls?: ToolCallRecord[];
  /** Recuerdos que recibió el modelo antes de responder. */
  recalled?: MemoryHit[];
  /** Si está, el mensaje es el resumen de todo lo anterior. */
  compaction?: CompactionInfo | null;
}

export interface CompactionInfo {
  messages: number;
  tokensBefore: number;
  tokensAfter: number;
}

export interface ContextInfo {
  tokens: number;
  limit: number;
  compactAt: number;
}

/** El chat principal (hay uno solo, guardado en el worker). */
export interface Conversation {
  updatedAt: number;
  providerId: string | null;
  model: string | null;
  messages: ChatMessage[];
}

export type ChatStreamEvent =
  | { type: "delta"; content: string }
  | { type: "reasoning"; content: string }
  | { type: "context"; info: ContextInfo }
  | { type: "compacting" }
  | { type: "compacted"; index: number; message: ChatMessage }
  | { type: "recalled"; hits: MemoryHit[] }
  | { type: "toolCall"; call: ToolCallRecord }
  | { type: "approvalRequired"; approvalId: string; call: ToolCallRecord }
  | { type: "stepDone"; message: ChatMessage }
  | { type: "done"; message: ChatMessage }
  | { type: "error"; error: string };

export interface ChatStreamPayload {
  requestId: string;
  event: ChatStreamEvent;
}
