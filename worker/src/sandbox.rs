//! Aislamiento y límites de los comandos de la IA.
//!
//! Cada comando corre como
//! `systemd-run --user --scope … -- bwrap … -- bash -c <comando>`:
//!
//! - **Límites** (`systemd-run --scope`, cgroups v2 del manager de usuario):
//!   memoria máxima sin swap (si se pasa, el kernel mata al comando en vez de
//!   congelar la máquina), tope de CPU como % del procesador entero, máximo
//!   de procesos y menos prioridad de CPU que el resto. El scope sigue siendo
//!   hijo del worker, así que el tiempo máximo y la cancelación funcionan igual.
//! - **Aislamiento** (bubblewrap, sin root): el sistema en sólo lectura,
//!   `/tmp` propio, procesos en su propio PID namespace (al morir el comando
//!   mueren todos sus hijos, aunque se hayan ido a segundo plano) y la config
//!   de ceci (claves de API) oculta. El HOME y las carpetas extra quedan con
//!   escritura; la red, disponible.
//!
//! Si una capa está activada pero falta su programa, el comando no corre
//! (falla cerrado) y el error explica qué instalar o qué desactivar.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use ceci_protocol::SandboxSettings;

/// Prioridad de CPU de los comandos (el default de systemd es 100).
const CPU_WEIGHT: u32 = 50;

/// Busca un programa en el `PATH` (y en `/usr/bin`, por si el PATH del servicio es corto).
fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([PathBuf::from("/usr/bin"), PathBuf::from("/bin")])
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

pub fn bwrap_path() -> Option<PathBuf> {
    find("bwrap")
}

/// `systemd-run` y un manager de usuario al que hablarle.
pub fn systemd_run_path() -> Option<PathBuf> {
    let bus = std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("bus"))?;
    bus.exists().then(|| find("systemd-run")).flatten()
}

pub fn cpus() -> u32 {
    std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(1)
}

pub fn memory_total_mb() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|m| {
            m.lines()
                .find_map(|l| l.strip_prefix("MemTotal:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .map_or(0, |kb| kb / 1024)
}

/// Tope de CPU para systemd: `CPUQuota` es relativo a UN núcleo.
fn cpu_quota(percent_of_all: u8, cpus: u32) -> u32 {
    (u32::from(percent_of_all.clamp(1, 100)) * cpus).max(1)
}

/// Programa y argumentos para correr `bash -c command` con la config dada.
pub fn argv(settings: &SandboxSettings, command: &str, cwd: &Path) -> Result<Vec<OsString>> {
    let mut argv: Vec<OsString> = Vec::new();
    if settings.limits {
        let systemd_run = systemd_run_path().ok_or_else(|| {
            anyhow!(
                "los límites de recursos están activados pero no hay systemd-run con sesión de usuario; \
                 desactivalos en Ajustes → Aislamiento y límites"
            )
        })?;
        argv.push(systemd_run.into());
        for a in ["--user", "--scope", "--quiet", "--collect", "--description=ceci: comando de la IA"] {
            argv.push(a.into());
        }
        for p in [
            format!("MemoryMax={}M", settings.memory_max_mb),
            "MemorySwapMax=0".into(),
            // Si se pasa de memoria, muere ese proceso (y el comando ve el código 137)
            // en vez de que systemd corte todo el scope sin explicación.
            "OOMPolicy=continue".into(),
            format!("CPUQuota={}%", cpu_quota(settings.cpu_percent, cpus())),
            format!("TasksMax={}", settings.tasks_max),
            format!("CPUWeight={CPU_WEIGHT}"),
        ] {
            argv.push("-p".into());
            argv.push(p.into());
        }
        argv.push("--".into());
    }
    if settings.isolate {
        let bwrap = bwrap_path().ok_or_else(|| {
            anyhow!(
                "el aislamiento está activado pero bubblewrap no está instalado en el worker: instalalo con \
                 `sudo apt install bubblewrap` o desactivalo en Ajustes → Aislamiento y límites"
            )
        })?;
        argv.push(bwrap.into());
        argv.extend(bwrap_args(settings, cwd)?);
        argv.push("--".into());
    }
    argv.extend(["bash".into(), "-c".into(), command.into()]);
    Ok(argv)
}

fn bwrap_args(settings: &SandboxSettings, cwd: &Path) -> Result<Vec<OsString>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("no se encontró el HOME del worker"))?;
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&dyn AsRef<std::ffi::OsStr>]| a.extend(items.iter().map(|i| i.as_ref().to_os_string()));
    // Todo el sistema visible pero de sólo lectura; dispositivos, /proc y /tmp propios.
    push(&[&"--ro-bind", &"/", &"/"]);
    push(&[&"--dev", &"/dev", &"--tmpfs", &"/dev/shm", &"--proc", &"/proc", &"--tmpfs", &"/tmp"]);
    // Con escritura: el HOME y las carpetas extra que existan.
    push(&[&"--bind", &home, &home]);
    for w in &settings.writable {
        let p = Path::new(w);
        if p.is_dir() {
            push(&[&"--bind", &p, &p]);
        }
    }
    // Las claves de ceci no se ven desde adentro.
    for hidden in [crate::config::config_dir(), home.join(".config/ceci")] {
        if hidden.is_dir() {
            push(&[&"--tmpfs", &hidden]);
        }
    }
    push(&[&"--unshare-pid", &"--unshare-ipc", &"--die-with-parent", &"--new-session", &"--chdir", &cwd]);
    Ok(a)
}

/// Valida y normaliza la config que llega de la app.
pub fn validate(mut s: SandboxSettings) -> Result<SandboxSettings> {
    let total = memory_total_mb();
    if s.memory_max_mb < 256 || (total > 0 && u64::from(s.memory_max_mb) > total) {
        bail!("la memoria máxima va de 256 MB a {total} MB (la memoria del worker)");
    }
    if !(5..=100).contains(&s.cpu_percent) {
        bail!("el tope de CPU va de 5 % a 100 %");
    }
    if !(32..=65_536).contains(&s.tasks_max) {
        bail!("el máximo de procesos va de 32 a 65536");
    }
    const SYSTEM: [&str; 10] = ["/proc", "/sys", "/dev", "/boot", "/etc", "/usr", "/bin", "/sbin", "/lib", "/run"];
    let mut writable = Vec::new();
    for raw in s.writable.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
        let p = Path::new(raw);
        if !p.is_absolute() {
            bail!("la carpeta {raw} tiene que ser una ruta absoluta");
        }
        let canon = p.canonicalize().map_err(|_| anyhow!("la carpeta {raw} no existe"))?;
        if !canon.is_dir() {
            bail!("{raw} no es una carpeta");
        }
        if canon == Path::new("/") || SYSTEM.iter().any(|d| canon.starts_with(d)) {
            bail!("no se puede dar escritura a {raw}: es una carpeta del sistema");
        }
        let c = canon.to_string_lossy().into_owned();
        if !writable.contains(&c) {
            writable.push(c);
        }
    }
    s.writable = writable;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(isolate: bool, limits: bool) -> SandboxSettings {
        SandboxSettings { isolate, limits, ..Default::default() }
    }

    #[test]
    fn cpu_quota_is_relative_to_all_cores() {
        assert_eq!(cpu_quota(80, 4), 320);
        assert_eq!(cpu_quota(100, 1), 100);
        assert_eq!(cpu_quota(0, 8), 8);
    }

    #[test]
    fn without_sandbox_it_is_plain_bash() {
        let argv = argv(&settings(false, false), "echo hola", Path::new("/")).unwrap();
        assert_eq!(argv, vec![OsString::from("bash"), "-c".into(), "echo hola".into()]);
    }

    #[test]
    fn isolation_hides_ceci_config_and_keeps_home_writable() {
        let Some(_) = bwrap_path() else { return }; // sin bubblewrap no hay nada que probar
        let home = dirs::home_dir().unwrap();
        let argv = argv(&settings(true, false), "ls", &home).unwrap();
        let args: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        let joined = args.join(" ");
        assert!(joined.contains(&format!("--bind {} {}", home.display(), home.display())));
        assert!(joined.contains("--ro-bind / /"));
        assert!(joined.contains("--unshare-pid"));
        assert!(args.ends_with(&["--".into(), "bash".into(), "-c".into(), "ls".into()]));
    }

    #[test]
    fn validation_rejects_system_folders_and_bad_limits() {
        let ok = validate(SandboxSettings { writable: vec!["/tmp".into()], ..Default::default() }).unwrap();
        assert_eq!(ok.writable, vec!["/tmp".to_string()]);
        assert!(validate(SandboxSettings { writable: vec!["/etc".into()], ..Default::default() }).is_err());
        assert!(validate(SandboxSettings { writable: vec!["relativa".into()], ..Default::default() }).is_err());
        assert!(validate(SandboxSettings { cpu_percent: 0, ..Default::default() }).is_err());
        assert!(validate(SandboxSettings { memory_max_mb: 10, ..Default::default() }).is_err());
    }
}
