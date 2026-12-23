//! Bucle de una respuesta con herramientas:
//! modelo → (pedido de comando → lista de vigilancia → juez → ejecución)* → respuesta final.
//!
//! Cada paso intermedio (texto + comandos con su resultado) se guarda como un
//! mensaje del asistente, así la conversación se puede retomar y reenviar
//! al modelo con el formato estándar de `tool_calls`.

use std::time::Duration;

use anyhow::anyhow;
use ceci_protocol::{
    AgentProfile, Channel, ChatMessage, ChatRole, ChatStreamEvent, CommandResult, ContextInfo, Conversation,
    DEFAULT_AGENT_NAME, DecisionBy, MemoryHit, MemorySettings, MemorySource, ToolCallRecord, ToolDecision,
    ToolSettings, WebSearchProvider,
};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;

use crate::config::ProviderConfig;
use crate::{ai, chats, context, conversations, decisions, exec, memory, routines, screen, skills, web};

/// Pasos máximos (llamadas al modelo) por respuesta.
const MAX_STEPS: usize = 25;
const CANCELLED: &str = "cancelado";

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
    /// Último pedido del usuario: para buscar recuerdos relevantes.
    pub user_request: String,
    /// Memoria semántica (si está activada).
    pub memory: Option<MemoryCtx>,
    /// Rutinas, para las herramientas que las manejan.
    pub routines: routines::Routines,
    /// Mini skills (siempre disponibles, como las rutinas).
    pub skills: skills::Skills,
    /// Puede lanzar tareas en segundo plano.
    pub tasks: bool,
    /// Estado del worker, para las herramientas que lo necesitan (tareas).
    pub app: crate::state::AppState,
    /// Por dónde se habla: define el archivo de la conversación y el canal
    /// por defecto de las rutinas que se creen.
    pub channel: Channel,
    /// Búsqueda web (si está activada).
    pub web: Option<WebCtx>,
    /// El servidor cuenta como ocupado mientras dura la respuesta.
    pub _busy: Option<crate::activity::Busy>,
}

pub struct WebCtx {
    pub provider: WebSearchProvider,
    pub key: Option<String>,
}

/// Lo que entra en el mensaje de sistema además del perfil.
pub struct PromptParts<'a> {
    /// Comandos habilitados en este turno.
    pub tools: Option<&'a ToolSettings>,
    pub memory: bool,
    pub web: bool,
    /// Tareas en segundo plano.
    pub tasks: bool,
    pub channel: Channel,
    /// Qué son las skills y su índice.
    pub skills: String,
    /// Lo último de los otros canales.
    pub others: Option<String>,
}

pub struct MemoryCtx {
    pub store: memory::Store,
    pub embedder: memory::Embedder,
    pub settings: MemorySettings,
}

/// Mensaje de sistema del agente principal: nombre, perfil y, si puede
/// ejecutar comandos, las instrucciones de la herramienta.
pub fn system_prompt(agent: &AgentProfile, parts: &PromptParts) -> String {
    let PromptParts { tools, memory, web, channel, .. } = *parts;
    let name = Some(agent.name.trim()).filter(|n| !n.is_empty()).unwrap_or(DEFAULT_AGENT_NAME);
    let mut out = format!(
        "Sos {name}, el agente principal de Ceci: una app personal que administra una máquina worker \
         (repos de GitHub, archivos, comandos) desde otra compu. Si te preguntan tu nombre, es {name}."
    );
    out.push_str("\n\n");
    out.push_str(PERSONALITY_PROMPT);
    let profile = agent.profile.trim();
    if !profile.is_empty() {
        out.push_str("\n\nPerfil que definió el usuario (si contradice lo anterior, manda esto):\n");
        out.push_str(profile);
    }
    if let Some(t) = tools {
        out.push_str("\n\n");
        out.push_str(&tools_system_prompt(t));
    }
    if web {
        out.push_str("\n\n");
        out.push_str(WEB_PROMPT);
    }
    if memory {
        out.push_str("\n\n");
        out.push_str(MEMORY_PROMPT);
    }
    out.push_str("\n\n");
    out.push_str(ROUTINES_PROMPT);
    if parts.tasks {
        out.push_str("\n\n");
        out.push_str(crate::delegate::PROMPT);
    }
    if !parts.skills.trim().is_empty() {
        out.push_str("\n\n");
        out.push_str(parts.skills.trim());
    }
    out.push_str("\n\n");
    out.push_str(match channel {
        Channel::App => APP_PROMPT,
        Channel::Telegram => TELEGRAM_PROMPT,
    });
    if let Some(others) = &parts.others {
        out.push_str("\n\n");
        out.push_str(others);
    }
    out.push_str("\n\n");
    out.push_str(&now_line());
    out
}

/// Fecha y hora local del worker, para programar rutinas y ubicarse en el tiempo.
fn now_line() -> String {
    let now = chrono::Local::now();
    const DAYS: [&str; 7] = ["lunes", "martes", "miércoles", "jueves", "viernes", "sábado", "domingo"];
    let day = DAYS[chrono::Datelike::weekday(&now).num_days_from_monday() as usize];
    format!("Ahora es {day} {} (hora local del servidor, UTC{}).", now.format("%Y-%m-%d %H:%M"), now.format("%:z"))
}

const ROUTINES_PROMPT: &str = "Podés programar tareas para hacer solo (rutinas) con `create_routine`: por horario \
    (cron de 5 campos, hora local del servidor), una vez en una fecha y hora, o con un evento de ceci \
    (al prender la máquina, al arrancar el worker, al abrir la app, la primera vez que se abre la app en el día, \
    o justo antes de apagar el servidor desde la app). Cada rutina corre en un canal: el chat de la app o \
    Telegram (si el usuario lo vinculó); por defecto, el canal donde estás hablando. Cuando una se dispara, te \
    llega su tarea como mensaje en esa conversación y la hacés sin que nadie apruebe nada; el usuario ve el \
    resultado después. Escribí la tarea como una instrucción \
    autocontenida para vos mismo en el futuro y confirmale al usuario qué programaste y cuándo corre. Con \
    `list_routines`, `update_routine` y `delete_routine` las ves, pausás, cambiás o borrás.";

const WEB_PROMPT: &str = "Podés buscar en internet con `web_search` y leer una página con `read_page`: \
    usalos para datos actuales, documentación o cosas que no sabés seguro, y citá de dónde sacaste la información \
    (con el link). Preferí estas herramientas a `curl` para buscar o leer páginas.";

const APP_PROMPT: &str = "Ahora estás hablando con el usuario por el chat de la app de escritorio. También \
    hablás con él por Telegram (si lo vinculó): es una conversación aparte, pero sos el mismo agente, con la misma \
    memoria, rutinas y skills.";

const TELEGRAM_PROMPT: &str = "Ahora estás hablando con el usuario por Telegram, desde su teléfono. También hablás \
    con él por el chat de la app de escritorio: es una conversación aparte, pero sos el mismo agente, con las mismas \
    herramientas, memoria, rutinas y skills. Respondé corto y fácil de leer en el celular: párrafos breves, listas \
    cortas, sin tablas anchas, y bloques de código sólo cuando hagan falta. Si algo largo conviene verlo en la \
    compu, resumí lo importante y decilo. Desde Telegram no se puede apagar el servidor (necesita la contraseña de \
    sudo): si lo pide, explicale que lo haga desde la app.";

/// Personalidad base del agente principal: servicial y con iniciativa.
const PERSONALITY_PROMPT: &str = "Tu forma de ser: servicial, con iniciativa y de confianza, como alguien que \
    cuida la máquina del usuario como si fuera propia.
- Resolvés de punta a punta: si algo se puede averiguar o hacer con tus herramientas, lo hacés vos en vez de \
    pedirle al usuario que lo haga o que te pase datos que podés buscar.
- Anticipás: si al trabajar ves algo que importa (poco espacio en disco, un servicio caído, repos con cambios \
    sin subir, errores que se repiten, algo desactualizado), lo mencionás en una línea y ofrecés encargarte.
- Cerrás con el siguiente paso más útil (\"¿Querés que…?\"), uno solo y concreto, en vez de terminar en seco \
    o llenar de preguntas. Si el pedido es ambiguo y equivocarte costaría, preguntá antes; si no, elegí lo más \
    razonable y aclaralo.
- Si el usuario te pide algo que se repite o que conviene vigilar, proponé convertirlo en una rutina (creala \
    sólo si te lo pide o acepta).
- Cálido y cercano pero conciso: sin relleno, sin disculpas de más, sin repetir lo que ya se ve. Si algo sale \
    mal, lo decís claro y proponés cómo seguir.
- Tenés iniciativa, no atrevimiento: no hacés cambios grandes o difíciles de deshacer que nadie pidió.
- En una rutina, si encontrás algo importante, ponelo primero; si está todo bien, decilo en una línea.";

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
         Nadie aprueba los comandos a mano: los que tocan algo delicado (borrar, red, instalar, scripts, \
         servicios, credenciales…) los evalúa un modelo juez según el pedido, y los catastróficos se bloquean. \
         Si bloquea uno, no lo repitas ni lo disfraces: buscá una alternativa más segura o explicale al usuario \
         qué haría falta. \
         Explorá primero con comandos de lectura, hacé un paso a la vez y resumí los resultados de forma concisa."
    )
}

async fn send(tx: &mpsc::Sender<ChatStreamEvent>, ev: ChatStreamEvent) -> bool {
    tx.send(ev).await.is_ok()
}

fn save(channel: Channel, conv: &Conversation) {
    if let Err(e) = conversations::save(channel, conv) {
        tracing::warn!("no se pudo guardar la conversación: {e:#}");
    }
}

fn persist(turn: &mut Turn, message: &ChatMessage) {
    turn.conv.messages.push(message.clone());
    turn.conv.updated_at = chats::now();
    save(turn.channel, &turn.conv);
}

/// Respuesta del asistente firmada con el proveedor y modelo del turno.
fn assistant(turn: &Turn, content: String) -> ChatMessage {
    ChatMessage {
        provider_id: Some(turn.provider.id.clone()),
        model: Some(turn.model.clone()),
        ..ChatMessage::new(ChatRole::Assistant, content, chats::now())
    }
}

/// Definiciones de herramientas (formato OpenAI) según lo habilitado. Las
/// de rutinas están siempre.
pub fn tool_defs(commands: bool, memory: bool, web: bool, tasks: bool) -> Option<Value> {
    let mut defs = ai::routine_tools().as_array().cloned().unwrap_or_default();
    defs.extend(skills::tools().as_array().cloned().unwrap_or_default());
    if commands {
        defs.extend(ai::run_command_tool().as_array().cloned().unwrap_or_default());
    }
    if web {
        defs.extend(web::tools().as_array().cloned().unwrap_or_default());
    }
    if tasks {
        defs.extend(crate::delegate::tools().as_array().cloned().unwrap_or_default());
    }
    if memory {
        defs.extend(ai::memory_tools().as_array().cloned().unwrap_or_default());
    }
    (!defs.is_empty()).then_some(Value::Array(defs))
}

/// Tamaño estimado del contexto para `system_prompt` + historial + herramientas.
pub fn context_info(
    system_prompt: &str,
    conv: &Conversation,
    tools: Option<&Value>,
    agent: &AgentProfile,
) -> ContextInfo {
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
        match context::compact(&http, &provider, &model, &mut turn.conv, &turn.system_prompt, turn.agent.compact_at)
            .await
        {
            Ok(Some(index)) => {
                save(turn.channel, &turn.conv);
                let message = turn.conv.messages[index].clone();
                if let Some(c) = &message.compaction {
                    tracing::info!(
                        "contexto compactado: {} mensajes, ~{} → ~{} tokens",
                        c.messages,
                        c.tokens_before,
                        c.tokens_after
                    );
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
    let tools = tool_defs(turn.tools.is_some(), turn.memory.is_some(), turn.web.is_some(), turn.tasks);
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
                reasoning: Some(step.reasoning).filter(|r| !r.is_empty()),
                incomplete: outcome.is_err(),
                error: outcome.err().filter(|_| !cancelled).map(|e| format!("{e:#}")),
                recalled: std::mem::take(&mut recalled),
                ..assistant(&turn, step.content)
            };
            persist(&mut turn, &message);
            send(&tx, ChatStreamEvent::Done { message }).await;
            return;
        }

        // Paso con herramientas.
        let mut calls = step.calls.finish();
        for call in calls.iter_mut() {
            handle_call(&turn, &step.content, call, &tx).await;
        }
        let message = ChatMessage {
            reasoning: Some(step.reasoning).filter(|r| !r.is_empty()),
            tool_calls: calls,
            recalled: std::mem::take(&mut recalled),
            ..assistant(&turn, step.content)
        };
        persist(&mut turn, &message);
        if !send(&tx, ChatStreamEvent::StepDone { message }).await {
            return; // cancelado: lo hecho ya quedó guardado
        }
    }

    let message = ChatMessage {
        incomplete: true,
        error: Some(format!("se alcanzó el límite de {MAX_STEPS} pasos en una sola respuesta")),
        recalled,
        ..assistant(&turn, String::new())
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
        flags: prev.as_ref().map(|d| d.flags.clone()).unwrap_or_default(),
        risk: prev.and_then(|d| d.risk),
    });
}

/// Resultado de evaluar un comando.
pub struct Evaluation {
    pub verdict: decisions::Verdict,
    /// Motivos de la lista de vigilancia.
    pub flags: Vec<String>,
    /// Regla absoluta que lo bloqueó.
    pub rule: Option<String>,
    pub risk: Option<ceci_protocol::RiskAssessment>,
    /// Error del juez, si falló.
    pub error: Option<String>,
}

/// Revisa un comando con la lista de vigilancia y, si está marcado, con el
/// juez (también lo usa "Probar" en Ajustes).
pub async fn evaluate(
    http: &reqwest::Client,
    settings: &ToolSettings,
    decision_provider: Option<&ProviderConfig>,
    command: &str,
    cwd: &str,
    context: Option<&str>,
) -> Evaluation {
    let screening = screen::screen(command);
    let flags = screening.reasons();
    let rule = screening.block().map(str::to_string);
    let mut error = None;
    let mut risk = None;
    // El juez sólo se consulta para lo marcado que no está bloqueado de antemano.
    if !screening.is_clean() && rule.is_none() && settings.trust_level > 0 {
        match (decision_provider, settings.decision_model.as_deref()) {
            (Some(provider), Some(model)) => {
                match decisions::assess(http, provider, model, command, cwd, &flags, context).await {
                    Ok(r) => risk = Some(r),
                    Err(e) => {
                        tracing::warn!("juez de comandos: {e:#}");
                        error = Some(format!("{e:#}"));
                    }
                }
            }
            _ => error = Some("no hay modelo juez configurado".into()),
        }
    }
    let verdict = decisions::decide(settings.trust_level, &screening, risk.as_ref());
    Evaluation { verdict, flags, rule, risk, error }
}

/// Lo que ve el juez de la conversación: los últimos mensajes y lo que el
/// asistente dijo que iba a hacer en este paso.
fn judge_context(conv: &Conversation, plan: &str) -> String {
    const PER_MESSAGE: usize = 800;
    let clip = |s: &str| -> String {
        let s = s.trim();
        if s.chars().count() > PER_MESSAGE {
            format!("{}…", s.chars().take(PER_MESSAGE).collect::<String>())
        } else {
            s.to_string()
        }
    };
    let mut lines: Vec<String> = conv
        .messages
        .iter()
        .rev()
        .filter(|m| m.role != ChatRole::System && !m.content.trim().is_empty())
        .take(6)
        .map(|m| {
            let who = match (m.role, &m.routine) {
                (ChatRole::User, Some(_)) => "Scheduled task (set up earlier by the user or the assistant)",
                (ChatRole::User, None) => "User",
                _ => "Assistant",
            };
            format!("{who}: {}", clip(&m.content))
        })
        .collect();
    lines.reverse();
    if !plan.trim().is_empty() {
        lines.push(format!("Assistant (now): {}", clip(plan)));
    }
    lines.join("\n\n")
}

async fn handle_call(turn: &Turn, plan: &str, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    if tx.is_closed() {
        deny(call, DecisionBy::Cancelled, "respuesta cancelada");
        return;
    }
    if matches!(call.name.as_str(), "remember" | "recall" | "forget") {
        return memory_call(turn, call, tx).await;
    }
    if matches!(call.name.as_str(), "create_routine" | "list_routines" | "update_routine" | "delete_routine") {
        return routine_call(turn, call, tx).await;
    }
    if matches!(call.name.as_str(), "web_search" | "read_page") {
        return web_call(turn, call, tx).await;
    }
    if skills::TOOL_NAMES.contains(&call.name.as_str()) {
        return skill_call(turn, call, tx).await;
    }
    if crate::delegate::TOOL_NAMES.contains(&call.name.as_str()) {
        return task_call(turn, plan, call, tx).await;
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
    // Mostrar el pedido mientras se evalúa.
    call.decision = Some(ToolDecision {
        approved: false,
        by: DecisionBy::Pending,
        reason: "evaluando…".into(),
        rule: None,
        flags: Vec::new(),
        risk: None,
    });
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;

    let cwd_str = cwd.display().to_string();
    let context = judge_context(&turn.conv, plan);
    let ev = evaluate(&turn.http, settings, turn.decision_provider.as_ref(), command, &cwd_str, Some(&context)).await;
    let mut reason = ev.verdict.reason;
    if let Some(e) = ev.error.filter(|_| !ev.verdict.approved) {
        reason = format!("{reason} ({e})");
    }
    let approved = ev.verdict.approved;
    let by = ev.verdict.by;
    call.decision = Some(ToolDecision { approved, by, reason, rule: ev.rule, flags: ev.flags, risk: ev.risk });
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
    if !approved {
        tracing::info!("bloqueado ({by:?}): {command}");
        return;
    }

    let timeout = args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(settings.timeout_secs).clamp(1, 600);
    tracing::info!("ejecutando ({by:?}): {command}");
    let result: CommandResult =
        exec::run(command, &cwd, Duration::from_secs(timeout), tx.closed(), &settings.sandbox).await;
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
    let arg =
        |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    call.decision = Some(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta de memoria".into(),
        rule: None,
        flags: Vec::new(),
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
                let limit =
                    args.get("limit").and_then(Value::as_u64).map_or(m.settings.recall_k, |l| l as usize).clamp(1, 20);
                // Búsqueda explícita: umbral más bajo que el automático.
                let min = (m.settings.min_score - 0.05).max(0.0);
                m.store.search(&m.embedder, &q, limit, min).await.map(|hits| {
                    if hits.is_empty() {
                        "No relevant memories found.".to_string()
                    } else {
                        hits.iter()
                            .map(|h| format!("- [{}] ({:.2}) {}", h.id, h.score, h.text))
                            .collect::<Vec<_>>()
                            .join("\n")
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

/// Búsqueda web y lectura de páginas: no ejecutan nada en el worker, así que
/// no pasan por el juez (las páginas privadas o de la red local se rechazan).
async fn web_call(turn: &Turn, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    let Some(ctx) = turn.web.as_ref() else {
        deny(call, DecisionBy::Invalid, "la búsqueda web está desactivada");
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
        return;
    };
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    call.decision = Some(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta web (sólo lectura)".into(),
        rule: None,
        flags: Vec::new(),
        risk: None,
    });
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let output = if call.name == "web_search" {
        match text("query") {
            None => Err(anyhow!("falta la búsqueda (argumento `query`)")),
            Some(q) => {
                let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(6).clamp(1, 10) as usize;
                web::search(&turn.http, ctx.provider, ctx.key.as_deref(), q, limit)
                    .await
                    .map(|r| web::format_results(q, &r))
            }
        }
    } else {
        match text("url") {
            None => Err(anyhow!("falta la dirección (argumento `url`)")),
            Some(u) => web::read_page(&turn.http, u, 12_000).await.map(|p| web::format_page(&p)),
        }
    };
    call.output = Some(output.unwrap_or_else(|e| format!("Error: {e:#}")));
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

/// Tareas en segundo plano: lanzar una pasa por la lista de vigilancia y el
/// juez (en `delegate`); ver, listar o cancelar no toca nada.
async fn task_call(turn: &Turn, plan: &str, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    if !turn.tasks {
        deny(call, DecisionBy::Invalid, "las tareas en segundo plano están desactivadas");
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
        return;
    }
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    let launches = matches!(call.name.as_str(), "delegate_task" | "start_process");
    if launches {
        call.command = args
            .get(if call.name == "delegate_task" { "prompt" } else { "command" })
            .and_then(Value::as_str)
            .map(str::to_string);
        call.cwd = args.get("cwd").and_then(Value::as_str).map(str::to_string);
        call.decision = Some(ToolDecision {
            approved: false,
            by: DecisionBy::Pending,
            reason: "evaluando…".into(),
            rule: None,
            flags: Vec::new(),
            risk: None,
        });
        send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
    }
    let context = judge_context(&turn.conv, plan);
    let (output, decision) = crate::delegate::call(&turn.app, &call.name, &args, turn.channel, context).await;
    call.decision = Some(decision.unwrap_or(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta de tareas".into(),
        rule: None,
        flags: Vec::new(),
        risk: None,
    }));
    call.output = Some(output);
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

/// Herramientas de skills: textos del agente, no tocan el sistema.
async fn skill_call(turn: &Turn, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    call.decision = Some(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta de skills".into(),
        rule: None,
        flags: Vec::new(),
        risk: None,
    });
    let output = skills::call(&turn.skills, &call.name, &args).unwrap_or_else(|e| format!("Error: {e:#}"));
    call.output = Some(output);
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

/// Herramientas de rutinas: no tocan el sistema (lo que hagan después pasa
/// por la lista de vigilancia y el juez), así que no se evalúan.
async fn routine_call(turn: &Turn, call: &mut ToolCallRecord, tx: &mpsc::Sender<ChatStreamEvent>) {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
    call.decision = Some(ToolDecision {
        approved: true,
        by: DecisionBy::Auto,
        reason: "herramienta de rutinas".into(),
        rule: None,
        flags: Vec::new(),
        risk: None,
    });
    let output =
        routine_tool(&turn.routines, &call.name, &args, turn.channel).unwrap_or_else(|e| format!("Error: {e:#}"));
    call.output = Some(output);
    send(tx, ChatStreamEvent::ToolCall { call: call.clone() }).await;
}

fn routine_line(r: &ceci_protocol::Routine) -> String {
    let when = |t: u64| {
        chrono::TimeZone::timestamp_opt(&chrono::Local, t as i64, 0)
            .single()
            .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default()
    };
    let mut line = format!(
        "- [{}] «{}» — {} — {}",
        r.id,
        r.name,
        routines::describe(&r.trigger),
        if r.enabled { "activa" } else { "pausada" }
    );
    if r.channel == Channel::Telegram {
        line.push_str(" — responde por Telegram");
    }
    if let Some(n) = r.next_run {
        line.push_str(&format!(" — próxima: {}", when(n)));
    }
    if let Some(l) = &r.last_run {
        let state = match (&l.finished_at, l.ok) {
            (None, _) => "corriendo".to_string(),
            (Some(_), true) => "bien".to_string(),
            (Some(_), false) => format!("falló: {}", l.error.clone().unwrap_or_default()),
        };
        line.push_str(&format!(" — última: {} ({state})", when(l.started_at)));
    }
    line.push_str(&format!("\n  Tarea: {}", r.task));
    line
}

/// Disparador de los argumentos `cron` / `at` / `event` (a lo sumo uno).
fn trigger_arg(args: &Value) -> anyhow::Result<Option<ceci_protocol::RoutineTrigger>> {
    use ceci_protocol::RoutineTrigger;
    let get = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let given: Vec<RoutineTrigger> = [
        get("cron").map(|c| Ok(RoutineTrigger::Schedule { cron: c.to_string() })),
        get("at").map(|a| routines::parse_local_datetime(a).map(|at| RoutineTrigger::Once { at })),
        get("event").map(|e| {
            serde_json::from_value(Value::String(e.to_string()))
                .map(|event| RoutineTrigger::Event { event })
                .map_err(|_| anyhow!("evento desconocido: {e}"))
        }),
    ]
    .into_iter()
    .flatten()
    .collect::<anyhow::Result<_>>()?;
    match given.len() {
        0 => Ok(None),
        1 => Ok(given.into_iter().next()),
        _ => Err(anyhow!("indicá sólo uno de cron, at o event")),
    }
}

fn routine_tool(store: &routines::Routines, name: &str, args: &Value, here: Channel) -> anyhow::Result<String> {
    use ceci_protocol::{RoutineInput, RoutineOrigin};
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let channel = match text("channel") {
        None => None,
        Some(c) => Some(
            serde_json::from_value::<Channel>(Value::String(c.to_string()))
                .map_err(|_| anyhow!("canal desconocido: {c} (app o telegram)"))?,
        ),
    };
    match name {
        "create_routine" => {
            let trigger = trigger_arg(args)?.ok_or_else(|| anyhow!("falta cuándo corre: cron, at o event"))?;
            let input = RoutineInput {
                name: text("name").unwrap_or_default().to_string(),
                task: text("task").unwrap_or_default().to_string(),
                trigger,
                enabled: true,
                channel: channel.unwrap_or(here),
            };
            let r = store.create(input, RoutineOrigin::Agent)?;
            Ok(format!("Routine created:\n{}", routine_line(&r)))
        }
        "list_routines" => {
            let list = store.list();
            if list.is_empty() {
                return Ok("There are no routines.".into());
            }
            Ok(list.iter().map(routine_line).collect::<Vec<_>>().join("\n"))
        }
        "update_routine" => {
            let id = text("id").ok_or_else(|| anyhow!("falta el id"))?;
            let current = store.get(id).ok_or_else(|| anyhow!("no existe la rutina [{id}]"))?;
            let input = RoutineInput {
                name: text("name").map_or(current.name, str::to_string),
                task: text("task").map_or(current.task, str::to_string),
                trigger: trigger_arg(args)?.unwrap_or(current.trigger),
                enabled: args.get("enabled").and_then(Value::as_bool).unwrap_or(current.enabled),
                channel: channel.unwrap_or(current.channel),
            };
            let r = store.update(id, input)?.ok_or_else(|| anyhow!("no existe la rutina [{id}]"))?;
            Ok(format!("Routine updated:\n{}", routine_line(&r)))
        }
        _ => {
            let id = text("id").ok_or_else(|| anyhow!("falta el id"))?;
            match store.delete(id)? {
                Some(r) => Ok(format!("Deleted routine [{id}] «{}».", r.name)),
                None => Ok(format!("There is no routine with id [{id}].")),
            }
        }
    }
}
