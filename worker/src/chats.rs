//! El chat principal, guardado en el worker como un único JSON:
//! `$CECI_DATA_DIR/chat.json` (por defecto `~/.local/share/ceci/chat.json`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use ceci_protocol::Conversation;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn new_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}")
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("CECI_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("ceci"))
}

/// Dónde se guarda una conversación del agente: el chat de la app y la de
/// Telegram son archivos distintos y no se mezclan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFile {
    /// `chat.json`: el chat de la app.
    App,
    /// `telegram.json`: la conversación por Telegram.
    Telegram,
}

impl ChatFile {
    pub fn path(self) -> PathBuf {
        data_dir().join(match self {
            Self::App => "chat.json",
            Self::Telegram => "telegram.json",
        })
    }
}

/// El chat principal. Si todavía no existe, uno vacío.
pub fn load() -> Result<Conversation> {
    load_from(ChatFile::App)
}

pub fn load_from(file: ChatFile) -> Result<Conversation> {
    let path = file.path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} está dañado", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Conversation::default()),
        Err(e) => Err(e).context("no se pudo leer la conversación"),
    }
}

pub fn save_to(file: ChatFile, conv: &Conversation) -> Result<()> {
    let path = file.path();
    std::fs::create_dir_all(data_dir())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(conv)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}
