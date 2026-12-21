//! Configuración persistente del worker, fuera del repo:
//! `$CECI_CONFIG_DIR/worker.json` (por defecto `~/.config/ceci/worker.json`).
//!
//! Variables de entorno (tienen prioridad sobre el archivo):
//! - `CECI_CONFIG_DIR`: carpeta de configuración.
//! - `CECI_BIND`: dirección completa `ip:puerto` donde escuchar.
//! - `CECI_PORT`: puerto (si no se define `CECI_BIND`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ceci_protocol::{DEFAULT_PORT, WorkerConfig};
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

pub fn load() -> FileConfig {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::warn!("config inválida en {}: {e}; uso valores por defecto", path.display());
            FileConfig::default()
        }),
        Err(_) => {
            tracing::info!("sin config en {}; uso valores por defecto", path.display());
            FileConfig::default()
        }
    }
}

pub fn save(cfg: &FileConfig) -> Result<()> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(cfg)?)?;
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
    std::fs::create_dir_all(&path)
        .with_context(|| format!("no se pudo crear {}", path.display()))?;
    Ok(path.canonicalize()?)
}
