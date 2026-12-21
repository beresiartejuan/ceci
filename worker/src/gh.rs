//! Integración con el CLI de GitHub (`gh`).

use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use ceci_protocol::{GhStatus, RemoteRepo};
use regex::Regex;
use serde::Deserialize;
use tokio::io::AsyncWriteExt;

use crate::cmd;

static ACCOUNT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Logged in to github\.com (?:account|as) ([A-Za-z0-9-]+)").unwrap());

pub async fn status() -> GhStatus {
    let Ok(version) = cmd::run("gh", &["--version"], None).await else {
        return GhStatus::default(); // gh no instalado
    };
    let version = version.stdout.lines().next().map(|l| l.trim().to_string());

    let mut st = GhStatus { installed: true, version, ..Default::default() };
    if let Ok(out) = cmd::run("gh", &["auth", "status", "--hostname", "github.com"], None).await {
        // Según la versión de gh, la salida va a stdout o stderr.
        let text = format!("{}\n{}", out.stdout, out.stderr);
        st.logged_in = out.success;
        st.account = ACCOUNT_RE.captures(&text).map(|c| c[1].to_string());
    }
    st
}

/// La cuenta logueada más las organizaciones a las que pertenece.
pub async fn owners() -> Result<Vec<String>> {
    let user = cmd::run_ok("gh", &["api", "user", "--jq", ".login"], None).await?;
    let mut owners = vec![user.trim().to_string()];
    if let Ok(orgs) = cmd::run_ok("gh", &["api", "user/orgs", "--paginate", "--jq", ".[].login"], None).await {
        owners.extend(orgs.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from));
    }
    Ok(owners)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhRepo {
    name: String,
    owner: GhLogin,
    description: Option<String>,
    is_private: bool,
    is_fork: bool,
    is_archived: bool,
    disk_usage: Option<u64>,
    updated_at: Option<String>,
    url: String,
    primary_language: Option<GhName>,
}
#[derive(Deserialize)]
struct GhLogin {
    login: String,
}
#[derive(Deserialize)]
struct GhName {
    name: String,
}

pub async fn remote_repos(owner: Option<&str>) -> Result<Vec<RemoteRepo>> {
    let mut args = vec!["repo", "list"];
    if let Some(o) = owner {
        args.push(o);
    }
    args.extend([
        "--limit",
        "1000",
        "--json",
        "name,owner,description,isPrivate,isFork,isArchived,diskUsage,updatedAt,url,primaryLanguage",
    ]);
    let out = cmd::run_ok("gh", &args, None).await?;
    let raw: Vec<GhRepo> = serde_json::from_str(&out).context("respuesta inesperada de gh repo list")?;
    Ok(raw
        .into_iter()
        .map(|r| RemoteRepo {
            owner: r.owner.login,
            name: r.name,
            description: r.description.filter(|d| !d.is_empty()),
            is_private: r.is_private,
            is_fork: r.is_fork,
            is_archived: r.is_archived,
            disk_usage_kb: r.disk_usage.unwrap_or(0),
            updated_at: r.updated_at,
            url: r.url,
            language: r.primary_language.map(|l| l.name),
            cloned: false,
        })
        .collect())
}

pub async fn login_with_token(token: &str) -> Result<()> {
    let token = token.trim();
    if token.is_empty() {
        bail!("el token está vacío");
    }
    let mut child = cmd::command("gh")
        .args(["auth", "login", "--hostname", "github.com", "--git-protocol", "https", "--with-token"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().context("sin stdin")?;
    stdin.write_all(token.as_bytes()).await?;
    stdin.write_all(b"\n").await?;
    drop(stdin);
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("gh auth login falló: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub async fn logout() -> Result<()> {
    cmd::run_ok("gh", &["auth", "logout", "--hostname", "github.com"], None).await?;
    Ok(())
}
