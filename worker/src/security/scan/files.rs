//! Permisos y archivos: SUID/SGID, archivos escribibles por todos, permisos
//! del home, de la config de ceci y de archivos con credenciales (sólo se
//! mira el modo, nunca el contenido).

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use ceci_protocol::{CheckStatus, ScanSection};
use tokio::task::JoinHandle;

use super::dpkg::Owned;
use super::util::{check, home, list, mode, octal, run, section, tilde};

/// Tope de archivos a listar de cada tipo.
const MAX: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub struct Suid {
    pub path: String,
    pub mode: u32,
    pub owner: String,
}

/// Línea de `find -printf '%m %u %p\n'`.
pub fn parse_suid_line(line: &str) -> Option<Suid> {
    let mut parts = line.splitn(3, ' ');
    let mode = u32::from_str_radix(parts.next()?, 8).ok()?;
    let owner = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    path.starts_with('/').then_some(Suid { path, mode, owner })
}

/// Lo que tarda (búsquedas en el disco): arranca al principio del escaneo.
#[derive(Debug, Default)]
pub struct DiskSearch {
    pub suid: Vec<Suid>,
    /// Por qué la búsqueda de SUID quedó incompleta.
    pub suid_error: Option<String>,
    pub writable_files: Vec<String>,
    pub writable_dirs: Vec<String>,
}

pub fn start() -> JoinHandle<DiskSearch> {
    tokio::spawn(async move {
        let walk = tokio::task::spawn_blocking(world_writable);
        let args =
            ["/", "-xdev", "(", "-perm", "-4000", "-o", "-perm", "-2000", ")", "-type", "f", "-printf", "%m %u %p\\n"];
        let mut out = DiskSearch::default();
        match run("find", &args, 120).await {
            Ok(o) => out.suid = o.stdout.lines().filter_map(parse_suid_line).collect(),
            Err(e) => out.suid_error = Some(format!("{e:#}")),
        }
        if let Ok((files, dirs)) = walk.await {
            out.writable_files = files;
            out.writable_dirs = dirs;
        }
        out
    })
}

/// Archivos escribibles por cualquiera y carpetas escribibles sin sticky bit
/// en /etc, /usr, /opt y /boot.
fn world_writable() -> (Vec<String>, Vec<String>) {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for root in ["/etc", "/usr", "/opt", "/boot"] {
        let walker = walkdir::WalkDir::new(root).follow_links(false).same_file_system(true);
        for entry in walker.into_iter().flatten() {
            let ft = entry.file_type();
            if ft.is_symlink() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let m = meta.mode();
            if m & 0o002 == 0 {
                continue;
            }
            if ft.is_dir() && m & 0o1000 == 0 && dirs.len() < MAX {
                dirs.push(format!("{} ({})", entry.path().display(), octal(m & 0o7777)));
            } else if ft.is_file() && files.len() < MAX {
                files.push(format!("{} ({})", entry.path().display(), octal(m & 0o7777)));
            }
        }
    }
    (files, dirs)
}

#[derive(Debug, Default, Clone)]
pub struct FileFacts {
    pub suid_unowned: Vec<String>,
    pub writable_files: Vec<String>,
    pub writable_dirs: Vec<String>,
    pub config_mode: Option<u32>,
    /// Archivos con credenciales que puede leer el grupo u otros.
    pub exposed_secrets: Vec<String>,
    pub home_mode: Option<u32>,
    pub ssh_dir_mode: Option<u32>,
    /// Archivos del sistema con permisos peligrosos.
    pub system_bad: Vec<String>,
}

pub async fn collect(search: DiskSearch, owned: &Owned) -> (ScanSection, FileFacts, Option<String>) {
    let mut checks = Vec::new();
    let mut facts = FileFacts::default();
    let mut notes = Vec::new();

    // SUID / SGID.
    if let Some(e) = &search.suid_error {
        notes.push(format!("búsqueda de SUID incompleta: {e}"));
    }
    let all: Vec<String> = search
        .suid
        .iter()
        .map(|s| {
            let kind = match (s.mode & 0o4000 != 0, s.mode & 0o2000 != 0) {
                (true, true) => "suid+sgid",
                (true, false) => "suid",
                _ => "sgid",
            };
            format!("{} ({kind}, {})", s.path, s.owner)
        })
        .collect();
    checks.push(check(format!("Archivos SUID/SGID ({})", all.len()), list(&all, 60), CheckStatus::Info));
    if owned.is_empty() {
        notes.push("no se pudo leer la base de dpkg".into());
    } else {
        facts.suid_unowned = search.suid.iter().filter(|s| !owned.contains(&s.path)).map(|s| s.path.clone()).collect();
        checks.push(check(
            "SUID/SGID que no vienen de un paquete",
            list(&facts.suid_unowned, 30),
            if facts.suid_unowned.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
        ));
    }

    // Escribibles por todos.
    facts.writable_files = search.writable_files;
    facts.writable_dirs = search.writable_dirs;
    checks.push(check(
        "Archivos escribibles por cualquiera (/etc, /usr, /opt, /boot)",
        list(&facts.writable_files, 30),
        if facts.writable_files.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
    ));
    checks.push(check(
        "Carpetas escribibles por cualquiera sin sticky bit",
        list(&facts.writable_dirs, 30),
        if facts.writable_dirs.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
    ));

    // Archivos del sistema.
    for (path, bad_bits, what) in [
        ("/etc/shadow", 0o004, "legible por cualquiera"),
        ("/etc/gshadow", 0o004, "legible por cualquiera"),
        ("/etc/passwd", 0o022, "escribible por otros"),
        ("/etc/group", 0o022, "escribible por otros"),
        ("/etc/sudoers", 0o022, "escribible por otros"),
    ] {
        if let Some(m) = mode(path)
            && m & bad_bits != 0
        {
            facts.system_bad.push(format!("{path} ({}, {what})", octal(m)));
        }
    }
    checks.push(check(
        "Permisos de shadow, passwd, group y sudoers",
        if facts.system_bad.is_empty() { "correctos".into() } else { list(&facts.system_bad, 5) },
        if facts.system_bad.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
    ));

    // Home y ~/.ssh.
    let home = home();
    facts.home_mode = mode(&home);
    if let Some(m) = facts.home_mode {
        checks.push(check(
            format!("Permisos de {}", home.display()),
            octal(m),
            if m & 0o007 != 0 { CheckStatus::Warn } else { CheckStatus::Ok },
        ));
    }
    facts.ssh_dir_mode = mode(home.join(".ssh"));

    // Config de ceci y datos.
    let config = crate::config::config_path();
    facts.config_mode = mode(&config);
    match facts.config_mode {
        Some(m) => checks.push(check(
            format!("Config de ceci ({})", tilde(&config)),
            octal(m),
            if m & 0o077 == 0 { CheckStatus::Ok } else { CheckStatus::Bad },
        )),
        None => checks.push(check("Config de ceci", "no existe todavía", CheckStatus::Info)),
    }
    let data = crate::chats::data_dir();
    if let Some(m) = mode(&data) {
        checks.push(check(
            format!("Datos de ceci ({})", tilde(&data)),
            octal(m),
            if m & 0o007 == 0 { CheckStatus::Ok } else { CheckStatus::Warn },
        ));
    }

    // Credenciales: sólo el modo, nunca el contenido.
    let mut secrets: Vec<PathBuf> = [
        ".netrc",
        ".git-credentials",
        ".pgpass",
        ".my.cnf",
        ".docker/config.json",
        ".aws/credentials",
        ".config/gh/hosts.yml",
        ".kube/config",
        ".npmrc",
        ".pypirc",
        ".gnupg",
    ]
    .iter()
    .map(|p| home.join(p))
    .collect();
    if let Ok(dir) = std::fs::read_dir(home.join(".ssh")) {
        secrets.extend(dir.flatten().map(|e| e.path()).filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("id_") && !n.ends_with(".pub"))
        }));
    }
    let mut present = Vec::new();
    for path in secrets {
        let Some(m) = mode(&path) else { continue };
        let name = format!("{} ({})", tilde(&path), octal(m));
        if m & 0o077 != 0 {
            facts.exposed_secrets.push(name.clone());
        }
        present.push(name);
    }
    checks.push(check("Archivos con credenciales", list(&present, 20), CheckStatus::Info));
    checks.push(check(
        "Credenciales legibles por el grupo u otros",
        list(&facts.exposed_secrets, 20),
        if facts.exposed_secrets.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
    ));

    let note = (!notes.is_empty()).then(|| notes.join("; "));
    (section("files", "Permisos y archivos", checks), facts, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lineas_de_find() {
        assert_eq!(
            parse_suid_line("4755 root /usr/bin/sudo"),
            Some(Suid { path: "/usr/bin/sudo".into(), mode: 0o4755, owner: "root".into() })
        );
        let s = parse_suid_line("2755 root /usr/lib/x/con espacio").unwrap();
        assert_eq!(s.path, "/usr/lib/x/con espacio");
        assert_eq!(s.mode & 0o2000, 0o2000);
        assert!(parse_suid_line("find: '/root': Permission denied").is_none());
    }

    #[test]
    fn suid_contra_paquetes() {
        let owned = Owned::from_paths(["/bin/su", "/usr/bin/sudo"]);
        let found = ["/usr/bin/su", "/usr/bin/sudo", "/usr/local/bin/backdoor"];
        let unowned: Vec<&str> = found.into_iter().filter(|p| !owned.contains(p)).collect();
        assert_eq!(unowned, ["/usr/local/bin/backdoor"]);
    }
}
