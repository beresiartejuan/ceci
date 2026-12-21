//! Cliente genérico para APIs estilo OpenAI (`/chat/completions`, `/models`).
//!
//! Funciona con OpenAI, OpenRouter, Groq, Gemini (endpoint de compatibilidad),
//! Ollama, LM Studio, DeepSeek, Mistral, Together, etc.: todos aceptan el
//! mismo formato de request y devuelven el stream como SSE con `choices[].delta`.

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use ceci_protocol::{ChatMessage, ChatRole};
use serde_json::{Value, json};

use crate::config::ProviderConfig;

pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        // Entre fragmentos del stream; los modelos que "piensan" pueden tardar.
        .read_timeout(Duration::from_secs(300))
        .user_agent(concat!("ceci-worker/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("cliente HTTP")
}

fn endpoint(provider: &ProviderConfig, path: &str) -> String {
    format!("{}/{}", provider.base_url.trim_end_matches('/'), path)
}

fn request(http: &reqwest::Client, method: reqwest::Method, provider: &ProviderConfig, path: &str) -> reqwest::RequestBuilder {
    let mut req = http.request(method, endpoint(provider, path));
    if let Some(key) = provider.api_key() {
        req = req.bearer_auth(key);
    }
    for (k, v) in &provider.headers {
        req = req.header(k, v);
    }
    req
}

/// Extrae un mensaje legible de los distintos formatos de error.
fn error_message(status: reqwest::StatusCode, body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let msg = parsed.as_ref().and_then(|v| {
        v.pointer("/error/message")
            .or_else(|| v.get("error").filter(|e| e.is_string()))
            .or_else(|| v.get("message"))
            .or_else(|| v.pointer("/0/error/message")) // Gemini a veces devuelve un array
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    let msg = msg.unwrap_or_else(|| body.chars().take(300).collect::<String>().trim().to_string());
    format!("{status}: {msg}")
}

async fn check(res: reqwest::Response) -> Result<reqwest::Response> {
    if res.status().is_success() {
        return Ok(res);
    }
    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    bail!(error_message(status, &body))
}

fn describe(e: reqwest::Error, provider: &ProviderConfig) -> anyhow::Error {
    if e.is_connect() {
        anyhow!("no se pudo conectar con {} ({})", provider.name, provider.base_url)
    } else if e.is_timeout() {
        anyhow!("{} no respondió a tiempo", provider.name)
    } else {
        anyhow!("error hablando con {}: {e}", provider.name)
    }
}

pub async fn list_models(http: &reqwest::Client, provider: &ProviderConfig) -> Result<Vec<String>> {
    let res = request(http, reqwest::Method::GET, provider, "models")
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| describe(e, provider))?;
    let body: Value = check(res).await?.json().await?;
    let list = body.get("data").or_else(|| body.get("models")).and_then(Value::as_array);
    let mut ids: Vec<String> = list
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").or_else(|| m.get("name")).and_then(Value::as_str))
        .map(|id| id.strip_prefix("models/").unwrap_or(id).to_string())
        .collect();
    ids.sort_by_key(|a| a.to_lowercase());
    ids.dedup();
    Ok(ids)
}

/// Arma los mensajes para la API: system prompt + historial válido.
pub fn build_messages(system_prompt: Option<&str>, history: &[ChatMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(sp) = system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(json!({ "role": "system", "content": sp }));
    }
    for m in history {
        // Respuestas fallidas sin contenido no aportan y algunos proveedores
        // rechazan mensajes vacíos.
        if m.content.trim().is_empty() {
            continue;
        }
        let role = match m.role {
            ChatRole::System => "system",
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
        };
        out.push(json!({ "role": role, "content": m.content }));
    }
    out
}

/// Abre el stream de una respuesta. El body es SSE: leerlo con [`SseParser`].
pub async fn start_chat(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    messages: Vec<Value>,
    temperature: Option<f32>,
) -> Result<reqwest::Response> {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if let Some(t) = temperature {
        body["temperature"] = json!(t);
    }
    let res = request(http, reqwest::Method::POST, provider, "chat/completions")
        .json(&body)
        .send()
        .await
        .map_err(|e| describe(e, provider))?;
    check(res).await
}

#[derive(Debug, PartialEq)]
pub enum Piece {
    Content(String),
    Reasoning(String),
    Done,
}

/// Parser incremental del SSE de `/chat/completions`.
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<Piece>> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:") else { continue }; // comentarios, "event:", etc.
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                out.push(Piece::Done);
                continue;
            }
            let v: Value = serde_json::from_str(data).map_err(|e| anyhow!("fragmento inválido del proveedor: {e}"))?;
            if let Some(err) = v.get("error") {
                let msg = err.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| err.to_string());
                bail!(msg);
            }
            let Some(delta) = v.pointer("/choices/0/delta") else { continue };
            for key in ["reasoning", "reasoning_content"] {
                if let Some(r) = delta.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    out.push(Piece::Reasoning(r.to_string()));
                    break;
                }
            }
            if let Some(c) = delta.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                out.push(Piece::Content(c.to_string()));
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_split_chunks_reasoning_and_done() {
        let mut p = SseParser::default();
        let a = p.push(b": OPENROUTER PROCESSING\n\ndata: {\"choices\":[{\"delta\":{\"reasoning\":\"hmm\"}}]}\n\ndata: {\"choi").unwrap();
        assert_eq!(a, vec![Piece::Reasoning("hmm".into())]);
        let b = p.push(b"ces\":[{\"delta\":{\"content\":\"Hola\"}}]}\n\ndata: [DONE]\n\n").unwrap();
        assert_eq!(b, vec![Piece::Content("Hola".into()), Piece::Done]);
    }

    #[test]
    fn surfaces_errors_inside_the_stream() {
        let mut p = SseParser::default();
        let err = p.push(b"data: {\"error\":{\"message\":\"rate limited\"}}\n").unwrap_err();
        assert_eq!(err.to_string(), "rate limited");
    }

    #[test]
    fn readable_error_messages() {
        let s = reqwest::StatusCode::UNAUTHORIZED;
        assert_eq!(error_message(s, r#"{"error":{"message":"bad key"}}"#), "401 Unauthorized: bad key");
        assert_eq!(error_message(s, r#"[{"error":{"message":"gemini"}}]"#), "401 Unauthorized: gemini");
        assert_eq!(error_message(s, "plain"), "401 Unauthorized: plain");
    }

    #[test]
    fn history_skips_empty_messages_and_adds_system() {
        let msg = |role, content: &str| ChatMessage {
            role,
            content: content.into(),
            reasoning: None,
            created_at: 0,
            provider_id: None,
            model: None,
            incomplete: false,
            error: None,
        };
        let out = build_messages(Some("sé breve"), &[msg(ChatRole::User, "hola"), msg(ChatRole::Assistant, "")]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["role"], "system");
        assert_eq!(out[1]["content"], "hola");
    }
}
