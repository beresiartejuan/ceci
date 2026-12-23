//! Actividad del servidor: cuándo fue la última vez que alguien o algo lo usó.
//!
//! Cuenta como actividad:
//! - cualquier pedido a la API (salvo el stream de eventos, que queda abierto
//!   mientras la app está abierta aunque nadie la use);
//! - mientras corre algo largo (una respuesta del agente, una rutina, un
//!   escaneo de seguridad): se marca "ocupado" con [`Activity::busy`];
//! - los mensajes de Telegram;
//! - sesiones SSH abiertas y uso de CPU sostenido (alguien compilando, por
//!   ejemplo), que revisa [`spawn_watch`].
//!
//! Lo usa el aviso de inactividad de Telegram.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;

use crate::chats;
use crate::state::AppState;

/// Uso de CPU promedio (de toda la máquina) que cuenta como "está haciendo algo".
const BUSY_CPU_PERCENT: f64 = 25.0;
/// Ventana del promedio de CPU.
const CPU_WINDOW: usize = 10;

#[derive(Clone)]
pub struct Activity(Arc<Inner>);

struct Inner {
    /// Segundos Unix.
    last: AtomicU64,
    busy: AtomicUsize,
}

impl Default for Activity {
    fn default() -> Self {
        Self(Arc::new(Inner { last: AtomicU64::new(chats::now()), busy: AtomicUsize::new(0) }))
    }
}

/// Mientras exista, el servidor cuenta como ocupado. Al soltarse, marca actividad.
pub struct Busy(Activity);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.0.busy.fetch_sub(1, Ordering::AcqRel);
        self.0.touch();
    }
}

impl Activity {
    pub fn touch(&self) {
        self.0.last.fetch_max(chats::now(), Ordering::AcqRel);
    }

    pub fn busy(&self) -> Busy {
        self.0.busy.fetch_add(1, Ordering::AcqRel);
        self.touch();
        Busy(self.clone())
    }

    pub fn is_busy(&self) -> bool {
        self.0.busy.load(Ordering::Acquire) > 0
    }

    /// Segundos Unix de la última actividad (ahora, si está ocupado).
    pub fn last_at(&self) -> u64 {
        if self.is_busy() { chats::now() } else { self.0.last.load(Ordering::Acquire) }
    }

    /// Cuánto hace que no pasa nada.
    pub fn idle(&self) -> Duration {
        Duration::from_secs(chats::now().saturating_sub(self.last_at()))
    }
}

/// Middleware: cada pedido a la API cuenta como actividad.
pub async fn track(State(st): State<AppState>, req: Request, next: Next) -> Response {
    if req.uri().path() != "/api/events" {
        st.activity.touch();
    }
    next.run(req).await
}

/// Revisa cada minuto sesiones SSH y CPU sostenida.
pub fn spawn_watch(activity: Activity) {
    tokio::spawn(async move {
        let mut prev = cpu_times();
        let mut window: Vec<f64> = Vec::new();
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let now = cpu_times();
            if let (Some(a), Some(b)) = (prev, now) {
                window.push(cpu_percent(a, b));
                if window.len() > CPU_WINDOW {
                    window.remove(0);
                }
            }
            prev = now;
            let avg = window.iter().sum::<f64>() / window.len().max(1) as f64;
            if avg >= BUSY_CPU_PERCENT || remote_sessions().await > 0 {
                activity.touch();
            }
        }
    });
}

/// `(ocupado, total)` en jiffies de toda la máquina.
fn cpu_times() -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    parse_cpu_line(stat.lines().next()?)
}

fn parse_cpu_line(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "cpu" {
        return None;
    }
    let v: Vec<u64> = parts.filter_map(|p| p.parse().ok()).collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal (guest ya está en user).
    let total: u64 = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

fn cpu_percent(a: (u64, u64), b: (u64, u64)) -> f64 {
    let busy = b.0.saturating_sub(a.0) as f64;
    let total = b.1.saturating_sub(a.1) as f64;
    if total <= 0.0 { 0.0 } else { busy * 100.0 / total }
}

/// Sesiones remotas abiertas (SSH): de clase `user` y sin puesto físico.
async fn remote_sessions() -> usize {
    let out = tokio::time::timeout(
        Duration::from_secs(10),
        crate::cmd::run("loginctl", &["list-sessions", "--json=short"], None),
    )
    .await;
    match out {
        Ok(Ok(o)) if o.success => count_remote(&o.stdout),
        _ => 0,
    }
}

fn count_remote(json: &str) -> usize {
    let Ok(sessions) = serde_json::from_str::<Vec<serde_json::Value>>(json) else { return 0 };
    sessions
        .iter()
        .filter(|s| s.get("class").and_then(|c| c.as_str()) == Some("user"))
        .filter(|s| s.get("seat").is_none_or(|seat| seat.is_null()))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_guard_keeps_the_server_active() {
        let a = Activity::default();
        a.0.last.store(1000, Ordering::Release);
        assert!(a.idle() > Duration::from_secs(3600));
        let guard = a.busy();
        assert_eq!(a.idle(), Duration::ZERO);
        drop(guard);
        assert!(!a.is_busy());
        assert!(a.idle() < Duration::from_secs(5), "al terminar cuenta como actividad");
    }

    #[test]
    fn cpu_usage_from_proc_stat() {
        let a = parse_cpu_line("cpu  100 0 100 700 100 0 0 0 0 0").unwrap();
        let b = parse_cpu_line("cpu  200 0 200 1300 100 0 0 0 0 0").unwrap();
        assert_eq!(a, (200, 1000));
        assert!((cpu_percent(a, b) - 25.0).abs() < 0.01);
        assert!(parse_cpu_line("cpu0 1 2 3 4").is_none());
    }

    #[test]
    fn only_remote_user_sessions_count() {
        let json = r#"[{"session":"1","class":"manager","seat":null},
            {"session":"31","class":"user","seat":"seat0","tty":"tty7"},
            {"session":"c52","class":"user","seat":null,"tty":null},
            {"session":"2","class":"greeter","seat":"seat0"}]"#;
        assert_eq!(count_remote(json), 1);
        assert_eq!(count_remote("no es json"), 0);
    }
}
