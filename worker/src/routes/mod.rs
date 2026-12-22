//! Rutas HTTP de la API, agrupadas por área. Cada módulo expone su
//! `router()` y los handlers quedan privados.

mod ai;
mod chat;
mod files;
mod memory;
mod repos;
mod system;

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
        .with_state(state)
}
