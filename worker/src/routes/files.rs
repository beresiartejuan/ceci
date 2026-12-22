//! Búsqueda de archivos.

use anyhow::anyhow;
use axum::routing::{get, post};
use axum::{Json, Router};
use ceci_protocol::*;

use crate::files;
use crate::state::{ApiResult, AppError, AppState};

pub fn router() -> Router<AppState> {
    Router::new().route("/api/files/roots", get(file_roots)).route("/api/files/search", post(search_files))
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
