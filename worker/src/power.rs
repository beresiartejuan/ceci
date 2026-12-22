//! Apagado remoto con `sudo poweroff`. La contraseña llega en el pedido, se
//! le pasa a sudo por stdin y se borra de la memoria: no se guarda, no va a
//! los logs ni a la línea de comandos. Si hay rutinas de apagado, se verifica
//! la contraseña primero y se la mantiene en memoria (y se borra) sólo
//! mientras corren.

use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use zeroize::Zeroizing;

pub enum PowerError {
    WrongPassword,
    NotAllowed,
    Other(anyhow::Error),
}

impl From<anyhow::Error> for PowerError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

impl From<std::io::Error> for PowerError {
    fn from(e: std::io::Error) -> Self {
        Self::Other(e.into())
    }
}

/// Verifica la contraseña sin apagar (`sudo … true`).
pub async fn check(password: &Zeroizing<String>) -> Result<(), PowerError> {
    sudo(password, "true").await
}

pub async fn poweroff(password: Zeroizing<String>) -> Result<(), PowerError> {
    sudo(&password, "poweroff").await
}

async fn sudo(password: &Zeroizing<String>, program: &str) -> Result<(), PowerError> {
    if password.is_empty() || password.contains(['\n', '\r']) {
        return Err(PowerError::WrongPassword);
    }
    // -S: contraseña por stdin. -k: ignora y no deja credenciales cacheadas.
    // -p '': sin prompt en stderr. Mensajes en inglés para interpretarlos.
    let mut child = Command::new("sudo")
        .args(["-S", "-k", "-p", "", "--", program])
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("no se pudo ejecutar sudo")?;
    {
        let mut stdin = child.stdin.take().context("sin stdin para sudo")?;
        let line = Zeroizing::new(format!("{}\n", password.as_str()));
        stdin.write_all(line.as_bytes()).await?;
        // Al soltar stdin, sudo ve EOF y no espera más intentos.
    }
    let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("sudo no respondió a tiempo"))??;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("incorrect password")
        || err.contains("Sorry, try again")
        || err.contains("no password was provided")
    {
        return Err(PowerError::WrongPassword);
    }
    if err.contains("not in the sudoers") || err.contains("not allowed") {
        return Err(PowerError::NotAllowed);
    }
    let msg = err.trim();
    if msg.is_empty() {
        return Err(PowerError::Other(anyhow::anyhow!("sudo {program} terminó con {}", out.status)));
    }
    Err(PowerError::Other(anyhow::anyhow!("sudo {program} falló: {msg}")))
}
