//! Registro legible de una tarea: lo que leen la app y el agente.
//!
//! La salida cruda del proceso se convierte línea por línea en texto para
//! humanos. Con pi (`--mode json`) cada línea es un evento JSON: se muestran
//! las herramientas que usa, un pedazo de sus resultados y sus respuestas; el
//! resto (deltas de texto, inicios de turno…) se descarta.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use serde_json::Value;

use super::OutputFormat;

/// Tamaño máximo del registro; después se sigue leyendo la salida sin guardarla.
pub(super) const MAX_LOG: u64 = 5 * 1024 * 1024;
/// Largo máximo del resumen final.
const MAX_SUMMARY: usize = 4000;
/// Líneas de salida que forman el resumen de un comando.
const SUMMARY_LINES: usize = 30;
/// Resultado de una herramienta de pi: cuánto se muestra.
const RESULT_LINES: usize = 20;
const RESULT_CHARS: usize = 2000;
/// Últimas líneas de stderr de pi, por si termina mal sin explicar por qué.
const STDERR_LINES: usize = 10;

/// Archivo de registro con tope de tamaño.
pub(super) struct LogSink {
    file: Option<File>,
    bytes: u64,
    max: u64,
    capped: bool,
}

impl LogSink {
    pub(super) fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self { file: Some(File::create(path)?), bytes: 0, max: MAX_LOG, capped: false })
    }

    #[cfg(test)]
    pub(super) fn with_max(mut self, max: u64) -> Self {
        self.max = max;
        self
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Agrega una línea (puede tener saltos adentro).
    pub(super) fn line(&mut self, text: &str) {
        if self.capped {
            return;
        }
        let len = text.len() as u64 + 1;
        if self.bytes + len > self.max {
            self.capped = true;
            self.write("[registro recortado]");
            return;
        }
        self.write(text);
    }

    fn write(&mut self, text: &str) {
        let Some(file) = self.file.as_mut() else { return };
        let mut data = Vec::with_capacity(text.len() + 1);
        data.extend_from_slice(text.as_bytes());
        data.push(b'\n');
        match file.write_all(&data) {
            Ok(()) => self.bytes += data.len() as u64,
            Err(e) => {
                tracing::warn!("no se pudo escribir el registro de la tarea: {e}");
                self.file = None;
            }
        }
    }
}

/// Convierte la salida del proceso en el registro y junta los resultados.
pub(super) struct Processor {
    format: OutputFormat,
    pub(super) log: LogSink,
    pub(super) steps: u32,
    /// Comandos: últimas líneas de la salida.
    tail: VecDeque<String>,
    /// Pi: últimas líneas de stderr.
    stderr_tail: VecDeque<String>,
    /// Pi: la última respuesta de texto.
    last_text: Option<String>,
    /// Pi: error sin recuperar.
    pub(super) error: Option<String>,
    pub(super) aborted: bool,
    /// Pi: costo de los mensajes terminados y del que se está escribiendo.
    cost_done: f64,
    cost_live: f64,
    has_cost: bool,
}

impl Processor {
    pub(super) fn new(format: OutputFormat, log: LogSink) -> Self {
        Self {
            format,
            log,
            steps: 0,
            tail: VecDeque::new(),
            stderr_tail: VecDeque::new(),
            last_text: None,
            error: None,
            aborted: false,
            cost_done: 0.0,
            cost_live: 0.0,
            has_cost: false,
        }
    }

    pub(super) fn format(&self) -> OutputFormat {
        self.format
    }

    /// Una línea de salida, sin el salto final.
    pub(super) fn line(&mut self, stderr: bool, text: &str) {
        match self.format {
            OutputFormat::Plain => {
                push_capped(&mut self.tail, text, SUMMARY_LINES);
                self.log.line(text);
            }
            OutputFormat::PiJson if stderr => {
                push_capped(&mut self.stderr_tail, text, STDERR_LINES);
                self.log.line(&format!("[stderr] {text}"));
            }
            OutputFormat::PiJson => self.pi_event(text),
        }
    }

    /// Costo informado por pi en dólares, si informó alguno.
    pub(super) fn cost(&self) -> Option<f64> {
        self.has_cost.then_some(self.cost_done + self.cost_live)
    }

    /// Pi: su última respuesta. Comandos: el final de la salida.
    pub(super) fn summary(&self) -> Option<String> {
        let text = match self.format {
            OutputFormat::PiJson => clip(self.last_text.as_deref()?, MAX_SUMMARY),
            OutputFormat::Plain => {
                let joined = self.tail.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
                clip_tail(joined.trim_end(), MAX_SUMMARY)
            }
        };
        (!text.trim().is_empty()).then_some(text)
    }

    /// Pi: las últimas líneas de stderr, para explicar un final sin error informado.
    pub(super) fn stderr_tail(&self) -> Option<String> {
        let joined = self.stderr_tail.iter().map(String::as_str).collect::<Vec<_>>().join("\n");
        let joined = joined.trim();
        (!joined.is_empty()).then(|| clip_tail(joined, 1000))
    }

    fn pi_event(&mut self, raw: &str) {
        if raw.trim().is_empty() {
            return;
        }
        let event: Value = match serde_json::from_str(raw) {
            Ok(v @ Value::Object(_)) => v,
            _ => return self.log.line(raw),
        };
        let Some(kind) = event.get("type").and_then(Value::as_str) else {
            return self.log.line(raw);
        };
        match kind {
            "tool_execution_start" => {
                self.steps += 1;
                let tool = str_at(&event, "toolName").unwrap_or("?");
                let args = event.get("args").unwrap_or(&Value::Null);
                self.log.line(&format!("▶ {tool}: {}", describe_args(tool, args)));
            }
            "tool_execution_end" => {
                let is_error = event.get("isError").and_then(Value::as_bool).unwrap_or(false);
                let text = event.get("result").map(content_text).unwrap_or_default();
                if let Some(block) = indent_result(&text, is_error) {
                    self.log.line(&block);
                }
            }
            "message_update" => {
                if let Some(cost) = event.get("message").and_then(message_cost) {
                    self.cost_live = cost;
                    self.has_cost = true;
                }
                let ev = event.get("assistantMessageEvent");
                if ev.and_then(|e| str_at(e, "type")) == Some("error") {
                    let ev = ev.unwrap_or(&Value::Null);
                    let reason = str_at(ev, "reason");
                    if reason == Some("aborted") {
                        self.aborted = true;
                    }
                    let msg = match ev.get("error") {
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(obj) => str_at(obj, "errorMessage").map(str::to_string),
                        None => None,
                    }
                    .or_else(|| reason.map(str::to_string))
                    .unwrap_or_else(|| "error desconocido".into());
                    self.log.line(&format!("✗ error: {msg}"));
                    self.error = Some(msg);
                }
            }
            "message_end" => {
                let Some(msg) = event.get("message") else { return };
                if str_at(msg, "role") != Some("assistant") {
                    return;
                }
                if let Some(cost) = message_cost(msg) {
                    self.cost_done += cost;
                    self.has_cost = true;
                }
                self.cost_live = 0.0;
                let text = msg.get("content").map(content_text).unwrap_or_default();
                let text = text.trim();
                if !text.is_empty() {
                    self.log.line(&format!("💬 {text}"));
                    self.last_text = Some(text.to_string());
                }
                match str_at(msg, "stopReason") {
                    Some("error") => {
                        let err = str_at(msg, "errorMessage").unwrap_or("error del modelo").to_string();
                        if self.error.as_deref() != Some(err.as_str()) {
                            self.log.line(&format!("✗ error: {err}"));
                        }
                        self.error = Some(err);
                    }
                    Some("aborted") => self.aborted = true,
                    // Una respuesta buena después de un error: se recuperó.
                    _ => self.error = None,
                }
            }
            "auto_retry_start" => {
                let attempt = event.get("attempt").and_then(Value::as_u64).unwrap_or(0);
                let max = event.get("maxAttempts").and_then(Value::as_u64).unwrap_or(0);
                let why = str_at(&event, "errorMessage").unwrap_or("");
                self.log.line(&format!("↻ reintento {attempt}/{max}: {why}"));
                self.error = None;
            }
            "auto_retry_end" => {
                if let Some(err) = str_at(&event, "finalError") {
                    self.log.line(&format!("✗ reintentos agotados: {err}"));
                    self.error = Some(err.to_string());
                }
            }
            "agent_settled" | "agent_end" if event.get("aborted").and_then(Value::as_bool) == Some(true) => {
                self.aborted = true;
            }
            // Deltas, inicios de turno, la sesión, etc.: no aportan al registro.
            _ => {}
        }
    }
}

fn push_capped(buf: &mut VecDeque<String>, line: &str, max: usize) {
    if buf.len() == max {
        buf.pop_front();
    }
    buf.push_back(line.to_string());
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// `usage.cost.total` de un mensaje de pi.
fn message_cost(msg: &Value) -> Option<f64> {
    msg.pointer("/usage/cost/total").and_then(Value::as_f64)
}

/// Texto de un contenido de pi: un string o bloques `{type: "text", text}`.
fn content_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| str_at(b, "type") == Some("text"))
            .filter_map(|b| str_at(b, "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => v.get("content").map(content_text).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Lo importante de los argumentos de una herramienta, en una línea.
fn describe_args(tool: &str, args: &Value) -> String {
    let field = match tool {
        "bash" => str_at(args, "command"),
        "read" | "write" | "edit" => str_at(args, "path").or_else(|| str_at(args, "file_path")),
        _ => None,
    };
    match field {
        Some(s) => clip(&s.lines().map(str::trim_end).collect::<Vec<_>>().join(" ↵ "), 300),
        None if args.is_null() => String::new(),
        None => clip(&args.to_string(), 200),
    }
}

/// Primeras líneas del resultado de una herramienta, con sangría.
fn indent_result(text: &str, is_error: bool) -> Option<String> {
    let text = text.trim_end();
    if text.trim().is_empty() {
        return is_error.then(|| "  ✗ (sin detalle)".to_string());
    }
    let clipped = clip(text, RESULT_CHARS);
    let total = text.lines().count();
    let mut out: Vec<String> = clipped
        .lines()
        .take(RESULT_LINES)
        .enumerate()
        .map(|(i, l)| if i == 0 && is_error { format!("  ✗ {l}") } else { format!("    {l}") })
        .collect();
    if total > RESULT_LINES || clipped.len() < text.len() {
        out.push("    …".into());
    }
    Some(out.join("\n"))
}

/// Los primeros `max` bytes (en un borde de carácter), con `…` si se cortó.
pub(super) fn clip(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

/// Los últimos `max` bytes (en un borde de carácter), con `…` si se cortó.
pub(super) fn clip_tail(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &s[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(name: &str) -> (LogSink, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ceci-tasks-out-{name}-{}", crate::chats::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.log");
        (LogSink::create(&path).unwrap(), path)
    }

    #[test]
    fn log_is_capped_once() {
        let (s, path) = sink("cap");
        let mut s = s.with_max(30);
        for _ in 0..10 {
            s.line("0123456789");
        }
        let log = std::fs::read_to_string(&path).unwrap();
        assert_eq!(log, "0123456789\n0123456789\n[registro recortado]\n");
        assert_eq!(s.bytes(), log.len() as u64);
    }

    #[test]
    fn pi_errors_and_retries() {
        let (s, path) = sink("pi");
        let mut p = Processor::new(OutputFormat::PiJson, s);
        p.line(false, r#"{"type":"message_update","assistantMessageEvent":{"type":"error","reason":"error","error":{"errorMessage":"429 rate limit"}}}"#);
        assert_eq!(p.error.as_deref(), Some("429 rate limit"));
        p.line(false, r#"{"type":"auto_retry_start","attempt":1,"maxAttempts":3,"errorMessage":"429 rate limit"}"#);
        assert!(p.error.is_none());
        p.line(false, r#"{"type":"auto_retry_end","success":false,"attempt":3,"finalError":"sin cuota"}"#);
        assert_eq!(p.error.as_deref(), Some("sin cuota"));
        p.line(false, r#"{"type":"agent_settled","aborted":true}"#);
        assert!(p.aborted);
        p.line(false, "esto no es json");
        p.line(true, "algo en stderr");
        let log = std::fs::read_to_string(&path).unwrap();
        assert!(log.contains("↻ reintento 1/3: 429 rate limit"));
        assert!(log.contains("esto no es json\n"));
        assert!(log.contains("[stderr] algo en stderr"));
        assert_eq!(p.stderr_tail().as_deref(), Some("algo en stderr"));
    }

    #[test]
    fn tool_results_are_short() {
        let long = (1..=50).map(|i| format!("línea {i}")).collect::<Vec<_>>().join("\n");
        let block = indent_result(&long, false).unwrap();
        assert!(block.starts_with("    línea 1\n") && block.ends_with("    …"));
        assert_eq!(block.lines().count(), RESULT_LINES + 1);
        assert_eq!(indent_result("no existe", true).unwrap(), "  ✗ no existe");
        assert!(indent_result("", false).is_none());
    }

    #[test]
    fn args_are_compact() {
        let args = serde_json::json!({"command": "cargo build\ncargo test"});
        assert_eq!(describe_args("bash", &args), "cargo build ↵ cargo test");
        let args = serde_json::json!({"file_path": "/a/b.rs"});
        assert_eq!(describe_args("edit", &args), "/a/b.rs");
        let args = serde_json::json!({"pattern": "x".repeat(500)});
        assert!(describe_args("grep", &args).chars().count() <= 201);
    }

    #[test]
    fn clips_on_char_boundaries() {
        assert_eq!(clip("ñandú", 2), "ñ…");
        assert_eq!(clip("ñandú", 1), "…");
        assert_eq!(clip_tail("ñandú", 3), "…dú");
        assert_eq!(clip("hola", 10), "hola");
    }
}
