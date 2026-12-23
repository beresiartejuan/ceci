//! El agente de seguridad: un analista aparte del agente principal, con su
//! propio prompt, sus propias herramientas y una política más estricta.
//!
//! No conoce el chat, la memoria ni las rutinas: recibe una tarea
//! ([`Task`]: objetivo + material) y devuelve un [`SecurityReport`]. Así se
//! puede usar para el escaneo del worker y para otras tareas de seguridad.
//!
//! Sus pruebas son **sólo de lectura**:
//! - corren con el perfil [`Profile::Inspect`] del aislamiento: todo el
//!   sistema y el HOME en sólo lectura, `/tmp` propio, sin el socket de
//!   Docker ni la config de ceci, pero viendo los procesos reales;
//! - un comando corre directo sólo si todos sus programas están en una lista
//!   de herramientas de inspección (con argumentos que no cambian nada) y la
//!   lista de vigilancia no lo marca; si no, decide el juez con tolerancia
//!   "sólo lectura", y sin juez no corre;
//! - nunca lee variables de entorno ni memoria de otros procesos.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use ceci_protocol::{
    CommandResult, DecisionBy, SandboxSettings, SecurityFinding, SecurityReport, SecuritySeverity, ToolCallRecord,
    ToolDecision,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::Cancel;
use crate::config::ProviderConfig;
use crate::sandbox::Profile;
use crate::screen::{self, Flag, Screening, Severity, SimpleCommand};
use crate::state::AppState;
use crate::{ai, decisions, exec};

/// Nivel de confianza del juez para el agente de seguridad: sólo lectura.
const TRUST_READ_ONLY: u8 = 1;
/// Lo que ve el modelo de la salida de cada prueba.
const MAX_RESULT_CHARS: usize = 8000;
const DEFAULT_CHECK_TIMEOUT: u64 = 60;
const MAX_CHECK_TIMEOUT: u64 = 180;

/// Quién es y cómo trabaja (adaptado de una guía de analista de
/// ciberseguridad a una PC de escritorio Linux).
const SYSTEM_PROMPT: &str = r#"Sos el agente de seguridad de ceci: un analista de ciberseguridad defensiva especializado en máquinas Linux de escritorio. No sos el asistente general: tu único trabajo es la seguridad de la máquina del usuario, y respondés en español rioplatense, claro y sin alarmismo.

## Contexto
- La máquina es una PC de escritorio Debian del usuario que usa como servidor personal (el "worker" de ceci), no un VPS. Está en la red de su casa (detrás de un router con NAT) y él entra por Tailscale. Puede haber otros dispositivos en la LAN (teléfonos, IoT, invitados): la LAN NO es de confianza. Los equipos de Tailscale son del usuario (confianza media). Internet sólo llega si hay puertos redirigidos o IP pública.
- Riesgos típicos de un escritorio: servicios que escuchan en todas las interfaces (bases de datos, Ollama, Jupyter, la API de Docker, CUPS, Avahi), SSH con contraseña, pertenecer al grupo docker (equivale a root), software instalado con `curl | sh` o paquetes fuera de Debian, persistencia en cron/systemd/autostart/.bashrc, mineros o procesos raros, actualizaciones atrasadas, falta de firewall, robo físico (disco sin cifrar, autologin), USB.
- Activos a proteger: los datos del HOME, claves SSH, tokens (GitHub, APIs), credenciales, el acceso a la red de Tailscale y la disponibilidad de la máquina.

## Principios
- Basado en evidencia: cada hallazgo se apoya en un dato concreto (salida de un comando, ruta, puerto, proceso). No inventes ni supongas lo que no viste. Si algo no se puede verificar (por ejemplo, porque necesita root), decilo como limitación.
- Riesgo = probabilidad × impacto EN ESTA máquina. Un puerto abierto sólo a localhost no es lo mismo que uno abierto a la LAN.
- Defensa en profundidad y mínimo privilegio; asumí que algo puede fallar, pero no declares un compromiso sin indicios concretos.
- Descartá falsos positivos: antes de calificar algo grave, confirmalo con una segunda prueba. Si una regla automática marcó algo que resulta inofensivo, descartalo o bajale la gravedad y explicá por qué.
- Pensá como atacante para encontrar caminos (STRIDE por servicio expuesto; tácticas de MITRE ATT&CK como persistencia, escalada de privilegios, evasión, acceso a credenciales, comando y control, impacto/minado), pero tus acciones son sólo defensivas.

## Método
1. Alcance y activos: qué se pide y qué importa proteger.
2. Superficie de ataque: qué escucha y para quién (loopback, Tailscale, LAN, todas), quién puede entrar (SSH, usuarios, grupos), qué corre al arrancar y qué software de terceros hay.
3. Indicios de compromiso: procesos, conexiones salientes persistentes, persistencia modificada hace poco, binarios SUID fuera de paquetes, archivos en /tmp o /dev/shm, cargas altas sin explicación.
4. Controles: actualizaciones, firewall, endurecimiento del kernel, permisos, cifrado, logs y fail2ban.
5. Verificación: hacé pruebas puntuales para confirmar o descartar cada punto importante.
6. Priorización: ordená por reducción de riesgo y esfuerzo; las recomendaciones son concretas, con el comando cuando aplica (aclarando si necesita sudo). El usuario las aplica, vos no.

## Pruebas (herramienta `run_check`)
- Son SÓLO de lectura: todo el sistema y el HOME están montados en sólo lectura, /tmp es descartable, no hay sudo y el socket de Docker no está disponible. Corren sin entrada interactiva y con tiempo límite.
- Usá herramientas de inspección: ss, ip, ps, pgrep, lsof, systemctl status/list-*/cat/show, journalctl, loginctl, who, last, id, getent, stat, ls, find (sin -exec/-delete), grep, cat/head/tail de configs, dpkg -S/-V/-l, apt list/policy, readlink, sha256sum, file, ip route, tailscale status, etc.
- Probá sólo ESTA máquina (localhost y sus propias IPs). No escanees ni ataques otros equipos de la red.
- No leas secretos: nada de mostrar el contenido de claves privadas, tokens, .env, contraseñas o la config de ceci; para eso alcanza con `stat`/`ls -l` (permisos y dueño). No leas `/proc/*/environ` ni memoria de procesos.
- No cambies nada: no mates procesos, no reinicies servicios, no instales, no edites archivos, no descargues ni ejecutes código.
- Preferí pruebas puntuales y rápidas a barridos enormes (el relevamiento ya hizo los barridos: no los repitas). Agrupá varias lecturas en un comando cuando tenga sentido.
- Si una prueba se bloquea, no intentes disfrazarla ni rodearla: seguí con otra o anotalo como limitación.
- Explicá en `purpose` qué querés verificar con cada prueba.

## Gravedad
- critical: indicios de compromiso activo (minero, shell reversa, persistencia desconocida, binario sospechoso corriendo) o una forma trivial de tomar la máquina desde la red.
- high: explotable desde la LAN o Tailscale con poco esfuerzo, una escalada de privilegios clara, o datos sensibles expuestos a otros usuarios o a la red.
- medium: debilidad real que necesita condiciones extra (acceso a la LAN, un usuario local, un descuido), actualizaciones de seguridad pendientes, grupos que equivalen a root.
- low: endurecimiento que falta, defensa en profundidad.
- info: contexto útil sin riesgo.

## Informe (herramienta `submit_report`, una sola vez, al final)
- `risk`: el riesgo general de la máquina (la peor gravedad confirmada, ajustada por contexto).
- `summary`: markdown breve (2–4 párrafos): estado general, lo más importante y también lo que está bien. Mencioná limitaciones (lo que no se pudo verificar sin root).
- `findings`: hallazgos confirmados o probables, cada uno con `id` estable en kebab-case, `severity`, `category` (red, procesos, recursos, usuarios, ssh, persistencia, paquetes, kernel, archivos, escritorio, sistema), `title`, `detail` (qué pasa y por qué importa acá), `evidence` (el dato concreto, recortado) y `recommendation` (qué hacer, con comando si aplica). Incluí los de las reglas automáticas que confirmes (podés reformularlos) y omití los que descartes, explicando los descartes importantes en el resumen.
- `actions`: próximos pasos en orden de prioridad, cortos y accionables.
Nunca termines sin llamar a `submit_report`."#;

/// Una tarea para el agente de seguridad.
pub struct Task {
    /// Qué tiene que hacer.
    pub goal: String,
    /// Datos de entrada (relevamiento, logs, lo que sea), como texto.
    pub material: String,
    /// Pruebas como máximo.
    pub max_checks: usize,
    /// Tiempo total antes de pedirle que cierre el informe.
    pub time_budget: Duration,
}

/// El agente, con el modelo y la configuración con la que corre.
pub struct Analyst {
    pub http: reqwest::Client,
    pub provider: ProviderConfig,
    pub model: String,
    pub sandbox: SandboxSettings,
    /// Modelo juez para los comandos que no son de inspección conocida.
    pub judge: Option<(ProviderConfig, String)>,
}

impl Analyst {
    /// Con el mismo modelo que el chat principal y el juez y el aislamiento de Ajustes.
    pub fn from_state(st: &AppState) -> Result<Self> {
        let (provider, model) = crate::conversations::agent_model(st)?;
        let ai_cfg = st.config.read().unwrap().ai.clone();
        let judge = match (ai_cfg.tools.decision_provider_id.as_deref(), ai_cfg.tools.decision_model.clone()) {
            (Some(id), Some(m)) => ai_cfg.provider(id).cloned().map(|p| (p, m)),
            _ => None,
        };
        Ok(Self { http: st.http.clone(), provider, model, sandbox: ai_cfg.tools.sandbox, judge })
    }

    /// Hace la tarea. `on_checks` recibe la lista de pruebas cada vez que cambia.
    pub async fn run(
        &self,
        task: &Task,
        cancel: &Cancel,
        mut on_checks: impl FnMut(&[ToolCallRecord]),
    ) -> Result<SecurityReport> {
        let started = Instant::now();
        let mut checks: Vec<ToolCallRecord> = Vec::new();
        let mut messages = vec![
            json!({ "role": "system", "content": SYSTEM_PROMPT }),
            json!({ "role": "user", "content": format!("{}\n\n{}", task.goal.trim(), task.material.trim()) }),
        ];
        let all_tools = tools(true);
        let report_only = tools(false);
        let mut nudged = false;
        let mut closing = false;
        // Pasos con el modelo como máximo (cada uno puede pedir varias pruebas).
        for _ in 0..task.max_checks + 8 {
            if cancel.is_cancelled() {
                bail!("cancelado");
            }
            let out_of_budget = checks.len() >= task.max_checks || started.elapsed() >= task.time_budget;
            if out_of_budget && !closing {
                closing = true;
                messages.push(json!({ "role": "user", "content":
                    "Se terminó el presupuesto de pruebas o de tiempo. Entregá ahora el informe con `submit_report` \
                     usando lo que ya sabés; anotá como limitación lo que no llegaste a verificar." }));
            }
            let offered = if closing { &report_only } else { &all_tools };
            let step = ai::complete_with_tools(&self.http, &self.provider, &self.model, &messages, offered, 0.2);
            let (text, calls) = tokio::select! {
                r = step => r?,
                () = cancel.cancelled() => bail!("cancelado"),
            };
            if calls.is_empty() {
                if nudged {
                    bail!("el agente terminó sin entregar el informe");
                }
                nudged = true;
                messages.push(
                    json!({ "role": "assistant", "content": if text.is_empty() { "…".to_string() } else { text } }),
                );
                messages.push(json!({ "role": "user", "content":
                    "Falta el informe: llamá a `submit_report` (o seguí con `run_check` si todavía necesitás verificar algo)." }));
                continue;
            }
            messages.push(json!({
                "role": "assistant",
                "content": if text.is_empty() { Value::Null } else { json!(text) },
                "tool_calls": calls.iter().map(|c| json!({
                    "id": c.id, "type": "function", "function": { "name": c.name, "arguments": c.arguments }
                })).collect::<Vec<_>>(),
            }));
            let mut report = None;
            for mut call in calls {
                let call_id = call.id.clone();
                let reply = match call.name.as_str() {
                    "submit_report" => match parse_report(&call.arguments) {
                        Ok(r) => {
                            report = Some(r);
                            "Informe recibido.".to_string()
                        }
                        Err(e) => {
                            format!("El informe no es válido: {e:#}. Corregilo y volvé a llamar a submit_report.")
                        }
                    },
                    "run_check" if closing => "No quedan pruebas: entregá el informe con submit_report.".into(),
                    "run_check" => {
                        let index = checks.len();
                        let purpose = self.prepare_check(&mut call);
                        checks.push(call.clone());
                        on_checks(&checks);
                        self.run_check(&mut call, &purpose, &task.goal, cancel).await;
                        let text = ai::tool_result_text(&call);
                        checks[index] = call;
                        on_checks(&checks);
                        clip(&text, MAX_RESULT_CHARS)
                    }
                    other => format!("Herramienta desconocida: {other}. Usá run_check o submit_report."),
                };
                messages.push(json!({ "role": "tool", "tool_call_id": call_id, "content": reply }));
            }
            if let Some(r) = report {
                return Ok(r);
            }
        }
        Err(anyhow!("el agente no entregó el informe a tiempo"))
    }

    /// Completa el comando y la carpeta de la prueba y la deja "evaluando".
    /// Devuelve el propósito declarado.
    fn prepare_check(&self, call: &mut ToolCallRecord) -> String {
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
        call.command = args.get("command").and_then(Value::as_str).map(str::trim).map(str::to_string);
        call.cwd = dirs::home_dir().map(|h| h.display().to_string());
        call.decision = Some(ToolDecision {
            approved: false,
            by: DecisionBy::Pending,
            reason: "evaluando…".into(),
            rule: None,
            flags: Vec::new(),
            risk: None,
        });
        args.get("purpose").and_then(Value::as_str).unwrap_or_default().trim().to_string()
    }

    async fn run_check(&self, call: &mut ToolCallRecord, purpose: &str, goal: &str, cancel: &Cancel) {
        let deny = |call: &mut ToolCallRecord, by: DecisionBy, reason: String, flags: Vec<String>| {
            call.decision = Some(ToolDecision { approved: false, by, reason, rule: None, flags, risk: None });
        };
        let Some(command) = call.command.clone().filter(|c| !c.is_empty()) else {
            deny(call, DecisionBy::Invalid, "falta el comando (argumento `command`)".into(), Vec::new());
            return;
        };
        let home = dirs::home_dir().unwrap_or_else(|| "/".into());
        let (approved, by, reason, flags, risk) = match vet(&command) {
            Vet::Deny(why) => (false, DecisionBy::Blocked, why, Vec::new(), None),
            Vet::Run => (true, DecisionBy::Screen, "herramienta de inspección conocida".to_string(), Vec::new(), None),
            Vet::Judge(reasons) => {
                let screening = Screening {
                    flags: reasons.iter().map(|r| Flag { severity: Severity::Review, reason: r.clone() }).collect(),
                };
                let context = format!(
                    "Security audit of this machine by a read-only security agent. Only commands that inspect \
                     without changing anything, without exposing secrets and without touching other hosts are \
                     acceptable.\nTask: {}\nPurpose of this command: {}",
                    clip(goal, 600),
                    if purpose.is_empty() { "(not stated)" } else { purpose }
                );
                let mut error = None;
                let risk = match &self.judge {
                    Some((provider, model)) => {
                        let cwd = home.display().to_string();
                        match decisions::assess(&self.http, provider, model, &command, &cwd, &reasons, Some(&context))
                            .await
                        {
                            Ok(r) => Some(r),
                            Err(e) => {
                                error = Some(format!("{e:#}"));
                                None
                            }
                        }
                    }
                    None => None,
                };
                let v = decisions::decide(TRUST_READ_ONLY, &screening, risk.as_ref());
                let reason = match (v.approved, error) {
                    (false, Some(e)) => format!("{} ({e})", v.reason),
                    (false, None) if self.judge.is_none() => {
                        "no es una herramienta de inspección conocida y no hay modelo juez configurado".into()
                    }
                    _ => v.reason,
                };
                (v.approved, v.by, reason, reasons, risk)
            }
        };
        call.decision = Some(ToolDecision { approved, by, reason, rule: None, flags, risk });
        if !approved {
            tracing::info!("seguridad: bloqueado: {command}");
            return;
        }
        let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
        let timeout = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_CHECK_TIMEOUT)
            .clamp(1, MAX_CHECK_TIMEOUT);
        tracing::info!("seguridad: prueba: {command}");
        let result: CommandResult = exec::run_as(
            &command,
            &home,
            Duration::from_secs(timeout),
            cancel.cancelled(),
            &self.sandbox,
            Profile::Inspect,
        )
        .await;
        call.result = Some(result);
    }
}

/// Herramientas del agente (formato OpenAI). Sin `run_check` cuando sólo
/// queda entregar el informe.
fn tools(with_checks: bool) -> Value {
    let severity = json!({ "type": "string", "enum": ["info", "low", "medium", "high", "critical"] });
    let mut list = Vec::new();
    if with_checks {
        list.push(json!({
            "type": "function",
            "function": {
                "name": "run_check",
                "description": "Run a READ-ONLY inspection command with `bash -c` on this machine (Debian, regular \
                                user, no sudo, filesystem and home mounted read-only, private /tmp, no Docker socket). \
                                Returns exit code and combined output (truncated). Commands that are not known \
                                inspection tools are reviewed by a safety judge and may be blocked.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": { "type": "string", "description": "The shell command to run." },
                        "purpose": { "type": "string", "description": "What you want to verify with it, in Spanish (shown to the user)." },
                        "timeout_secs": { "type": "integer", "description": "Max seconds (default 60, max 180)." }
                    },
                    "required": ["command", "purpose"]
                }
            }
        }));
    }
    list.push(json!({
        "type": "function",
        "function": {
            "name": "submit_report",
            "description": "Deliver the final security report (in Spanish). Call it exactly once, at the end.",
            "parameters": {
                "type": "object",
                "properties": {
                    "risk": severity,
                    "summary": { "type": "string", "description": "Markdown summary: overall state, most important issues, what is fine, limitations." },
                    "findings": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Stable kebab-case id, e.g. ssh-password-auth." },
                                "severity": severity,
                                "category": { "type": "string", "enum": ["red", "procesos", "recursos", "usuarios", "ssh", "persistencia", "paquetes", "kernel", "archivos", "escritorio", "sistema"] },
                                "title": { "type": "string" },
                                "detail": { "type": "string" },
                                "evidence": { "type": "string" },
                                "recommendation": { "type": "string" }
                            },
                            "required": ["severity", "category", "title", "detail"]
                        }
                    },
                    "actions": { "type": "array", "items": { "type": "string" }, "description": "Next steps in priority order." }
                },
                "required": ["risk", "summary", "findings", "actions"]
            }
        }
    }));
    Value::Array(list)
}

// ---------------------------------------------------------------- informe

#[derive(Deserialize)]
struct RawFinding {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    severity: Option<SecuritySeverity>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    evidence: Option<String>,
    #[serde(default)]
    recommendation: Option<String>,
}

#[derive(Deserialize)]
struct RawReport {
    risk: Option<SecuritySeverity>,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    findings: Vec<RawFinding>,
    #[serde(default)]
    actions: Vec<String>,
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(48).collect()
}

fn parse_report(arguments: &str) -> Result<SecurityReport> {
    let raw: RawReport = serde_json::from_str(arguments).map_err(|e| anyhow!("JSON inválido: {e}"))?;
    if raw.summary.trim().is_empty() {
        bail!("falta `summary`");
    }
    let some = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut findings: Vec<SecurityFinding> = raw
        .findings
        .into_iter()
        .filter(|f| !f.title.trim().is_empty())
        .map(|f| SecurityFinding {
            id: some(f.id).map(|i| slug(&i)).filter(|i| !i.is_empty()).unwrap_or_else(|| slug(&f.title)),
            severity: f.severity.unwrap_or_default(),
            category: some(f.category).unwrap_or_else(|| "sistema".into()),
            title: f.title.trim().to_string(),
            detail: f.detail.trim().to_string(),
            evidence: some(f.evidence),
            recommendation: some(f.recommendation),
        })
        .collect();
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    let risk = raw.risk.unwrap_or_else(|| super::worst(&findings));
    Ok(SecurityReport {
        risk,
        summary: raw.summary.trim().to_string(),
        findings,
        actions: raw.actions.into_iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
    })
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!("{}\n[… recortado]", s.chars().take(max).collect::<String>())
}

// ---------------------------------------------------------------- política

#[derive(Debug, PartialEq)]
enum Vet {
    /// Inspección conocida: corre directo.
    Run,
    /// Lo decide el juez, por estos motivos.
    Judge(Vec<String>),
    /// No corre nunca.
    Deny(String),
}

/// Cosas que el agente de seguridad no hace nunca (aunque sean "lecturas"):
/// las variables de entorno y la memoria de otros procesos pueden tener claves.
static FORBIDDEN: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r"environ\b", "no se leen variables de entorno de procesos (pueden tener claves)"),
        (r"/proc/[^\s/]+/(mem|maps|pagemap)\b|/proc/kcore|/dev/(k?mem|port)\b", "no se lee memoria de procesos"),
        (r"docker\.sock|podman\.sock|containerd\.sock", "el socket de contenedores equivale a root"),
        (r"\.config/ceci", "la config de ceci tiene las claves"),
    ]
    .into_iter()
    .map(|(re, why)| (Regex::new(re).unwrap(), why))
    .collect()
});

fn vet(command: &str) -> Vet {
    if let Some((_, why)) = FORBIDDEN.iter().find(|(re, _)| re.is_match(command)) {
        return Vet::Deny((*why).to_string());
    }
    let screening = screen::screen(command);
    if let Some(why) = screening.block() {
        return Vet::Deny(format!("regla absoluta: {why}"));
    }
    let commands = screen::simple_commands(command);
    if commands.is_empty() {
        return Vet::Deny("no hay ningún comando para ejecutar".into());
    }
    // Mirar permisos y dueños de rutas sensibles (~/.ssh, claves…) sin leer su
    // contenido es justo lo que tiene que hacer: eso no pasa por el juez.
    // Si todos los programas son de inspección (con argumentos ya revisados
    // acá), de la lista de vigilancia sólo importan las rutas sensibles.
    let metadata_only = commands.iter().all(|c| METADATA_ONLY.contains(&c.name.as_str()) && !c.dynamic);
    let all_inspection = commands.iter().all(|c| !c.dynamic && is_inspection(c));
    let mut reasons = if metadata_only {
        Vec::new()
    } else if all_inspection {
        // Leer cron, systemd, .bashrc o /proc/sys es parte del trabajo; leer secretos, no.
        let secret = |r: &String| SECRET_HINTS.iter().any(|h| r.contains(h));
        screen::sensitive_patterns(command).reasons().into_iter().filter(secret).collect()
    } else {
        screening.reasons()
    };
    for c in &commands {
        let why = if c.dynamic {
            Some("el programa sale de una variable o expansión".to_string())
        } else if c.raw.contains('/')
            && !c.raw.starts_with("/usr/")
            && !c.raw.starts_with("/bin/")
            && !c.raw.starts_with("/sbin/")
        {
            Some(format!("ejecuta `{}`, que no es una herramienta del sistema", c.raw))
        } else if !is_inspection(c) {
            Some(format!("`{}` no está en la lista de herramientas de inspección", c.name))
        } else {
            None
        };
        if let Some(w) = why.filter(|w| !reasons.contains(w)) {
            reasons.push(w);
        }
    }
    if reasons.is_empty() { Vet::Run } else { Vet::Judge(reasons) }
}

/// Motivos de la lista de vigilancia que hablan de secretos (ver `screen::PATTERNS`).
const SECRET_HINTS: &[&str] = &[
    "claves",
    "credenciales",
    ".env",
    "contraseñas",
    "variables de entorno",
    "navegador",
    "historial",
    "datos de ceci",
];

/// Programas que sólo miran metadatos (permisos, dueño, tamaño), no el contenido.
const METADATA_ONLY: &[&str] =
    &["stat", "ls", "namei", "getfacl", "lsattr", "test", "[", "find", "realpath", "readlink"];

/// Programas de sólo lectura (con los argumentos que no cambian nada).
fn is_inspection(c: &SimpleCommand) -> bool {
    let args: Vec<&str> = c.args.iter().map(String::as_str).collect();
    let sub = args.iter().copied().find(|a| !a.starts_with('-')).unwrap_or("");
    let has_any = |opts: &[&str]| args.iter().any(|a| opts.iter().any(|o| a == o || a.starts_with(&format!("{o}="))));
    match c.name.as_str() {
        // Archivos y texto.
        "cat" | "head" | "tail" | "grep" | "egrep" | "fgrep" | "zgrep" | "zcat" | "ls" | "stat" | "file"
        | "readlink" | "realpath" | "wc" | "sort" | "uniq" | "cut" | "tr" | "column" | "nl" | "diff" | "cmp"
        | "strings" | "od" | "xxd" | "hexdump" | "sha256sum" | "sha1sum" | "sha512sum" | "md5sum" | "b2sum"
        | "basename" | "dirname" | "echo" | "printf" | "true" | "false" | "test" | "[" | "jq" | "tree" | "du"
        | "namei" | "lsattr" | "getfacl" | "getcap" | "comm" | "fold" | "fmt" | "rev" | "tac" | "expand" => true,
        "find" => {
            !has_any(&["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"])
        }
        // Sistema, usuarios, hardware.
        "date"
        | "uptime"
        | "free"
        | "df"
        | "lsblk"
        | "lsusb"
        | "lspci"
        | "lscpu"
        | "lsmod"
        | "nproc"
        | "uname"
        | "id"
        | "groups"
        | "who"
        | "w"
        | "last"
        | "users"
        | "whoami"
        | "getent"
        | "findmnt"
        | "sensors"
        | "vmstat"
        | "iostat"
        | "mpstat"
        | "pidstat"
        | "lslocks"
        | "lsns"
        | "lsipc"
        | "lsinitramfs"
        | "systemd-detect-virt"
        | "systemd-analyze"
        | "printenv"
        | "locale"
        | "debsums"
        | "aa-status" => true,
        "hostname" => args.iter().all(|a| a.starts_with('-')),
        "hostnamectl" | "timedatectl" => matches!(sub, "" | "status" | "show"),
        "dmesg" => !has_any(&["-c", "-C", "--clear", "--read-clear", "-n", "--console-level", "-D", "-E"]),
        "sysctl" => !has_any(&["-w", "--write", "-p", "--load", "--system"]) && !args.iter().any(|a| a.contains('=')),
        "mokutil" => has_any(&["--sb-state"]) && args.len() == 1,
        "capsh" => args == ["--print"],
        // Procesos.
        "ps" | "pgrep" | "pstree" | "pidof" | "lsof" | "pmap" => true,
        "top" => has_any(&["-b"]),
        // Red.
        "ss" | "netstat" | "dig" | "host" | "nslookup" => !has_any(&["-K", "--kill"]),
        "ip" => !args.iter().any(|a| {
            matches!(
                *a,
                "add"
                    | "del"
                    | "delete"
                    | "set"
                    | "change"
                    | "replace"
                    | "flush"
                    | "append"
                    | "prepend"
                    | "exec"
                    | "save"
                    | "restore"
                    | "monitor"
                    | "attach"
                    | "detach"
            )
        }),
        "tailscale" => matches!(sub, "status" | "ip" | "version" | "netcheck" | "whois" | "dns"),
        "resolvectl" => matches!(sub, "" | "status" | "dns" | "domain" | "statistics"),
        // Servicios y logs.
        "systemctl" => matches!(
            sub,
            "" | "status"
                | "show"
                | "cat"
                | "list-units"
                | "list-unit-files"
                | "list-timers"
                | "list-sockets"
                | "list-dependencies"
                | "list-jobs"
                | "is-active"
                | "is-enabled"
                | "is-failed"
                | "is-system-running"
                | "get-default"
        ),
        "loginctl" => matches!(
            sub,
            "" | "list-sessions"
                | "list-users"
                | "list-seats"
                | "show-session"
                | "show-user"
                | "show-seat"
                | "session-status"
                | "user-status"
                | "seat-status"
        ),
        "journalctl" => !has_any(&[
            "--vacuum-size",
            "--vacuum-time",
            "--vacuum-files",
            "--rotate",
            "--flush",
            "--sync",
            "--relinquish-var",
            "--smart-relinquish-var",
            "--setup-keys",
            "--update-catalog",
        ]),
        "crontab" => args == ["-l"],
        "fail2ban-client" => matches!(sub, "status" | "ping" | "version" | "banned"),
        // Paquetes.
        "dpkg" => {
            !args.is_empty()
                && args.iter().filter(|a| a.starts_with('-')).all(|a| {
                    matches!(
                        *a,
                        "-l" | "-L"
                            | "-S"
                            | "-s"
                            | "-V"
                            | "-C"
                            | "--list"
                            | "--listfiles"
                            | "--search"
                            | "--status"
                            | "--verify"
                            | "--audit"
                            | "--print-architecture"
                            | "--get-selections"
                    )
                })
        }
        "dpkg-query" => true,
        "apt" => matches!(sub, "list" | "show" | "policy" | "search" | "depends" | "rdepends"),
        "apt-cache" => {
            matches!(sub, "policy" | "show" | "showpkg" | "depends" | "rdepends" | "search" | "madison" | "stats")
        }
        "apt-config" => sub == "dump",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(cmd: &str) -> bool {
        vet(cmd) == Vet::Run
    }

    #[test]
    fn inspection_commands_run_directly() {
        for cmd in [
            "ss -tulpn",
            "ps -eo pid,user,comm --sort=-%cpu | head -20",
            "systemctl list-units --type=service --state=running --no-pager",
            "journalctl -u ssh --since '-1 day' --no-pager | tail -50",
            "stat -c '%a %U %n' ~/.ssh ~/.ssh/authorized_keys",
            "find /etc/systemd/system -newer /etc/hostname -type f",
            "dpkg -S /usr/bin/passwd",
            "ip -j addr",
            "grep -E '^(PermitRootLogin|PasswordAuthentication)' /etc/ssh/sshd_config",
            "for f in /etc/cron.d/*; do head -5 \"$f\"; done",
            "apt list --upgradable 2>/dev/null | wc -l",
            "lsof -i -P -n | head",
            "timeout 10 tailscale status",
            "crontab -l",
            "cat ~/.bashrc /etc/crontab && ls -la ~/.config/systemd/user ~/.local/bin",
            "cat /proc/sys/kernel/kptr_restrict",
        ] {
            assert!(runs(cmd), "debería correr directo: {cmd} → {:?}", vet(cmd));
        }
    }

    #[test]
    fn anything_that_changes_or_executes_goes_to_the_judge() {
        for cmd in [
            "curl -s http://localhost:11434/api/tags",
            "find /tmp -name x -delete",
            "find / -exec sh -c id \\;",
            "systemctl stop ssh",
            "kill -9 1234",
            "ip link set eth0 down",
            "python3 -c 'print(1)'",
            "bash -c 'id'",
            "$CMD /etc",
            "./script.sh",
            "sed -n 1,20p /etc/ssh/sshd_config",
            "dpkg -i paquete.deb",
            "apt install nmap",
            "sysctl -w kernel.kptr_restrict=2",
            "cat ~/.ssh/id_ed25519",
            "grep -r token ~/.git-credentials",
            "tail ~/.bash_history",
            "cat .env",
            "ls -la ~/.ssh && cat ~/.ssh/config",
            "find ~/.ssh -type f -exec cat {} +",
            "crontab -r",
        ] {
            assert!(matches!(vet(cmd), Vet::Judge(_)), "debería ir al juez: {cmd} → {:?}", vet(cmd));
        }
    }

    #[test]
    fn secrets_and_container_sockets_are_never_touched() {
        for cmd in [
            "cat /proc/1234/environ",
            "tr '\\0' '\\n' < /proc/self/environ",
            "xxd /proc/1/mem | head",
            "curl --unix-socket /run/docker.sock http://x/containers/json",
            "cat ~/.config/ceci/worker.json",
            "rm -rf ~",
        ] {
            assert!(matches!(vet(cmd), Vet::Deny(_)), "debería bloquearse: {cmd} → {:?}", vet(cmd));
        }
    }

    #[test]
    fn report_is_parsed_leniently_and_sorted() {
        let r = parse_report(
            r#"{"risk":"medium","summary":" Todo bien salvo SSH. ","findings":[
                {"severity":"low","category":"kernel","title":"kptr_restrict en 0","detail":"x"},
                {"id":"SSH Password Auth","severity":"medium","title":"SSH acepta contraseñas","detail":"y","evidence":" "}
            ],"actions":["Desactivar contraseñas en SSH", " "]}"#,
        )
        .unwrap();
        assert_eq!(r.risk, SecuritySeverity::Medium);
        assert_eq!(r.summary, "Todo bien salvo SSH.");
        assert_eq!(r.findings[0].id, "ssh-password-auth");
        assert_eq!(r.findings[0].category, "sistema");
        assert_eq!(r.findings[0].evidence, None);
        assert_eq!(r.findings[1].id, "kptr-restrict-en-0");
        assert_eq!(r.actions, vec!["Desactivar contraseñas en SSH".to_string()]);
        assert!(parse_report(r#"{"risk":"low","summary":"","findings":[],"actions":[]}"#).is_err());
        assert!(parse_report("no es json").is_err());
    }
}
