//! Jobs: procesos largos (clone, pull, login) cuyo progreso se emite por SSE.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use ceci_protocol::{DeviceCode, Job, JobKind, JobState, WorkerEvent};
use regex::Regex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc};

const MAX_LOG_LINES: usize = 200;
const MAX_FINISHED_JOBS: usize = 50;
const BROADCAST_EVERY: Duration = Duration::from_millis(150);

static PERCENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,3})%").unwrap());
static DEVICE_CODE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"one-time code: ([A-Z0-9]{4}-[A-Z0-9]{4})").unwrap());
static URL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://github\.com/login/device\S*").unwrap());

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Clone)]
pub struct Jobs {
    inner: Arc<Mutex<Inner>>,
    events: broadcast::Sender<WorkerEvent>,
}

struct Inner {
    next_id: u64,
    jobs: BTreeMap<u64, Job>,
}

impl Jobs {
    pub fn new(events: broadcast::Sender<WorkerEvent>) -> Self {
        Self { inner: Arc::new(Mutex::new(Inner { next_id: 1, jobs: BTreeMap::new() })), events }
    }

    pub fn list(&self) -> Vec<Job> {
        self.inner.lock().unwrap().jobs.values().rev().cloned().collect()
    }

    /// ¿Hay algún job corriendo sobre este repo?
    pub fn busy(&self, owner: &str, name: &str) -> bool {
        self.inner.lock().unwrap().jobs.values().any(|j| {
            j.state == JobState::Running
                && match &j.kind {
                    JobKind::Clone { owner: o, name: n } | JobKind::Pull { owner: o, name: n } => o == owner && n == name,
                    JobKind::Login => false,
                }
        })
    }

    fn login_running(&self) -> bool {
        self.inner.lock().unwrap().jobs.values().any(|j| j.state == JobState::Running && j.kind == JobKind::Login)
    }

    fn create(&self, kind: JobKind) -> Job {
        let mut inner = self.inner.lock().unwrap();
        let id = inner.next_id;
        inner.next_id += 1;
        let job = Job {
            id,
            kind,
            state: JobState::Running,
            log: Vec::new(),
            progress: None,
            device_code: None,
            started_at: now(),
            finished_at: None,
        };
        inner.jobs.insert(id, job.clone());
        // Poda de jobs viejos ya terminados.
        let finished: Vec<u64> = inner.jobs.values().filter(|j| j.state != JobState::Running).map(|j| j.id).collect();
        for id in finished.iter().take(finished.len().saturating_sub(MAX_FINISHED_JOBS)) {
            inner.jobs.remove(id);
        }
        drop(inner);
        self.emit(id);
        job
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        if let Some(job) = self.inner.lock().unwrap().jobs.get_mut(&id) {
            f(job);
        }
    }

    fn emit(&self, id: u64) {
        let job = self.inner.lock().unwrap().jobs.get(&id).cloned();
        if let Some(job) = job {
            let _ = self.events.send(WorkerEvent::Job { job });
        }
    }

    fn push_line(job: &mut Job, line: &str) {
        let line = line.trim_end();
        if line.is_empty() {
            return;
        }
        if let Some(p) = PERCENT_RE.captures(line).and_then(|c| c[1].parse::<u8>().ok()) {
            job.progress = Some(p.min(100));
        }
        // Las líneas de progreso de git ("Receiving objects:  42% ...") se
        // reescriben en el lugar en vez de acumularse.
        let prefix = line.split(':').next().unwrap_or("");
        if let Some(last) = job.log.last_mut() {
            if PERCENT_RE.is_match(line) && last.split(':').next() == Some(prefix) {
                *last = line.to_string();
                return;
            }
        }
        job.log.push(line.to_string());
        if job.log.len() > MAX_LOG_LINES {
            job.log.remove(0);
        }
    }

    fn finish(&self, id: u64, result: Result<()>) {
        self.update(id, |job| {
            job.finished_at = Some(now());
            job.state = match result {
                Ok(()) => {
                    job.progress = Some(100);
                    JobState::Succeeded
                }
                Err(e) => JobState::Failed { error: format!("{e:#}") },
            };
        });
        self.emit(id);
    }

    /// Lanza un proceso como job, transmitiendo stdout+stderr línea a línea.
    /// `after` corre cuando el proceso termina bien (por ej. avisar cambios).
    pub fn spawn_process(
        &self,
        kind: JobKind,
        mut cmd: Command,
        after: impl FnOnce() + Send + 'static,
    ) -> Result<Job> {
        if kind == JobKind::Login && self.login_running() {
            bail!("ya hay un login en curso");
        }
        if let JobKind::Clone { owner, name } | JobKind::Pull { owner, name } = &kind {
            if self.busy(owner, name) {
                bail!("ya hay una operación en curso sobre {owner}/{name}");
            }
        }
        let is_login = kind == JobKind::Login;
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if is_login {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn()?;
        let job = self.create(kind);
        let id = job.id;
        let jobs = self.clone();

        tokio::spawn(async move {
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            pump(child.stdout.take(), tx.clone());
            pump(child.stderr.take(), tx);

            // gh espera un Enter antes de "abrir el navegador".
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"\n").await;
            }

            let mut last_emit = Instant::now() - BROADCAST_EVERY;
            let timeout = tokio::time::sleep(if is_login { Duration::from_secs(16 * 60) } else { Duration::from_secs(6 * 3600) });
            tokio::pin!(timeout);

            let status = loop {
                tokio::select! {
                    Some(line) = rx.recv() => {
                        let mut new_code = false;
                        jobs.update(id, |job| {
                            if is_login && job.device_code.is_none() {
                                if let Some(c) = DEVICE_CODE_RE.captures(&line) {
                                    job.device_code = Some(DeviceCode {
                                        code: c[1].to_string(),
                                        url: "https://github.com/login/device".into(),
                                    });
                                    new_code = true;
                                }
                            }
                            if let (Some(dc), Some(u)) = (job.device_code.as_mut(), URL_RE.find(&line)) {
                                dc.url = u.as_str().to_string();
                            }
                            Jobs::push_line(job, &line);
                        });
                        if new_code || last_emit.elapsed() >= BROADCAST_EVERY {
                            last_emit = Instant::now();
                            jobs.emit(id);
                        }
                    }
                    status = child.wait() => break status.map_err(anyhow::Error::from),
                    _ = &mut timeout => {
                        let _ = child.kill().await;
                        break Err(anyhow::anyhow!("se agotó el tiempo de espera"));
                    }
                }
            };
            // Vaciar lo que quede en el canal.
            while let Ok(line) = rx.try_recv() {
                jobs.update(id, |job| Jobs::push_line(job, &line));
            }

            let result = match status {
                Ok(s) if s.success() => Ok(()),
                Ok(s) => {
                    let last = jobs.inner.lock().unwrap().jobs.get(&id).and_then(|j| j.log.last().cloned());
                    Err(anyhow::anyhow!(last.unwrap_or_else(|| format!("el proceso terminó con {s}"))))
                }
                Err(e) => Err(e),
            };
            let ok = result.is_ok();
            jobs.finish(id, result);
            if ok {
                after();
            }
        });
        Ok(job)
    }
}

/// Lee un stream y manda cada línea (separando por \n y \r) al canal.
fn pump<R: AsyncRead + Unpin + Send + 'static>(stream: Option<R>, tx: mpsc::UnboundedSender<String>) {
    let Some(mut stream) = stream else { return };
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        let mut pending = Vec::new();
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    for &b in &buf[..n] {
                        if b == b'\n' || b == b'\r' {
                            if !pending.is_empty() {
                                let _ = tx.send(String::from_utf8_lossy(&pending).into_owned());
                                pending.clear();
                            }
                        } else {
                            pending.push(b);
                        }
                    }
                }
            }
        }
        if !pending.is_empty() {
            let _ = tx.send(String::from_utf8_lossy(&pending).into_owned());
        }
    });
}
