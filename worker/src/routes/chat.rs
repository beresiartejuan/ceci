//! Chat del agente principal: historial, contexto, compactación y mensajes.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::anyhow;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use ceci_protocol::*;
use futures_util::Stream;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;

use super::memory::memory_ctx;
use crate::state::{ApiResult, AppError, AppState, provider_of};
use crate::{agent, chats, config, context};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/chat", get(get_chat).delete(clear_chat))
        .route("/api/ai/chat/messages", post(send_message))
        .route("/api/ai/chat/context", get(chat_context))
        .route("/api/ai/chat/compact", post(compact_chat))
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
    let defs = agent::tool_defs(tools.is_some(), memory);
    let conv = chats::load()?;
    Ok((agent::context_info(&system_prompt, &conv, defs.as_ref(), &ai_cfg.agent), system_prompt, ai_cfg))
}

async fn chat_context(State(st): State<AppState>) -> ApiResult<ContextInfo> {
    Ok(Json(chat_context_of(&st)?.0))
}

/// Compacta el historial ya, sin esperar a llegar al umbral.
async fn compact_chat(State(st): State<AppState>) -> ApiResult<Conversation> {
    let _busy = ChatBusy::acquire(&st)?;
    let (_, system_prompt, ai_cfg) = chat_context_of(&st)?;
    let mut conv = chats::load()?;
    let provider_id = conv
        .provider_id
        .clone()
        .or(ai_cfg.default_provider.clone())
        .ok_or_else(|| AppError::bad("no hay proveedor"))?;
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
    let _busy = ChatBusy::acquire(&st)?;
    // Se conserva el último proveedor y modelo usados.
    let conv = chats::load().unwrap_or_default();
    chats::save(&Conversation { updated_at: chats::now(), messages: Vec::new(), ..conv })?;
    Ok(StatusCode::NO_CONTENT)
}

/// Marca el chat como ocupado (respondiendo, compactando o borrando) y lo
/// libera al soltarse, aunque la tarea termine por error o se cancele.
struct ChatBusy(Arc<AtomicBool>);

impl ChatBusy {
    fn acquire(st: &AppState) -> Result<Self, AppError> {
        Self::try_flag(&st.chat_busy).ok_or_else(|| AppError(StatusCode::CONFLICT, "hay una respuesta en curso".into()))
    }

    fn try_flag(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).ok().map(|_| Self(flag.clone()))
    }
}

impl Drop for ChatBusy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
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
    let busy = ChatBusy::acquire(&st)?;
    let mut conv = chats::load()?;

    let now = chats::now();
    conv.messages.push(ChatMessage::new(ChatRole::User, content, now));
    conv.provider_id = Some(provider.id.clone());
    conv.model = Some(model.clone());
    conv.updated_at = now;
    chats::save(&conv)?;

    let ai_cfg = st.config.read().unwrap().ai.clone();
    let tools = Some(ai_cfg.tools.clone()).filter(|t| req.allow_tools && t.enabled);
    let memory = memory_ctx(&st, &ai_cfg);
    let system_prompt = agent::system_prompt(&ai_cfg.agent, tools.as_ref(), memory.is_some());
    let decision_provider = ai_cfg.tools.decision_provider_id.as_deref().and_then(|id| ai_cfg.provider(id)).cloned();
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
        let _busy = busy;
        agent::run(turn, tx).await;
    });

    let stream = ReceiverStream::new(rx).filter_map(|ev| Some(Ok(Event::default().json_data(ev).ok()?)));
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_busy_is_exclusive_and_released_on_drop() {
        let flag = Arc::new(AtomicBool::new(false));
        let first = ChatBusy::try_flag(&flag).expect("libre");
        assert!(ChatBusy::try_flag(&flag).is_none(), "no puede haber dos a la vez");
        drop(first);
        assert!(ChatBusy::try_flag(&flag).is_some(), "se libera al soltarse");
    }
}
