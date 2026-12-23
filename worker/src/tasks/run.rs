//! El proceso de una tarea: arrancarlo, leer su salida, cortarlo por tiempo o
//! cancelación y decidir cómo terminó.

use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ceci_protocol::TaskState;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::output::Processor;
use super::{Launch, OutputFormat};

/// Línea más larga que se lee entera (un evento de pi puede traer un archivo).
const MAX_LINE: usize = 8 * 1024 * 1024;
/// Entre SIGTERM y SIGKILL.
const KILL_GRACE: Duration = Duration::from_secs(5);
/// Después de que sale el proceso, cuánto se espera la salida que quede en
/// los pipes (por si un nieto los dejó abiertos).
const DRAIN: Duration = Duration::from_secs(2);
/// Cada cuánto se avisa del progreso, si el registro creció.
const PROGRESS_EVERY: Duration = Duration::from_secs(3);

/// El comando listo para arrancar: entorno limpio, sin terminal, en su
/// propio grupo de procesos.
pub(super) fn command(launch: &Launch) -> Command {
    let mut cmd = Command::new(&launch.argv[0]);
    cmd.args(&launch.argv[1..])
        .env_clear()
        .envs(crate::exec::KEEP_ENV.iter().filter_map(|k| std::env::var_os(k).map(|v| (*k, v))))
        .env("TERM", "dumb")
        .env("NO_COLOR", "1")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(launch.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&launch.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    cmd
}

/// Cómo terminó el proceso.
pub(super) struct Outcome {
    pub state: TaskState,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub summary: Option<String>,
    pub steps: u32,
    pub cost_usd: Option<f64>,
    pub log_bytes: u64,
}

/// Lee una línea (sin el `\n`) guardando como mucho `max` bytes; el resto de
/// la línea se descarta. `false` al llegar al final.
async fn read_line_capped<R: AsyncBufRead + Unpin>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> bool {
    let mut any = false;
    loop {
        let avail = match r.fill_buf().await {
            Ok(a) => a,
            Err(_) => return any,
        };
        if avail.is_empty() {
            return any;
        }
        any = true;
        let newline = avail.iter().position(|&b| b == b'\n');
        let chunk = &avail[..newline.unwrap_or(avail.len())];
        let room = max.saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..chunk.len().min(room)]);
        let used = newline.map_or(avail.len(), |i| i + 1);
        r.consume(used);
        if newline.is_some() {
            return true;
        }
    }
}

fn pump<R: AsyncRead + Unpin + Send + 'static>(
    r: R,
    stderr: bool,
    tx: mpsc::Sender<(bool, String)>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut r = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if !read_line_capped(&mut r, &mut buf, MAX_LINE).await {
                break;
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            if tx.send((stderr, String::from_utf8_lossy(&buf).into_owned())).await.is_err() {
                break;
            }
        }
    })
}

fn signal_group(pgid: Option<Pid>, signal: Signal) {
    if let Some(pg) = pgid {
        let _ = killpg(pg, signal);
    }
}

fn describe_limit(d: Duration) -> String {
    let secs = d.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

/// Corre el proceso hasta el final. `progress` se llama cada tanto si el
/// registro creció.
pub(super) async fn supervise(
    mut child: Child,
    mut proc: Processor,
    timeout: Duration,
    cancel: Arc<Notify>,
    mut progress: impl FnMut(&Processor),
) -> Outcome {
    let pgid = child.id().map(|id| Pid::from_raw(id as i32));
    let (tx, mut rx) = mpsc::channel(1024);
    let readers =
        [child.stdout.take().map(|s| pump(s, false, tx.clone())), child.stderr.take().map(|s| pump(s, true, tx))];

    let deadline = Instant::now() + timeout;
    let mut tick = tokio::time::interval_at(Instant::now() + PROGRESS_EVERY, PROGRESS_EVERY);
    let mut reported = 0u64;
    let mut streams_open = true;
    // `Some` cuando el proceso ya salió (adentro, `None` si no se pudo esperar).
    let mut exited: Option<Option<ExitStatus>> = None;
    let mut stop: Option<TaskState> = None;
    let mut kill_at: Option<Instant> = None;
    let mut drain_until: Option<Instant> = None;

    loop {
        if exited.is_some() && !streams_open {
            break;
        }
        let far = Instant::now() + Duration::from_secs(3600);
        tokio::select! {
            line = rx.recv(), if streams_open => match line {
                Some((stderr, text)) => proc.line(stderr, &text),
                None => streams_open = false,
            },
            status = child.wait(), if exited.is_none() => {
                exited = Some(status.ok());
                drain_until = Some(Instant::now() + DRAIN);
            }
            _ = tokio::time::sleep_until(deadline), if stop.is_none() && exited.is_none() => {
                stop = Some(TaskState::TimedOut);
                proc.log.line(&format!("[ceci] se pasó del tiempo límite ({}): se corta", describe_limit(timeout)));
                signal_group(pgid, Signal::SIGTERM);
                kill_at = Some(Instant::now() + KILL_GRACE);
            }
            _ = cancel.notified(), if stop.is_none() && exited.is_none() => {
                stop = Some(TaskState::Cancelled);
                proc.log.line("[ceci] cancelada");
                signal_group(pgid, Signal::SIGTERM);
                kill_at = Some(Instant::now() + KILL_GRACE);
            }
            _ = tokio::time::sleep_until(kill_at.unwrap_or(far)), if kill_at.is_some() && exited.is_none() => {
                signal_group(pgid, Signal::SIGKILL);
                kill_at = None;
            }
            _ = tokio::time::sleep_until(drain_until.unwrap_or(far)), if drain_until.is_some() => break,
            _ = tick.tick() => {
                if proc.log.bytes() != reported {
                    reported = proc.log.bytes();
                    progress(&proc);
                }
            }
        }
    }
    // Lo que haya quedado vivo del grupo (nietos en segundo plano, etc.).
    signal_group(pgid, Signal::SIGKILL);
    for r in readers.into_iter().flatten() {
        r.abort();
    }

    let status = exited.flatten();
    let exit_code = status.and_then(|s| s.code());
    let pi = proc.format() == OutputFormat::PiJson;
    let ok = status.is_some_and(|s| s.success()) && !(pi && (proc.error.is_some() || proc.aborted));
    let state = stop.unwrap_or(if ok { TaskState::Done } else { TaskState::Failed });
    let error = match state {
        TaskState::TimedOut => Some(format!("se pasó del tiempo límite ({})", describe_limit(timeout))),
        TaskState::Failed => {
            let base = proc.error.clone().or_else(|| proc.aborted.then(|| "pi se abortó".to_string()));
            let base = base.unwrap_or_else(|| match (exit_code, status.and_then(|s| s.signal())) {
                (Some(code), _) => format!("terminó con código {code}"),
                (None, Some(9)) => "terminó por SIGKILL (¿se pasó del límite de memoria?)".into(),
                (None, Some(sig)) => format!("terminó por la señal {sig}"),
                (None, None) => "no se pudo esperar al proceso".into(),
            });
            match (pi && proc.error.is_none(), proc.stderr_tail()) {
                (true, Some(tail)) => Some(format!("{base}\n{tail}")),
                _ => Some(base),
            }
        }
        _ => None,
    };
    Outcome {
        state,
        exit_code,
        error,
        summary: proc.summary(),
        steps: proc.steps,
        cost_usd: proc.cost(),
        log_bytes: proc.log.bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn long_lines_are_capped_and_the_rest_skipped() {
        let data = format!("{}\nsigue\n", "x".repeat(100));
        let mut r = BufReader::with_capacity(16, data.as_bytes());
        let mut buf = Vec::new();
        assert!(read_line_capped(&mut r, &mut buf, 10).await);
        assert_eq!(buf, b"xxxxxxxxxx");
        buf.clear();
        assert!(read_line_capped(&mut r, &mut buf, 10).await);
        assert_eq!(buf, b"sigue");
        buf.clear();
        assert!(!read_line_capped(&mut r, &mut buf, 10).await);
    }
}
