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
