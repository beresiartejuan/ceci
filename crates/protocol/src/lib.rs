//! Protocolo compartido entre `ceci-worker` y el cliente Tauri.
//!
//! Todo lo que viaja por la red está definido acá, así el compilador
//! garantiza que ambos lados hablan el mismo idioma. Los nombres se
//! serializan en camelCase para que el frontend (TypeScript) los use tal cual.

use serde::{Deserialize, Serialize};

/// Puerto por defecto donde escucha el worker.
pub const DEFAULT_PORT: u16 = 7878;

// ---------------------------------------------------------------- estado

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStatus {
    pub hostname: String,
    pub version: String,
    pub github_root: Option<String>,
    pub root_exists: bool,
    pub git_version: Option<String>,
    pub gh: GhStatus,
    pub disk: Option<DiskInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub logged_in: bool,
    pub account: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

// ---------------------------------------------------------------- config

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerConfig {
    /// Carpeta raíz con la estructura `{root}/{owner}/{repo}`.
    pub github_root: Option<String>,
}

// ---------------------------------------------------------------- repos locales

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalRepo {
    pub owner: String,
    pub name: String,
    pub path: String,
    /// Espacio real en disco (como `du`), incluyendo `.git`.
    pub size_bytes: u64,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// Cantidad de archivos modificados / sin trackear.
    pub changed_files: u32,
    pub remote_url: Option<String>,
    pub head: Option<CommitInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    /// ISO 8601
    pub date: String,
}

// ---------------------------------------------------------------- repos en GitHub

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRepo {
    pub owner: String,
    pub name: String,
    pub description: Option<String>,
    pub is_private: bool,
    pub is_fork: bool,
    pub is_archived: bool,
    /// Tamaño reportado por GitHub, en KB.
    pub disk_usage_kb: u64,
    pub updated_at: Option<String>,
    pub url: String,
    pub language: Option<String>,
    /// Ya existe en `{root}/{owner}/{name}` en el worker.
    pub cloned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoRef {
    pub owner: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenLogin {
    pub token: String,
}

// ---------------------------------------------------------------- jobs

/// Operación larga ejecutándose en el worker (clone, pull, login...).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u64,
    pub kind: JobKind,
    pub state: JobState,
    /// Últimas líneas de salida del proceso.
    pub log: Vec<String>,
    /// Último porcentaje de progreso detectado (0-100).
    pub progress: Option<u8>,
    /// Sólo para logins: código que hay que ingresar en GitHub.
    pub device_code: Option<DeviceCode>,
    pub started_at: u64,
    pub finished_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobKind {
    Clone { owner: String, name: String },
    Pull { owner: String, name: String },
    Login,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum JobState {
    Running,
    Succeeded,
    Failed { error: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCode {
    pub code: String,
    pub url: String,
}

// ---------------------------------------------------------------- eventos (SSE)

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum WorkerEvent {
    Job {
        job: Job,
    },
    ReposChanged,
    AuthChanged,
    ConfigChanged,
    /// Se creó, cambió o borró una rutina (o cambió su próxima ejecución).
    RoutinesChanged,
    /// El chat cambió sin que el cliente lo pidiera (una rutina respondió):
    /// hay que volver a cargarlo.
    ChatChanged,
    /// Una rutina empezó a correr en el chat principal.
    RoutineStarted {
        id: String,
        name: String,
    },
    /// Terminó una rutina (`error` si falló).
    RoutineFinished {
        id: String,
        name: String,
        ok: bool,
        error: Option<String>,
    },
    /// Cambió el estado de Telegram (conexión, vinculación, ajustes).
    TelegramChanged,
    /// Se creó, cambió o borró una skill.
    SkillsChanged,
    /// Cambió una tarea en segundo plano (o la lista): volver a pedirla.
    TasksChanged {
        id: Option<String>,
    },
    /// Cambió un escaneo de seguridad (progreso, fase, resultado): volver a pedirlo.
    SecurityScanChanged {
        id: String,
        status: ScanStatus,
    },
}

// ---------------------------------------------------------------- búsqueda de archivos

/// Carpetas donde el worker permite buscar (y cualquier subcarpeta de ellas).
pub const SEARCH_ROOTS: [&str; 4] = ["/home", "/mnt", "/opt", "/media"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    #[default]
    Any,
    File,
    Dir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchRequest {
    /// Palabras (todas deben aparecer en el nombre, sin importar mayúsculas)
    /// o un glob si contiene `*`, `?` o `[`, por ejemplo `*.pdf`.
    pub query: String,
    /// Carpetas donde buscar; vacío = todas las de `SEARCH_ROOTS`.
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub kind: FileKind,
    #[serde(default)]
    pub include_hidden: bool,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    pub size_bytes: Option<u64>,
    /// Segundos desde epoch.
    pub modified: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSearchResponse {
    pub entries: Vec<FileEntry>,
    /// Se alcanzó el límite de resultados.
    pub truncated: bool,
    /// Se cortó por tiempo.
    pub timed_out: bool,
    /// Entradas recorridas.
    pub scanned: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRootsInfo {
    /// Raíces permitidas que existen en el worker.
    pub roots: Vec<String>,
    pub ignored_dirs: Vec<String>,
}

// ---------------------------------------------------------------- IA (APIs estilo OpenAI)

/// Proveedor tal como lo ve el cliente: la clave nunca sale del worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderInfo {
    pub id: String,
    pub name: String,
    /// Base de la API, por ejemplo `https://openrouter.ai/api/v1`.
    pub base_url: String,
    pub has_api_key: bool,
    /// Si la clave sale de una variable de entorno del worker.
    pub api_key_env: Option<String>,
    pub default_model: Option<String>,
}

/// Alta o edición de un proveedor desde el cliente.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiProviderInput {
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// `None` = no tocar la clave guardada; `Some("")` = borrarla.
    pub api_key: Option<String>,
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettings {
    pub providers: Vec<AiProviderInfo>,
    pub default_provider: Option<String>,
    #[serde(default)]
    pub agent: AgentProfile,
    #[serde(default)]
    pub memory: MemorySettings,
    #[serde(default)]
    pub tools: ToolSettings,
}

pub const DEFAULT_AGENT_NAME: &str = "Ceci";
/// Tope de tokens que recibe el modelo en cada pedido.
pub const DEFAULT_CONTEXT_LIMIT: usize = 400_000;
/// Al pasar este tamaño, el historial viejo se resume (compactación).
pub const DEFAULT_COMPACT_AT: usize = 120_000;

/// Identidad del agente principal: el único chat de Ceci.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProfile {
    #[serde(default = "default_agent_name")]
    pub name: String,
    /// Personalidad, rol e instrucciones: va en el mensaje de sistema.
    #[serde(default)]
    pub profile: String,
    /// Tokens máximos de contexto (estimados) por pedido.
    #[serde(default = "default_context_limit")]
    pub context_limit: usize,
    /// Tamaño de contexto a partir del cual se compacta el historial.
    #[serde(default = "default_compact_at")]
    pub compact_at: usize,
    /// Modelo del agente, el mismo en todos los canales (la app lo cambia al
    /// elegir otro en el chat). Si falta, el modelo por defecto del proveedor
    /// por defecto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

fn default_agent_name() -> String {
    DEFAULT_AGENT_NAME.into()
}

fn default_context_limit() -> usize {
    DEFAULT_CONTEXT_LIMIT
}

fn default_compact_at() -> usize {
    DEFAULT_COMPACT_AT
}

impl Default for AgentProfile {
    fn default() -> Self {
        Self {
            name: default_agent_name(),
            profile: String::new(),
            context_limit: DEFAULT_CONTEXT_LIMIT,
            compact_at: DEFAULT_COMPACT_AT,
            provider_id: None,
            model: None,
        }
    }
}

pub const DEFAULT_EMBEDDING_MODEL: &str = "embeddinggemma:300m";

/// Memoria semántica del agente: recuerdos con embeddings, guardados en el worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySettings {
    #[serde(default)]
    pub enabled: bool,
    /// Proveedor que sirve `/embeddings` (por ejemplo Ollama en el worker).
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default = "default_embedding_model")]
    pub model: String,
    /// Buscar recuerdos relevantes antes de cada respuesta.
    #[serde(default = "yes")]
    pub auto_recall: bool,
    /// Cuántos recuerdos como máximo se le dan al modelo.
    #[serde(default = "default_recall_k")]
    pub recall_k: usize,
    /// Similitud mínima (coseno, 0-1) para considerar relevante un recuerdo.
    #[serde(default = "default_min_score")]
    pub min_score: f32,
}

fn default_embedding_model() -> String {
    DEFAULT_EMBEDDING_MODEL.into()
}
fn yes() -> bool {
    true
}
fn default_recall_k() -> usize {
    5
}
/// Calibrado con embeddinggemma: lo relevante da ~0.3-0.5 contra una
/// consulta y lo que no tiene que ver, menos de ~0.3.
fn default_min_score() -> f32 {
    0.3
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider_id: None,
            model: default_embedding_model(),
            auto_recall: true,
            recall_k: default_recall_k(),
            min_score: default_min_score(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MemorySource {
    /// La guardó el agente con la herramienta `remember`.
    Agent,
    /// La cargaste vos desde Ajustes.
    User,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryItem {
    pub id: String,
    pub text: String,
    pub source: MemorySource,
    pub created_at: u64,
    pub updated_at: u64,
    /// Modelo de embeddings con el que se indexó.
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryHit {
    pub id: String,
    pub text: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMemory {
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemorySearch {
    pub query: String,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReindexResult {
    pub count: usize,
}

/// Pedido de apagado. La contraseña de sudo sólo viaja en este pedido:
/// no se guarda ni se muestra en logs.
#[derive(Clone, Serialize, Deserialize)]
pub struct PowerOff {
    pub password: String,
}

impl std::fmt::Debug for PowerOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PowerOff { password: <oculta> }")
    }
}

/// Niveles de confianza: cuanto más alto, más riesgo le tolera el juez a los
/// comandos marcados por la lista de vigilancia.
pub const TRUST_LEVELS: u8 = 5;

/// Herramientas de la IA (por ahora: ejecutar comandos en el worker).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSettings {
    /// La IA puede pedir ejecutar comandos.
    #[serde(default)]
    pub enabled: bool,
    /// Qué riesgo tolera el juez en los comandos marcados por la lista de
    /// vigilancia: 0 = bloquearlos todos (sin consultar al juez) … 4 = todo lo
    /// que tenga que ver con el pedido. Los comandos sin marcas corren directo.
    #[serde(default = "default_trust")]
    pub trust_level: u8,
    /// Modelo de decisión que evalúa el riesgo de cada comando (por ejemplo
    /// `liquid/d1.3` en OpenRouter, vía su Decisions API).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_model: Option<String>,
    /// Carpeta de trabajo por defecto (si falta, el HOME del worker).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cwd: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    /// Aislamiento y límites de recursos de los comandos.
    #[serde(default)]
    pub sandbox: SandboxSettings,
    /// Búsqueda web y lectura de páginas.
    #[serde(default)]
    pub web: WebSettings,
    /// Tareas en segundo plano y delegación a pi.
    #[serde(default)]
    pub tasks: TaskSettings,
}

/// Dónde busca el agente en internet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebSearchProvider {
    /// Sin clave, a pedido: DuckDuckGo corta las búsquedas automáticas seguidas.
    #[default]
    DuckDuckGo,
    /// Brave Search API (necesita clave).
    Brave,
    /// Tavily (necesita clave).
    Tavily,
}

impl WebSearchProvider {
    pub fn needs_key(self) -> bool {
        !matches!(self, Self::DuckDuckGo)
    }
}

/// Herramientas `web_search` y `read_page` del agente principal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSettings {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub provider: WebSearchProvider,
    /// Hay clave guardada para el proveedor (sólo lectura: la clave nunca viaja al cliente).
    #[serde(default)]
    pub has_key: bool,
}

impl Default for WebSettings {
    fn default() -> Self {
        Self { enabled: true, provider: WebSearchProvider::default(), has_key: false }
    }
}

/// `PUT /api/ai/web`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSettingsInput {
    pub enabled: bool,
    pub provider: WebSearchProvider,
    /// `None` = no tocar la clave; `""` = borrarla.
    #[serde(default)]
    pub api_key: Option<String>,
}

/// `POST /api/ai/web/test`: una búsqueda de prueba.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Cómo corren los comandos de la IA: aislados con bubblewrap y con límites
/// de recursos (cgroups vía `systemd-run --user --scope`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSettings {
    /// Aislar con bubblewrap: el sistema en sólo lectura, `/tmp` propio,
    /// procesos aparte (mueren todos con el comando) y la config de ceci
    /// oculta. El HOME y las carpetas de `writable` quedan con escritura; la
    /// red, disponible.
    #[serde(default = "yes")]
    pub isolate: bool,
    /// Carpetas extra con escritura además del HOME (por ejemplo un disco en `/mnt`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable: Vec<String>,
    /// Servidores DNS de adentro del aislamiento (hasta 3 IPs; por defecto
    /// Quad9, que bloquea dominios de malware). Vacío = los del sistema.
    #[serde(default = "default_dns")]
    pub dns: Vec<String>,
    /// Proxy para los comandos (`http://`, `https://`, `socks5://` o
    /// `socks5h://`): se pasa en `HTTP(S)_PROXY` y `ALL_PROXY`. Lo respetan
    /// curl, wget, pip, npm, git por https, apt…; no es obligatorio para
    /// programas que lo ignoren.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<String>,
    /// Hosts que no pasan por el proxy (`NO_PROXY`).
    #[serde(default = "default_no_proxy")]
    pub no_proxy: String,
    /// Aplicar los límites de memoria, CPU y procesos.
    #[serde(default = "yes")]
    pub limits: bool,
    /// Memoria máxima del comando y todos sus hijos, en MB (sin swap).
    #[serde(default = "default_memory_mb")]
    pub memory_max_mb: u32,
    /// Tope de CPU en % del procesador entero (todos los núcleos).
    #[serde(default = "default_cpu_percent")]
    pub cpu_percent: u8,
    /// Procesos e hilos simultáneos como máximo.
    #[serde(default = "default_tasks_max")]
    pub tasks_max: u32,
}

/// Quad9 (con bloqueo de malware), IPv4 e IPv6.
pub const QUAD9_DNS: [&str; 3] = ["9.9.9.9", "149.112.112.112", "2620:fe::fe"];

fn default_dns() -> Vec<String> {
    QUAD9_DNS.iter().map(|s| s.to_string()).collect()
}
fn default_no_proxy() -> String {
    "localhost,127.0.0.1,::1".into()
}
fn default_memory_mb() -> u32 {
    4096
}
fn default_cpu_percent() -> u8 {
    80
}
fn default_tasks_max() -> u32 {
    1024
}

impl Default for SandboxSettings {
    fn default() -> Self {
        Self {
            isolate: true,
            writable: Vec::new(),
            dns: default_dns(),
            proxy: None,
            no_proxy: default_no_proxy(),
            limits: true,
            memory_max_mb: default_memory_mb(),
            cpu_percent: default_cpu_percent(),
            tasks_max: default_tasks_max(),
        }
    }
}

/// Qué soporta el worker para aislar comandos (`GET /api/ai/sandbox`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatus {
    /// Versión de bubblewrap, si está instalado.
    pub bwrap: Option<String>,
    /// Hay `systemd-run` y un manager de usuario para los límites.
    pub systemd_run: bool,
    /// Núcleos y memoria total del worker (para los controles).
    pub cpus: u32,
    pub memory_total_mb: u64,
    /// Prueba real con la config actual: `None` si anduvo, o el error.
    pub test_error: Option<String>,
    /// Prueba de DNS desde adentro (resolver un dominio): `None` si anduvo.
    pub dns_error: Option<String>,
}

fn default_trust() -> u8 {
    2
}
fn default_timeout() -> u64 {
    60
}

impl Default for ToolSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            trust_level: default_trust(),
            decision_provider_id: None,
            decision_model: None,
            default_cwd: None,
            timeout_secs: default_timeout(),
            sandbox: SandboxSettings::default(),
            web: WebSettings::default(),
            tasks: TaskSettings::default(),
        }
    }
}

/// Evaluación de riesgo de un comando hecha por el modelo de decisión.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskAssessment {
    /// Riesgo esperado, continuo entre 0 (solo lectura) y 3 (peligroso).
    pub score: f32,
    /// Nivel más probable (0-3).
    pub level: u8,
    /// Probabilidad de cada nivel 0-3.
    pub probabilities: Vec<f32>,
    /// Probabilidad de que el comando tenga sentido para el pedido.
    pub on_task: Option<f32>,
    pub model: String,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DecisionBy {
    /// Evaluándose.
    Pending,
    /// No tocó nada de la lista de vigilancia: corrió directo.
    Screen,
    /// Estaba en la lista de vigilancia y lo decidió el juez.
    Judge,
    /// Bloqueado sin consultar al juez: regla absoluta, nivel de confianza 0
    /// o juez no disponible.
    Blocked,
    /// Herramienta interna que no toca el sistema (memoria, rutinas).
    Auto,
    /// Histórico: lo decidía el usuario (chats viejos).
    User,
    /// Histórico: nadie respondía a tiempo (chats viejos).
    Timeout,
    /// Se canceló la respuesta.
    Cancelled,
    /// La llamada era inválida (herramienta desconocida, sin comando...).
    Invalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolDecision {
    pub approved: bool,
    pub by: DecisionBy,
    pub reason: String,
    /// Regla absoluta que lo bloqueó, si hubo (en chats viejos: la regla fija
    /// que obligó a preguntar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    /// Por qué lo marcó la lista de vigilancia (vacío: no tocó nada).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskAssessment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandResult {
    pub exit_code: Option<i32>,
    /// stdout y stderr mezclados, recortados si son muy largos.
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub duration_ms: u64,
}

/// Pedido de herramienta hecho por el modelo, con su decisión y resultado.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    /// Argumentos tal como los mandó el modelo (JSON).
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ToolDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<CommandResult>,
    /// Resultado de herramientas que no son comandos (memoria).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

/// Prueba del juez de comandos (Ajustes → "Probar").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvaluateCommand {
    pub command: String,
    pub request: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandEvaluation {
    pub approved: bool,
    pub by: DecisionBy,
    pub reason: String,
    pub rule: Option<String>,
    pub flags: Vec<String>,
    pub risk: Option<RiskAssessment>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiDefaults {
    pub default_provider: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    /// Razonamiento que algunos modelos exponen (OpenRouter, DeepSeek…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// La respuesta se cortó (cancelada o error a mitad de camino).
    #[serde(default)]
    pub incomplete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Herramientas que pidió el modelo en este paso (con decisión y resultado).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCallRecord>,
    /// Recuerdos que se le dieron al modelo antes de responder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recalled: Vec<MemoryHit>,
    /// Si está, este mensaje (rol `system`) es el resumen de todo lo
    /// anterior: el modelo recibe el resumen y lo que sigue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionInfo>,
    /// Si está, este mensaje (rol `user`) no lo escribió el usuario: es la
    /// tarea de una rutina que se disparó sola.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<RoutineRef>,
    /// Aviso de que terminó una tarea en segundo plano (no lo escribió el usuario).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskRef>,
}

impl ChatMessage {
    /// Mensaje sin metadatos (modelo, herramientas, errores…), que se
    /// completan con la sintaxis de actualización de structs.
    pub fn new(role: ChatRole, content: impl Into<String>, created_at: u64) -> Self {
        Self {
            role,
            content: content.into(),
            reasoning: None,
            created_at,
            provider_id: None,
            model: None,
            incomplete: false,
            error: None,
            tool_calls: Vec::new(),
            recalled: Vec::new(),
            compaction: None,
            routine: None,
            task: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionInfo {
    /// Mensajes que se resumieron en esta compactación.
    pub messages: usize,
    /// Tokens estimados del contexto antes y después de compactar.
    pub tokens_before: usize,
    pub tokens_after: usize,
}

/// Tamaño estimado del contexto del agente principal.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextInfo {
    pub tokens: usize,
    pub limit: usize,
    pub compact_at: usize,
}

/// El chat principal (hay uno solo, guardado en el worker).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    #[serde(default)]
    pub updated_at: u64,
    /// Último proveedor y modelo usados.
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendMessage {
    pub content: String,
    pub provider_id: String,
    pub model: String,
    pub temperature: Option<f32>,
    /// Permitir que la IA ejecute comandos en esta respuesta.
    #[serde(default)]
    pub allow_tools: bool,
}

/// Eventos del stream de una respuesta (SSE desde el worker).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChatStreamEvent {
    Delta {
        content: String,
    },
    Reasoning {
        content: String,
    },
    /// La IA pidió (o se actualizó) una herramienta: decisión, resultado…
    ToolCall {
        call: ToolCallRecord,
    },
    /// Tamaño del contexto que se le manda al modelo en este paso.
    Context {
        info: ContextInfo,
    },
    /// Empezó una compactación del historial.
    Compacting,
    /// El resumen quedó guardado en `index` del historial.
    Compacted {
        index: usize,
        message: ChatMessage,
    },
    /// Recuerdos encontrados para esta respuesta (antes del primer texto).
    Recalled {
        hits: Vec<MemoryHit>,
    },
    /// Terminó un paso intermedio (texto + herramientas); sigue otro.
    StepDone {
        message: ChatMessage,
    },
    Done {
        message: ChatMessage,
    },
    Error {
        error: String,
    },
}

// ---------------------------------------------------------------- rutinas

/// Eventos de ceci que pueden disparar rutinas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppEvent {
    /// Arrancó el worker (al prender el servidor o al reiniciar el worker).
    WorkerStarted,
    /// Se abrió la app de escritorio.
    AppOpened,
    /// Se abrió la app por primera vez en el día.
    FirstOpenOfDay,
    /// Se pidió apagar el servidor desde la app: corre antes de apagar.
    PowerOff,
    /// Se prendió la máquina del servidor: arrancó el worker en los primeros
    /// minutos después del booteo (no cuando sólo se reinicia el worker).
    SystemBoot,
}

impl AppEvent {
    pub const ALL: [AppEvent; 5] =
        [Self::SystemBoot, Self::WorkerStarted, Self::AppOpened, Self::FirstOpenOfDay, Self::PowerOff];

    /// Descripción corta, en español.
    pub fn label(self) -> &'static str {
        match self {
            Self::WorkerStarted => "al arrancar el servidor",
            Self::AppOpened => "cada vez que se abre la app",
            Self::FirstOpenOfDay => "la primera vez que se abre la app en el día",
            Self::PowerOff => "al apagar el servidor desde la app",
            Self::SystemBoot => "al prender la máquina del servidor",
        }
    }
}

/// Cuándo corre una rutina.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoutineTrigger {
    /// Expresión cron de 5 campos (`minuto hora día mes día-de-semana`), en la
    /// hora local del worker. Ej.: `0 9 * * 1-5` = días hábiles a las 9.
    Schedule { cron: String },
    /// Una sola vez, en este momento (segundos Unix); después se desactiva.
    Once { at: u64 },
    /// Cuando pasa un evento de ceci.
    Event { event: AppEvent },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoutineOrigin {
    /// La creó el usuario desde la app.
    #[default]
    User,
    /// La creó el agente (herramienta `create_routine`).
    Agent,
}

/// Por dónde habla el agente principal. Cada canal tiene su conversación
/// (no se mezclan), pero es el mismo agente con las mismas herramientas,
/// memoria, rutinas y skills. También es donde corre una rutina.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    /// El chat de la app.
    #[default]
    App,
    /// La conversación de Telegram (si está vinculado).
    Telegram,
}

impl Channel {
    pub const ALL: [Channel; 2] = [Self::App, Self::Telegram];

    pub fn label(self) -> &'static str {
        match self {
            Self::App => "el chat de la app",
            Self::Telegram => "Telegram",
        }
    }
}

/// Una tarea que el agente principal hace solo, por horario o por evento.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Routine {
    pub id: String,
    pub name: String,
    /// Qué tiene que hacer el agente: le llega como pedido en el chat.
    pub task: String,
    pub trigger: RoutineTrigger,
    pub enabled: bool,
    #[serde(default)]
    pub channel: Channel,
    #[serde(default)]
    pub created_by: RoutineOrigin,
    pub created_at: u64,
    /// Próxima ejecución (segundos Unix), si es por horario o una vez y está activa.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<RoutineRun>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRun {
    pub started_at: u64,
    /// Vacío mientras corre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Alta o edición de una rutina.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineInput {
    pub name: String,
    pub task: String,
    pub trigger: RoutineTrigger,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub channel: Channel,
}

/// Marca en el chat de un mensaje que disparó una rutina.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRef {
    pub id: String,
    pub name: String,
    /// Qué la disparó, legible ("todos los días a las 09:00", "al apagar el servidor"…).
    pub cause: String,
}

/// Vista previa de un disparador (`POST /api/routines/preview`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutinePreview {
    /// Descripción legible ("todos los días a las 09:00").
    pub description: String,
    /// Próximas ejecuciones (segundos Unix; hasta 3). Vacío para eventos.
    pub next: Vec<u64>,
}

/// Respuesta de `POST /api/app/opened`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppOpened {
    /// Es la primera vez que se abre la app hoy (hora local del worker).
    pub first_of_day: bool,
    /// Rutinas que se dispararon.
    pub routines: usize,
}

// ---------------------------------------------------------------- tareas en segundo plano
//
// El agente principal puede dejar trabajo corriendo sin bloquear la
// conversación: delegarle una tarea a un agente de código **pi** o arrancar
// un **proceso** largo. Al lanzarse pasan por la lista de vigilancia y el
// juez; pi corre en una caja más estricta (sólo escribe en la carpeta de la
// tarea, sin credenciales). Al terminar, el agente avisa por el canal desde
// donde se pidió.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    /// Una tarea delegada al agente de código pi.
    #[default]
    Pi,
    /// Un comando de shell largo (build, script, servidor de prueba…).
    Command,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskState {
    #[default]
    Running,
    Done,
    Failed,
    Cancelled,
    /// Se cortó por tiempo.
    TimedOut,
    /// El worker se reinició mientras corría.
    Interrupted,
}

impl TaskState {
    pub fn is_running(self) -> bool {
        self == Self::Running
    }
}

/// Quién lanzó la tarea.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskOrigin {
    #[default]
    Agent,
    User,
}

/// Una tarea en segundo plano.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub kind: TaskKind,
    pub title: String,
    /// Pi: el pedido. Command: el comando.
    pub input: String,
    pub cwd: String,
    /// Canal donde se avisa al terminar.
    pub channel: Channel,
    pub origin: TaskOrigin,
    /// Pi: el modelo con el que corre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub state: TaskState,
    /// Segundos Unix.
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    pub timeout_minutes: u32,
    /// Cómo se decidió lanzarla (lista de vigilancia / juez).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<ToolDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// Pi: su respuesta final. Command: las últimas líneas de la salida.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Si la carpeta es un repo de git: qué cambió (`git status` + `git diff --stat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Pi: herramientas que usó (cantidad) y costo informado, si hay.
    #[serde(default)]
    pub steps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Tamaño del registro en bytes.
    #[serde(default)]
    pub log_bytes: u64,
}

/// Una tarea con el final de su registro (`GET /api/tasks/{id}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDetail {
    pub task: Task,
    pub log: String,
    /// El registro se recortó (se muestra sólo el final).
    pub truncated: bool,
}

/// Lanzar una tarea desde la app (`POST /api/tasks`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInput {
    pub kind: TaskKind,
    pub title: String,
    pub input: String,
    pub cwd: String,
    #[serde(default)]
    pub timeout_minutes: Option<u32>,
}

/// Marca en la conversación del aviso de una tarea terminada.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRef {
    pub id: String,
    pub title: String,
    pub state: TaskState,
}

/// Ajustes de las tareas en segundo plano y de pi (`PUT /api/tasks/settings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSettings {
    /// El agente puede lanzar tareas en segundo plano.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Pi: proveedor de ceci cuya clave usa (tiene que ser OpenRouter). Si
    /// falta, pi usa su propia configuración (`pi` → `/login`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi_provider_id: Option<String>,
    /// Pi: modelo (por ejemplo `anthropic/claude-sonnet-4.5` en OpenRouter).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi_model: Option<String>,
    /// Pi: nivel de razonamiento (`off`, `low`, `medium`, `high`…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi_thinking: Option<String>,
    /// Tareas corriendo a la vez, como máximo.
    #[serde(default = "default_max_running")]
    pub max_running: u8,
    /// Tiempo por defecto y máximo (minutos).
    #[serde(default = "default_task_timeout")]
    pub default_timeout_minutes: u32,
    #[serde(default = "default_task_max_timeout")]
    pub max_timeout_minutes: u32,
    /// Avisar por el canal de origen al terminar.
    #[serde(default = "yes")]
    pub notify: bool,
}

fn default_max_running() -> u8 {
    2
}

fn default_task_timeout() -> u32 {
    60
}

fn default_task_max_timeout() -> u32 {
    240
}

impl Default for TaskSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            pi_provider_id: None,
            pi_model: None,
            pi_thinking: None,
            max_running: default_max_running(),
            default_timeout_minutes: default_task_timeout(),
            max_timeout_minutes: default_task_max_timeout(),
            notify: true,
        }
    }
}

/// Si pi está instalado en el worker (`GET /api/tasks/pi`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PiStatus {
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Listo para correr con la configuración actual (o por qué no).
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

// ---------------------------------------------------------------- skills

/// Quién escribió una skill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SkillOrigin {
    #[default]
    User,
    Agent,
}

/// Mini skill del agente principal: una convención corta escrita en
/// markdown (dónde guardar las notas, en qué formato, con qué comando
/// buscar…) que el agente sigue siempre igual. Las escribe él mismo o el
/// usuario. El agente ve el índice (nombre + cuándo usarla) y lee el
/// contenido cuando le hace falta.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    /// Identificador en kebab-case (`notas`, `agenda`, `gastos`…).
    pub name: String,
    /// Cuándo usarla, en una oración: es lo que ve el agente en el índice.
    pub description: String,
    /// La convención, en markdown.
    pub content: String,
    pub enabled: bool,
    pub created_by: SkillOrigin,
    /// Segundos Unix.
    pub created_at: u64,
    pub updated_at: u64,
    /// Quién la cambió por última vez.
    pub updated_by: SkillOrigin,
}

/// Alta o edición de una skill (`POST /api/skills`, `PUT /api/skills/{name}`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillInput {
    pub name: String,
    pub description: String,
    pub content: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

// ---------------------------------------------------------------- telegram
//
// Una conexión opcional con un bot de Telegram para hablar con el agente
// principal desde el teléfono. La conversación de Telegram es aparte de la
// del chat de la app (no se mezclan), pero es el mismo agente: mismo perfil,
// memoria, rutinas y herramientas.

/// Ajustes de Telegram (`PUT /api/telegram/settings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramSettings {
    /// Escuchar y responder mensajes.
    #[serde(default)]
    pub enabled: bool,
    /// Desde Telegram el agente puede ejecutar comandos (con el juez, como en la app).
    #[serde(default = "yes")]
    pub allow_tools: bool,
    /// Avisar cuando el servidor lleva un rato sin hacer nada.
    #[serde(default = "yes")]
    pub idle_nudge: bool,
    /// Minutos sin actividad antes de avisar.
    #[serde(default = "default_idle_minutes")]
    pub idle_minutes: u32,
    /// Horario sin avisos de inactividad (hora local del worker): de
    /// `quiet_from` a `quiet_to` (puede cruzar la medianoche). Iguales = sin silencio.
    #[serde(default = "default_quiet_from")]
    pub quiet_from: u8,
    #[serde(default = "default_quiet_to")]
    pub quiet_to: u8,
}

fn default_idle_minutes() -> u32 {
    60
}

fn default_quiet_from() -> u8 {
    23
}

fn default_quiet_to() -> u8 {
    8
}

impl Default for TelegramSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_tools: true,
            idle_nudge: true,
            idle_minutes: default_idle_minutes(),
            quiet_from: default_quiet_from(),
            quiet_to: default_quiet_to(),
        }
    }
}

/// Código para vincular la cuenta de Telegram: se manda `/start <code>` al
/// bot (o se abre `link`) desde el teléfono.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramPairing {
    pub code: String,
    /// `https://t.me/<bot>?start=<code>`.
    pub link: String,
    /// Segundos Unix.
    pub expires_at: u64,
}

/// Estado de Telegram (`GET /api/telegram`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramStatus {
    pub settings: TelegramSettings,
    /// Hay token del bot guardado (el token nunca viaja al cliente).
    pub has_token: bool,
    /// `@usuario` del bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    /// Hay una cuenta de Telegram vinculada.
    pub paired: bool,
    /// Nombre de la cuenta vinculada ("Juan (@juan)").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_name: Option<String>,
    /// El worker está recibiendo mensajes del bot ahora.
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Vinculación pendiente.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<TelegramPairing>,
    /// Mensajes en la conversación de Telegram.
    pub messages: usize,
    /// Segundos Unix de la última actividad del servidor (app, Telegram, agente, rutinas…).
    pub last_activity_at: u64,
}

/// `PUT /api/telegram/token`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelegramTokenInput {
    pub token: String,
}

// ---------------------------------------------------------------- seguridad
//
// Un escaneo de seguridad tiene dos fases separadas:
// 1. **Relevamiento** (mecánico, sin IA): el worker junta datos de la máquina
//    (recursos, procesos, red tres veces con un minuto de diferencia, usuarios,
//    persistencia, paquetes, kernel, permisos…) y saca hallazgos con reglas fijas.
// 2. **Análisis**: el agente de seguridad (distinto del agente principal)
//    interpreta el relevamiento, hace pruebas de sólo lectura y entrega su informe.
// Sólo se lanza a mano desde la app: ni el agente principal ni las rutinas pueden.

/// Gravedad de un hallazgo (de menor a mayor).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecuritySeverity {
    /// Dato útil, no es un problema.
    #[default]
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl SecuritySeverity {
    pub const ALL: [SecuritySeverity; 5] = [Self::Info, Self::Low, Self::Medium, Self::High, Self::Critical];

    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "informativo",
            Self::Low => "bajo",
            Self::Medium => "medio",
            Self::High => "alto",
            Self::Critical => "crítico",
        }
    }
}

/// Un problema (o dato relevante) encontrado en la máquina.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityFinding {
    /// Clave estable (`ssh-password-auth`, `listen-all-11434`…) para comparar escaneos.
    pub id: String,
    pub severity: SecuritySeverity,
    /// Área: `red`, `procesos`, `recursos`, `usuarios`, `ssh`, `persistencia`,
    /// `paquetes`, `kernel`, `archivos`, `escritorio`, `sistema`.
    pub category: String,
    pub title: String,
    /// Qué pasa y por qué importa en esta máquina.
    pub detail: String,
    /// Dato concreto que lo muestra (salida recortada, ruta, puerto…).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// Qué hacer, con el comando si aplica.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    /// Fase 1: relevamiento mecánico.
    #[default]
    Collecting,
    /// Fase 2: el agente de seguridad está analizando.
    Analyzing,
    Done,
    Failed,
    Cancelled,
}

impl ScanStatus {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Collecting | Self::Analyzing)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepState {
    #[default]
    Pending,
    Running,
    Done,
    /// No se pudo hacer (falta un programa, permisos…): ver `note`.
    Skipped,
    Failed,
}

/// Paso del relevamiento, para mostrar el progreso.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanStep {
    /// Clave estable: `system`, `resources`, `processes`, `network-1`…
    pub key: String,
    pub label: String,
    pub state: StepState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Una medición de recursos (cada pocos segundos durante el relevamiento).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceSample {
    /// Milisegundos Unix.
    pub at: u64,
    /// Uso de CPU de toda la máquina, 0–100.
    pub cpu_percent: f32,
    pub mem_used_mb: u64,
    pub swap_used_mb: u64,
    pub load1: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskUsage {
    pub mount: String,
    pub device: String,
    pub fs: String,
    pub size_mb: u64,
    pub used_mb: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Temperature {
    pub label: String,
    pub celsius: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceReport {
    pub cpus: u32,
    pub memory_total_mb: u64,
    pub swap_total_mb: u64,
    pub samples: Vec<ResourceSample>,
    pub cpu_avg: f32,
    pub cpu_max: f32,
    pub mem_avg_mb: u64,
    pub mem_max_mb: u64,
    /// Carga promedio a 1, 5 y 15 minutos (al terminar).
    pub load: [f32; 3],
    pub uptime_secs: u64,
    pub disks: Vec<DiskUsage>,
    pub temperatures: Vec<Temperature>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessInfo {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    /// Nombre corto del proceso (`comm`).
    pub name: String,
    /// Línea de comando (recortada).
    pub command: String,
    /// Ejecutable real, si se puede leer (los de otros usuarios no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// CPU medida durante el relevamiento, en % de UN núcleo.
    pub cpu_percent: f32,
    pub mem_mb: u64,
    /// Segundos Unix en que arrancó.
    pub started_at: u64,
    /// Motivos por los que llama la atención (vacío si nada).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessReport {
    pub total: u32,
    /// Procesos por usuario (`usuario`, cantidad), de más a menos.
    pub by_user: Vec<(String, u32)>,
    pub top_cpu: Vec<ProcessInfo>,
    pub top_memory: Vec<ProcessInfo>,
    /// Procesos con alguna marca (`flags`).
    pub suspicious: Vec<ProcessInfo>,
}

/// Alcance de una dirección local donde algo escucha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NetScope {
    /// Sólo la misma máquina (127.0.0.0/8, ::1).
    Loopback,
    /// Sólo la red de Tailscale.
    Tailscale,
    /// Una IP de la red local.
    Lan,
    /// Todas las interfaces (0.0.0.0, ::, *).
    All,
    /// Una IP pública.
    Public,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetSocket {
    /// `tcp` o `udp`.
    pub proto: String,
    pub local_addr: String,
    pub local_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_port: Option<u16>,
    pub state: String,
    pub scope: NetScope,
    /// Proceso dueño (sólo visible para los del mismo usuario).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// Una foto de la red.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSnapshot {
    /// Milisegundos Unix.
    pub at: u64,
    pub listening: Vec<NetSocket>,
    /// Conexiones establecidas (TCP) y UDP con destino.
    pub connections: Vec<NetSocket>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInterface {
    pub name: String,
    pub state: String,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkReport {
    pub interfaces: Vec<NetInterface>,
    /// Tres fotos con un minuto de diferencia.
    pub snapshots: Vec<NetworkSnapshot>,
    /// Diferencias entre fotos, legibles ("nuevo puerto 8080/tcp (python3)"…).
    pub changes: Vec<String>,
    /// Destinos remotos únicos vistos en las fotos (`ip:puerto proceso`).
    pub remote_peers: Vec<String>,
    /// Estado del firewall, o por qué no se pudo leer.
    pub firewall: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    /// Bien.
    Ok,
    /// Conviene revisarlo.
    Warn,
    /// Mal.
    Bad,
    /// Sólo un dato.
    #[default]
    Info,
}

/// Un dato o control del relevamiento.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCheck {
    pub label: String,
    pub value: String,
    pub status: CheckStatus,
}

/// Grupo de datos del relevamiento (Sistema, Usuarios y acceso, SSH…).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanSection {
    pub key: String,
    pub title: String,
    pub checks: Vec<ScanCheck>,
}

/// Resultado de la fase 1.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<ResourceReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processes: Option<ProcessReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkReport>,
    pub sections: Vec<ScanSection>,
    /// Hallazgos de las reglas fijas.
    pub findings: Vec<SecurityFinding>,
}

/// Informe del agente de seguridad (fase 2 o cualquier otra tarea suya).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityReport {
    /// Riesgo general de la máquina.
    pub risk: SecuritySeverity,
    /// Resumen en markdown.
    pub summary: String,
    pub findings: Vec<SecurityFinding>,
    /// Próximos pasos, en orden de prioridad.
    pub actions: Vec<String>,
}

/// Fase 2: lo que hizo y concluyó el agente de seguridad.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityAnalysis {
    pub provider_id: String,
    pub model: String,
    /// Milisegundos Unix.
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    /// Pruebas que pidió el agente, con su decisión y resultado.
    pub checks: Vec<ToolCallRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<SecurityReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Un escaneo completo (`GET /api/security/scans/{id}`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityScan {
    pub id: String,
    /// Milisegundos Unix.
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    pub status: ScanStatus,
    pub steps: Vec<ScanStep>,
    pub data: ScanData,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis: Option<SecurityAnalysis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Escaneo en la lista (`GET /api/security/scans`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityScanSummary {
    pub id: String,
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
    pub status: ScanStatus,
    /// Riesgo general según el agente (si llegó a analizar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<SecuritySeverity>,
    /// Hallazgos por gravedad, en el orden de [`SecuritySeverity::ALL`]
    /// (los del agente si analizó; si no, los de las reglas).
    pub counts: [u32; 5],
}

/// Pedido de `POST /api/security/scans`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartScan {
    /// Correr también la fase 2 (por defecto sí).
    #[serde(default = "yes")]
    pub analyze: bool,
}

// ---------------------------------------------------------------- errores

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}
