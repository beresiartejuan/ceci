//! Memoria semántica del agente.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use ceci_protocol::*;

use crate::state::{ApiResult, AppError, AppState, provider_of, update_config};
use crate::{agent, config, memory};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/memory/settings", put(ai_set_memory))
        .route("/api/ai/memory", get(list_memory).post(add_memory))
        .route("/api/ai/memory/search", post(search_memory))
        .route("/api/ai/memory/reindex", post(reindex_memory))
        .route("/api/ai/memory/{id}", delete(delete_memory))
}

fn embedder_of(st: &AppState, settings: &MemorySettings) -> Result<memory::Embedder, AppError> {
    let id = settings
        .provider_id
        .as_deref()
        .ok_or_else(|| AppError::bad("elegí el proveedor de embeddings de la memoria"))?;
    Ok(memory::Embedder { http: st.http.clone(), provider: provider_of(st, id)?, model: settings.model.clone() })
}

fn embedder(st: &AppState) -> Result<memory::Embedder, AppError> {
    let settings = st.config.read().unwrap().ai.memory.clone();
    embedder_of(st, &settings)
}

/// Memoria para una respuesta del agente, si está activada y bien configurada.
pub fn memory_ctx(st: &AppState, ai_cfg: &config::AiConfig) -> Option<agent::MemoryCtx> {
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
        if let Some(id) = &m.provider_id
            && cfg.ai.provider(id).is_none()
        {
            return Err(AppError::bad(format!("no existe el proveedor {id}")));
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
