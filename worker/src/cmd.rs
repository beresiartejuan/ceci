//! Helpers para ejecutar comandos externos (git, gh).

use std::path::Path;
use std::process::Stdio;

use anyhow::{Result, bail};
use tokio::process::Command;

/// Credenciales de `gh` sólo para este comando de git, sin tocar ~/.gitconfig.
pub const GH_CREDENTIAL_ARGS: [&str; 4] = [
    "-c",
    "credential.https://github.com.helper=",
    "-c",
    "credential.https://github.com.helper=!gh auth git-credential",
];

pub fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("NO_COLOR", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    cmd
}

pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub async fn run(program: &str, args: &[&str], cwd: Option<&Path>) -> Result<Output> {
    let mut cmd = command(program);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd.output().await?;
    Ok(Output {
        success: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Igual que `run` pero falla si el comando sale con error, devolviendo stdout.
pub async fn run_ok(program: &str, args: &[&str], cwd: Option<&Path>) -> Result<String> {
    let out = run(program, args, cwd).await?;
    if !out.success {
        let msg = out.stderr.trim();
        bail!("{program} falló: {}", if msg.is_empty() { out.stdout.trim() } else { msg });
    }
    Ok(out.stdout)
}
