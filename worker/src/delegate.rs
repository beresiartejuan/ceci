//! Delegación y tareas en segundo plano.
//!
//! El agente principal (o el usuario desde la app) puede dejar trabajo
//! corriendo sin bloquear la conversación:
//!
//! - **pi**: una tarea de código delegada al agente [pi], con su propio
//!   modelo. pi no tiene juez propio, así que:
//!   - al lanzarla, el pedido pasa por el juez de ceci como algo marcado;
//!   - corre en el perfil [`Profile::Delegate`]: sólo escribe en la carpeta de
//!     la tarea (y en su propia config), sin ver credenciales;
//!   - todo lo que hace queda en el registro, y al final se guarda qué cambió
//!     en el repo (`git status` / `git diff --stat`). No puede hacer push.
//! - **Procesos**: un comando largo (build, script, descarga…) con la misma
//!   lista de vigilancia, juez y aislamiento que `run_command`, pero sin el
//!   tope de 10 minutos ni bloquear la conversación.
//!
//! Al terminar, el agente recibe un aviso en la conversación del canal desde
//! donde se pidió (app o Telegram) y le cuenta el resultado al usuario.
//!
//! [pi]: https://github.com/badlogic/pi-mono

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use ceci_protocol::{
    Channel, ChatMessage, ChatRole, DecisionBy, PiStatus, Task, TaskKind, TaskOrigin, TaskRef, TaskSettings, TaskState,
    ToolDecision,
};
use serde_json::{Value, json};

use crate::config::ProviderConfig;
use crate::sandbox::{self, Profile};
use crate::screen::{Flag, Screening, Severity};
use crate::state::AppState;
use crate::tasks::{Launch, OutputFormat};
use crate::{chats, conversations, decisions, exec};

/// Cuánto espera el aviso de una tarea terminada a que se libere la conversación.
const REPORT_WAIT: Duration = Duration::from_secs(30 * 60);

/// Prefijo de las unidades de systemd de las tareas.
const TASK_UNIT_PREFIX: &str = "ceci-task-";

/// Corta las tareas que hayan quedado corriendo de una ejecución anterior
/// del worker (sus registros ya quedaron como interrumpidas).
pub async fn stop_orphans() {
    let pattern = format!("{TASK_UNIT_PREFIX}*.scope");
    match tokio::time::timeout(
        Duration::from_secs(20),
        crate::cmd::run("systemctl", &["--user", "stop", &pattern], None),
    )
    .await
    {
        Ok(Ok(o)) if o.success => {}
        Ok(Ok(o)) => tracing::debug!("tareas viejas: {}", o.stderr.trim()),
        _ => tracing::warn!("no se pudieron cortar las tareas viejas"),
    }
}

/// Instrucciones extra para pi.
const PI_INSTRUCTIONS: &str = "You are running unattended as a background task delegated by Ceci, the user's \
    home-server assistant. Nobody will answer questions: make reasonable decisions and finish the task. You are in \
    a sandbox: you can only write inside the current working directory; credentials (SSH keys, GitHub tokens) are \
    not available, so do not try to push, publish or deploy — leave changes in the working tree (commit locally \
    only if the task asks for it). Do not run destructive commands outside the task's scope. When you finish, end \
    with a concise summary: what you did, which files changed, how you verified it, and anything left to do.";

// ---------------------------------------------------------------- pi

/// pi y la carpeta de Node (su shebang es `#!/usr/bin/env node`).
fn find_pi() -> Option<(PathBuf, PathBuf)> {
    let home = dirs::home_dir()?;
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // nvm: la versión más nueva primero.
    if let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path().join("bin")).collect();
        versions.sort_by_key(|p| std::cmp::Reverse(version_key(p)));
        dirs.extend(versions);
    }
    dirs.extend([
        home.join(".local/share/pnpm"),
        home.join(".local/bin"),
        home.join(".pi/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
    ]);
    dirs.into_iter().find(|d| d.join("pi").is_file()).map(|d| (d.join("pi"), d))
}

/// `…/v24.21.0/bin` → `[24, 21, 0]`.
fn version_key(bin: &Path) -> Vec<u32> {
    bin.parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .map(|n| n.trim_start_matches('v').split('.').filter_map(|p| p.parse().ok()).collect())
        .unwrap_or_default()
}

/// `PATH` para pi: su carpeta (con node) primero.
fn pi_path_env(bin: &Path) -> String {
    format!("{}:/usr/local/bin:/usr/bin:/bin", bin.display())
}

async fn version_of(program: &Path, bin: &Path) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new(program).arg("--version").env("PATH", pi_path_env(bin)).output(),
    )
    .await
    .ok()?
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// Carpeta de config de pi cuando usa un proveedor de ceci (aparte de la
/// config personal del usuario en `~/.pi/agent`).
fn ceci_pi_dir() -> PathBuf {
    chats::data_dir().join("pi")
}

/// Proveedor de ceci que usa pi (si hay) y su clave.
fn pi_provider(st: &AppState, settings: &TaskSettings) -> Result<Option<(ProviderConfig, String)>> {
    let Some(id) = settings.pi_provider_id.as_deref() else { return Ok(None) };
    let provider = st
        .config
        .read()
        .unwrap()
        .ai
        .provider(id)
        .cloned()
        .ok_or_else(|| anyhow!("el proveedor {id} elegido para pi ya no existe"))?;
    if !provider.base_url.contains("openrouter.ai") {
        bail!("pi sólo puede usar un proveedor de OpenRouter de ceci (o su propia configuración)");
    }
    let key = provider.api_key().ok_or_else(|| anyhow!("el proveedor {} no tiene clave", provider.name))?;
    Ok(Some((provider, key)))
}

/// ¿Está pi instalado y listo con la configuración actual?
pub async fn pi_status(st: &AppState) -> PiStatus {
    let settings = st.config.read().unwrap().ai.tools.clone();
    let Some((pi, bin)) = find_pi() else {
        return PiStatus {
            problem: Some("pi no está instalado en el worker (ver la guía en docs/agente.md)".into()),
            ..Default::default()
        };
    };
    let version = version_of(&pi, &bin).await;
    let node = bin.join("node").is_file().then(|| bin.join("node"));
    let node_version = match &node {
        Some(n) => version_of(n, &bin).await,
        None => None,
    };
    let problem = if node.is_none() && which("node").is_none() {
        Some("no se encontró Node.js junto a pi".to_string())
    } else if version.is_none() {
        Some("pi no responde a `pi --version`".into())
    } else if !settings.sandbox.isolate || sandbox::bwrap_path().is_none() {
        Some("pi necesita el aislamiento activado (Ajustes → Aislamiento y límites)".into())
    } else {
        match pi_provider(st, &settings.tasks) {
            Err(e) => Some(format!("{e:#}")),
            Ok(Some(_)) if settings.tasks.pi_model.as_deref().is_none_or(|m| m.trim().is_empty()) => {
                Some("elegí el modelo de pi".into())
            }
            Ok(None) if !dirs::home_dir().is_some_and(|h| h.join(".pi/agent").is_dir()) => {
                Some("pi no tiene configuración propia: elegí un proveedor de OpenRouter de ceci".into())
            }
            _ => None,
        }
    };
    PiStatus {
        installed: true,
        path: Some(pi.display().to_string()),
        version,
        node: node_version,
        ready: problem.is_none(),
        problem,
    }
}

fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(program)).find(|p| p.is_file()))
}

// ---------------------------------------------------------------- lanzar

/// Un pedido de tarea, venga del agente o de la app.
pub struct Request {
    pub kind: TaskKind,
    pub title: String,
    pub input: String,
    pub cwd: String,
    pub timeout_minutes: Option<u32>,
    pub channel: Channel,
    pub origin: TaskOrigin,
    /// Contexto para el juez (la conversación), si la lanza el agente.
    pub context: Option<String>,
}

/// Carpeta de una tarea: existente y, para pi, adentro del HOME (no el HOME
/// entero ni carpetas con credenciales o datos de ceci).
fn task_dir(kind: TaskKind, raw: &str) -> Result<PathBuf> {
    let dir = exec::resolve_cwd(Some(raw), None)?.canonicalize()?;
    if kind == TaskKind::Pi {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("no se encontró el HOME"))?;
        if dir == home || !dir.starts_with(&home) {
            bail!("pi trabaja en una carpeta dentro de tu HOME (por ejemplo un repo), no en {}", dir.display());
        }
        let rel = dir.strip_prefix(&home).unwrap_or(&dir).to_string_lossy().to_string();
        for hidden in [".ssh", ".gnupg", ".config", ".local/share", ".pi", ".claude", ".aws", ".docker", ".kube"] {
            if rel == hidden || rel.starts_with(&format!("{hidden}/")) {
                bail!("pi no puede trabajar en ~/{rel}");
            }
        }
    }
    Ok(dir)
}

/// Decide si se lanza: lo del usuario pasa directo; lo del agente, por la
/// lista de vigilancia y el juez (pi siempre va al juez, porque adentro no hay otro).
async fn decide(st: &AppState, req: &Request, dir: &Path) -> ToolDecision {
    if req.origin == TaskOrigin::User {
        return ToolDecision {
            approved: true,
            by: DecisionBy::User,
            reason: "la lanzaste desde la app".into(),
            rule: None,
            flags: Vec::new(),
            risk: None,
        };
    }
    let ai = st.config.read().unwrap().ai.clone();
    let judge = ai.tools.decision_provider_id.as_deref().and_then(|id| ai.provider(id)).cloned();
    let cwd = dir.display().to_string();
    match req.kind {
        TaskKind::Command => {
            let ev =
                crate::agent::evaluate(&st.http, &ai.tools, judge.as_ref(), &req.input, &cwd, req.context.as_deref())
                    .await;
            let mut reason = ev.verdict.reason;
            if let Some(e) = ev.error.filter(|_| !ev.verdict.approved) {
                reason = format!("{reason} ({e})");
            }
            ToolDecision {
                approved: ev.verdict.approved,
                by: ev.verdict.by,
                reason,
                rule: ev.rule,
                flags: ev.flags,
                risk: ev.risk,
            }
        }
        TaskKind::Pi => {
            let flag = "delega una tarea a otro agente (pi), que actúa sin juez propio".to_string();
            let screening = Screening { flags: vec![Flag { severity: Severity::Review, reason: flag.clone() }] };
            // El juez ve el pedido como si fuera el comando que se va a ejecutar.
            let as_command = format!("pi --print {}", shell_quote(&req.input));
            let mut error = None;
            let risk = match (judge.as_ref(), ai.tools.decision_model.as_deref()) {
                (Some(p), Some(model)) => {
                    match decisions::assess(
                        &st.http,
                        p,
                        model,
                        &as_command,
                        &cwd,
                        std::slice::from_ref(&flag),
                        req.context.as_deref(),
                    )
                    .await
                    {
                        Ok(r) => Some(r),
                        Err(e) => {
                            error = Some(format!("{e:#}"));
                            None
                        }
                    }
                }
                _ => None,
            };
            let v = decisions::decide(ai.tools.trust_level, &screening, risk.as_ref());
            let reason = match error.filter(|_| !v.approved) {
                Some(e) => format!("{} ({e})", v.reason),
                None => v.reason,
            };
            ToolDecision { approved: v.approved, by: v.by, reason, rule: None, flags: vec![flag], risk }
        }
    }
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Lanza una tarea. Si el juez la bloquea, devuelve la decisión en el error
/// (`Err(Blocked)`); si falta algo, un error común.
pub async fn launch(st: &AppState, req: Request) -> Result<Task, LaunchError> {
    let ai = st.config.read().unwrap().ai.clone();
    let settings = ai.tools.tasks.clone();
    if req.origin == TaskOrigin::Agent && !(settings.enabled && ai.tools.enabled) {
        return Err(anyhow!("las tareas en segundo plano están desactivadas").into());
    }
    let title = req.title.trim().chars().take(120).collect::<String>();
    let input = req.input.trim().to_string();
    if title.is_empty() || input.is_empty() {
        return Err(anyhow!("faltan el título o qué hacer").into());
    }
    if st.tasks.running() >= usize::from(settings.max_running.max(1)) {
        return Err(anyhow!(
            "ya hay {} tareas corriendo (el máximo): esperá a que termine alguna o cancelala",
            st.tasks.running()
        )
        .into());
    }
    let timeout =
        req.timeout_minutes.unwrap_or(settings.default_timeout_minutes).clamp(1, settings.max_timeout_minutes);
    let dir = task_dir(req.kind, &req.cwd)?;

    // Antes de molestar al juez: que se pueda correr.
    let pi = match req.kind {
        TaskKind::Pi => {
            if !ai.tools.sandbox.isolate || sandbox::bwrap_path().is_none() {
                return Err(anyhow!("pi necesita el aislamiento activado (Ajustes → Aislamiento y límites)").into());
            }
            let (program, bin) = find_pi().ok_or_else(|| anyhow!("pi no está instalado en el worker"))?;
            let provider = pi_provider(st, &settings)?;
            let model = settings.pi_model.clone().filter(|m| !m.trim().is_empty());
            if provider.is_some() && model.is_none() {
                return Err(anyhow!("falta elegir el modelo de pi en Ajustes → Tareas y pi").into());
            }
            Some((program, bin, provider, model))
        }
        TaskKind::Command => None,
    };

    let decision = decide(st, &req, &dir).await;
    if !decision.approved {
        return Err(LaunchError::Blocked(Box::new(decision)));
    }

    let (argv, env, output, model) = match pi {
        Some((program, bin, provider, model)) => {
            let mut args: Vec<OsString> =
                vec![program.into(), "--mode".into(), "json".into(), "--no-session".into(), "--no-approve".into()];
            let mut env = vec![("PATH".to_string(), pi_path_env(&bin)), ("PI_TELEMETRY".into(), "0".into())];
            let agent_dir = match &provider {
                Some((_, key)) => {
                    let d = ceci_pi_dir();
                    std::fs::create_dir_all(&d)?;
                    env.push(("PI_CODING_AGENT_DIR".into(), d.display().to_string()));
                    env.push(("OPENROUTER_API_KEY".into(), key.clone()));
                    args.extend(["--provider".into(), "openrouter".into()]);
                    d
                }
                None => dirs::home_dir().unwrap_or_default().join(".pi/agent"),
            };
            if let Some(m) = &model {
                args.extend(["--model".into(), m.into()]);
            }
            if let Some(t) = settings.pi_thinking.as_deref().filter(|t| !t.is_empty()) {
                args.extend(["--thinking".into(), t.into()]);
            }
            args.extend(["--append-system-prompt".into(), PI_INSTRUCTIONS.into(), input.clone().into()]);
            let writable = [dir.clone(), agent_dir];
            let argv = sandbox::argv_program(&ai.tools.sandbox, Profile::Delegate, &writable, &args, &dir)?;
            (argv, env, OutputFormat::PiJson, model.or(Some("(configuración propia de pi)".into())))
        }
        None => {
            let argv = sandbox::argv_for(&ai.tools.sandbox, Profile::Agent, &input, &dir)?;
            (
                argv,
                crate::sandbox::proxy_env(&ai.tools.sandbox).into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
                OutputFormat::Plain,
                None,
            )
        }
    };

    // Unidad con nombre conocido: si el worker se reinicia, se corta al arrancar.
    let mut argv = argv;
    if argv.first().is_some_and(|p| Path::new(p).file_name().is_some_and(|n| n == "systemd-run")) {
        argv.insert(1, format!("--unit={TASK_UNIT_PREFIX}{}", chats::new_id()).into());
    }

    let task = Task {
        kind: req.kind,
        title,
        input,
        cwd: dir.display().to_string(),
        channel: req.channel,
        origin: req.origin,
        model,
        timeout_minutes: timeout,
        decision: Some(decision),
        ..Default::default()
    };
    let notify = settings.notify;
    let st2 = st.clone();
    let task = st.tasks.spawn(Launch { task, argv, env, cwd: dir, output }, move |done| {
        if notify {
            tokio::spawn(report_boxed(st2, done));
        }
    })?;
    tracing::info!("tarea {} «{}» lanzada ({:?})", task.id, task.title, task.kind);
    Ok(task)
}

/// Error al lanzar: bloqueada por el juez, o algo que falta.
pub enum LaunchError {
    Blocked(Box<ToolDecision>),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for LaunchError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

impl From<std::io::Error> for LaunchError {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.into())
    }
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Blocked(d) => write!(f, "el juez no la dejó lanzar: {}", d.reason),
            Self::Other(e) => write!(f, "{e:#}"),
        }
    }
}

// ---------------------------------------------------------------- aviso al terminar

pub fn state_label(s: TaskState) -> &'static str {
    match s {
        TaskState::Running => "corriendo",
        TaskState::Done => "terminó bien",
        TaskState::Failed => "falló",
        TaskState::Cancelled => "cancelada",
        TaskState::TimedOut => "se cortó por tiempo",
        TaskState::Interrupted => "interrumpida (se reinició el worker)",
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

/// Texto que recibe el agente cuando termina una tarea.
fn report_text(t: &Task) -> String {
    let mut out = format!(
        "La tarea en segundo plano «{}» ({}, id {}) {}.\nCarpeta: {}\n",
        t.title,
        if t.kind == TaskKind::Pi { "delegada a pi" } else { "proceso" },
        t.id,
        state_label(t.state),
        t.cwd
    );
    if let Some(c) = t.exit_code {
        out.push_str(&format!("Código de salida: {c}\n"));
    }
    if let Some(e) = &t.error {
        out.push_str(&format!("Error: {}\n", clip(e, 800)));
    }
    if let Some(s) = &t.summary {
        out.push_str(&format!("\nResumen:\n{}\n", clip(s, 3000)));
    }
    if let Some(c) = &t.changes {
        out.push_str(&format!("\nCambios en la carpeta:\n{}\n", clip(c, 2000)));
    }
    out.push_str(
        "\nContale al usuario el resultado en pocas líneas. Si hace falta, revisá con `task_status` o con comandos \
         (por ejemplo el diff) antes de darlo por bueno. No repitas la tarea si falló sin entender por qué.",
    );
    out
}

/// [`report`] con un tipo concreto: corta el ciclo de tipos entre responder,
/// lanzar una tarea y avisar (que vuelve a responder).
fn report_boxed(st: AppState, task: Task) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move { report(&st, task).await })
}

/// El agente avisa del resultado en el canal donde se pidió.
async fn report(st: &AppState, task: Task) {
    let mut channel = task.channel;
    if channel == Channel::Telegram && crate::telegram::ensure_linked(st).is_err() {
        channel = Channel::App;
    }
    let Some(lease) = st.conversations.acquire(channel, REPORT_WAIT).await else {
        tracing::warn!("tarea {}: la conversación estuvo ocupada demasiado tiempo para avisar", task.id);
        return;
    };
    let request = conversations::Request {
        message: ChatMessage {
            task: Some(TaskRef { id: task.id.clone(), title: task.title.clone(), state: task.state }),
            ..ChatMessage::new(ChatRole::User, report_text(&task), chats::now())
        },
        allow_tools: true,
        temperature: None,
        background: true,
    };
    let outcome = match channel {
        Channel::App => conversations::run_unattended(st, lease, request).await,
        Channel::Telegram => crate::telegram::run_turn(st, lease, request).await,
    };
    if let Err(e) = outcome {
        tracing::warn!("tarea {}: no se pudo avisar: {e:#}", task.id);
    }
}

// ---------------------------------------------------------------- herramientas del agente

pub const TOOL_NAMES: [&str; 5] = ["delegate_task", "start_process", "list_tasks", "task_status", "cancel_task"];

pub const PROMPT: &str = "Tareas en segundo plano: no bloqueás la conversación con trabajo largo.\n\
- `delegate_task`: delegale a pi (un agente de código con su propio modelo) una tarea de programación de \
  varios pasos en un repo o carpeta (implementar algo, arreglar un bug, refactorizar, escribir tests, investigar \
  un código grande). Escribí un pedido autocontenido: objetivo, carpeta, restricciones, cómo verificarlo. pi \
  trabaja solo, sin juez propio, en una caja donde sólo puede escribir en esa carpeta y sin credenciales (no \
  puede hacer push). Usalo para trabajo pesado; lo chico hacelo vos.\n\
- `start_process`: un comando largo (build, tests, descargas, scripts) que tardaría más de un par de minutos: \
  corre aislado como `run_command`, pero sin tope de 10 minutos y sin bloquear.\n\
- Al lanzar, avisale al usuario y seguí; cuando termine te llega un aviso en esta conversación con el resumen y \
  los cambios: revisalos y contale el resultado. Con `list_tasks` y `task_status` ves cómo van; con \
  `cancel_task` las cortás. Lanzar una tarea pasa por el juez igual que un comando.";

pub fn tools() -> Value {
    let timeout =
        json!({ "type": "integer", "description": "Max minutes before it is stopped (default from settings)." });
    json!([
        {
            "type": "function",
            "function": {
                "name": "delegate_task",
                "description": "Delegate a multi-step coding/research task to the pi coding agent, running in the background in a sandbox that can only write inside `cwd` and has no credentials (no git push). Returns immediately with a task id; you will get a message with the result when it finishes.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Short title (Spanish)." },
                        "prompt": { "type": "string", "description": "Self-contained instructions for pi: goal, constraints, how to verify, what to report. Write it in English or Spanish." },
                        "cwd": { "type": "string", "description": "Folder to work in (inside the user's home, e.g. ~/code/repo). Absolute or starting with ~." },
                        "timeout_minutes": timeout
                    },
                    "required": ["title", "prompt", "cwd"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "start_process",
                "description": "Start a long shell command in the background (same sandbox, watchlist and safety judge as run_command, but no 10-minute cap and it doesn't block). Returns a task id; you will get a message with the result when it finishes.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Short title (Spanish)." },
                        "command": { "type": "string", "description": "The shell command (bash -c)." },
                        "cwd": { "type": "string", "description": "Working directory (absolute or starting with ~)." },
                        "timeout_minutes": timeout
                    },
                    "required": ["title", "command", "cwd"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_tasks",
                "description": "List recent background tasks with id, state, title and timing.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "task_status",
                "description": "Show a background task: state, summary, changes and the end of its log.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "log_chars": { "type": "integer", "description": "How much of the end of the log to show (default 4000, max 20000)." }
                    },
                    "required": ["id"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "cancel_task",
                "description": "Stop a running background task.",
                "parameters": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }
            }
        }
    ])
}

fn task_line(t: &Task) -> String {
    let when = |s: u64| {
        chrono::DateTime::from_timestamp(s as i64, 0)
            .map(|d| d.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
            .unwrap_or_default()
    };
    let mut line = format!(
        "- [{}] «{}» — {} — {} — {} — desde {}",
        t.id,
        t.title,
        if t.kind == TaskKind::Pi { "pi" } else { "proceso" },
        state_label(t.state),
        t.cwd,
        when(t.created_at)
    );
    if let Some(f) = t.finished_at {
        line.push_str(&format!(" hasta {}", when(f)));
    }
    line
}

/// Ejecuta una herramienta de tareas. Devuelve el texto para el modelo y, si
/// lanzó (o intentó lanzar) una tarea, la decisión del juez.
pub async fn call(
    st: &AppState,
    tool: &str,
    args: &Value,
    channel: Channel,
    context: String,
) -> (String, Option<ToolDecision>) {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    match tool {
        "delegate_task" | "start_process" => {
            let kind = if tool == "delegate_task" { TaskKind::Pi } else { TaskKind::Command };
            let input = text(if kind == TaskKind::Pi { "prompt" } else { "command" }).unwrap_or_default();
            let req = Request {
                kind,
                title: text("title").unwrap_or_default().to_string(),
                input: input.to_string(),
                cwd: text("cwd").unwrap_or("~").to_string(),
                timeout_minutes: args.get("timeout_minutes").and_then(Value::as_u64).map(|m| m as u32),
                channel,
                origin: TaskOrigin::Agent,
                context: Some(context),
            };
            match launch(st, req).await {
                Ok(t) => (
                    format!(
                        "Task started in the background: id {} («{}»), up to {} minutes. Tell the user in one line; \
                         you will receive a message with the result when it finishes.",
                        t.id, t.title, t.timeout_minutes
                    ),
                    t.decision,
                ),
                Err(LaunchError::Blocked(d)) => (
                    format!(
                        "The safety judge blocked this task and it was not started: {}. Do not retry it disguised; \
                         explain to the user what would be needed.",
                        d.reason
                    ),
                    Some(*d),
                ),
                Err(e) => (format!("Error: {e}"), None),
            }
        }
        "list_tasks" => {
            let list = st.tasks.list();
            if list.is_empty() {
                return ("There are no background tasks.".into(), None);
            }
            (list.iter().take(15).map(task_line).collect::<Vec<_>>().join("\n"), None)
        }
        "task_status" => {
            let Some(id) = text("id") else { return ("Error: falta el id".into(), None) };
            let chars = args.get("log_chars").and_then(Value::as_u64).unwrap_or(4000).clamp(200, 20_000) as usize;
            match st.tasks.detail(id, chars * 4) {
                None => (format!("There is no task with id {id}."), None),
                Some(d) => {
                    let t = &d.task;
                    let mut out = task_line(t);
                    if let Some(s) = &t.summary {
                        out.push_str(&format!("\n\nSummary:\n{}", clip(s, 3000)));
                    }
                    if let Some(c) = &t.changes {
                        out.push_str(&format!("\n\nChanges:\n{}", clip(c, 2000)));
                    }
                    if let Some(e) = &t.error {
                        out.push_str(&format!("\n\nError: {e}"));
                    }
                    let log: String = {
                        let n = d.log.chars().count();
                        d.log.chars().skip(n.saturating_sub(chars)).collect()
                    };
                    out.push_str(&format!("\n\nEnd of the log:\n{log}"));
                    (out, None)
                }
            }
        }
        "cancel_task" => {
            let Some(id) = text("id") else { return ("Error: falta el id".into(), None) };
            if st.tasks.cancel(id) {
                (format!("Task {id} is being stopped."), None)
            } else {
                (format!("Task {id} was not running."), None)
            }
        }
        other => (format!("Error: herramienta desconocida {other}"), None),
    }
}

/// Valida los ajustes de tareas (`PUT /api/tasks/settings`).
pub fn validate_settings(st: &AppState, mut s: TaskSettings) -> Result<TaskSettings> {
    if !(1..=5).contains(&s.max_running) {
        bail!("las tareas a la vez van de 1 a 5");
    }
    if !(1..=1440).contains(&s.max_timeout_minutes) || !(1..=s.max_timeout_minutes).contains(&s.default_timeout_minutes)
    {
        bail!("los tiempos van de 1 minuto a 24 horas, y el de por defecto no puede pasar al máximo");
    }
    s.pi_model = s.pi_model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
    s.pi_thinking = s.pi_thinking.map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty());
    if let Some(t) = &s.pi_thinking
        && !["off", "minimal", "low", "medium", "high", "xhigh", "max"].contains(&t.as_str())
    {
        bail!("nivel de razonamiento desconocido: {t}");
    }
    s.pi_provider_id = s.pi_provider_id.filter(|p| !p.trim().is_empty());
    pi_provider(st, &s)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvm_versions_sort_numerically() {
        let a = PathBuf::from("/h/.nvm/versions/node/v9.11.2/bin");
        let b = PathBuf::from("/h/.nvm/versions/node/v24.21.0/bin");
        assert!(version_key(&b) > version_key(&a));
        assert_eq!(version_key(&b), vec![24, 21, 0]);
    }

    #[test]
    fn pi_only_works_inside_home_folders() {
        let home = dirs::home_dir().unwrap();
        assert!(task_dir(TaskKind::Pi, "~").is_err(), "no el HOME entero");
        assert!(task_dir(TaskKind::Pi, "/tmp").is_err() || !std::env::temp_dir().starts_with(&home));
        if home.join(".ssh").is_dir() {
            assert!(task_dir(TaskKind::Pi, "~/.ssh").is_err());
        }
        if home.join(".config").is_dir() {
            assert!(task_dir(TaskKind::Pi, "~/.config").is_err());
        }
        assert!(task_dir(TaskKind::Command, "/tmp").is_ok(), "los procesos corren donde run_command");
        assert!(task_dir(TaskKind::Pi, "~/no-existe-esta-carpeta-xyz").is_err());
    }

    #[test]
    fn report_text_has_the_essentials() {
        let t = Task {
            id: "abc".into(),
            kind: TaskKind::Pi,
            title: "Arreglar tests".into(),
            cwd: "/home/u/code/x".into(),
            state: TaskState::Done,
            summary: Some("Arreglé 3 tests.".into()),
            changes: Some(" M src/lib.rs".into()),
            ..Default::default()
        };
        let text = report_text(&t);
        assert!(text.contains("«Arreglar tests» (delegada a pi, id abc) terminó bien"));
        assert!(text.contains("Arreglé 3 tests."));
        assert!(text.contains(" M src/lib.rs"));
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }
}
