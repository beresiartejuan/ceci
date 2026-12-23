//! Rutas HTTP de la API, agrupadas por área. Cada módulo expone su
//! `router()` y los handlers quedan privados.

mod ai;
mod chat;
mod files;
pub mod memory;
mod repos;
mod routines;
mod security;
mod skills;
mod system;
mod tasks;
mod telegram;

use axum::Router;

use crate::state::AppState;

/// Todas las rutas de la API.
pub fn router(state: AppState) -> Router {
    Router::new()
        .merge(system::router())
        .merge(repos::router())
        .merge(files::router())
        .merge(ai::router())
        .merge(chat::router())
        .merge(memory::router())
        .merge(routines::router())
        .merge(security::router())
        .merge(skills::router())
        .merge(telegram::router())
        .merge(tasks::router())
        .layer(axum::middleware::from_fn_with_state(state.clone(), crate::activity::track))
        .with_state(state)
}
