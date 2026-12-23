//! Backend del cliente: habla con el worker por HTTP/SSE (sobre Tailscale)
//! y expone comandos tipados al frontend Svelte.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ceci_protocol::*;
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

/// Configuración del cliente, fuera del repo:
/// `$CECI_CONFIG_DIR/client.json` (por defecto `~/.config/ceci/client.json`).
/// `CECI_WORKER_URL` tiene prioridad sobre el archivo.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    /// Por ejemplo `http://mi-worker:7878` (nombre MagicDNS de Tailscale).
    #[serde(default)]
    worker_url: Option<String>,
}

fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CECI_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("ceci")
}

fn load_settings(path: &std::path::Path) -> Settings {
    let mut settings: Settings =
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if let Ok(url) = std::env::var("CECI_WORKER_URL") {
        settings.worker_url = Some(url);
    }
    settings.worker_url =
        settings.worker_url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty());
    settings
}

struct AppState {
    http: reqwest::Client,
    /// Cliente sin timeout total, para el stream SSE.
    stream_http: reqwest::Client,
    settings: RwLock<Settings>,
    settings_path: PathBuf,
    /// Se incrementa al cambiar la URL para cortar el loop SSE anterior.
    sse_generation: AtomicU64,
    /// Respuestas de IA en curso, para poder cancelarlas.
    chat_streams: Mutex<HashMap<String, tauri::async_runtime::JoinHandle<()>>>,
}

type CmdResult<T> = Result<T, String>;

impl AppState {
    fn url(&self, path: &str) -> CmdResult<String> {
        let settings = self.settings.read().unwrap();
        let base = settings.worker_url.as_deref().ok_or("todavía no configuraste la dirección del worker")?;
        Ok(format!("{base}/api{path}"))
    }

    async fn send<T: DeserializeOwned>(&self, req: reqwest::RequestBuilder) -> CmdResult<T> {
        let res = req.send().await.map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                "no se pudo conectar con el worker (¿está corriendo y Tailscale conectado?)".to_string()
            } else {
                e.to_string()
            }
        })?;
        let status = res.status();
        if !status.is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(serde_json::from_str::<ApiError>(&text)
                .map(|e| e.error)
                .unwrap_or_else(|_| format!("{status}: {text}")));
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return serde_json::from_str("null").map_err(|e| e.to_string());
        }
        res.json::<T>().await.map_err(|e| format!("respuesta inválida del worker: {e}"))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> CmdResult<T> {
        self.send(self.http.get(self.url(path)?)).await
    }

    async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> CmdResult<T> {
        self.send(self.http.post(self.url(path)?).json(body)).await
    }
}

// ---------------------------------------------------------------- comandos

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings.read().unwrap().clone()
}

#[tauri::command]
fn set_worker_url(app: AppHandle, state: State<'_, AppState>, url: String) -> CmdResult<Settings> {
    let url = url.trim().trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("la URL tiene que empezar con http:// o https://".into());
    }
    let settings = Settings { worker_url: Some(url) };
    if let Some(dir) = state.settings_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&state.settings_path, serde_json::to_vec_pretty(&settings).unwrap()).map_err(|e| e.to_string())?;
    *state.settings.write().unwrap() = settings.clone();
    start_event_loop(app);
    Ok(settings)
}

#[tauri::command]
async fn worker_status(state: State<'_, AppState>) -> CmdResult<WorkerStatus> {
    state.get("/status").await
}

#[tauri::command]
async fn set_github_root(state: State<'_, AppState>, path: String) -> CmdResult<WorkerConfig> {
    let body = WorkerConfig { github_root: Some(path) };
    state.send(state.http.put(state.url("/config")?).json(&body)).await
}

#[tauri::command]
async fn list_repos(state: State<'_, AppState>) -> CmdResult<Vec<LocalRepo>> {
    state.get("/repos").await
}

#[tauri::command]
async fn list_owners(state: State<'_, AppState>) -> CmdResult<Vec<String>> {
    state.get("/github/owners").await
}

#[tauri::command]
async fn list_remote_repos(state: State<'_, AppState>, owner: Option<String>) -> CmdResult<Vec<RemoteRepo>> {
    let mut req = state.http.get(state.url("/github/repos")?);
    if let Some(o) = owner {
        req = req.query(&[("owner", o)]);
    }
    state.send(req).await
}

#[tauri::command]
async fn clone_repo(state: State<'_, AppState>, owner: String, name: String) -> CmdResult<Job> {
    state.post("/repos/clone", &RepoRef { owner, name }).await
}

#[tauri::command]
async fn pull_repo(state: State<'_, AppState>, owner: String, name: String) -> CmdResult<Job> {
    state.post(&format!("/repos/{owner}/{name}/pull"), &()).await
}

#[tauri::command]
async fn delete_repo(state: State<'_, AppState>, owner: String, name: String) -> CmdResult<()> {
    state.send(state.http.delete(state.url(&format!("/repos/{owner}/{name}"))?)).await
}

#[tauri::command]
async fn gh_login_device(state: State<'_, AppState>) -> CmdResult<Job> {
    state.post("/github/login/device", &()).await
}

#[tauri::command]
async fn gh_login_token(state: State<'_, AppState>, token: String) -> CmdResult<()> {
    state.post("/github/login/token", &TokenLogin { token }).await
}

#[tauri::command]
async fn gh_logout(state: State<'_, AppState>) -> CmdResult<()> {
    state.post("/github/logout", &()).await
}

#[tauri::command]
async fn file_roots(state: State<'_, AppState>) -> CmdResult<SearchRootsInfo> {
    state.get("/files/roots").await
}

#[tauri::command]
async fn search_files(state: State<'_, AppState>, request: FileSearchRequest) -> CmdResult<FileSearchResponse> {
    state.post("/files/search", &request).await
}

// ---------------------------------------------------------------- IA

#[tauri::command]
async fn ai_settings(state: State<'_, AppState>) -> CmdResult<AiSettings> {
    state.get("/ai/settings").await
}

#[tauri::command]
async fn ai_upsert_provider(state: State<'_, AppState>, input: AiProviderInput) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/providers")?).json(&input)).await
}

#[tauri::command]
async fn ai_delete_provider(state: State<'_, AppState>, id: String) -> CmdResult<AiSettings> {
    state.send(state.http.delete(state.url(&format!("/ai/providers/{id}"))?)).await
}

#[tauri::command]
async fn ai_set_defaults(state: State<'_, AppState>, defaults: AiDefaults) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/defaults")?).json(&defaults)).await
}

#[tauri::command]
async fn ai_decision_models(state: State<'_, AppState>, provider_id: String) -> CmdResult<Vec<String>> {
    state.get(&format!("/ai/providers/{provider_id}/decision-models")).await
}

#[tauri::command]
async fn ai_set_tools(state: State<'_, AppState>, tools: ToolSettings) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/tools")?).json(&tools)).await
}

#[tauri::command]
async fn ai_sandbox_status(state: State<'_, AppState>) -> CmdResult<SandboxStatus> {
    state.get("/ai/sandbox").await
}

#[tauri::command]
async fn ai_set_sandbox(state: State<'_, AppState>, sandbox: SandboxSettings) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/sandbox")?).json(&sandbox)).await
}

#[derive(Serialize)]
struct WebTest {
    query: String,
}

#[tauri::command]
async fn ai_set_web(state: State<'_, AppState>, input: WebSettingsInput) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/web")?).json(&input)).await
}

/// Búsqueda de prueba con la config guardada.
#[tauri::command]
async fn ai_test_web(state: State<'_, AppState>, query: String) -> CmdResult<Vec<WebSearchResult>> {
    state.post("/ai/web/test", &WebTest { query }).await
}

#[tauri::command]
async fn ai_evaluate_command(state: State<'_, AppState>, request: EvaluateCommand) -> CmdResult<CommandEvaluation> {
    state.post("/ai/tools/evaluate", &request).await
}

#[tauri::command]
async fn ai_models(state: State<'_, AppState>, provider_id: String) -> CmdResult<Vec<String>> {
    state.get(&format!("/ai/providers/{provider_id}/models")).await
}

#[tauri::command]
async fn ai_set_agent(state: State<'_, AppState>, agent: AgentProfile) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/agent")?).json(&agent)).await
}

#[tauri::command]
async fn ai_set_memory(state: State<'_, AppState>, memory: MemorySettings) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/ai/memory/settings")?).json(&memory)).await
}

#[tauri::command]
async fn list_memory(state: State<'_, AppState>) -> CmdResult<Vec<MemoryItem>> {
    state.get("/ai/memory").await
}

#[tauri::command]
async fn add_memory(state: State<'_, AppState>, text: String) -> CmdResult<MemoryItem> {
    state.post("/ai/memory", &NewMemory { text }).await
}

#[tauri::command]
async fn delete_memory(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.send(state.http.delete(state.url(&format!("/ai/memory/{id}"))?)).await
}

#[tauri::command]
async fn search_memory(state: State<'_, AppState>, query: String, limit: Option<usize>) -> CmdResult<Vec<MemoryHit>> {
    state.post("/ai/memory/search", &MemorySearch { query, limit }).await
}

#[tauri::command]
async fn reindex_memory(state: State<'_, AppState>) -> CmdResult<ReindexResult> {
    state.post("/ai/memory/reindex", &serde_json::json!({})).await
}

/// Apaga el worker con `sudo poweroff`. La contraseña sólo pasa por acá en
/// camino al worker: no se guarda ni se loguea.
#[tauri::command]
async fn worker_poweroff(state: State<'_, AppState>, password: String) -> CmdResult<()> {
    let req = PowerOff { password };
    // Antes de apagar corren las rutinas "al apagar" (hasta ~3 minutos).
    let http = state.http.post(state.url("/system/poweroff")?).json(&req).timeout(Duration::from_secs(300));
    let res = state.send::<()>(http).await;
    drop(zeroize::Zeroizing::new(req.password));
    res
}

#[tauri::command]
async fn get_chat(state: State<'_, AppState>) -> CmdResult<Conversation> {
    state.get("/ai/chat").await
}

#[tauri::command]
async fn chat_context(state: State<'_, AppState>) -> CmdResult<ContextInfo> {
    state.get("/ai/chat/context").await
}

#[tauri::command]
async fn compact_chat(state: State<'_, AppState>) -> CmdResult<Conversation> {
    state.post("/ai/chat/compact", &serde_json::json!({})).await
}

#[tauri::command]
async fn clear_chat(state: State<'_, AppState>) -> CmdResult<()> {
    state.send(state.http.delete(state.url("/ai/chat")?)).await
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatStreamPayload {
    request_id: String,
    event: ChatStreamEvent,
}

/// Envía un mensaje y reenvía la respuesta al frontend como eventos
/// `chat-stream`. Devuelve en cuanto el worker acepta el pedido.
#[tauri::command]
async fn chat_send(
    app: AppHandle,
    state: State<'_, AppState>,
    request_id: String,
    message: SendMessage,
) -> CmdResult<()> {
    let url = state.url("/ai/chat/messages")?;
    let res = state.stream_http.post(url).json(&message).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        return Err(serde_json::from_str::<ApiError>(&text)
            .map(|e| e.error)
            .unwrap_or_else(|_| format!("{status}: {text}")));
    }

    let rid = request_id.clone();
    let app2 = app.clone();
    // El lock se toma antes de lanzar la tarea: si termina enseguida, su
    // `remove` espera a que la entrada exista y no queda una huérfana.
    let mut streams = state.chat_streams.lock().unwrap();
    let handle = tauri::async_runtime::spawn(async move {
        let emit = |event: ChatStreamEvent| {
            let _ = app2.emit("chat-stream", ChatStreamPayload { request_id: rid.clone(), event });
        };
        let mut stream = res.bytes_stream();
        let mut sse = SseBuffer::default();
        let mut finished = false;
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    emit(ChatStreamEvent::Error { error: format!("se cortó la conexión con el worker: {e}") });
                    finished = true;
                    break;
                }
            };
            for data in sse.push(&chunk) {
                if let Ok(ev) = serde_json::from_str::<ChatStreamEvent>(&data) {
                    finished |= matches!(ev, ChatStreamEvent::Done { .. } | ChatStreamEvent::Error { .. });
                    emit(ev);
                }
            }
        }
        if !finished {
            emit(ChatStreamEvent::Error { error: "el worker cerró el stream sin terminar la respuesta".into() });
        }
        app2.state::<AppState>().chat_streams.lock().unwrap().remove(&rid);
    });
    streams.insert(request_id, handle);
    Ok(())
}

/// Cancela una respuesta en curso: al cortar la conexión, el worker corta
/// también la petición al proveedor y guarda lo que llegó hasta ahí.
#[tauri::command]
fn chat_cancel(state: State<'_, AppState>, request_id: String) {
    if let Some(handle) = state.chat_streams.lock().unwrap().remove(&request_id) {
        handle.abort();
    }
}

// ---------------------------------------------------------------- rutinas

#[tauri::command]
async fn list_routines(state: State<'_, AppState>) -> CmdResult<Vec<Routine>> {
    state.get("/routines").await
}

#[tauri::command]
async fn create_routine(state: State<'_, AppState>, input: RoutineInput) -> CmdResult<Routine> {
    state.post("/routines", &input).await
}

#[tauri::command]
async fn update_routine(state: State<'_, AppState>, id: String, input: RoutineInput) -> CmdResult<Routine> {
    state.send(state.http.put(state.url(&format!("/routines/{id}"))?).json(&input)).await
}

#[tauri::command]
async fn delete_routine(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.send(state.http.delete(state.url(&format!("/routines/{id}"))?)).await
}

#[tauri::command]
async fn run_routine(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.post(&format!("/routines/{id}/run"), &serde_json::json!({})).await
}

#[tauri::command]
async fn preview_routine(state: State<'_, AppState>, trigger: RoutineTrigger) -> CmdResult<RoutinePreview> {
    state.post("/routines/preview", &trigger).await
}

/// Avisa al worker que se abrió la app (dispara las rutinas de ese evento).
#[tauri::command]
async fn app_opened(state: State<'_, AppState>) -> CmdResult<AppOpened> {
    state.post("/app/opened", &serde_json::json!({})).await
}

// ---------------------------------------------------------------- skills

/// Codifica un segmento de ruta (los nombres de skill son kebab-case, pero
/// por las dudas no se manda nada que rompa la URL).
fn path_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tauri::command]
async fn list_skills(state: State<'_, AppState>) -> CmdResult<Vec<Skill>> {
    state.get("/skills").await
}

#[tauri::command]
async fn create_skill(state: State<'_, AppState>, input: SkillInput) -> CmdResult<Skill> {
    state.post("/skills", &input).await
}

#[tauri::command]
async fn update_skill(state: State<'_, AppState>, name: String, input: SkillInput) -> CmdResult<Skill> {
    let url = state.url(&format!("/skills/{}", path_segment(&name)))?;
    state.send(state.http.put(url).json(&input)).await
}

#[tauri::command]
async fn delete_skill(state: State<'_, AppState>, name: String) -> CmdResult<()> {
    let url = state.url(&format!("/skills/{}", path_segment(&name)))?;
    state.send(state.http.delete(url)).await
}

// ---------------------------------------------------------------- telegram

#[tauri::command]
async fn telegram_status(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    state.get("/telegram").await
}

/// Guarda el token del bot (el worker lo valida contra Telegram) y arranca el bot.
#[tauri::command]
async fn telegram_set_token(state: State<'_, AppState>, token: String) -> CmdResult<TelegramStatus> {
    let body = TelegramTokenInput { token };
    let res = state.send(state.http.put(state.url("/telegram/token")?).json(&body)).await;
    drop(zeroize::Zeroizing::new(body.token));
    res
}

#[tauri::command]
async fn telegram_remove_token(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    state.send(state.http.delete(state.url("/telegram/token")?)).await
}

#[tauri::command]
async fn telegram_set_settings(state: State<'_, AppState>, settings: TelegramSettings) -> CmdResult<TelegramStatus> {
    state.send(state.http.put(state.url("/telegram/settings")?).json(&settings)).await
}

/// Pide un código para vincular la cuenta de Telegram.
#[tauri::command]
async fn telegram_start_pairing(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    state.post("/telegram/pairing", &serde_json::json!({})).await
}

/// Desvincula la cuenta y cancela un código pendiente.
#[tauri::command]
async fn telegram_unpair(state: State<'_, AppState>) -> CmdResult<TelegramStatus> {
    state.send(state.http.delete(state.url("/telegram/pairing")?)).await
}

#[tauri::command]
async fn telegram_test(state: State<'_, AppState>) -> CmdResult<()> {
    state.post("/telegram/test", &serde_json::json!({})).await
}

/// Borra la conversación de Telegram (no toca el chat de la app).
#[tauri::command]
async fn telegram_clear_chat(state: State<'_, AppState>) -> CmdResult<()> {
    state.send(state.http.delete(state.url("/telegram/chat")?)).await
}

// ---------------------------------------------------------------- seguridad

#[tauri::command]
async fn list_security_scans(state: State<'_, AppState>) -> CmdResult<Vec<SecurityScanSummary>> {
    state.get("/security/scans").await
}

/// Lanza un escaneo (sólo desde la app, a mano). Vuelve enseguida: el
/// progreso llega por `securityScanChanged`.
#[tauri::command]
async fn start_security_scan(state: State<'_, AppState>, analyze: bool) -> CmdResult<SecurityScan> {
    state.post("/security/scans", &StartScan { analyze }).await
}

#[tauri::command]
async fn get_security_scan(state: State<'_, AppState>, id: String) -> CmdResult<SecurityScan> {
    state.get(&format!("/security/scans/{id}")).await
}

#[tauri::command]
async fn delete_security_scan(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.send(state.http.delete(state.url(&format!("/security/scans/{id}"))?)).await
}

#[tauri::command]
async fn cancel_security_scan(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.post(&format!("/security/scans/{id}/cancel"), &serde_json::json!({})).await
}

/// Vuelve a correr sólo la fase 2 (análisis) sobre un escaneo terminado.
#[tauri::command]
async fn analyze_security_scan(state: State<'_, AppState>, id: String) -> CmdResult<SecurityScan> {
    state.post(&format!("/security/scans/{id}/analyze"), &serde_json::json!({})).await
}

// ---------------------------------------------------------------- tareas

#[tauri::command]
async fn list_tasks(state: State<'_, AppState>) -> CmdResult<Vec<Task>> {
    state.get("/tasks").await
}

/// Una tarea con el final de su registro (`tail` = bytes del final).
#[tauri::command]
async fn get_task(state: State<'_, AppState>, id: String, tail: Option<u64>) -> CmdResult<TaskDetail> {
    let mut path = format!("/tasks/{}", path_segment(&id));
    if let Some(tail) = tail {
        path.push_str(&format!("?tail={tail}"));
    }
    state.get(&path).await
}

#[tauri::command]
async fn start_task(state: State<'_, AppState>, input: TaskInput) -> CmdResult<Task> {
    state.post("/tasks", &input).await
}

#[tauri::command]
async fn cancel_task(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.post(&format!("/tasks/{}/cancel", path_segment(&id)), &serde_json::json!({})).await
}

#[tauri::command]
async fn delete_task(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.send(state.http.delete(state.url(&format!("/tasks/{}", path_segment(&id)))?)).await
}

#[tauri::command]
async fn pi_status(state: State<'_, AppState>) -> CmdResult<PiStatus> {
    state.get("/tasks/pi").await
}

#[tauri::command]
async fn set_task_settings(state: State<'_, AppState>, settings: TaskSettings) -> CmdResult<AiSettings> {
    state.send(state.http.put(state.url("/tasks/settings")?).json(&settings)).await
}

#[tauri::command]
async fn list_jobs(state: State<'_, AppState>) -> CmdResult<Vec<Job>> {
    state.get("/jobs").await
}

// ---------------------------------------------------------------- SSE

/// Junta los fragmentos de un stream SSE y devuelve el `data` de cada
/// evento completo. Trabaja con bytes para no romper caracteres UTF-8 que
/// quedan partidos entre dos fragmentos de red.
#[derive(Default)]
struct SseBuffer {
    buf: Vec<u8>,
}

impl SseBuffer {
    fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();
        while let Some(end) = self.buf.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = self.buf.drain(..end + 2).collect();
            let block = String::from_utf8_lossy(&block);
            let data: Vec<&str> = block
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|d| d.strip_prefix(' ').unwrap_or(d))
                .collect();
            if !data.is_empty() {
                events.push(data.join("\n"));
            }
        }
        events
    }
}

// ---------------------------------------------------------------- eventos

#[derive(Clone, Serialize)]
struct ConnectionEvent {
    connected: bool,
}

/// Mantiene una conexión SSE con el worker y reenvía cada evento al
/// frontend como `worker-event`. Reconecta sola si se corta.
fn start_event_loop(app: AppHandle) {
    let generation = app.state::<AppState>().sse_generation.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let alive = || state.sse_generation.load(Ordering::SeqCst) == generation;
        while alive() {
            let Ok(url) = state.url("/events") else {
                // Sin worker configurado: no hay nada a qué conectarse.
                let _ = app.emit("connection", ConnectionEvent { connected: false });
                return;
            };
            match state.stream_http.get(url).send().await {
                Ok(res) if res.status().is_success() => {
                    let _ = app.emit("connection", ConnectionEvent { connected: true });
                    let mut stream = res.bytes_stream();
                    let mut sse = SseBuffer::default();
                    while let Some(Ok(chunk)) = stream.next().await {
                        if !alive() {
                            return;
                        }
                        for data in sse.push(&chunk) {
                            if let Ok(ev) = serde_json::from_str::<WorkerEvent>(&data) {
                                let _ = app.emit("worker-event", ev);
                            }
                        }
                    }
                }
                _ => {}
            }
            if !alive() {
                return;
            }
            let _ = app.emit("connection", ConnectionEvent { connected: false });
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let settings_path = config_dir().join("client.json");
            let settings = load_settings(&settings_path);
            app.manage(AppState {
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .timeout(Duration::from_secs(120))
                    .build()?,
                stream_http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(5))
                    .read_timeout(Duration::from_secs(45)) // el worker manda keep-alive cada 15s
                    .build()?,
                settings: RwLock::new(settings),
                settings_path,
                sse_generation: AtomicU64::new(0),
                chat_streams: Mutex::new(HashMap::new()),
            });
            start_event_loop(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_worker_url,
            worker_status,
            set_github_root,
            list_repos,
            list_owners,
            list_remote_repos,
            clone_repo,
            pull_repo,
            delete_repo,
            gh_login_device,
            gh_login_token,
            gh_logout,
            list_jobs,
            file_roots,
            search_files,
            ai_settings,
            ai_upsert_provider,
            ai_delete_provider,
            ai_set_defaults,
            ai_models,
            ai_set_agent,
            ai_set_memory,
            list_memory,
            add_memory,
            delete_memory,
            search_memory,
            reindex_memory,
            worker_poweroff,
            get_chat,
            clear_chat,
            chat_context,
            compact_chat,
            chat_send,
            chat_cancel,
            ai_set_tools,
            ai_decision_models,
            ai_evaluate_command,
            ai_sandbox_status,
            ai_set_sandbox,
            ai_set_web,
            ai_test_web,
            list_routines,
            create_routine,
            update_routine,
            delete_routine,
            run_routine,
            preview_routine,
            app_opened,
            list_skills,
            create_skill,
            update_skill,
            delete_skill,
            telegram_status,
            telegram_set_token,
            telegram_remove_token,
            telegram_set_settings,
            telegram_start_pairing,
            telegram_unpair,
            telegram_test,
            telegram_clear_chat,
            list_security_scans,
            start_security_scan,
            get_security_scan,
            delete_security_scan,
            cancel_security_scan,
            analyze_security_scan,
            list_tasks,
            get_task,
            start_task,
            cancel_task,
            delete_task,
            pi_status,
            set_task_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error al iniciar la aplicación");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_waits_for_complete_events() {
        let mut sse = SseBuffer::default();
        assert!(sse.push(b"data: {\"a\":").is_empty());
        assert_eq!(sse.push(b"1}\n\ndata: x\n\n"), vec![r#"{"a":1}"#, "x"]);
    }

    #[test]
    fn sse_keeps_utf8_split_across_chunks() {
        let text = "data: año\n\n".as_bytes();
        let cut = text.iter().position(|&b| b == 0xC3).unwrap() + 1; // en medio de la ñ
        let mut sse = SseBuffer::default();
        assert!(sse.push(&text[..cut]).is_empty());
        assert_eq!(sse.push(&text[cut..]), vec!["año"]);
    }

    #[test]
    fn sse_joins_multiline_data_and_skips_comments() {
        let mut sse = SseBuffer::default();
        assert_eq!(sse.push(b": keep-alive\n\ndata: a\ndata: b\n\n"), vec!["a\nb"]);
    }

    #[test]
    fn skill_names_are_encoded_as_path_segments() {
        assert_eq!(path_segment("notas-personales"), "notas-personales");
        assert_eq!(path_segment("a b/ñ"), "a%20b%2F%C3%B1");
    }

    #[test]
    fn worker_url_is_normalized() {
        let dir = std::env::temp_dir().join(format!("ceci-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("client.json");
        std::fs::write(&path, r#"{"workerUrl": "  http://w:1/  "}"#).unwrap();
        // SAFETY: test de un solo hilo que no lee la variable en paralelo.
        unsafe { std::env::remove_var("CECI_WORKER_URL") };
        assert_eq!(load_settings(&path).worker_url.as_deref(), Some("http://w:1"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
