//! Repos locales bajo `{root}/{owner}/{name}`.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result, bail};
use ceci_protocol::{CommitInfo, LocalRepo};
use regex::Regex;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::cmd;

static NAME_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9._-]{1,100}$").unwrap());

/// Valida un nombre de owner o repo para que no pueda escapar de la raíz.
pub fn validate_name(name: &str) -> Result<()> {
    if name == "." || name == ".." || !NAME_RE.is_match(name) {
        bail!("nombre inválido: {name:?}");
    }
    Ok(())
}

/// Ruta de un repo dentro de la raíz, validada.
pub fn repo_path(root: &Path, owner: &str, name: &str) -> Result<PathBuf> {
    validate_name(owner)?;
    validate_name(name)?;
    Ok(root.join(owner).join(name))
}

fn is_git_repo(path: &Path) -> bool {
    path.join(".git").exists()
}

/// Busca todos los repos `{root}/{owner}/{name}` que tengan `.git`.
pub fn find_repos(root: &Path) -> Vec<(String, String, PathBuf)> {
    let mut found = Vec::new();
    let Ok(owners) = std::fs::read_dir(root) else { return found };
    for owner in owners.flatten() {
        let owner_name = owner.file_name().to_string_lossy().into_owned();
        if owner_name.starts_with('.') || !owner.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(repos) = std::fs::read_dir(owner.path()) else { continue };
        for repo in repos.flatten() {
            if !repo.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let path = repo.path();
            if is_git_repo(&path) {
                let name = repo.file_name().to_string_lossy().into_owned();
                found.push((owner_name.clone(), name, path));
            }
        }
    }
    found.sort_by(|a, b| (a.0.to_lowercase(), a.1.to_lowercase()).cmp(&(b.0.to_lowercase(), b.1.to_lowercase())));
    found
}

/// Espacio en disco real (bloques asignados), como `du -s`.
fn disk_usage(path: &Path) -> u64 {
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for entry in walkdir::WalkDir::new(path).follow_links(false).into_iter().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.nlink() > 1 && !meta.is_dir() && !seen.insert((meta.dev(), meta.ino())) {
            continue; // hardlink ya contado
        }
        total += meta.blocks() * 512;
    }
    total
}

pub async fn list(root: &Path) -> Vec<LocalRepo> {
    let root = root.to_path_buf();
    let found = tokio::task::spawn_blocking(move || find_repos(&root)).await.unwrap_or_default();

    let limit = Arc::new(Semaphore::new(8));
    let mut set = JoinSet::new();
    for (idx, (owner, name, path)) in found.into_iter().enumerate() {
        let limit = limit.clone();
        set.spawn(async move {
            let _permit = limit.acquire().await;
            (idx, inspect(owner, name, path).await)
        });
    }
    let mut repos: Vec<(usize, LocalRepo)> = set.join_all().await;
    repos.sort_by_key(|(idx, _)| *idx);
    repos.into_iter().map(|(_, r)| r).collect()
}

pub async fn inspect(owner: String, name: String, path: PathBuf) -> LocalRepo {
    let size_path = path.clone();
    let size = tokio::task::spawn_blocking(move || disk_usage(&size_path));

    let (status, head, remote) = tokio::join!(
        cmd::run("git", &["status", "--porcelain=v2", "--branch"], Some(&path)),
        cmd::run("git", &["log", "-1", "--format=%H%x1f%h%x1f%s%x1f%an%x1f%aI"], Some(&path)),
        cmd::run("git", &["config", "--get", "remote.origin.url"], Some(&path)),
    );

    let mut repo = LocalRepo {
        owner,
        name,
        path: path.to_string_lossy().into_owned(),
        size_bytes: 0,
        branch: None,
        upstream: None,
        ahead: None,
        behind: None,
        changed_files: 0,
        remote_url: None,
        head: None,
    };

    if let Some(out) = status.as_ref().ok().filter(|o| o.success) {
        for line in out.stdout.lines() {
            if let Some(b) = line.strip_prefix("# branch.head ") {
                repo.branch = (b != "(detached)").then(|| b.to_string());
            } else if let Some(u) = line.strip_prefix("# branch.upstream ") {
                repo.upstream = Some(u.to_string());
            } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
                let mut parts = ab.split_whitespace();
                repo.ahead = parts.next().and_then(|a| a.trim_start_matches('+').parse().ok());
                repo.behind = parts.next().and_then(|b| b.trim_start_matches('-').parse().ok());
            } else if !line.starts_with('#') && !line.is_empty() {
                repo.changed_files += 1;
            }
        }
    }

    if let Some(out) = head.as_ref().ok().filter(|o| o.success) {
        let f: Vec<&str> = out.stdout.trim_end().split('\x1f').collect();
        if f.len() == 5 {
            repo.head = Some(CommitInfo {
                hash: f[0].into(),
                short_hash: f[1].into(),
                subject: f[2].into(),
                author: f[3].into(),
                date: f[4].into(),
            });
        }
    }

    if let Some(out) = remote.as_ref().ok().filter(|o| o.success) {
        repo.remote_url = Some(out.stdout.trim().to_string()).filter(|s| !s.is_empty());
    }

    repo.size_bytes = size.await.unwrap_or(0);
    repo
}

/// Borra el repo local (nunca toca GitHub). Si la carpeta del owner queda
/// vacía, también la borra.
pub async fn delete(root: &Path, owner: &str, name: &str) -> Result<()> {
    let path = repo_path(root, owner, name)?;
    let canonical = path.canonicalize().context("el repo no existe")?;
    // Defensa extra contra symlinks que apunten fuera de la raíz.
    if canonical.parent().and_then(Path::parent) != Some(root) {
        bail!("la ruta del repo está fuera de la carpeta configurada");
    }
    if !is_git_repo(&canonical) {
        bail!("{} no es un repo git", canonical.display());
    }
    tokio::fs::remove_dir_all(&canonical).await?;
    let owner_dir = root.join(owner);
    if std::fs::read_dir(&owner_dir).is_ok_and(|mut d| d.next().is_none()) {
        let _ = tokio::fs::remove_dir(&owner_dir).await;
    }
    Ok(())
}
