//! Conversaciones guardadas en el worker, un JSON por conversación:
//! `$CECI_DATA_DIR/conversations/{id}.json`
//! (por defecto `~/.local/share/ceci/conversations`).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use ceci_protocol::{Conversation, ConversationSummary};

pub const DEFAULT_TITLE: &str = "Nueva conversación";

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn dir() -> PathBuf {
    let base = std::env::var_os("CECI_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("ceci"));
    base.join("conversations")
}

fn path(id: &str) -> Result<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("id de conversación inválido");
    }
    Ok(dir().join(format!("{id}.json")))
}

pub fn new_id() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}")
}

pub fn load(id: &str) -> Result<Conversation> {
    let text = std::fs::read_to_string(path(id)?).context("la conversación no existe")?;
    Ok(serde_json::from_str(&text)?)
}

pub fn save(conv: &Conversation) -> Result<()> {
    let path = path(&conv.id)?;
    std::fs::create_dir_all(dir())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(conv)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn delete(id: &str) -> Result<()> {
    std::fs::remove_file(path(id)?).context("la conversación no existe")?;
    Ok(())
}

pub fn list() -> Vec<ConversationSummary> {
    let Ok(entries) = std::fs::read_dir(dir()) else { return Vec::new() };
    let mut out: Vec<ConversationSummary> = entries
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Conversation>(&t).ok())
        .map(|c| ConversationSummary {
            id: c.id,
            title: c.title,
            updated_at: c.updated_at,
            message_count: c.messages.len(),
            model: c.model,
        })
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

/// Título a partir del primer mensaje: una línea, hasta 60 caracteres.
pub fn title_from(content: &str) -> String {
    let line = content.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(DEFAULT_TITLE);
    let mut title: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        title.push('…');
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_escape_the_folder() {
        assert!(path("../etc/passwd").is_err());
        assert!(path("a/b").is_err());
        assert!(path("18f3a2b-c").is_ok());
    }

    #[test]
    fn titles_are_one_short_line() {
        assert_eq!(title_from("\n  Hola mundo \nsegunda"), "Hola mundo");
        let long = "x".repeat(80);
        assert_eq!(title_from(&long).chars().count(), 61);
    }
}
