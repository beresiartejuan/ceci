//! Conexión opcional con un bot de Telegram para hablar con el agente
//! principal desde el teléfono.
//!
//! - El worker no está expuesto a internet: recibe los mensajes con long
//!   polling (`getUpdates`), no con webhook.
//! - Sólo responde a **una** cuenta, vinculada con un código de un solo uso
//!   que se genera en la app (`/start <código>`). Lo demás se ignora.
//! - La conversación de Telegram se guarda aparte (`telegram.json`) y no se
//!   mezcla con el chat de la app, pero es el mismo agente: perfil, memoria,
//!   rutinas, comandos (con el juez) y búsqueda web.
//! - Las rutinas con canal Telegram corren en esa conversación y mandan su
//!   resultado por acá.
//! - Aviso de inactividad: si el servidor lleva un rato sin hacer nada (ver
//!   [`crate::activity`]), el agente pregunta si hay otra tarea, con botones
//!   para posponer el aviso. Nunca en el horario de silencio.

pub mod api;
pub mod format;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use ceci_protocol::{
    Channel, ChatMessage, ChatRole, ChatStreamEvent, DEFAULT_AGENT_NAME, DecisionBy, TelegramPairing, TelegramStatus,
    ToolCallRecord, WorkerEvent,
};
use chrono::Timelike;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};

use self::api::{Bot, Button, CallbackQuery, Message, TgError, Update};
use crate::ai;
use crate::chats;
use crate::config::TelegramConfig;
use crate::conversations;
use crate::state::AppState;

/// Segundos que espera cada `getUpdates`.
const POLL_TIMEOUT: u32 = 50;
/// Vida de un código de vinculación.
const PAIRING_TTL: u64 = 10 * 60;
/// Intentos fallidos de vinculación antes de invalidar el código.
const PAIRING_ATTEMPTS: u32 = 5;
/// Reintentos de envío (por ejemplo, recién prendida la máquina, sin red todavía).
const SEND_RETRY_FOR: Duration = Duration::from_secs(150);
/// Cuánto espera un mensaje a que termine la respuesta anterior.
const WAIT_FOR_TURN: Duration = Duration::from_secs(15 * 60);
/// Líneas de progreso que se muestran mientras el agente trabaja.
const STATUS_LINES: usize = 8;

const COMMANDS: &[(&str, &str)] = &[
    ("nuevo", "Empezar una conversación nueva"),
    ("cancelar", "Cortar lo que estoy haciendo"),
    ("estado", "Cómo está el servidor"),
    ("tareas", "Tareas en segundo plano"),
    ("ayuda", "Qué puedo hacer"),
];

// ---------------------------------------------------------------- estado

/// Estado de Telegram compartido por la API, el bot y el aviso de inactividad.
#[derive(Clone, Default)]
pub struct Telegram(Arc<Inner>);

#[derive(Default)]
struct Inner {
    runtime: Mutex<Runtime>,
    /// Cambió la config: reiniciar la conexión.
    changed: Notify,
    saved: Mutex<Option<Saved>>,
    pairing_failures: AtomicU32,
}

#[derive(Default, Clone, PartialEq)]
struct Runtime {
    connected: bool,
    error: Option<String>,
    pairing: Option<TelegramPairing>,
}

/// Lo que se recuerda entre reinicios (`telegram-state.json`).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// Próximo `update_id` a pedir (los anteriores ya se procesaron).
    #[serde(default)]
    offset: i64,
    /// Última actividad sobre la que ya se avisó (para avisar una vez por período sin actividad).
    #[serde(default)]
    nudged_for: u64,
    /// No avisar antes de esto (segundos Unix).
    #[serde(default)]
    snooze_until: u64,
}

fn saved_path() -> PathBuf {
    chats::data_dir().join("telegram-state.json")
}

impl Telegram {
    /// Reinicia la conexión con la config nueva.
    pub fn reload(&self) {
        self.0.changed.notify_one();
    }

    fn runtime(&self) -> Runtime {
        self.0.runtime.lock().unwrap().clone()
    }

    fn set_runtime(&self, st: &AppState, f: impl FnOnce(&mut Runtime)) {
        let changed = {
            let mut rt = self.0.runtime.lock().unwrap();
            let before = rt.clone();
            f(&mut rt);
            *rt != before
        };
        if changed {
            st.notify(WorkerEvent::TelegramChanged);
        }
    }

    fn saved(&self) -> Saved {
        let mut s = self.0.saved.lock().unwrap();
        s.get_or_insert_with(|| {
            std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
        })
        .clone()
    }

    fn update_saved(&self, f: impl FnOnce(&mut Saved)) {
        let mut current = self.saved();
        f(&mut current);
        if let Ok(bytes) = serde_json::to_vec(&current) {
            let _ = std::fs::create_dir_all(chats::data_dir());
            if let Err(e) = std::fs::write(saved_path(), bytes) {
                tracing::warn!("telegram: no se pudo guardar el estado: {e}");
            }
        }
        *self.0.saved.lock().unwrap() = Some(current);
    }

    /// Estado para la app.
    pub fn status(&self, st: &AppState) -> TelegramStatus {
        let cfg = config(st);
        let rt = self.runtime();
        TelegramStatus {
            settings: cfg.settings.clone(),
            has_token: cfg.token().is_some(),
            bot_username: cfg.bot_username.clone(),
            paired: cfg.chat_id.is_some(),
            paired_name: cfg.paired_name.clone(),
            connected: rt.connected,
            error: rt.error,
            pairing: rt.pairing.filter(|p| p.expires_at > chats::now()),
            messages: conversations::load(Channel::Telegram).map(|c| c.messages.len()).unwrap_or(0),
            last_activity_at: st.activity.last_at(),
        }
    }

    /// Código nuevo para vincular una cuenta.
    pub fn start_pairing(&self, st: &AppState) -> Result<TelegramPairing> {
        let cfg = config(st);
        let username = cfg.bot_username.clone().ok_or_else(|| anyhow!("primero guardá el token del bot"))?;
        let code = random_code(8)?;
        let pairing = TelegramPairing {
            link: format!("https://t.me/{username}?start={code}"),
            code,
            expires_at: chats::now() + PAIRING_TTL,
        };
        self.0.pairing_failures.store(0, Ordering::Release);
        self.set_runtime(st, |rt| rt.pairing = Some(pairing.clone()));
        Ok(pairing)
    }

    pub fn cancel_pairing(&self, st: &AppState) {
        self.set_runtime(st, |rt| rt.pairing = None);
    }
}

/// Borra la conversación de Telegram. Falla si hay una respuesta en curso.
pub fn clear_chat(st: &AppState) -> Result<()> {
    let _lease = st
        .conversations
        .try_acquire(Channel::Telegram)
        .map_err(|_| anyhow!("estoy respondiendo un mensaje: esperá o cancelalo"))?;
    let conv = conversations::load(Channel::Telegram).unwrap_or_default();
    conversations::save(
        Channel::Telegram,
        &ceci_protocol::Conversation { updated_at: chats::now(), messages: Vec::new(), ..conv },
    )
}

fn config(st: &AppState) -> TelegramConfig {
    st.config.read().unwrap().telegram.clone()
}

/// El bot y el chat vinculado, si Telegram está listo para mandar mensajes.
fn linked(st: &AppState) -> Result<(Bot, i64)> {
    let cfg = config(st);
    if !cfg.settings.enabled {
        bail!("Telegram está desactivado");
    }
    let token = cfg.token().ok_or_else(|| anyhow!("falta el token del bot de Telegram"))?;
    let chat = cfg.chat_id.ok_or_else(|| anyhow!("no hay ninguna cuenta de Telegram vinculada"))?;
    Ok((Bot::new(st.http.clone(), token), chat))
}

fn random_code(len: usize) -> Result<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = vec![0u8; len];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect())
}

fn agent_name(st: &AppState) -> String {
    let name = st.config.read().unwrap().ai.agent.name.trim().to_string();
    if name.is_empty() { DEFAULT_AGENT_NAME.into() } else { name }
}

// ---------------------------------------------------------------- conexión

/// Arranca el bot (si está configurado) y el aviso de inactividad.
pub fn spawn(st: AppState) {
    tokio::spawn(supervise(st.clone()));
    tokio::spawn(idle_watch(st));
}

/// Espera `d` o un cambio de config. Devuelve `true` si cambió la config.
async fn wait_or_change(st: &AppState, d: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(d) => false,
        () = st.telegram.0.changed.notified() => true,
    }
}

async fn supervise(st: AppState) {
    let tg = st.telegram.clone();
    loop {
        let cfg = config(&st);
        let token = cfg.token().filter(|_| cfg.settings.enabled).map(str::to_string);
        let Some(token) = token else {
            tg.set_runtime(&st, |rt| {
                rt.connected = false;
                rt.error = None;
            });
            tg.0.changed.notified().await;
            continue;
        };
        let bot = Bot::new(st.http.clone(), token);
        match bot.get_me().await {
            Ok(me) => {
                if let Some(username) = me.username.filter(|u| cfg.bot_username.as_deref() != Some(u.as_str())) {
                    let _ = crate::state::modify_config(&st, |c| {
                        c.telegram.bot_username = Some(username);
                        Ok(())
                    });
                }
            }
            Err(e) => {
                let fatal = matches!(e, TgError::Unauthorized);
                tracing::warn!("telegram: {e}");
                tg.set_runtime(&st, |rt| {
                    rt.connected = false;
                    rt.error = Some(e.to_string());
                });
                if fatal {
                    tg.0.changed.notified().await;
                } else {
                    wait_or_change(&st, Duration::from_secs(30)).await;
                }
                continue;
            }
        }
        if let Err(e) = bot.set_commands(COMMANDS).await {
            tracing::warn!("telegram: no se pudieron registrar los comandos: {e}");
        }
        tracing::info!("telegram: conectado");
        let mut backoff = Duration::from_secs(5);
        loop {
            let offset = tg.saved().offset;
            let polled = tokio::select! {
                r = bot.get_updates(offset, POLL_TIMEOUT) => r,
                () = tg.0.changed.notified() => break,
            };
            match polled {
                Ok(updates) => {
                    backoff = Duration::from_secs(5);
                    tg.set_runtime(&st, |rt| {
                        rt.connected = true;
                        rt.error = None;
                    });
                    for u in updates {
                        tg.update_saved(|s| s.offset = s.offset.max(u.update_id + 1));
                        handle_update(&st, &bot, u).await;
                    }
                }
                Err(e) => {
                    tracing::warn!("telegram: {e}");
                    let wait = match e {
                        TgError::Unauthorized => None,
                        TgError::RateLimited(secs) => Some(Duration::from_secs(secs.max(1))),
                        TgError::Conflict => Some(Duration::from_secs(30)),
                        _ => {
                            let w = backoff;
                            backoff = (backoff * 2).min(Duration::from_secs(60));
                            Some(w)
                        }
                    };
                    tg.set_runtime(&st, |rt| {
                        rt.connected = false;
                        rt.error = Some(e.to_string());
                    });
                    match wait {
                        None => {
                            tg.0.changed.notified().await;
                            break;
                        }
                        Some(w) => {
                            if wait_or_change(&st, w).await {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn handle_update(st: &AppState, bot: &Bot, update: Update) {
    if let Some(msg) = update.message {
        handle_message(st, bot, msg).await;
    } else if let Some(cb) = update.callback_query {
        handle_callback(st, bot, cb).await;
    }
}

/// Manda un mensaje, reintentando si todavía no hay red.
async fn send(bot: &Bot, chat: i64, markdown: &str, buttons: Option<&[Vec<Button>]>) -> Result<Vec<i64>> {
    let start = tokio::time::Instant::now();
    let mut wait = Duration::from_secs(3);
    loop {
        match bot.send_markdown(chat, markdown, buttons).await {
            Ok(ids) => return Ok(ids),
            Err(TgError::RateLimited(secs)) if start.elapsed() < SEND_RETRY_FOR => {
                tokio::time::sleep(Duration::from_secs(secs.max(1))).await;
            }
            Err(TgError::Network(_)) if start.elapsed() < SEND_RETRY_FOR => {
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(30));
            }
            Err(e) => return Err(anyhow!("no se pudo mandar el mensaje por Telegram: {e}")),
        }
    }
}

async fn reply(bot: &Bot, chat: i64, markdown: &str) {
    if let Err(e) = send(bot, chat, markdown, None).await {
        tracing::warn!("telegram: {e:#}");
    }
}

/// `/comando@bot argumentos` → (`comando`, argumentos).
fn parse_command(text: &str) -> Option<(String, &str)> {
    let rest = text.strip_prefix('/')?;
    let (head, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let name = head.split('@').next().unwrap_or(head).to_lowercase();
    (!name.is_empty()).then_some((name, args.trim()))
}

async fn handle_message(st: &AppState, bot: &Bot, msg: Message) {
    if msg.chat.kind != "private" {
        return;
    }
    let chat = msg.chat.id;
    let cfg = config(st);
    let text = msg.text.clone().or(msg.caption.clone()).unwrap_or_default();
    let text = text.trim();
    let command = parse_command(text);
    if let Some(("start", code)) = command.as_ref().map(|(n, a)| (n.as_str(), *a)) {
        return start(st, bot, &msg, code).await;
    }
    // Sólo la cuenta vinculada.
    if cfg.chat_id != Some(chat) {
        return;
    }
    st.activity.touch();
    match command.as_ref().map(|(n, _)| n.as_str()) {
        Some("nuevo" | "new" | "reset") => match clear_chat(st) {
            Ok(()) => reply(bot, chat, "Listo, empezamos de cero. 🧹").await,
            Err(e) => {
                reply(bot, chat, &format!("No pude: {e:#}. Mandá /cancelar si querés cortar lo que estoy haciendo."))
                    .await
            }
        },
        Some("cancelar" | "cancel" | "stop") => {
            let text = if st.conversations.cancel(Channel::Telegram) {
                "Corto lo que estaba haciendo."
            } else {
                "No estaba haciendo nada."
            };
            reply(bot, chat, text).await;
        }
        Some("estado" | "status") => reply(bot, chat, &server_status(st)).await,
        Some("tareas" | "tasks") => reply(bot, chat, &tasks_status(st)).await,
        Some("ayuda" | "help") => reply(bot, chat, &help(st)).await,
        _ if text.is_empty() || (msg.has_media && msg.caption.is_none()) => {
            reply(bot, chat, "Por ahora sólo leo texto 🙂").await;
        }
        _ => {
            let st = st.clone();
            let bot = bot.clone();
            let text = text.to_string();
            tokio::spawn(async move {
                if st.conversations.is_busy(Channel::Telegram) {
                    reply(&bot, chat, "⏳ Termino lo anterior y sigo con esto.").await;
                }
                let Some(lease) = st.conversations.acquire(Channel::Telegram, WAIT_FOR_TURN).await else {
                    return reply(&bot, chat, "Sigo ocupado con otra cosa: probá de nuevo en un rato.").await;
                };
                let request = conversations::Request {
                    message: ChatMessage::new(ChatRole::User, text, chats::now()),
                    allow_tools: config(&st).settings.allow_tools,
                    temperature: None,
                    background: false,
                };
                if let Err(e) = run_turn(&st, lease, request).await {
                    tracing::warn!("telegram: {e:#}");
                }
            });
        }
    }
}

/// `/start [código]`: vincula la cuenta si el código es el de la app.
async fn start(st: &AppState, bot: &Bot, msg: &Message, code: &str) {
    let chat = msg.chat.id;
    let cfg = config(st);
    if cfg.chat_id == Some(chat) {
        return reply(bot, chat, "¡Ya estamos conectados! Escribime lo que necesites.").await;
    }
    if cfg.chat_id.is_some() {
        return; // el bot ya es de otra cuenta: no se responde
    }
    let tg = &st.telegram;
    let pending = tg.runtime().pairing.filter(|p| p.expires_at > chats::now());
    let valid = pending.as_ref().is_some_and(|p| !code.is_empty() && p.code.eq_ignore_ascii_case(code));
    if !valid {
        if pending.is_some() && !code.is_empty() {
            let failures = tg.0.pairing_failures.fetch_add(1, Ordering::AcqRel) + 1;
            if failures >= PAIRING_ATTEMPTS {
                tg.cancel_pairing(st);
            }
        }
        return reply(
            bot,
            chat,
            "Hola 👋 Este es un bot privado de ceci. Para usarlo, generá un código de vinculación en la app \
             (Ajustes → Telegram) y abrí el link desde este teléfono.",
        )
        .await;
    }
    let name = msg.from.as_ref().map(api::User::display_name).unwrap_or_else(|| "vos".into());
    let saved = crate::state::modify_config(st, |c| {
        c.telegram.chat_id = Some(chat);
        c.telegram.paired_name = Some(name.clone());
        Ok(())
    });
    if let Err(e) = saved {
        tracing::warn!("telegram: no se pudo guardar la vinculación: {}", e.1);
        return reply(bot, chat, "No pude guardar la vinculación en el servidor. Probá de nuevo desde la app.").await;
    }
    tg.cancel_pairing(st);
    st.notify(WorkerEvent::TelegramChanged);
    st.activity.touch();
    let first = msg.from.as_ref().map(|u| u.first_name.clone()).unwrap_or_default();
    reply(
        bot,
        chat,
        &format!(
            "¡Listo{}! Quedamos vinculados. Soy {}, el agente de tu servidor: escribime lo que necesites, igual \
             que en la app (esta conversación es aparte).\n\n{}",
            if first.is_empty() { String::new() } else { format!(", {first}") },
            agent_name(st),
            COMMANDS.iter().map(|(c, d)| format!("/{c} — {d}")).collect::<Vec<_>>().join("\n")
        ),
    )
    .await;
}

fn help(st: &AppState) -> String {
    format!(
        "Soy {}, el agente de tu servidor. Pedime lo que quieras: revisar algo, hacer cambios chicos, buscar en \
         internet, programar rutinas… Lo delicado lo revisa el juez, igual que en la app.\n\n{}",
        agent_name(st),
        COMMANDS.iter().map(|(c, d)| format!("/{c} — {d}")).collect::<Vec<_>>().join("\n")
    )
}

/// `/estado`: un vistazo rápido sin pasar por el modelo.
fn server_status(st: &AppState) -> String {
    let mut lines = vec!["*Estado del servidor*".to_string()];
    if let Some(up) = crate::routines::uptime() {
        lines.push(format!("⏱ Prendido hace {}", human_duration(up)));
    }
    if let Ok(load) = std::fs::read_to_string("/proc/loadavg") {
        let l: Vec<&str> = load.split_whitespace().take(3).collect();
        lines.push(format!("📈 Carga: {} (de {} núcleos)", l.join(" "), crate::sandbox::cpus()));
    }
    if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
        let get = |k: &str| {
            mem.lines()
                .find_map(|l| l.strip_prefix(k))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        };
        if let (Some(total), Some(avail)) = (get("MemTotal:"), get("MemAvailable:")) {
            lines.push(format!(
                "🧠 Memoria: {:.1} de {:.1} GB",
                (total - avail) as f64 / 1_048_576.0,
                total as f64 / 1_048_576.0
            ));
        }
    }
    if let Ok(fs) = nix::sys::statvfs::statvfs("/") {
        let total = fs.blocks() as f64 * fs.fragment_size() as f64;
        let free = fs.blocks_available() as f64 * fs.fragment_size() as f64;
        if total > 0.0 {
            lines.push(format!("💾 Disco: {:.0}% usado, {:.0} GB libres", (1.0 - free / total) * 100.0, free / 1e9));
        }
    }
    let idle = st.activity.idle();
    lines.push(if st.activity.is_busy() {
        "⚙️ Ahora mismo estoy trabajando en algo".into()
    } else {
        format!("💤 Sin actividad hace {}", human_duration(idle))
    });
    let next =
        st.routines.list().into_iter().filter(|r| r.enabled).filter_map(|r| r.next_run.map(|n| (n, r.name))).min();
    if let Some((at, name)) = next {
        let when = chrono::DateTime::from_timestamp(at as i64, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string())
            .unwrap_or_default();
        lines.push(format!("⏰ Próxima rutina: «{name}» ({when})"));
    }
    lines.join("\n")
}

/// `/tareas`: las últimas tareas en segundo plano.
fn tasks_status(st: &AppState) -> String {
    use ceci_protocol::{TaskKind, TaskState};
    let list = st.tasks.list();
    if list.is_empty() {
        return "No hay tareas en segundo plano.".into();
    }
    let now = chats::now();
    let mut lines = vec!["*Tareas en segundo plano*".to_string()];
    for t in list.iter().take(8) {
        let icon = match t.state {
            TaskState::Running => "⏳",
            TaskState::Done => "✅",
            TaskState::Failed => "❌",
            TaskState::Cancelled => "✋",
            TaskState::TimedOut => "⌛",
            TaskState::Interrupted => "⚠️",
        };
        let kind = if t.kind == TaskKind::Pi { "pi" } else { "proceso" };
        let when = match t.finished_at {
            Some(f) => format!("hace {}", human_duration(Duration::from_secs(now.saturating_sub(f)))),
            None => format!("desde hace {}", human_duration(Duration::from_secs(now.saturating_sub(t.created_at)))),
        };
        lines.push(format!("{icon} {} ({kind}, {when}) `{}`", t.title, t.id));
    }
    lines.join("\n")
}

fn human_duration(d: Duration) -> String {
    let mins = d.as_secs() / 60;
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) if h < 48 => format!("{h} h"),
        (h, m) if h < 48 => format!("{h} h {m} min"),
        (h, _) => format!("{} días", h / 24),
    }
}

// ---------------------------------------------------------------- respuestas del agente

/// Mensaje de progreso mientras el agente usa herramientas.
struct Progress {
    message: Option<i64>,
    lines: Vec<(String, String)>,
    last_edit: Option<tokio::time::Instant>,
    dirty: bool,
}

fn code(s: &str, max: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let clipped: String = one_line.chars().take(max).collect();
    let clipped = if one_line.chars().count() > max { format!("{clipped}…") } else { clipped };
    format!("`{}`", clipped.replace('`', "'"))
}

/// Una línea de progreso por herramienta.
fn progress_line(call: &ToolCallRecord) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    let arg = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    match call.name.as_str() {
        "run_command" => {
            let cmd = code(call.command.as_deref().unwrap_or_default(), 70);
            match (&call.decision, &call.result) {
                (_, Some(r)) if r.exit_code == Some(0) => format!("✅ {cmd}"),
                (_, Some(r)) => format!("⚠️ {cmd} (código {})", r.exit_code.map_or("—".into(), |c| c.to_string())),
                (Some(d), None) if d.by == DecisionBy::Pending => format!("⏳ {cmd}"),
                (Some(d), None) if !d.approved => format!("⛔ {cmd} — {}", d.reason),
                _ => format!("▶️ {cmd}"),
            }
        }
        "web_search" => format!("🔎 {}", arg("query")),
        "read_page" => format!("📄 {}", arg("url")),
        "remember" => "🧠 Guardo un recuerdo".into(),
        "recall" => format!("🧠 Busco en la memoria: {}", arg("query")),
        "forget" => "🧠 Olvido un recuerdo".into(),
        "create_routine" => format!("⏰ Creo la rutina «{}»", arg("name")),
        "update_routine" | "delete_routine" | "list_routines" => "⏰ Rutinas".into(),
        "delegate_task" => match &call.decision {
            Some(d) if !d.approved && d.by != DecisionBy::Pending => {
                format!("⛔ Delegar «{}» — {}", arg("title"), d.reason)
            }
            _ => format!("🤖 Le delego a pi: «{}»", arg("title")),
        },
        "start_process" => match &call.decision {
            Some(d) if !d.approved && d.by != DecisionBy::Pending => {
                format!("⛔ {} — {}", code(&arg("command"), 60), d.reason)
            }
            _ => format!("⚙️ En segundo plano: {}", code(&arg("command"), 60)),
        },
        "list_tasks" | "task_status" => "📋 Reviso las tareas".into(),
        "cancel_task" => "✋ Corto una tarea".into(),
        "read_skill" => format!("📘 Leo la skill «{}»", arg("name")),
        "save_skill" => format!("📘 Guardo la skill «{}»", arg("name")),
        "delete_skill" => format!("📘 Borro la skill «{}»", arg("name")),
        other => format!("🔧 {other}"),
    }
}

impl Progress {
    fn update(&mut self, call: &ToolCallRecord) {
        let line = progress_line(call);
        match self.lines.iter_mut().find(|(id, _)| *id == call.id) {
            Some(l) => l.1 = line,
            None => self.lines.push((call.id.clone(), line)),
        }
        self.dirty = true;
    }

    fn text(&self) -> String {
        let skip = self.lines.len().saturating_sub(STATUS_LINES);
        let mut out = String::new();
        if skip > 0 {
            out.push_str(&format!("… y {skip} pasos antes\n"));
        }
        out.push_str(&self.lines[skip..].iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n"));
        out
    }

    /// Muestra los cambios (como mucho cada 1,5 s, salvo `force`).
    async fn flush(&mut self, bot: &Bot, chat: i64, force: bool) {
        if !self.dirty || self.lines.is_empty() {
            return;
        }
        if !force && self.last_edit.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
            return;
        }
        let text = self.text();
        match self.message {
            Some(id) => {
                let _ = bot.edit_markdown(chat, id, &text).await;
            }
            None => {
                if let Ok(ids) = bot.send_markdown(chat, &text, None).await {
                    self.message = ids.first().copied();
                }
            }
        }
        self.last_edit = Some(tokio::time::Instant::now());
        self.dirty = false;
    }
}

/// Comprueba que se pueda hablar por Telegram (para las rutinas).
pub fn ensure_linked(st: &AppState) -> Result<()> {
    linked(st).map(|_| ())
}

/// Una respuesta del agente en la conversación de Telegram (un mensaje del
/// usuario o una rutina): corre el agente con [`conversations::respond`] y
/// manda por Telegram el progreso y la respuesta.
pub async fn run_turn(st: &AppState, lease: conversations::Lease, request: conversations::Request) -> Result<()> {
    let (bot, chat) = linked(st)?;
    let (tx, mut rx) = mpsc::channel::<ChatStreamEvent>(256);
    let job = {
        let st = st.clone();
        tokio::spawn(async move { conversations::respond(&st, lease, request, tx).await })
    };

    let _ = bot.typing(chat).await;
    let mut typing = tokio::time::interval(Duration::from_secs(4));
    let mut progress = Progress { message: None, lines: Vec::new(), last_edit: None, dirty: false };
    let mut done = None;
    let mut failed = None;
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                None => break,
                Some(ChatStreamEvent::ToolCall { call }) => {
                    progress.update(&call);
                    progress.flush(&bot, chat, false).await;
                }
                Some(ChatStreamEvent::Done { message }) => done = Some(message),
                Some(ChatStreamEvent::Error { error }) => failed = Some(error),
                Some(_) => {}
            },
            _ = typing.tick() => {
                let _ = bot.typing(chat).await;
                progress.flush(&bot, chat, false).await;
            }
        }
    }
    let _ = job.await;
    progress.flush(&bot, chat, true).await;

    let Some(message) = done else {
        if let Some(e) = failed {
            reply(&bot, chat, &format!("⚠️ No pude responder: {e}")).await;
            bail!("{e}");
        }
        reply(&bot, chat, "Cortado. ✋").await;
        bail!("la respuesta se cortó");
    };
    if !message.content.trim().is_empty() {
        send(&bot, chat, &message.content, None).await?;
    }
    if let Some(e) = &message.error {
        reply(&bot, chat, &format!("⚠️ No pude terminar: {e}")).await;
        bail!("{e}");
    }
    if message.content.trim().is_empty() {
        reply(&bot, chat, "(no tengo nada para agregar)").await;
    }
    Ok(())
}

/// Mensaje de prueba desde la app.
pub async fn send_test(st: &AppState) -> Result<()> {
    let (bot, chat) = linked(st)?;
    send(&bot, chat, &format!("👋 ¡Hola! Soy {}. La conexión con ceci funciona.", agent_name(st)), None).await?;
    Ok(())
}

// ---------------------------------------------------------------- aviso de inactividad

/// ¿Es horario de silencio a esta hora?
fn quiet(hour: u32, from: u8, to: u8) -> bool {
    let (h, f, t) = (hour, u32::from(from), u32::from(to));
    match f.cmp(&t) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => h >= f && h < t,
        std::cmp::Ordering::Greater => h >= f || h < t,
    }
}

async fn idle_watch(st: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let cfg = config(&st);
        let s = &cfg.settings;
        if !s.enabled || !s.idle_nudge || cfg.token().is_none() || cfg.chat_id.is_none() || st.activity.is_busy() {
            continue;
        }
        let last = st.activity.last_at();
        let idle = st.activity.idle();
        let saved = st.telegram.saved();
        let now = chats::now();
        if idle < Duration::from_secs(u64::from(s.idle_minutes) * 60)
            || saved.nudged_for == last
            || now < saved.snooze_until
            || quiet(chrono::Local::now().hour(), s.quiet_from, s.quiet_to)
        {
            continue;
        }
        match nudge(&st, idle).await {
            Ok(()) => st.telegram.update_saved(|s| s.nudged_for = last),
            Err(e) => tracing::warn!("telegram: aviso de inactividad: {e:#}"),
        }
    }
}

const SNOOZE_HOUR: &str = "snooze:60";
const SNOOZE_DAY: &str = "snooze:day";

/// El agente pregunta si hay algo más para hacer.
async fn nudge(st: &AppState, idle: Duration) -> Result<()> {
    let (bot, chat) = linked(st)?;
    // Si está respondiendo algo, no está inactivo.
    let Ok(_lease) = st.conversations.try_acquire(Channel::Telegram) else { return Ok(()) };
    let name = agent_name(st);
    let fallback = format!(
        "Ey, ¿tenés alguna otra tarea para mí? Hace {} que estoy sin hacer nada por acá 🙂",
        human_duration(idle)
    );
    let text = match conversations::agent_model(st) {
        Ok((provider, model)) => {
            let messages = [
                serde_json::json!({ "role": "system", "content": format!(
                    "Sos {name}, el agente del servidor personal del usuario (una PC de su casa). Sos servicial, \
                     cálido, con iniciativa y conciso; hablás en español rioplatense.") }),
                serde_json::json!({ "role": "user", "content": format!(
                    "[Aviso automático de ceci, no lo escribió el usuario] El servidor lleva {} sin actividad: nadie \
                     lo usó y no está corriendo nada. Escribile al usuario por Telegram UN mensaje corto (una o dos \
                     oraciones), casual, preguntándole si tiene alguna otra tarea para vos. Podés insinuar con \
                     suavidad que, si no hay nada más, quizás convenga apagarlo, pero sin decirlo como orden. A lo \
                     sumo un emoji. Respondé sólo con el mensaje.", human_duration(idle)) }),
            ];
            match tokio::time::timeout(Duration::from_secs(60), ai::complete(&st.http, &provider, &model, &messages))
                .await
            {
                Ok(Ok(t)) if t.chars().count() <= 400 => t.trim_matches('"').trim().to_string(),
                _ => fallback,
            }
        }
        Err(_) => fallback,
    };
    let buttons = vec![vec![
        Button { text: "😴 En 1 hora".into(), data: SNOOZE_HOUR.into() },
        Button { text: "🔕 Hasta mañana".into(), data: SNOOZE_DAY.into() },
    ]];
    send(&bot, chat, &text, Some(&buttons)).await?;
    // Queda en la conversación, así el agente tiene contexto si le contestan.
    let mut conv = conversations::load(Channel::Telegram)?;
    conv.messages.push(ChatMessage::new(ChatRole::Assistant, text, chats::now()));
    conv.updated_at = chats::now();
    conversations::save(Channel::Telegram, &conv)?;
    tracing::info!("telegram: aviso de inactividad ({} sin actividad)", human_duration(idle));
    Ok(())
}

async fn handle_callback(st: &AppState, bot: &Bot, cb: CallbackQuery) {
    let cfg = config(st);
    let chat = cb.message.as_ref().map(|m| m.chat.id);
    if cfg.chat_id.is_none() || cfg.chat_id != chat {
        let _ = bot.answer_callback(&cb.id, None).await;
        return;
    }
    let now = chrono::Local::now();
    let until = match cb.data.as_deref() {
        Some(SNOOZE_HOUR) => {
            Some(((now + chrono::Duration::hours(1)).timestamp() as u64, "Dale, te pregunto en una hora."))
        }
        Some(SNOOZE_DAY) => {
            let hour = if cfg.settings.quiet_from == cfg.settings.quiet_to { 9 } else { cfg.settings.quiet_to };
            let tomorrow = (now + chrono::Duration::days(1)).date_naive().and_hms_opt(u32::from(hour), 0, 0);
            let at = tomorrow
                .and_then(|t| t.and_local_timezone(chrono::Local).single())
                .map_or(now.timestamp() + 12 * 3600, |t| t.timestamp());
            Some((at as u64, "Listo, hasta mañana no te pregunto."))
        }
        _ => None,
    };
    match until {
        Some((at, text)) => {
            // Pospuesto: vuelve a avisar al terminar, si sigue sin actividad.
            st.telegram.update_saved(|s| {
                s.snooze_until = at;
                s.nudged_for = 0;
            });
            let _ = bot.answer_callback(&cb.id, Some(text)).await;
            if let Some(m) = &cb.message {
                let _ = bot.clear_buttons(m.chat.id, m.message_id).await;
            }
        }
        None => {
            let _ = bot.answer_callback(&cb.id, None).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_can_cross_midnight() {
        assert!(quiet(23, 23, 8));
        assert!(quiet(3, 23, 8));
        assert!(!quiet(8, 23, 8));
        assert!(!quiet(15, 23, 8));
        assert!(quiet(14, 13, 15));
        assert!(!quiet(15, 13, 15));
        assert!(!quiet(3, 0, 0), "iguales = sin silencio");
    }

    #[test]
    fn commands_are_parsed_with_bot_suffix() {
        assert_eq!(parse_command("/start ABC123"), Some(("start".into(), "ABC123")));
        assert_eq!(parse_command("/Estado@ceci_bot"), Some(("estado".into(), "")));
        assert_eq!(parse_command("hola /nuevo"), None);
        assert_eq!(parse_command("/"), None);
    }

    #[test]
    fn pairing_codes_are_random_and_unambiguous() {
        let a = random_code(8).unwrap();
        let b = random_code(8).unwrap();
        assert_eq!(a.len(), 8);
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
        assert!(!a.contains(['0', 'O', '1', 'I']));
    }

    #[test]
    fn progress_lines_describe_each_tool() {
        let mut call = ToolCallRecord {
            id: "1".into(),
            name: "run_command".into(),
            arguments: "{}".into(),
            command: Some("df -h /".into()),
            cwd: None,
            decision: None,
            result: Some(ceci_protocol::CommandResult {
                exit_code: Some(0),
                output: String::new(),
                truncated: false,
                timed_out: false,
                cancelled: false,
                duration_ms: 1,
            }),
            output: None,
        };
        assert_eq!(progress_line(&call), "✅ `df -h /`");
        call.name = "web_search".into();
        call.arguments = r#"{"query":"debian 13"}"#.into();
        assert_eq!(progress_line(&call), "🔎 debian 13");
        assert_eq!(human_duration(Duration::from_secs(3 * 3600 + 5 * 60)), "3 h 5 min");
        assert_eq!(human_duration(Duration::from_secs(60 * 60)), "1 h");
    }
}
