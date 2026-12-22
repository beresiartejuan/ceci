//! Ayudas comunes del relevamiento: comandos con tiempo límite, lectura de
//! archivos, permisos y armado de controles y hallazgos.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use ceci_protocol::{CheckStatus, ScanCheck, ScanSection, SecurityFinding, SecuritySeverity};

use crate::cmd;

/// Busca un programa en el PATH y en los directorios de sistema (el PATH del
/// servicio de usuario suele no tener `/usr/sbin`).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"].map(PathBuf::from))
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Corre un programa con tiempo límite (lo mata si se pasa).
pub async fn run(program: &str, args: &[&str], secs: u64) -> Result<cmd::Output> {
    let path = find_program(program).with_context(|| format!("{program} no está instalado"))?;
    let path = path.to_string_lossy();
    tokio::time::timeout(Duration::from_secs(secs), cmd::run(&path, args, None))
        .await
        .map_err(|_| anyhow!("{program} no respondió en {secs} s"))?
}

/// Igual que [`run`] pero falla si el programa sale con error; devuelve stdout.
pub async fn stdout(program: &str, args: &[&str], secs: u64) -> Result<String> {
    let out = run(program, args, secs).await?;
    if !out.success {
        let msg = out.stderr.trim();
        bail!("{program} falló: {}", clip(if msg.is_empty() { out.stdout.trim() } else { msg }, 200));
    }
    Ok(out.stdout)
}

/// Estado (`active`, `inactive`, `failed`…) de varias unidades de systemd de
/// una vez. Las que no existen quedan como `inactive`.
pub async fn units_state(units: &[&str], user: bool) -> HashMap<String, String> {
    let mut args = vec![];
    if user {
        args.push("--user");
    }
    args.push("is-active");
    args.extend_from_slice(units);
    let lines = match run("systemctl", &args, 10).await {
        Ok(out) => out.stdout,
        Err(e) => {
            tracing::debug!("systemctl is-active: {e:#}");
            String::new()
        }
    };
    let mut states: Vec<&str> = lines.lines().map(str::trim).collect();
    states.resize(units.len(), "desconocido");
    units.iter().zip(states).map(|(u, s)| (u.to_string(), s.to_string())).collect()
}

/// Contenido de un archivo, sin espacios al final.
pub fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim_end().to_string())
}

/// Permisos (los 12 bits bajos) de un archivo, sin seguir enlaces.
pub fn mode(path: impl AsRef<Path>) -> Option<u32> {
    std::fs::symlink_metadata(path).ok().map(|m| m.mode() & 0o7777)
}

/// Segundos Unix de la última modificación.
pub fn mtime(path: impl AsRef<Path>) -> Option<u64> {
    std::fs::metadata(path).ok().map(|m| m.mtime().max(0) as u64)
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Ruta con `~` en lugar del home, para mostrar.
pub fn tilde(path: &Path) -> String {
    let home = home();
    match path.strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// Recorta a `max` caracteres (respetando UTF-8) con `…` al final.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Lista legible y recortada: `a, b, c y 12 más`.
pub fn list(items: &[String], max: usize) -> String {
    if items.is_empty() {
        return "ninguno".into();
    }
    let shown = items.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > max { format!("{shown} y {} más", items.len() - max) } else { shown }
}

/// Duración legible: `3 d 4 h`, `5 h 12 min`, `40 s`.
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{secs} s"),
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// Fecha y hora local de unos segundos Unix.
pub fn local_time(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| secs.to_string())
}

pub fn octal(mode: u32) -> String {
    format!("{mode:04o}")
}

pub fn check(label: impl Into<String>, value: impl Into<String>, status: CheckStatus) -> ScanCheck {
    ScanCheck { label: label.into(), value: value.into(), status }
}

pub fn section(key: &str, title: &str, checks: Vec<ScanCheck>) -> ScanSection {
    ScanSection { key: key.into(), title: title.into(), checks }
}

pub fn finding(
    id: impl Into<String>,
    severity: SecuritySeverity,
    category: &str,
    title: impl Into<String>,
    detail: impl Into<String>,
) -> SecurityFinding {
    SecurityFinding {
        id: id.into(),
        severity,
        category: category.into(),
        title: title.into(),
        detail: detail.into(),
        evidence: None,
        recommendation: None,
    }
}

/// Completa un hallazgo con evidencia y recomendación.
pub trait FindingExt {
    fn evidence(self, e: impl Into<String>) -> Self;
    fn fix(self, r: impl Into<String>) -> Self;
}

impl FindingExt for SecurityFinding {
    fn evidence(mut self, e: impl Into<String>) -> Self {
        self.evidence = Some(clip(&e.into(), 1500));
        self
    }

    fn fix(mut self, r: impl Into<String>) -> Self {
        self.recommendation = Some(r.into());
        self
    }
}

/// Partes numéricas de una versión (`6.12.121+deb13-amd64` → `[6, 12, 121, 13, 64]`),
/// suficiente para comparar versiones de kernel de la misma serie de paquetes.
pub fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
}

/// Mapa `uid → nombre` de `/etc/passwd`.
pub fn users_by_uid() -> HashMap<u32, String> {
    read("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut parts = l.split(':');
            let name = parts.next()?;
            let uid = parts.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_respeta_utf8() {
        assert_eq!(clip("año nuevo", 4), "año…");
        assert_eq!(clip("corto", 10), "corto");
    }

    #[test]
    fn duracion_legible() {
        assert_eq!(duration(40), "40 s");
        assert_eq!(duration(3600 * 5 + 720), "5 h 12 min");
        assert_eq!(duration(86_400 * 3 + 3600 * 4), "3 d 4 h");
    }

    #[test]
    fn versiones_de_kernel() {
        assert!(version_key("6.12.121+deb13-amd64") > version_key("6.12.117+deb13-amd64"));
        assert!(version_key("6.12.9+deb13-amd64") < version_key("6.12.10+deb13-amd64"));
    }
}
