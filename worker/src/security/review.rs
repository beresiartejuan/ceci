//! Fase 2: el agente de seguridad analiza el relevamiento de la fase 1.
//!
//! Esta fase sólo usa el relevamiento ya guardado, así que también se puede
//! repetir sobre un escaneo viejo ("Reanalizar").

use std::fmt::Write as _;
use std::time::Duration;

use ceci_protocol::{
    CheckStatus, NetScope, NetSocket, ProcessInfo, ScanData, SecurityAnalysis, SecurityScan, StepState,
};

use super::analyst::{Analyst, Task};
use super::{Cancel, ScanHandle, now_ms};
use crate::config::ProviderConfig;
use crate::state::{AppError, AppState};

/// Pruebas propias que puede hacer el agente en un escaneo.
const MAX_CHECKS: usize = 30;
/// Tiempo para pruebas antes de pedirle el informe.
const TIME_BUDGET: Duration = Duration::from_secs(15 * 60);
/// Tope del material que recibe (caracteres).
const MAX_MATERIAL: usize = 60_000;

/// Proveedor y modelo del agente: los mismos que usa el chat.
pub fn model_for(st: &AppState) -> Result<(ProviderConfig, String), AppError> {
    crate::conversations::agent_model(st).map_err(|e| AppError::bad(format!("{e:#}")))
}

const GOAL: &str = "Tarea: auditoría de seguridad completa de esta máquina (el worker de ceci). Abajo está el \
relevamiento automático que se acaba de hacer: recursos medidos durante ~2 minutos, procesos, tres fotos de la red \
con un minuto de diferencia y el estado de usuarios, SSH, arranque, paquetes, kernel, permisos y escritorio, más los \
hallazgos que sacaron unas reglas fijas. Interpretalo, verificá con pruebas propias lo importante (confirmá o \
descartá cada hallazgo de las reglas que no sea informativo, investigá lo raro: procesos, puertos expuestos, \
conexiones persistentes, persistencia reciente), buscá lo que las reglas no ven y entregá el informe.";

/// Corre la fase 2 y guarda el resultado en el escaneo.
pub async fn run(st: &AppState, handle: &ScanHandle, cancel: &Cancel) {
    let analyst = match Analyst::from_state(st) {
        Ok(a) => a,
        Err(e) => {
            handle.update(|s| {
                s.analysis = Some(SecurityAnalysis {
                    started_at: now_ms(),
                    finished_at: Some(now_ms()),
                    error: Some(format!("{e:#}")),
                    ..Default::default()
                });
            });
            return;
        }
    };
    handle.update(|s| {
        s.analysis = Some(SecurityAnalysis {
            provider_id: analyst.provider.id.clone(),
            model: analyst.model.clone(),
            started_at: now_ms(),
            ..Default::default()
        });
    });
    let scan = handle.snapshot();
    let task = Task { goal: GOAL.into(), material: material(&scan), max_checks: MAX_CHECKS, time_budget: TIME_BUDGET };
    let result = analyst
        .run(&task, cancel, |checks| {
            let checks = checks.to_vec();
            handle.update(|s| {
                if let Some(a) = s.analysis.as_mut() {
                    a.checks = checks;
                }
            });
        })
        .await;
    handle.update(|s| {
        if let Some(a) = s.analysis.as_mut() {
            a.finished_at = Some(now_ms());
            match result {
                Ok(report) => a.report = Some(report),
                Err(e) => a.error = Some(format!("{e:#}")),
            }
        }
    });
}

// ---------------------------------------------------------------- material

fn status_tag(s: CheckStatus) -> &'static str {
    match s {
        CheckStatus::Ok => "ok",
        CheckStatus::Warn => "revisar",
        CheckStatus::Bad => "MAL",
        CheckStatus::Info => "dato",
    }
}

fn scope_tag(s: NetScope) -> &'static str {
    match s {
        NetScope::Loopback => "sólo local",
        NetScope::Tailscale => "Tailscale",
        NetScope::Lan => "LAN",
        NetScope::All => "TODAS las interfaces",
        NetScope::Public => "IP pública",
    }
}

fn short(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

fn local_time(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

fn process_line(p: &ProcessInfo) -> String {
    let mut line = format!(
        "pid {} (padre {}) usuario {} `{}` CPU {:.1}% mem {} MB",
        p.pid, p.ppid, p.user, p.name, p.cpu_percent, p.mem_mb
    );
    if let Some(exe) = &p.exe {
        let _ = write!(line, " exe {exe}");
    }
    let _ = write!(line, " — {}", short(&p.command, 200));
    if !p.flags.is_empty() {
        let _ = write!(line, " [marcas: {}]", p.flags.join("; "));
    }
    line
}

fn socket_line(s: &NetSocket) -> String {
    let mut line = format!("{} {}:{}", s.proto, s.local_addr, s.local_port);
    if let (Some(a), Some(p)) = (&s.peer_addr, s.peer_port) {
        let _ = write!(line, " → {a}:{p}");
    }
    let _ = write!(line, " [{}] {}", scope_tag(s.scope), s.state);
    match (&s.process, s.pid) {
        (Some(name), Some(pid)) => {
            let _ = write!(line, " proceso {name} (pid {pid})");
        }
        (Some(name), None) => {
            let _ = write!(line, " proceso {name}");
        }
        _ => line.push_str(" proceso desconocido (de root u otro usuario)"),
    }
    line
}

/// El relevamiento como texto para el agente.
pub fn material(scan: &SecurityScan) -> String {
    let mut out = String::new();
    let d: &ScanData = &scan.data;
    let _ = writeln!(out, "# Relevamiento automático ({})", local_time(scan.started_at));

    let skipped: Vec<String> = scan
        .steps
        .iter()
        .filter(|s| s.state != StepState::Done)
        .map(|s| {
            format!("- {}: {:?}{}", s.label, s.state, s.note.as_ref().map(|n| format!(" ({n})")).unwrap_or_default())
        })
        .collect();
    let notes: Vec<String> = scan
        .steps
        .iter()
        .filter(|s| s.state == StepState::Done)
        .filter_map(|s| s.note.as_ref().map(|n| format!("- {}: {n}", s.label)))
        .collect();
    if !skipped.is_empty() || !notes.is_empty() {
        let _ = writeln!(out, "\n## Pasos con notas o incompletos");
        for l in skipped.iter().chain(&notes) {
            let _ = writeln!(out, "{l}");
        }
    }

    let _ = writeln!(out, "\n## Hallazgos de las reglas fijas ({})", d.findings.len());
    for f in &d.findings {
        let _ = writeln!(
            out,
            "- [{}] {} ({}/{}): {}",
            f.severity.label(),
            f.title,
            f.category,
            f.id,
            short(&f.detail, 400)
        );
        if let Some(e) = &f.evidence {
            let _ = writeln!(out, "  evidencia: {}", short(e, 400));
        }
    }

    if let Some(r) = &d.resources {
        let _ = writeln!(out, "\n## Recursos (medidos durante el relevamiento, {} muestras)", r.samples.len());
        let _ = writeln!(
            out,
            "CPU ({} núcleos): promedio {:.1}%, máximo {:.1}%. RAM: {} MB en total, promedio {} MB, máximo {} MB. \
             Swap total {} MB (usada al final: {} MB). Carga: {:.2} {:.2} {:.2}. Encendida hace {} h.",
            r.cpus,
            r.cpu_avg,
            r.cpu_max,
            r.memory_total_mb,
            r.mem_avg_mb,
            r.mem_max_mb,
            r.swap_total_mb,
            r.samples.last().map_or(0, |s| s.swap_used_mb),
            r.load[0],
            r.load[1],
            r.load[2],
            r.uptime_secs / 3600
        );
        for disk in &r.disks {
            let pct = (disk.used_mb * 100).checked_div(disk.size_mb).unwrap_or(0);
            let _ = writeln!(
                out,
                "- disco {} ({}, {}): {}% de {} GB",
                disk.mount,
                disk.device,
                disk.fs,
                pct,
                disk.size_mb / 1024
            );
        }
        if !r.temperatures.is_empty() {
            let temps: Vec<String> = r.temperatures.iter().map(|t| format!("{} {:.0}°C", t.label, t.celsius)).collect();
            let _ = writeln!(out, "Temperaturas: {}", temps.join(", "));
        }
    }

    if let Some(p) = &d.processes {
        let _ = writeln!(out, "\n## Procesos ({} en total)", p.total);
        let users: Vec<String> = p.by_user.iter().map(|(u, n)| format!("{u}: {n}")).collect();
        let _ = writeln!(out, "Por usuario: {}", users.join(", "));
        let _ = writeln!(out, "### Marcados como sospechosos ({})", p.suspicious.len());
        for proc in &p.suspicious {
            let _ = writeln!(out, "- {}", process_line(proc));
        }
        let _ = writeln!(out, "### Más CPU");
        for proc in p.top_cpu.iter().take(12) {
            let _ = writeln!(out, "- {}", process_line(proc));
        }
        let _ = writeln!(out, "### Más memoria");
        for proc in p.top_memory.iter().take(12) {
            let _ = writeln!(out, "- {}", process_line(proc));
        }
    }

    if let Some(n) = &d.network {
        let _ = writeln!(out, "\n## Red ({} fotos)", n.snapshots.len());
        let _ = writeln!(out, "Firewall: {}", n.firewall);
        for i in &n.interfaces {
            let _ = writeln!(out, "- interfaz {} ({}): {}", i.name, i.state, i.addresses.join(", "));
        }
        if let Some(last) = n.snapshots.last() {
            let _ = writeln!(out, "### Puertos escuchando (última foto, {})", local_time(last.at));
            for s in &last.listening {
                let _ = writeln!(out, "- {}", socket_line(s));
            }
        }
        for (i, snap) in n.snapshots.iter().enumerate() {
            let _ = writeln!(
                out,
                "Foto {} ({}): {} escuchando, {} conexiones",
                i + 1,
                local_time(snap.at),
                snap.listening.len(),
                snap.connections.len()
            );
        }
        if let Some(last) = n.snapshots.last() {
            let remote: Vec<&NetSocket> = last.connections.iter().filter(|c| c.scope != NetScope::Loopback).collect();
            let _ = writeln!(out, "### Conexiones en la última foto ({})", remote.len());
            for s in remote.iter().take(60) {
                let _ = writeln!(out, "- {}", socket_line(s));
            }
        }
        if !n.changes.is_empty() {
            let _ = writeln!(out, "### Cambios entre fotos");
            for c in &n.changes {
                let _ = writeln!(out, "- {c}");
            }
        }
        if !n.remote_peers.is_empty() {
            let _ = writeln!(out, "### Destinos remotos vistos ({})", n.remote_peers.len());
            for p in n.remote_peers.iter().take(80) {
                let _ = writeln!(out, "- {p}");
            }
        }
    }

    for section in &d.sections {
        let _ = writeln!(out, "\n## {}", section.title);
        for c in &section.checks {
            let _ = writeln!(out, "- [{}] {}: {}", status_tag(c.status), c.label, short(&c.value, 600));
        }
    }

    if out.chars().count() > MAX_MATERIAL {
        out = format!("{}\n[… relevamiento recortado]", out.chars().take(MAX_MATERIAL).collect::<String>());
    }
    out
}

#[cfg(test)]
mod tests {
    use ceci_protocol::*;

    use super::*;

    #[test]
    fn material_includes_findings_ports_and_sections() {
        let scan = SecurityScan {
            id: "x".into(),
            started_at: 1_766_400_000_000,
            steps: vec![ScanStep {
                key: "packages".into(),
                label: "Paquetes".into(),
                state: StepState::Skipped,
                note: Some("apt no respondió".into()),
            }],
            data: ScanData {
                findings: vec![SecurityFinding {
                    id: "listen-all-11434".into(),
                    severity: SecuritySeverity::High,
                    category: "red".into(),
                    title: "Ollama escucha en todas las interfaces".into(),
                    detail: "Cualquiera en la LAN puede usarlo".into(),
                    evidence: Some("tcp 0.0.0.0:11434".into()),
                    recommendation: None,
                }],
                network: Some(NetworkReport {
                    snapshots: vec![NetworkSnapshot {
                        at: 1_766_400_000_000,
                        listening: vec![NetSocket {
                            proto: "tcp".into(),
                            local_addr: "0.0.0.0".into(),
                            local_port: 11434,
                            peer_addr: None,
                            peer_port: None,
                            state: "LISTEN".into(),
                            scope: NetScope::All,
                            process: None,
                            pid: None,
                        }],
                        connections: vec![],
                    }],
                    firewall: "No hay firewall activo".into(),
                    ..Default::default()
                }),
                sections: vec![ScanSection {
                    key: "ssh".into(),
                    title: "SSH".into(),
                    checks: vec![ScanCheck {
                        label: "PasswordAuthentication".into(),
                        value: "yes".into(),
                        status: CheckStatus::Bad,
                    }],
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let text = material(&scan);
        assert!(text.contains("[alto] Ollama escucha en todas las interfaces"));
        assert!(text.contains("tcp 0.0.0.0:11434 [TODAS las interfaces] LISTEN proceso desconocido"));
        assert!(text.contains("- [MAL] PasswordAuthentication: yes"));
        assert!(text.contains("Paquetes: Skipped (apt no respondió)"));
        assert!(text.contains("Firewall: No hay firewall activo"));
    }
}
