//! ceci-worker: API HTTP + SSE que sólo escucha en la interfaz de Tailscale.

mod cmd;
mod config;
mod gh;
mod jobs;
mod repos;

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
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use ceci_protocol::*;
use futures_util::Stream;
use serde::Deserialize;
use tokio::sync::broadcast;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::jobs::Jobs;

#[derive(Clone)]
struct AppState {
    config: Arc<RwLock<config::FileConfig>>,
    jobs: Jobs,
    events: broadcast::Sender<WorkerEvent>,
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
