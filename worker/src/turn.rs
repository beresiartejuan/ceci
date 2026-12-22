//! Lo común a toda respuesta del agente principal, la pida el usuario o una
//! rutina: el chat ocupado y el armado del turno con la config actual.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use ceci_protocol::Conversation;

use crate::agent;
use crate::config::ProviderConfig;
use crate::routes::memory::memory_ctx;
use crate::state::{AppError, AppState};

/// Marca el chat como ocupado (respondiendo, compactando o borrando) y lo
/// libera al soltarse, aunque la tarea termine por error o se cancele.
pub struct ChatBusy(Arc<AtomicBool>);

impl ChatBusy {
    /// Ocupa el chat o responde 409 si ya está ocupado.
    pub fn acquire(st: &AppState) -> Result<Self, AppError> {
        Self::try_flag(&st.chat_busy).ok_or_else(|| AppError(StatusCode::CONFLICT, "hay una respuesta en curso".into()))
    }

    /// Espera a que el chat se libere, hasta `max`.
    pub async fn wait(st: &AppState, max: Duration) -> Option<Self> {
        let start = Instant::now();
        loop {
            if let Some(b) = Self::try_flag(&st.chat_busy) {
                return Some(b);
            }
            if start.elapsed() >= max {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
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

/// Proveedor y modelo del chat principal (los últimos usados, o los por defecto).
pub fn chat_model(st: &AppState) -> anyhow::Result<(ProviderConfig, String)> {
    let conv = crate::chats::load()?;
    let ai_cfg = st.config.read().unwrap().ai.clone();
    let provider_id = conv
        .provider_id
        .clone()
        .or(ai_cfg.default_provider.clone())
        .ok_or_else(|| anyhow::anyhow!("no hay ningún proveedor de IA configurado"))?;
    let provider = ai_cfg
        .provider(&provider_id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("no existe el proveedor {provider_id}"))?;
    let model = conv
        .model
        .clone()
        .or(provider.default_model.clone())
        .ok_or_else(|| anyhow::anyhow!("no hay modelo elegido: mandá un mensaje en el chat primero"))?;
    Ok((provider, model))
}

/// Turno del agente sobre `conv` (que ya termina con el pedido), con el
/// perfil, las herramientas y la memoria de la config actual.
pub fn build(
    st: &AppState,
    conv: Conversation,
    provider: ProviderConfig,
    model: String,
    temperature: Option<f32>,
    allow_tools: bool,
) -> agent::Turn {
    let ai_cfg = st.config.read().unwrap().ai.clone();
    let tools = Some(ai_cfg.tools.clone()).filter(|t| allow_tools && t.enabled);
    let memory = memory_ctx(st, &ai_cfg);
    let system_prompt = agent::system_prompt(&ai_cfg.agent, tools.as_ref(), memory.is_some());
    let decision_provider = ai_cfg.tools.decision_provider_id.as_deref().and_then(|id| ai_cfg.provider(id)).cloned();
    let user_request = conv.messages.last().map(|m| m.content.clone()).unwrap_or_default();
    agent::Turn {
        http: st.http.clone(),
        provider,
        model,
        temperature,
        system_prompt,
        conv,
        agent: ai_cfg.agent.clone(),
        tools,
        decision_provider,
        user_request,
        memory,
        routines: st.routines.clone(),
    }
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
