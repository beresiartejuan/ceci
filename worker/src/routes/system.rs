//! Estado del worker, configuración, trabajos, eventos y apagado.

use std::convert::Infallible;
use std::path::PathBuf;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use ceci_protocol::*;
use futures_util::Stream;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::state::{ApiResult, AppError, AppState, modify_config};
use crate::{cmd, config, gh, power, routines};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/jobs", get(list_jobs))
        .route("/api/events", get(sse_events))
        .route("/api/system/poweroff", post(power_off))
}

async fn status(State(st): State<AppState>) -> ApiResult<WorkerStatus> {
    let github_root = st.config.read().unwrap().shared.github_root.clone();
    let root_exists = github_root.as_deref().is_some_and(|r| std::path::Path::new(r).is_dir());
    let (gh, git) = tokio::join!(gh::status(), cmd::run("git", &["--version"], None));

    let disk_path = github_root.clone().filter(|_| root_exists).map(PathBuf::from).or_else(dirs::home_dir);
    let disk = disk_path.and_then(|p| nix::sys::statvfs::statvfs(&p).ok()).map(|s| DiskInfo {
        total_bytes: s.blocks() * s.fragment_size(),
        available_bytes: s.blocks_available() * s.fragment_size(),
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
    // Se normaliza antes de tomar el lock: puede tocar el disco.
    let github_root = match body.github_root.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            config::normalize_root(raw).map_err(|e| AppError::bad(format!("{e:#}")))?.to_string_lossy().into_owned(),
        ),
        _ => None,
    };
    let cfg = modify_config(&st, |cfg| {
        cfg.shared.github_root = github_root;
        Ok(())
    })?;
    st.notify(WorkerEvent::ConfigChanged);
    st.notify(WorkerEvent::ReposChanged);
    Ok(Json(cfg.shared))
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

async fn power_off(State(st): State<AppState>, Json(req): Json<PowerOff>) -> Result<StatusCode, AppError> {
    let password = zeroize::Zeroizing::new(req.password);
    let Ok(lock) = st.powering_off.clone().try_lock_owned() else {
        return Err(AppError(StatusCode::CONFLICT, "ya hay un apagado en curso".into()));
    };
    let pending = st.routines.for_event(AppEvent::PowerOff);
    if pending.is_empty() {
        power::poweroff(password).await.map_err(power_error)?;
        tracing::warn!("apagando el worker a pedido del cliente");
        return Ok(StatusCode::NO_CONTENT);
    }
    // Hay rutinas de apagado: se verifica la contraseña ya (para responder
    // 403 si está mal) y se apaga cuando terminen, con un tope de tiempo.
    power::check(&password).await.map_err(power_error)?;
    tracing::warn!("apagado pedido: primero {} rutina(s) de apagado", pending.len());
    tokio::spawn(async move {
        let _lock = lock;
        let run_all = async {
            for r in pending {
                routines::run(&st, r, AppEvent::PowerOff.label().to_string()).await;
            }
        };
        if tokio::time::timeout(routines::POWER_OFF_BUDGET, run_all).await.is_err() {
            tracing::warn!("las rutinas de apagado tardaron demasiado: se apaga igual");
        }
        match power::poweroff(password).await {
            Ok(()) => tracing::warn!("apagando el worker a pedido del cliente"),
            Err(e) => tracing::error!("no se pudo apagar: {}", power_error(e).1),
        }
    });
    Ok(StatusCode::NO_CONTENT)
}

fn power_error(e: power::PowerError) -> AppError {
    match e {
        power::PowerError::WrongPassword => {
            tracing::warn!("intento de apagado con contraseña incorrecta");
            AppError(StatusCode::FORBIDDEN, "contraseña de sudo incorrecta".into())
        }
        power::PowerError::NotAllowed => {
            AppError(StatusCode::FORBIDDEN, "el usuario del worker no puede usar sudo para apagar".into())
        }
        power::PowerError::Other(e) => AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")),
    }
}
