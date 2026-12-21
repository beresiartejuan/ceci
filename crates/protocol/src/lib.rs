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
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDefaults {
    pub default_provider: Option<String>,
    pub system_prompt: Option<String>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    /// Si falta se usa el `system_prompt` global.
    pub system_prompt: Option<String>,
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    pub message_count: usize,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewConversation {
    pub provider_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationUpdate {
    pub title: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub system_prompt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessage {
    pub content: String,
    pub provider_id: String,
    pub model: String,
    pub temperature: Option<f32>,
}

/// Eventos del stream de una respuesta (SSE desde el worker).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ChatStreamEvent {
    Delta { content: String },
    Reasoning { content: String },
    Done { message: ChatMessage },
    Error { error: String },
}

// ---------------------------------------------------------------- errores

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
