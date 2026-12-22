//! Protocolo compartido entre `ceci-worker` y el cliente Tauri.
//!
//! Todo lo que viaja por la red está definido acá, así el compilador
//! garantiza que ambos lados hablan el mismo idioma. Los nombres se
//! serializan en camelCase para que el frontend (TypeScript) los use tal cual.

use serde::{Deserialize, Serialize};

/// Puerto por defecto donde escucha el worker.
pub const DEFAULT_PORT: u16 = 7878;

// ---------------------------------------------------------------- estado

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStatus {
    pub hostname: String,
    pub version: String,
    pub github_root: Option<String>,
    pub root_exists: bool,
    pub git_version: Option<String>,
    pub gh: GhStatus,
    pub disk: Option<DiskInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub logged_in: bool,
    pub account: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

// ---------------------------------------------------------------- config

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerConfig {
    /// Carpeta raíz con la estructura `{root}/{owner}/{repo}`.
    pub github_root: Option<String>,
}

// ---------------------------------------------------------------- repos locales

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRepo {
    pub owner: String,
    pub name: String,
    pub path: String,
    /// Espacio real en disco (como `du`), incluyendo `.git`.
    pub size_bytes: u64,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// Cantidad de archivos modificados / sin trackear.
    pub changed_files: u32,
    pub remote_url: Option<String>,
    pub head: Option<CommitInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    /// ISO 8601
    pub date: String,
}

// ---------------------------------------------------------------- repos en GitHub

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepo {
    pub owner: String,
    pub name: String,
    pub description: Option<String>,
    pub is_private: bool,
    pub is_fork: bool,
    pub is_archived: bool,
    /// Tamaño reportado por GitHub, en KB.
    pub disk_usage_kb: u64,
    pub updated_at: Option<String>,
    pub url: String,
    pub language: Option<String>,
    /// Ya existe en `{root}/{owner}/{name}` en el worker.
    pub cloned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenLogin {
    pub token: String,
}

// ---------------------------------------------------------------- jobs

/// Operación larga ejecutándose en el worker (clone, pull, login...).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u64,
    pub kind: JobKind,
    pub state: JobState,
    /// Últimas líneas de salida del proceso.
    pub log: Vec<String>,
    /// Último porcentaje de progreso detectado (0-100).
    pub progress: Option<u8>,
    /// Sólo para logins: código que hay que ingresar en GitHub.
    pub device_code: Option<DeviceCode>,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobKind {
    Clone { owner: String, name: String },
    Pull { owner: String, name: String },
    Login,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobState {
    Running,
    Succeeded,
    Failed { error: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    pub code: String,
    pub url: String,
}

// ---------------------------------------------------------------- eventos (SSE)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkerEvent {
    Job { job: Job },
    ReposChanged,
    AuthChanged,
    ConfigChanged,
}

// ---------------------------------------------------------------- búsqueda de archivos

/// Carpetas donde el worker permite buscar (y cualquier subcarpeta de ellas).
pub const SEARCH_ROOTS: [&str; 4] = ["/home", "/mnt", "/opt", "/media"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    #[default]
    Any,
    File,
    Dir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchRequest {
    /// Palabras (todas deben aparecer en el nombre, sin importar mayúsculas)
    /// o un glob si contiene `*`, `?` o `[`, por ejemplo `*.pdf`.
    pub query: String,
    /// Carpetas donde buscar; vacío = todas las de `SEARCH_ROOTS`.
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub kind: FileKind,
    #[serde(default)]
    pub include_hidden: bool,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    /// Segundos desde epoch.
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResponse {
    pub entries: Vec<FileEntry>,
    /// Se alcanzó el límite de resultados.
    pub truncated: bool,
    /// Se cortó por tiempo.
    pub timed_out: bool,
    /// Entradas recorridas.
    pub scanned: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRootsInfo {
    /// Raíces permitidas que existen en el worker.
    pub roots: Vec<String>,
    pub ignored_dirs: Vec<String>,
}

// ---------------------------------------------------------------- IA (APIs estilo OpenAI)

/// Proveedor tal como lo ve el cliente: la clave nunca sale del worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderInfo {
    pub id: String,
    pub name: String,
    /// Base de la API, por ejemplo `https://openrouter.ai/api/v1`.
    pub base_url: String,
    pub has_api_key: bool,
    /// Si la clave sale de una variable de entorno del worker.
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
}

/// Alta o edición de un proveedor desde el cliente.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderInput {
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// `None` = no tocar la clave guardada; `Some("")` = borrarla.
    pub api_key: Option<String>,
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettings {
    pub providers: Vec<AiProviderInfo>,
    pub default_provider: Option<String>,
    #[serde(default)]
    pub agent: AgentProfile,
    #[serde(default)]
    pub memory: MemorySettings,
    #[serde(default)]
    pub tools: ToolSettings,
}

pub const DEFAULT_AGENT_NAME: &str = "Ceci";
/// Tope de tokens que recibe el modelo en cada pedido.
pub const DEFAULT_CONTEXT_LIMIT: usize = 400_000;
/// Al pasar este tamaño, el historial viejo se resume (compactación).
pub const DEFAULT_COMPACT_AT: usize = 120_000;

/// Identidad del agente principal: el único chat de Ceci.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    #[serde(default = "default_agent_name")]
    pub name: String,
    /// Personalidad, rol e instrucciones: va en el mensaje de sistema.
    #[serde(default)]
    pub profile: String,
    /// Tokens máximos de contexto (estimados) por pedido.
    #[serde(default = "default_context_limit")]
    pub context_limit: usize,
    /// Tamaño de contexto a partir del cual se compacta el historial.
    #[serde(default = "default_compact_at")]
    pub compact_at: usize,
}

fn default_agent_name() -> String {
    DEFAULT_AGENT_NAME.into()
}

fn default_context_limit() -> usize {
    DEFAULT_CONTEXT_LIMIT
}

fn default_compact_at() -> usize {
    DEFAULT_COMPACT_AT
}

impl Default for AgentProfile {
    fn default() -> Self {
        Self {
            name: default_agent_name(),
            profile: String::new(),
            context_limit: DEFAULT_CONTEXT_LIMIT,
            compact_at: DEFAULT_COMPACT_AT,
        }
    }
}

pub const DEFAULT_EMBEDDING_MODEL: &str = "embeddinggemma:300m";

/// Memoria semántica del agente: recuerdos con embeddings, guardados en el worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySettings {
    #[serde(default)]
    pub enabled: bool,
    /// Proveedor que sirve `/embeddings` (por ejemplo Ollama en el worker).
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default = "default_embedding_model")]
    pub model: String,
    /// Buscar recuerdos relevantes antes de cada respuesta.
    #[serde(default = "yes")]
    pub auto_recall: bool,
    /// Cuántos recuerdos como máximo se le dan al modelo.
    #[serde(default = "default_recall_k")]
    pub recall_k: usize,
    /// Similitud mínima (coseno, 0-1) para considerar relevante un recuerdo.
    #[serde(default = "default_min_score")]
    pub min_score: f32,
}

fn default_embedding_model() -> String {
    DEFAULT_EMBEDDING_MODEL.into()
}
fn yes() -> bool {
    true
}
fn default_recall_k() -> usize {
    5
}
/// Calibrado con embeddinggemma: lo relevante da ~0.3-0.5 contra una
/// consulta y lo que no tiene que ver, menos de ~0.3.
fn default_min_score() -> f32 {
    0.3
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider_id: None,
            model: default_embedding_model(),
            auto_recall: true,
            recall_k: default_recall_k(),
            min_score: default_min_score(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemorySource {
    /// La guardó el agente con la herramienta `remember`.
    Agent,
    /// La cargaste vos desde Ajustes.
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryItem {
    pub id: String,
    pub text: String,
    pub source: MemorySource,
    pub created_at: u64,
    pub updated_at: u64,
    /// Modelo de embeddings con el que se indexó.
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHit {
    pub id: String,
    pub text: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMemory {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearch {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReindexResult {
    pub count: usize,
}

/// Pedido de apagado. La contraseña de sudo sólo viaja en este pedido:
/// no se guarda ni se muestra en logs.
#[derive(Clone, Serialize, Deserialize)]
pub struct PowerOff {
    pub password: String,
}

impl std::fmt::Debug for PowerOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PowerOff { password: <oculta> }")
    }
}

/// Niveles de confianza: cuanto más alto, más comandos se aprueban solos.
pub const TRUST_LEVELS: u8 = 5;

/// Herramientas de la IA (por ahora: ejecutar comandos en el worker).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSettings {
    /// La IA puede pedir ejecutar comandos.
    #[serde(default)]
    pub enabled: bool,
    /// 0 = preguntar siempre … 4 = aprobar todo salvo reglas fijas.
    #[serde(default = "default_trust")]
    pub trust_level: u8,
    /// Modelo de decisión que evalúa el riesgo de cada comando (por ejemplo
    /// `liquid/d1.3` en OpenRouter, vía su Decisions API).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model: Option<String>,
    /// Carpeta de trabajo por defecto (si falta, el HOME del worker).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cwd: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

fn default_trust() -> u8 {
    1
}
fn default_timeout() -> u64 {
    60
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            trust_level: default_trust(),
            decision_provider_id: None,
            decision_model: None,
            default_cwd: None,
            timeout_secs: default_timeout(),
        }
    }
}

/// Evaluación de riesgo de un comando hecha por el modelo de decisión.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskAssessment {
    /// Riesgo esperado, continuo entre 0 (solo lectura) y 3 (peligroso).
    pub score: f32,
    /// Nivel más probable (0-3).
    pub level: u8,
    /// Probabilidad de cada nivel 0-3.
    pub probabilities: Vec<f32>,
    /// Probabilidad de que el comando tenga sentido para el pedido.
    pub on_task: Option<f32>,
    pub model: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionBy {
    /// Esperando la respuesta del usuario.
    Pending,
    /// Aprobado solo, según el nivel de confianza.
    Auto,
    /// Lo decidió el usuario.
    User,
    /// Nadie respondió a tiempo.
    Timeout,
    /// Se canceló la respuesta.
    Cancelled,
    /// La llamada era inválida (herramienta desconocida, sin comando...).
    Invalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDecision {
    pub approved: bool,
    pub by: DecisionBy,
    pub reason: String,
    /// Regla fija que obligó a preguntar, si hubo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskAssessment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub exit_code: Option<i32>,
    /// stdout y stderr mezclados, recortados si son muy largos.
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
}

/// Pedido de herramienta hecho por el modelo, con su decisión y resultado.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    /// Argumentos tal como los mandó el modelo (JSON).
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ToolDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<CommandResult>,
    /// Resultado de herramientas que no son comandos (memoria).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalAnswer {
    pub approve: bool,
}

/// Prueba del juez de comandos (Ajustes → "Probar").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateCommand {
    pub command: String,
    pub request: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandEvaluation {
    pub auto_approve: bool,
    pub reason: String,
    pub rule: Option<String>,
    pub risk: Option<RiskAssessment>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDefaults {
    pub default_provider: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    /// Razonamiento que algunos modelos exponen (OpenRouter, DeepSeek…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// La respuesta se cortó (cancelada o error a mitad de camino).
    #[serde(default)]
    pub incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Herramientas que pidió el modelo en este paso (con decisión y resultado).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallRecord>,
    /// Recuerdos que se le dieron al modelo antes de responder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recalled: Vec<MemoryHit>,
    /// Si está, este mensaje (rol `system`) es el resumen de todo lo
    /// anterior: el modelo recibe el resumen y lo que sigue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionInfo>,
}

impl ChatMessage {
    /// Mensaje sin metadatos (modelo, herramientas, errores…), que se
    /// completan con la sintaxis de actualización de structs.
    pub fn new(role: ChatRole, content: impl Into<String>, created_at: u64) -> Self {
        Self {
            role,
            content: content.into(),
            reasoning: None,
            created_at,
            provider_id: None,
            model: None,
            incomplete: false,
            error: None,
            tool_calls: Vec::new(),
            recalled: Vec::new(),
            compaction: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionInfo {
    /// Mensajes que se resumieron en esta compactación.
    pub messages: usize,
    /// Tokens estimados del contexto antes y después de compactar.
    pub tokens_before: usize,
    pub tokens_after: usize,
}

/// Tamaño estimado del contexto del agente principal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInfo {
    pub tokens: usize,
    pub limit: usize,
    pub compact_at: usize,
}

/// El chat principal (hay uno solo, guardado en el worker).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    #[serde(default)]
    pub updated_at: u64,
    /// Último proveedor y modelo usados.
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessage {
    pub content: String,
    pub provider_id: String,
    pub model: String,
    pub temperature: Option<f32>,
    /// Permitir que la IA ejecute comandos en esta respuesta.
    #[serde(default)]
    pub allow_tools: bool,
}

/// Eventos del stream de una respuesta (SSE desde el worker).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatStreamEvent {
    Delta {
        content: String,
    },
    Reasoning {
        content: String,
    },
    /// La IA pidió (o se actualizó) una herramienta: decisión, resultado…
    ToolCall {
        call: ToolCallRecord,
    },
    /// Tamaño del contexto que se le manda al modelo en este paso.
    Context {
        info: ContextInfo,
    },
    /// Empezó una compactación del historial.
    Compacting,
    /// El resumen quedó guardado en `index` del historial.
    Compacted {
        index: usize,
        message: ChatMessage,
    },
    /// Recuerdos encontrados para esta respuesta (antes del primer texto).
    Recalled {
        hits: Vec<MemoryHit>,
    },
    /// Hace falta que el usuario apruebe o rechace el comando.
    ApprovalRequired {
        approval_id: String,
        call: ToolCallRecord,
    },
    /// Terminó un paso intermedio (texto + herramientas); sigue otro.
    StepDone {
        message: ChatMessage,
    },
    Done {
        message: ChatMessage,
    },
    Error {
        error: String,
    },
}

// ---------------------------------------------------------------- errores

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
