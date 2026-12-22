//! Contexto del agente principal: cuánto mide, cómo se arma y cómo se achica.
//!
//! - El modelo recibe el mensaje de sistema + el historial desde la última
//!   compactación (el resumen va dentro del mensaje de sistema).
//! - Al pasar `compact_at` tokens, la parte vieja se resume con el mismo
//!   modelo y queda guardada como un mensaje de resumen; lo reciente se
//!   conserva literal.
//! - Nunca se manda más de `context_limit`: si hace falta se descartan los
//!   mensajes más viejos y, en último caso, se recortan textos largos.
//!
//! Los tokens se estiman (1 token ≈ 3 caracteres, conservador): no hay un
//! tokenizador común a todos los proveedores.

use anyhow::Result;
use ceci_protocol::{ChatMessage, ChatRole, CompactionInfo, Conversation};
use serde_json::{Value, json};

use crate::config::ProviderConfig;
use crate::{ai, chats};

const CHARS_PER_TOKEN: usize = 3;
/// Cuánto de lo reciente se conserva sin resumir, como fracción de `compact_at`.
const KEEP_FRACTION: usize = 4;
/// Tamaño de cada tramo que se resume de una vez (tokens estimados).
const CHUNK_TOKENS: usize = 60_000;
/// Máximo de cada resultado de herramienta dentro del texto a resumir.
const TOOL_OUTPUT_CHARS: usize = 2_000;

pub fn estimate_text(text: &str) -> usize {
    text.chars().count().div_ceil(CHARS_PER_TOKEN)
}

pub fn estimate_value(v: &Value) -> usize {
    serde_json::to_string(v).map_or(0, |s| estimate_text(&s)) + 4
}

pub fn estimate(messages: &[Value]) -> usize {
    messages.iter().map(estimate_value).sum()
}

fn message_tokens(m: &ChatMessage) -> usize {
    estimate(&ai::build_messages(None, std::slice::from_ref(m)))
}

fn last_summary(conv: &Conversation) -> Option<usize> {
    conv.messages.iter().rposition(|m| m.compaction.is_some())
}

/// Mensajes para la API: sistema (+ resumen) y el historial desde el resumen.
pub fn build(system_prompt: &str, conv: &Conversation) -> Vec<Value> {
    let summary = last_summary(conv);
    let start = summary.map_or(0, |i| i + 1);
    let mut sp = system_prompt.to_string();
    if let Some(i) = summary {
        sp.push_str("\n\nResumen de la conversación hasta acá (el historial anterior se compactó):\n");
        sp.push_str(&conv.messages[i].content);
    }
    let tail = &conv.messages[start..];
    let mut history: Vec<ChatMessage> = Vec::with_capacity(tail.len() + 1);
    // Si el corte cayó en medio de una respuesta, el pedido que la originó
    // va literal para que el modelo sepa qué estaba haciendo.
    if tail.first().is_none_or(|m| m.role != ChatRole::User) {
        if let Some(u) = conv.messages[..start].iter().rev().find(|m| m.role == ChatRole::User) {
            history.push(u.clone());
        }
    }
    history.extend(tail.iter().filter(|m| m.compaction.is_none()).cloned());
    ai::build_messages(Some(&sp), &history)
}

/// Fin del grupo que empieza en `i`: un mensaje y sus respuestas `tool`.
fn group_end(messages: &[Value], i: usize) -> usize {
    let mut end = i + 1;
    while end < messages.len() && messages[end]["role"] == "tool" {
        end += 1;
    }
    end
}

/// Garantiza que los mensajes entren en `limit`. Devuelve si hubo que recortar.
pub fn fit(messages: &mut Vec<Value>, limit: usize) -> bool {
    if estimate(messages) <= limit {
        return false;
    }
    let first = usize::from(messages.first().is_some_and(|m| m["role"] == "system"));
    // 1) Descartar los grupos más viejos, dejando al menos el último.
    while estimate(messages) > limit {
        let end = group_end(messages, first);
        if end >= messages.len() {
            break;
        }
        messages.drain(first..end);
    }
    // 2) Recortar a la mitad el texto más largo hasta que entre.
    while estimate(messages) > limit {
        let Some((i, len)) = messages
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m["content"].as_str().map(|c| (i, c.chars().count())))
            .max_by_key(|(_, len)| *len)
        else {
            break;
        };
        if len < 2_000 {
            break;
        }
        let text = messages[i]["content"].as_str().unwrap_or_default();
        let cut: String = text.chars().take(len / 2).collect();
        messages[i]["content"] = Value::String(format!("{cut}\n…[recortado para entrar en el contexto]"));
    }
    true
}

/// Texto plano de los mensajes a resumir.
fn transcript(messages: &[ChatMessage]) -> Vec<String> {
    messages
        .iter()
        .filter(|m| m.compaction.is_none())
        .map(|m| {
            let who = match m.role {
                ChatRole::User => "Usuario",
                ChatRole::Assistant => "Agente",
                ChatRole::System => "Sistema",
            };
            let mut out = format!("{who}: {}", m.content.trim());
            for call in &m.tool_calls {
                let what = call.command.clone().unwrap_or_else(|| call.arguments.clone());
                let mut result = ai::tool_result_text(call);
                if result.chars().count() > TOOL_OUTPUT_CHARS {
                    let head: String = result.chars().take(TOOL_OUTPUT_CHARS / 2).collect();
                    let tail: String = {
                        let rev: String = result.chars().rev().take(TOOL_OUTPUT_CHARS / 2).collect();
                        rev.chars().rev().collect()
                    };
                    result = format!("{head}\n…\n{tail}");
                }
                out.push_str(&format!("\n[{} {}]\n→ {}", call.name, what, result.trim()));
            }
            out
        })
        .collect()
}

const SUMMARY_PROMPT: &str = "Compactás el historial de una conversación entre un usuario y su agente personal \
    (el agente puede ejecutar comandos en una máquina Linux llamada worker y tiene memoria). Escribí en español un \
    resumen que reemplace al historial y permita seguir sin él: qué pidió el usuario, qué se hizo y con qué \
    resultado, decisiones y acuerdos, datos concretos que puedan hacer falta (rutas, nombres, comandos, valores, \
    errores) y en qué estado quedó cada tarea, incluido lo pendiente. Integrá el resumen previo si lo hay. \
    Usá viñetas breves, sin saludos ni relleno, y no inventes nada.";

async fn summarize(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    previous: Option<&str>,
    parts: &[String],
) -> Result<String> {
    let mut summary = previous.map(str::to_string);
    let mut chunk = String::new();
    let mut i = 0;
    while i < parts.len() {
        chunk.clear();
        while i < parts.len() && (chunk.is_empty() || estimate_text(&chunk) + estimate_text(&parts[i]) <= CHUNK_TOKENS) {
            chunk.push_str(&parts[i]);
            chunk.push_str("\n\n");
            i += 1;
        }
        let user = match &summary {
            Some(s) => format!("Resumen previo:\n{s}\n\nMensajes nuevos:\n{chunk}"),
            None => format!("Mensajes:\n{chunk}"),
        };
        let messages = [json!({ "role": "system", "content": SUMMARY_PROMPT }), json!({ "role": "user", "content": user })];
        summary = Some(ai::complete(http, provider, model, &messages).await?);
    }
    Ok(summary.unwrap_or_default())
}

/// Resume la parte vieja del historial y guarda el resumen en `conv`.
/// Devuelve el índice del mensaje de resumen, o `None` si no había nada
/// para resumir (todo lo que queda es reciente).
pub async fn compact(
    http: &reqwest::Client,
    provider: &ProviderConfig,
    model: &str,
    conv: &mut Conversation,
    system_prompt: &str,
    compact_at: usize,
) -> Result<Option<usize>> {
    let tokens_before = estimate(&build(system_prompt, conv));
    let prev = last_summary(conv);
    let start = prev.map_or(0, |i| i + 1);
    let msgs = &conv.messages[start..];

    // Lo más reciente que entra en el presupuesto se conserva literal,
    // empezando en un mensaje del usuario si se puede.
    let keep = compact_at / KEEP_FRACTION;
    let mut cut = msgs.len();
    let mut kept = 0;
    while cut > 0 {
        let t = message_tokens(&msgs[cut - 1]);
        if kept + t > keep {
            break;
        }
        kept += t;
        cut -= 1;
    }
    if let Some(k) = msgs[cut..].iter().position(|m| m.role == ChatRole::User) {
        cut += k;
    }
    if cut == 0 {
        return Ok(None);
    }

    let parts = transcript(&msgs[..cut]);
    let previous = prev.map(|i| conv.messages[i].content.clone());
    let summary = summarize(http, provider, model, previous.as_deref(), &parts).await?;
    let index = start + cut;
    conv.messages.insert(
        index,
        ChatMessage {
            role: ChatRole::System,
            content: summary,
            reasoning: None,
            created_at: chats::now(),
            provider_id: Some(provider.id.clone()),
            model: Some(model.to_string()),
            incomplete: false,
            error: None,
            tool_calls: vec![],
            recalled: vec![],
            compaction: Some(CompactionInfo { messages: cut, tokens_before, tokens_after: 0 }),
        },
    );
    let after = estimate(&build(system_prompt, conv));
    if let Some(c) = conv.messages[index].compaction.as_mut() {
        c.tokens_after = after;
    }
    Ok(Some(index))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: ChatRole, content: &str) -> ChatMessage {
        ChatMessage {
            role,
            content: content.into(),
            reasoning: None,
            created_at: 0,
            provider_id: None,
            model: None,
            incomplete: false,
            error: None,
            tool_calls: vec![],
            recalled: vec![],
            compaction: None,
        }
    }

    fn summary(text: &str) -> ChatMessage {
        ChatMessage {
            role: ChatRole::System,
            compaction: Some(CompactionInfo { messages: 2, tokens_before: 0, tokens_after: 0 }),
            ..msg(ChatRole::System, text)
        }
    }

    #[test]
    fn build_uses_the_last_summary_and_what_follows() {
        let conv = Conversation {
            messages: vec![
                msg(ChatRole::User, "viejo"),
                msg(ChatRole::Assistant, "respuesta vieja"),
                summary("RESUMEN"),
                msg(ChatRole::User, "nuevo"),
            ],
            ..Default::default()
        };
        let m = build("SYS", &conv);
        assert_eq!(m.len(), 2);
        let sys = m[0]["content"].as_str().unwrap();
        assert!(sys.starts_with("SYS") && sys.contains("RESUMEN"));
        assert_eq!(m[1]["content"], "nuevo");
    }

    #[test]
    fn build_repeats_the_request_when_the_cut_is_mid_answer() {
        let conv = Conversation {
            messages: vec![msg(ChatRole::User, "pedido"), summary("R"), msg(ChatRole::Assistant, "paso 2")],
            ..Default::default()
        };
        let m = build("SYS", &conv);
        assert_eq!(m[1]["content"], "pedido");
        assert_eq!(m[2]["content"], "paso 2");
    }

    #[test]
    fn fit_drops_old_messages_then_trims() {
        let big = "x".repeat(30_000);
        let mut m = vec![
            json!({"role": "system", "content": "s"}),
            json!({"role": "user", "content": big}),
            json!({"role": "assistant", "content": "a"}),
            json!({"role": "user", "content": "último"}),
        ];
        assert!(fit(&mut m, 1_000));
        assert!(estimate(&m) <= 1_000);
        assert_eq!(m.last().unwrap()["content"], "último");

        let mut alone = vec![json!({"role": "system", "content": "s"}), json!({"role": "user", "content": "y".repeat(30_000)})];
        assert!(fit(&mut alone, 2_000));
        assert!(estimate(&alone) <= 2_000);
        assert!(!fit(&mut alone, 2_000));
    }

    #[test]
    fn estimates_are_conservative() {
        assert_eq!(estimate_text("abcdef"), 2);
        assert_eq!(estimate_text("abcdefg"), 3);
    }
}
