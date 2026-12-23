//! Cliente genérico para APIs estilo OpenAI (`/chat/completions`, `/models`).
//!
//! Funciona con OpenAI, OpenRouter, Groq, Gemini (endpoint de compatibilidad),
//! Ollama, LM Studio, DeepSeek, Mistral, Together, etc.: todos aceptan el
//! mismo formato de request y devuelven el stream como SSE con `choices[].delta`.

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use ceci_protocol::{ChatMessage, ChatRole, DecisionBy, ToolCallRecord};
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

fn request(
    http: &reqwest::Client,
    method: reqwest::Method,
    provider: &ProviderConfig,
    path: &str,
) -> reqwest::RequestBuilder {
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

/// Modelos del proveedor. `query` filtra (por ejemplo
/// `output_modalities=decisions` en OpenRouter lista sólo modelos de decisión).
pub async fn list_models(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    query: &[(&str, &str)],
) -> Result<Vec<String>> {
    let res = request(http, reqwest::Method::GET, provider, "models")
        .query(query)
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

/// Respuesta completa (sin streaming) para tareas internas como resumir.
pub async fn complete(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    messages: &[Value],
) -> Result<String> {
    let body = json!({ "model": model, "messages": messages, "stream": false, "temperature": 0.2 });
    let res = request(http, reqwest::Method::POST, provider, "chat/completions")
        .json(&body)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| describe(e, provider))?;
    let body: Value = check(res).await?.json().await?;
    let content = body.pointer("/choices/0/message/content").and_then(Value::as_str).ok_or_else(|| {
        anyhow!("respuesta sin contenido: {}", body.to_string().chars().take(300).collect::<String>())
    })?;
    // Algunos modelos mandan el razonamiento inline.
    let text = match (content.find("<think>"), content.find("</think>")) {
        (Some(_), Some(end)) => &content[end + "</think>".len()..],
        _ => content,
    };
    let text = text.trim();
    if text.is_empty() {
        bail!("el modelo devolvió una respuesta vacía");
    }
    Ok(text.to_string())
}

/// Un paso sin streaming con herramientas: texto de la respuesta (puede
/// estar vacío) y las herramientas que pidió el modelo.
pub async fn complete_with_tools(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    messages: &[Value],
    tools: &Value,
    temperature: f32,
) -> Result<(String, Vec<ToolCallRecord>)> {
    let body = json!({
        "model": model,
        "messages": messages,
        "stream": false,
        "temperature": temperature,
        "tools": tools,
    });
    let res = request(http, reqwest::Method::POST, provider, "chat/completions")
        .json(&body)
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| describe(e, provider))?;
    let body: Value = check(res).await?.json().await?;
    parse_tool_step(&body)
}

fn parse_tool_step(body: &Value) -> Result<(String, Vec<ToolCallRecord>)> {
    let message = body
        .pointer("/choices/0/message")
        .ok_or_else(|| anyhow!("respuesta sin mensaje: {}", body.to_string().chars().take(300).collect::<String>()))?;
    let content = message.get("content").and_then(Value::as_str).unwrap_or_default();
    let content = match content.find("</think>") {
        Some(end) => &content[end + "</think>".len()..],
        None => content,
    };
    let mut acc = ToolCallAccumulator::default();
    for (i, call) in message.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate() {
        let arguments = match call.pointer("/function/arguments") {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_string(),
            None => String::new(),
        };
        acc.push(
            i,
            call.get("id").and_then(Value::as_str).map(str::to_string),
            call.pointer("/function/name").and_then(Value::as_str).map(str::to_string),
            &arguments,
        );
    }
    Ok((content.trim().to_string(), acc.finish()))
}

/// Embeddings vía `POST {baseUrl}/embeddings` (formato OpenAI; Ollama lo sirve en `/v1`).
pub async fn embed(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    inputs: &[String],
) -> Result<Vec<Vec<f32>>> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    let res = request(http, reqwest::Method::POST, provider, "embeddings")
        .json(&json!({ "model": model, "input": inputs }))
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .map_err(|e| describe(e, provider))?;
    let body: Value = check(res).await?.json().await?;
    let mut data: Vec<(usize, Vec<f32>)> = body
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("respuesta de embeddings sin `data`"))?
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let index = d.get("index").and_then(Value::as_u64).map_or(i, |x| x as usize);
            let v = d
                .get("embedding")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_f64).map(|x| x as f32).collect())
                .unwrap_or_default();
            (index, v)
        })
        .collect();
    data.sort_by_key(|(i, _)| *i);
    if data.len() != inputs.len() || data.iter().any(|(_, v)| v.is_empty()) {
        bail!("el proveedor devolvió {} embeddings para {} textos", data.len(), inputs.len());
    }
    Ok(data.into_iter().map(|(_, v)| v).collect())
}

/// Definición de la herramienta `run_command` (formato OpenAI).
pub fn run_command_tool() -> Value {
    json!([{
        "type": "function",
        "function": {
            "name": "run_command",
            "description": "Run a shell command with `bash -c` on the worker machine (Debian Linux, regular user, \
                            no sudo, no interactive input) and get its exit code and combined stdout/stderr \
                            (truncated to ~16 KB). Risky commands are reviewed by a safety judge that may block them.",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The shell command to run." },
                    "cwd": { "type": "string", "description": "Working directory: absolute path or starting with ~. Defaults to the user's home." },
                    "timeout_secs": { "type": "integer", "description": "Maximum seconds to wait (default from settings, max 600)." }
                },
                "required": ["command"]
            }
        }
    }])
}

/// Herramientas para manejar rutinas (formato OpenAI).
pub fn routine_tools() -> Value {
    let trigger_props = json!({
        "cron": { "type": "string", "description": "Recurring schedule: 5-field cron (minute hour day-of-month month day-of-week) in the server's local time. E.g. \"0 9 * * 1-5\" = weekdays at 09:00." },
        "at": { "type": "string", "description": "Run once at this local date and time, format \"YYYY-MM-DD HH:MM\"." },
        "event": { "type": "string", "enum": ["systemBoot", "workerStarted", "appOpened", "firstOpenOfDay", "powerOff"], "description": "Run when this event happens: systemBoot = the server machine is turned on (boots); workerStarted = the ceci worker starts (on boot and also when only the worker restarts); appOpened = the desktop app opens; firstOpenOfDay = the app opens for the first time that day; powerOff = right before the server is powered off from the app." },
        "channel": { "type": "string", "enum": ["app", "telegram"], "description": "Where the routine runs and leaves its answer: the desktop app chat or the user's Telegram. Defaults to where you are talking now." }
    });
    let mut create_props = json!({
        "name": { "type": "string", "description": "Short name for the routine." },
        "task": { "type": "string", "description": "Self-contained instruction for your future self: what to do and what to report. You will receive it as a message when the routine fires." }
    });
    let mut update_props = json!({
        "id": { "type": "string", "description": "The routine id (from list_routines)." },
        "name": { "type": "string" },
        "task": { "type": "string" },
        "enabled": { "type": "boolean", "description": "false pauses the routine, true resumes it." }
    });
    for props in [&mut create_props, &mut update_props] {
        props.as_object_mut().unwrap().extend(trigger_props.as_object().unwrap().clone());
    }
    json!([
        {
            "type": "function",
            "function": {
                "name": "create_routine",
                "description": "Schedule a task that you will do on your own later: recurring (cron), once at a date/time (at), or on a ceci event (event). Give exactly one of cron, at or event. It runs unattended in the chosen channel (by default, this conversation).",
                "parameters": { "type": "object", "properties": create_props, "required": ["name", "task"] }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_routines",
                "description": "List the scheduled routines with their id, trigger, state, next and last run.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "update_routine",
                "description": "Change a routine: pause/resume it (enabled), rename it, change its task, its trigger (one of cron, at or event) or its channel. Only the given fields change.",
                "parameters": { "type": "object", "properties": update_props, "required": ["id"] }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_routine",
                "description": "Delete a routine by id.",
                "parameters": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }
            }
        }
    ])
}

/// Herramientas de la memoria semántica (formato OpenAI).
pub fn memory_tools() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "remember",
                "description": "Save one durable fact to long-term memory for future conversations (user preferences, \
                                project details, machine setup, decisions). One self-contained sentence. Never store secrets. \
                                A new fact that is very similar to an existing one replaces it.",
                "parameters": {
                    "type": "object",
                    "properties": { "text": { "type": "string", "description": "The fact to remember." } },
                    "required": ["text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "recall",
                "description": "Semantic search in long-term memory. Returns matching memories with their id and similarity.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "What to look for, in natural language." },
                        "limit": { "type": "integer", "description": "Maximum results (default 5, max 20)." }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "forget",
                "description": "Delete a memory that is wrong or outdated, by its id (shown as [id] in recalled memories).",
                "parameters": {
                    "type": "object",
                    "properties": { "id": { "type": "string", "description": "The memory id." } },
                    "required": ["id"]
                }
            }
        }
    ])
}

/// Lo que ve el modelo como resultado de una herramienta.
pub fn tool_result_text(call: &ToolCallRecord) -> String {
    if let Some(o) = &call.output {
        return o.clone();
    }
    if let Some(r) = &call.result {
        return crate::exec::result_for_model(r);
    }
    match &call.decision {
        Some(d) if !d.approved => match d.by {
            DecisionBy::Judge | DecisionBy::Blocked => format!(
                "The command was blocked by the safety checks and was not run: {}. Do not retry it or a disguised \
                 variant; use a safer alternative or explain to the user what would be needed.",
                d.reason
            ),
            DecisionBy::User => {
                "The user denied running this command. Do not retry the same command; ask or try another approach."
                    .into()
            }
            DecisionBy::Timeout => "Nobody approved the command in time; it was not run.".into(),
            DecisionBy::Cancelled => "The response was cancelled; the command was not run.".into(),
            _ => format!("The command was not run: {}", d.reason),
        },
        _ => "The command was not run.".into(),
    }
}

/// Arma los mensajes para la API: system prompt + historial válido.
pub fn build_messages(system_prompt: Option<&str>, history: &[ChatMessage]) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(sp) = system_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(json!({ "role": "system", "content": sp }));
    }
    for m in history {
        if m.role == ChatRole::Assistant && !m.tool_calls.is_empty() {
            out.extend(assistant_with_tools(m));
            continue;
        }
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
        if m.task.is_some() {
            let content = format!(
                "[Aviso automático de ceci: terminó una tarea en segundo plano. No lo escribió el usuario: revisá el \
                 resultado y contáselo.]\n\n{}",
                m.content
            );
            out.push(json!({ "role": role, "content": content }));
            continue;
        }
        if let Some(r) = &m.routine {
            let content = format!(
                "[Rutina automática «{}» ({}). No la escribió el usuario ahora: hacé la tarea sin esperar \
                 respuesta y dejá un resumen claro de lo que encontraste o hiciste.]\n\n{}",
                r.name, r.cause, m.content
            );
            out.push(json!({ "role": role, "content": content }));
            continue;
        }
        out.push(json!({ "role": role, "content": m.content }));
    }
    out
}

/// Mensaje del asistente con sus `tool_calls` + un mensaje `tool` por cada uno.
pub fn assistant_with_tools(m: &ChatMessage) -> Vec<Value> {
    let calls: Vec<Value> = m
        .tool_calls
        .iter()
        .map(|c| json!({ "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.arguments } }))
        .collect();
    let content = if m.content.trim().is_empty() { Value::Null } else { json!(m.content) };
    let mut out = vec![json!({ "role": "assistant", "content": content, "tool_calls": calls })];
    for c in &m.tool_calls {
        out.push(json!({ "role": "tool", "tool_call_id": c.id, "content": tool_result_text(c) }));
    }
    out
}

/// Abre el stream de una respuesta. El body es SSE: leerlo con [`SseParser`].
pub async fn start_chat(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    messages: &[Value],
    temperature: Option<f32>,
    tools: Option<&Value>,
) -> Result<reqwest::Response> {
    let mut body = json!({ "model": model, "messages": messages, "stream": true });
    if let Some(t) = temperature {
        body["temperature"] = json!(t);
    }
    if let Some(tools) = tools {
        body["tools"] = tools.clone();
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
    /// Fragmento de un pedido de herramienta (se acumulan por `index`).
    ToolCall {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    Done,
}

/// Acumula los fragmentos de `tool_calls` de un stream.
#[derive(Default, Debug)]
pub struct ToolCallAccumulator {
    calls: Vec<(String, String, String)>, // id, name, arguments
}

impl ToolCallAccumulator {
    pub fn push(&mut self, index: usize, id: Option<String>, name: Option<String>, arguments: &str) {
        while self.calls.len() <= index {
            self.calls.push(Default::default());
        }
        let call = &mut self.calls[index];
        if let Some(id) = id.filter(|s| !s.is_empty()) {
            call.0 = id;
        }
        if let Some(name) = name.filter(|s| !s.is_empty()) {
            call.1 = name;
        }
        call.2.push_str(arguments);
    }

    pub fn is_empty(&self) -> bool {
        self.calls.iter().all(|c| c.1.is_empty())
    }

    pub fn finish(self) -> Vec<ToolCallRecord> {
        self.calls
            .into_iter()
            .enumerate()
            .filter(|(_, c)| !c.1.is_empty())
            .map(|(i, (id, name, arguments))| ToolCallRecord {
                id: if id.is_empty() { format!("call_{i}_{}", crate::chats::new_id()) } else { id },
                name,
                arguments: if arguments.trim().is_empty() { "{}".into() } else { arguments },
                command: None,
                cwd: None,
                decision: None,
                result: None,
                output: None,
            })
            .collect()
    }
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
                let msg =
                    err.get("message").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| err.to_string());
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
            for (pos, tc) in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten().enumerate() {
                let func = tc.get("function");
                // Casi todos mandan los argumentos como string; algunos, como objeto.
                let arguments = match func.and_then(|f| f.get("arguments")) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Null) | None => String::new(),
                    Some(other) => other.to_string(),
                };
                out.push(Piece::ToolCall {
                    index: tc.get("index").and_then(Value::as_u64).map_or(pos, |i| i as usize),
                    id: tc.get("id").and_then(Value::as_str).map(str::to_string),
                    name: func.and_then(|f| f.get("name")).and_then(Value::as_str).map(str::to_string),
                    arguments,
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_tool_step_without_streaming() {
        let body = json!({ "choices": [{ "message": {
            "content": "<think>hmm</think> Reviso los puertos.",
            "tool_calls": [
                { "id": "a1", "type": "function", "function": { "name": "run_check", "arguments": "{\"command\":\"ss -tln\"}" } },
                { "type": "function", "function": { "name": "submit_report", "arguments": { "risk": "low" } } }
            ]
        }}]});
        let (text, calls) = parse_tool_step(&body).unwrap();
        assert_eq!(text, "Reviso los puertos.");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "a1");
        assert_eq!(calls[0].arguments, r#"{"command":"ss -tln"}"#);
        assert_eq!(calls[1].name, "submit_report");
        assert!(calls[1].arguments.contains("low"));
        let (text, calls) = parse_tool_step(&json!({ "choices": [{ "message": { "content": null } }] })).unwrap();
        assert!(text.is_empty() && calls.is_empty());
    }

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
    fn accumulates_streamed_tool_calls() {
        let mut p = SseParser::default();
        let mut acc = ToolCallAccumulator::default();
        let chunks: &[&[u8]] = &[
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"run_command\",\"arguments\":\"\"}}]}}]}\n",
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"command\\\":\"}}]}}]}\n",
            b"data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"ls\\\"}\"}}]}}]}\n",
        ];
        for c in chunks {
            for piece in p.push(c).unwrap() {
                if let Piece::ToolCall { index, id, name, arguments } = piece {
                    acc.push(index, id, name, &arguments);
                }
            }
        }
        let calls = acc.finish();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].name, "run_command");
        assert_eq!(calls[0].arguments, r#"{"command":"ls"}"#);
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
        let msg = |role, content: &str| ChatMessage::new(role, content, 0);
        let out = build_messages(Some("sé breve"), &[msg(ChatRole::User, "hola"), msg(ChatRole::Assistant, "")]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["role"], "system");
        assert_eq!(out[1]["content"], "hola");
    }
}
