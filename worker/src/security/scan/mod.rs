//! Fase 1: relevamiento mecánico de la máquina, sin IA.
//!
//! Dura unos dos minutos: la red se fotografía tres veces con un minuto de
//! diferencia, la CPU y la memoria se miden todo el tiempo en segundo plano
//! y el resto de los pasos corre entre una foto y otra. Las búsquedas en el
//! disco (SUID, archivos escribibles) arrancan al principio, también en
//! segundo plano. Nada necesita root: lo que no se puede ver se anota.

mod desktop;
mod dpkg;
mod files;
mod kernel;
mod network;
mod packages;
mod persistence;
mod processes;
mod resources;
mod rules;
mod ssh;
mod system;
mod users;
mod util;

use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

use anyhow::Result;
use ceci_protocol::{NetworkReport, NetworkSnapshot, ScanSection, ScanStep, SecuritySeverity, StepState};

use super::{Cancel, ScanHandle};

/// Cada cuánto se fotografía la red.
const NETWORK_EVERY: Duration = Duration::from_secs(60);

/// Pasos del relevamiento, en orden.
pub fn steps() -> Vec<ScanStep> {
    [
        ("system", "Sistema"),
        ("resources", "CPU y memoria (durante todo el escaneo)"),
        ("processes", "Procesos"),
        ("network-1", "Red: foto 1 de 3"),
        ("users", "Usuarios y acceso"),
        ("ssh", "SSH"),
        ("persistence", "Arranque y tareas programadas"),
        ("network-2", "Red: foto 2 de 3"),
        ("packages", "Paquetes y actualizaciones"),
        ("kernel", "Kernel y endurecimiento"),
        ("files", "Permisos y archivos"),
        ("desktop", "Escritorio, contenedores y dispositivos"),
        ("network-3", "Red: foto 3 de 3"),
        ("rules", "Hallazgos por reglas"),
    ]
    .into_iter()
    .map(|(key, label)| ScanStep { key: key.into(), label: label.into(), state: StepState::Pending, note: None })
    .collect()
}

/// Datos que juntan los pasos para las reglas.
#[derive(Default)]
pub(crate) struct Facts {
    system: Option<system::SystemFacts>,
    net: Option<network::NetFacts>,
    users: Option<users::UserFacts>,
    ssh: Option<ssh::SshFacts>,
    persistence: Option<persistence::PersistenceFacts>,
    packages: Option<packages::PackageFacts>,
    kernel: Option<kernel::KernelFacts>,
    files: Option<files::FileFacts>,
    desktop: Option<desktop::DesktopFacts>,
    /// Gravedad de cada proceso sospechoso (por pid).
    suspects: HashMap<u32, SecuritySeverity>,
}

/// Cómo terminó un paso.
enum End {
    Done(Option<String>),
    Skipped(String),
}

/// Corre un paso: lo marca en curso y después hecho, salteado o fallido. Un
/// paso que falla no corta el escaneo.
async fn step(handle: &ScanHandle, key: &str, fut: impl Future<Output = Result<End>>) {
    handle.step(key, StepState::Running, None);
    match fut.await {
        Ok(End::Done(note)) => handle.step(key, StepState::Done, note),
        Ok(End::Skipped(why)) => handle.step(key, StepState::Skipped, Some(why)),
        Err(e) => {
            tracing::warn!("escaneo de seguridad, paso {key}: {e:#}");
            handle.step(key, StepState::Failed, Some(util::clip(&format!("{e:#}"), 300)));
        }
    }
}

/// Agrega una sección (o reemplaza la que tenga la misma clave).
fn put_section(handle: &ScanHandle, section: ScanSection) {
    handle.data(|d| {
        d.sections.retain(|s| s.key != section.key);
        d.sections.push(section);
    });
}

/// Suelta la tarea al salir (también si se cancela a mitad de camino).
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Corre todo el relevamiento y va llenando `handle`.
pub async fn collect(handle: &ScanHandle, cancel: &Cancel) -> Result<()> {
    tokio::select! {
        r = run(handle, cancel) => r,
        () = cancel.cancelled() => Ok(()),
    }
}

async fn run(handle: &ScanHandle, cancel: &Cancel) -> Result<()> {
    let t0 = Instant::now();
    let first_procs = processes::Snapshot::take();
    let sampler = resources::Sampler::start();
    handle.step("resources", StepState::Running, None);
    let mut disk_search = AbortOnDrop(files::start());
    let mut owned_task = AbortOnDrop(tokio::task::spawn_blocking(dpkg::Owned::load));
    let mut facts = Facts::default();

    step(handle, "system", async {
        let (section, sys) = system::collect().await;
        put_section(handle, section);
        facts.system = Some(sys);
        Ok(End::Done(None))
    })
    .await;

    // Procesos: una primera medición de CPU de unos segundos; al final se
    // vuelve a medir sobre todo el escaneo.
    step(handle, "processes", async {
        let wait = Duration::from_secs(3).saturating_sub(t0.elapsed());
        if !cancel.sleep(wait).await {
            return Ok(End::Skipped("cancelado".into()));
        }
        let now = processes::Snapshot::take();
        let (report, levels) = processes::report(&first_procs, &now);
        let note = format!("{} procesos; la CPU se vuelve a medir al final", report.total);
        handle.data(|d| d.processes = Some(report));
        facts.suspects = levels;
        Ok(End::Done(Some(note)))
    })
    .await;

    // Foto 1 de la red, con interfaces, firewall y la sección "Red".
    step(handle, "network-1", async {
        let (snap, note) = network::snapshot().await?;
        let interfaces = network::interfaces().await;
        let firewall = network::firewall().await;
        let text = firewall.text.clone();
        let (section, net) = network::section_red(firewall).await;
        let resources = sampler.report(false);
        handle.data(|d| {
            d.network = Some(NetworkReport { interfaces, snapshots: vec![snap], firewall: text, ..Default::default() });
            d.resources = Some(resources);
        });
        put_section(handle, section);
        facts.net = Some(net);
        Ok(End::Done(note))
    })
    .await;

    step(handle, "users", async {
        let (section, u) = users::collect().await;
        put_section(handle, section);
        facts.users = Some(u);
        Ok(End::Done(None))
    })
    .await;

    step(handle, "ssh", async {
        let first = first_snapshot(handle);
        let (section, s, note) = ssh::collect(first.as_ref()).await;
        put_section(handle, section);
        facts.ssh = Some(s);
        Ok(End::Done(note))
    })
    .await;

    let owned = (&mut owned_task.0).await.unwrap_or_else(|_| dpkg::Owned::from_paths([]));
    step(handle, "persistence", async {
        let (section, p) = persistence::collect(&owned).await;
        put_section(handle, section);
        facts.persistence = Some(p);
        Ok(End::Done(None))
    })
    .await;

    network_step(handle, cancel, &sampler, "network-2", t0 + NETWORK_EVERY).await;

    step(handle, "packages", async {
        let (section, p, note) = packages::collect(facts.system.as_ref()).await;
        put_section(handle, section);
        facts.packages = Some(p);
        Ok(End::Done(note))
    })
    .await;

    step(handle, "kernel", async {
        let (section, k) = tokio::task::spawn_blocking(kernel::collect).await?;
        put_section(handle, section);
        facts.kernel = Some(k);
        Ok(End::Done(None))
    })
    .await;

    step(handle, "files", async {
        let search = (&mut disk_search.0).await?;
        let (section, f, note) = files::collect(search, &owned).await;
        put_section(handle, section);
        facts.files = Some(f);
        Ok(End::Done(note))
    })
    .await;

    step(handle, "desktop", async {
        let graphical = facts.system.as_ref().map_or(0, |s| s.graphical_sessions);
        let (section, d) = desktop::collect(graphical).await;
        put_section(handle, section);
        facts.desktop = Some(d);
        Ok(End::Done(None))
    })
    .await;

    network_step(handle, cancel, &sampler, "network-3", t0 + 2 * NETWORK_EVERY).await;
    if cancel.is_cancelled() {
        return Ok(());
    }

    // Procesos medidos durante todo el escaneo.
    let last_procs = processes::Snapshot::take();
    let (report, levels) = processes::report(&first_procs, &last_procs);
    facts.suspects = levels;
    let samples = sampler.count();
    let resources = sampler.report(true);
    drop(sampler);
    handle.data(|d| {
        d.processes = Some(report);
        d.resources = Some(resources);
    });
    handle.step("resources", StepState::Done, Some(format!("{samples} mediciones")));

    step(handle, "rules", async {
        let data = handle.snapshot().data;
        let findings = rules::evaluate(&data, &facts);
        let note = format!("{} hallazgos", findings.len());
        handle.data(|d| d.findings = findings);
        Ok(End::Done(Some(note)))
    })
    .await;
    Ok(())
}

fn first_snapshot(handle: &ScanHandle) -> Option<NetworkSnapshot> {
    handle.snapshot().data.network.and_then(|n| n.snapshots.into_iter().next())
}

/// Espera hasta `at` y saca otra foto de la red. En la última, compara.
async fn network_step(handle: &ScanHandle, cancel: &Cancel, sampler: &resources::Sampler, key: &str, at: Instant) {
    let wait = at.saturating_duration_since(Instant::now());
    if !wait.is_zero() {
        handle.step(key, StepState::Running, Some(format!("esperando {} s", wait.as_secs())));
    }
    if !cancel.sleep(wait).await {
        return;
    }
    step(handle, key, async {
        let (snap, note) = network::snapshot().await?;
        let resources = sampler.report(false);
        handle.data(|d| {
            let net = d.network.get_or_insert_with(NetworkReport::default);
            net.snapshots.push(snap);
            net.changes = network::changes(&net.snapshots);
            net.remote_peers = network::remote_peers(&net.snapshots);
            d.resources = Some(resources);
        });
        Ok(End::Done(note))
    })
    .await;
}
