//! Repos locales (listar, clonar, actualizar, borrar) y cuenta de GitHub.

use anyhow::Context;
use axum::extract::Query;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use ceci_protocol::*;
use serde::Deserialize;

use crate::state::{ApiResult, AppError, AppState};
use crate::{cmd, gh, repos};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/repos", get(list_repos))
        .route("/api/repos/clone", post(clone_repo))
        .route("/api/repos/{owner}/{name}", delete(delete_repo))
        .route("/api/repos/{owner}/{name}/pull", post(pull_repo))
        .route("/api/github/owners", get(gh_owners))
        .route("/api/github/repos", get(gh_repos))
        .route("/api/github/login/device", post(gh_login_device))
        .route("/api/github/login/token", post(gh_login_token))
        .route("/api/github/logout", post(gh_logout))
}

async fn list_repos(State(st): State<AppState>) -> ApiResult<Vec<LocalRepo>> {
    let root = st.root()?;
    Ok(Json(repos::list(&root).await))
}

async fn delete_repo(
    State(st): State<AppState>,
    Path((owner, name)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    let root = st.root()?;
    if st.jobs.busy(&owner, &name) {
        return Err(AppError(StatusCode::CONFLICT, format!("hay una operación en curso sobre {owner}/{name}")));
    }
    repos::delete(&root, &owner, &name).await.map_err(|e| AppError::bad(format!("{e:#}")))?;
    tracing::info!("repo borrado: {owner}/{name}");
    st.notify(WorkerEvent::ReposChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn clone_repo(State(st): State<AppState>, Json(r): Json<RepoRef>) -> ApiResult<Job> {
    let root = st.root()?;
    let dest = repos::repo_path(&root, &r.owner, &r.name).map_err(|e| AppError::bad(e.to_string()))?;
    if dest.exists() {
        return Err(AppError(StatusCode::CONFLICT, format!("{} ya existe", dest.display())));
    }
    std::fs::create_dir_all(root.join(&r.owner)).context("no se pudo crear la carpeta del owner")?;

    let mut c = cmd::command("gh");
    c.args(["repo", "clone", &format!("{}/{}", r.owner, r.name)]).arg(&dest).args(["--", "--progress"]);
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Clone { owner: r.owner, name: r.name }, c, move || {
        st2.notify(WorkerEvent::ReposChanged)
    })?;
    Ok(Json(job))
}

async fn pull_repo(State(st): State<AppState>, Path((owner, name)): Path<(String, String)>) -> ApiResult<Job> {
    let root = st.root()?;
    let path = repos::repo_path(&root, &owner, &name).map_err(|e| AppError::bad(e.to_string()))?;
    if !path.join(".git").exists() {
        return Err(AppError(StatusCode::NOT_FOUND, format!("{owner}/{name} no está descargado")));
    }
    let mut c = cmd::command("git");
    c.args(cmd::GH_CREDENTIAL_ARGS).args(["pull", "--ff-only", "--progress"]).current_dir(&path);
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Pull { owner, name }, c, move || st2.notify(WorkerEvent::ReposChanged))?;
    Ok(Json(job))
}

async fn gh_owners() -> ApiResult<Vec<String>> {
    Ok(Json(gh::owners().await?))
}

#[derive(Deserialize)]
struct OwnerQuery {
    owner: Option<String>,
}

async fn gh_repos(State(st): State<AppState>, Query(q): Query<OwnerQuery>) -> ApiResult<Vec<RemoteRepo>> {
    let owner = q.owner.filter(|o| !o.is_empty());
    if let Some(o) = &owner {
        repos::validate_name(o).map_err(|e| AppError::bad(e.to_string()))?;
    }
    let mut list = gh::remote_repos(owner.as_deref()).await?;
    if let Ok(root) = st.root() {
        for r in &mut list {
            r.cloned = root.join(&r.owner).join(&r.name).join(".git").exists();
        }
    }
    Ok(Json(list))
}

async fn gh_login_device(State(st): State<AppState>) -> ApiResult<Job> {
    let mut c = cmd::command("gh");
    c.args(["auth", "login", "--hostname", "github.com", "--git-protocol", "https", "--web", "--skip-ssh-key"])
        // No hay navegador en el worker: el código se muestra en el cliente.
        .env("BROWSER", "true")
        .env_remove("GH_PROMPT_DISABLED");
    let st2 = st.clone();
    let job = st.jobs.spawn_process(JobKind::Login, c, move || st2.notify(WorkerEvent::AuthChanged))?;
    Ok(Json(job))
}

async fn gh_login_token(State(st): State<AppState>, Json(body): Json<TokenLogin>) -> Result<StatusCode, AppError> {
    gh::login_with_token(&body.token).await.map_err(|e| AppError::bad(format!("{e:#}")))?;
    st.notify(WorkerEvent::AuthChanged);
    Ok(StatusCode::NO_CONTENT)
}

async fn gh_logout(State(st): State<AppState>) -> Result<StatusCode, AppError> {
    gh::logout().await?;
    st.notify(WorkerEvent::AuthChanged);
    Ok(StatusCode::NO_CONTENT)
}
