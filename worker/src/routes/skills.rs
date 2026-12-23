//! Mini skills del agente principal: el usuario las ve y las maneja desde la app.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use ceci_protocol::*;

use crate::skills::SkillError;
use crate::state::{ApiResult, AppError, AppState};

pub fn router() -> Router<AppState> {
    Router::new().route("/api/skills", get(list).post(create)).route("/api/skills/{name}", put(update).delete(remove))
}

/// 400 si los datos no sirven, 409 si el nombre ya está usado, 500 si falló el disco.
fn err(e: anyhow::Error) -> AppError {
    match e.downcast_ref::<SkillError>() {
        Some(SkillError::Invalid(_)) => AppError::bad(e.to_string()),
        Some(SkillError::Exists(_)) => AppError(StatusCode::CONFLICT, e.to_string()),
        None => e.into(),
    }
}

fn not_found() -> AppError {
    AppError(StatusCode::NOT_FOUND, "no existe esa skill".into())
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<Skill>> {
    Ok(Json(st.skills.list()))
}

async fn create(State(st): State<AppState>, Json(input): Json<SkillInput>) -> ApiResult<Skill> {
    Ok(Json(st.skills.create(input, SkillOrigin::User).map_err(err)?))
}

async fn update(
    State(st): State<AppState>,
    Path(name): Path<String>,
    Json(input): Json<SkillInput>,
) -> ApiResult<Skill> {
    st.skills.update(&name, input, SkillOrigin::User).map_err(err)?.map(Json).ok_or_else(not_found)
}

async fn remove(State(st): State<AppState>, Path(name): Path<String>) -> Result<StatusCode, AppError> {
    st.skills.delete(&name).map_err(err)?.ok_or_else(not_found)?;
    Ok(StatusCode::NO_CONTENT)
}
