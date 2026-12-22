//! Rutinas del agente y eventos de la app.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use ceci_protocol::*;

use crate::routines;
use crate::state::{ApiResult, AppError, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/routines", get(list).post(create))
        .route("/api/routines/preview", post(preview))
        .route("/api/routines/{id}", put(update).delete(remove))
        .route("/api/routines/{id}/run", post(run_now))
        .route("/api/app/opened", post(app_opened))
}

fn bad(e: anyhow::Error) -> AppError {
    AppError::bad(format!("{e:#}"))
}

fn not_found() -> AppError {
    AppError(StatusCode::NOT_FOUND, "no existe esa rutina".into())
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<Routine>> {
    Ok(Json(st.routines.list()))
}

async fn create(State(st): State<AppState>, Json(input): Json<RoutineInput>) -> ApiResult<Routine> {
    Ok(Json(st.routines.create(input, RoutineOrigin::User).map_err(bad)?))
}

async fn update(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(input): Json<RoutineInput>,
) -> ApiResult<Routine> {
    st.routines.update(&id, input).map_err(bad)?.map(Json).ok_or_else(not_found)
}

async fn remove(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    st.routines.delete(&id)?.ok_or_else(not_found)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Corre la rutina ya, en segundo plano.
async fn run_now(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    let routine = st.routines.get(&id).ok_or_else(not_found)?;
    routines::fire(st.clone(), routine, "la corriste a mano".into());
    Ok(StatusCode::NO_CONTENT)
}

async fn preview(Json(trigger): Json<RoutineTrigger>) -> ApiResult<RoutinePreview> {
    Ok(Json(routines::preview(&trigger).map_err(bad)?))
}

/// La app avisa que se abrió: dispara `appOpened` y, si es la primera vez
/// en el día, `firstOpenOfDay`.
async fn app_opened(State(st): State<AppState>) -> ApiResult<AppOpened> {
    let first_of_day = st.routines.mark_app_opened();
    let mut fired = routines::fire_event(&st, AppEvent::AppOpened);
    if first_of_day {
        fired += routines::fire_event(&st, AppEvent::FirstOpenOfDay);
    }
    Ok(Json(AppOpened { first_of_day, routines: fired }))
}
