//! ceci-worker: API HTTP + SSE que sólo escucha en la interfaz de Tailscale.

mod agent;
mod ai;
mod chats;
mod cmd;
mod config;
mod context;
mod decisions;
mod exec;
mod files;
mod gh;
mod jobs;
mod memory;
mod power;
mod repos;

use std::collections::HashSet;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, anyhow};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use ceci_protocol::*;
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio::sync::mpsc;
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};

use crate::jobs::Jobs;

#[derive(Clone)]
struct AppState {
    config: Arc<RwLock<config::FileConfig>>,
    jobs: Jobs,
    events: broadcast::Sender<WorkerEvent>,
    http: reqwest::Client,
    /// Conversaciones con una respuesta en curso.
    generating: Arc<std::sync::Mutex<HashSet<String>>>,
    /// Comandos esperando que el usuario los apruebe.
    approvals: agent::Approvals,
    /// Memoria semántica del agente.
    memory: memory::Store,
    /// Evita dos intentos de apagado a la vez.
    powering_off: Arc<tokio::sync::Mutex<()>>,
}

impl AppState {
    fn root(&self) -> Result<PathBuf, AppError> {
        let root = self.config.read().unwrap().shared.github_root.clone();
        let root = root.ok_or_else(|| AppError::bad("todavía no configuraste la carpeta de repos"))?;
        PathBuf::from(&root)
            .canonicalize()
            .map_err(|_| AppError::bad(format!("la carpeta {root} no existe")))
    }

    fn notify(&self, ev: WorkerEvent) {
        let _ = self.events.send(ev);
    }
}

// ---------------------------------------------------------------- errores

struct AppError(StatusCode, String);

impl AppError {
    fn bad(msg: impl Into<String>) -> Self {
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

type ApiResult<T> = Result<Json<T>, AppError>;

// ---------------------------------------------------------------- handlers

async fn status(State(st): State<AppState>) -> ApiResult<WorkerStatus> {
    let github_root = st.config.read().unwrap().shared.github_root.clone();
    let root_exists = github_root.as_deref().is_some_and(|r| std::path::Path::new(r).is_dir());
    let (gh, git) = tokio::join!(gh::status(), cmd::run("git", &["--version"], None));

    let disk_path = github_root.clone().filter(|_| root_exists).map(PathBuf::from).or_else(dirs::home_dir);
    let disk = disk_path.and_then(|p| nix::sys::statvfs::statvfs(&p).ok()).map(|s| DiskInfo {
        total_bytes: s.blocks() as u64 * s.fragment_size() as u64,
        available_bytes: s.blocks_available() as u64 * s.fragment_size() as u64,
    });

    Ok(Json(WorkerStatus {
        hostname: nix::unistd::gethostname().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default(),
        version: env!("CARGO_PKG_VERSION").into(),
        github_root,
        root_exists,
        git_version: git.ok().filter(|o| o.success).map(|o| o.stdout.trim().to_string()),
        gh,
        disk,
    }))
}

async fn get_config(State(st): State<AppState>) -> ApiResult<WorkerConfig> {
    Ok(Json(st.config.read().unwrap().shared.clone()))
}

async fn put_config(State(st): State<AppState>, Json(body): Json<WorkerConfig>) -> ApiResult<WorkerConfig> {
    let mut cfg = st.config.read().unwrap().clone();
    cfg.shared.github_root = match body.github_root.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(config::normalize_root(raw).map_err(|e| AppError::bad(format!("{e:#}")))?.to_string_lossy().into_owned())
        }
        _ => None,
    };
    config::save(&cfg)?;
    *st.config.write().unwrap() = cfg.clone();
    st.notify(WorkerEvent::ConfigChanged);
    st.notify(WorkerEvent::ReposChanged);
    Ok(Json(cfg.shared))
}

async fn list_repos(State(st): State<AppState>) -> ApiResult<Vec<LocalRepo>> {
    let root = st.root()?;
    Ok(Json(repos::list(&root).await))
}

async fn delete_repo(State(st): State<AppState>, Path((owner, name)): Path<(String, String)>) -> Result<StatusCode, AppError> {
    let root = st.root()?;
    if st.jobs.busy(&owner, &name) {
        return Err(AppError(StatusCode::CONFLICT, format!("hay una operación en curso sobre {owner}/{name}")));
    }
    repos::delete(&root, &owner, &name).await.map_err(|e| AppError::bad(format!("{e:#}")))?;
    tracing::info!("repo borrado: {owner}/{name}");
    st.notify(WorkerEvent::ReposChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn clone_repo(State(st): State<AppState>, Json(r): Json<RepoRef>) -> ApiResult<Job> {
    let root = st.root()?;
    let dest = repos::repo_path(&root, &r.owner, &r.name).map_err(|e| AppError::bad(e.to_string()))?;
    if dest.exists() {
        return Err(AppError(StatusCode::CONFLICT, format!("{} ya existe", dest.display())));
    }
    std::fs::create_dir_all(root.join(&r.owner)).context("no se pudo crear la carpeta del owner")?;

    let mut c = cmd::command("gh");
    c.args(["repo", "clone", &format!("{}/{}", r.owner, r.name)])
        .arg(&dest)
        .args(["--", "--progress"]);
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Clone { owner: r.owner, name: r.name }, c, move || {
        st2.notify(WorkerEvent::ReposChanged)
    })?;
    Ok(Json(job))
}

async fn pull_repo(State(st): State<AppState>, Path((owner, name)): Path<(String, String)>) -> ApiResult<Job> {
    let root = st.root()?;
    let path = repos::repo_path(&root, &owner, &name).map_err(|e| AppError::bad(e.to_string()))?;
    if !path.join(".git").exists() {
        return Err(AppError(StatusCode::NOT_FOUND, format!("{owner}/{name} no está descargado")));
    }
    let mut c = cmd::command("git");
    c.args(cmd::GH_CREDENTIAL_ARGS).args(["pull", "--ff-only", "--progress"]).current_dir(&path);
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Pull { owner, name }, c, move || st2.notify(WorkerEvent::ReposChanged))?;
    Ok(Json(job))
}

async fn gh_owners() -> ApiResult<Vec<String>> {
    Ok(Json(gh::owners().await?))
}

#[derive(Deserialize)]
struct OwnerQuery {
    owner: Option<String>,
}

async fn gh_repos(State(st): State<AppState>, Query(q): Query<OwnerQuery>) -> ApiResult<Vec<RemoteRepo>> {
    let owner = q.owner.filter(|o| !o.is_empty());
    if let Some(o) = &owner {
        repos::validate_name(o).map_err(|e| AppError::bad(e.to_string()))?;
    }
    let mut list = gh::remote_repos(owner.as_deref()).await?;
    if let Ok(root) = st.root() {
        for r in &mut list {
            r.cloned = root.join(&r.owner).join(&r.name).join(".git").exists();
        }
    }
    Ok(Json(list))
}

async fn gh_login_device(State(st): State<AppState>) -> ApiResult<Job> {
    let mut c = cmd::command("gh");
    c.args(["auth", "login", "--hostname", "github.com", "--git-protocol", "https", "--web", "--skip-ssh-key"])
        // No hay navegador en el worker: el código se muestra en el cliente.
        .env("BROWSER", "true")
        .env_remove("GH_PROMPT_DISABLED");
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Login, c, move || st2.notify(WorkerEvent::AuthChanged))?;
    Ok(Json(job))
}

async fn gh_login_token(State(st): State<AppState>, Json(body): Json<TokenLogin>) -> Result<StatusCode, AppError> {
    gh::login_with_token(&body.token).await.map_err(|e| AppError::bad(format!("{e:#}")))?;
    st.notify(WorkerEvent::AuthChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn gh_logout(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    gh::logout().await?;
    st.notify(WorkerEvent::AuthChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn file_roots() -> ApiResult<SearchRootsInfo> {
    Ok(Json(files::roots_info()))
}

async fn search_files(Json(req): Json<FileSearchRequest>) -> ApiResult<FileSearchResponse> {
    // El recorrido es bloqueante (y usa sus propios hilos): fuera del runtime async.
    let res = tokio::task::spawn_blocking(move || files::search(&req))
        .await
        .map_err(|e| anyhow!("la búsqueda falló: {e}"))?
        .map_err(|e| AppError::bad(format!("{e:#}")))?;
    tracing::info!("búsqueda: {} resultados, {} entradas, {} ms", res.entries.len(), res.scanned, res.elapsed_ms);
    Ok(Json(res))
}

// ---------------------------------------------------------------- IA

fn ai_settings_of(cfg: &config::FileConfig) -> AiSettings {
    AiSettings {
        providers: cfg.ai.providers.iter().map(config::ProviderConfig::info).collect(),
        default_provider: cfg.ai.default_provider.clone(),
        agent: cfg.ai.agent.clone(),
        memory: cfg.ai.memory.clone(),
        tools: cfg.ai.tools.clone(),
    }
}

/// Aplica un cambio a la config, la guarda y devuelve los ajustes de IA.
fn update_config(st: &AppState, f: impl FnOnce(&mut config::FileConfig) -> Result<(), AppError>) -> ApiResult<AiSettings> {
    let mut cfg = st.config.read().unwrap().clone();
    f(&mut cfg)?;
    config::save(&cfg)?;
    let settings = ai_settings_of(&cfg);
    *st.config.write().unwrap() = cfg;
    st.notify(WorkerEvent::ConfigChanged);
    Ok(Json(settings))
}

async fn ai_settings(State(st): State<AppState>) -> ApiResult<AiSettings> {
    Ok(Json(ai_settings_of(&st.config.read().unwrap())))
}

async fn ai_upsert_provider(State(st): State<AppState>, Json(input): Json<AiProviderInput>) -> ApiResult<AiSettings> {
    let id = input.id.trim().to_lowercase();
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(AppError::bad("el id sólo puede tener letras, números, - y _"));
    }
    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::bad("la URL base tiene que empezar con http:// o https://"));
    }
    let name = Some(input.name.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
    let default_model = input.default_model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());

    update_config(&st, |cfg| {
        let existing = cfg.ai.providers.iter().position(|p| p.id == id);
        let mut provider = match existing {
            Some(i) => cfg.ai.providers[i].clone(),
            None => config::ProviderConfig {
                id: id.clone(),
                name: name.clone(),
                base_url: base_url.clone(),
                api_key: None,
                api_key_env: None,
                default_model: None,
                headers: Default::default(),
            },
        };
        provider.name = name;
        provider.base_url = base_url;
        provider.default_model = default_model;
        match input.api_key.as_deref().map(str::trim) {
            Some("") => provider.api_key = None,
            Some(key) => provider.api_key = Some(key.to_string()),
            None => {}
        }
        match existing {
            Some(i) => cfg.ai.providers[i] = provider,
            None => cfg.ai.providers.push(provider),
        }
        if cfg.ai.default_provider.is_none() {
            cfg.ai.default_provider = Some(id.clone());
        }
        Ok(())
    })
}

async fn ai_delete_provider(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<AiSettings> {
    update_config(&st, |cfg| {
        let before = cfg.ai.providers.len();
        cfg.ai.providers.retain(|p| p.id != id);
        if cfg.ai.providers.len() == before {
            return Err(AppError(StatusCode::NOT_FOUND, format!("no existe el proveedor {id}")));
        }
        if cfg.ai.default_provider.as_deref() == Some(id.as_str()) {
            cfg.ai.default_provider = cfg.ai.providers.first().map(|p| p.id.clone());
        }
        Ok(())
    })
}

async fn ai_set_defaults(State(st): State<AppState>, Json(d): Json<AiDefaults>) -> ApiResult<AiSettings> {
    update_config(&st, |cfg| {
        if let Some(id) = &d.default_provider {
            if cfg.ai.provider(id).is_none() {
                return Err(AppError::bad(format!("no existe el proveedor {id}")));
            }
        }
        cfg.ai.default_provider = d.default_provider;
        Ok(())
    })
}

async fn ai_set_tools(State(st): State<AppState>, Json(t): Json<ToolSettings>) -> ApiResult<AiSettings> {
    if t.trust_level >= TRUST_LEVELS {
        return Err(AppError::bad(format!("el nivel de confianza va de 0 a {}", TRUST_LEVELS - 1)));
    }
    if !(5..=600).contains(&t.timeout_secs) {
        return Err(AppError::bad("el tiempo máximo tiene que estar entre 5 y 600 segundos"));
    }
    if let Some(cwd) = t.default_cwd.as_deref().filter(|c| !c.trim().is_empty()) {
        exec::resolve_cwd(Some(cwd), None).map_err(|e| AppError::bad(format!("{e:#}")))?;
    }
    update_config(&st, |cfg| {
        if let Some(id) = &t.decision_provider_id {
            if cfg.ai.provider(id).is_none() {
                return Err(AppError::bad(format!("no existe el proveedor {id}")));
            }
        }
        cfg.ai.tools = ToolSettings {
            decision_model: t.decision_model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            default_cwd: t.default_cwd.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            ..t
        };
        Ok(())
    })
}

/// Prueba el juez con un comando, sin ejecutarlo.
async fn ai_evaluate_command(State(st): State<AppState>, Json(req): Json<EvaluateCommand>) -> ApiResult<CommandEvaluation> {
    let command = req.command.trim();
    if command.is_empty() {
        return Err(AppError::bad("escribí un comando"));
    }
    let ai_cfg = st.config.read().unwrap().ai.clone();
    let provider = ai_cfg.tools.decision_provider_id.as_deref().and_then(|id| ai_cfg.provider(id));
    let cwd = exec::resolve_cwd(None, ai_cfg.tools.default_cwd.as_deref()).map(|p| p.display().to_string()).unwrap_or_default();
    let (verdict, rule, risk, error) =
        agent::evaluate(&st.http, &ai_cfg.tools, provider, command, &cwd, req.request.as_deref()).await;
    Ok(Json(CommandEvaluation {
        auto_approve: verdict.auto_approve,
        reason: verdict.reason,
        rule: rule.map(str::to_string),
        risk,
        error,
    }))
}

async fn ai_answer_approval(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(a): Json<ApprovalAnswer>,
) -> Result<StatusCode, AppError> {
    agent::answer(&st.approvals, &id, a.approve).map_err(|e| AppError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

fn provider_of(st: &AppState, id: &str) -> Result<config::ProviderConfig, AppError> {
    st.config.read().unwrap().ai.provider(id).cloned().ok_or_else(|| AppError::bad(format!("no existe el proveedor {id}")))
}

async fn ai_models(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Vec<String>> {
    let provider = provider_of(&st, &id)?;
    Ok(Json(ai::list_models(&st.http, &provider, &[]).await.map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?))
}

/// Modelos de decisión del proveedor (los que sirve la Decisions API).
async fn ai_decision_models(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Vec<String>> {
    let provider = provider_of(&st, &id)?;
    let models = ai::list_models(&st.http, &provider, &[("output_modalities", "decisions")])
        .await
        .map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(models))
}

// ---------------------------------------------------------------- memoria

fn embedder_of(st: &AppState, settings: &MemorySettings) -> Result<memory::Embedder, AppError> {
    let id = settings.provider_id.as_deref().ok_or_else(|| AppError::bad("elegí el proveedor de embeddings de la memoria"))?;
    Ok(memory::Embedder { http: st.http.clone(), provider: provider_of(st, id)?, model: settings.model.clone() })
}

fn embedder(st: &AppState) -> Result<memory::Embedder, AppError> {
    let settings = st.config.read().unwrap().ai.memory.clone();
    embedder_of(st, &settings)
}

/// Memoria para una respuesta del agente, si está activada y bien configurada.
fn memory_ctx(st: &AppState, ai_cfg: &config::AiConfig) -> Option<agent::MemoryCtx> {
    let settings = ai_cfg.memory.clone();
    if !settings.enabled {
        return None;
    }
    let embedder = embedder_of(st, &settings).ok()?;
    Some(agent::MemoryCtx { store: st.memory.clone(), embedder, settings })
}

fn memory_err(e: anyhow::Error) -> AppError {
    AppError(StatusCode::BAD_GATEWAY, format!("{e:#}"))
}

async fn ai_set_memory(State(st): State<AppState>, Json(mut m): Json<MemorySettings>) -> ApiResult<AiSettings> {
    m.model = m.model.trim().to_string();
    if m.model.is_empty() {
        return Err(AppError::bad("elegí un modelo de embeddings"));
    }
    if !(1..=20).contains(&m.recall_k) {
        return Err(AppError::bad("la cantidad de recuerdos va de 1 a 20"));
    }
    if !(0.0..=1.0).contains(&m.min_score) {
        return Err(AppError::bad("la similitud mínima va de 0 a 1"));
    }
    m.provider_id = m.provider_id.filter(|p| !p.is_empty());
    if m.enabled && m.provider_id.is_none() {
        return Err(AppError::bad("para activar la memoria elegí un proveedor de embeddings"));
    }
    update_config(&st, |cfg| {
        if let Some(id) = &m.provider_id {
            if cfg.ai.provider(id).is_none() {
                return Err(AppError::bad(format!("no existe el proveedor {id}")));
            }
        }
        cfg.ai.memory = m;
        Ok(())
    })
}

async fn list_memory(State(st): State<AppState>) -> ApiResult<Vec<MemoryItem>> {
    Ok(Json(st.memory.list().await?))
}

async fn add_memory(State(st): State<AppState>, Json(req): Json<NewMemory>) -> ApiResult<MemoryItem> {
    let e = embedder(&st)?;
    memory::clean_text(&req.text).map_err(|e| AppError::bad(format!("{e:#}")))?;
    let item = match st.memory.add(&e, &req.text, MemorySource::User).await.map_err(memory_err)? {
        memory::Saved::New(item) | memory::Saved::Replaced(item, _) => item,
    };
    Ok(Json(item))
}

async fn delete_memory(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    match st.memory.delete(&id).await? {
        Some(_) => Ok(StatusCode::NO_CONTENT),
        None => Err(AppError(StatusCode::NOT_FOUND, "no existe ese recuerdo".into())),
    }
}

async fn search_memory(State(st): State<AppState>, Json(req): Json<MemorySearch>) -> ApiResult<Vec<MemoryHit>> {
    let query = req.query.trim();
    if query.is_empty() {
        return Err(AppError::bad("escribí qué buscar"));
    }
    let e = embedder(&st)?;
    let limit = req.limit.unwrap_or(10).clamp(1, 50);
    // Desde Ajustes se muestran todos los parecidos, con su puntaje.
    Ok(Json(st.memory.search(&e, query, limit, 0.0).await.map_err(memory_err)?))
}

async fn reindex_memory(State(st): State<AppState>) -> ApiResult<ReindexResult> {
    let e = embedder(&st)?;
    let count = st.memory.reindex(&e).await.map_err(memory_err)?;
    tracing::info!("memoria reindexada con {}: {count} recuerdos", e.model);
    Ok(Json(ReindexResult { count }))
}

// ---------------------------------------------------------------- apagado

async fn power_off(State(st): State<AppState>, Json(req): Json<PowerOff>) -> Result<StatusCode, AppError> {
    let password = zeroize::Zeroizing::new(req.password);
    let Ok(_lock) = st.powering_off.try_lock() else {
        return Err(AppError(StatusCode::CONFLICT, "ya hay un apagado en curso".into()));
    };
    match power::poweroff(password).await {
        Ok(()) => {
            tracing::warn!("apagando el worker a pedido del cliente");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(power::PowerError::WrongPassword) => {
            tracing::warn!("intento de apagado con contraseña incorrecta");
            Err(AppError(StatusCode::FORBIDDEN, "contraseña de sudo incorrecta".into()))
        }
        Err(power::PowerError::NotAllowed) => {
            Err(AppError(StatusCode::FORBIDDEN, "el usuario del worker no puede usar sudo para apagar".into()))
        }
        Err(power::PowerError::Other(e)) => Err(AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))),
    }
}

/// Clave de `generating` del chat principal.
const MAIN_CHAT: &str = "main";

async fn ai_set_agent(State(st): State<AppState>, Json(mut a): Json<AgentProfile>) -> ApiResult<AiSettings> {
    a.name = a.name.trim().to_string();
    if a.name.is_empty() {
        a.name = DEFAULT_AGENT_NAME.into();
    }
    if a.name.chars().count() > 40 {
        return Err(AppError::bad("el nombre puede tener hasta 40 caracteres"));
    }
    a.profile = a.profile.trim().to_string();
    if !(8_000..=2_000_000).contains(&a.context_limit) {
        return Err(AppError::bad("el límite de contexto va de 8.000 a 2.000.000 tokens"));
    }
    if a.compact_at < 4_000 || a.compact_at >= a.context_limit {
        return Err(AppError::bad("la compactación tiene que empezar antes del límite de contexto (y desde 4.000 tokens)"));
    }
    update_config(&st, |cfg| {
        cfg.ai.agent = a;
        Ok(())
    })
}

async fn get_chat() -> ApiResult<Conversation> {
    let conv = tokio::task::spawn_blocking(chats::load).await.map_err(|e| anyhow!("{e}"))??;
    Ok(Json(conv))
}

/// Sistema y herramientas como en una respuesta con comandos habilitados.
fn chat_context_of(st: &AppState) -> anyhow::Result<(ContextInfo, String, config::AiConfig)> {
    let ai_cfg = st.config.read().unwrap().ai.clone();
    let tools = Some(ai_cfg.tools.clone()).filter(|t| t.enabled);
    let memory = memory_ctx(st, &ai_cfg).is_some();
    let system_prompt = agent::system_prompt(&ai_cfg.agent, tools.as_ref(), memory);
    let mut defs = Vec::new();
    if tools.is_some() {
        defs.extend(ai::run_command_tool().as_array().cloned().unwrap_or_default());
    }
    if memory {
        defs.extend(ai::memory_tools().as_array().cloned().unwrap_or_default());
    }
    let defs = Some(serde_json::Value::Array(defs)).filter(|d| d.as_array().is_some_and(|a| !a.is_empty()));
    let conv = chats::load()?;
    Ok((agent::context_info(&system_prompt, &conv, defs.as_ref(), &ai_cfg.agent), system_prompt, ai_cfg))
}

async fn chat_context(State(st): State<AppState>) -> ApiResult<ContextInfo> {
    Ok(Json(chat_context_of(&st)?.0))
}

/// Compacta el historial ya, sin esperar a llegar al umbral.
async fn compact_chat(State(st): State<AppState>) -> ApiResult<Conversation> {
    if !st.generating.lock().unwrap().insert(MAIN_CHAT.to_string()) {
        return Err(AppError(StatusCode::CONFLICT, "hay una respuesta en curso".into()));
    }
    let _guard = GeneratingGuard(st.generating.clone(), MAIN_CHAT.to_string());
    let (_, system_prompt, ai_cfg) = chat_context_of(&st)?;
    let mut conv = chats::load()?;
    let provider_id = conv.provider_id.clone().or(ai_cfg.default_provider.clone()).ok_or_else(|| AppError::bad("no hay proveedor"))?;
    let provider = provider_of(&st, &provider_id)?;
    let model = conv
        .model
        .clone()
        .or(provider.default_model.clone())
        .ok_or_else(|| AppError::bad("no hay modelo para resumir"))?;
    // Al forzar, se conserva literal sólo lo más reciente (≈ un cuarto del umbral).
    let index = context::compact(&st.http, &provider, &model, &mut conv, &system_prompt, ai_cfg.agent.compact_at)
        .await
        .map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    if index.is_none() {
        return Err(AppError::bad("no hay nada viejo para compactar: todo el historial es reciente"));
    }
    chats::save(&conv)?;
    Ok(Json(conv))
}

/// Borra el historial del chat principal.
async fn clear_chat(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    if st.generating.lock().unwrap().contains(MAIN_CHAT) {
        return Err(AppError(StatusCode::CONFLICT, "hay una respuesta en curso".into()));
    }
    // Se conserva el último proveedor y modelo usados.
    let conv = chats::load().unwrap_or_default();
    chats::save(&Conversation { updated_at: chats::now(), messages: Vec::new(), ..conv })?;
    Ok(StatusCode::NO_CONTENT)
}

/// Libera la marca de "generando" aunque la tarea termine por error.
struct GeneratingGuard(Arc<std::sync::Mutex<HashSet<String>>>, String);
impl Drop for GeneratingGuard {
    fn drop(&mut self) {
        self.0.lock().unwrap().remove(&self.1);
    }
}

async fn send_message(
    State(st): State<AppState>,
    Json(req): Json<SendMessage>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, AppError> {
    let content = req.content.trim().to_string();
    if content.is_empty() {
        return Err(AppError::bad("el mensaje está vacío"));
    }
    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Err(AppError::bad("elegí un modelo"));
    }
    let provider = provider_of(&st, &req.provider_id)?;
    if !st.generating.lock().unwrap().insert(MAIN_CHAT.to_string()) {
        return Err(AppError(StatusCode::CONFLICT, "ya hay una respuesta en curso".into()));
    }
    let guard = GeneratingGuard(st.generating.clone(), MAIN_CHAT.to_string());
    let mut conv = chats::load()?;

    let now = chats::now();
    conv.messages.push(ChatMessage {
        role: ChatRole::User,
        content,
        reasoning: None,
        created_at: now,
        provider_id: None,
        model: None,
        incomplete: false,
        error: None,
        tool_calls: vec![],
        recalled: vec![],
        compaction: None,
    });
    conv.provider_id = Some(provider.id.clone());
    conv.model = Some(model.clone());
    conv.updated_at = now;
    chats::save(&conv)?;

    let ai_cfg = st.config.read().unwrap().ai.clone();
    let tools = Some(ai_cfg.tools.clone()).filter(|t| req.allow_tools && t.enabled);
    let memory = memory_ctx(&st, &ai_cfg);
    let system_prompt = agent::system_prompt(&ai_cfg.agent, tools.as_ref(), memory.is_some());
    let decision_provider =
        ai_cfg.tools.decision_provider_id.as_deref().and_then(|id| ai_cfg.provider(id)).cloned();
    let user_request = conv.messages.last().map(|m| m.content.clone()).unwrap_or_default();
    let (tx, rx) = mpsc::channel::<ChatStreamEvent>(256);
    let turn = agent::Turn {
        http: st.http.clone(),
        provider,
        model,
        temperature: req.temperature,
        system_prompt,
        conv,
        agent: ai_cfg.agent.clone(),
        tools,
        decision_provider,
        user_request,
        approvals: st.approvals.clone(),
        memory,
    };
    tokio::spawn(async move {
        let _guard = guard;
        agent::run(turn, tx).await;
    });

    let stream = ReceiverStream::new(rx).filter_map(|ev| Some(Ok(Event::default().json_data(ev).ok()?)));
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

async fn list_jobs(State(st): State<AppState>) -> ApiResult<Vec<Job>> {
    Ok(Json(st.jobs.list()))
}

async fn sse_events(State(st): State<AppState>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = BroadcastStream::new(st.events.subscribe()).filter_map(|ev| {
        let ev = ev.ok()?; // si el cliente se atrasó, se saltean eventos
        Some(Ok(Event::default().json_data(ev).ok()?))
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

// ---------------------------------------------------------------- arranque

/// Por seguridad sólo escuchamos en la IP de Tailscale, salvo que se
/// indique otra cosa con `bind` en la config o `CECI_BIND`.
async fn bind_addr(cfg: &config::FileConfig) -> anyhow::Result<SocketAddr> {
    if let Some(addr) = cfg.bind_override() {
        return addr.parse().with_context(|| format!("bind inválido: {addr}"));
    }
    let port = cfg.port();
    let out = cmd::run_ok("tailscale", &["ip", "-4"], None).await.context("no se pudo obtener la IP de Tailscale")?;
    let ip = out.lines().next().ok_or_else(|| anyhow!("tailscale no devolvió ninguna IP"))?.trim();
    Ok(SocketAddr::new(ip.parse()?, port))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let (events, _) = broadcast::channel(256);
    let cfg = config::load();
    tracing::info!("config: {}", config::config_path().display());
    let state = AppState {
        config: Arc::new(RwLock::new(cfg.clone())),
        jobs: Jobs::new(events.clone()),
        events,
        http: ai::http_client(),
        generating: Default::default(),
        approvals: Default::default(),
        memory: Default::default(),
        powering_off: Default::default(),
    };

    let app = Router::new()
        .route("/api/status", get(status))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/repos", get(list_repos))
        .route("/api/repos/clone", post(clone_repo))
        .route("/api/repos/{owner}/{name}", delete(delete_repo))
        .route("/api/repos/{owner}/{name}/pull", post(pull_repo))
        .route("/api/github/owners", get(gh_owners))
        .route("/api/github/repos", get(gh_repos))
        .route("/api/github/login/device", post(gh_login_device))
        .route("/api/github/login/token", post(gh_login_token))
        .route("/api/github/logout", post(gh_logout))
        .route("/api/files/roots", get(file_roots))
        .route("/api/files/search", post(search_files))
        .route("/api/ai/settings", get(ai_settings))
        .route("/api/ai/defaults", put(ai_set_defaults))
        .route("/api/ai/providers", put(ai_upsert_provider))
        .route("/api/ai/providers/{id}", delete(ai_delete_provider))
        .route("/api/ai/providers/{id}/models", get(ai_models))
        .route("/api/ai/providers/{id}/decision-models", get(ai_decision_models))
        .route("/api/ai/agent", put(ai_set_agent))
        .route("/api/ai/chat", get(get_chat).delete(clear_chat))
        .route("/api/ai/chat/messages", post(send_message))
        .route("/api/ai/chat/context", get(chat_context))
        .route("/api/ai/chat/compact", post(compact_chat))
        .route("/api/ai/memory/settings", put(ai_set_memory))
        .route("/api/ai/memory", get(list_memory).post(add_memory))
        .route("/api/ai/memory/search", post(search_memory))
        .route("/api/ai/memory/reindex", post(reindex_memory))
        .route("/api/ai/memory/{id}", delete(delete_memory))
        .route("/api/system/poweroff", post(power_off))
        .route("/api/ai/tools", put(ai_set_tools))
        .route("/api/ai/tools/evaluate", post(ai_evaluate_command))
        .route("/api/ai/approvals/{id}", post(ai_answer_approval))
        .route("/api/jobs", get(list_jobs))
        .route("/api/events", get(sse_events))
        .with_state(state);

    // Tailscale puede tardar en levantar al arrancar la máquina: reintentamos.
    let addr = loop {
        match bind_addr(&cfg).await {
            Ok(a) => break a,
            Err(e) => {
                tracing::warn!("{e:#}; reintento en 5s");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("no se pudo escuchar en {addr}"))?;
    tracing::info!("ceci-worker {} escuchando en http://{addr}", env!("CARGO_PKG_VERSION"));
    axum::serve(listener, app).await?;
    Ok(())
}
