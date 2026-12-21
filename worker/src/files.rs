//! Búsqueda de archivos por nombre, limitada a `SEARCH_ROOTS`.
//!
//! Usa el crate `ignore` (el motor de recorrido de ripgrep y fd): recorre
//! en paralelo con varios hilos y poda carpetas pesadas como `node_modules`
//! sin entrar en ellas.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Result, bail};
use ceci_protocol::{FileEntry, FileKind, FileSearchRequest, FileSearchResponse, SEARCH_ROOTS, SearchRootsInfo};
use globset::{GlobBuilder, GlobMatcher};
use ignore::{WalkBuilder, WalkState};

const DEFAULT_LIMIT: u32 = 300;
const MAX_LIMIT: u32 = 5000;
const TIMEOUT: Duration = Duration::from_secs(20);

/// Carpetas que nunca se recorren: dependencias, builds, cachés y VCS.
pub const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".hg",
    ".svn",
    "target",
    ".cache",
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    ".mypy_cache",
    ".pytest_cache",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".parcel-cache",
    ".gradle",
    ".m2",
    ".npm",
    ".pnpm-store",
    ".yarn",
    ".cargo",
    ".rustup",
    "lost+found",
];

fn is_ignored_dir(name: &str) -> bool {
    IGNORED_DIRS.contains(&name)
}

/// `false` para las carpetas que hay que podar (no se entra en ellas).
fn keep_entry(e: &ignore::DirEntry) -> bool {
    !(e.depth() > 0 && e.file_type().is_some_and(|t| t.is_dir()) && is_ignored_dir(&e.file_name().to_string_lossy()))
}

pub fn roots_info() -> SearchRootsInfo {
    SearchRootsInfo {
        roots: SEARCH_ROOTS.iter().filter(|r| Path::new(r).is_dir()).map(|r| r.to_string()).collect(),
        ignored_dirs: IGNORED_DIRS.iter().map(|d| d.to_string()).collect(),
    }
}

/// Valida que cada raíz pedida esté dentro de `SEARCH_ROOTS` y quita las
/// que ya están contenidas en otra (para no recorrer dos veces).
pub fn resolve_roots(requested: &[String]) -> Result<Vec<PathBuf>> {
    let allowed: Vec<PathBuf> = SEARCH_ROOTS.iter().filter_map(|r| Path::new(r).canonicalize().ok()).collect();
    let mut roots = if requested.is_empty() {
        allowed.clone()
    } else {
        let mut out = Vec::new();
        for raw in requested {
            let path = Path::new(raw.trim())
                .canonicalize()
                .map_err(|_| anyhow::anyhow!("la carpeta {raw} no existe"))?;
            if !allowed.iter().any(|a| path.starts_with(a)) {
                bail!("{raw} está fuera de las carpetas permitidas ({})", SEARCH_ROOTS.join(", "));
            }
            out.push(path);
        }
        out
    };
    roots.sort();
    roots.dedup();
    let snapshot = roots.clone();
    roots.retain(|r| !snapshot.iter().any(|o| o != r && r.starts_with(o)));
    if roots.is_empty() {
        bail!("ninguna de las carpetas de búsqueda existe en el worker");
    }
    Ok(roots)
}

/// Cómo se compara el nombre de cada entrada.
pub enum Matcher {
    /// Todas las palabras tienen que aparecer (sin distinguir mayúsculas).
    Terms(Vec<String>),
    Glob(GlobMatcher),
}

impl Matcher {
    pub fn new(query: &str) -> Result<Self> {
        let query = query.trim();
        if query.chars().count() < 2 {
            bail!("escribí al menos 2 caracteres");
        }
        if query.contains(['*', '?', '[']) {
            let glob = GlobBuilder::new(query)
                .case_insensitive(true)
                .literal_separator(true)
                .build()
                .map_err(|e| anyhow::anyhow!("patrón inválido: {e}"))?;
            return Ok(Self::Glob(glob.compile_matcher()));
        }
        Ok(Self::Terms(query.split_whitespace().map(str::to_lowercase).collect()))
    }

    pub fn is_match(&self, name: &str) -> bool {
        match self {
            Self::Glob(g) => g.is_match(name),
            Self::Terms(terms) => {
                let name = name.to_lowercase();
                terms.iter().all(|t| name.contains(t.as_str()))
            }
        }
    }
}

pub fn search(req: &FileSearchRequest) -> Result<FileSearchResponse> {
    let start = Instant::now();
    let matcher = Matcher::new(&req.query)?;
    let roots = resolve_roots(&req.roots)?;
    let limit = req.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let kind = req.kind;

    let mut builder = WalkBuilder::new(&roots[0]);
    for r in &roots[1..] {
        builder.add(r);
    }
    builder
        // Sin .gitignore & co: buscamos archivos del disco, no de un repo.
        .standard_filters(false)
        .hidden(!req.include_hidden)
        .follow_links(false)
        .threads(std::thread::available_parallelism().map_or(4, |n| n.get().min(8)))
        .filter_entry(keep_entry);

    let results = Arc::new(Mutex::new(Vec::new()));
    let found = Arc::new(AtomicUsize::new(0));
    let scanned = Arc::new(AtomicU64::new(0));
    let truncated = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    let matcher = Arc::new(matcher);
    let deadline = start + TIMEOUT;

    builder.build_parallel().run(|| {
        let (results, found, scanned, truncated, timed_out, matcher) =
            (results.clone(), found.clone(), scanned.clone(), truncated.clone(), timed_out.clone(), matcher.clone());
        Box::new(move |entry| {
            let Ok(entry) = entry else { return WalkState::Continue }; // sin permisos, etc.
            let n = scanned.fetch_add(1, Ordering::Relaxed);
            if n % 4096 == 0 && Instant::now() > deadline {
                timed_out.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            if entry.depth() == 0 {
                return WalkState::Continue;
            }
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            let wanted = match kind {
                FileKind::Any => true,
                FileKind::File => !is_dir,
                FileKind::Dir => is_dir,
            };
            let name = entry.file_name().to_string_lossy();
            if !wanted || !matcher.is_match(&name) {
                return WalkState::Continue;
            }
            if found.fetch_add(1, Ordering::Relaxed) >= limit {
                truncated.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            let meta = entry.metadata().ok();
            results.lock().unwrap().push(FileEntry {
                path: entry.path().to_string_lossy().into_owned(),
                name: name.into_owned(),
                is_dir,
                size_bytes: meta.as_ref().filter(|m| m.is_file()).map(|m| m.len()),
                modified: meta
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs()),
            });
            WalkState::Continue
        })
    });

    let mut entries = std::mem::take(&mut *results.lock().unwrap());
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(FileSearchResponse {
        entries,
        truncated: truncated.load(Ordering::Relaxed),
        timed_out: timed_out.load(Ordering::Relaxed),
        scanned: scanned.load(Ordering::Relaxed),
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_match_all_words_case_insensitive() {
        let m = Matcher::new("Report 2024").unwrap();
        assert!(m.is_match("annual-REPORT-2024.pdf"));
        assert!(!m.is_match("report-2023.pdf"));
    }

    #[test]
    fn glob_matches_name_only() {
        let m = Matcher::new("*.PDF").unwrap();
        assert!(m.is_match("doc.pdf"));
        assert!(!m.is_match("doc.pdf.bak"));
    }

    #[test]
    fn rejects_too_short_query() {
        assert!(Matcher::new(" a ").is_err());
    }

    #[test]
    fn rejects_roots_outside_allowed() {
        assert!(resolve_roots(&["/etc".into()]).is_err());
        assert!(resolve_roots(&["/home/../etc".into()]).is_err());
    }

    #[test]
    fn nested_roots_are_collapsed() {
        let home = Path::new("/home");
        if !home.is_dir() {
            return;
        }
        let roots = resolve_roots(&["/home".into(), "/home/".into()]).unwrap();
        assert_eq!(roots, vec![home.canonicalize().unwrap()]);
    }

    #[test]
    fn ignored_dirs_are_pruned() {
        let tmp = std::env::temp_dir().join(format!("ceci-files-test-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("node_modules/pkg")).unwrap();
        std::fs::create_dir_all(tmp.join("src")).unwrap();
        std::fs::write(tmp.join("node_modules/pkg/needle.txt"), "").unwrap();
        std::fs::write(tmp.join("src/needle.txt"), "").unwrap();

        // Recorremos el directorio temporal con el mismo filtro que `search`.
        let found: Vec<_> = WalkBuilder::new(&tmp)
            .standard_filters(false)
            .filter_entry(keep_entry)
            .build()
            .flatten()
            .filter(|e| e.file_name() == "needle.txt")
            .map(|e| e.into_path())
            .collect();
        std::fs::remove_dir_all(&tmp).unwrap();
        assert_eq!(found, vec![tmp.join("src/needle.txt")]);
    }
}
