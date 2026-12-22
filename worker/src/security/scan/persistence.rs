//! Arranque y tareas programadas: cron, timers, servicios, autostart,
//! `ld.so.preload` y archivos de persistencia tocados hace poco.

use std::path::{Path, PathBuf};

use ceci_protocol::{CheckStatus, ScanSection};

use super::dpkg::Owned;
use super::util::{check, clip, home, list, now_secs, read, run, section, tilde};

/// Días hacia atrás para "modificado hace poco".
const RECENT_DAYS: u64 = 7;

#[derive(Debug, Default, Clone)]
pub struct PersistenceFacts {
    pub preload: Option<String>,
    pub recent: Vec<String>,
    /// Entradas de cron/autostart/servicios que no vienen de ningún paquete.
    pub unpackaged: Vec<String>,
}

fn names_in(dir: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// Líneas útiles de un crontab (sin comentarios ni variables).
pub fn cron_jobs(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| {
            // VAR=valor no es una tarea.
            let first = l.split_whitespace().next().unwrap_or("");
            !(first.contains('=') && !first.starts_with('@') && !first.starts_with('*'))
        })
        .map(|l| clip(l, 160))
        .collect()
}

/// Nombres de unidad de `systemctl list-unit-files --no-legend` o de la
/// última columna (unidad del timer) de `list-timers --no-legend`.
pub fn unit_names(text: &str, timers: bool) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if timers {
                // ... UNIT ACTIVATES
                f.len().checked_sub(2).and_then(|i| f.get(i)).map(|s| s.to_string())
            } else {
                f.first().map(|s| s.to_string())
            }
        })
        .filter(|u| u.contains('.'))
        .collect()
}

/// Archivos modificados en los últimos días bajo `paths` (hasta `max`).
pub fn recently_modified(paths: &[PathBuf], since: u64, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    for root in paths {
        if !root.exists() {
            continue;
        }
        for entry in walkdir::WalkDir::new(root).max_depth(3).into_iter().flatten() {
            if out.len() >= max {
                return out;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            if modified >= since {
                out.push(format!("{} ({})", tilde(entry.path()), super::util::local_time(modified)));
            }
        }
    }
    out
}

pub async fn collect(owned: &Owned) -> (ScanSection, PersistenceFacts) {
    let mut checks = Vec::new();
    let mut facts = PersistenceFacts::default();
    let home = home();

    // Cron.
    match run("crontab", &["-l"], 10).await {
        Ok(out) if out.success => {
            let jobs = cron_jobs(&out.stdout);
            checks.push(check(
                format!("Crontab del usuario ({} tareas)", jobs.len()),
                if jobs.is_empty() { "vacío".into() } else { jobs.join("\n") },
                if jobs.is_empty() { CheckStatus::Ok } else { CheckStatus::Info },
            ));
        }
        Ok(out) if out.stderr.contains("no crontab") => {
            checks.push(check("Crontab del usuario", "no tiene", CheckStatus::Ok))
        }
        Ok(_) | Err(_) => checks.push(check("Crontab del usuario", "no se pudo leer", CheckStatus::Info)),
    }
    if let Some(text) = read("/etc/crontab") {
        let jobs = cron_jobs(&text);
        checks.push(check(format!("/etc/crontab ({} tareas)", jobs.len()), list(&jobs, 10), CheckStatus::Info));
    }
    let mut cron_files = Vec::new();
    for dir in ["/etc/cron.d", "/etc/cron.hourly", "/etc/cron.daily", "/etc/cron.weekly", "/etc/cron.monthly"] {
        let names: Vec<String> = names_in(dir).into_iter().filter(|n| n != "placeholder").collect();
        if names.is_empty() {
            continue;
        }
        for n in &names {
            let path = format!("{dir}/{n}");
            if !owned.is_empty() && !owned.contains(&path) {
                cron_files.push(path);
            }
        }
        checks.push(check(dir, list(&names, 15), CheckStatus::Info));
    }
    if !cron_files.is_empty() {
        checks.push(check("Cron fuera de paquetes", list(&cron_files, 15), CheckStatus::Warn));
        facts.unpackaged.extend(cron_files);
    }

    // Timers.
    if let Ok(out) = run("systemctl", &["list-timers", "--all", "--no-legend", "--no-pager"], 10).await {
        let timers = unit_names(&out.stdout, true);
        checks.push(check(format!("Timers del sistema ({})", timers.len()), list(&timers, 25), CheckStatus::Info));
    }
    if let Ok(out) = run("systemctl", &["--user", "list-timers", "--all", "--no-legend", "--no-pager"], 10).await
        && out.success
    {
        let timers = unit_names(&out.stdout, true);
        checks.push(check(format!("Timers del usuario ({})", timers.len()), list(&timers, 25), CheckStatus::Info));
    }

    // Servicios habilitados.
    if let Ok(out) =
        run("systemctl", &["list-unit-files", "--type=service", "--state=enabled", "--no-legend", "--no-pager"], 15)
            .await
    {
        let services = unit_names(&out.stdout, false);
        // Los que tienen el archivo en /etc/systemd/system los creó alguien a mano.
        let custom: Vec<String> = services
            .iter()
            .filter(|s| {
                let p = Path::new("/etc/systemd/system").join(s);
                std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file())
                    && (owned.is_empty() || !owned.contains(&p.to_string_lossy()))
            })
            .cloned()
            .collect();
        checks.push(check(
            format!("Servicios del sistema habilitados ({})", services.len()),
            list(&services, 60),
            CheckStatus::Info,
        ));
        if !custom.is_empty() {
            checks.push(check("Servicios propios en /etc/systemd/system", list(&custom, 20), CheckStatus::Warn));
            facts.unpackaged.extend(custom.iter().map(|s| format!("/etc/systemd/system/{s}")));
        }
    }
    if let Ok(out) =
        run("systemctl", &["--user", "list-unit-files", "--state=enabled", "--no-legend", "--no-pager"], 15).await
        && out.success
    {
        let units = unit_names(&out.stdout, false);
        checks.push(check(
            format!("Unidades del usuario habilitadas ({})", units.len()),
            list(&units, 40),
            CheckStatus::Info,
        ));
    }

    // Autostart gráfico.
    let user_autostart = home.join(".config/autostart");
    let mut entries = Vec::new();
    if let Ok(dir) = std::fs::read_dir(&user_autostart) {
        for e in dir.flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "desktop") {
                continue;
            }
            let text = read(&path).unwrap_or_default();
            if text.lines().any(|l| l.trim() == "Hidden=true") {
                continue;
            }
            let exec = text.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap_or("?");
            entries.push(format!("{}: {}", e.file_name().to_string_lossy(), clip(exec, 120)));
        }
    }
    entries.sort();
    checks.push(check(
        "Autostart del usuario (~/.config/autostart)",
        if entries.is_empty() { "nada".into() } else { entries.join("\n") },
        CheckStatus::Info,
    ));
    let system_autostart = names_in("/etc/xdg/autostart");
    let foreign: Vec<String> = system_autostart
        .iter()
        .map(|n| format!("/etc/xdg/autostart/{n}"))
        .filter(|p| !owned.is_empty() && !owned.contains(p))
        .collect();
    checks.push(check("Autostart del sistema (/etc/xdg/autostart)", list(&system_autostart, 30), CheckStatus::Info));
    if !foreign.is_empty() {
        checks.push(check("Autostart fuera de paquetes", list(&foreign, 10), CheckStatus::Warn));
        facts.unpackaged.extend(foreign);
    }

    // rc.local
    if let Some(m) = super::util::mode("/etc/rc.local") {
        checks.push(check("/etc/rc.local", format!("existe ({})", super::util::octal(m)), CheckStatus::Warn));
    }

    // ld.so.preload: carga una biblioteca en todos los procesos.
    match std::fs::read_to_string("/etc/ld.so.preload") {
        Ok(text) => {
            let libs: Vec<String> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(String::from)
                .collect();
            let value = if libs.is_empty() { "existe, vacío".to_string() } else { libs.join(", ") };
            facts.preload = Some(value.clone());
            checks.push(check(
                "/etc/ld.so.preload",
                value,
                if libs.is_empty() { CheckStatus::Warn } else { CheckStatus::Bad },
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            checks.push(check("/etc/ld.so.preload", "no existe", CheckStatus::Ok))
        }
        Err(_) => {
            facts.preload = Some("existe pero no se puede leer".into());
            checks.push(check("/etc/ld.so.preload", "existe pero no se puede leer", CheckStatus::Bad));
        }
    }

    // Archivos de arranque tocados hace poco.
    let paths: Vec<PathBuf> = [
        home.join(".config/systemd/user"),
        home.join(".local/bin"),
        home.join(".bashrc"),
        home.join(".profile"),
        home.join(".bash_profile"),
        home.join(".bash_login"),
        home.join(".zshrc"),
        home.join(".zprofile"),
        home.join(".config/autostart"),
        PathBuf::from("/etc/systemd/system"),
        PathBuf::from("/etc/cron.d"),
        PathBuf::from("/etc/profile.d"),
        PathBuf::from("/etc/profile"),
        PathBuf::from("/etc/bash.bashrc"),
        PathBuf::from("/etc/environment"),
        PathBuf::from("/etc/ld.so.preload"),
        PathBuf::from("/etc/rc.local"),
    ]
    .into();
    let since = now_secs().saturating_sub(RECENT_DAYS * 86_400);
    facts.recent = tokio::task::spawn_blocking(move || recently_modified(&paths, since, 40)).await.unwrap_or_default();
    checks.push(if facts.recent.is_empty() {
        check(format!("Modificados en los últimos {RECENT_DAYS} días"), "ninguno", CheckStatus::Ok)
    } else {
        check(format!("Modificados en los últimos {RECENT_DAYS} días"), facts.recent.join("\n"), CheckStatus::Warn)
    });

    (section("persistence", "Arranque y tareas programadas", checks), facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tareas_de_cron() {
        let jobs = cron_jobs(
            "# m h dom\nSHELL=/bin/sh\nPATH=/usr/bin\n\n17 * * * * root cd / && run-parts --report /etc/cron.hourly\n@reboot /home/u/x.sh\n",
        );
        assert_eq!(jobs.len(), 2);
        assert!(jobs[1].starts_with("@reboot"));
    }

    #[test]
    fn unidades_y_timers() {
        let timers = "Wed 2026-12-23 00:00:00 -03     7h Tue 2026-12-22 00:00:12 -03            - dpkg-db-backup.timer         dpkg-db-backup.service\nWed 2026-12-23 06:39:17 -03    14h Tue 2026-12-22 13:23:52 -03  3h 5min ago apt-daily-upgrade.timer      apt-daily-upgrade.service\n- - - - x.timer x.service\n";
        assert_eq!(unit_names(timers, true), ["dpkg-db-backup.timer", "apt-daily-upgrade.timer", "x.timer"]);
        let units = "apparmor.service                       enabled enabled\ncron.service enabled enabled\n";
        assert_eq!(unit_names(units, false), ["apparmor.service", "cron.service"]);
    }
}
