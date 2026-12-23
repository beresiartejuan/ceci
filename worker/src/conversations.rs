//! Las conversaciones del agente principal, una por canal.
//!
//! Hay **un solo agente**: el mismo perfil, modelo, herramientas, memoria,
//! rutinas y skills. Lo que cambia por canal es sólo la conversación (cada
//! una en su archivo, sin mezclarse) y cómo llegan los mensajes y salen las
//! respuestas:
//!
//! - **App**: el chat de la app manda el mensaje y recibe la respuesta en
//!   streaming (`routes/chat.rs`).
//! - **Telegram**: el bot recibe el mensaje y manda la respuesta (`telegram`).
//! - **Rutinas**: corren en el canal que tengan configurado, sin nadie mirando.
//!
//! Todos pasan por acá:
//! - [`Conversations`]: un lugar por canal, con una respuesta a la vez y la
//!   forma de cortarla, venga de donde venga.
//! - [`agent_model`]: el modelo del agente, uno solo para todos los canales.
//! - [`respond`]: agrega el mensaje, arma el turno y corre el agente.
//! - [`other_channels`]: lo último de los otros canales, para que el agente
//!   sepa qué se habló por ahí aunque las conversaciones estén separadas.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use axum::http::StatusCode;
use ceci_protocol::{Channel, ChatMessage, ChatRole, ChatStreamEvent, Conversation, WorkerEvent};
use tokio::sync::{Notify, OwnedMutexGuard, mpsc};

use crate::chats::{self, ChatFile};
use crate::config::ProviderConfig;
use crate::state::{AppError, AppState};
use crate::{agent, turn};

/// Archivo de la conversación de cada canal.
pub fn file(channel: Channel) -> ChatFile {
    match channel {
        Channel::App => ChatFile::App,
        Channel::Telegram => ChatFile::Telegram,
    }
}

pub fn load(channel: Channel) -> Result<Conversation> {
    chats::load_from(file(channel))
}

pub fn save(channel: Channel, conv: &Conversation) -> Result<()> {
    chats::save_to(file(channel), conv)
}

// ---------------------------------------------------------------- un lugar por canal

#[derive(Default)]
struct Slot {
    /// Una respuesta (o compactación, o borrado) a la vez.
    lock: Arc<tokio::sync::Mutex<()>>,
    /// Corta la respuesta en curso.
    cancel: Mutex<Option<Arc<Notify>>>,
}

/// Las conversaciones del agente (barato de clonar).
#[derive(Clone, Default)]
pub struct Conversations(Arc<[Slot; 2]>);

/// Permiso exclusivo sobre la conversación de un canal: mientras exista,
/// nadie más responde, compacta ni borra ahí.
pub struct Lease {
    pub channel: Channel,
    _guard: OwnedMutexGuard<()>,
}

impl Conversations {
    fn slot(&self, channel: Channel) -> &Slot {
        &self.0[match channel {
            Channel::App => 0,
            Channel::Telegram => 1,
        }]
    }

    /// Ocupa la conversación o responde 409 si ya está ocupada.
    pub fn try_acquire(&self, channel: Channel) -> Result<Lease, AppError> {
        let guard = self
            .slot(channel)
            .lock
            .clone()
            .try_lock_owned()
            .map_err(|_| AppError(StatusCode::CONFLICT, "hay una respuesta en curso".into()))?;
        Ok(Lease { channel, _guard: guard })
    }

    /// Espera a que la conversación se libere, hasta `max`.
    pub async fn acquire(&self, channel: Channel, max: Duration) -> Option<Lease> {
        let lock = self.slot(channel).lock.clone();
        let guard = tokio::time::timeout(max, lock.lock_owned()).await.ok()?;
        Some(Lease { channel, _guard: guard })
    }

    pub fn is_busy(&self, channel: Channel) -> bool {
        self.slot(channel).lock.try_lock().is_err()
    }

    /// Corta la respuesta en curso del canal. Devuelve si había una.
    pub fn cancel(&self, channel: Channel) -> bool {
        match self.slot(channel).cancel.lock().unwrap().as_ref() {
            Some(n) => {
                n.notify_one();
                true
            }
            None => false,
        }
    }
}

// ---------------------------------------------------------------- modelo

/// Proveedor y modelo del agente, los mismos en todos los canales: los de
/// `ai.agent` (los cambia el selector del chat de la app), o si faltan, el
/// último que se usó en el chat (configs viejas) o el modelo por defecto
/// del proveedor por defecto.
pub fn agent_model(st: &AppState) -> Result<(ProviderConfig, String)> {
    let ai = st.config.read().unwrap().ai.clone();
    if let (Some(id), Some(model)) = (ai.agent.provider_id.as_deref(), ai.agent.model.as_deref())
        && let Some(p) = ai.provider(id)
        && !model.trim().is_empty()
    {
        return Ok((p.clone(), model.to_string()));
    }
    let app = load(Channel::App).unwrap_or_default();
    let provider_id = app
        .provider_id
        .clone()
        .filter(|id| ai.provider(id).is_some())
        .or(ai.default_provider.clone())
        .ok_or_else(|| anyhow!("no hay ningún proveedor de IA configurado"))?;
    let provider = ai.provider(&provider_id).cloned().ok_or_else(|| anyhow!("no existe el proveedor {provider_id}"))?;
    let model = app
        .model
        .clone()
        .filter(|_| app.provider_id.as_deref() == Some(provider_id.as_str()))
        .or(provider.default_model.clone())
        .ok_or_else(|| anyhow!("no hay modelo elegido: elegí uno en el chat de la app"))?;
    Ok((provider, model))
}

/// Cambia el modelo del agente (si cambió).
pub fn set_agent_model(st: &AppState, provider_id: &str, model: &str) -> Result<(), AppError> {
    {
        let cfg = st.config.read().unwrap();
        if cfg.ai.agent.provider_id.as_deref() == Some(provider_id) && cfg.ai.agent.model.as_deref() == Some(model) {
            return Ok(());
        }
    }
    crate::state::modify_config(st, |c| {
        c.ai.agent.provider_id = Some(provider_id.to_string());
        c.ai.agent.model = Some(model.to_string());
        Ok(())
    })?;
    st.notify(WorkerEvent::ConfigChanged);
    Ok(())
}

// ---------------------------------------------------------------- respuestas

/// Un pedido al agente en un canal.
pub struct Request {
    /// El mensaje nuevo (del usuario o de una rutina).
    pub message: ChatMessage,
    /// Puede ejecutar comandos (si además están activados en Ajustes).
    pub allow_tools: bool,
    pub temperature: Option<f32>,
    /// Nadie mira el stream (una rutina): en la app se avisa con
    /// `chatChanged` para que recargue el chat.
    pub background: bool,
}

/// Agrega el mensaje a la conversación del canal, corre el agente y reenvía
/// los eventos a `tx`. Se corta si `tx` se cierra (la app cerró el stream) o
/// con [`Conversations::cancel`]. Devuelve el mensaje final, o `None` si se
/// cortó antes.
pub async fn respond(
    st: &AppState,
    lease: Lease,
    req: Request,
    tx: mpsc::Sender<ChatStreamEvent>,
) -> Result<Option<ChatMessage>> {
    let channel = lease.channel;
    let started = prepare(st, channel, req.message);
    let (provider, model, conv) = match started {
        Ok(s) => s,
        Err(e) => {
            let _ = tx.send(ChatStreamEvent::Error { error: format!("{e:#}") }).await;
            return Err(e);
        }
    };
    let notify_app = req.background && channel == Channel::App;
    if notify_app {
        st.notify(WorkerEvent::ChatChanged);
    }
    let turn = turn::build(st, conv, provider, model, req.temperature, req.allow_tools, channel);

    let slot = st.conversations.slot(channel);
    let cancel = Arc::new(Notify::new());
    *slot.cancel.lock().unwrap() = Some(cancel.clone());
    let (inner_tx, mut inner_rx) = mpsc::channel::<ChatStreamEvent>(256);
    let agent = tokio::spawn(agent::run(turn, inner_tx));
    let mut done = None;
    loop {
        tokio::select! {
            ev = inner_rx.recv() => {
                let Some(ev) = ev else { break };
                if notify_app && matches!(ev, ChatStreamEvent::StepDone { .. } | ChatStreamEvent::Compacted { .. } | ChatStreamEvent::Done { .. }) {
                    st.notify(WorkerEvent::ChatChanged);
                }
                if let ChatStreamEvent::Done { message } = &ev {
                    done = Some(message.clone());
                }
                if tx.send(ev).await.is_err() {
                    break;
                }
            }
            () = cancel.notified() => break,
            () = tx.closed() => break,
        }
    }
    // Si el agente seguía, al cerrar su canal se corta (lo hecho ya quedó guardado).
    drop(inner_rx);
    let _ = agent.await;
    slot.cancel.lock().unwrap().take();
    if notify_app {
        st.notify(WorkerEvent::ChatChanged);
    }
    drop(lease);
    Ok(done)
}

/// Guarda el mensaje nuevo y devuelve con qué modelo responder.
fn prepare(st: &AppState, channel: Channel, message: ChatMessage) -> Result<(ProviderConfig, String, Conversation)> {
    let (provider, model) = agent_model(st)?;
    let mut conv = load(channel)?;
    conv.messages.push(message);
    conv.provider_id = Some(provider.id.clone());
    conv.model = Some(model.clone());
    conv.updated_at = chats::now();
    save(channel, &conv)?;
    Ok((provider, model, conv))
}

/// Corre una respuesta sin nadie mirando (una rutina en la app). Error si
/// el agente terminó con error o se cortó.
pub async fn run_unattended(st: &AppState, lease: Lease, req: Request) -> Result<()> {
    let (tx, mut rx) = mpsc::channel::<ChatStreamEvent>(256);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let done = respond(st, lease, req, tx).await;
    let _ = drain.await;
    match done? {
        Some(m) => m.error.map_or(Ok(()), |e| Err(anyhow!(e))),
        None => Err(anyhow!("la respuesta se cortó")),
    }
}

// ---------------------------------------------------------------- contexto entre canales

/// Mensajes de los otros canales que se le muestran al agente.
const OTHER_MESSAGES: usize = 6;
/// Sólo si son recientes.
const OTHER_MAX_AGE: u64 = 3 * 24 * 3600;
const OTHER_CLIP: usize = 280;

/// Lo último que se habló en los otros canales, como contexto (o `None`).
pub fn other_channels(current: Channel) -> Option<String> {
    let now = chats::now();
    let mut blocks = Vec::new();
    for ch in Channel::ALL.into_iter().filter(|c| *c != current) {
        let Ok(conv) = load(ch) else { continue };
        if let Some(block) = summarize(ch, &conv, now) {
            blocks.push(block);
        }
    }
    (!blocks.is_empty()).then(|| {
        format!(
            "Lo último de tus otras conversaciones (sos el mismo agente, pero cada canal tiene su conversación; \
             esto es sólo contexto: no respondas a esos mensajes, y si el usuario se refiere a algo de ahí, ya lo \
             sabés):\n{}",
            blocks.join("\n")
        )
    })
}

fn summarize(channel: Channel, conv: &Conversation, now: u64) -> Option<String> {
    let clip = |s: &str| {
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.chars().count() > OTHER_CLIP {
            format!("{}…", s.chars().take(OTHER_CLIP).collect::<String>())
        } else {
            s
        }
    };
    let mut lines: Vec<String> = conv
        .messages
        .iter()
        .rev()
        .filter(|m| m.role != ChatRole::System && m.compaction.is_none() && !m.content.trim().is_empty())
        .filter(|m| now.saturating_sub(m.created_at) <= OTHER_MAX_AGE)
        .take(OTHER_MESSAGES)
        .map(|m| {
            let who = match (m.role, &m.routine) {
                (ChatRole::User, Some(r)) => format!("Rutina «{}»", r.name),
                (ChatRole::User, None) => "Usuario".to_string(),
                _ => "Vos".to_string(),
            };
            let when = chrono::DateTime::from_timestamp(m.created_at as i64, 0)
                .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
                .unwrap_or_default();
            format!("  - [{when}] {who}: {}", clip(&m.content))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    lines.reverse();
    Some(format!("- En {}:\n{}", channel.label(), lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: ChatRole, text: &str, at: u64) -> ChatMessage {
        ChatMessage::new(role, text.to_string(), at)
    }

    #[tokio::test]
    async fn one_response_at_a_time_per_channel() {
        let c = Conversations::default();
        let lease = c.try_acquire(Channel::App).ok().unwrap();
        assert!(c.is_busy(Channel::App));
        assert!(c.try_acquire(Channel::App).is_err(), "la app ya está ocupada");
        assert!(!c.is_busy(Channel::Telegram), "los canales son independientes");
        assert!(c.acquire(Channel::App, Duration::from_millis(50)).await.is_none());
        drop(lease);
        assert!(c.acquire(Channel::App, Duration::from_millis(50)).await.is_some());
        assert!(!c.cancel(Channel::App), "no había nada para cortar");
    }

    #[test]
    fn other_channel_summary_is_recent_and_clipped() {
        let now = 1_800_000_000;
        let conv = Conversation {
            messages: vec![
                msg(ChatRole::User, "algo de hace una semana", now - 7 * 24 * 3600),
                msg(ChatRole::User, "¿cuánto disco queda?", now - 600),
                msg(ChatRole::Assistant, &"Queda bastante. ".repeat(40), now - 590),
                msg(ChatRole::Assistant, "", now - 580),
            ],
            ..Default::default()
        };
        let text = summarize(Channel::Telegram, &conv, now).unwrap();
        assert!(text.starts_with("- En Telegram:"));
        assert!(text.contains("Usuario: ¿cuánto disco queda?"));
        assert!(text.contains("Vos: Queda bastante."));
        assert!(text.contains('…'));
        assert!(!text.contains("una semana"));
        assert!(summarize(Channel::App, &Conversation::default(), now).is_none());
    }
}
