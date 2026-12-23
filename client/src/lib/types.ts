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
  | { type: "configChanged" }
  | { type: "routinesChanged" }
  | { type: "chatChanged" }
  | { type: "routineStarted"; id: string; name: string }
  | { type: "routineFinished"; id: string; name: string; ok: boolean; error: string | null }
  | { type: "telegramChanged" }
  | { type: "skillsChanged" }
  | { type: "tasksChanged"; id?: string | null }
  | { type: "securityScanChanged"; id: string; status: ScanStatus };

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
  /**
   * Modelo del agente, el mismo en todos los canales (chat de la app, Telegram,
   * rutinas, agente de seguridad). Cambia al enviar desde el chat con otro modelo.
   */
  providerId?: string | null;
  model?: string | null;
}

export interface ToolSettings {
  enabled: boolean;
  /**
   * Qué riesgo tolera el juez en los comandos marcados por la lista de
   * vigilancia: 0 = bloquearlos todos (sin consultar al juez) … 4 = todo lo que
   * tenga que ver con el pedido. Los comandos sin marcas corren directo.
   */
  trustLevel: number;
  decisionProviderId: string | null;
  decisionModel: string | null;
  defaultCwd: string | null;
  timeoutSecs: number;
  /** Se guarda aparte con `PUT /api/ai/sandbox`; `PUT /api/ai/tools` lo ignora. */
  sandbox: SandboxSettings;
  /** Búsqueda web: se guarda aparte con `PUT /api/ai/web`. */
  web: WebSettings;
  /** Tareas en segundo plano y pi: se guarda aparte con `PUT /api/tasks/settings`. */
  tasks: TaskSettings;
}

/** Dónde busca el agente en internet. */
export type WebSearchProvider = "duckDuckGo" | "brave" | "tavily";

/** Herramientas `web_search` y `read_page` del agente principal. */
export interface WebSettings {
  enabled: boolean;
  provider: WebSearchProvider;
  /** Hay clave guardada para el proveedor elegido (la clave nunca viaja al cliente). */
  hasKey: boolean;
}

/** `PUT /api/ai/web`. */
export interface WebSettingsInput {
  enabled: boolean;
  provider: WebSearchProvider;
  /** Sin el campo = no tocar la clave; `""` = borrarla. Es por proveedor. */
  apiKey?: string;
}

/** Un resultado de `POST /api/ai/web/test`. */
export interface WebSearchResult {
  title: string;
  url: string;
  snippet: string;
}

/**
 * Cómo corren los comandos de la IA: aislados con bubblewrap y con límites de
 * recursos (cgroups vía `systemd-run --user --scope`).
 */
export interface SandboxSettings {
  /** Sistema en sólo lectura, `/tmp` propio, procesos aparte y la config de ceci oculta. */
  isolate: boolean;
  /** Carpetas extra con escritura además del HOME (rutas absolutas). Se omite si está vacía. */
  writable?: string[];
  /** DNS de adentro del aislamiento (hasta 3 IPs; por defecto Quad9). Vacío = los del sistema. */
  dns: string[];
  /** Proxy para los comandos (http://, https://, socks5:// o socks5h://). Se omite si no hay. */
  proxy?: string | null;
  /** Hosts que no pasan por el proxy (NO_PROXY), separados por comas. */
  noProxy: string;
  /** Aplicar los límites de memoria, CPU y procesos. */
  limits: boolean;
  /** Memoria máxima del comando y sus hijos, en MB (sin swap). */
  memoryMaxMb: number;
  /** Tope de CPU en % del procesador entero (todos los núcleos). */
  cpuPercent: number;
  /** Procesos e hilos simultáneos como máximo. */
  tasksMax: number;
}

/** Qué soporta el worker para aislar comandos (`GET /api/ai/sandbox`). */
export interface SandboxStatus {
  /** Versión de bubblewrap, o null si no está instalado. */
  bwrap: string | null;
  systemdRun: boolean;
  cpus: number;
  memoryTotalMb: number;
  /** Prueba real con la config guardada: null si anduvo, o el error. */
  testError: string | null;
  /** Prueba de DNS desde adentro: null si anduvo, o el error. */
  dnsError: string | null;
}

/** Quad9, con bloqueo de dominios de malware (IPv4 e IPv6). */
export const QUAD9_DNS = ["9.9.9.9", "149.112.112.112", "2620:fe::fe"];

export interface RiskAssessment {
  score: number;
  level: number;
  probabilities: number[];
  onTask: number | null;
  model: string;
  latencyMs: number;
}

/**
 * Quién decidió: `pending` = evaluándose; `screen` = no tocó la lista de
 * vigilancia y corrió directo; `judge` = lo decidió el juez; `blocked` =
 * bloqueado sin consultar al juez; `auto` = herramienta interna. `user` y
 * `timeout` sólo aparecen en chats viejos (cuando se te preguntaba).
 */
export type DecisionBy =
  | "pending"
  | "screen"
  | "judge"
  | "blocked"
  | "auto"
  | "user"
  | "timeout"
  | "cancelled"
  | "invalid";

export interface ToolDecision {
  approved: boolean;
  by: DecisionBy;
  reason: string;
  /** Regla absoluta que lo bloqueó (en chats viejos: la que obligó a preguntar). */
  rule?: string | null;
  /** Por qué lo marcó la lista de vigilancia (ausente: no tocó nada). */
  flags?: string[];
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
  approved: boolean;
  by: DecisionBy;
  reason: string;
  rule: string | null;
  flags: string[];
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
  /** Si está, este mensaje no lo escribió el usuario: es la tarea de una rutina. */
  routine?: RoutineRef | null;
  /** Si está, este mensaje no lo escribió el usuario: es el aviso de una tarea en segundo plano que terminó. */
  task?: TaskRef | null;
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
  | { type: "stepDone"; message: ChatMessage }
  | { type: "done"; message: ChatMessage }
  | { type: "error"; error: string };

export interface ChatStreamPayload {
  requestId: string;
  event: ChatStreamEvent;
}

// ---------------------------------------------------------------- rutinas

/** Eventos de ceci que pueden disparar rutinas. */
export type AppEvent = "systemBoot" | "workerStarted" | "appOpened" | "firstOpenOfDay" | "powerOff";

/**
 * Por dónde habla el agente principal: el chat de la app o Telegram. Cada canal
 * tiene su conversación, pero es el mismo agente. También es donde corre una rutina.
 */
export type Channel = "app" | "telegram";

/** Cuándo corre una rutina. `cron` es de 5 campos en la hora local del worker; `at` en segundos Unix. */
export type RoutineTrigger =
  | { type: "schedule"; cron: string }
  | { type: "once"; at: number }
  | { type: "event"; event: AppEvent };

export type RoutineOrigin = "user" | "agent";

export interface RoutineRun {
  startedAt: number;
  /** Vacío mientras corre. */
  finishedAt?: number | null;
  ok: boolean;
  error?: string | null;
}

export interface Routine {
  id: string;
  name: string;
  task: string;
  trigger: RoutineTrigger;
  enabled: boolean;
  channel: Channel;
  createdBy: RoutineOrigin;
  createdAt: number;
  /** Próxima ejecución (segundos Unix), si es por horario o una vez y está activa. */
  nextRun?: number | null;
  lastRun?: RoutineRun | null;
}

export interface RoutineInput {
  name: string;
  task: string;
  trigger: RoutineTrigger;
  enabled: boolean;
  channel: Channel;
}

/** Marca en el chat de un mensaje que disparó una rutina. */
export interface RoutineRef {
  id: string;
  name: string;
  /** Qué la disparó, legible. */
  cause: string;
}

export interface RoutinePreview {
  description: string;
  /** Próximas ejecuciones (segundos Unix; hasta 3). Vacío para eventos. */
  next: number[];
}

export interface AppOpened {
  firstOfDay: boolean;
  routines: number;
}

// ---------------------------------------------------------------- telegram
//
// Conexión opcional con un bot de Telegram para hablar con el agente principal
// desde el teléfono. Su conversación es aparte del chat de la app.

/** Ajustes de Telegram (`PUT /api/telegram/settings`). */
export interface TelegramSettings {
  /** Escuchar y responder mensajes. */
  enabled: boolean;
  /** Desde Telegram el agente puede ejecutar comandos (con el juez, como en la app). */
  allowTools: boolean;
  /** Avisar cuando el servidor lleva un rato sin hacer nada. */
  idleNudge: boolean;
  /** Minutos sin actividad antes de avisar (10 a 1440). */
  idleMinutes: number;
  /** Horario sin avisos (hora local del worker, 0 a 23; iguales = sin silencio). */
  quietFrom: number;
  quietTo: number;
}

/** Código pendiente para vincular la cuenta. */
export interface TelegramPairing {
  code: string;
  /** `https://t.me/<bot>?start=<code>`. */
  link: string;
  /** Segundos Unix. */
  expiresAt: number;
}

/** Estado de Telegram (`GET /api/telegram`). */
export interface TelegramStatus {
  settings: TelegramSettings;
  hasToken: boolean;
  botUsername?: string | null;
  paired: boolean;
  /** "Juan (@juan)". */
  pairedName?: string | null;
  /** El worker está recibiendo mensajes del bot ahora. */
  connected: boolean;
  error?: string | null;
  pairing?: TelegramPairing | null;
  /** Mensajes en la conversación de Telegram. */
  messages: number;
  /** Segundos Unix de la última actividad del servidor. */
  lastActivityAt: number;
}

// ---------------------------------------------------------------- seguridad
//
// Dos fases: 1) relevamiento mecánico (sin IA); 2) análisis del agente de
// seguridad. Los tiempos de estos tipos están en MILISEGUNDOS Unix, salvo
// `ProcessInfo.startedAt` (segundos).

/** Gravedad de un hallazgo (de menor a mayor). */
export type SecuritySeverity = "info" | "low" | "medium" | "high" | "critical";

export interface SecurityFinding {
  /** Clave estable (`ssh-password-auth`, `listen-all-11434`…). */
  id: string;
  severity: SecuritySeverity;
  /** Área: red, procesos, recursos, usuarios, ssh, persistencia, paquetes, kernel, archivos, escritorio, sistema. */
  category: string;
  title: string;
  detail: string;
  evidence?: string | null;
  recommendation?: string | null;
}

export type ScanStatus = "collecting" | "analyzing" | "done" | "failed" | "cancelled";

export type StepState = "pending" | "running" | "done" | "skipped" | "failed";

export interface ScanStep {
  /** `system`, `resources`, `processes`, `network-1`… */
  key: string;
  label: string;
  state: StepState;
  note?: string | null;
}

export interface ResourceSample {
  at: number;
  /** CPU de toda la máquina, 0–100. */
  cpuPercent: number;
  memUsedMb: number;
  swapUsedMb: number;
  load1: number;
}

export interface DiskUsage {
  mount: string;
  device: string;
  fs: string;
  sizeMb: number;
  usedMb: number;
}

export interface Temperature {
  label: string;
  celsius: number;
}

export interface ResourceReport {
  cpus: number;
  memoryTotalMb: number;
  swapTotalMb: number;
  samples: ResourceSample[];
  cpuAvg: number;
  cpuMax: number;
  memAvgMb: number;
  memMaxMb: number;
  /** Carga a 1, 5 y 15 minutos. */
  load: [number, number, number];
  uptimeSecs: number;
  disks: DiskUsage[];
  temperatures: Temperature[];
}

export interface ProcessInfo {
  pid: number;
  ppid: number;
  user: string;
  name: string;
  command: string;
  exe?: string | null;
  /** % de UN núcleo. */
  cpuPercent: number;
  memMb: number;
  /** Segundos Unix. */
  startedAt: number;
  flags?: string[];
}

export interface ProcessReport {
  total: number;
  /** (usuario, cantidad), de más a menos. */
  byUser: [string, number][];
  topCpu: ProcessInfo[];
  topMemory: ProcessInfo[];
  suspicious: ProcessInfo[];
}

export type NetScope = "loopback" | "tailscale" | "lan" | "all" | "public";

export interface NetSocket {
  /** `tcp` o `udp`. */
  proto: string;
  localAddr: string;
  localPort: number;
  peerAddr?: string | null;
  peerPort?: number | null;
  state: string;
  scope: NetScope;
  process?: string | null;
  pid?: number | null;
}

export interface NetworkSnapshot {
  at: number;
  listening: NetSocket[];
  connections: NetSocket[];
}

export interface NetInterface {
  name: string;
  state: string;
  addresses: string[];
}

export interface NetworkReport {
  interfaces: NetInterface[];
  /** Tres fotos con un minuto de diferencia. */
  snapshots: NetworkSnapshot[];
  changes: string[];
  remotePeers: string[];
  firewall: string;
}

export type CheckStatus = "ok" | "warn" | "bad" | "info";

export interface ScanCheck {
  label: string;
  value: string;
  status: CheckStatus;
}

export interface ScanSection {
  key: string;
  title: string;
  checks: ScanCheck[];
}

export interface ScanData {
  resources?: ResourceReport | null;
  processes?: ProcessReport | null;
  network?: NetworkReport | null;
  sections: ScanSection[];
  /** Hallazgos de las reglas fijas. */
  findings: SecurityFinding[];
}

export interface SecurityReport {
  risk: SecuritySeverity;
  /** Markdown. */
  summary: string;
  findings: SecurityFinding[];
  /** Próximos pasos, en orden de prioridad. */
  actions: string[];
}

export interface SecurityAnalysis {
  providerId: string;
  model: string;
  startedAt: number;
  finishedAt?: number | null;
  checks: ToolCallRecord[];
  report?: SecurityReport | null;
  error?: string | null;
}

export interface SecurityScan {
  id: string;
  startedAt: number;
  finishedAt?: number | null;
  status: ScanStatus;
  steps: ScanStep[];
  data: ScanData;
  analysis?: SecurityAnalysis | null;
  error?: string | null;
}

export interface SecurityScanSummary {
  id: string;
  startedAt: number;
  finishedAt?: number | null;
  status: ScanStatus;
  risk?: SecuritySeverity | null;
  /** Hallazgos por gravedad: [info, low, medium, high, critical]. */
  counts: [number, number, number, number, number];
}

// ---------------------------------------------------------------- tareas en segundo plano
//
// El agente principal (o vos) puede dejar trabajo corriendo: delegarle una
// tarea al agente de código pi o arrancar un proceso largo. Al lanzarse pasan
// por la lista de vigilancia y el juez. Los tiempos están en segundos Unix.

export type TaskKind = "pi" | "command";

export type TaskState = "running" | "done" | "failed" | "cancelled" | "timedOut" | "interrupted";

/** Quién lanzó la tarea. */
export type TaskOrigin = "agent" | "user";

export interface Task {
  id: string;
  kind: TaskKind;
  title: string;
  /** Pi: el pedido. Command: el comando. */
  input: string;
  cwd: string;
  /** Canal donde se avisa al terminar. */
  channel: Channel;
  origin: TaskOrigin;
  /** Pi: el modelo con el que corre. */
  model?: string | null;
  state: TaskState;
  createdAt: number;
  finishedAt?: number | null;
  timeoutMinutes: number;
  /** Cómo se decidió lanzarla (lista de vigilancia / juez). */
  decision?: ToolDecision | null;
  exitCode?: number | null;
  /** Pi: su respuesta final. Command: las últimas líneas de la salida. */
  summary?: string | null;
  /** Si la carpeta es un repo de git: qué cambió. */
  changes?: string | null;
  error?: string | null;
  /** Pi: herramientas que usó. */
  steps: number;
  costUsd?: number | null;
  /** Tamaño del registro en bytes. */
  logBytes: number;
}

/** `GET /api/tasks/{id}`. */
export interface TaskDetail {
  task: Task;
  log: string;
  /** El registro se recortó (se muestra sólo el final). */
  truncated: boolean;
}

/** `POST /api/tasks`. */
export interface TaskInput {
  kind: TaskKind;
  title: string;
  input: string;
  cwd: string;
  timeoutMinutes?: number | null;
}

/** Marca en la conversación del aviso de una tarea terminada. */
export interface TaskRef {
  id: string;
  title: string;
  state: TaskState;
}

/** `PUT /api/tasks/settings` (viene en `AiSettings.tools.tasks`). */
export interface TaskSettings {
  /** El agente puede lanzar tareas en segundo plano. */
  enabled: boolean;
  /** Proveedor de ceci cuya clave usa pi (tiene que ser OpenRouter). null = config propia de pi. */
  piProviderId?: string | null;
  piModel?: string | null;
  /** off, minimal, low, medium, high, xhigh. */
  piThinking?: string | null;
  maxRunning: number;
  defaultTimeoutMinutes: number;
  maxTimeoutMinutes: number;
  /** Avisar por el canal de origen al terminar. */
  notify: boolean;
}

export const DEFAULT_TASK_SETTINGS: TaskSettings = {
  enabled: true,
  piProviderId: null,
  piModel: null,
  piThinking: null,
  maxRunning: 2,
  defaultTimeoutMinutes: 60,
  maxTimeoutMinutes: 240,
  notify: true,
};

/** `GET /api/tasks/pi`. */
export interface PiStatus {
  installed: boolean;
  path?: string | null;
  version?: string | null;
  node?: string | null;
  /** Listo para correr con la configuración actual (o por qué no). */
  ready: boolean;
  problem?: string | null;
}

// ---------------------------------------------------------------- skills

/** Quién escribió (o cambió por última vez) una skill. */
export type SkillOrigin = "user" | "agent";

/**
 * Mini skill del agente: una convención corta en markdown (dónde guardar las
 * notas, en qué formato, con qué buscar…). El agente ve el índice (nombre +
 * cuándo usarla) y lee el contenido cuando le hace falta.
 */
export interface Skill {
  /** kebab-case (`notas`, `agenda`…). */
  name: string;
  /** Cuándo usarla, en una oración. */
  description: string;
  /** La convención, en markdown. */
  content: string;
  enabled: boolean;
  createdBy: SkillOrigin;
  /** Segundos Unix. */
  createdAt: number;
  updatedAt: number;
  updatedBy: SkillOrigin;
}

export interface SkillInput {
  name: string;
  description: string;
  content: string;
  enabled: boolean;
}

export const SKILL_NAME_MAX = 40;
export const SKILL_DESCRIPTION_MAX = 300;
export const SKILL_CONTENT_MAX = 6000;
