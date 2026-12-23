//! Armado de un turno del agente principal con la config actual: lo mismo
//! en todos los canales (herramientas, memoria, web, rutinas, skills), más
//! la nota del canal y lo último de los otros canales.

use ceci_protocol::{AgentProfile, Channel, ContextInfo, Conversation};

use crate::agent::{self, MemoryCtx, PromptParts, WebCtx};
use crate::config::{AiConfig, ProviderConfig};
use crate::routes::memory::memory_ctx;
use crate::state::AppState;
use crate::{conversations, skills};

/// Lo que puede usar el agente en un turno y su mensaje de sistema.
pub struct Setup {
    pub tools: Option<ceci_protocol::ToolSettings>,
    pub tasks: bool,
    pub memory: Option<MemoryCtx>,
    pub web: Option<WebCtx>,
    pub system_prompt: String,
}

/// Herramientas y mensaje de sistema para un canal.
pub fn setup(st: &AppState, ai: &AiConfig, allow_tools: bool, channel: Channel) -> Setup {
    let tools = Some(ai.tools.clone()).filter(|t| allow_tools && t.enabled);
    let memory = memory_ctx(st, ai);
    let w = &ai.tools.web;
    let web = (w.enabled && (!w.provider.needs_key() || ai.web_key(w.provider).is_some()))
        .then(|| WebCtx { provider: w.provider, key: ai.web_key(w.provider) });
    let tasks = tools.is_some() && ai.tools.tasks.enabled;
    let system_prompt = agent::system_prompt(
        &ai.agent,
        &PromptParts {
            tools: tools.as_ref(),
            memory: memory.is_some(),
            web: web.is_some(),
            tasks,
            channel,
            skills: skills::prompt(&st.skills),
            others: conversations::other_channels(channel),
        },
    );
    Setup { tools, tasks, memory, web, system_prompt }
}

/// Tamaño estimado del contexto de la conversación de un canal.
pub fn context_info(st: &AppState, channel: Channel, conv: &Conversation) -> (ContextInfo, String, AgentProfile) {
    let ai = st.config.read().unwrap().ai.clone();
    let s = setup(st, &ai, true, channel);
    let defs = agent::tool_defs(s.tools.is_some(), s.memory.is_some(), s.web.is_some(), s.tasks);
    (agent::context_info(&s.system_prompt, conv, defs.as_ref(), &ai.agent), s.system_prompt, ai.agent)
}

/// Turno del agente sobre `conv` (que ya termina con el pedido).
pub fn build(
    st: &AppState,
    conv: Conversation,
    provider: ProviderConfig,
    model: String,
    temperature: Option<f32>,
    allow_tools: bool,
    channel: Channel,
) -> agent::Turn {
    let ai = st.config.read().unwrap().ai.clone();
    let Setup { tools, tasks, memory, web, system_prompt } = setup(st, &ai, allow_tools, channel);
    let decision_provider = ai.tools.decision_provider_id.as_deref().and_then(|id| ai.provider(id)).cloned();
    let user_request = conv.messages.last().map(|m| m.content.clone()).unwrap_or_default();
    agent::Turn {
        http: st.http.clone(),
        provider,
        model,
        temperature,
        system_prompt,
        conv,
        agent: ai.agent.clone(),
        tools,
        decision_provider,
        user_request,
        memory,
        routines: st.routines.clone(),
        skills: st.skills.clone(),
        tasks,
        app: st.clone(),
        channel,
        web,
        _busy: Some(st.activity.busy()),
    }
}
