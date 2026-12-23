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
//! - **DNS y proxy propios**: adentro se monta un `resolv.conf` generado
//!   (por defecto Quad9, que bloquea dominios de malware) sobre el del
//!   sistema, sin tocar la máquina; y si hay proxy configurado, va en
//!   `HTTP(S)_PROXY`/`ALL_PROXY`. Ninguno de los dos es infranqueable: un
//!   programa puede conectarse por IP o ignorar el proxy.
//!
//! Si una capa está activada pero falta su programa, el comando no corre
//! (falla cerrado) y el error explica qué instalar o qué desactivar.

use std::ffi::OsString;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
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

/// Cómo se aísla un comando.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// El agente principal: HOME con escritura y procesos propios.
    #[default]
    Agent,
    /// El agente de seguridad: TODO en sólo lectura (también el HOME), pero
    /// viendo los procesos reales de la máquina (sin PID namespace propio)
    /// para poder revisarlos, y sin acceso al socket de Docker (que equivale
    /// a root).
    Inspect,
    /// Una tarea delegada a otro agente (pi), que no tiene juez propio: el
    /// sistema y el HOME en sólo lectura salvo las carpetas de la tarea,
    /// procesos propios y sin credenciales a la vista (SSH, GitHub, GPG,
    /// nube, navegadores, la config y los datos de ceci, el socket de Docker).
    Delegate,
}

/// Carpetas del HOME con credenciales que no ve una tarea delegada.
const DELEGATE_HIDDEN_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".config/gh",
    ".config/ceci",
    ".local/share/ceci",
    ".aws",
    ".azure",
    ".config/gcloud",
    ".docker",
    ".kube",
    ".password-store",
    ".local/share/keyrings",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".claude",
    ".pi",
];

/// Archivos del HOME con credenciales que no ve una tarea delegada.
const DELEGATE_HIDDEN_FILES: &[&str] =
    &[".git-credentials", ".netrc", ".pgpass", ".npmrc", ".pypirc", ".claude.json", ".bash_history", ".zsh_history"];

/// Programa y argumentos para correr `bash -c command` con la config dada.
#[cfg(test)]
pub fn argv(settings: &SandboxSettings, command: &str, cwd: &Path) -> Result<Vec<OsString>> {
    argv_for(settings, Profile::Agent, command, cwd)
}

/// Como [`argv`], con un perfil de aislamiento.
pub fn argv_for(settings: &SandboxSettings, profile: Profile, command: &str, cwd: &Path) -> Result<Vec<OsString>> {
    argv_program(settings, profile, &[], &["bash".into(), "-c".into(), command.into()], cwd)
}

/// Corre `program` (programa y argumentos) aislado. `writable`: carpetas con
/// escritura del perfil [`Profile::Delegate`] (se ignora en los otros).
pub fn argv_program(
    settings: &SandboxSettings,
    profile: Profile,
    writable: &[PathBuf],
    program: &[OsString],
    cwd: &Path,
) -> Result<Vec<OsString>> {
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
        argv.extend(bwrap_args(settings, profile, writable, cwd)?);
        argv.push("--".into());
    }
    argv.extend(program.iter().cloned());
    Ok(argv)
}

fn bwrap_args(settings: &SandboxSettings, profile: Profile, writable: &[PathBuf], cwd: &Path) -> Result<Vec<OsString>> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("no se encontró el HOME del worker"))?;
    let mut a: Vec<OsString> = Vec::new();
    let mut push = |items: &[&dyn AsRef<std::ffi::OsStr>]| a.extend(items.iter().map(|i| i.as_ref().to_os_string()));
    // Todo el sistema visible pero de sólo lectura; dispositivos, /proc y /tmp propios.
    push(&[&"--ro-bind", &"/", &"/"]);
    if profile == Profile::Inspect {
        // El /proc real (viene con el `/` de arriba) para ver todos los procesos.
        push(&[&"--dev", &"/dev", &"--tmpfs", &"/dev/shm", &"--tmpfs", &"/tmp"]);
        for sock in ["/run/docker.sock", "/run/podman/podman.sock"] {
            if Path::new(sock).exists() {
                push(&[&"--ro-bind", &"/dev/null", &sock]);
            }
        }
    } else if profile == Profile::Delegate {
        push(&[&"--dev", &"/dev", &"--tmpfs", &"/dev/shm", &"--proc", &"/proc", &"--tmpfs", &"/tmp"]);
        let config = crate::config::config_dir();
        if config.is_dir() {
            push(&[&"--tmpfs", &config]);
        }
        for d in DELEGATE_HIDDEN_DIRS {
            let p = home.join(d);
            if p.is_dir() {
                push(&[&"--tmpfs", &p]);
            }
        }
        for f in DELEGATE_HIDDEN_FILES {
            let p = home.join(f);
            if p.is_file() {
                push(&[&"--ro-bind", &"/dev/null", &p]);
            }
        }
        for sock in ["/run/docker.sock", "/run/podman/podman.sock"] {
            if Path::new(sock).exists() {
                push(&[&"--ro-bind", &"/dev/null", &sock]);
            }
        }
        // Después de ocultar: las carpetas de la tarea (aunque estén adentro de una oculta).
        for w in writable {
            push(&[&"--bind", &w, &w]);
        }
    } else {
        push(&[&"--dev", &"/dev", &"--tmpfs", &"/dev/shm", &"--proc", &"/proc", &"--tmpfs", &"/tmp"]);
        // Con escritura: el HOME y las carpetas extra que existan.
        push(&[&"--bind", &home, &home]);
        for w in &settings.writable {
            let p = Path::new(w);
            if p.is_dir() {
                push(&[&"--bind", &p, &p]);
            }
        }
    }
    // DNS propio: se monta encima del resolv.conf real (si es un symlink, sobre su destino).
    if let Some(files) = dns_files(settings)? {
        for (generated, target) in files {
            push(&[&"--ro-bind", &generated, &target]);
        }
    }
    // Las claves de ceci no se ven desde adentro.
    if profile != Profile::Delegate {
        for hidden in [crate::config::config_dir(), home.join(".config/ceci")] {
            if hidden.is_dir() {
                push(&[&"--tmpfs", &hidden]);
            }
        }
    }
    if profile != Profile::Inspect {
        push(&[&"--unshare-pid"]);
    }
    push(&[&"--unshare-ipc", &"--die-with-parent", &"--new-session", &"--chdir", &cwd]);
    Ok(a)
}

/// Archivos generados para el DNS de adentro: `(generado, destino real)`.
/// `None` si se usa el DNS del sistema.
fn dns_files(settings: &SandboxSettings) -> Result<Option<Vec<(PathBuf, PathBuf)>>> {
    if settings.dns.is_empty() {
        return Ok(None);
    }
    let Ok(resolv_target) = Path::new("/etc/resolv.conf").canonicalize() else {
        return Ok(None); // sin resolv.conf no hay dónde montarlo
    };
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|d| PathBuf::from(d).join("ceci-sandbox"))
        .unwrap_or_else(|| crate::chats::data_dir().join("sandbox"));
    std::fs::create_dir_all(&dir).context("no se pudo crear la carpeta del aislamiento")?;
    let mut files = Vec::new();
    files.push((write_file(&dir, "resolv.conf", &resolv_conf(&settings.dns))?, resolv_target));
    // Si el sistema resuelve con systemd-resolved o mDNS, eso no lee el
    // resolv.conf: adentro se usa sólo `files dns`.
    if let Ok(nss) = std::fs::read_to_string("/etc/nsswitch.conf")
        && let Some(fixed) = nsswitch_without_resolvers(&nss)
        && let Ok(target) = Path::new("/etc/nsswitch.conf").canonicalize()
    {
        files.push((write_file(&dir, "nsswitch.conf", &fixed)?, target));
    }
    Ok(Some(files))
}

fn resolv_conf(dns: &[String]) -> String {
    let mut out = String::from("# Generado por ceci para los comandos de la IA.\n");
    for ip in dns {
        out.push_str(&format!("nameserver {ip}\n"));
    }
    out.push_str("options edns0 timeout:2 attempts:2\n");
    out
}

/// La línea `hosts:` sin `resolve`/`mdns*`, o `None` si no hace falta cambiarla.
fn nsswitch_without_resolvers(nss: &str) -> Option<String> {
    let needs = nss.lines().any(|l| {
        l.trim_start().starts_with("hosts:")
            && (l.contains("resolve") || l.contains("mdns") || l.contains("myhostname"))
    });
    needs.then(|| {
        nss.lines()
            .map(|l| if l.trim_start().starts_with("hosts:") { "hosts: files dns" } else { l })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    })
}

/// Escribe de forma atómica (puede haber dos comandos a la vez).
fn write_file(dir: &Path, name: &str, content: &str) -> Result<PathBuf> {
    let path = dir.join(name);
    if std::fs::read_to_string(&path).is_ok_and(|c| c == content) {
        return Ok(path);
    }
    // Único aunque dos hilos escriban en el mismo instante.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}.{seq}", std::process::id()));
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Variables del proxy para el comando.
pub fn proxy_env(settings: &SandboxSettings) -> Vec<(&'static str, String)> {
    let Some(proxy) = settings.proxy.as_deref().filter(|p| !p.is_empty()) else { return Vec::new() };
    let mut env: Vec<(&'static str, String)> =
        ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]
            .into_iter()
            .map(|k| (k, proxy.to_string()))
            .collect();
    if !settings.no_proxy.is_empty() {
        env.push(("NO_PROXY", settings.no_proxy.clone()));
        env.push(("no_proxy", settings.no_proxy.clone()));
    }
    env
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

    let mut dns: Vec<String> = Vec::new();
    for raw in s.dns.iter().map(|d| d.trim()).filter(|d| !d.is_empty()) {
        let ip: IpAddr = raw.parse().map_err(|_| anyhow!("{raw} no es una IP válida para DNS"))?;
        let ip = ip.to_string();
        if !dns.contains(&ip) {
            dns.push(ip);
        }
    }
    if dns.len() > 3 {
        bail!("como máximo 3 servidores DNS (es el límite del sistema)");
    }
    s.dns = dns;

    s.proxy = s.proxy.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    if let Some(p) = &s.proxy {
        let ok_scheme = ["http://", "https://", "socks5://", "socks5h://"].iter().any(|sch| p.starts_with(sch));
        if !ok_scheme || p.contains(char::is_whitespace) || p.split_once("://").is_some_and(|(_, rest)| rest.is_empty())
        {
            bail!("el proxy tiene que ser una URL como http://host:puerto o socks5h://host:puerto");
        }
    }
    s.no_proxy = s.no_proxy.split(',').map(str::trim).filter(|h| !h.is_empty()).collect::<Vec<_>>().join(",");
    if s.no_proxy.contains(char::is_whitespace) {
        bail!("la lista de excepciones del proxy no puede tener espacios");
    }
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
    fn inspect_profile_is_read_only_and_sees_real_processes() {
        let Some(_) = bwrap_path() else { return };
        let home = dirs::home_dir().unwrap();
        let argv = argv_for(&settings(true, false), Profile::Inspect, "ps", &home).unwrap();
        let joined = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        assert!(joined.contains("--ro-bind / /"));
        assert!(!joined.contains(&format!("--bind {}", home.display())), "el HOME no tiene escritura");
        assert!(!joined.contains("--unshare-pid"));
        assert!(!joined.contains("--proc /proc"));
        assert!(joined.contains("--tmpfs /tmp"));
    }

    #[test]
    fn delegate_profile_only_writes_task_dirs_and_hides_credentials() {
        let Some(_) = bwrap_path() else { return };
        let home = dirs::home_dir().unwrap();
        let task_dir = std::env::temp_dir();
        let argv = argv_program(
            &settings(true, false),
            Profile::Delegate,
            std::slice::from_ref(&task_dir),
            &["pi".into(), "--mode".into(), "json".into()],
            &task_dir,
        )
        .unwrap();
        let joined = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
        assert!(joined.contains("--ro-bind / /"));
        assert!(
            !joined.contains(&format!("--bind {} {} ", home.display(), home.display())),
            "el HOME no tiene escritura"
        );
        assert!(joined.contains(&format!("--bind {} {}", task_dir.display(), task_dir.display())));
        assert!(joined.contains("--unshare-pid"));
        if home.join(".ssh").is_dir() {
            assert!(joined.contains(&format!("--tmpfs {}", home.join(".ssh").display())));
        }
        assert!(joined.ends_with("-- pi --mode json"));
    }

    #[test]
    fn dns_and_proxy_are_validated() {
        let s = validate(SandboxSettings {
            dns: vec![" 9.9.9.9 ".into(), "9.9.9.9".into(), "2620:fe::fe".into()],
            proxy: Some(" http://127.0.0.1:3128 ".into()),
            no_proxy: "localhost, 127.0.0.1".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(s.dns, vec!["9.9.9.9".to_string(), "2620:fe::fe".into()]);
        assert_eq!(s.proxy.as_deref(), Some("http://127.0.0.1:3128"));
        assert_eq!(s.no_proxy, "localhost,127.0.0.1");
        assert!(proxy_env(&s).contains(&("HTTPS_PROXY", "http://127.0.0.1:3128".into())));
        let four = ["1.1.1.1", "8.8.8.8", "9.9.9.9", "1.0.0.1"].map(String::from).to_vec();
        assert!(validate(SandboxSettings { dns: four, ..Default::default() }).is_err());
        assert!(validate(SandboxSettings { dns: vec!["dns.quad9.net".into()], ..Default::default() }).is_err());
        assert!(validate(SandboxSettings { proxy: Some("ftp://x".into()), ..Default::default() }).is_err());
        assert!(proxy_env(&SandboxSettings::default()).is_empty());
    }

    #[test]
    fn generated_resolver_files() {
        assert_eq!(
            resolv_conf(&["9.9.9.9".into()]),
            "# Generado por ceci para los comandos de la IA.\nnameserver 9.9.9.9\noptions edns0 timeout:2 attempts:2\n"
        );
        let nss = "passwd: files\nhosts: files mdns4_minimal [NOTFOUND=return] resolve dns myhostname\n";
        assert_eq!(nsswitch_without_resolvers(nss).unwrap(), "passwd: files\nhosts: files dns\n");
        assert!(nsswitch_without_resolvers("hosts: files dns\n").is_none());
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
