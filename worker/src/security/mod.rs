//! Escaneos de seguridad del worker, en dos fases separadas:
//!
//! 1. [`scan`]: **relevamiento mecánico**, sin IA. Mide CPU y memoria todo el
//!    tiempo, revisa procesos, saca tres fotos de la red con un minuto de
//!    diferencia y junta usuarios, SSH, persistencia, paquetes, kernel,
//!    permisos… Con reglas fijas saca los primeros hallazgos.
//! 2. [`review`]: el **agente de seguridad** ([`analyst`], distinto del agente
//!    principal y reutilizable para otras tareas) interpreta el relevamiento,
//!    hace sus propias pruebas de sólo lectura y entrega un informe.
//!
//! Sólo se lanza a mano desde la app (`POST /api/security/scans`): no hay
//! herramienta para el agente principal ni disparador de rutinas. Los
//! escaneos se guardan en `$CECI_DATA_DIR/security/<id>.json`.

pub mod analyst;
mod review;
pub mod scan;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use ceci_protocol::{
    ScanData, ScanStatus, SecurityScan, SecurityScanSummary, SecuritySeverity, StepState, WorkerEvent,
};
use tokio::sync::{broadcast, watch};

use crate::chats;
use crate::state::{AppError, AppState};

/// Cuántos escaneos se guardan (los más viejos se borran).
const KEEP: usize = 20;

/// Milisegundos Unix.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn dir() -> PathBuf {
    chats::data_dir().join("security")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

fn path_of(id: &str) -> PathBuf {
    dir().join(format!("{id}.json"))
}

fn save(scan: &SecurityScan) -> Result<()> {
    let dir = dir();
    std::fs::create_dir_all(&dir)?;
    let path = path_of(&scan.id);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(scan)?)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

fn load(path: &Path) -> Result<SecurityScan> {
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).with_context(|| format!("{} está dañado", path.display()))
}

/// Todos los escaneos guardados, del más nuevo al más viejo.
fn load_all() -> Vec<SecurityScan> {
    let Ok(entries) = std::fs::read_dir(dir()) else { return Vec::new() };
    let mut scans: Vec<SecurityScan> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| load(&p).map_err(|e| tracing::warn!("{e:#}")).ok())
        .collect();
    scans.sort_by_key(|s| std::cmp::Reverse(s.started_at));
    scans
}

/// Resumen para la lista.
pub fn summary(scan: &SecurityScan) -> SecurityScanSummary {
    let report = scan.analysis.as_ref().and_then(|a| a.report.as_ref());
    let findings = report.map_or(&scan.data.findings, |r| &r.findings);
    let mut counts = [0u32; 5];
    for f in findings {
        counts[f.severity as usize] += 1;
    }
    SecurityScanSummary {
        id: scan.id.clone(),
        started_at: scan.started_at,
        finished_at: scan.finished_at,
        status: scan.status,
        risk: report.map(|r| r.risk),
        counts,
    }
}

// ---------------------------------------------------------------- cancelación

/// Aviso de cancelación que comparten las dos fases.
#[derive(Clone)]
pub struct Cancel(watch::Receiver<bool>);

impl Cancel {
    fn new() -> (watch::Sender<bool>, Self) {
        let (tx, rx) = watch::channel(false);
        (tx, Self(rx))
    }

    pub fn is_cancelled(&self) -> bool {
        *self.0.borrow()
    }

    /// Se resuelve cuando se cancela (nunca, si no se cancela).
    pub async fn cancelled(&self) {
        let mut rx = self.0.clone();
        if rx.wait_for(|c| *c).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Espera `d`; devuelve `false` si se canceló mientras tanto.
    pub async fn sleep(&self, d: std::time::Duration) -> bool {
        tokio::select! {
            () = tokio::time::sleep(d) => !self.is_cancelled(),
            () = self.cancelled() => false,
        }
    }
}

// ---------------------------------------------------------------- escaneo en curso

/// Acceso al escaneo en curso: cada cambio se guarda y se avisa a la app.
#[derive(Clone)]
pub struct ScanHandle {
    scan: Arc<Mutex<SecurityScan>>,
    events: broadcast::Sender<WorkerEvent>,
}

impl ScanHandle {
    fn new(scan: SecurityScan, events: broadcast::Sender<WorkerEvent>) -> Self {
        Self { scan: Arc::new(Mutex::new(scan)), events }
    }

    /// Copia del estado actual.
    pub fn snapshot(&self) -> SecurityScan {
        self.scan.lock().unwrap().clone()
    }

    /// Cambia el escaneo, lo guarda y avisa.
    pub fn update(&self, f: impl FnOnce(&mut SecurityScan)) {
        let (id, status) = {
            let mut scan = self.scan.lock().unwrap();
            f(&mut scan);
            if let Err(e) = save(&scan) {
                tracing::warn!("no se pudo guardar el escaneo {}: {e:#}", scan.id);
            }
            (scan.id.clone(), scan.status)
        };
        let _ = self.events.send(WorkerEvent::SecurityScanChanged { id, status });
    }

    /// Cambia los datos del relevamiento.
    pub fn data(&self, f: impl FnOnce(&mut ScanData)) {
        self.update(|s| f(&mut s.data));
    }

    /// Cambia el estado de un paso (por su `key`).
    pub fn step(&self, key: &str, state: StepState, note: Option<String>) {
        self.update(|s| {
            if let Some(step) = s.steps.iter_mut().find(|st| st.key == key) {
                step.state = state;
                step.note = note;
            }
        });
    }
}

// ---------------------------------------------------------------- servicio

struct Running {
    id: String,
    cancel: watch::Sender<bool>,
}

/// Escaneos de seguridad: a lo sumo uno corriendo a la vez.
#[derive(Clone, Default)]
pub struct Security {
    running: Arc<Mutex<Option<Running>>>,
}

impl Security {
    /// Cierra los escaneos que quedaron a medias (el worker se reinició).
    pub fn init() -> Self {
        for mut scan in load_all().into_iter().filter(|s| s.status.is_running()) {
            scan.status = ScanStatus::Failed;
            scan.error = Some("el worker se reinició mientras corría".into());
            scan.finished_at.get_or_insert_with(now_ms);
            for step in scan.steps.iter_mut().filter(|s| matches!(s.state, StepState::Running | StepState::Pending)) {
                step.state = StepState::Skipped;
            }
            if let Some(a) = scan.analysis.as_mut().filter(|a| a.finished_at.is_none()) {
                a.finished_at = Some(now_ms());
                a.error.get_or_insert_with(|| "el worker se reinició mientras corría".into());
            }
            if let Err(e) = save(&scan) {
                tracing::warn!("{e:#}");
            }
        }
        Self::default()
    }

    pub fn list(&self) -> Vec<SecurityScanSummary> {
        load_all().iter().map(summary).collect()
    }

    pub fn get(&self, id: &str) -> Result<SecurityScan, AppError> {
        if !valid_id(id) {
            return Err(AppError::bad("id inválido"));
        }
        load(&path_of(id)).map_err(|_| AppError(axum::http::StatusCode::NOT_FOUND, "no existe ese escaneo".into()))
    }

    pub fn delete(&self, id: &str) -> Result<(), AppError> {
        self.get(id)?;
        if self.running.lock().unwrap().as_ref().is_some_and(|r| r.id == id) {
            return Err(AppError(axum::http::StatusCode::CONFLICT, "ese escaneo está corriendo".into()));
        }
        std::fs::remove_file(path_of(id)).context("no se pudo borrar el escaneo")?;
        Ok(())
    }

    pub fn cancel(&self, id: &str) -> Result<(), AppError> {
        match self.running.lock().unwrap().as_ref() {
            Some(r) if r.id == id => {
                let _ = r.cancel.send(true);
                Ok(())
            }
            _ => Err(AppError(axum::http::StatusCode::CONFLICT, "ese escaneo no está corriendo".into())),
        }
    }

    /// Marca uno como en curso, o 409 si ya hay otro.
    fn claim(&self, id: &str) -> Result<Cancel, AppError> {
        let mut running = self.running.lock().unwrap();
        if running.is_some() {
            return Err(AppError(axum::http::StatusCode::CONFLICT, "ya hay un escaneo de seguridad corriendo".into()));
        }
        let (tx, cancel) = Cancel::new();
        *running = Some(Running { id: id.to_string(), cancel: tx });
        Ok(cancel)
    }

    fn release(&self) {
        self.running.lock().unwrap().take();
    }

    fn prune() {
        for old in load_all().into_iter().skip(KEEP).filter(|s| !s.status.is_running()) {
            let _ = std::fs::remove_file(path_of(&old.id));
        }
    }
}

/// Escaneo nuevo: fase 1 y, si `analyze`, fase 2. Devuelve el escaneo recién creado.
pub fn start(st: &AppState, analyze: bool) -> Result<SecurityScan, AppError> {
    // Antes de empezar: el análisis necesita un modelo.
    if analyze {
        review::model_for(st)?;
    }
    let id = chats::new_id();
    let cancel = st.security.claim(&id)?;
    let scan = SecurityScan {
        id: id.clone(),
        started_at: now_ms(),
        status: ScanStatus::Collecting,
        steps: scan::steps(),
        ..Default::default()
    };
    if let Err(e) = save(&scan) {
        st.security.release();
        return Err(e.into());
    }
    Security::prune();
    let handle = ScanHandle::new(scan.clone(), st.events.clone());
    handle.update(|_| {});
    let st = st.clone();
    tokio::spawn(async move {
        let _busy = st.activity.busy();
        tracing::info!("escaneo de seguridad {id}: relevamiento");
        let collected = scan::collect(&handle, &cancel).await;
        let outcome = match collected {
            _ if cancel.is_cancelled() => Err(None),
            Err(e) => Err(Some(format!("{e:#}"))),
            Ok(()) if analyze => {
                handle.update(|s| s.status = ScanStatus::Analyzing);
                tracing::info!("escaneo de seguridad {id}: análisis");
                review::run(&st, &handle, &cancel).await;
                if cancel.is_cancelled() { Err(None) } else { Ok(()) }
            }
            Ok(()) => Ok(()),
        };
        finish(&handle, outcome);
        st.security.release();
        tracing::info!("escaneo de seguridad {id}: terminado");
    });
    Ok(scan)
}

/// Repite sólo la fase 2 sobre un escaneo terminado.
pub fn reanalyze(st: &AppState, id: &str) -> Result<SecurityScan, AppError> {
    let mut scan = st.security.get(id)?;
    if scan.status.is_running() {
        return Err(AppError(axum::http::StatusCode::CONFLICT, "ese escaneo todavía está corriendo".into()));
    }
    if scan.steps.iter().all(|s| s.state != StepState::Done) {
        return Err(AppError::bad("ese escaneo no tiene relevamiento para analizar"));
    }
    review::model_for(st)?;
    let cancel = st.security.claim(id)?;
    scan.status = ScanStatus::Analyzing;
    scan.analysis = None;
    scan.error = None;
    scan.finished_at = None;
    let handle = ScanHandle::new(scan.clone(), st.events.clone());
    handle.update(|_| {});
    let st = st.clone();
    tokio::spawn(async move {
        let _busy = st.activity.busy();
        review::run(&st, &handle, &cancel).await;
        finish(&handle, if cancel.is_cancelled() { Err(None) } else { Ok(()) });
        st.security.release();
    });
    Ok(scan)
}

/// Estado final. `Err(None)` = cancelado.
fn finish(handle: &ScanHandle, outcome: Result<(), Option<String>>) {
    handle.update(|s| {
        s.finished_at = Some(now_ms());
        s.status = match &outcome {
            Ok(()) => ScanStatus::Done,
            Err(None) => ScanStatus::Cancelled,
            Err(Some(_)) => ScanStatus::Failed,
        };
        if let Err(Some(e)) = outcome {
            s.error = Some(e);
        }
        for step in s.steps.iter_mut().filter(|st| matches!(st.state, StepState::Running | StepState::Pending)) {
            step.state = StepState::Skipped;
        }
        if let Some(a) = s.analysis.as_mut().filter(|a| a.finished_at.is_none()) {
            a.finished_at = Some(now_ms());
        }
    });
}

/// Peor gravedad de una lista.
pub fn worst(findings: &[ceci_protocol::SecurityFinding]) -> SecuritySeverity {
    findings.iter().map(|f| f.severity).max().unwrap_or_default()
}
