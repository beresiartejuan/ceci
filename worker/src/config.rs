//! Configuración persistente del worker, fuera del repo:
//! `$CECI_CONFIG_DIR/worker.json` (por defecto `~/.config/ceci/worker.json`).
//!
//! Variables de entorno (tienen prioridad sobre el archivo):
//! - `CECI_CONFIG_DIR`: carpeta de configuración.
//! - `CECI_BIND`: dirección completa `ip:puerto` donde escuchar.
//! - `CECI_PORT`: puerto (si no se define `CECI_BIND`).

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ceci_protocol::{AgentProfile, AiProviderInfo, DEFAULT_PORT, MemorySettings, ToolSettings, WorkerConfig};
use serde::{Deserialize, Serialize};

/// Archivo completo del worker. `WorkerConfig` (lo que el cliente puede
/// leer y modificar) va aplanado; el resto sólo se edita a mano.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileConfig {
    #[serde(flatten)]
    pub shared: WorkerConfig,
    /// `ip:puerto` donde escuchar. Si falta, se usa la IP de Tailscale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
    /// Puerto cuando se escucha en la IP de Tailscale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Proveedores de IA compatibles con la API de OpenAI.
    #[serde(default, skip_serializing_if = "AiConfig::is_empty")]
    pub ai: AiConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfig {
    #[serde(default)]
    pub providers: Vec<ProviderConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<String>,
    /// Nombre y perfil del agente principal.
    #[serde(default)]
    pub agent: AgentProfile,
    /// Versiones viejas guardaban acá las instrucciones globales: al cargar
    /// pasan al perfil del agente.
    #[serde(default, skip_serializing)]
    system_prompt: Option<String>,
    /// Herramientas (comandos) y auto-aprobación.
    #[serde(default)]
    pub tools: ToolSettings,
    /// Memoria semántica del agente.
    #[serde(default)]
    pub memory: MemorySettings,
}

impl AiConfig {
    fn is_empty(&self) -> bool {
        self.providers.is_empty()
            && self.default_provider.is_none()
            && self.agent == AgentProfile::default()
            && self.tools == ToolSettings::default()
            && self.memory == MemorySettings::default()
    }

    pub fn provider(&self, id: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.id == id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    /// Base de la API: se le agrega `/chat/completions` y `/models`.
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// Alternativa a `apiKey`: nombre de una variable de entorno del worker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// Headers extra (por ejemplo `HTTP-Referer` para OpenRouter).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

impl ProviderConfig {
    pub fn api_key(&self) -> Option<String> {
        self.api_key_env
            .as_deref()
            .and_then(|var| std::env::var(var).ok())
            .or_else(|| self.api_key.clone())
            .filter(|k| !k.trim().is_empty())
    }

    pub fn info(&self) -> AiProviderInfo {
        AiProviderInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            base_url: self.base_url.clone(),
            has_api_key: self.api_key().is_some(),
            api_key_env: self.api_key_env.clone(),
            default_model: self.default_model.clone(),
        }
    }
}

impl FileConfig {
    pub fn bind_override(&self) -> Option<String> {
        std::env::var("CECI_BIND").ok().or_else(|| self.bind.clone())
    }

    pub fn port(&self) -> u16 {
        std::env::var("CECI_PORT").ok().and_then(|p| p.parse().ok()).or(self.port).unwrap_or(DEFAULT_PORT)
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CECI_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("ceci")
}

pub fn config_path() -> PathBuf {
    config_dir().join("worker.json")
}

/// Lee la config. Si el archivo no existe se usan valores por defecto; si
/// existe pero es inválido es un error: arrancar con valores por defecto
/// haría que el próximo guardado pise la config (y las claves) del usuario.
pub fn load() -> Result<FileConfig> {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).with_context(|| format!("config inválida en {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!("sin config en {}; uso valores por defecto", path.display());
            Ok(FileConfig::default())
        }
        Err(e) => Err(e).with_context(|| format!("no se pudo leer {}", path.display())),
    }
}

/// Interpreta el JSON de la config y migra campos de versiones viejas.
fn parse(text: &str) -> Result<FileConfig> {
    let mut cfg: FileConfig = serde_json::from_str(text)?;
    // `ai.systemPrompt` (instrucciones globales) pasó a ser el perfil del agente.
    if let Some(old) = cfg.ai.system_prompt.take().filter(|s| !s.trim().is_empty())
        && cfg.ai.agent.profile.trim().is_empty()
    {
        cfg.ai.agent.profile = old;
    }
    Ok(cfg)
}

pub fn save(cfg: &FileConfig) -> Result<()> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Puede contener claves de API: sólo legible por el usuario.
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(cfg)?)?;
    file.sync_all()?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Normaliza la ruta raíz que manda el cliente: expande `~`, exige ruta
/// absoluta y crea la carpeta si no existe.
pub fn normalize_root(raw: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("la ruta está vacía");
    }
    let path = if let Some(rest) = raw.strip_prefix("~") {
        let home = dirs::home_dir().context("no se pudo determinar el HOME")?;
        home.join(rest.trim_start_matches('/'))
    } else {
        PathBuf::from(raw)
    };
    if !path.is_absolute() {
        bail!("la ruta tiene que ser absoluta (o empezar con ~)");
    }
    if path == Path::new("/") {
        bail!("no se puede usar / como carpeta de repos");
    }
    std::fs::create_dir_all(&path).with_context(|| format!("no se pudo crear {}", path.display()))?;
    Ok(path.canonicalize()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_system_prompt_becomes_the_agent_profile() {
        let cfg = parse(r#"{"githubRoot": "/x", "ai": {"systemPrompt": "Sé breve."}}"#).unwrap();
        assert_eq!(cfg.ai.agent.profile, "Sé breve.");
        assert_eq!(cfg.ai.agent.context_limit, ceci_protocol::DEFAULT_CONTEXT_LIMIT);
        // El campo viejo no se vuelve a escribir.
        assert!(!serde_json::to_string(&cfg).unwrap().contains("systemPrompt"));
    }

    #[test]
    fn an_existing_profile_wins_over_the_old_prompt() {
        let cfg = parse(r#"{"ai": {"systemPrompt": "viejo", "agent": {"profile": "nuevo"}}}"#).unwrap();
        assert_eq!(cfg.ai.agent.profile, "nuevo");
    }

    #[test]
    fn invalid_json_is_an_error() {
        assert!(parse("{ roto").is_err());
    }

    #[test]
    fn empty_ai_section_is_not_written() {
        let json = serde_json::to_string(&FileConfig::default()).unwrap();
        assert!(!json.contains("\"ai\""));
    }
}
