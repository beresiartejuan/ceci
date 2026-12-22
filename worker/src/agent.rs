//! Bucle de una respuesta con herramientas:
//! modelo → (pedido de comando → juez → aprobación → ejecución)* → respuesta final.
//!
//! Cada paso intermedio (texto + comandos con su resultado) se guarda como un
//! mensaje del asistente, así la conversación se puede retomar y reenviar
//! al modelo con el formato estándar de `tool_calls`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::anyhow;
use ceci_protocol::{
    AgentProfile, ChatMessage, ContextInfo, Conversation, MemoryHit, MemorySettings, MemorySource, ChatRole, ChatStreamEvent, CommandResult, DecisionBy, ToolCallRecord, ToolDecision, ToolSettings,
    DEFAULT_AGENT_NAME,
};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_stream::StreamExt;

use crate::config::ProviderConfig;
use crate::{ai, chats, context, decisions, exec, memory};

/// Pasos máximos (llamadas al modelo) por respuesta.
const MAX_STEPS: usize = 25;
/// Cuánto se espera a que el usuario apruebe un comando.
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const CANCELLED: &str = "cancelado";

pub type Approvals = Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>;

pub struct Turn {
    pub http: reqwest::Client,
    pub provider: ProviderConfig,
    pub model: String,
    pub temperature: Option<f32>,
    /// Mensaje de sistema (perfil, herramientas, memoria y recuerdos).
    pub system_prompt: String,
    /// El chat completo; cada paso se guarda acá y en disco.
    pub conv: Conversation,
    /// Límite de contexto y umbral de compactación.
    pub agent: AgentProfile,
    /// Herramientas habilitadas para esta respuesta.
    pub tools: Option<ToolSettings>,
    /// Proveedor del modelo de decisión (si está configurado).
    pub decision_provider: Option<ProviderConfig>,
    /// Último pedido del usuario, para que el juez evalúe si el comando tiene sentido.
    pub user_request: String,
    pub approvals: Approvals,
    /// Memoria semántica (si está activada).
    pub memory: Option<MemoryCtx>,
}

pub struct MemoryCtx {
    pub store: memory::Store,
    pub embedder: memory::Embedder,
    pub settings: MemorySettings,
}

/// Mensaje de sistema del agente principal: nombre, perfil y, si puede
/// ejecutar comandos, las instrucciones de la herramienta.
pub fn system_prompt(agent: &AgentProfile, tools: Option<&ToolSettings>, memory: bool) -> String {
    let name = Some(agent.name.trim()).filter(|n| !n.is_empty()).unwrap_or(DEFAULT_AGENT_NAME);
    let mut out = format!(
        "Sos {name}, el agente principal de Ceci: una app personal que administra una máquina worker \
         (repos de GitHub, archivos, comandos) desde otra compu. Si te preguntan tu nombre, es {name}."
    );
    let profile = agent.profile.trim();
    if !profile.is_empty() {
        out.push_str("\n\n");
        out.push_str(profile);
    }
    if let Some(t) = tools {
        out.push_str("\n\n");
        out.push_str(&tools_system_prompt(t));
    }
    if memory {
        out.push_str("\n\n");
        out.push_str(MEMORY_PROMPT);
    }
    out
}

const MEMORY_PROMPT: &str = "Tenés memoria de largo plazo entre conversaciones. Con `remember` guardás un dato \
    durable y útil a futuro (preferencias del usuario, datos de sus proyectos, de la máquina, decisiones tomadas): \
    un dato por llamada, en una oración autocontenida en tercera persona (\"El usuario prefiere…\"). \
    No guardes charla trivial, cosas temporales ni secretos (contraseñas, tokens, claves). \
    Si un dato cambió, guardá la versión nueva (reemplaza a la parecida) o borrá la vieja con `forget`. \
    Con `recall` buscás en la memoria cuando haga falta más contexto. Antes de cada respuesta ya recibís \
    los recuerdos más relevantes, si hay.";

/// Instrucciones extra cuando la IA puede ejecutar comandos.
pub fn tools_system_prompt(settings: &ToolSettings) -> String {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid()).ok().flatten().map(|u| u.name).unwrap_or_default();
    let host = nix::unistd::gethostname().map(|h| h.to_string_lossy().into_owned()).unwrap_or_default();
    let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
    let cwd = settings.default_cwd.clone().unwrap_or_else(|| home.clone());
    format!(
        "Podés ejecutar comandos de shell en la máquina worker con la herramienta `run_command` \
         (host {host}, Debian Linux, usuario {user}, HOME {home}, carpeta por defecto {cwd}). \
         Los comandos corren con `bash -c`, sin terminal interactiva y sin sudo. \
         Algunos comandos necesitan la aprobación del usuario y puede rechazarlos: si rechaza uno, no lo repitas. \
         Explorá primero con comandos de lectura, hacé un paso a la vez y resumí los resultados de forma concisa."
    )
}

async fn send(tx: &mpsc::Sender<ChatStreamEvent>, ev: ChatStreamEvent) -> bool {
    tx.send(ev).await.is_ok()
}

fn save(conv: &Conversation) {
    if let Err(e) = chats::save(conv) {
        tracing::warn!("no se pudo guardar el chat: {e:#}");
    }
}

fn persist(turn: &mut Turn, message: &ChatMessage) {
    turn.conv.messages.push(message.clone());
    turn.conv.updated_at = chats::now();
    save(&turn.conv);
}

/// Definiciones de herramientas de esta respuesta.
fn tool_defs(turn: &Turn) -> Option<Value> {
    let mut defs = Vec::new();
    if turn.tools.is_some() {
        defs.extend(ai::run_command_tool().as_array().cloned().unwrap_or_default());
    }
    if turn.memory.is_some() {
        defs.extend(ai::memory_tools().as_array().cloned().unwrap_or_default());
    }
    Some(Value::Array(defs)).filter(|d| d.as_array().is_some_and(|a| !a.is_empty()))
}

/// Tamaño estimado del contexto para `system_prompt` + historial + herramientas.
pub fn context_info(system_prompt: &str, conv: &Conversation, tools: Option<&Value>, agent: &AgentProfile) -> ContextInfo {
    let tokens = context::estimate(&context::build(system_prompt, conv)) + tools.map_or(0, context::estimate_value);
    ContextInfo { tokens, limit: agent.context_limit, compact_at: agent.compact_at }
}

/// Arma los mensajes del próximo paso: compacta si se pasó del umbral y
/// recorta si aun así no entra en el límite.
async fn prepare(turn: &mut Turn, tools: Option<&Value>, tx: &mpsc::Sender<ChatStreamEvent>) -> Vec<Value> {
    let tools_tokens = tools.map_or(0, context::estimate_value);
    let mut info = context_info(&turn.system_prompt, &turn.conv, tools, &turn.agent);
    if info.tokens > turn.agent.compact_at {
        send(tx, ChatStreamEvent::Compacting).await;
        let (http, provider, model) = (turn.http.clone(), turn.provider.clone(), turn.model.clone());
        match context::compact(&http, &provider, &model, &mut turn.conv, &turn.system_prompt, turn.agent.compact_at).await {
            Ok(Some(index)) => {
                save(&turn.conv);
                let message = turn.conv.messages[index].clone();
                if let Some(c) = &message.compaction {
                    tracing::info!("contexto compactado: {} mensajes, ~{} → ~{} tokens", c.messages, c.tokens_before, c.tokens_after);
                }
                send(tx, ChatStreamEvent::Compacted { index, message }).await;
                info = context_info(&turn.system_prompt, &turn.conv, tools, &turn.agent);
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("no se pudo compactar el contexto: {e:#}"),
        }
    }
    let mut messages = context::build(&turn.system_prompt, &turn.conv);
    if context::fit(&mut messages, turn.agent.context_limit.saturating_sub(tools_tokens)) {
        tracing::warn!("el contexto pasaba el límite de ~{} tokens: se recortó", turn.agent.context_limit);
        info.tokens = context::estimate(&messages) + tools_tokens;
    }
    send(tx, ChatStreamEvent::Context { info }).await;
    messages
}

struct Step {
    content: String,
    reasoning: String,
    calls: ai::ToolCallAccumulator,
}

/// Una llamada al modelo, reenviando texto y razonamiento a medida que llegan.
async fn stream_step(
    turn: &Turn,
    messages: &[Value],
    tools: Option<&Value>,
    tx: &mpsc::Sender<ChatStreamEvent>,
    step: &mut Step,
) -> anyhow::Result<()> {
    let res = ai::start_chat(&turn.http, &turn.provider, &turn.model, messages, turn.temperature, tools).await?;
    let mut stream = res.bytes_stream();
    let mut parser = ai::SseParser::default();
    loop {
        let chunk = tokio::select! {
            c = stream.next() => c,
            _ = tx.closed() => anyhow::bail!(CANCELLED),
        };
        let Some(chunk) = chunk else { return Ok(()) };
        for piece in parser.push(&chunk?)? {
            let ev = match piece {
                ai::Piece::Done => return Ok(()),
                ai::Piece::Content(c) => {
                    step.content.push_str(&c);
                    ChatStreamEvent::Delta { content: c }
                }
                ai::Piece::Reasoning(r) => {
                    step.reasoning.push_str(&r);
                    ChatStreamEvent::Reasoning { content: r }
                }
                ai::Piece::ToolCall { index, id, name, arguments } => {
                    step.calls.push(index, id, name, &arguments);
                    continue;
                }
            };
            if !send(tx, ev).await {
                anyhow::bail!(CANCELLED);
            }
        }
    }
}

/// Busca recuerdos para el pedido y los agrega al mensaje de sistema.
async fn auto_recall(turn: &mut Turn, tx: &mpsc::Sender<ChatStreamEvent>) -> Vec<MemoryHit> {
    let Some(m) = turn.memory.as_ref().filter(|m| m.settings.auto_recall) else { return Vec::new() };
    let hits = match m.store.search(&m.embedder, &turn.user_request, m.settings.recall_k, m.settings.min_score).await {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("memoria: {e:#}");
            return Vec::new();
        }
    };
    if hits.is_empty() {
        return hits;
    }
    let mut block = String::from(
        "\n\nRecuerdos de conversaciones anteriores que pueden servir (pueden estar desactualizados; \
         usalos sólo si vienen al caso):",
    );
    for h in &hits {
        block.push_str(&format!("\n- [{}] {}", h.id, h.text));
    }
    turn.system_prompt.push_str(&block);
    send(tx, ChatStreamEvent::Recalled { hits: hits.clone() }).await;
    hits
}

pub async fn run(mut turn: Turn, tx: mpsc::Sender<ChatStreamEvent>) {
    // Se adjuntan al primer mensaje que se guarde en esta respuesta.
    let mut recalled = auto_recall(&mut turn, &tx).await;
    let tools = tool_defs(&turn);
    for _ in 0..MAX_STEPS {
        let messages = prepare(&mut turn, tools.as_ref(), &tx).await;
        let mut step = Step { content: String::new(), reasoning: String::new(), calls: Default::default() };
        let outcome = stream_step(&turn, &messages, tools.as_ref(), &tx, &mut step).await;
        let cancelled = outcome.as_ref().is_err_and(|e| e.to_string() == CANCELLED);
        if let Err(e) = &outcome {
            tracing::warn!("chat: {e:#}");
        }

        // Respuesta final: sin herramientas pedidas, o hubo un error.
        if outcome.is_err() || step.calls.is_empty() {
            if cancelled && step.content.is_empty() {
                return;
            }
            let message = ChatMessage {
                role: ChatRole::Assistant,
                content: step.content,
                reasoning: Some(step.reasoning).filter(|r| !r.is_empty()),
                created_at: chats::now(),
                provider_id: Some(turn.provider.id.clone()),
                model: Some(turn.model.clone()),
                incomplete: outcome.is_err(),
                error: outcome.err().filter(|_| !cancelled).map(|e| format!("{e:#}")),
                tool_calls: vec![],
                recalled: std::mem::take(&mut recalled),
                compaction: None,
            };
            persist(&mut turn, &message);
            send(&tx, ChatStreamEvent::Done { message }).await;
            return;
        }

        // Paso con herramientas.
        let mut calls = step.calls.finish();
        for call in calls.iter_mut() {
            handle_call(&turn, call, &tx).await;
        }
        let message = ChatMessage {
            role: ChatRole::Assistant,
            content: step.content,
            reasoning: Some(step.reasoning).filter(|r| !r.is_empty()),
            created_at: chats::now(),
            provider_id: Some(turn.provider.id.clone()),
            model: Some(turn.model.clone()),
            incomplete: false,
            error: None,
            tool_calls: calls,
            recalled: std::mem::take(&mut recalled),
            compaction: None,
        };
        persist(&mut turn, &message);
        if !send(&tx, ChatStreamEvent::StepDone { message }).await {
            return; // cancelado: lo hecho ya quedó guardado
        }
    }

    let message = ChatMessage {
        role: ChatRole::Assistant,
        content: String::new(),
        reasoning: None,
        created_at: chats::now(),
        provider_id: Some(turn.provider.id.clone()),
        model: Some(turn.model.clone()),
        incomplete: true,
        error: Some(format!("se alcanzó el límite de {MAX_STEPS} pasos en una sola respuesta")),
        tool_calls: vec![],
        recalled,
        compaction: None,
    };
    persist(&mut turn, &message);
    send(&tx, ChatStreamEvent::Done { message }).await;
}

fn deny(call: &mut ToolCallRecord, by: DecisionBy, reason: impl Into<String>) {
    let prev = call.decision.take();
    call.decision = Some(ToolDecision {
        approved: false,
        by,
        reason: reason.into(),
        rule: prev.as_ref().and_then(|d| d.rule.clone()),
        risk: prev.and_then(|d| d.risk),
    });
}

/// Evalúa un comando con el juez y la política (también lo usa "Probar").
pub async fn evaluate(
    http: &reqwest::Client,
    settings: &ToolSettings,
    decision_provider: Option<&ProviderConfig>,
    command: &str,
    cwd: &str,
    user_request: Option<&str>,
) -> (decisions::Verdict, Option<&'static str>, Option<ceci_protocol::RiskAssessment>, Option<String>) {
    let rule = decisions::hard_rule(command);
    let mut error = None;
    let mut risk = None;
    // No gastamos una consulta si ya sabemos que hay que preguntar.
    if settings.trust_level > 0 && rule.is_none() {
        if let (Some(provider), Some(model)) = (decision_provider, settings.decision_model.as_deref()) {
            match decisions::assess(http, provider, model, command, cwd, user_request).await {
                Ok(r) => risk = Some(r),
                Err(e) => {
                    tracing::warn!("juez de comandos: {e:#}");
                    error = Some(format!("{e:#}"));
                }
            }
        }
    }
    let verdict = decisions::decide(settings.trust_level, rule, risk.as_ref(), decisions::obviously_read_only(command));
    (verdict, rule, risk, error)
}

async fn handle_call(turn: &Turn, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    if tx.is_closed() {
        deny(call, DecisionBy::Cancelled, "respuesta cancelada");
        return;
    }
    if matches!(call.name.as_str(), "remember" | "recall" | "forget") {
        return memory_call(turn, call, tx).await;
    }
    let settings = match (call.name.as_str(), turn.tools.as_ref()) {
        ("run_command", Some(s)) => s,
        ("run_command", None) => {
            deny(call, DecisionBy::Invalid, "los comandos están desactivados");
            send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
            return;
        }
        _ => {
            deny(call, DecisionBy::Invalid, format!("herramienta desconocida: {}", call.name));
            send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
            return;
        }
    };
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let Some(command) = args.get("command").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()) else {
        deny(call, DecisionBy::Invalid, "falta el comando (argumento `command`)");
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
        return;
    };
    call.command = Some(command.to_string());
    let cwd = match exec::resolve_cwd(args.get("cwd").and_then(Value::as_str), settings.default_cwd.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            deny(call, DecisionBy::Invalid, format!("{e:#}"));
            send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
            return;
        }
    };
    call.cwd = Some(cwd.display().to_string());
    // Mostrar el pedido mientras el juez evalúa.
    call.decision = Some(ToolDecision {
        approved: false,
        by: DecisionBy::Pending,
        reason: "evaluando…".into(),
        rule: None,
        risk: None,
    });
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;

    let cwd_str = cwd.display().to_string();
    let (verdict, rule, risk, error) = evaluate(
        &turn.http,
        settings,
        turn.decision_provider.as_ref(),
        command,
        &cwd_str,
        Some(&turn.user_request),
    )
    .await;
    let mut reason = verdict.reason;
    if let Some(e) = error {
        reason = format!("{reason} (el juez falló: {e})");
    }
    call.decision = Some(ToolDecision {
        approved: verdict.auto_approve,
        by: if verdict.auto_approve { DecisionBy::Auto } else { DecisionBy::Pending },
        reason,
        rule: rule.map(str::to_string),
        risk,
    });

    if !verdict.auto_approve {
        let approval_id = format!("{}-{}", chats::new_id(), call.id.chars().filter(char::is_ascii_alphanumeric).collect::<String>());
        let (otx, orx) = oneshot::channel();
        turn.approvals.lock().unwrap().insert(approval_id.clone(), otx);
        send(tx, ChatStreamEvent::ApprovalRequired { approval_id: approval_id.clone(), call: call.clone() }).await;
        enum Answer {
            User(bool),
            Timeout,
            Cancelled,
        }
        let answer = tokio::select! {
            a = orx => a.map_or(Answer::Cancelled, Answer::User),
            _ = tx.closed() => Answer::Cancelled,
            _ = tokio::time::sleep(APPROVAL_TIMEOUT) => Answer::Timeout,
        };
        turn.approvals.lock().unwrap().remove(&approval_id);
        let d = call.decision.as_mut().unwrap();
        match answer {
            Answer::User(true) => {
                d.approved = true;
                d.by = DecisionBy::User;
            }
            Answer::User(false) => {
                d.by = DecisionBy::User;
                d.reason = "rechazado por el usuario".into();
            }
            Answer::Timeout => {
                d.by = DecisionBy::Timeout;
                d.reason = "nadie lo aprobó a tiempo".into();
            }
            Answer::Cancelled => {
                d.by = DecisionBy::Cancelled;
                d.reason = "respuesta cancelada".into();
            }
        }
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
        if !call.decision.as_ref().unwrap().approved {
            return;
        }
    } else {
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
    }

    let timeout = args
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .unwrap_or(settings.timeout_secs)
        .clamp(1, 600);
    tracing::info!("ejecutando ({}): {command}", call.decision.as_ref().map_or("?", |d| if d.by == DecisionBy::Auto { "auto" } else { "usuario" }));
    let result: CommandResult = exec::run(command, &cwd, Duration::from_secs(timeout), tx.closed()).await;
    call.result = Some(result);
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

/// Herramientas de memoria: no tocan el sistema, así que no piden aprobación.
async fn memory_call(turn: &Turn, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    let Some(m) = turn.memory.as_ref() else {
        deny(call, DecisionBy::Invalid, "la memoria está desactivada");
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
        return;
    };
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let arg = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    call.decision = Some(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta de memoria".into(),
        rule: None,
        risk: None,
    });
    let output: anyhow::Result<String> = match call.name.as_str() {
        "remember" => match arg("text") {
            None => Err(anyhow!("falta el texto (argumento `text`)")),
            Some(text) => m.store.add(&m.embedder, &text, MemorySource::Agent).await.map(|saved| match saved {
                memory::Saved::New(item) => format!("Saved memory [{}].", item.id),
                memory::Saved::Replaced(item, old) => {
                    format!("Updated memory [{}] (it replaced a very similar one: \"{old}\").", item.id)
                }
            }),
        },
        "recall" => match arg("query") {
            None => Err(anyhow!("falta la búsqueda (argumento `query`)")),
            Some(q) => {
                let limit = args.get("limit").and_then(Value::as_u64).map_or(m.settings.recall_k, |l| l as usize).clamp(1, 20);
                // Búsqueda explícita: umbral más bajo que el automático.
                let min = (m.settings.min_score - 0.05).max(0.0);
                m.store.search(&m.embedder, &q, limit, min).await.map(|hits| {
                    if hits.is_empty() {
                        "No relevant memories found.".to_string()
                    } else {
                        hits.iter().map(|h| format!("- [{}] ({:.2}) {}", h.id, h.score, h.text)).collect::<Vec<_>>().join("\n")
                    }
                })
            }
        },
        _ => match arg("id") {
            None => Err(anyhow!("falta el id (argumento `id`)")),
            Some(id) => m.store.delete(&id).await.map(|r| match r {
                Some(item) => format!("Forgot memory [{id}]: \"{}\".", item.text),
                None => format!("There is no memory with id [{id}]."),
            }),
        },
    };
    call.output = Some(output.unwrap_or_else(|e| format!("Error: {e:#}")));
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

/// Responde una aprobación pendiente. `Err` si no existe (ya respondida o vencida).
pub fn answer(approvals: &Approvals, id: &str, approve: bool) -> anyhow::Result<()> {
    let sender = approvals.lock().unwrap().remove(id).ok_or_else(|| anyhow!("no hay ninguna aprobación pendiente con ese id"))?;
    sender.send(approve).map_err(|_| anyhow!("la respuesta ya no está esperando"))
}
