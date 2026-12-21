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

// ---------------------------------------------------------------- errores

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
