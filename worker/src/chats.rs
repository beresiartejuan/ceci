//! El chat principal, guardado en el worker como un único JSON:
//! `$CECI_DATA_DIR/chat.json` (por defecto `~/.local/share/ceci/chat.json`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use ceci_protocol::{ChatMessage, Conversation};

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn new_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}")
}

fn data_dir() -> PathBuf {
    std::env::var_os("CECI_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("ceci"))
}

fn path() -> PathBuf {
    data_dir().join("chat.json")
}

/// El chat principal. Si todavía no existe, uno vacío.
pub fn load() -> Result<Conversation> {
    match std::fs::read_to_string(path()) {
        Ok(text) => serde_json::from_str(&text).context("chat.json está dañado"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Conversation::default()),
        Err(e) => Err(e).context("no se pudo leer el chat"),
    }
}

pub fn save(conv: &Conversation) -> Result<()> {
    let path = path();
    std::fs::create_dir_all(data_dir())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(conv)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Agrega un mensaje al chat guardado.
pub fn append(message: &ChatMessage) -> Result<()> {
    let mut conv = load()?;
    conv.messages.push(message.clone());
    conv.updated_at = now();
    save(&conv)
}

/// Los últimos `limit` mensajes, empezando siempre por uno del usuario
/// para no dejarle al modelo una respuesta suelta sin su pregunta.
pub fn recent(messages: &[ChatMessage], limit: usize) -> &[ChatMessage] {
    if messages.len() <= limit {
        return messages;
    }
    let tail = &messages[messages.len() - limit.max(1)..];
    let start = tail.iter().position(|m| m.role == ceci_protocol::ChatRole::User).unwrap_or(tail.len() - 1);
    &tail[start..]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ceci_protocol::ChatRole;

    fn msg(role: ChatRole, content: &str) -> ChatMessage {
        ChatMessage {
            role,
            content: content.into(),
            reasoning: None,
            created_at: 0,
            provider_id: None,
            model: None,
            incomplete: false,
            error: None,
            tool_calls: vec![],
        }
    }

    #[test]
    fn recent_keeps_short_histories_whole() {
        let h = vec![msg(ChatRole::User, "a"), msg(ChatRole::Assistant, "b")];
        assert_eq!(recent(&h, 40).len(), 2);
    }

    #[test]
    fn recent_starts_with_a_user_message() {
        let h = vec![
            msg(ChatRole::User, "1"),
            msg(ChatRole::Assistant, "2"),
            msg(ChatRole::Assistant, "3"),
            msg(ChatRole::User, "4"),
            msg(ChatRole::Assistant, "5"),
        ];
        let r = recent(&h, 4);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].content, "4");
    }
}
