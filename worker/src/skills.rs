//! Mini skills del agente principal: convenciones cortas en markdown (dónde
//! van las notas, en qué formato, cómo buscarlas…) que el agente sigue
//! siempre igual, en cualquier conversación o canal.
//!
//! Se guardan como un archivo por skill en `$CECI_DATA_DIR/skills/<nombre>.md`
//! para que el usuario también las pueda leer y editar a mano:
//!
//! ```text
//! ---
//! description: Cuando el usuario pida algo de notas…
//! enabled: true
//! createdBy: agent
//! createdAt: 1766000000
//! updatedAt: 1766000000
//! updatedBy: agent
//! ---
//! <contenido en markdown>
//! ```
//!
//! Hay un caché en memoria que se vuelve a leer cuando cambia la carpeta
//! (nombres, tamaños o fechas de los archivos), así se notan las ediciones a mano.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use ceci_protocol::{Skill, SkillInput, SkillOrigin, WorkerEvent};
use regex::Regex;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::chats;

pub const MAX_SKILLS: usize = 60;
pub const MAX_NAME: usize = 40;
pub const MAX_DESCRIPTION: usize = 300;
pub const MAX_CONTENT: usize = 6000;

pub const TOOL_NAMES: [&str; 3] = ["read_skill", "save_skill", "delete_skill"];

/// Error de una operación sobre skills que no es de E/S: la API lo traduce a
/// 400 o 409.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillError {
    /// Datos inválidos (nombre, largo, secretos, tope de skills…).
    Invalid(String),
    /// Ya hay una skill con ese nombre.
    Exists(String),
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg) => f.write_str(msg),
            Self::Exists(name) => write!(f, "ya existe una skill llamada «{name}»"),
        }
    }
}

impl std::error::Error for SkillError {}

fn invalid(msg: impl Into<String>) -> anyhow::Error {
    SkillError::Invalid(msg.into()).into()
}

// ---------------------------------------------------------------- almacén

/// Huella de la carpeta: nombre, tamaño y fecha de cada `.md`. Si cambia,
/// hay que volver a leer.
type Signature = Vec<(String, u64, Option<SystemTime>)>;

struct Cache {
    signature: Option<Signature>,
    skills: BTreeMap<String, Skill>,
}

struct Inner {
    dir: PathBuf,
    events: broadcast::Sender<WorkerEvent>,
    cache: Mutex<Cache>,
}

/// Las mini skills. Clonarlo es barato.
#[derive(Clone)]
pub struct Skills(Arc<Inner>);

impl Skills {
    /// Skills en `$CECI_DATA_DIR/skills`.
    pub fn load(events: broadcast::Sender<WorkerEvent>) -> Result<Self> {
        Self::with_dir(chats::data_dir().join("skills"), events)
    }

    /// Skills en otra carpeta (para las pruebas).
    pub fn with_dir(dir: impl Into<PathBuf>, events: broadcast::Sender<WorkerEvent>) -> Result<Self> {
        let store = Self(Arc::new(Inner {
            dir: dir.into(),
            events,
            cache: Mutex::new(Cache { signature: None, skills: BTreeMap::new() }),
        }));
        // Leer ya avisa temprano si la carpeta no se puede leer.
        let mut cache = store.0.cache.lock().unwrap();
        store.refresh(&mut cache)?;
        drop(cache);
        Ok(store)
    }

    /// Todas las skills, ordenadas por nombre.
    pub fn list(&self) -> Vec<Skill> {
        self.with_cache(|c| c.skills.values().cloned().collect())
    }

    pub fn get(&self, name: &str) -> Option<Skill> {
        let name = normalize_name(name);
        self.with_cache(|c| c.skills.get(&name).cloned())
    }

    /// Crea una skill; error si ya existe una con ese nombre.
    pub fn create(&self, input: SkillInput, by: SkillOrigin) -> Result<Skill> {
        let input = validate(input)?;
        let mut cache = self.locked()?;
        if cache.skills.contains_key(&input.name) {
            return Err(SkillError::Exists(input.name).into());
        }
        if cache.skills.len() >= MAX_SKILLS {
            return Err(invalid(format!("ya hay {MAX_SKILLS} skills, que es el máximo: borrá alguna antes")));
        }
        let now = chats::now();
        let skill = Skill {
            name: input.name,
            description: input.description,
            content: input.content,
            enabled: input.enabled,
            created_by: by,
            created_at: now,
            updated_at: now,
            updated_by: by,
        };
        self.write(&mut cache, &skill)?;
        drop(cache);
        self.changed();
        Ok(skill)
    }

    /// Cambia una skill (puede renombrarla; error si el nombre nuevo ya
    /// existe). Conserva quién y cuándo la creó. `None` si no existe.
    pub fn update(&self, name: &str, input: SkillInput, by: SkillOrigin) -> Result<Option<Skill>> {
        let old_name = normalize_name(name);
        let input = validate(input)?;
        let mut cache = self.locked()?;
        let Some(old) = cache.skills.get(&old_name).cloned() else {
            return Ok(None);
        };
        if input.name != old_name && cache.skills.contains_key(&input.name) {
            return Err(SkillError::Exists(input.name).into());
        }
        let skill = Skill {
            name: input.name,
            description: input.description,
            content: input.content,
            enabled: input.enabled,
            updated_at: chats::now().max(old.created_at),
            updated_by: by,
            ..old
        };
        self.write(&mut cache, &skill)?;
        if skill.name != old_name {
            self.remove_file(&mut cache, &old_name)?;
        }
        drop(cache);
        self.changed();
        Ok(Some(skill))
    }

    /// Crea o reemplaza (lo que usa el agente). Devuelve la skill y si es nueva.
    pub fn save(&self, input: SkillInput, by: SkillOrigin) -> Result<(Skill, bool)> {
        let name = normalize_name(&input.name);
        // Si la borraron justo en el medio, `update` da `None` y se crea de nuevo.
        if self.get(&name).is_some()
            && let Some(skill) = self.update(&name, input.clone(), by)?
        {
            return Ok((skill, false));
        }
        Ok((self.create(input, by)?, true))
    }

    /// Borra una skill. `None` si no existía.
    pub fn delete(&self, name: &str) -> Result<Option<Skill>> {
        let name = normalize_name(name);
        let mut cache = self.locked()?;
        let Some(old) = cache.skills.get(&name).cloned() else {
            return Ok(None);
        };
        self.remove_file(&mut cache, &name)?;
        drop(cache);
        self.changed();
        Ok(Some(old))
    }

    // ------------------------------------------------------------ internos

    fn changed(&self) {
        let _ = self.0.events.send(WorkerEvent::SkillsChanged);
    }

    fn path_of(&self, name: &str) -> PathBuf {
        self.0.dir.join(format!("{name}.md"))
    }

    /// Lee el caché al día; si la carpeta no se puede leer, lo que había.
    fn with_cache<T>(&self, f: impl FnOnce(&Cache) -> T) -> T {
        let mut cache = self.0.cache.lock().unwrap();
        if let Err(e) = self.refresh(&mut cache) {
            tracing::warn!("no se pudieron leer las skills: {e:#}");
        }
        f(&cache)
    }

    /// El caché al día, bloqueado (para cambiarlo).
    fn locked(&self) -> Result<std::sync::MutexGuard<'_, Cache>> {
        let mut cache = self.0.cache.lock().unwrap();
        self.refresh(&mut cache)?;
        Ok(cache)
    }

    fn refresh(&self, cache: &mut Cache) -> Result<()> {
        let signature = signature(&self.0.dir)?;
        if cache.signature.as_ref() == Some(&signature) {
            return Ok(());
        }
        let mut skills = BTreeMap::new();
        for (file, _, mtime) in &signature {
            let name = file.trim_end_matches(".md");
            let path = self.0.dir.join(file);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let mtime = mtime.map(unix).unwrap_or_else(chats::now);
                    skills.insert(name.to_string(), parse(name, &text, mtime));
                }
                Err(e) => tracing::warn!("no se pudo leer la skill {}: {e}", path.display()),
            }
        }
        cache.skills = skills;
        cache.signature = Some(signature);
        Ok(())
    }

    fn write(&self, cache: &mut Cache, skill: &Skill) -> Result<()> {
        std::fs::create_dir_all(&self.0.dir)
            .with_context(|| format!("no se pudo crear la carpeta {}", self.0.dir.display()))?;
        let path = self.path_of(&skill.name);
        let tmp = self.0.dir.join(format!(".{}.md.tmp", skill.name));
        std::fs::write(&tmp, serialize(skill)).context("no se pudo guardar la skill")?;
        std::fs::rename(&tmp, &path).context("no se pudo guardar la skill")?;
        cache.skills.insert(skill.name.clone(), skill.clone());
        // Que la próxima lectura vuelva a mirar la carpeta.
        cache.signature = None;
        Ok(())
    }

    fn remove_file(&self, cache: &mut Cache, name: &str) -> Result<()> {
        match std::fs::remove_file(self.path_of(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("no se pudo borrar la skill"),
        }
        cache.skills.remove(name);
        cache.signature = None;
        Ok(())
    }
}

fn unix(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Los `.md` con nombre válido de la carpeta (vacía si no existe).
fn signature(dir: &Path) -> Result<Signature> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("no se pudo leer {}", dir.display())),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let Some(file) = entry.file_name().to_str().map(str::to_string) else { continue };
        let Some(stem) = file.strip_suffix(".md") else { continue };
        if !valid_name(stem) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        out.push((file, meta.len(), meta.modified().ok()));
    }
    out.sort();
    Ok(out)
}

// ---------------------------------------------------------------- formato

fn origin_str(o: SkillOrigin) -> &'static str {
    match o {
        SkillOrigin::User => "user",
        SkillOrigin::Agent => "agent",
    }
}

fn parse_origin(s: &str) -> Option<SkillOrigin> {
    match s.to_lowercase().as_str() {
        "user" | "usuario" => Some(SkillOrigin::User),
        "agent" | "agente" => Some(SkillOrigin::Agent),
        _ => None,
    }
}

fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Archivo de una skill: frontmatter y contenido.
pub fn serialize(skill: &Skill) -> String {
    format!(
        "---\ndescription: {}\nenabled: {}\ncreatedBy: {}\ncreatedAt: {}\nupdatedAt: {}\nupdatedBy: {}\n---\n{}\n",
        single_line(&skill.description),
        skill.enabled,
        origin_str(skill.created_by),
        skill.created_at,
        skill.updated_at,
        origin_str(skill.updated_by),
        skill.content.trim(),
    )
}

/// Lee un archivo de skill, tolerando ediciones a mano: lo que falta toma
/// un valor por defecto (activa, del usuario, fechas del archivo) y sin
/// frontmatter todo es contenido.
pub fn parse(name: &str, text: &str, mtime: u64) -> Skill {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut skill = Skill {
        name: name.to_string(),
        description: String::new(),
        content: String::new(),
        enabled: true,
        created_by: SkillOrigin::User,
        created_at: mtime,
        updated_at: mtime,
        updated_by: SkillOrigin::User,
    };
    let mut updated_by = None;
    let body = match split_frontmatter(text) {
        None => text,
        Some((front, body)) => {
            for line in front.lines() {
                let Some((key, value)) = line.split_once(':') else { continue };
                let value = unquote(value.trim());
                match key.trim() {
                    "description" => skill.description = single_line(value),
                    "enabled" => skill.enabled = !matches!(value.to_lowercase().as_str(), "false" | "no" | "0" | "off"),
                    "createdBy" => skill.created_by = parse_origin(value).unwrap_or(skill.created_by),
                    "createdAt" => skill.created_at = value.parse().unwrap_or(skill.created_at),
                    "updatedAt" => skill.updated_at = value.parse().unwrap_or(skill.updated_at),
                    "updatedBy" => updated_by = parse_origin(value),
                    _ => {}
                }
            }
            body
        }
    };
    skill.updated_by = updated_by.unwrap_or(skill.created_by);
    skill.content = body.trim().to_string();
    if skill.description.is_empty() {
        skill.description = fallback_description(&skill.content);
    }
    skill
}

fn unquote(s: &str) -> &str {
    for q in ['"', '\''] {
        if let Some(inner) = s.strip_prefix(q).and_then(|s| s.strip_suffix(q)) {
            return inner;
        }
    }
    s
}

/// `(frontmatter, resto)` si el texto empieza con un bloque `---`.
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    // Sin cierre: a la vista del archivo, es todo frontmatter.
    Some((rest, ""))
}

/// Primera línea con texto del contenido, sin marcas de título.
fn fallback_description(content: &str) -> String {
    let line = content.lines().map(|l| l.trim().trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("");
    line.chars().take(MAX_DESCRIPTION).collect()
}

// ---------------------------------------------------------------- validación

/// `[a-z0-9]+(-[a-z0-9]+)*`, hasta 40 caracteres.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn fold_accent(c: char) -> char {
    match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        _ => c,
    }
}

/// "Notas personales" → `notas-personales`: minúsculas, sin acentos y con
/// guiones en vez de espacios o `_`. No valida.
pub fn normalize_name(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars().map(fold_accent) {
        let c = if c.is_whitespace() || c == '_' { '-' } else { c };
        if c == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(c);
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

static SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"-----BEGIN [A-Z0-9 ]*-----",
        r"\bsk-[A-Za-z0-9_-]{16,}",
        r"\bghp_[A-Za-z0-9]{20,}",
        r"\bgithub_pat_[A-Za-z0-9_]{20,}",
        r"\bxox[abposr]-[A-Za-z0-9-]{10,}",
        r"\bAKIA[0-9A-Z]{16}\b",
        r"(?i)\b(password|passwd|contraseña|api[_-]?key)\s*[:=]\s*[^\s`<$\{\[(\x22'][^\s]{3,}",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("patrón de secreto válido"))
    .collect()
});

/// ¿Parece tener una clave, un token o una contraseña?
pub fn looks_like_secret(text: &str) -> bool {
    SECRET_PATTERNS.iter().any(|re| re.is_match(text))
}

/// Normaliza y valida lo que llega para guardar.
fn validate(input: SkillInput) -> Result<SkillInput> {
    let name = normalize_name(&input.name);
    if name.is_empty() {
        return Err(invalid("la skill necesita un nombre"));
    }
    if name.chars().count() > MAX_NAME {
        return Err(invalid(format!("el nombre puede tener hasta {MAX_NAME} caracteres")));
    }
    if !valid_name(&name) {
        return Err(invalid(format!(
            "nombre inválido «{name}»: usá sólo letras, números y guiones (por ejemplo `notas` o `lista-de-compras`)"
        )));
    }
    let description = single_line(&input.description);
    if description.is_empty() {
        return Err(invalid("falta la descripción: cuándo usar la skill, en una oración"));
    }
    if description.chars().count() > MAX_DESCRIPTION {
        return Err(invalid(format!("la descripción puede tener hasta {MAX_DESCRIPTION} caracteres")));
    }
    let content = input.content.trim().to_string();
    if content.is_empty() {
        return Err(invalid("la skill está vacía"));
    }
    if content.chars().count() > MAX_CONTENT {
        return Err(invalid(format!(
            "la skill puede tener hasta {MAX_CONTENT} caracteres: tiene que ser corta y práctica"
        )));
    }
    if looks_like_secret(&description) || looks_like_secret(&content) {
        return Err(invalid("parece que hay una clave, token o contraseña: no guardes secretos en una skill"));
    }
    Ok(SkillInput { name, description, content, enabled: input.enabled })
}

// ---------------------------------------------------------------- agente

/// Herramientas de las skills (formato OpenAI).
pub fn tools() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "read_skill",
                "description": "Read the full content of one of your mini skills (listed by name in the system prompt). \
                                Read it before acting in the area it covers and follow it.",
                "parameters": {
                    "type": "object",
                    "properties": { "name": { "type": "string", "description": "The skill name, e.g. \"notas\"." } },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "save_skill",
                "description": "Create a mini skill or replace an existing one with the same name: a short markdown \
                                convention you will always follow (what, where it lives under the user's home, file \
                                format, how to search it with CLI tools, a short example). Update the existing skill \
                                instead of creating a near-duplicate. Never include secrets. Tell the user in one line \
                                when you create or change one.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "kebab-case name, max 40 chars, e.g. \"notas\" or \"lista-de-compras\"." },
                        "description": { "type": "string", "description": "When to use it, in one sentence (max 300 chars). This is what you see in the index." },
                        "content": { "type": "string", "description": "The convention in markdown, short and practical (max 6000 chars)." }
                    },
                    "required": ["name", "description", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "delete_skill",
                "description": "Delete a mini skill by name. It does not touch the files the skill describes.",
                "parameters": {
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"]
                }
            }
        }
    ])
}

fn known_names(store: &Skills) -> String {
    let names: Vec<String> = store.list().into_iter().map(|s| format!("`{}`", s.name)).collect();
    if names.is_empty() { "there are no skills yet".into() } else { format!("existing skills: {}", names.join(", ")) }
}

/// Corre una herramienta de skills para el agente. Devuelve lo que recibe el modelo.
pub fn call(store: &Skills, tool: &str, args: &Value) -> Result<String> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
    match tool {
        "read_skill" => {
            let name = text("name");
            let Some(skill) = store.get(name) else {
                return Ok(format!("No skill named `{}` ({}).", normalize_name(name), known_names(store)));
            };
            if !skill.enabled {
                return Ok(format!(
                    "The skill `{}` is disabled by the user: don't follow it unless the user asks.",
                    skill.name
                ));
            }
            let author = match skill.created_by {
                SkillOrigin::User => " (written by the user: change it only if the user asks)",
                SkillOrigin::Agent => "",
            };
            Ok(format!("# Skill `{}`{author}\nWhen: {}\n\n{}", skill.name, skill.description, skill.content))
        }
        "save_skill" => {
            let existing = store.get(text("name"));
            let input = SkillInput {
                name: text("name").to_string(),
                description: text("description").to_string(),
                content: args.get("content").and_then(Value::as_str).unwrap_or("").to_string(),
                // El agente no reactiva una skill que el usuario apagó.
                enabled: existing.as_ref().is_none_or(|s| s.enabled),
            };
            let (skill, created) = store.save(input, SkillOrigin::Agent)?;
            let mut out = format!(
                "Skill {}: {}. Tell the user in one line that you {} it.",
                if created { "created" } else { "updated" },
                skill.name,
                if created { "created" } else { "updated" },
            );
            if !skill.enabled {
                out.push_str(" Note: it is disabled by the user, so it is not in your index.");
            }
            Ok(out)
        }
        "delete_skill" => {
            let name = text("name");
            match store.delete(name)? {
                Some(skill) => Ok(format!("Skill deleted: {}. Tell the user in one line.", skill.name)),
                None => Ok(format!("No skill named `{}` ({}).", normalize_name(name), known_names(store))),
            }
        }
        other => Err(anyhow!("herramienta de skills desconocida: {other}")),
    }
}

/// Bloque del prompt de sistema: qué son las mini skills y el índice de las activas.
pub fn prompt(store: &Skills) -> String {
    let active: Vec<Skill> = store.list().into_iter().filter(|s| s.enabled).collect();
    let mut out = String::from(
        "## Mini skills\n\
         Tenés una computadora: para notas, agenda, listas o seguimientos (gastos, lecturas, recordatorios con fecha…) \
         no pidas herramientas especiales. Diseñá una convención simple (carpeta bajo el HOME del usuario, formato de \
         archivo, cómo buscar y filtrar rápido con `rg`, `fd`, `jq`, `date`) y guardala con `save_skill`, así lo hacés \
         siempre igual en cualquier conversación y canal.\n",
    );
    if active.is_empty() {
        out.push_str("Todavía no hay skills.\n");
        out.push_str(
            "Una skill es corta y práctica (qué, dónde, formato, cómo buscar, un ejemplo), sin secretos; avisá en una \
             línea cuando crees o cambies una. La memoria guarda datos del usuario; las skills, CÓMO hacer las cosas.\n",
        );
        return out;
    }
    out.push_str(
        "- Antes de actuar en un área que tiene skill, leela con `read_skill` y seguila.\n\
         - Si la convención tiene que cambiar, actualizá la skill (no crees duplicados).\n\
         - Cortas y prácticas: qué, dónde, formato, cómo buscar, un ejemplo. Nunca secretos.\n\
         - Avisale al usuario en una línea cuando crees o cambies una.\n\
         - La memoria guarda datos del usuario; las skills, CÓMO hacer las cosas.\n\
         - Las que escribió el usuario mandan: cambialas sólo si te lo pide.\n\n\
         Skills disponibles:\n",
    );
    for s in &active {
        let mark = if s.created_by == SkillOrigin::User { " (del usuario)" } else { "" };
        out.push_str(&format!("- `{}`{mark}: {}\n", s.name, s.description));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("ceci-skills-{tag}-{}-{}", std::process::id(), chats::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(tag: &str) -> (TempDir, Skills, broadcast::Receiver<WorkerEvent>) {
        let dir = TempDir::new(tag);
        let (tx, rx) = broadcast::channel(16);
        let skills = Skills::with_dir(dir.0.join("skills"), tx).unwrap();
        (dir, skills, rx)
    }

    fn input(name: &str, description: &str, content: &str) -> SkillInput {
        SkillInput { name: name.into(), description: description.into(), content: content.into(), enabled: true }
    }

    fn sample() -> Skill {
        Skill {
            name: "notas".into(),
            description: "Cuando el usuario pida algo de notas".into(),
            content: "Las notas viven en ~/notas.\n\n---\nBuscar con `rg -i`.".into(),
            enabled: false,
            created_by: SkillOrigin::Agent,
            created_at: 100,
            updated_at: 200,
            updated_by: SkillOrigin::User,
        }
    }

    #[test]
    fn frontmatter_round_trip() {
        let skill = sample();
        let text = serialize(&skill);
        assert!(text.starts_with("---\ndescription: Cuando"));
        assert_eq!(parse("notas", &text, 999), skill);
    }

    #[test]
    fn description_is_single_line() {
        let mut skill = sample();
        skill.description = "una\ncosa\r\n  rara".into();
        let parsed = parse("notas", &serialize(&skill), 0);
        assert_eq!(parsed.description, "una cosa rara");
    }

    #[test]
    fn hand_edited_missing_fields() {
        let text = "---\ndescription: \"Para la agenda\"\ncreatedBy: agent\n---\n# Agenda\nEn ~/agenda\n";
        let s = parse("agenda", text, 42);
        assert_eq!(s.description, "Para la agenda");
        assert!(s.enabled);
        assert_eq!(s.created_by, SkillOrigin::Agent);
        assert_eq!(s.updated_by, SkillOrigin::Agent);
        assert_eq!((s.created_at, s.updated_at), (42, 42));
        assert_eq!(s.content, "# Agenda\nEn ~/agenda");

        let s = parse("x", "---\nenabled: no\nupdatedAt: nope\n---\nhola", 7);
        assert!(!s.enabled);
        assert_eq!(s.updated_at, 7);
        assert_eq!(s.description, "hola");
    }

    #[test]
    fn file_without_frontmatter() {
        let s = parse("compras", "\n# Lista de compras\n\nEn ~/compras.txt\n", 5);
        assert_eq!(s.description, "Lista de compras");
        assert_eq!(s.content, "# Lista de compras\n\nEn ~/compras.txt");
        assert_eq!(s.created_by, SkillOrigin::User);
        assert!(s.enabled);
    }

    #[test]
    fn name_normalization() {
        assert_eq!(normalize_name("  Notas personales "), "notas-personales");
        assert_eq!(normalize_name("Lecturas_Año"), "lecturas-ano");
        assert_eq!(normalize_name("Canción  Ñandú"), "cancion-nandu");
        assert_eq!(normalize_name("a - b"), "a-b");
        assert!(valid_name("lista-de-compras"));
        assert!(!valid_name("../etc"));
        assert!(!valid_name("a--b"));
        assert!(!valid_name("-a"));
        assert!(!valid_name(""));
    }

    #[test]
    fn validation() {
        let ok = |i: SkillInput| validate(i).map(|i| i.name);
        assert_eq!(ok(input("Notas personales", "d", "c")).unwrap(), "notas-personales");
        assert!(ok(input("notas/../x", "d", "c")).is_err());
        assert!(ok(input("   ", "d", "c")).is_err());
        assert!(ok(input(&"a".repeat(41), "d", "c")).is_err());
        assert!(ok(input(&"a".repeat(40), "d", "c")).is_ok());
        assert!(ok(input("n", "  ", "c")).is_err());
        assert!(ok(input("n", &"d".repeat(301), "c")).is_err());
        assert!(ok(input("n", "d", "\n \n")).is_err());
        assert!(ok(input("n", "d", &"c".repeat(6001))).is_err());
        let err = validate(input("n", "d", "")).unwrap_err();
        assert!(matches!(err.downcast_ref::<SkillError>(), Some(SkillError::Invalid(_))));
    }

    #[test]
    fn secret_detection() {
        for bad in [
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc",
            "la clave es sk-proj-abcdefghijklmnop1234",
            "token ghp_abcdefghijklmnopqrstuvwxyz12",
            "github_pat_11ABCDEFGHIJKLMNOPQRSTUV",
            "slack xoxb-1234567890-abcdef",
            "password: hunter22",
            "Contraseña = s3cret!",
            "api_key: abcd1234",
        ] {
            assert!(looks_like_secret(bad), "{bad}");
        }
        for fine in [
            "Las notas viven en ~/notas, buscá con `rg -i`",
            "No guardes `password:` en las notas",
            "password: <la del usuario>",
            "tags: trabajo, sk-ills",
            "Usá `pass show x` para la contraseña",
        ] {
            assert!(!looks_like_secret(fine), "{fine}");
        }
        let err = validate(input("n", "d", "password: hunter22")).unwrap_err();
        assert!(err.to_string().contains("no guardes secretos en una skill"));
    }

    #[test]
    fn create_get_list_delete() {
        let (_dir, skills, mut rx) = store("crud");
        assert!(skills.list().is_empty());
        let s = skills.create(input("Notas", "Para notas", "En ~/notas"), SkillOrigin::User).unwrap();
        assert_eq!(s.name, "notas");
        assert!(matches!(rx.try_recv(), Ok(WorkerEvent::SkillsChanged)));
        skills.create(input("agenda", "Para la agenda", "En ~/agenda"), SkillOrigin::Agent).unwrap();
        let names: Vec<_> = skills.list().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["agenda", "notas"]);
        assert_eq!(skills.get("NOTAS").unwrap().content, "En ~/notas");

        let err = skills.create(input("notas", "x", "y"), SkillOrigin::User).unwrap_err();
        assert!(matches!(err.downcast_ref::<SkillError>(), Some(SkillError::Exists(_))));

        assert!(skills.delete("notas").unwrap().is_some());
        assert!(skills.delete("notas").unwrap().is_none());
        assert!(skills.get("notas").is_none());
        assert!(!skills.0.dir.join("notas.md").exists());
    }

    #[test]
    fn upsert_keeps_creation() {
        let (_dir, skills, _rx) = store("upsert");
        let (first, created) = skills.save(input("gastos", "Gastos", "v1"), SkillOrigin::User).unwrap();
        assert!(created);
        let (second, created) = skills.save(input("Gastos", "Gastos del mes", "v2"), SkillOrigin::Agent).unwrap();
        assert!(!created);
        assert_eq!(second.created_at, first.created_at);
        assert_eq!(second.created_by, SkillOrigin::User);
        assert_eq!(second.updated_by, SkillOrigin::Agent);
        assert_eq!(second.content, "v2");
        assert_eq!(skills.list().len(), 1);
    }

    #[test]
    fn rename() {
        let (_dir, skills, _rx) = store("rename");
        skills.create(input("notas", "Notas", "c"), SkillOrigin::Agent).unwrap();
        skills.create(input("agenda", "Agenda", "c"), SkillOrigin::Agent).unwrap();
        let err = skills.update("notas", input("agenda", "x", "y"), SkillOrigin::User).unwrap_err();
        assert!(matches!(err.downcast_ref::<SkillError>(), Some(SkillError::Exists(_))));
        let s = skills.update("notas", input("Notas personales", "Notas", "c2"), SkillOrigin::User).unwrap().unwrap();
        assert_eq!(s.name, "notas-personales");
        assert_eq!(s.created_by, SkillOrigin::Agent);
        assert_eq!(s.updated_by, SkillOrigin::User);
        assert!(skills.get("notas").is_none());
        assert!(!skills.0.dir.join("notas.md").exists());
        assert!(skills.0.dir.join("notas-personales.md").exists());
        assert!(skills.update("nada", input("nada", "x", "y"), SkillOrigin::User).unwrap().is_none());
    }

    #[test]
    fn picks_up_hand_edits() {
        let (_dir, skills, _rx) = store("hand");
        skills.create(input("notas", "Notas", "viejo"), SkillOrigin::Agent).unwrap();
        assert_eq!(skills.get("notas").unwrap().content, "viejo");
        let dir = skills.0.dir.clone();
        std::fs::write(dir.join("notas.md"), "---\ndescription: Notas\n---\nnuevo contenido\n").unwrap();
        std::fs::write(dir.join("compras.md"), "Lista en ~/compras.txt").unwrap();
        std::fs::write(dir.join("Mal Nombre.md"), "x").unwrap();
        std::fs::write(dir.join("leeme.txt"), "x").unwrap();
        let notas = skills.get("notas").unwrap();
        assert_eq!(notas.content, "nuevo contenido");
        assert_eq!(notas.created_by, SkillOrigin::User);
        let names: Vec<_> = skills.list().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["compras", "notas"]);
    }

    #[test]
    fn max_skills() {
        let (_dir, skills, _rx) = store("max");
        for i in 0..MAX_SKILLS {
            skills.create(input(&format!("s{i}"), "d", "c"), SkillOrigin::Agent).unwrap();
        }
        assert!(skills.create(input("otra", "d", "c"), SkillOrigin::Agent).is_err());
        // Reemplazar una existente sigue andando.
        assert!(skills.save(input("s0", "d", "c2"), SkillOrigin::Agent).is_ok());
    }

    #[test]
    fn prompt_lists_only_enabled() {
        let (_dir, skills, _rx) = store("prompt");
        let empty = prompt(&skills);
        assert!(empty.contains("Mini skills"));
        assert!(empty.contains("Todavía no hay skills"));
        skills.create(input("notas", "Cuando pida notas", "c"), SkillOrigin::Agent).unwrap();
        let mut off = input("viejo", "Algo apagado", "c");
        off.enabled = false;
        skills.create(off, SkillOrigin::User).unwrap();
        let p = prompt(&skills);
        assert!(p.contains("- `notas`: Cuando pida notas"));
        assert!(!p.contains("viejo"));
        assert!(p.contains("read_skill"));
    }

    #[test]
    fn tool_calls() {
        let (_dir, skills, _rx) = store("tools");
        let defs = tools();
        let names: Vec<_> = defs.as_array().unwrap().iter().map(|d| d["function"]["name"].as_str().unwrap()).collect();
        assert_eq!(names, TOOL_NAMES);

        let out = call(&skills, "read_skill", &json!({ "name": "notas" })).unwrap();
        assert!(out.contains("No skill named `notas`") && out.contains("no skills yet"));

        let args = json!({ "name": "Notas", "description": "Cuando pida notas", "content": "En ~/notas" });
        let out = call(&skills, "save_skill", &args).unwrap();
        assert!(out.starts_with("Skill created: notas"), "{out}");
        assert!(out.contains("Tell the user"));
        let out = call(&skills, "save_skill", &args).unwrap();
        assert!(out.starts_with("Skill updated: notas"), "{out}");
        assert_eq!(skills.get("notas").unwrap().created_by, SkillOrigin::Agent);

        let out = call(&skills, "read_skill", &json!({ "name": "notas" })).unwrap();
        assert!(out.contains("Cuando pida notas") && out.contains("En ~/notas"));
        let out = call(&skills, "read_skill", &json!({ "name": "otra" })).unwrap();
        assert!(out.contains("`notas`"));

        // Apagada por el usuario: no se lee y el agente no la reactiva.
        skills.update("notas", SkillInput { enabled: false, ..input("notas", "d", "c") }, SkillOrigin::User).unwrap();
        let out = call(&skills, "read_skill", &json!({ "name": "notas" })).unwrap();
        assert!(out.contains("disabled"));
        call(&skills, "save_skill", &args).unwrap();
        assert!(!skills.get("notas").unwrap().enabled);

        let bad = json!({ "name": "x", "description": "d", "content": "password: hunter22" });
        assert!(call(&skills, "save_skill", &bad).is_err());

        let out = call(&skills, "delete_skill", &json!({ "name": "notas" })).unwrap();
        assert!(out.starts_with("Skill deleted: notas"));
        assert!(call(&skills, "nope", &json!({})).is_err());
    }
}
