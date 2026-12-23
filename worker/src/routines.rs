//! Rutinas: tareas que el agente principal hace solo, por horario (cron),
//! una vez en un momento dado o cuando pasa un evento de ceci.
//!
//! Se guardan en `$CECI_DATA_DIR/routines.json`. Un planificador duerme
//! hasta la próxima ejecución (o un minuto, o hasta que cambie algo) y
//! dispara las que vencieron. Al dispararse, la tarea entra al chat principal
//! como un mensaje marcado con [`RoutineRef`] y el agente responde como
//! siempre, en segundo plano: los comandos pasan por la lista de vigilancia y
//! el juez, sin preguntarle a nadie. Si el chat está ocupado, la rutina espera.

use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use ceci_protocol::{
    AppEvent, Channel, ChatMessage, ChatRole, Routine, RoutineInput, RoutineOrigin, RoutinePreview, RoutineRef,
    RoutineRun, RoutineTrigger, WorkerEvent,
};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use croner::Cron;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};

use crate::state::AppState;
use crate::{chats, conversations};

/// Cuánto espera una rutina a que se libere el chat.
const WAIT_FOR_CHAT: Duration = Duration::from_secs(30 * 60);
/// Tope para las rutinas de apagado: después se apaga igual.
pub const POWER_OFF_BUDGET: Duration = Duration::from_secs(3 * 60);
/// Espera tras arrancar antes de correr las rutinas de `workerStarted`
/// (que haya red y DNS).
const STARTUP_DELAY: Duration = Duration::from_secs(20);
const MAX_ROUTINES: usize = 100;
/// El worker arrancó "al prender la máquina" si la máquina lleva menos que esto encendida.
const BOOT_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Espera tras el booteo antes de las rutinas de `systemBoot` (red, DNS, Tailscale).
const BOOT_DELAY: Duration = Duration::from_secs(45);

fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Tiempo que lleva prendida la máquina.
pub fn uptime() -> Option<Duration> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    let secs: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_secs_f64(secs))
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileData {
    #[serde(default)]
    routines: Vec<Routine>,
    /// Último día (hora local) en que se abrió la app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_app_open_day: Option<NaiveDate>,
    /// Último booteo de la máquina ya atendido (`/proc/sys/kernel/random/boot_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_boot_id: Option<String>,
}

/// Las rutinas guardadas (barato de clonar).
#[derive(Clone)]
pub struct Routines(Arc<Inner>);

struct Inner {
    data: Mutex<FileData>,
    changed: Notify,
    events: broadcast::Sender<WorkerEvent>,
    path: PathBuf,
}

impl Routines {
    /// Carga `routines.json`. Si no existe, empieza vacío; si está dañado, es un error
    /// (para no pisarlo).
    pub fn load(events: broadcast::Sender<WorkerEvent>) -> Result<Self> {
        let path = chats::data_dir().join("routines.json");
        let data = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).with_context(|| format!("{} está dañado", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileData::default(),
            Err(e) => return Err(e).context("no se pudieron leer las rutinas"),
        };
        let mut data: FileData = data;
        // Una ejecución que quedó a medias (el worker se cortó) ya no corre.
        for r in &mut data.routines {
            if let Some(run) = r.last_run.as_mut().filter(|run| run.finished_at.is_none()) {
                run.finished_at = Some(run.started_at);
                run.error = Some("el worker se reinició mientras corría".into());
            }
        }
        Ok(Self::with(data, events, path))
    }

    fn with(data: FileData, events: broadcast::Sender<WorkerEvent>, path: PathBuf) -> Self {
        Self(Arc::new(Inner { data: Mutex::new(data), changed: Notify::new(), events, path }))
    }

    /// Todas, con la próxima ejecución calculada.
    pub fn list(&self) -> Vec<Routine> {
        let now = Local::now();
        self.0.data.lock().unwrap().routines.iter().cloned().map(|r| with_next_run(r, now)).collect()
    }

    pub fn get(&self, id: &str) -> Option<Routine> {
        self.list().into_iter().find(|r| r.id == id)
    }

    /// Aplica un cambio, lo guarda y avisa. Si falla, queda todo como estaba.
    fn modify<T>(&self, f: impl FnOnce(&mut FileData) -> Result<T>) -> Result<T> {
        let mut data = self.0.data.lock().unwrap();
        let mut copy = FileData {
            routines: data.routines.clone(),
            last_app_open_day: data.last_app_open_day,
            last_boot_id: data.last_boot_id.clone(),
        };
        let out = f(&mut copy)?;
        save(&self.0.path, &copy)?;
        *data = copy;
        drop(data);
        let _ = self.0.events.send(WorkerEvent::RoutinesChanged);
        self.0.changed.notify_one();
        Ok(out)
    }

    pub fn create(&self, input: RoutineInput, origin: RoutineOrigin) -> Result<Routine> {
        let input = validate(input)?;
        let routine = Routine {
            id: chats::new_id(),
            name: input.name,
            task: input.task,
            trigger: input.trigger,
            enabled: input.enabled,
            channel: input.channel,
            created_by: origin,
            created_at: chats::now(),
            next_run: None,
            last_run: None,
        };
        self.modify(|d| {
            if d.routines.len() >= MAX_ROUTINES {
                bail!("ya hay {MAX_ROUTINES} rutinas: borrá alguna antes de crear otra");
            }
            d.routines.push(routine.clone());
            Ok(())
        })?;
        Ok(with_next_run(routine, Local::now()))
    }

    /// Reemplaza nombre, tarea, disparador y estado. `None` si no existe.
    pub fn update(&self, id: &str, input: RoutineInput) -> Result<Option<Routine>> {
        let input = validate(input)?;
        let updated = self.modify(|d| {
            let Some(r) = d.routines.iter_mut().find(|r| r.id == id) else { return Ok(None) };
            r.name = input.name;
            r.task = input.task;
            r.trigger = input.trigger;
            r.enabled = input.enabled;
            r.channel = input.channel;
            Ok(Some(r.clone()))
        })?;
        Ok(updated.map(|r| with_next_run(r, Local::now())))
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<Option<Routine>> {
        self.modify(|d| {
            Ok(d.routines.iter_mut().find(|r| r.id == id).map(|r| {
                r.enabled = enabled;
                r.clone()
            }))
        })
    }

    pub fn delete(&self, id: &str) -> Result<Option<Routine>> {
        self.modify(|d| Ok(d.routines.iter().position(|r| r.id == id).map(|i| d.routines.remove(i))))
    }

    /// Guarda el estado de la última ejecución.
    fn record(&self, id: &str, run: RoutineRun) {
        let res = self.modify(|d| {
            if let Some(r) = d.routines.iter_mut().find(|r| r.id == id) {
                r.last_run = Some(run);
            }
            Ok(())
        });
        if let Err(e) = res {
            tracing::warn!("rutinas: no se pudo guardar la ejecución: {e:#}");
        }
    }

    /// Rutinas activas de un evento.
    pub fn for_event(&self, event: AppEvent) -> Vec<Routine> {
        let want = RoutineTrigger::Event { event };
        self.0.data.lock().unwrap().routines.iter().filter(|r| r.enabled && r.trigger == want).cloned().collect()
    }

    /// Anota que se abrió la app; `true` si es la primera vez en el día.
    /// Si este booteo de la máquina es nuevo (y lo anota). La primera vez que
    /// se ve un booteo cuenta como nuevo sólo si la máquina se prendió hace poco.
    fn mark_boot(&self, boot_id: &str, recent: bool) -> bool {
        if self.0.data.lock().unwrap().last_boot_id.as_deref() == Some(boot_id) {
            return false;
        }
        let res = self.modify(|d| {
            d.last_boot_id = Some(boot_id.to_string());
            Ok(())
        });
        if let Err(e) = res {
            tracing::warn!("rutinas: {e:#}");
        }
        recent
    }

    pub fn mark_app_opened(&self) -> bool {
        let today = Local::now().date_naive();
        if self.0.data.lock().unwrap().last_app_open_day == Some(today) {
            return false;
        }
        if let Err(e) = self.modify(|d| {
            d.last_app_open_day = Some(today);
            Ok(())
        }) {
            tracing::warn!("rutinas: {e:#}");
        }
        true
    }

    /// Las que tocan en `(after, until]`.
    fn due(&self, after: DateTime<Local>, until: DateTime<Local>) -> Vec<Routine> {
        let data = self.0.data.lock().unwrap();
        data.routines
            .iter()
            .filter(|r| r.enabled && next_after(&r.trigger, after).is_some_and(|t| t <= until))
            .cloned()
            .collect()
    }

    /// Próximo momento en que toca alguna, después de `after`.
    fn next_due(&self, after: DateTime<Local>) -> Option<DateTime<Local>> {
        let data = self.0.data.lock().unwrap();
        data.routines.iter().filter(|r| r.enabled).filter_map(|r| next_after(&r.trigger, after)).min()
    }

    /// Las de "una vez" que vencieron mientras el worker estaba apagado.
    fn missed_once(&self, now: DateTime<Local>) -> Vec<Routine> {
        let data = self.0.data.lock().unwrap();
        data.routines
            .iter()
            .filter(|r| {
                r.enabled
                    && r.last_run.is_none()
                    && matches!(r.trigger, RoutineTrigger::Once { at } if (at as i64) <= now.timestamp())
            })
            .cloned()
            .collect()
    }
}

fn save(path: &Path, data: &FileData) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(data)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn with_next_run(mut r: Routine, now: DateTime<Local>) -> Routine {
    r.next_run = r.enabled.then(|| next_after(&r.trigger, now)).flatten().map(|t| t.timestamp() as u64);
    r
}

fn validate(mut input: RoutineInput) -> Result<RoutineInput> {
    input.name = input.name.trim().to_string();
    input.task = input.task.trim().to_string();
    if input.name.is_empty() {
        bail!("ponele un nombre a la rutina");
    }
    if input.name.chars().count() > 80 {
        bail!("el nombre es muy largo (máximo 80 caracteres)");
    }
    if input.task.is_empty() {
        bail!("escribí qué tiene que hacer la rutina");
    }
    if input.task.chars().count() > 4000 {
        bail!("la tarea es muy larga (máximo 4000 caracteres)");
    }
    match &mut input.trigger {
        RoutineTrigger::Schedule { cron } => {
            *cron = cron.split_whitespace().collect::<Vec<_>>().join(" ");
            parse_cron(cron)?;
        }
        RoutineTrigger::Once { at } if input.enabled && (*at as i64) <= Local::now().timestamp() => {
            bail!("esa fecha y hora ya pasó")
        }
        _ => {}
    }
    Ok(input)
}

// ---------------------------------------------------------------- horarios

/// Expresión cron de 5 campos (o un alias como `@daily`).
pub fn parse_cron(expr: &str) -> Result<Cron> {
    let expr = expr.trim();
    if !expr.starts_with('@') && expr.split_whitespace().count() != 5 {
        bail!("la expresión cron tiene que tener 5 campos: minuto hora día mes día-de-semana (ej.: 0 9 * * 1-5)");
    }
    Cron::from_str(expr).map_err(|e| anyhow!("expresión cron inválida: {e}"))
}

/// Próxima vez que toca, estrictamente después de `after`.
pub fn next_after(trigger: &RoutineTrigger, after: DateTime<Local>) -> Option<DateTime<Local>> {
    match trigger {
        RoutineTrigger::Schedule { cron } => parse_cron(cron).ok()?.find_next_occurrence(&after, false).ok(),
        RoutineTrigger::Once { at } => {
            let at = Local.timestamp_opt(*at as i64, 0).single()?;
            (at > after).then_some(at)
        }
        RoutineTrigger::Event { .. } => None,
    }
}

/// Fecha y hora local escrita por una persona o un modelo:
/// `2026-12-23 09:00`, `2026-12-23T09:00[:00]` o RFC 3339.
pub fn parse_local_datetime(s: &str) -> Result<u64> {
    let s = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp() as u64);
    }
    for fmt in ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            let local = Local
                .from_local_datetime(&naive)
                .earliest()
                .ok_or_else(|| anyhow!("esa hora no existe en la zona horaria del servidor"))?;
            return Ok(local.timestamp() as u64);
        }
    }
    bail!("fecha inválida: usá el formato AAAA-MM-DD HH:MM (hora local del servidor)")
}

const WEEKDAYS: [&str; 7] = ["domingo", "lunes", "martes", "miércoles", "jueves", "viernes", "sábado"];
const MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];

fn join_es(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} y {last}", rest.join(", ")),
    }
}

/// `1-5` → "de lunes a viernes"; `1,3` → "los lunes y miércoles".
fn describe_dow(dow: &str) -> Option<String> {
    let day = |s: &str| s.parse::<usize>().ok().filter(|d| *d <= 7).map(|d| WEEKDAYS[d % 7]);
    if let Some((a, b)) = dow.split_once('-') {
        return Some(format!("de {} a {}", day(a)?, day(b)?));
    }
    let days: Vec<&str> = dow.split(',').map(day).collect::<Option<_>>()?;
    if days.len() == 2 && days.contains(&"sábado") && days.contains(&"domingo") {
        return Some("los fines de semana".into());
    }
    // "los sábado" → "los sábados" (lunes a viernes ya terminan en s).
    let plural: Vec<String> =
        days.iter().map(|d| if d.ends_with('s') { d.to_string() } else { format!("{d}s") }).collect();
    Some(format!("los {}", join_es(&plural)))
}

/// Descripción en español de los patrones comunes; si no, el cron tal cual.
pub fn describe_cron(expr: &str) -> String {
    let fallback = || format!("según el cron «{expr}»");
    let f: Vec<&str> = expr.split_whitespace().collect();
    let [m, h, dom, mon, dow] = f.as_slice() else { return fallback() };
    let num = |s: &str| s.parse::<u32>().ok();
    let step = |s: &str| s.strip_prefix("*/").and_then(|n| n.parse::<u32>().ok());
    let at = || Some(format!("a las {:02}:{:02}", num(h)?, num(m)?));
    let out = match (*m, *h, *dom, *mon, *dow) {
        ("*", "*", "*", "*", "*") => Some("cada minuto".to_string()),
        (_, "*", "*", "*", "*") if step(m).is_some() => Some(format!("cada {} minutos", step(m).unwrap())),
        (_, "*", "*", "*", "*") if num(m) == Some(0) => Some("cada hora en punto".into()),
        (_, "*", "*", "*", "*") if num(m).is_some() => Some(format!("cada hora, al minuto {}", num(m).unwrap())),
        (_, _, "*", "*", "*") if step(h).is_some() && num(m).is_some() => {
            let n = step(h).unwrap();
            let mm = num(m).unwrap();
            Some(if mm == 0 { format!("cada {n} horas") } else { format!("cada {n} horas, al minuto {mm}") })
        }
        (_, _, "*", "*", "*") => at().map(|a| format!("todos los días {a}")),
        (_, _, "*", "*", _) => describe_dow(dow).and_then(|d| Some(format!("{d} {}", at()?))),
        (_, _, _, "*", "*") => num(dom).and_then(|d| Some(format!("el día {d} de cada mes {}", at()?))),
        (_, _, _, _, "*") => {
            let month = num(mon).filter(|x| (1..=12).contains(x)).map(|x| MONTHS[x as usize - 1]);
            month.zip(num(dom)).and_then(|(mo, d)| Some(format!("cada {d} de {mo} {}", at()?)))
        }
        _ => None,
    };
    out.unwrap_or_else(fallback)
}

/// Qué dispara la rutina, legible.
pub fn describe(trigger: &RoutineTrigger) -> String {
    match trigger {
        RoutineTrigger::Schedule { cron } => describe_cron(cron),
        RoutineTrigger::Once { at } => match Local.timestamp_opt(*at as i64, 0).single() {
            Some(t) => format!("una vez, el {}", t.format("%d/%m/%Y a las %H:%M")),
            None => "una vez".into(),
        },
        RoutineTrigger::Event { event } => event.label().to_string(),
    }
}

/// Descripción y próximas ejecuciones; error si el disparador no sirve.
pub fn preview(trigger: &RoutineTrigger) -> Result<RoutinePreview> {
    let now = Local::now();
    let mut next = Vec::new();
    match trigger {
        RoutineTrigger::Schedule { cron } => {
            let c = parse_cron(cron)?;
            let mut t = now;
            for _ in 0..3 {
                let Ok(n) = c.find_next_occurrence(&t, false) else { break };
                next.push(n.timestamp() as u64);
                t = n;
            }
        }
        RoutineTrigger::Once { at } => {
            if (*at as i64) <= now.timestamp() {
                bail!("esa fecha y hora ya pasó");
            }
            next.push(*at);
        }
        RoutineTrigger::Event { .. } => {}
    }
    Ok(RoutinePreview { description: describe(trigger), next })
}

// ---------------------------------------------------------------- ejecución

/// Arranca el planificador y las rutinas de `workerStarted`.
pub fn spawn_scheduler(st: AppState) {
    tokio::spawn(async move {
        let started = Local::now();
        for r in st.routines.missed_once(started) {
            let cause = format!("{} (el servidor estaba apagado a esa hora)", describe(&r.trigger));
            fire(st.clone(), r, cause);
        }
        {
            let st = st.clone();
            tokio::spawn(async move {
                tokio::time::sleep(STARTUP_DELAY).await;
                fire_event(&st, AppEvent::WorkerStarted);
            });
        }
        if let Some(boot_id) = boot_id() {
            let recent = uptime().is_some_and(|u| u < BOOT_WINDOW);
            if st.routines.mark_boot(&boot_id, recent) {
                let st = st.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(BOOT_DELAY).await;
                    fire_event(&st, AppEvent::SystemBoot);
                });
            }
        }
        let mut last = started;
        loop {
            let wait = st
                .routines
                .next_due(last)
                .map(|t| (t - Local::now()).to_std().unwrap_or(Duration::ZERO))
                .unwrap_or(Duration::from_secs(60))
                .min(Duration::from_secs(60));
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = st.routines.0.changed.notified() => {}
            }
            let now = Local::now();
            for r in st.routines.due(last, now) {
                let cause = describe(&r.trigger);
                fire(st.clone(), r, cause);
            }
            last = now;
        }
    });
}

/// Dispara las rutinas de un evento en segundo plano. Devuelve cuántas.
pub fn fire_event(st: &AppState, event: AppEvent) -> usize {
    let routines = st.routines.for_event(event);
    let n = routines.len();
    for r in routines {
        fire(st.clone(), r, event.label().to_string());
    }
    n
}

/// Corre una rutina en segundo plano.
pub fn fire(st: AppState, routine: Routine, cause: String) {
    tokio::spawn(async move { run(&st, routine, cause).await });
}

/// Corre una rutina y espera a que termine. Devuelve el error, si hubo.
pub async fn run(st: &AppState, routine: Routine, cause: String) -> Option<String> {
    tracing::info!("rutina «{}»: {cause}", routine.name);
    let started_at = chats::now();
    // Las de una vez se desactivan al dispararse, para no repetirse.
    if matches!(routine.trigger, RoutineTrigger::Once { .. }) {
        let _ = st.routines.set_enabled(&routine.id, false);
    }
    st.routines.record(&routine.id, RoutineRun { started_at, finished_at: None, ok: false, error: None });
    let outcome = run_in_channel(st, &routine, cause).await;
    let error = outcome.err().map(|e| format!("{e:#}"));
    if let Some(e) = &error {
        tracing::warn!("rutina «{}»: {e}", routine.name);
    }
    st.routines.record(
        &routine.id,
        RoutineRun { started_at, finished_at: Some(chats::now()), ok: error.is_none(), error: error.clone() },
    );
    st.notify(WorkerEvent::RoutineFinished {
        id: routine.id.clone(),
        name: routine.name.clone(),
        ok: error.is_none(),
        error: error.clone(),
    });
    error
}

/// Corre la rutina en la conversación de su canal, como un pedido más,
/// esperando a que el canal se libere.
async fn run_in_channel(st: &AppState, routine: &Routine, cause: String) -> Result<()> {
    let channel = routine.channel;
    if channel == Channel::Telegram {
        crate::telegram::ensure_linked(st)?;
    }
    let lease = st
        .conversations
        .acquire(channel, WAIT_FOR_CHAT)
        .await
        .ok_or_else(|| anyhow!("{} estuvo ocupado demasiado tiempo", channel.label()))?;
    st.notify(WorkerEvent::RoutineStarted { id: routine.id.clone(), name: routine.name.clone() });
    let request = conversations::Request {
        message: ChatMessage {
            routine: Some(RoutineRef { id: routine.id.clone(), name: routine.name.clone(), cause }),
            ..ChatMessage::new(ChatRole::User, routine.task.clone(), chats::now())
        },
        allow_tools: true,
        temperature: None,
        background: true,
    };
    match channel {
        Channel::App => conversations::run_unattended(st, lease, request).await,
        Channel::Telegram => crate::telegram::run_turn(st, lease, request).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Routines {
        let dir = std::env::temp_dir().join(format!("ceci-routines-{}", chats::new_id()));
        Routines::with(FileData::default(), broadcast::channel(8).0, dir.join("routines.json"))
    }

    fn input(trigger: RoutineTrigger) -> RoutineInput {
        RoutineInput { name: "Prueba".into(), task: "Hacer algo".into(), trigger, enabled: true, channel: Channel::App }
    }

    #[test]
    fn describes_common_schedules_in_spanish() {
        assert_eq!(describe_cron("0 9 * * *"), "todos los días a las 09:00");
        assert_eq!(describe_cron("30 8 * * 1-5"), "de lunes a viernes a las 08:30");
        assert_eq!(describe_cron("0 10 * * 1"), "los lunes a las 10:00");
        assert_eq!(describe_cron("0 10 * * 6,0"), "los fines de semana a las 10:00");
        assert_eq!(describe_cron("0 10 * * 3,6"), "los miércoles y sábados a las 10:00");
        assert_eq!(describe_cron("*/15 * * * *"), "cada 15 minutos");
        assert_eq!(describe_cron("0 */6 * * *"), "cada 6 horas");
        assert_eq!(describe_cron("0 * * * *"), "cada hora en punto");
        assert_eq!(describe_cron("0 9 1 * *"), "el día 1 de cada mes a las 09:00");
        assert_eq!(describe_cron("0 9 25 12 *"), "cada 25 de diciembre a las 09:00");
        assert_eq!(describe_cron("0 9 L * *"), "según el cron «0 9 L * *»");
    }

    #[test]
    fn cron_must_have_five_fields() {
        assert!(parse_cron("0 9 * * *").is_ok());
        assert!(parse_cron("@daily").is_ok());
        assert!(parse_cron("0 0 9 * * *").is_err());
        assert!(parse_cron("a b c d e").is_err());
    }

    #[test]
    fn next_run_follows_the_trigger() {
        let now = Local::now();
        let hourly = RoutineTrigger::Schedule { cron: "0 * * * *".into() };
        let next = next_after(&hourly, now).unwrap();
        assert!(next > now && next - now <= chrono::Duration::hours(1));
        let soon = (now.timestamp() + 120) as u64;
        assert_eq!(next_after(&RoutineTrigger::Once { at: soon }, now).unwrap().timestamp() as u64, soon);
        assert!(next_after(&RoutineTrigger::Once { at: soon }, now + chrono::Duration::minutes(5)).is_none());
        assert!(next_after(&RoutineTrigger::Event { event: AppEvent::PowerOff }, now).is_none());
    }

    #[test]
    fn validates_and_stores_routines() {
        let s = store();
        assert!(s.create(input(RoutineTrigger::Schedule { cron: "nope".into() }), RoutineOrigin::User).is_err());
        assert!(s.create(input(RoutineTrigger::Once { at: 1 }), RoutineOrigin::User).is_err());
        let r =
            s.create(input(RoutineTrigger::Schedule { cron: " 0  9 * * * ".into() }), RoutineOrigin::Agent).unwrap();
        assert_eq!(r.trigger, RoutineTrigger::Schedule { cron: "0 9 * * *".into() });
        assert!(r.next_run.is_some());
        let ev = s.create(input(RoutineTrigger::Event { event: AppEvent::PowerOff }), RoutineOrigin::User).unwrap();
        assert_eq!(s.for_event(AppEvent::PowerOff).len(), 1);
        s.set_enabled(&ev.id, false).unwrap();
        assert!(s.for_event(AppEvent::PowerOff).is_empty());
        assert!(s.delete(&r.id).unwrap().is_some());
        assert_eq!(s.list().len(), 1);
    }

    #[test]
    fn due_only_returns_routines_inside_the_window() {
        let s = store();
        let now = Local::now();
        let at = (now.timestamp() + 30) as u64;
        s.create(input(RoutineTrigger::Once { at }), RoutineOrigin::User).unwrap();
        assert!(s.due(now, now + chrono::Duration::seconds(10)).is_empty());
        assert_eq!(s.due(now, now + chrono::Duration::seconds(40)).len(), 1);
        assert!(s.next_due(now).is_some());
    }

    #[test]
    fn first_app_open_of_the_day() {
        let s = store();
        assert!(s.mark_app_opened());
        assert!(!s.mark_app_opened());
    }

    #[test]
    fn parses_local_datetimes() {
        assert!(parse_local_datetime("2030-01-02 09:30").is_ok());
        assert!(parse_local_datetime("2030-01-02T09:30").is_ok());
        assert!(parse_local_datetime("2030-01-02T09:30:00-03:00").is_ok());
        assert!(parse_local_datetime("mañana").is_err());
    }
}
