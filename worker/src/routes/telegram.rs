//! Telegram: token del bot, vinculación de la cuenta y ajustes.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use ceci_protocol::{TelegramSettings, TelegramStatus, TelegramTokenInput, WorkerEvent};

use crate::state::{ApiResult, AppError, AppState, modify_config};
use crate::telegram::api::Bot;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/telegram", get(status))
        .route("/api/telegram/token", put(set_token).delete(remove_token))
        .route("/api/telegram/settings", put(set_settings))
        .route("/api/telegram/pairing", post(start_pairing).delete(unpair))
        .route("/api/telegram/test", post(test))
        .route("/api/telegram/chat", delete(clear_chat))
}

fn changed(st: &AppState) -> ApiResult<TelegramStatus> {
    st.telegram.reload();
    st.notify(WorkerEvent::TelegramChanged);
    Ok(Json(st.telegram.status(st)))
}

async fn status(State(st): State<AppState>) -> ApiResult<TelegramStatus> {
    Ok(Json(st.telegram.status(&st)))
}

/// Guarda el token después de comprobarlo con Telegram. Un bot nuevo
/// empieza sin cuenta vinculada.
async fn set_token(State(st): State<AppState>, Json(input): Json<TelegramTokenInput>) -> ApiResult<TelegramStatus> {
    let token = input.token.trim().to_string();
    let valid_shape = token
        .split_once(':')
        .is_some_and(|(id, secret)| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && secret.len() >= 20);
    if !valid_shape {
        return Err(AppError::bad("eso no parece un token de bot (tiene la forma 123456:ABC…)"));
    }
    let me = Bot::new(st.http.clone(), token.clone())
        .get_me()
        .await
        .map_err(|e| AppError::bad(format!("Telegram no aceptó el token: {e}")))?;
    let username = me.username.ok_or_else(|| AppError::bad("ese bot no tiene nombre de usuario"))?;
    modify_config(&st, |c| {
        let t = &mut c.telegram;
        if t.bot_token.as_deref() != Some(token.as_str()) {
            t.chat_id = None;
            t.paired_name = None;
        }
        t.bot_token = Some(token);
        t.bot_username = Some(username);
        // Al configurarlo por primera vez queda activado.
        if t.chat_id.is_none() {
            t.settings.enabled = true;
        }
        Ok(())
    })?;
    st.telegram.cancel_pairing(&st);
    changed(&st)
}

async fn remove_token(State(st): State<AppState>) -> ApiResult<TelegramStatus> {
    modify_config(&st, |c| {
        let settings = c.telegram.settings.clone();
        c.telegram = Default::default();
        c.telegram.settings = settings;
        Ok(())
    })?;
    st.telegram.cancel_pairing(&st);
    changed(&st)
}

async fn set_settings(State(st): State<AppState>, Json(s): Json<TelegramSettings>) -> ApiResult<TelegramStatus> {
    if !(10..=1440).contains(&s.idle_minutes) {
        return Err(AppError::bad("el aviso de inactividad tiene que ser de 10 minutos a 24 horas"));
    }
    if s.quiet_from > 23 || s.quiet_to > 23 {
        return Err(AppError::bad("las horas de silencio van de 0 a 23"));
    }
    modify_config(&st, |c| {
        c.telegram.settings = s;
        Ok(())
    })?;
    changed(&st)
}

async fn start_pairing(State(st): State<AppState>) -> ApiResult<TelegramStatus> {
    st.telegram.start_pairing(&st).map_err(|e| AppError::bad(format!("{e:#}")))?;
    st.notify(WorkerEvent::TelegramChanged);
    Ok(Json(st.telegram.status(&st)))
}

/// Desvincula la cuenta (y cancela un código pendiente).
async fn unpair(State(st): State<AppState>) -> ApiResult<TelegramStatus> {
    modify_config(&st, |c| {
        c.telegram.chat_id = None;
        c.telegram.paired_name = None;
        Ok(())
    })?;
    st.telegram.cancel_pairing(&st);
    changed(&st)
}

async fn test(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    crate::telegram::send_test(&st).await.map_err(|e| AppError::bad(format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_chat(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    crate::telegram::clear_chat(&st).map_err(|e| AppError(StatusCode::CONFLICT, format!("{e:#}")))?;
    st.notify(WorkerEvent::TelegramChanged);
    Ok(StatusCode::NO_CONTENT)
}
