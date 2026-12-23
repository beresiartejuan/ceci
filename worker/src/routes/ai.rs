//! Ajustes de IA: proveedores, modelos, agente y comandos.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use ceci_protocol::*;

use crate::state::{ApiResult, AppError, AppState, ai_settings_of, provider_of, update_config};
use crate::{agent, ai, cmd, config, exec, sandbox};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/settings", get(ai_settings))
        .route("/api/ai/defaults", put(ai_set_defaults))
        .route("/api/ai/providers", put(ai_upsert_provider))
        .route("/api/ai/providers/{id}", delete(ai_delete_provider))
        .route("/api/ai/providers/{id}/models", get(ai_models))
        .route("/api/ai/providers/{id}/decision-models", get(ai_decision_models))
        .route("/api/ai/agent", put(ai_set_agent))
        .route("/api/ai/tools", put(ai_set_tools))
        .route("/api/ai/tools/evaluate", post(ai_evaluate_command))
        .route("/api/ai/sandbox", get(ai_sandbox_status).put(ai_set_sandbox))
        .route("/api/ai/web", put(ai_set_web))
        .route("/api/ai/web/test", post(ai_test_web))
}

async fn ai_settings(State(st): State<AppState>) -> ApiResult<AiSettings> {
    Ok(Json(ai_settings_of(&st.config.read().unwrap())))
}

async fn ai_upsert_provider(State(st): State<AppState>, Json(input): Json<AiProviderInput>) -> ApiResult<AiSettings> {
    let id = input.id.trim().to_lowercase();
    if id.is_empty() || id.len() > 40 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(AppError::bad("el id sólo puede tener letras, números, - y _"));
    }
    let base_url = input.base_url.trim().trim_end_matches('/').to_string();
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(AppError::bad("la URL base tiene que empezar con http:// o https://"));
    }
    let name = Some(input.name.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
    let default_model = input.default_model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());

    update_config(&st, |cfg| {
        let existing = cfg.ai.providers.iter().position(|p| p.id == id);
        let mut provider = match existing {
            Some(i) => cfg.ai.providers[i].clone(),
            None => config::ProviderConfig {
                id: id.clone(),
                name: name.clone(),
                base_url: base_url.clone(),
                api_key: None,
                api_key_env: None,
                default_model: None,
                headers: Default::default(),
            },
        };
        provider.name = name;
        provider.base_url = base_url;
        provider.default_model = default_model;
        match input.api_key.as_deref().map(str::trim) {
            Some("") => provider.api_key = None,
            Some(key) => provider.api_key = Some(key.to_string()),
            None => {}
        }
        match existing {
            Some(i) => cfg.ai.providers[i] = provider,
            None => cfg.ai.providers.push(provider),
        }
        if cfg.ai.default_provider.is_none() {
            cfg.ai.default_provider = Some(id.clone());
        }
        Ok(())
    })
}

async fn ai_delete_provider(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<AiSettings> {
    update_config(&st, |cfg| {
        let before = cfg.ai.providers.len();
        cfg.ai.providers.retain(|p| p.id != id);
        if cfg.ai.providers.len() == before {
            return Err(AppError(StatusCode::NOT_FOUND, format!("no existe el proveedor {id}")));
        }
        if cfg.ai.default_provider.as_deref() == Some(id.as_str()) {
            cfg.ai.default_provider = cfg.ai.providers.first().map(|p| p.id.clone());
        }
        Ok(())
    })
}

async fn ai_set_defaults(State(st): State<AppState>, Json(d): Json<AiDefaults>) -> ApiResult<AiSettings> {
    update_config(&st, |cfg| {
        if let Some(id) = &d.default_provider
            && cfg.ai.provider(id).is_none()
        {
            return Err(AppError::bad(format!("no existe el proveedor {id}")));
        }
        cfg.ai.default_provider = d.default_provider;
        Ok(())
    })
}

async fn ai_set_agent(State(st): State<AppState>, Json(mut a): Json<AgentProfile>) -> ApiResult<AiSettings> {
    a.name = a.name.trim().to_string();
    if a.name.is_empty() {
        a.name = DEFAULT_AGENT_NAME.into();
    }
    if a.name.chars().count() > 40 {
        return Err(AppError::bad("el nombre puede tener hasta 40 caracteres"));
    }
    a.profile = a.profile.trim().to_string();
    if !(8_000..=2_000_000).contains(&a.context_limit) {
        return Err(AppError::bad("el límite de contexto va de 8.000 a 2.000.000 tokens"));
    }
    if a.compact_at < 4_000 || a.compact_at >= a.context_limit {
        return Err(AppError::bad(
            "la compactación tiene que empezar antes del límite de contexto (y desde 4.000 tokens)",
        ));
    }
    update_config(&st, |cfg| {
        // El modelo del agente se cambia desde el chat, no desde acá.
        a.provider_id = cfg.ai.agent.provider_id.clone();
        a.model = cfg.ai.agent.model.clone();
        cfg.ai.agent = a;
        Ok(())
    })
}

async fn ai_set_tools(State(st): State<AppState>, Json(t): Json<ToolSettings>) -> ApiResult<AiSettings> {
    if t.trust_level >= TRUST_LEVELS {
        return Err(AppError::bad(format!("el nivel de confianza va de 0 a {}", TRUST_LEVELS - 1)));
    }
    if !(5..=600).contains(&t.timeout_secs) {
        return Err(AppError::bad("el tiempo máximo tiene que estar entre 5 y 600 segundos"));
    }
    if let Some(cwd) = t.default_cwd.as_deref().filter(|c| !c.trim().is_empty()) {
        exec::resolve_cwd(Some(cwd), None).map_err(|e| AppError::bad(format!("{e:#}")))?;
    }
    update_config(&st, |cfg| {
        if let Some(id) = &t.decision_provider_id
            && cfg.ai.provider(id).is_none()
        {
            return Err(AppError::bad(format!("no existe el proveedor {id}")));
        }
        cfg.ai.tools = ToolSettings {
            decision_model: t.decision_model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            default_cwd: t.default_cwd.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            // El aislamiento y la web se guardan aparte (`PUT /api/ai/sandbox`, `PUT /api/ai/web`).
            sandbox: cfg.ai.tools.sandbox.clone(),
            web: cfg.ai.tools.web.clone(),
            tasks: cfg.ai.tools.tasks.clone(),
            ..t
        };
        Ok(())
    })
}

/// Búsqueda web: proveedor y su clave (la clave nunca vuelve al cliente).
async fn ai_set_web(State(st): State<AppState>, Json(input): Json<WebSettingsInput>) -> ApiResult<AiSettings> {
    update_config(&st, |cfg| {
        let id = config::web_key_id(input.provider);
        match input.api_key.as_deref().map(str::trim) {
            Some("") => {
                cfg.ai.web_keys.remove(id);
            }
            Some(k) => {
                cfg.ai.web_keys.insert(id.to_string(), k.to_string());
            }
            None => {}
        }
        if input.enabled && input.provider.needs_key() && cfg.ai.web_key(input.provider).is_none() {
            return Err(AppError::bad("ese buscador necesita una clave"));
        }
        cfg.ai.tools.web = WebSettings { enabled: input.enabled, provider: input.provider, has_key: false };
        Ok(())
    })
}

#[derive(serde::Deserialize)]
struct WebTest {
    query: String,
}

/// Una búsqueda de prueba con el buscador configurado.
async fn ai_test_web(State(st): State<AppState>, Json(t): Json<WebTest>) -> ApiResult<Vec<WebSearchResult>> {
    let (provider, key) = {
        let cfg = st.config.read().unwrap();
        let provider = cfg.ai.tools.web.provider;
        (provider, cfg.ai.web_key(provider))
    };
    let query = t.query.trim();
    if query.is_empty() {
        return Err(AppError::bad("escribí qué buscar"));
    }
    let results = crate::web::search(&st.http, provider, key.as_deref(), query, 5)
        .await
        .map_err(|e| AppError::bad(format!("{e:#}")))?;
    Ok(Json(results))
}

async fn ai_set_sandbox(State(st): State<AppState>, Json(s): Json<SandboxSettings>) -> ApiResult<AiSettings> {
    let s = sandbox::validate(s).map_err(|e| AppError::bad(format!("{e:#}")))?;
    update_config(&st, |cfg| {
        cfg.ai.tools.sandbox = s;
        Ok(())
    })
}

/// Qué hay instalado y una prueba real con la config actual.
async fn ai_sandbox_status(State(st): State<AppState>) -> ApiResult<SandboxStatus> {
    let settings = st.config.read().unwrap().ai.tools.sandbox.clone();
    let bwrap = match sandbox::bwrap_path() {
        Some(p) => {
            let p = p.to_string_lossy().into_owned();
            let out = cmd::run(&p, &["--version"], None).await.ok();
            Some(out.map(|o| o.stdout.trim().trim_start_matches("bubblewrap ").to_string()).unwrap_or_default())
        }
        None => None,
    };
    let home = dirs::home_dir().unwrap_or_else(|| "/".into());
    let probe = "test \"$(cat /proc/self/cgroup)\" != '' && echo ok";
    let r = exec::run(probe, &home, std::time::Duration::from_secs(15), std::future::pending(), &settings).await;
    let test_error = (r.exit_code != Some(0) || r.output.trim() != "ok").then(|| {
        Some(r.output.trim().to_string()).filter(|o| !o.is_empty()).unwrap_or_else(|| "la prueba falló".into())
    });
    // DNS: resolver un dominio conocido desde adentro, con la config actual.
    let dns = exec::run(
        "getent ahosts debian.org >/dev/null && echo ok",
        &home,
        std::time::Duration::from_secs(15),
        std::future::pending(),
        &settings,
    )
    .await;
    let dns_error = (dns.output.trim() != "ok").then(|| {
        let via = if settings.dns.is_empty() { "el DNS del sistema".to_string() } else { settings.dns.join(", ") };
        format!("no se pudo resolver debian.org desde adentro con {via}")
    });
    Ok(Json(SandboxStatus {
        bwrap,
        systemd_run: sandbox::systemd_run_path().is_some(),
        cpus: sandbox::cpus(),
        memory_total_mb: sandbox::memory_total_mb(),
        test_error,
        dns_error,
    }))
}

/// Prueba el juez con un comando, sin ejecutarlo.
async fn ai_evaluate_command(
    State(st): State<AppState>,
    Json(req): Json<EvaluateCommand>,
) -> ApiResult<CommandEvaluation> {
    let command = req.command.trim();
    if command.is_empty() {
        return Err(AppError::bad("escribí un comando"));
    }
    let ai_cfg = st.config.read().unwrap().ai.clone();
    let provider = ai_cfg.tools.decision_provider_id.as_deref().and_then(|id| ai_cfg.provider(id));
    let cwd = exec::resolve_cwd(None, ai_cfg.tools.default_cwd.as_deref())
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let ev = agent::evaluate(&st.http, &ai_cfg.tools, provider, command, &cwd, req.request.as_deref()).await;
    Ok(Json(CommandEvaluation {
        approved: ev.verdict.approved,
        by: ev.verdict.by,
        reason: ev.verdict.reason,
        rule: ev.rule,
        flags: ev.flags,
        risk: ev.risk,
        error: ev.error,
    }))
}

async fn ai_models(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Vec<String>> {
    let provider = provider_of(&st, &id)?;
    Ok(Json(
        ai::list_models(&st.http, &provider, &[])
            .await
            .map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?,
    ))
}

/// Modelos de decisión del proveedor (los que sirve la Decisions API).
async fn ai_decision_models(State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Vec<String>> {
    let provider = provider_of(&st, &id)?;
    let models = ai::list_models(&st.http, &provider, &[("output_modalities", "decisions")])
        .await
        .map_err(|e| AppError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(models))
}
