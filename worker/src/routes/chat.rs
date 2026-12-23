//! Chat del agente principal: historial, contexto, compactación y mensajes.

use std::convert::Infallible;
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

use crate::state::{ApiResult, AppError, AppState, provider_of};
use crate::{chats, context, conversations, turn};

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

async fn chat_context(State(st): State<AppState>) -> ApiResult<ContextInfo> {
    let conv = conversations::load(Channel::App)?;
    Ok(Json(turn::context_info(&st, Channel::App, &conv).0))
}

/// Compacta el historial ya, sin esperar a llegar al umbral.
async fn compact_chat(State(st): State<AppState>) -> ApiResult<Conversation> {
    let _lease = st.conversations.try_acquire(Channel::App)?;
    let mut conv = conversations::load(Channel::App)?;
    let (_, system_prompt, agent) = turn::context_info(&st, Channel::App, &conv);
    let (provider, model) = conversations::agent_model(&st).map_err(|e| AppError::bad(format!("{e:#}")))?;
    // Al forzar, se conserva literal sólo lo más reciente (≈ un cuarto del umbral).
    let index = context::compact(&st.http, &provider, &model, &mut conv, &system_prompt, agent.compact_at)
        .await
        .map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    if index.is_none() {
        return Err(AppError::bad("no hay nada viejo para compactar: todo el historial es reciente"));
    }
    conversations::save(Channel::App, &conv)?;
    Ok(Json(conv))
}

/// Borra el historial del chat de la app.
async fn clear_chat(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    let _lease = st.conversations.try_acquire(Channel::App)?;
    let conv = conversations::load(Channel::App).unwrap_or_default();
    conversations::save(Channel::App, &Conversation { updated_at: chats::now(), messages: Vec::new(), ..conv })?;
    Ok(StatusCode::NO_CONTENT)
}

/// Mensaje del chat de la app. El modelo elegido en el chat pasa a ser el
/// modelo del agente (también para Telegram y las rutinas).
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
    provider_of(&st, &req.provider_id)?;
    let lease = st.conversations.try_acquire(Channel::App)?;
    conversations::set_agent_model(&st, &req.provider_id, &model)?;

    let request = conversations::Request {
        message: ChatMessage::new(ChatRole::User, content, chats::now()),
        allow_tools: req.allow_tools,
        temperature: req.temperature,
        background: false,
    };
    let (tx, rx) = mpsc::channel::<ChatStreamEvent>(256);
    tokio::spawn(async move {
        if let Err(e) = conversations::respond(&st, lease, request, tx).await {
            tracing::warn!("chat: {e:#}");
        }
    });

    let stream = ReceiverStream::new(rx).filter_map(|ev| Some(Ok(Event::default().json_data(ev).ok()?)));
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}
