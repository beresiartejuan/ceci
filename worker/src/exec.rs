//! Ejecución de comandos pedidos por la IA.
//!
//! `bash -c` sin terminal ni stdin, en su propio grupo de procesos para poder
//! matar también a los hijos si se pasa del tiempo o se cancela, con un
//! entorno limpio (sin las variables del worker, que pueden tener claves) y,
//! según la config, aislado y con límites de recursos ([`crate::sandbox`]).

use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use ceci_protocol::{CommandResult, SandboxSettings};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

/// Lo que se guarda y se le devuelve al modelo (cabeza + cola).
const MAX_OUTPUT: usize = 16 * 1024;
/// Lo que se lee como máximo de un comando antes de descartar.
const MAX_CAPTURE: usize = 4 * 1024 * 1024;

/// Resuelve la carpeta de trabajo: `~`, absoluta y existente.
pub fn resolve_cwd(requested: Option<&str>, default: Option<&str>) -> Result<PathBuf> {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    let raw = requested.or(default).map(str::trim).filter(|s| !s.is_empty());
    let path = match raw {
        None | Some("~") => home,
        Some(r) => match r.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(r),
        },
    };
    if !path.is_absolute() {
        bail!("la carpeta de trabajo tiene que ser absoluta: {}", path.display());
    }
    if !path.is_dir() {
        bail!("la carpeta {} no existe", path.display());
    }
    Ok(path)
}

#[derive(Default)]
struct Capture {
    data: Vec<u8>,
    dropped: bool,
}

fn pump<R: AsyncRead + Unpin + Send + 'static>(mut r: R, buf: Arc<Mutex<Capture>>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut chunk = [0u8; 8192];
        while let Ok(n) = r.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            let mut b = buf.lock().unwrap();
            let room = MAX_CAPTURE.saturating_sub(b.data.len());
            b.data.extend_from_slice(&chunk[..n.min(room)]);
            if n > room {
                b.dropped = true;
            }
        }
    })
}

/// Recorta la salida dejando el principio y el final.
fn trim_output(raw: &[u8], dropped: bool) -> (String, bool) {
    let text = String::from_utf8_lossy(raw);
    if text.len() <= MAX_OUTPUT && !dropped {
        return (text.into_owned(), false);
    }
    let half = MAX_OUTPUT / 2;
    let head_end = text.char_indices().map(|(i, _)| i).take_while(|&i| i <= half).last().unwrap_or(0);
    let tail_start =
        text.char_indices().map(|(i, _)| i).find(|&i| i >= text.len().saturating_sub(half)).unwrap_or(text.len());
    let omitted = tail_start.saturating_sub(head_end);
    (format!("{}\n\n[… {omitted} bytes omitidos …]\n\n{}", &text[..head_end], &text[tail_start..]), true)
}

/// Variables del worker que pasan al comando; el resto (claves de API
/// incluidas) no.
pub const KEEP_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TZ",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
];

/// Ejecuta el comando. `cancel` se resuelve si hay que abortar.
pub async fn run(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    cancel: impl Future<Output = ()>,
    sandbox: &SandboxSettings,
) -> CommandResult {
    run_as(command, cwd, timeout, cancel, sandbox, crate::sandbox::Profile::Agent).await
}

/// Como [`run`], con un perfil de aislamiento.
pub async fn run_as(
    command: &str,
    cwd: &Path,
    timeout: Duration,
    cancel: impl Future<Output = ()>,
    sandbox: &SandboxSettings,
    profile: crate::sandbox::Profile,
) -> CommandResult {
    let start = Instant::now();
    let failed = |msg: String| CommandResult {
        exit_code: None,
        output: msg,
        truncated: false,
        timed_out: false,
        cancelled: false,
        duration_ms: start.elapsed().as_millis() as u64,
    };
    let argv = match crate::sandbox::argv_for(sandbox, profile, command, cwd) {
        Ok(a) => a,
        Err(e) => return failed(format!("{e:#}")),
    };
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .env_clear()
        .envs(KEEP_ENV.iter().filter_map(|k| std::env::var_os(k).map(|v| (*k, v))))
        .envs(crate::sandbox::proxy_env(sandbox))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("DEBIAN_FRONTEND", "noninteractive");

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return failed(format!("no se pudo iniciar {}: {e}", argv[0].to_string_lossy())),
    };
    let pgid = child.id().map(|id| Pid::from_raw(id as i32));
    let buf = Arc::new(Mutex::new(Capture::default()));
    let readers =
        [child.stdout.take().map(|s| pump(s, buf.clone())), child.stderr.take().map(|s| pump(s, buf.clone()))];

    let kill_group = || {
        if let Some(pg) = pgid {
            let _ = killpg(pg, Signal::SIGKILL);
        }
    };
    let (mut timed_out, mut cancelled) = (false, false);
    tokio::pin!(cancel);
    let status = tokio::select! {
        s = child.wait() => s.ok(),
        _ = tokio::time::sleep(timeout) => { timed_out = true; kill_group(); child.wait().await.ok() }
        _ = &mut cancel => { cancelled = true; kill_group(); child.wait().await.ok() }
    };
    // Si quedaron nietos con los pipes abiertos, no esperamos para siempre.
    for r in readers.into_iter().flatten() {
        let _ = tokio::time::timeout(Duration::from_secs(2), r).await;
    }
    kill_group();

    let capture = std::mem::take(&mut *buf.lock().unwrap());
    let (mut output, truncated) = trim_output(&capture.data, capture.dropped);
    let exit_code = status.and_then(|s| s.code());
    // SIGKILL sin que lo hayamos mandado: casi siempre es el límite de memoria.
    let killed = exit_code == Some(137) || status.is_some_and(|s| s.signal() == Some(9));
    if killed && sandbox.limits && !timed_out && !cancelled {
        output.push_str(&format!(
            "\n[ceci: el proceso terminó por SIGKILL; probablemente pasó el límite de memoria de {} MB]",
            sandbox.memory_max_mb
        ));
    }
    CommandResult {
        exit_code,
        output,
        truncated,
        timed_out,
        cancelled,
        duration_ms: start.elapsed().as_millis() as u64,
    }
}

/// Texto que recibe el modelo como resultado de la herramienta.
pub fn result_for_model(r: &CommandResult) -> String {
    let mut out = String::new();
    if r.timed_out {
        out.push_str("[el comando se cortó por tiempo]\n");
    }
    if r.cancelled {
        out.push_str("[el comando fue cancelado]\n");
    }
    match r.exit_code {
        Some(code) => out.push_str(&format!("exit code: {code}\n")),
        None => out.push_str("exit code: (sin código, terminado por señal)\n"),
    }
    if r.output.trim().is_empty() {
        out.push_str("(sin salida)");
    } else {
        out.push_str(&r.output);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_SANDBOX: SandboxSettings = SandboxSettings {
        isolate: false,
        writable: Vec::new(),
        dns: Vec::new(),
        proxy: None,
        no_proxy: String::new(),
        limits: false,
        memory_max_mb: 0,
        cpu_percent: 0,
        tasks_max: 0,
    };

    #[tokio::test]
    async fn runs_and_captures_both_streams() {
        let r = run(
            "echo hola; echo error >&2; exit 3",
            Path::new("/tmp"),
            Duration::from_secs(5),
            std::future::pending(),
            &NO_SANDBOX,
        )
        .await;
        assert_eq!(r.exit_code, Some(3));
        assert!(r.output.contains("hola") && r.output.contains("error"));
        assert!(!r.timed_out);
    }

    #[tokio::test]
    async fn timeout_kills_the_whole_group() {
        let start = Instant::now();
        let r = run(
            "sleep 30 & sleep 30; wait",
            Path::new("/tmp"),
            Duration::from_millis(300),
            std::future::pending(),
            &NO_SANDBOX,
        )
        .await;
        assert!(r.timed_out);
        assert!(start.elapsed() < Duration::from_secs(5), "no debería esperar a los hijos");
    }

    #[tokio::test]
    async fn cancel_stops_the_command() {
        let r = run(
            "sleep 30",
            Path::new("/tmp"),
            Duration::from_secs(60),
            tokio::time::sleep(Duration::from_millis(200)),
            &NO_SANDBOX,
        )
        .await;
        assert!(r.cancelled);
    }

    #[test]
    fn long_output_keeps_head_and_tail() {
        let big = format!("INICIO{}FINAL", "x".repeat(100_000));
        let (out, truncated) = trim_output(big.as_bytes(), false);
        assert!(truncated && out.starts_with("INICIO") && out.ends_with("FINAL"));
        assert!(out.len() < MAX_OUTPUT + 100);
    }

    #[test]
    fn cwd_must_exist() {
        assert!(resolve_cwd(Some("/no/existe"), None).is_err());
        assert!(resolve_cwd(Some("relativa"), None).is_err());
        assert!(resolve_cwd(None, None).is_ok());
    }
}
