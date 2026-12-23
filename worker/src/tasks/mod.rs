//! Tareas en segundo plano: procesos que corren sin bloquear la conversación.
//!
//! Quien la lanza arma el argv completo (ya aislado y juzgado); acá se corre,
//! se guarda un registro legible (`<id>.log`) y el estado de todas las tareas
//! (`tasks.json`), y al terminar se avisa con un callback y un
//! [`WorkerEvent::TasksChanged`].

mod output;
mod run;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ceci_protocol::{Task, TaskDetail, TaskState, WorkerEvent};
use tokio::sync::{Notify, broadcast};

use output::{LogSink, Processor};

/// Tareas terminadas que se conservan (con sus registros).
const MAX_FINISHED: usize = 100;
/// Tiempo máximo para mirar los cambios de git al final.
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STATUS_LINES: usize = 60;
const MAX_DIFF_STAT: usize = 3000;

/// Formato de la salida estándar del proceso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    /// Eventos JSONL de `pi --mode json`.
    PiJson,
    /// Texto libre (stdout y stderr mezclados).
    Plain,
}

/// Lo necesario para arrancar una tarea.
pub struct Launch {
    /// La tarea ya completa salvo `id`, `state`, `created_at` y los resultados.
    pub task: Task,
    /// Programa y argumentos completos (ya con `systemd-run`/`bwrap`).
    pub argv: Vec<OsString>,
    /// Variables extra, además del entorno limpio de los comandos.
    pub env: Vec<(String, String)>,
    pub cwd: PathBuf,
    pub output: OutputFormat,
}

struct Inner {
    dir: PathBuf,
    events: broadcast::Sender<WorkerEvent>,
    records: Mutex<Vec<Task>>,
    /// Tareas corriendo: cómo pedirles que paren.
    running: Mutex<HashMap<String, Arc<Notify>>>,
}

#[derive(Clone)]
pub struct Tasks(Arc<Inner>);

impl Tasks {
    /// Carga las tareas de la carpeta de datos.
    pub fn load(events: broadcast::Sender<WorkerEvent>) -> Result<Self> {
        Self::with_dir(crate::chats::data_dir().join("tasks"), events)
    }

    /// Como [`Tasks::load`], en otra carpeta (para pruebas).
    pub fn with_dir(dir: PathBuf, events: broadcast::Sender<WorkerEvent>) -> Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
        let path = dir.join("tasks.json");
        let mut records: Vec<Task> = match std::fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|e| {
                tracing::warn!("tasks.json ilegible ({e}); se guarda aparte y se empieza de cero");
                let _ = std::fs::rename(&path, dir.join("tasks.json.bad"));
                Vec::new()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).with_context(|| format!("no se pudo leer {}", path.display())),
        };
        let now = crate::chats::now();
        for t in records.iter_mut().filter(|t| t.state.is_running()) {
            t.state = TaskState::Interrupted;
            t.error = Some("el worker se reinició mientras corría".into());
            t.finished_at = Some(now);
        }
        let this =
            Self(Arc::new(Inner { dir, events, records: Mutex::new(records), running: Mutex::new(HashMap::new()) }));
        let mut records = this.0.records.lock().unwrap();
        this.prune(&mut records);
        this.save(&records)?;
        drop(records);
        Ok(this)
    }

    /// Todas, las más nuevas primero.
    pub fn list(&self) -> Vec<Task> {
        let mut list = self.0.records.lock().unwrap().clone();
        list.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
        list
    }

    pub fn get(&self, id: &str) -> Option<Task> {
        self.0.records.lock().unwrap().iter().find(|t| t.id == id).cloned()
    }

    /// La tarea con los últimos `tail_bytes` de su registro.
    pub fn detail(&self, id: &str, tail_bytes: usize) -> Option<TaskDetail> {
        let task = self.get(id)?;
        let (log, truncated) = read_tail(&self.log_path(id), tail_bytes).unwrap_or_default();
        Some(TaskDetail { task, log, truncated })
    }

    /// Cuántas están corriendo.
    pub fn running(&self) -> usize {
        self.0.running.lock().unwrap().len()
    }

    /// Pide cortarla (SIGTERM al grupo y, si no sale, SIGKILL). `true` si corría.
    pub fn cancel(&self, id: &str) -> bool {
        match self.0.running.lock().unwrap().get(id) {
            Some(stop) => {
                stop.notify_one();
                true
            }
            None => false,
        }
    }

    /// Borra la tarea y su registro. Error si todavía corre.
    pub fn delete(&self, id: &str) -> Result<bool> {
        if self.0.running.lock().unwrap().contains_key(id) {
            bail!("la tarea todavía está corriendo: cancelala primero");
        }
        let mut records = self.0.records.lock().unwrap();
        let Some(pos) = records.iter().position(|t| t.id == id) else { return Ok(false) };
        records.remove(pos);
        self.save(&records)?;
        drop(records);
        remove_file(&self.log_path(id));
        self.emit(None);
        Ok(true)
    }

    /// La arranca ya. Al terminar (como sea) actualiza el registro, avisa y
    /// llama a `on_finish` una vez, desde una tarea de tokio.
    pub fn spawn(&self, launch: Launch, on_finish: impl FnOnce(Task) + Send + 'static) -> Result<Task> {
        let minutes = u64::from(launch.task.timeout_minutes.max(1));
        self.spawn_with_timeout(launch, Duration::from_secs(minutes * 60), on_finish)
    }

    fn spawn_with_timeout(
        &self,
        launch: Launch,
        timeout: Duration,
        on_finish: impl FnOnce(Task) + Send + 'static,
    ) -> Result<Task> {
        let Some(program) = launch.argv.first() else { bail!("falta el programa a ejecutar") };
        let mut task = launch.task.clone();
        task.id = self.fresh_id();
        task.created_at = crate::chats::now();
        task.state = TaskState::Running;
        task.finished_at = None;
        task.exit_code = None;
        task.summary = None;
        task.changes = None;
        task.error = None;
        task.steps = 0;
        task.cost_usd = None;
        task.log_bytes = 0;

        let log_path = self.log_path(&task.id);
        let log = LogSink::create(&log_path).with_context(|| format!("no se pudo crear {}", log_path.display()))?;
        let child = match run::command(&launch).spawn() {
            Ok(c) => c,
            Err(e) => {
                remove_file(&log_path);
                bail!("no se pudo iniciar {}: {e}", program.to_string_lossy());
            }
        };
        tracing::info!(id = %task.id, kind = ?task.kind, cwd = %launch.cwd.display(), "tarea iniciada");

        let stop = Arc::new(Notify::new());
        self.0.running.lock().unwrap().insert(task.id.clone(), stop.clone());
        {
            let mut records = self.0.records.lock().unwrap();
            records.push(task.clone());
            if let Err(e) = self.save(&records) {
                tracing::warn!("no se pudo guardar tasks.json: {e:#}");
            }
        }
        self.emit(Some(&task.id));

        let this = self.clone();
        let id = task.id.clone();
        let cwd = launch.cwd;
        let proc = Processor::new(launch.output, log);
        tokio::spawn(async move {
            let outcome = run::supervise(child, proc, timeout, stop, |p| this.progress(&id, p)).await;
            let changes = git_changes(&cwd).await;
            let task = this.finish(&id, outcome, changes);
            tracing::info!(id = %id, state = ?task.state, "tarea terminada");
            on_finish(task);
        });
        Ok(task)
    }

    fn fresh_id(&self) -> String {
        let records = self.0.records.lock().unwrap();
        loop {
            let id = crate::chats::new_id();
            if !records.iter().any(|t| t.id == id) {
                return id;
            }
        }
    }

    fn log_path(&self, id: &str) -> PathBuf {
        self.0.dir.join(format!("{id}.log"))
    }

    fn emit(&self, id: Option<&str>) {
        let _ = self.0.events.send(WorkerEvent::TasksChanged { id: id.map(str::to_string) });
    }

    /// Avance mientras corre: sólo en memoria (se guarda al terminar).
    fn progress(&self, id: &str, p: &Processor) {
        if let Some(t) = self.0.records.lock().unwrap().iter_mut().find(|t| t.id == id) {
            t.steps = p.steps;
            t.cost_usd = p.cost();
            t.log_bytes = p.log.bytes();
        }
        self.emit(Some(id));
    }

    fn finish(&self, id: &str, o: run::Outcome, changes: Option<String>) -> Task {
        let mut records = self.0.records.lock().unwrap();
        let task = match records.iter_mut().find(|t| t.id == id) {
            Some(t) => {
                t.state = o.state;
                t.finished_at = Some(crate::chats::now());
                t.exit_code = o.exit_code;
                t.error = o.error;
                t.summary = o.summary;
                t.changes = changes;
                t.steps = o.steps;
                t.cost_usd = o.cost_usd;
                t.log_bytes = o.log_bytes;
                t.clone()
            }
            // No debería pasar: no se puede borrar mientras corre.
            None => Task { id: id.to_string(), state: o.state, ..Task::default() },
        };
        self.prune(&mut records);
        if let Err(e) = self.save(&records) {
            tracing::warn!("no se pudo guardar tasks.json: {e:#}");
        }
        drop(records);
        self.0.running.lock().unwrap().remove(id);
        self.emit(Some(id));
        task
    }

    /// Deja como mucho [`MAX_FINISHED`] terminadas, borrando las más viejas.
    fn prune(&self, records: &mut Vec<Task>) {
        let mut finished: Vec<(u64, String)> =
            records.iter().filter(|t| !t.state.is_running()).map(|t| (t.created_at, t.id.clone())).collect();
        if finished.len() <= MAX_FINISHED {
            return;
        }
        finished.sort();
        let n = finished.len() - MAX_FINISHED;
        let excess: Vec<String> = finished.into_iter().take(n).map(|(_, id)| id).collect();
        records.retain(|t| !excess.contains(&t.id));
        for id in &excess {
            remove_file(&self.log_path(id));
        }
    }

    /// Escribe `tasks.json` de forma atómica.
    fn save(&self, records: &[Task]) -> Result<()> {
        let path = self.0.dir.join("tasks.json");
        let tmp = self.0.dir.join("tasks.json.tmp");
        let data = serde_json::to_vec_pretty(records)?;
        std::fs::write(&tmp, data).with_context(|| format!("no se pudo escribir {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("no se pudo reemplazar {}", path.display()))?;
        Ok(())
    }
}

fn remove_file(path: &Path) {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("no se pudo borrar {}: {e}", path.display());
    }
}

/// Los últimos `max` bytes del archivo, empezando en una línea entera (o al
/// menos en un carácter entero). `true` si se recortó.
fn read_tail(path: &Path, max: usize) -> std::io::Result<(String, bool)> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buf)?;
    if start == 0 {
        return Ok((String::from_utf8_lossy(&buf).into_owned(), false));
    }
    Ok((String::from_utf8_lossy(cut_tail_start(&buf)).into_owned(), true))
}

/// Saltea la línea cortada del principio; si no hay salto de línea, al menos
/// el carácter UTF-8 cortado.
fn cut_tail_start(buf: &[u8]) -> &[u8] {
    match buf.iter().position(|&b| b == b'\n') {
        Some(i) if i + 1 < buf.len() => &buf[i + 1..],
        _ => {
            let skip = buf.iter().take_while(|&&b| (0x80..0xC0).contains(&b)).count();
            &buf[skip..]
        }
    }
}

/// Si la carpeta es un repo de git: `git status --short` + `git diff --stat`.
async fn git_changes(cwd: &Path) -> Option<String> {
    let git = |args: &'static [&'static str]| async move {
        match tokio::time::timeout(GIT_TIMEOUT, crate::cmd::run("git", args, Some(cwd))).await {
            Ok(Ok(out)) if out.success => Some(out.stdout),
            _ => None,
        }
    };
    if git(&["rev-parse", "--is-inside-work-tree"]).await?.trim() != "true" {
        return None;
    }
    let status = git(&["status", "--short"]).await.unwrap_or_default();
    let stat = git(&["diff", "--stat"]).await.unwrap_or_default();
    let mut lines: Vec<&str> = status.lines().filter(|l| !l.trim().is_empty()).collect();
    let more = lines.len().saturating_sub(MAX_STATUS_LINES);
    lines.truncate(MAX_STATUS_LINES);
    let mut out = lines.join("\n");
    if more > 0 {
        out.push_str(&format!("\n… ({more} más)"));
    }
    let stat = stat.trim_end();
    let stat = if stat.len() > MAX_DIFF_STAT {
        output::clip_tail(stat.lines().last().unwrap_or_default().trim(), MAX_DIFF_STAT)
    } else {
        stat.to_string()
    };
    if !stat.trim().is_empty() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&stat);
    }
    (!out.trim().is_empty()).then_some(out)
}

#[cfg(test)]
mod tests;
