//! Tareas en segundo plano: ver, lanzar desde la app, cancelar y ajustes de pi.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use ceci_protocol::{AiSettings, Channel, PiStatus, Task, TaskDetail, TaskInput, TaskOrigin, TaskSettings};
use serde::Deserialize;

use crate::delegate::{self, LaunchError};
use crate::state::{ApiResult, AppError, AppState, update_config};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/tasks", get(list).post(create))
        .route("/api/tasks/pi", get(pi))
        .route("/api/tasks/settings", put(settings))
        .route("/api/tasks/{id}", get(detail).delete(remove))
        .route("/api/tasks/{id}/cancel", post(cancel))
}

fn not_found() -> AppError {
    AppError(StatusCode::NOT_FOUND, "no existe esa tarea".into())
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<Task>> {
    Ok(Json(st.tasks.list()))
}

#[derive(Deserialize)]
struct Tail {
    tail: Option<usize>,
}

async fn detail(State(st): State<AppState>, Path(id): Path<String>, Query(q): Query<Tail>) -> ApiResult<TaskDetail> {
    let tail = q.tail.unwrap_or(200_000).clamp(1_000, 2_000_000);
    st.tasks.detail(&id, tail).map(Json).ok_or_else(not_found)
}

/// Lanzada desde la app: no pasa por el juez (la pidió el usuario) y avisa en el chat de la app.
async fn create(State(st): State<AppState>, Json(input): Json<TaskInput>) -> ApiResult<Task> {
    let req = delegate::Request {
        kind: input.kind,
        title: input.title,
        input: input.input,
        cwd: input.cwd,
        timeout_minutes: input.timeout_minutes,
        channel: Channel::App,
        origin: TaskOrigin::User,
        context: None,
    };
    match delegate::launch(&st, req).await {
        Ok(t) => Ok(Json(t)),
        Err(e @ LaunchError::Blocked(_)) | Err(e @ LaunchError::Other(_)) => Err(AppError::bad(e.to_string())),
    }
}

async fn cancel(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    if st.tasks.get(&id).is_none() {
        return Err(not_found());
    }
    if !st.tasks.cancel(&id) {
        return Err(AppError(StatusCode::CONFLICT, "esa tarea no está corriendo".into()));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn remove(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    match st.tasks.delete(&id) {
        Ok(true) => Ok(StatusCode::NO_CONTENT),
        Ok(false) => Err(not_found()),
        Err(e) => Err(AppError(StatusCode::CONFLICT, format!("{e:#}"))),
    }
}

async fn pi(State(st): State<AppState>) -> ApiResult<PiStatus> {
    Ok(Json(delegate::pi_status(&st).await))
}

async fn settings(State(st): State<AppState>, Json(s): Json<TaskSettings>) -> ApiResult<AiSettings> {
    let s = delegate::validate_settings(&st, s).map_err(|e| AppError::bad(format!("{e:#}")))?;
    update_config(&st, |cfg| {
        cfg.ai.tools.tasks = s;
        Ok(())
    })
}
