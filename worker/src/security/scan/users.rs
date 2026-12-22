//! Usuarios y acceso: cuentas humanas, uid 0, grupos con poder y sesiones.

use std::collections::BTreeMap;

use ceci_protocol::{CheckStatus, ScanSection};

use super::util::{check, clip, list, read, run, section};

#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: String,
    pub shell: String,
}

/// Cuentas de `/etc/passwd`.
pub fn parse_passwd(text: &str) -> Vec<Account> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            Some(Account {
                name: f[0].to_string(),
                uid: f[2].parse().ok()?,
                gid: f[3].parse().ok()?,
                home: f[5].to_string(),
                shell: f[6].to_string(),
            })
        })
        .collect()
}

/// Grupos de `/etc/group`: nombre → (gid, miembros).
pub fn parse_group(text: &str) -> BTreeMap<String, (u32, Vec<String>)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 4 {
                return None;
            }
            let members = f[3].split(',').map(str::trim).filter(|m| !m.is_empty()).map(String::from).collect();
            Some((f[0].to_string(), (f[2].parse().ok()?, members)))
        })
        .collect()
}

pub fn has_login_shell(shell: &str) -> bool {
    !shell.is_empty() && !["nologin", "false", "sync", "halt", "shutdown"].iter().any(|s| shell.ends_with(s))
}

/// Miembros de un grupo, contando a quienes lo tienen como grupo principal.
pub fn members(group: &str, groups: &BTreeMap<String, (u32, Vec<String>)>, accounts: &[Account]) -> Vec<String> {
    let Some((gid, list)) = groups.get(group) else { return Vec::new() };
    let mut out = list.clone();
    for a in accounts.iter().filter(|a| a.gid == *gid) {
        if !out.contains(&a.name) {
            out.push(a.name.clone());
        }
    }
    out
}

#[derive(Debug, Default, Clone)]
pub struct UserFacts {
    pub extra_uid0: Vec<String>,
    /// Grupo → miembros, de los grupos que equivalen (casi) a root.
    pub powerful: BTreeMap<String, Vec<String>>,
}

pub async fn collect() -> (ScanSection, UserFacts) {
    let accounts = parse_passwd(&read("/etc/passwd").unwrap_or_default());
    let groups = parse_group(&read("/etc/group").unwrap_or_default());
    let mut checks = Vec::new();
    let mut facts = UserFacts::default();

    let humans: Vec<String> = accounts
        .iter()
        .filter(|a| a.uid >= 1000 && a.uid != 65534 && has_login_shell(&a.shell))
        .map(|a| format!("{} (uid {}, {})", a.name, a.uid, a.shell))
        .collect();
    checks.push(check("Cuentas de personas", list(&humans, 10), CheckStatus::Info));

    let with_shell: Vec<String> = accounts
        .iter()
        .filter(|a| a.uid > 0 && a.uid < 1000 && has_login_shell(&a.shell))
        .map(|a| a.name.clone())
        .collect();
    if !with_shell.is_empty() {
        checks.push(check("Cuentas de sistema con shell", list(&with_shell, 10), CheckStatus::Info));
    }

    facts.extra_uid0 = accounts.iter().filter(|a| a.uid == 0 && a.name != "root").map(|a| a.name.clone()).collect();
    checks.push(if facts.extra_uid0.is_empty() {
        check("Otras cuentas con uid 0", "ninguna", CheckStatus::Ok)
    } else {
        check("Otras cuentas con uid 0", list(&facts.extra_uid0, 10), CheckStatus::Bad)
    });

    for (group, label, status) in [
        ("sudo", "Grupo sudo (administradores)", CheckStatus::Info),
        ("wheel", "Grupo wheel", CheckStatus::Info),
        ("docker", "Grupo docker (equivale a root)", CheckStatus::Warn),
        ("lxd", "Grupo lxd (equivale a root)", CheckStatus::Warn),
        ("incus-admin", "Grupo incus-admin (equivale a root)", CheckStatus::Warn),
        ("libvirt", "Grupo libvirt (controla máquinas virtuales)", CheckStatus::Warn),
        ("adm", "Grupo adm (lee los logs del sistema)", CheckStatus::Info),
        ("disk", "Grupo disk (acceso crudo a los discos)", CheckStatus::Warn),
    ] {
        if !groups.contains_key(group) {
            continue;
        }
        let m = members(group, &groups, &accounts);
        let status = if m.is_empty() { CheckStatus::Ok } else { status };
        if matches!(group, "docker" | "lxd" | "incus-admin" | "libvirt" | "disk") && !m.is_empty() {
            facts.powerful.insert(group.to_string(), m.clone());
        }
        checks.push(check(label, if m.is_empty() { "vacío".into() } else { list(&m, 10) }, status));
    }

    match run("who", &[], 5).await {
        Ok(out) if out.success => {
            let who: Vec<String> =
                out.stdout.lines().map(|l| clip(&l.split_whitespace().collect::<Vec<_>>().join(" "), 100)).collect();
            checks.push(check(
                "Conectados ahora (who)",
                if who.is_empty() { "nadie".into() } else { who.join("; ") },
                CheckStatus::Info,
            ));
        }
        _ => checks.push(check("Conectados ahora (who)", "no se pudo consultar", CheckStatus::Info)),
    }

    match run("last", &["-n", "15", "-w", "-F"], 10).await {
        Ok(out) if out.success => {
            let entries: Vec<String> = out
                .stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("wtmp"))
                .map(|l| clip(&l.split_whitespace().collect::<Vec<_>>().join(" "), 110))
                .collect();
            checks.push(check(
                "Últimos ingresos (last)",
                if entries.is_empty() { "sin registros".into() } else { entries.join("\n") },
                CheckStatus::Info,
            ));
        }
        _ => checks.push(check("Últimos ingresos (last)", "no se pudo leer el registro", CheckStatus::Info)),
    }

    checks.push(check(
        "sudo sin contraseña (NOPASSWD)",
        "requiere root: /etc/sudoers no se puede leer",
        CheckStatus::Info,
    ));

    (section("users", "Usuarios y acceso", checks), facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grupos_y_cuentas() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\ntoor:x:0:0::/root:/bin/sh\nana:x:1000:1000:Ana,,,:/home/ana:/bin/bash\nnobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\nroto";
        let accounts = parse_passwd(passwd);
        assert_eq!(accounts.len(), 4);
        assert!(!has_login_shell("/usr/sbin/nologin"));
        assert!(has_login_shell("/usr/bin/zsh"));
        let groups = parse_group("docker:x:989:ana,bob\nana:x:1000:\nsudo:x:27:\n");
        assert_eq!(members("docker", &groups, &accounts), ["ana", "bob"]);
        // Grupo principal.
        assert_eq!(members("ana", &groups, &accounts), ["ana"]);
        assert!(members("sudo", &groups, &accounts).is_empty());
        assert!(members("lxd", &groups, &accounts).is_empty());
    }
}
