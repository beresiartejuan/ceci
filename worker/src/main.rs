//! ceci-worker: API HTTP + SSE que sólo escucha en la interfaz de Tailscale.

mod ai;
mod chats;
mod cmd;
mod config;
mod files;
mod gh;
mod jobs;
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
        system_prompt: cfg.ai.system_prompt.clone(),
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
        cfg.ai.system_prompt = d.system_prompt.filter(|s| !s.trim().is_empty());
        Ok(())
    })
}

fn provider_of(st: &AppState, id: &str) -> Result<config::ProviderConfig, AppError> {
    st.config.read().unwrap().ai.provider(id).cloned().ok_or_else(|| AppError::bad(format!("no existe el proveedor {id}")))
}

async fn ai_models(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Vec<String>> {
    let provider = provider_of(&st, &id)?;
    Ok(Json(ai::list_models(&st.http, &provider).await.map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?))
}

async fn list_conversations() -> ApiResult<Vec<ConversationSummary>> {
    Ok(Json(tokio::task::spawn_blocking(chats::list).await.unwrap_or_default()))
}

async fn create_conversation(State(st): State<AppState>, Json(req): Json<NewConversation>) -> ApiResult<Conversation> {
    let ai = st.config.read().unwrap().ai.clone();
    let provider_id = req.provider_id.or(ai.default_provider.clone());
    let model = req.model.or_else(|| provider_id.as_deref().and_then(|p| ai.provider(p)).and_then(|p| p.default_model.clone()));
    let now = chats::now();
    let conv = Conversation {
        id: chats::new_id(),
        title: chats::DEFAULT_TITLE.into(),
        created_at: now,
        updated_at: now,
        provider_id,
        model,
        system_prompt: None,
        messages: Vec::new(),
    };
    chats::save(&conv)?;
    Ok(Json(conv))
}

async fn get_conversation(Path(id): Path<String>) -> ApiResult<Conversation> {
    Ok(Json(chats::load(&id).map_err(|e| AppError(StatusCode::NOT_FOUND, format!("{e:#}")))?))
}

async fn update_conversation(Path(id): Path<String>, Json(u): Json<ConversationUpdate>) -> ApiResult<Conversation> {
    let mut conv = chats::load(&id).map_err(|e| AppError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    if let Some(t) = u.title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        conv.title = t;
    }
    if u.provider_id.is_some() {
        conv.provider_id = u.provider_id;
    }
    if u.model.is_some() {
        conv.model = u.model;
    }
    if let Some(sp) = u.system_prompt {
        conv.system_prompt = Some(sp).filter(|s| !s.trim().is_empty());
    }
    conv.updated_at = chats::now();
    chats::save(&conv)?;
    Ok(Json(conv))
}

async fn delete_conversation(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    if st.generating.lock().unwrap().contains(&id) {
        return Err(AppError(StatusCode::CONFLICT, "hay una respuesta en curso en esta conversación".into()));
    }
    chats::delete(&id).map_err(|e| AppError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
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
    Path(id): Path<String>,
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
    let global_prompt = st.config.read().unwrap().ai.system_prompt.clone();
    let mut conv = chats::load(&id).map_err(|e| AppError(StatusCode::NOT_FOUND, format!("{e:#}")))?;

    if !st.generating.lock().unwrap().insert(id.clone()) {
        return Err(AppError(StatusCode::CONFLICT, "ya hay una respuesta en curso en esta conversación".into()));
    }
    let guard = GeneratingGuard(st.generating.clone(), id.clone());

    let now = chats::now();
    if conv.messages.is_empty() && conv.title == chats::DEFAULT_TITLE {
        conv.title = chats::title_from(&content);
    }
    conv.messages.push(ChatMessage {
        role: ChatRole::User,
        content,
        reasoning: None,
        created_at: now,
        provider_id: None,
        model: None,
        incomplete: false,
        error: None,
    });
    conv.provider_id = Some(provider.id.clone());
    conv.model = Some(model.clone());
    conv.updated_at = now;
    chats::save(&conv)?;

    let system_prompt = conv.system_prompt.clone().or(global_prompt);
    let messages = ai::build_messages(system_prompt.as_deref(), &conv.messages);
    let (tx, rx) = mpsc::channel::<ChatStreamEvent>(256);
    let http = st.http.clone();
    let temperature = req.temperature;

    tokio::spawn(async move {
        let _guard = guard;
        let mut content = String::new();
        let mut reasoning = String::new();
        const CANCELLED: &str = "cancelado";

        let outcome: anyhow::Result<()> = async {
            let res = ai::start_chat(&http, &provider, &model, messages, temperature).await?;
            let mut stream = res.bytes_stream();
            let mut parser = ai::SseParser::default();
            loop {
                let chunk = tokio::select! {
                    c = stream.next() => c,
                    _ = tx.closed() => anyhow::bail!(CANCELLED),
                };
                let Some(chunk) = chunk else { return Ok(()) };
                for piece in parser.push(&chunk?)? {
                    let ev = match piece {
                        ai::Piece::Done => return Ok(()),
                        ai::Piece::Content(c) => {
                            content.push_str(&c);
                            ChatStreamEvent::Delta { content: c }
                        }
                        ai::Piece::Reasoning(r) => {
                            reasoning.push_str(&r);
                            ChatStreamEvent::Reasoning { content: r }
                        }
                    };
                    if tx.send(ev).await.is_err() {
                        anyhow::bail!(CANCELLED);
                    }
                }
            }
        }
        .await;

        let cancelled = outcome.as_ref().is_err_and(|e| e.to_string() == CANCELLED);
        if let Err(e) = &outcome {
            tracing::warn!("chat {}: {e:#}", conv.id);
        }
        if cancelled && content.is_empty() {
            return; // nada que guardar
        }
        let message = ChatMessage {
            role: ChatRole::Assistant,
            content,
            reasoning: Some(reasoning).filter(|r| !r.is_empty()),
            created_at: chats::now(),
            provider_id: Some(provider.id.clone()),
            model: Some(model),
            incomplete: outcome.is_err(),
            error: outcome.err().filter(|_| !cancelled).map(|e| format!("{e:#}")),
        };
        // Releemos por si la conversación cambió (título, prompt) mientras tanto.
        match chats::load(&conv.id) {
            Ok(mut fresh) => {
                fresh.messages.push(message.clone());
                fresh.updated_at = chats::now();
                if let Err(e) = chats::save(&fresh) {
                    tracing::warn!("no se pudo guardar la conversación {}: {e:#}", conv.id);
                }
            }
            Err(e) => tracing::warn!("la conversación {} desapareció: {e:#}", conv.id),
        }
        let _ = tx.send(ChatStreamEvent::Done { message }).await;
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
        .route("/api/ai/conversations", get(list_conversations).post(create_conversation))
        .route(
            "/api/ai/conversations/{id}",
            get(get_conversation).patch(update_conversation).delete(delete_conversation),
        )
        .route("/api/ai/conversations/{id}/messages", post(send_message))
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
