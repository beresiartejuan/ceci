//! Cliente mínimo de la Bot API de Telegram.
//!
//! El worker no es accesible desde internet, así que los mensajes llegan por
//! long polling (`getUpdates`). El token va en cada URL
//! (`https://api.telegram.org/bot<token>/<método>`): nunca se formatea la URL
//! y los errores de reqwest pasan por `without_url()`, así el token no termina
//! en errores ni en logs.

#![allow(dead_code)]

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::format;

const API: &str = "https://api.telegram.org";
/// Límite de Telegram para el texto de un mensaje (en unidades UTF-16).
const MAX_TEXT: usize = 4096;
/// Margen para el HTML de cada pedazo.
const MAX_HTML: usize = 4000;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Si Telegram pide esperar hasta esto, se espera y se reintenta una vez al mandar.
const MAX_RETRY_WAIT: u64 = 30;

/// Bot de Telegram (barato de clonar).
#[derive(Clone)]
pub struct Bot {
    http: reqwest::Client,
    token: String,
}

impl fmt::Debug for Bot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bot").field("token", &"<oculto>").finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct User {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    pub last_name: Option<String>,
    pub username: Option<String>,
}

impl User {
    /// "Juan Pérez (@juan)".
    pub fn display_name(&self) -> String {
        let mut name = self.first_name.trim().to_string();
        if let Some(last) = self.last_name.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(last);
        }
        match self.username.as_deref().filter(|u| !u.is_empty()) {
            Some(u) if name.is_empty() => format!("@{u}"),
            Some(u) => format!("{name} (@{u})"),
            None if name.is_empty() => format!("usuario {}", self.id),
            None => name,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
    pub callback_query: Option<CallbackQuery>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(from = "RawMessage")]
pub struct Message {
    pub message_id: i64,
    pub chat: Chat,
    pub from: Option<User>,
    pub date: i64,
    pub text: Option<String>,
    /// Tiene foto, audio, documento, sticker, etc. (con o sin epígrafe) pero no texto.
    pub has_media: bool,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Chat {
    pub id: i64,
    /// "private", "group", "supergroup" o "channel".
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CallbackQuery {
    pub id: String,
    pub from: User,
    pub message: Option<Message>,
    pub data: Option<String>,
}

/// Botón de un teclado en línea. `data` vuelve en el `CallbackQuery`
/// (Telegram la limita a 64 bytes).
#[derive(Debug, Clone)]
pub struct Button {
    pub text: String,
    pub data: String,
}

#[derive(Deserialize)]
struct RawMessage {
    message_id: i64,
    chat: Chat,
    from: Option<User>,
    #[serde(default)]
    date: i64,
    text: Option<String>,
    caption: Option<String>,
    photo: Option<Value>,
    voice: Option<Value>,
    audio: Option<Value>,
    video: Option<Value>,
    document: Option<Value>,
    sticker: Option<Value>,
    video_note: Option<Value>,
    animation: Option<Value>,
    location: Option<Value>,
    contact: Option<Value>,
}

impl From<RawMessage> for Message {
    fn from(m: RawMessage) -> Self {
        let media = [
            &m.photo,
            &m.voice,
            &m.audio,
            &m.video,
            &m.document,
            &m.sticker,
            &m.video_note,
            &m.animation,
            &m.location,
            &m.contact,
        ]
        .iter()
        .any(|v| v.is_some());
        Message {
            message_id: m.message_id,
            chat: m.chat,
            from: m.from,
            date: m.date,
            has_media: media && m.text.is_none(),
            text: m.text,
            caption: m.caption,
        }
    }
}

#[derive(Debug)]
pub enum TgError {
    /// 401: el token es inválido o fue revocado.
    Unauthorized,
    /// 409: otro `getUpdates` (u otro programa con webhook) usa el mismo bot.
    Conflict,
    /// 429: hay que esperar estos segundos.
    RateLimited(u64),
    Network(String),
    Api(String),
}

impl fmt::Display for TgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TgError::Unauthorized => write!(f, "el token del bot no es válido (o fue revocado en @BotFather)"),
            TgError::Conflict => write!(
                f,
                "otro programa está recibiendo los mensajes de este bot (otra copia de ceci o un webhook configurado)"
            ),
            TgError::RateLimited(secs) => write!(f, "Telegram pidió esperar {secs} s antes de seguir mandando"),
            TgError::Network(e) => write!(f, "no se pudo hablar con Telegram: {e}"),
            TgError::Api(e) => write!(f, "Telegram rechazó el pedido: {e}"),
        }
    }
}

impl std::error::Error for TgError {}

impl TgError {
    fn api_contains(&self, needle: &str) -> bool {
        matches!(self, TgError::Api(d) if d.to_ascii_lowercase().contains(needle))
    }
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    result: Option<Value>,
    description: Option<String>,
    error_code: Option<u16>,
    parameters: Option<ResponseParameters>,
}

#[derive(Deserialize)]
struct ResponseParameters {
    retry_after: Option<u64>,
}

#[derive(Deserialize)]
struct SentMessage {
    message_id: i64,
}

/// Interpreta la respuesta `{ok, result, description, error_code, parameters}`.
fn parse_envelope<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, TgError> {
    let env: Envelope = match serde_json::from_slice(body) {
        Ok(env) => env,
        Err(_) => {
            return Err(match status {
                401 | 404 => TgError::Unauthorized,
                409 => TgError::Conflict,
                429 => TgError::RateLimited(5),
                _ => TgError::Api(format!("respuesta inesperada (HTTP {status})")),
            });
        }
    };
    if env.ok {
        let result = env.result.unwrap_or(Value::Null);
        return serde_json::from_value(result).map_err(|e| TgError::Api(format!("respuesta no reconocida: {e}")));
    }
    let code = env.error_code.unwrap_or(status);
    let description = env.description.unwrap_or_else(|| format!("error {code}"));
    Err(match code {
        // Con un token mal formado Telegram contesta 404 "Not Found": los métodos son fijos.
        401 => TgError::Unauthorized,
        404 if description.eq_ignore_ascii_case("not found") => TgError::Unauthorized,
        409 => TgError::Conflict,
        429 => TgError::RateLimited(env.parameters.and_then(|p| p.retry_after).unwrap_or(5)),
        _ => TgError::Api(description),
    })
}

fn keyboard(buttons: &[Vec<Button>]) -> Value {
    let rows: Vec<Vec<Value>> = buttons
        .iter()
        .map(|row| row.iter().map(|b| json!({ "text": b.text, "callback_data": b.data })).collect())
        .collect();
    json!({ "inline_keyboard": rows })
}

/// Corta texto plano en pedazos de a lo sumo `max` unidades UTF-16, preferentemente en saltos de línea.
fn split_plain(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut len = 0;
    for line in text.split_inclusive('\n') {
        let l = line.encode_utf16().count();
        if len + l <= max {
            current.push_str(line);
            len += l;
            continue;
        }
        if !current.is_empty() {
            out.push(std::mem::take(&mut current));
            len = 0;
        }
        for ch in line.chars() {
            let cl = ch.len_utf16();
            if len + cl > max {
                out.push(std::mem::take(&mut current));
                len = 0;
            }
            current.push(ch);
            len += cl;
        }
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out.into_iter().map(|s| s.trim_end().to_string()).filter(|s| !s.trim().is_empty()).collect()
}

impl Bot {
    pub fn new(http: reqwest::Client, token: impl Into<String>) -> Self {
        Self { http, token: token.into() }
    }

    /// Llama a un método. La URL (con el token) no aparece nunca en los errores.
    async fn call<T: DeserializeOwned>(&self, method: &str, body: Value, timeout: Duration) -> Result<T, TgError> {
        let url = format!("{API}/bot{}/{method}", self.token);
        let resp = self.http.post(url).json(&body).timeout(timeout).send().await.map_err(|e| self.net_error(e))?;
        let status = resp.status().as_u16();
        let bytes = resp.bytes().await.map_err(|e| self.net_error(e))?;
        parse_envelope(status, &bytes)
    }

    fn net_error(&self, e: reqwest::Error) -> TgError {
        let msg = if e.is_timeout() {
            "se agotó el tiempo de espera".to_string()
        } else if e.is_connect() {
            "no se pudo conectar con api.telegram.org".to_string()
        } else {
            let e = e.without_url();
            let mut msg = e.to_string();
            let mut source = std::error::Error::source(&e);
            while let Some(s) = source {
                msg.push_str(&format!(": {s}"));
                source = s.source();
            }
            msg
        };
        TgError::Network(self.redact(&msg))
    }

    /// Por las dudas: el token nunca sale en un mensaje.
    fn redact(&self, s: &str) -> String {
        if self.token.is_empty() { s.to_string() } else { s.replace(&self.token, "<token>") }
    }

    pub async fn get_me(&self) -> Result<User, TgError> {
        self.call("getMe", json!({}), CALL_TIMEOUT).await
    }

    /// Long polling; `allowed_updates` = message y callback_query.
    /// Una actualización que no se entiende vuelve vacía (sólo con su id) para
    /// que el offset avance igual.
    pub async fn get_updates(&self, offset: i64, timeout_secs: u32) -> Result<Vec<Update>, TgError> {
        let body = json!({
            "offset": offset,
            "timeout": timeout_secs,
            "allowed_updates": ["message", "callback_query"],
        });
        let raw: Vec<Value> = self.call("getUpdates", body, Duration::from_secs(u64::from(timeout_secs) + 15)).await?;
        Ok(raw.into_iter().filter_map(parse_update).collect())
    }

    /// Manda Markdown convertido a HTML de Telegram, partido en varios mensajes
    /// si hace falta. Si Telegram no acepta el HTML, ese pedazo va como texto
    /// plano. `buttons` va en el último mensaje. Devuelve los ids.
    pub async fn send_markdown(
        &self,
        chat_id: i64,
        markdown: &str,
        buttons: Option<&[Vec<Button>]>,
    ) -> Result<Vec<i64>, TgError> {
        let chunks: Vec<String> = format::split_markdown(markdown, MAX_HTML)
            .into_iter()
            .filter(|c| !format::to_html(c).trim().is_empty())
            .collect();
        let mut ids = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            let markup = if i + 1 == chunks.len() { buttons.map(keyboard) } else { None };
            let html = format::to_html(chunk);
            let mut body = json!({
                "chat_id": chat_id,
                "text": html,
                "parse_mode": "HTML",
                "link_preview_options": { "is_disabled": true },
            });
            if let Some(m) = &markup {
                body["reply_markup"] = m.clone();
            }
            match self.send_message(body).await {
                Ok(id) => ids.push(id),
                Err(e) if e.api_contains("can't parse entities") || e.api_contains("message is too long") => {
                    tracing::warn!("Telegram no aceptó el HTML ({e}); se manda como texto plano");
                    let plain = format::to_plain(chunk);
                    let pieces = split_plain(&plain, MAX_TEXT);
                    for (j, piece) in pieces.iter().enumerate() {
                        let mut body = json!({
                            "chat_id": chat_id,
                            "text": piece,
                            "link_preview_options": { "is_disabled": true },
                        });
                        if j + 1 == pieces.len()
                            && let Some(m) = &markup
                        {
                            body["reply_markup"] = m.clone();
                        }
                        ids.push(self.send_message(body).await?);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(ids)
    }

    /// Manda texto tal cual (si es muy largo, sólo el principio).
    pub async fn send_plain(&self, chat_id: i64, text: &str) -> Result<i64, TgError> {
        let text = split_plain(text, MAX_TEXT).into_iter().next().unwrap_or_else(|| "…".to_string());
        self.send_message(json!({
            "chat_id": chat_id,
            "text": text,
            "link_preview_options": { "is_disabled": true },
        }))
        .await
    }

    /// `sendMessage`, esperando y reintentando una vez si Telegram pide calma.
    async fn send_message(&self, body: Value) -> Result<i64, TgError> {
        let sent: Result<SentMessage, TgError> = match self.call("sendMessage", body.clone(), CALL_TIMEOUT).await {
            Err(TgError::RateLimited(secs)) if secs <= MAX_RETRY_WAIT => {
                tokio::time::sleep(Duration::from_secs(secs)).await;
                self.call("sendMessage", body, CALL_TIMEOUT).await
            }
            other => other,
        };
        sent.map(|m| m.message_id)
    }

    /// Edita un mensaje con Markdown (si no entra en uno, se recorta).
    /// "message is not modified" no es error.
    pub async fn edit_markdown(&self, chat_id: i64, message_id: i64, markdown: &str) -> Result<(), TgError> {
        let chunks = format::split_markdown(markdown, MAX_HTML - 10);
        let Some(first) = chunks.first() else { return Ok(()) };
        let first = if chunks.len() > 1 { format!("{first}\n\n…") } else { first.clone() };
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": format::to_html(&first),
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true },
        });
        let result = match self.call::<Value>("editMessageText", body, CALL_TIMEOUT).await {
            Err(e) if e.api_contains("can't parse entities") => {
                let plain = split_plain(&format::to_plain(&first), MAX_TEXT).into_iter().next().unwrap_or_default();
                let body = json!({
                    "chat_id": chat_id,
                    "message_id": message_id,
                    "text": plain,
                    "link_preview_options": { "is_disabled": true },
                });
                self.call::<Value>("editMessageText", body, CALL_TIMEOUT).await
            }
            other => other,
        };
        ignore_not_modified(result)
    }

    pub async fn delete_message(&self, chat_id: i64, message_id: i64) -> Result<(), TgError> {
        self.call::<Value>("deleteMessage", json!({ "chat_id": chat_id, "message_id": message_id }), CALL_TIMEOUT)
            .await
            .map(drop)
    }

    /// Muestra "escribiendo…" (dura unos 5 s o hasta el próximo mensaje).
    pub async fn typing(&self, chat_id: i64) -> Result<(), TgError> {
        self.call::<Value>("sendChatAction", json!({ "chat_id": chat_id, "action": "typing" }), CALL_TIMEOUT)
            .await
            .map(drop)
    }

    pub async fn answer_callback(&self, callback_id: &str, text: Option<&str>) -> Result<(), TgError> {
        let mut body = json!({ "callback_query_id": callback_id });
        if let Some(text) = text {
            body["text"] = json!(text.chars().take(200).collect::<String>());
        }
        self.call::<Value>("answerCallbackQuery", body, CALL_TIMEOUT).await.map(drop)
    }

    /// Saca los botones de un mensaje.
    pub async fn clear_buttons(&self, chat_id: i64, message_id: i64) -> Result<(), TgError> {
        let body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "reply_markup": { "inline_keyboard": [] },
        });
        ignore_not_modified(self.call::<Value>("editMessageReplyMarkup", body, CALL_TIMEOUT).await)
    }

    /// Comandos que muestra el menú de Telegram: (comando sin "/", descripción).
    pub async fn set_commands(&self, commands: &[(&str, &str)]) -> Result<(), TgError> {
        let commands: Vec<Value> = commands.iter().map(|(c, d)| json!({ "command": c, "description": d })).collect();
        self.call::<Value>("setMyCommands", json!({ "commands": commands }), CALL_TIMEOUT).await.map(drop)
    }
}

fn ignore_not_modified(result: Result<Value, TgError>) -> Result<(), TgError> {
    match result {
        Ok(_) => Ok(()),
        Err(e) if e.api_contains("message is not modified") => Ok(()),
        Err(e) => Err(e),
    }
}

/// Una actualización; si no se entiende, sólo con su id (para que el offset avance).
fn parse_update(value: Value) -> Option<Update> {
    let update_id = value.get("update_id")?.as_i64()?;
    match serde_json::from_value::<Update>(value) {
        Ok(update) => Some(update),
        Err(e) => {
            tracing::warn!("actualización de Telegram {update_id} no reconocida: {e}");
            Some(Update { update_id, message: None, callback_query: None })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_ok() {
        let user: User = parse_envelope(
            200,
            br#"{"ok":true,"result":{"id":42,"is_bot":true,"first_name":"Ceci","username":"ceci_bot","can_join_groups":true,"nuevo":{}}}"#,
        )
        .unwrap();
        assert_eq!(user.id, 42);
        assert!(user.is_bot);
        assert_eq!(user.display_name(), "Ceci (@ceci_bot)");
        let ok: bool = parse_envelope(200, br#"{"ok":true,"result":true}"#).unwrap();
        assert!(ok);
        let sent: SentMessage =
            parse_envelope(200, br#"{"ok":true,"result":{"message_id":7,"chat":{"id":1,"type":"private"},"date":1}}"#)
                .unwrap();
        assert_eq!(sent.message_id, 7);
    }

    #[test]
    fn envelope_errors() {
        let e = parse_envelope::<Value>(401, br#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#);
        assert!(matches!(e, Err(TgError::Unauthorized)));
        let e = parse_envelope::<Value>(404, br#"{"ok":false,"error_code":404,"description":"Not Found"}"#);
        assert!(matches!(e, Err(TgError::Unauthorized)));
        let e = parse_envelope::<Value>(
            409,
            br#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request"}"#,
        );
        assert!(matches!(e, Err(TgError::Conflict)));
        let e = parse_envelope::<Value>(
            429,
            br#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 17","parameters":{"retry_after":17}}"#,
        );
        assert!(matches!(e, Err(TgError::RateLimited(17))));
        let e = parse_envelope::<Value>(
            400,
            br#"{"ok":false,"error_code":400,"description":"Bad Request: can't parse entities: Unsupported start tag \"x\""}"#,
        )
        .unwrap_err();
        assert!(e.api_contains("can't parse entities"));
        assert!(e.to_string().starts_with("Telegram rechazó el pedido: Bad Request"));
        let e = parse_envelope::<Value>(502, b"<html>Bad Gateway</html>").unwrap_err();
        assert_eq!(e.to_string(), "Telegram rechazó el pedido: respuesta inesperada (HTTP 502)");
        assert!(matches!(parse_envelope::<Value>(401, b""), Err(TgError::Unauthorized)));
        // Resultado con forma inesperada.
        assert!(matches!(parse_envelope::<User>(200, br#"{"ok":true,"result":true}"#), Err(TgError::Api(_))));
    }

    #[test]
    fn token_never_shows() {
        let bot = Bot::new(reqwest::Client::new(), "123456:ABC-secreto");
        assert!(!format!("{bot:?}").contains("secreto"));
        assert_eq!(
            bot.redact("falló https://api.telegram.org/bot123456:ABC-secreto/getMe"),
            "falló https://api.telegram.org/bot<token>/getMe"
        );
    }

    #[tokio::test]
    async fn network_errors_hide_the_token() {
        // Puerto cerrado en loopback: falla enseguida sin salir a internet.
        let http = reqwest::Client::new();
        let bot = Bot::new(http.clone(), "999:token-secreto");
        let err = http
            .post(format!("http://127.0.0.1:9/bot{}/getMe", bot.token))
            .send()
            .await
            .map_err(|e| bot.net_error(e))
            .unwrap_err();
        let text = format!("{err} {err:?}");
        assert!(!text.contains("token-secreto"), "{text}");
        assert!(matches!(err, TgError::Network(_)));
    }

    #[test]
    fn updates() {
        let raw: Vec<Value> = serde_json::from_str(
            r#"[
            {"update_id": 10, "message": {"message_id": 1, "from": {"id": 5, "is_bot": false, "first_name": "Juan", "last_name": "Pérez", "username": "juan", "language_code": "es"},
              "chat": {"id": 5, "first_name": "Juan", "type": "private"}, "date": 1700000000, "text": "hola ñandú 🎉",
              "entities": [{"offset": 0, "length": 4, "type": "bold"}]}},
            {"update_id": 11, "message": {"message_id": 2, "from": {"id": 5, "is_bot": false, "first_name": "Juan"},
              "chat": {"id": 5, "type": "private"}, "date": 1700000001, "photo": [{"file_id": "a", "width": 90, "height": 90}],
              "caption": "mirá esto"}},
            {"update_id": 12, "message": {"message_id": 3, "chat": {"id": -100, "type": "supergroup", "title": "G"}, "date": 1,
              "voice": {"file_id": "v", "duration": 3}}},
            {"update_id": 13, "callback_query": {"id": "cb1", "from": {"id": 5, "is_bot": false, "first_name": "Juan"},
              "chat_instance": "x", "data": "approve:42",
              "message": {"message_id": 9, "chat": {"id": 5, "type": "private"}, "date": 0}}},
            {"update_id": 14, "edited_message": {"message_id": 1}},
            {"update_id": 15, "message": {"message_id": "raro"}},
            {"sin_id": true}
        ]"#,
        )
        .unwrap();
        let updates: Vec<Update> = raw.into_iter().filter_map(parse_update).collect();
        assert_eq!(updates.iter().map(|u| u.update_id).collect::<Vec<_>>(), vec![10, 11, 12, 13, 14, 15]);

        let m = updates[0].message.as_ref().unwrap();
        assert_eq!(m.text.as_deref(), Some("hola ñandú 🎉"));
        assert_eq!(m.chat.kind, "private");
        assert!(!m.has_media);
        assert_eq!(m.from.as_ref().unwrap().display_name(), "Juan Pérez (@juan)");

        let m = updates[1].message.as_ref().unwrap();
        assert!(m.has_media);
        assert_eq!(m.text, None);
        assert_eq!(m.caption.as_deref(), Some("mirá esto"));

        let m = updates[2].message.as_ref().unwrap();
        assert!(m.has_media);
        assert!(m.from.is_none());
        assert_eq!(m.chat.id, -100);

        let cb = updates[3].callback_query.as_ref().unwrap();
        assert_eq!(cb.id, "cb1");
        assert_eq!(cb.data.as_deref(), Some("approve:42"));
        assert_eq!(cb.message.as_ref().unwrap().message_id, 9);

        assert!(updates[4].message.is_none() && updates[4].callback_query.is_none());
        assert!(updates[5].message.is_none());
    }

    #[test]
    fn display_names() {
        let u = |first: &str, last: Option<&str>, user: Option<&str>| User {
            id: 1,
            is_bot: false,
            first_name: first.into(),
            last_name: last.map(Into::into),
            username: user.map(Into::into),
        };
        assert_eq!(u("Juan", None, None).display_name(), "Juan");
        assert_eq!(u("Juan", Some("Pérez"), None).display_name(), "Juan Pérez");
        assert_eq!(u("", None, Some("juan")).display_name(), "@juan");
        assert_eq!(u(" ", None, None).display_name(), "usuario 1");
    }

    #[test]
    fn keyboard_json() {
        let rows = vec![vec![
            Button { text: "Aprobar".into(), data: "ok:1".into() },
            Button { text: "Rechazar".into(), data: "no:1".into() },
        ]];
        assert_eq!(
            keyboard(&rows),
            json!({"inline_keyboard": [[{"text": "Aprobar", "callback_data": "ok:1"}, {"text": "Rechazar", "callback_data": "no:1"}]]})
        );
    }

    #[test]
    fn plain_splitting() {
        assert_eq!(split_plain("hola\nmundo", 4096), vec!["hola\nmundo"]);
        let text = format!("{}\n{}", "a".repeat(3000), "b".repeat(3000));
        let parts = split_plain(&text, 4096);
        assert_eq!(parts, vec!["a".repeat(3000), "b".repeat(3000)]);
        let parts = split_plain(&"😀".repeat(3000), 4096);
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|p| p.encode_utf16().count() <= 4096));
        assert!(split_plain("  \n ", 4096).is_empty());
    }

    #[test]
    fn markdown_chunks_fit_telegram() {
        let md = format!("# Informe\n\n{}\n\n```\n{}\n```", "texto largo ".repeat(800), "código <x>\n".repeat(500));
        for chunk in format::split_markdown(&md, MAX_HTML) {
            assert!(format::to_html(&chunk).encode_utf16().count() <= MAX_TEXT);
        }
    }
}
