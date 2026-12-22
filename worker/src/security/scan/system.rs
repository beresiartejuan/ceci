//! Sistema: nombre, versión, kernel, encendido, sesiones y si falta reiniciar.

use ceci_protocol::{CheckStatus, ScanSection};

use super::processes::boot_time;
use super::resources::uptime_secs;
use super::util::{check, duration, list, local_time, read, run, section, version_key};

#[derive(Debug, Default, Clone)]
pub struct SystemFacts {
    pub running_kernel: String,
    /// Kernel más nuevo instalado en /boot, si es más nuevo que el que corre.
    pub newer_kernel: Option<String>,
    /// Por qué hace falta reiniciar, si hace falta.
    pub reboot_needed: Option<String>,
    /// Sesiones gráficas (con asiento) abiertas.
    pub graphical_sessions: usize,
}

/// Kernels instalados en /boot (`vmlinuz-<versión>`), del más nuevo al más viejo.
pub fn installed_kernels() -> Vec<String> {
    let mut kernels: Vec<String> = std::fs::read_dir("/boot")
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter_map(|n| n.strip_prefix("vmlinuz-").map(String::from))
                .collect()
        })
        .unwrap_or_default();
    kernels.sort_by_key(|k| std::cmp::Reverse(version_key(k)));
    kernels
}

pub fn os_name() -> String {
    read("/etc/os-release")
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_string())))
        .unwrap_or_else(|| "desconocido".into())
}

pub async fn collect() -> (ScanSection, SystemFacts) {
    let mut checks = Vec::new();
    let hostname = read("/proc/sys/kernel/hostname").unwrap_or_else(|| "?".into());
    checks.push(check("Nombre", hostname, CheckStatus::Info));
    checks.push(check("Sistema", os_name(), CheckStatus::Info));
    let kernel = read("/proc/sys/kernel/osrelease").unwrap_or_default();
    checks.push(check("Kernel", kernel.clone(), CheckStatus::Info));
    if let Some(cpu) = read("/proc/cpuinfo").and_then(|c| {
        c.lines().find_map(|l| l.strip_prefix("model name").map(|v| v.trim_start_matches([' ', '\t', ':']).to_string()))
    }) {
        checks.push(check("Procesador", format!("{cpu} ({} hilos)", crate::sandbox::cpus()), CheckStatus::Info));
    }
    checks.push(check("Encendida hace", duration(uptime_secs()), CheckStatus::Info));
    let boot = boot_time();
    if boot > 0 {
        checks.push(check("Arrancó", local_time(boot), CheckStatus::Info));
    }

    let mut facts = SystemFacts { running_kernel: kernel.clone(), ..Default::default() };

    // Sesiones abiertas: "ID UID USER SEAT LEADER CLASS TTY IDLE SINCE".
    match run("loginctl", &["list-sessions", "--no-legend"], 10).await {
        Ok(out) if out.success => {
            let sessions: Vec<String> = out
                .stdout
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    let user = f.get(2)?;
                    let seat = f.get(3).filter(|s| **s != "-");
                    let class = f.get(5).copied().unwrap_or("?");
                    if class == "manager" {
                        return None;
                    }
                    let tty = f.get(6).filter(|t| **t != "-");
                    if seat.is_some() {
                        facts.graphical_sessions += 1;
                    }
                    let place = match (seat, tty) {
                        (Some(s), Some(t)) => format!("{s}/{t}"),
                        (Some(s), None) => s.to_string(),
                        (None, Some(t)) => t.to_string(),
                        (None, None) => "remota".into(),
                    };
                    Some(format!("{user} ({place})"))
                })
                .collect();
            checks.push(check("Sesiones abiertas", list(&sessions, 8), CheckStatus::Info));
        }
        _ => checks.push(check("Sesiones abiertas", "no se pudo consultar loginctl", CheckStatus::Info)),
    }

    let virt = match run("systemd-detect-virt", &[], 5).await {
        Ok(out) => out.stdout.trim().to_string(),
        Err(_) => String::new(),
    };
    let virt = match virt.as_str() {
        "" => "no se pudo detectar".to_string(),
        "none" => "ninguna (máquina física)".to_string(),
        v => v.to_string(),
    };
    checks.push(check("Virtualización", virt, CheckStatus::Info));

    // ¿Hay que reiniciar?
    let newest = installed_kernels().into_iter().next();
    facts.newer_kernel = newest.filter(|n| !kernel.is_empty() && version_key(n) > version_key(&kernel));
    let mut reasons = Vec::new();
    if std::path::Path::new("/run/reboot-required").exists() {
        let pkgs = read("/run/reboot-required.pkgs").unwrap_or_default();
        let pkgs: Vec<String> = pkgs.lines().map(String::from).collect();
        reasons.push(if pkgs.is_empty() {
            "existe /run/reboot-required".to_string()
        } else {
            format!("lo piden: {}", list(&pkgs, 5))
        });
    }
    if let Some(n) = &facts.newer_kernel {
        reasons.push(format!("hay un kernel más nuevo instalado ({n})"));
    }
    facts.reboot_needed = (!reasons.is_empty()).then(|| reasons.join("; "));
    checks.push(match &facts.reboot_needed {
        Some(why) => check("Reinicio pendiente", format!("sí: {why}"), CheckStatus::Warn),
        None => check("Reinicio pendiente", "no", CheckStatus::Ok),
    });

    (section("system", "Sistema", checks), facts)
}
