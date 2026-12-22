//! Escritorio, contenedores y dispositivos: inicio de sesión automático,
//! cifrado de disco, USB, servicios locales y contenedores de Docker.

use ceci_protocol::{CheckStatus, ScanSection};
use serde_json::Value;

use super::util::{check, clip, list, read, run, section, units_state};

// ---------------------------------------------------------------- autologin

/// greetd: `[initial_session]` con `user = "x"` entra solo.
pub fn greetd_autologin(text: &str) -> Option<String> {
    let mut in_initial = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_initial = line == "[initial_session]";
            continue;
        }
        if in_initial
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "user"
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// Archivos tipo INI (gdm, lightdm, sddm): valor de `key` en `[section]`
/// (sin importar mayúsculas en la clave), ignorando comentarios.
pub fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = String::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            current = line.trim_matches(['[', ']']).to_string();
            continue;
        }
        if current.eq_ignore_ascii_case(section)
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            let v = v.trim().to_string();
            return (!v.is_empty()).then_some(v);
        }
    }
    None
}

fn conf_files(main: &str, dir: &str) -> Vec<String> {
    let mut texts: Vec<String> = read(main).into_iter().collect();
    if let Ok(d) = std::fs::read_dir(dir) {
        let mut paths: Vec<_> =
            d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "conf")).collect();
        paths.sort();
        texts.extend(paths.iter().filter_map(read));
    }
    texts
}

/// Inicio de sesión automático configurado (gestor y usuario).
fn autologin() -> Vec<String> {
    let mut found = Vec::new();
    if let Some(user) = read("/etc/greetd/config.toml").as_deref().and_then(greetd_autologin) {
        found.push(format!("greetd → {user}"));
    }
    for path in ["/etc/gdm3/daemon.conf", "/etc/gdm3/custom.conf", "/etc/gdm/custom.conf"] {
        let Some(text) = read(path) else { continue };
        for (enable, user) in [("AutomaticLoginEnable", "AutomaticLogin"), ("TimedLoginEnable", "TimedLogin")] {
            if ini_value(&text, "daemon", enable).is_some_and(|v| v.eq_ignore_ascii_case("true")) {
                let u = ini_value(&text, "daemon", user).unwrap_or_else(|| "?".into());
                found.push(format!("gdm ({enable}) → {u}"));
            }
        }
    }
    for text in conf_files("/etc/lightdm/lightdm.conf", "/etc/lightdm/lightdm.conf.d") {
        for section in ["Seat:*", "SeatDefaults"] {
            if let Some(u) = ini_value(&text, section, "autologin-user") {
                found.push(format!("lightdm → {u}"));
            }
        }
    }
    for text in conf_files("/etc/sddm.conf", "/etc/sddm.conf.d") {
        if let Some(u) = ini_value(&text, "Autologin", "User") {
            found.push(format!("sddm → {u}"));
        }
    }
    if let Ok(dir) = std::fs::read_dir("/etc/systemd/system") {
        for e in dir.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("getty@") || name.starts_with("serial-getty@")) || !name.ends_with(".d") {
                continue;
            }
            let Ok(inner) = std::fs::read_dir(e.path()) else { continue };
            for f in inner.flatten() {
                if read(f.path()).is_some_and(|t| t.contains("--autologin")) {
                    found.push(format!("consola ({})", name.trim_end_matches(".d")));
                }
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

// ---------------------------------------------------------------- cifrado

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Encryption {
    /// `None` si no se encontró el punto de montaje.
    pub root: Option<bool>,
    pub home: Option<bool>,
    /// Swaps sin cifrar (nombre del dispositivo).
    pub plain_swaps: Vec<String>,
    pub swaps: usize,
}

fn walk_block(dev: &Value, encrypted_above: bool, out: &mut Encryption) {
    let kind = dev.get("type").and_then(Value::as_str).unwrap_or("");
    let fstype = dev.get("fstype").and_then(Value::as_str).unwrap_or("");
    let name = dev.get("name").and_then(Value::as_str).unwrap_or("?");
    let encrypted = encrypted_above || kind == "crypt" || fstype == "crypto_LUKS";
    // lsblk viejos usan "mountpoint"; los nuevos, "mountpoints".
    let mounts: Vec<&str> = match dev.get("mountpoints").and_then(Value::as_array) {
        Some(m) => m.iter().filter_map(Value::as_str).collect(),
        None => dev.get("mountpoint").and_then(Value::as_str).into_iter().collect(),
    };
    for m in mounts {
        match m {
            "/" => out.root = Some(encrypted),
            "/home" => out.home = Some(encrypted),
            "[SWAP]" => {
                out.swaps += 1;
                // zram vive en la RAM: no queda en el disco.
                if !encrypted && !name.starts_with("zram") {
                    out.plain_swaps.push(name.to_string());
                }
            }
            _ => {}
        }
    }
    for child in dev.get("children").and_then(Value::as_array).into_iter().flatten() {
        walk_block(child, encrypted, out);
    }
}

/// Cifrado de `/`, `/home` y swap según `lsblk -J -o NAME,TYPE,FSTYPE,MOUNTPOINTS`.
pub fn encryption(lsblk_json: &str) -> Encryption {
    let mut out = Encryption::default();
    let Ok(v) = serde_json::from_str::<Value>(lsblk_json) else { return out };
    for dev in v.get("blockdevices").and_then(Value::as_array).into_iter().flatten() {
        walk_block(dev, false, &mut out);
    }
    if out.home.is_none() {
        out.home = out.root;
    }
    out
}

/// Archivos de swap (`/proc/swaps`, tipo `file`).
fn swap_files() -> Vec<String> {
    read("/proc/swaps")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.get(1) == Some(&"file")).then(|| f[0].to_string())
        })
        .collect()
}

// ---------------------------------------------------------------- docker

/// Puerto publicado en todas las interfaces (`0.0.0.0:8080->80/tcp`, `:::8080->80/tcp`).
pub fn exposed_ports(ports: &str) -> Vec<String> {
    ports
        .split(", ")
        .map(str::trim)
        .filter(|p| p.contains("->"))
        .filter(|p| p.starts_with("0.0.0.0:") || p.starts_with(":::") || p.starts_with("[::]:"))
        .map(String::from)
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct DockerFacts {
    pub running: usize,
    /// `contenedor (imagen): puertos`.
    pub exposed: Vec<String>,
    /// Privilegiados, con red del host o con acceso al socket de Docker / raíz.
    pub risky: Vec<String>,
}

async fn docker(checks: &mut Vec<ceci_protocol::ScanCheck>) -> Option<DockerFacts> {
    let out = match run("docker", &["ps", "--format", "{{json .}}"], 10).await {
        Ok(o) if o.success => o.stdout,
        Ok(o) => {
            let why = if o.stderr.contains("permission denied") {
                "sin permiso para hablar con Docker"
            } else {
                "Docker no responde"
            };
            checks.push(check("Docker", why, CheckStatus::Info));
            return None;
        }
        Err(_) => return None,
    };
    let mut facts = DockerFacts::default();
    let mut ids = Vec::new();
    let mut rows = Vec::new();
    for line in out.lines() {
        let Ok(c) = serde_json::from_str::<Value>(line) else { continue };
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let (name, image, ports) = (s("Names"), s("Image"), s("Ports"));
        facts.running += 1;
        ids.push(s("ID"));
        let exposed = exposed_ports(&ports);
        if !exposed.is_empty() {
            facts.exposed.push(format!("{name} ({image}): {}", exposed.join(", ")));
        }
        rows.push(format!(
            "{name} ({image}){}",
            if ports.is_empty() { String::new() } else { format!(" {}", clip(&ports, 120)) }
        ));
    }
    checks.push(check(
        format!("Contenedores corriendo ({})", facts.running),
        if rows.is_empty() { "ninguno".into() } else { rows.join("\n") },
        CheckStatus::Info,
    ));
    checks.push(check(
        "Puertos de contenedores abiertos a la red",
        if facts.exposed.is_empty() { "ninguno".into() } else { facts.exposed.join("\n") },
        if facts.exposed.is_empty() { CheckStatus::Ok } else { CheckStatus::Warn },
    ));

    if !ids.is_empty() {
        let mut args = vec!["inspect"];
        args.extend(ids.iter().map(String::as_str));
        if let Ok(o) = run("docker", &args, 15).await
            && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&o.stdout)
        {
            for c in &items {
                let name = c.get("Name").and_then(Value::as_str).unwrap_or("?").trim_start_matches('/');
                let host = c.get("HostConfig");
                let mut why = Vec::new();
                if host.and_then(|h| h.get("Privileged")).and_then(Value::as_bool) == Some(true) {
                    why.push("privilegiado");
                }
                if host.and_then(|h| h.get("NetworkMode")).and_then(Value::as_str) == Some("host") {
                    why.push("red del host");
                }
                if host.and_then(|h| h.get("PidMode")).and_then(Value::as_str) == Some("host") {
                    why.push("ve los procesos del host");
                }
                for m in c.get("Mounts").and_then(Value::as_array).into_iter().flatten() {
                    match m.get("Source").and_then(Value::as_str) {
                        Some("/var/run/docker.sock" | "/run/docker.sock") => why.push("monta el socket de Docker"),
                        Some("/") => why.push("monta la raíz del host"),
                        Some("/etc") => why.push("monta /etc del host"),
                        _ => {}
                    }
                }
                if !why.is_empty() {
                    facts.risky.push(format!("{name}: {}", why.join(", ")));
                }
            }
        }
        checks.push(check(
            "Contenedores con acceso al host",
            if facts.risky.is_empty() { "ninguno".into() } else { facts.risky.join("\n") },
            if facts.risky.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
        ));
    }
    Some(facts)
}

// ---------------------------------------------------------------- todo

#[derive(Debug, Default, Clone)]
pub struct DesktopFacts {
    pub autologin: Vec<String>,
    pub encryption: Option<Encryption>,
    pub docker: Option<DockerFacts>,
}

/// Programas que bloquean la pantalla (o escritorios que lo traen).
const LOCKERS: &[&str] = &[
    "swayidle",
    "hypridle",
    "xss-lock",
    "xautolock",
    "light-locker",
    "xscreensaver",
    "gnome-shell",
    "plasmashell",
    "ksmserver",
    "cinnamon-screen",
    "mate-screensave",
    "xfce4-screensav",
    "gnome-screensav",
];

fn running_names() -> Vec<String> {
    std::fs::read_dir("/proc")
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
                .filter_map(|e| read(e.path().join("comm")))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn collect(graphical_sessions: usize) -> (ScanSection, DesktopFacts) {
    let mut checks = Vec::new();
    let mut facts = DesktopFacts::default();

    let dms = ["greetd", "gdm", "gdm3", "lightdm", "sddm", "lxdm"];
    let services = [
        "bluetooth",
        "cups",
        "cups-browsed",
        "avahi-daemon",
        "smbd",
        "nmbd",
        "rpcbind",
        "nfs-server",
        "apache2",
        "nginx",
        "mariadb",
        "mysql",
        "postgresql",
        "redis-server",
        "mongod",
        "ollama",
        "docker",
        "containerd",
        "libvirtd",
        "xrdp",
        "vsftpd",
        "minidlna",
        "transmission-daemon",
        "snapd",
        "ModemManager",
    ];
    let mut units: Vec<&str> = dms.to_vec();
    units.extend(services);
    let states = units_state(&units, false).await;
    let is = |u: &str| states.get(u).is_some_and(|s| s == "active");

    let active_dm: Vec<&str> = dms.iter().copied().filter(|d| is(d)).collect();
    checks.push(check(
        "Gestor de inicio de sesión",
        if active_dm.is_empty() { "ninguno activo".into() } else { active_dm.join(", ") },
        CheckStatus::Info,
    ));
    facts.autologin = autologin();
    checks.push(check(
        "Inicio de sesión automático",
        if facts.autologin.is_empty() { "no".into() } else { list(&facts.autologin, 5) },
        if facts.autologin.is_empty() { CheckStatus::Ok } else { CheckStatus::Warn },
    ));
    if graphical_sessions > 0 {
        let names = running_names();
        let lockers: Vec<&str> = LOCKERS.iter().copied().filter(|l| names.iter().any(|n| n == l)).collect();
        checks.push(check(
            "Bloqueo de pantalla",
            if lockers.is_empty() {
                "no se ve un programa de bloqueo en ejecución".into()
            } else {
                format!("hay {}", lockers.join(", "))
            },
            if lockers.is_empty() { CheckStatus::Warn } else { CheckStatus::Ok },
        ));
    }

    // Cifrado de disco.
    match run("lsblk", &["-J", "-o", "NAME,TYPE,FSTYPE,MOUNTPOINTS"], 10).await {
        Ok(o) if o.success => {
            let mut enc = encryption(&o.stdout);
            // Un archivo de swap está cifrado si lo está la raíz.
            for f in swap_files() {
                enc.swaps += 1;
                if enc.root != Some(true) {
                    enc.plain_swaps.push(f);
                }
            }
            let state = |e: Option<bool>| match e {
                Some(true) => ("cifrado (LUKS)", CheckStatus::Ok),
                Some(false) => ("sin cifrar", CheckStatus::Warn),
                None => ("no se encontró", CheckStatus::Info),
            };
            let (v, s) = state(enc.root);
            checks.push(check("Disco del sistema (/)", v, s));
            let (v, s) = state(enc.home);
            checks.push(check("/home", v, s));
            if enc.swaps > 0 {
                checks.push(check(
                    "Swap",
                    if enc.plain_swaps.is_empty() {
                        "cifrada o en RAM (zram)".into()
                    } else {
                        format!("sin cifrar: {}", list(&enc.plain_swaps, 5))
                    },
                    if enc.plain_swaps.is_empty() { CheckStatus::Ok } else { CheckStatus::Warn },
                ));
            }
            facts.encryption = Some(enc);
        }
        _ => checks.push(check("Cifrado de disco", "no se pudo consultar lsblk", CheckStatus::Info)),
    }

    // USB.
    if let Ok(o) = run("lsusb", &[], 10).await
        && o.success
    {
        let devices: Vec<String> = o
            .stdout
            .lines()
            .filter_map(|l| l.split_once(" ID ").map(|(_, rest)| rest))
            .filter_map(|rest| rest.split_once(' ').map(|(_, name)| name.trim().to_string()))
            .filter(|n| !n.is_empty() && !n.starts_with("Linux Foundation"))
            .collect();
        checks.push(check("Dispositivos USB", list(&devices, 20), CheckStatus::Info));
    }

    // Servicios locales.
    let active: Vec<String> = services.iter().filter(|s| is(s)).map(|s| s.to_string()).collect();
    checks.push(check("Servicios conocidos activos", list(&active, 30), CheckStatus::Info));
    for (svc, label) in [
        ("bluetooth", "Bluetooth"),
        ("avahi-daemon", "Avahi (anuncia la máquina en la LAN)"),
        ("cups", "CUPS (impresión)"),
    ] {
        checks.push(check(label, if is(svc) { "activo" } else { "inactivo" }, CheckStatus::Info));
    }

    facts.docker = docker(&mut checks).await;

    (section("desktop", "Escritorio, contenedores y dispositivos", checks), facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autologin_de_greetd_y_gdm() {
        let greetd = "[terminal]\nvt = 7\n\n[default_session]\ncommand = \"tuigreet --cmd sway\"\nuser = \"_greetd\"\n";
        assert_eq!(greetd_autologin(greetd), None);
        let auto = format!("{greetd}\n[initial_session]\ncommand = \"sway\"\nuser = \"ana\"\n");
        assert_eq!(greetd_autologin(&auto).as_deref(), Some("ana"));
        let gdm = "[daemon]\n#AutomaticLoginEnable = true\nAutomaticLoginEnable=True\nAutomaticLogin = ana\n";
        assert_eq!(ini_value(gdm, "daemon", "AutomaticLoginEnable").as_deref(), Some("True"));
        assert_eq!(ini_value(gdm, "daemon", "AutomaticLogin").as_deref(), Some("ana"));
        assert_eq!(ini_value("[Seat:*]\n#autologin-user=x\nautologin-user=\n", "Seat:*", "autologin-user"), None);
    }

    #[test]
    fn cifrado_con_lsblk() {
        let plain = r#"{"blockdevices":[{"name":"sda","type":"disk","fstype":null,"mountpoints":[],"children":[
            {"name":"sda1","type":"part","fstype":"vfat","mountpoints":["/boot/efi"]},
            {"name":"sda2","type":"part","fstype":"ext4","mountpoints":["/"]},
            {"name":"sda3","type":"part","fstype":"swap","mountpoints":["[SWAP]"]}]},
            {"name":"zram0","type":"disk","fstype":"swap","mountpoints":["[SWAP]"]}]}"#;
        let e = encryption(plain);
        assert_eq!(e.root, Some(false));
        assert_eq!(e.home, Some(false));
        assert_eq!(e.plain_swaps, ["sda3"]);
        assert_eq!(e.swaps, 2);

        let luks = r#"{"blockdevices":[{"name":"nvme0n1","type":"disk","children":[
            {"name":"nvme0n1p3","type":"part","fstype":"crypto_LUKS","mountpoints":[null],"children":[
                {"name":"cryptroot","type":"crypt","fstype":"LVM2_member","children":[
                    {"name":"vg-root","type":"lvm","fstype":"ext4","mountpoint":"/"},
                    {"name":"vg-swap","type":"lvm","fstype":"swap","mountpoint":"[SWAP]"}]}]}]}]}"#;
        let e = encryption(luks);
        assert_eq!(e.root, Some(true));
        assert_eq!(e.home, Some(true));
        assert!(e.plain_swaps.is_empty());
    }

    #[test]
    fn puertos_de_docker() {
        assert_eq!(
            exposed_ports("0.0.0.0:8080->80/tcp, :::8080->80/tcp, 127.0.0.1:5432->5432/tcp, 6379/tcp"),
            ["0.0.0.0:8080->80/tcp", ":::8080->80/tcp"]
        );
        assert!(exposed_ports("").is_empty());
    }
}
