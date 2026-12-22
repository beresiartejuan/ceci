//! CPU y memoria medidas todo el escaneo (cada 2 s), más discos y temperaturas.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ceci_protocol::{DiskUsage, ResourceReport, ResourceSample, Temperature};
use tokio::task::JoinHandle;

use super::util::read;
use crate::security::now_ms;

/// Cada cuánto se mide.
const EVERY: Duration = Duration::from_secs(2);

/// Tiempos acumulados de CPU de toda la máquina (`/proc/stat`, línea `cpu`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

/// Lee la línea `cpu ` de `/proc/stat`. `idle` incluye `iowait`; `guest` ya
/// está contado en `user`, así que se suman sólo los 8 primeros campos.
pub fn parse_cpu(stat: &str) -> Option<CpuTimes> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).take(8).map(|x| x.parse().unwrap_or(0)).collect();
    if v.len() < 4 {
        return None;
    }
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some(CpuTimes { total: v.iter().sum(), idle })
}

/// Uso de CPU (0–100) entre dos lecturas.
pub fn cpu_percent(a: CpuTimes, b: CpuTimes) -> f32 {
    let total = b.total.saturating_sub(a.total);
    if total == 0 {
        return 0.0;
    }
    let busy = total.saturating_sub(b.idle.saturating_sub(a.idle));
    (busy as f64 * 100.0 / total as f64).clamp(0.0, 100.0) as f32
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Mem {
    pub total_kb: u64,
    pub available_kb: u64,
    pub swap_total_kb: u64,
    pub swap_free_kb: u64,
}

impl Mem {
    pub fn used_mb(&self) -> u64 {
        self.total_kb.saturating_sub(self.available_kb) / 1024
    }

    pub fn swap_used_mb(&self) -> u64 {
        self.swap_total_kb.saturating_sub(self.swap_free_kb) / 1024
    }
}

pub fn parse_meminfo(text: &str) -> Mem {
    let mut mem = Mem::default();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(key), Some(value)) = (parts.next(), parts.next().and_then(|v| v.parse::<u64>().ok())) else {
            continue;
        };
        match key {
            "MemTotal:" => mem.total_kb = value,
            "MemAvailable:" => mem.available_kb = value,
            "SwapTotal:" => mem.swap_total_kb = value,
            "SwapFree:" => mem.swap_free_kb = value,
            _ => {}
        }
    }
    mem
}

pub fn parse_loadavg(text: &str) -> [f32; 3] {
    let mut load = [0.0; 3];
    for (slot, v) in load.iter_mut().zip(text.split_whitespace()) {
        *slot = v.parse().unwrap_or(0.0);
    }
    load
}

pub fn uptime_secs() -> u64 {
    read("/proc/uptime")
        .and_then(|u| u.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()))
        .map_or(0, |s| s as u64)
}

fn read_cpu() -> Option<CpuTimes> {
    parse_cpu(&read("/proc/stat")?)
}

fn read_mem() -> Mem {
    parse_meminfo(&read("/proc/meminfo").unwrap_or_default())
}

fn read_load() -> [f32; 3] {
    parse_loadavg(&read("/proc/loadavg").unwrap_or_default())
}

/// Mide en segundo plano hasta que se suelta.
pub struct Sampler {
    samples: Arc<Mutex<Vec<ResourceSample>>>,
    task: JoinHandle<()>,
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Sampler {
    pub fn start() -> Self {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let shared = samples.clone();
        let task = tokio::spawn(async move {
            let mut prev = read_cpu();
            let mut tick = tokio::time::interval(EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tick.tick().await;
                let cpu = read_cpu();
                let cpu_percent = match (prev, cpu) {
                    (Some(a), Some(b)) => cpu_percent(a, b),
                    _ => 0.0,
                };
                prev = cpu;
                let mem = read_mem();
                let sample = ResourceSample {
                    at: now_ms(),
                    cpu_percent,
                    mem_used_mb: mem.used_mb(),
                    swap_used_mb: mem.swap_used_mb(),
                    load1: read_load()[0],
                };
                shared.lock().unwrap().push(sample);
            }
        });
        Self { samples, task }
    }

    pub fn count(&self) -> usize {
        self.samples.lock().unwrap().len()
    }

    /// Informe con lo medido hasta ahora. `full` suma discos y temperaturas.
    pub fn report(&self, full: bool) -> ResourceReport {
        let samples = self.samples.lock().unwrap().clone();
        let mem = read_mem();
        let n = samples.len().max(1);
        let mut report = ResourceReport {
            cpus: crate::sandbox::cpus(),
            memory_total_mb: mem.total_kb / 1024,
            swap_total_mb: mem.swap_total_kb / 1024,
            cpu_avg: samples.iter().map(|s| s.cpu_percent).sum::<f32>() / n as f32,
            cpu_max: samples.iter().map(|s| s.cpu_percent).fold(0.0, f32::max),
            mem_avg_mb: samples.iter().map(|s| s.mem_used_mb).sum::<u64>() / n as u64,
            mem_max_mb: samples.iter().map(|s| s.mem_used_mb).max().unwrap_or(0),
            load: read_load(),
            uptime_secs: uptime_secs(),
            samples,
            ..Default::default()
        };
        if full {
            report.disks = disks();
            report.temperatures = temperatures();
        }
        report
    }
}

/// Sistemas de archivos que no son discos de verdad.
const SKIP_FS: &[&str] =
    &["tmpfs", "devtmpfs", "squashfs", "overlay", "efivarfs", "ramfs", "iso9660", "nfs", "nfs4", "cifs", "smb3"];

/// Uso de los discos montados (sólo dispositivos `/dev/…`, uno por dispositivo).
pub fn disks() -> Vec<DiskUsage> {
    let mounts = read("/proc/mounts").unwrap_or_default();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [device, mount, fs, ..] = f[..] else { continue };
        if !device.starts_with("/dev/")
            || SKIP_FS.contains(&fs)
            || fs.starts_with("fuse")
            || device.starts_with("/dev/loop")
        {
            continue;
        }
        if !seen.insert(device.to_string()) {
            continue;
        }
        // /proc/mounts escapa los espacios como \040.
        let mount = mount.replace("\\040", " ");
        let Ok(st) = nix::sys::statvfs::statvfs(mount.as_str()) else { continue };
        let frag = st.fragment_size();
        let size = st.blocks() * frag;
        if size == 0 {
            continue;
        }
        let free = st.blocks_free() * frag;
        out.push(DiskUsage {
            mount,
            device: device.to_string(),
            fs: fs.to_string(),
            size_mb: size / 1_048_576,
            used_mb: size.saturating_sub(free) / 1_048_576,
        });
    }
    out
}

/// Temperaturas de `/sys/class/hwmon`.
pub fn temperatures() -> Vec<Temperature> {
    let Ok(entries) = std::fs::read_dir("/sys/class/hwmon") else { return Vec::new() };
    let mut dirs: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    dirs.sort();
    let mut out = Vec::new();
    for dir in dirs {
        let name = read(dir.join("name")).unwrap_or_else(|| "sensor".into());
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        let mut inputs: Vec<String> = files
            .flatten()
            .filter_map(|f| f.file_name().into_string().ok())
            .filter(|f| f.starts_with("temp") && f.ends_with("_input"))
            .collect();
        inputs.sort_by_key(|f| f.trim_start_matches("temp").trim_end_matches("_input").parse::<u32>().unwrap_or(0));
        for input in inputs {
            let Some(milli) = read(dir.join(&input)).and_then(|v| v.trim().parse::<i64>().ok()) else { continue };
            let celsius = milli as f32 / 1000.0;
            if !(0.5..150.0).contains(&celsius) {
                continue;
            }
            let base = input.trim_end_matches("_input");
            let label = read(dir.join(format!("{base}_label"))).unwrap_or_else(|| base.to_string());
            out.push(Temperature { label: format!("{name}: {}", label.trim()), celsius });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delta_de_cpu() {
        let a = parse_cpu("cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        let b = parse_cpu("cpu  150 0 150 900 0 0 0 0 0 0\n").unwrap();
        assert_eq!(a.total, 1000);
        // 100 de trabajo sobre 200 de tiempo total.
        assert!((cpu_percent(a, b) - 50.0).abs() < 0.01);
        // Sin avance (o contadores raros) no divide por cero.
        assert_eq!(cpu_percent(b, b), 0.0);
        assert_eq!(cpu_percent(b, a), 0.0);
    }

    #[test]
    fn iowait_cuenta_como_ocioso() {
        let a = parse_cpu("cpu  0 0 0 0 0 0 0 0").unwrap();
        let b = parse_cpu("cpu  10 0 0 40 50 0 0 0").unwrap();
        assert!((cpu_percent(a, b) - 10.0).abs() < 0.01);
    }

    #[test]
    fn memoria_y_carga() {
        let mem = parse_meminfo(
            "MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:    8000000 kB\nSwapTotal: 2048000 kB\nSwapFree: 1024000 kB\n",
        );
        assert_eq!(mem.used_mb(), 7812);
        assert_eq!(mem.swap_used_mb(), 1000);
        assert_eq!(parse_loadavg("0.21 0.05 0.02 1/323 32770"), [0.21, 0.05, 0.02]);
        assert_eq!(parse_loadavg(""), [0.0; 3]);
    }
}
