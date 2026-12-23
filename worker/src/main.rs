//! ceci-worker: API HTTP + SSE que sólo escucha en la interfaz de Tailscale.
//!
//! - `routes`: handlers HTTP agrupados por área.
//! - `state`: estado compartido y errores de la API.
//! - `agent`, `turn`, `ai`, `context`, `memory`, `screen`, `decisions`, `exec`, `sandbox`: el agente de IA.
//! - `routines`: tareas del agente por horario o por evento.
//! - `security`: escaneos de seguridad (relevamiento + agente de seguridad).
//! - `telegram`: hablar con el agente desde Telegram; `activity`: aviso de inactividad.
//! - `repos`, `gh`, `jobs`, `files`, `power`, `cmd`: operaciones sobre la máquina.

mod activity;
mod agent;
mod ai;
mod chats;
mod cmd;
mod config;
mod context;
mod conversations;
mod decisions;
mod delegate;
mod exec;
mod files;
mod gh;
mod jobs;
mod memory;
mod power;
mod repos;
mod routes;
mod routines;
mod sandbox;
mod screen;
mod security;
mod skills;
mod state;
mod tasks;
mod telegram;
mod turn;
mod web;

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, anyhow};
use tokio::sync::broadcast;

use crate::jobs::Jobs;
use crate::state::AppState;

/// Por seguridad sólo escuchamos en la IP de Tailscale, salvo que se
/// indique otra cosa con `bind` en la config o `CECI_BIND`.
async fn bind_addr(cfg: &config::FileConfig) -> anyhow::Result<SocketAddr> {
    if let Some(addr) = cfg.bind_override() {
        return addr.parse().with_context(|| format!("bind inválido: {addr}"));
    }
    let port = cfg.port();
    let out = cmd::run_ok("tailscale", &["ip", "-4"], None).await.context("no se pudo obtener la IP de Tailscale")?;
    let ip = out.lines().next().ok_or_else(|| anyhow!("tailscale no devolvió ninguna IP"))?.trim();
    Ok(SocketAddr::new(ip.parse()?, port))
}

/// Espera Ctrl+C o SIGTERM (systemd) para cerrar ordenadamente.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
    tracing::info!("cerrando ceci-worker");
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let (events, _) = broadcast::channel(256);
    let cfg = config::load()?;
    let routines = routines::Routines::load(events.clone())?;
    let skills = skills::Skills::load(events.clone())?;
    let tasks = tasks::Tasks::load(events.clone())?;
    tracing::info!("config: {}", config::config_path().display());
    let state = AppState {
        config: Arc::new(RwLock::new(cfg.clone())),
        jobs: Jobs::new(events.clone()),
        routines,
        skills,
        tasks,
        events,
        http: ai::http_client(),
        conversations: Default::default(),
        memory: Default::default(),
        powering_off: Default::default(),
        security: security::Security::init(),
        activity: Default::default(),
        telegram: Default::default(),
    };
    routines::spawn_scheduler(state.clone());
    activity::spawn_watch(state.activity.clone());
    telegram::spawn(state.clone());
    tokio::spawn(delegate::stop_orphans());
    let app = routes::router(state);

    // Tailscale puede tardar en levantar al arrancar la máquina: reintentamos.
    let addr = loop {
        match bind_addr(&cfg).await {
            Ok(a) => break a,
            Err(e) => {
                tracing::warn!("{e:#}; reintento en 5s");
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        }
    };
    let listener =
        tokio::net::TcpListener::bind(addr).await.with_context(|| format!("no se pudo escuchar en {addr}"))?;
    tracing::info!("ceci-worker {} escuchando en http://{addr}", env!("CARGO_PKG_VERSION"));
    axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?;
    Ok(())
}
