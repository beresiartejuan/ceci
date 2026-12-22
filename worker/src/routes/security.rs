//! Escaneos de seguridad. Sólo se lanzan desde acá, a mano: el agente
//! principal y las rutinas no tienen forma de dispararlos.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ceci_protocol::{SecurityScan, SecurityScanSummary, StartScan};

use crate::security;
use crate::state::{ApiResult, AppError, AppState};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/security/scans", get(list).post(start))
        .route("/api/security/scans/{id}", get(get_scan).delete(delete))
        .route("/api/security/scans/{id}/cancel", post(cancel))
        .route("/api/security/scans/{id}/analyze", post(analyze))
}

async fn list(State(st): State<AppState>) -> ApiResult<Vec<SecurityScanSummary>> {
    Ok(Json(st.security.list()))
}

async fn start(State(st): State<AppState>, body: Option<Json<StartScan>>) -> ApiResult<SecurityScan> {
    let analyze = body.is_none_or(|Json(b)| b.analyze);
    Ok(Json(security::start(&st, analyze)?))
}

async fn get_scan(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<SecurityScan> {
    Ok(Json(st.security.get(&id)?))
}

async fn delete(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    st.security.delete(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cancel(State(st): State<AppState>, Path(id): Path<String>) -> Result<StatusCode, AppError> {
    st.security.cancel(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn analyze(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<SecurityScan> {
    Ok(Json(security::reanalyze(&st, &id)?))
}
