//! Estado compartido de la API y tipo de error de los handlers.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ceci_protocol::{AiSettings, ApiError, WorkerEvent};
use tokio::sync::broadcast;

use crate::jobs::Jobs;
use crate::{activity, config, conversations, memory, routines, security, skills, tasks, telegram};

/// Estado compartido por todos los handlers (barato de clonar).
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<RwLock<config::FileConfig>>,
    pub jobs: Jobs,
    pub events: broadcast::Sender<WorkerEvent>,
    pub http: reqwest::Client,
    /// Las conversaciones del agente principal (una por canal).
    pub conversations: conversations::Conversations,
    /// Memoria semántica del agente.
    pub memory: memory::Store,
    /// Rutinas del agente (por horario o por evento).
    pub routines: routines::Routines,
    /// Mini skills del agente principal.
    pub skills: skills::Skills,
    /// Tareas en segundo plano (pi y procesos).
    pub tasks: tasks::Tasks,
    /// Última actividad del servidor (para el aviso de inactividad).
    pub activity: activity::Activity,
    /// Conexión con Telegram.
    pub telegram: telegram::Telegram,
    /// Escaneos de seguridad (a lo sumo uno a la vez).
    pub security: security::Security,
    /// Evita dos intentos de apagado a la vez.
    pub powering_off: Arc<tokio::sync::Mutex<()>>,
}

impl AppState {
    /// Carpeta de repos configurada (canónica y existente).
    pub fn root(&self) -> Result<PathBuf, AppError> {
        let root = self.config.read().unwrap().shared.github_root.clone();
        let root = root.ok_or_else(|| AppError::bad("todavía no configuraste la carpeta de repos"))?;
        PathBuf::from(&root).canonicalize().map_err(|_| AppError::bad(format!("la carpeta {root} no existe")))
    }

    /// Avisa a los clientes conectados por `/api/events`.
    pub fn notify(&self, ev: WorkerEvent) {
        let _ = self.events.send(ev);
    }
}

/// Error de un handler: código HTTP + mensaje legible para el usuario.
pub struct AppError(pub StatusCode, pub String);

impl AppError {
    /// 400 con un mensaje.
    pub fn bad(msg: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::warn!("{} {}", self.0, self.1);
        (self.0, Json(ApiError { error: self.1 })).into_response()
    }
}

/// Resultado de un handler que responde JSON.
pub type ApiResult<T> = Result<Json<T>, AppError>;

/// Ajustes de IA tal como los ve el cliente (sin claves).
pub fn ai_settings_of(cfg: &config::FileConfig) -> AiSettings {
    AiSettings {
        providers: cfg.ai.providers.iter().map(config::ProviderConfig::info).collect(),
        default_provider: cfg.ai.default_provider.clone(),
        agent: cfg.ai.agent.clone(),
        memory: cfg.ai.memory.clone(),
        tools: cfg.ai.tools_view(),
    }
}

/// Aplica un cambio a la config, la guarda y devuelve la config nueva.
///
/// El lock de escritura se mantiene durante todo el cambio para que dos
/// pedidos simultáneos no se pisen. Si `f` falla o no se puede guardar, la
/// config en memoria queda como estaba.
pub fn modify_config(
    st: &AppState,
    f: impl FnOnce(&mut config::FileConfig) -> Result<(), AppError>,
) -> Result<config::FileConfig, AppError> {
    let mut current = st.config.write().unwrap();
    let mut cfg = current.clone();
    f(&mut cfg)?;
    config::save(&cfg)?;
    *current = cfg.clone();
    Ok(cfg)
}

/// Como [`modify_config`], para los ajustes de IA: avisa a los clientes y
/// devuelve los ajustes como los ve el cliente.
pub fn update_config(
    st: &AppState,
    f: impl FnOnce(&mut config::FileConfig) -> Result<(), AppError>,
) -> ApiResult<AiSettings> {
    let cfg = modify_config(st, f)?;
    st.notify(WorkerEvent::ConfigChanged);
    Ok(Json(ai_settings_of(&cfg)))
}

/// Proveedor de IA por id, o 400 si no existe.
pub fn provider_of(st: &AppState, id: &str) -> Result<config::ProviderConfig, AppError> {
    st.config
        .read()
        .unwrap()
        .ai
        .provider(id)
        .cloned()
        .ok_or_else(|| AppError::bad(format!("no existe el proveedor {id}")))
}
