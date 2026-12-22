//! Paquetes y actualizaciones (apt).

use ceci_protocol::{CheckStatus, ScanSection};

use super::system::SystemFacts;
use super::util::{check, list, local_time, mtime, now_secs, run, section, stdout};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Upgradable {
    pub names: Vec<String>,
    pub security: Vec<String>,
}

/// `apt list --upgradable`: `nombre/suite1,suite2 versión arq [upgradable from: x]`.
pub fn parse_upgradable(text: &str) -> Upgradable {
    let mut up = Upgradable::default();
    for line in text.lines() {
        let Some(first) = line.split_whitespace().next() else { continue };
        let Some((name, suites)) = first.split_once('/') else { continue };
        if suites.split(',').any(|s| s.contains("-security")) {
            up.security.push(name.to_string());
        }
        up.names.push(name.to_string());
    }
    up
}

#[derive(Debug, Default, Clone)]
pub struct PackageFacts {
    pub upgradable: Option<Upgradable>,
    /// Días desde el último `apt update`.
    pub lists_age_days: Option<u64>,
    pub unattended_installed: bool,
    pub unattended_enabled: bool,
}

/// Último `apt update`: los archivos de las listas conservan la fecha del
/// servidor, así que se usa la del directorio y los sellos de apt.
fn lists_updated() -> Option<u64> {
    let mut times: Vec<u64> =
        ["/var/lib/apt/lists", "/var/lib/apt/lists/partial", "/var/lib/apt/periodic/update-success-stamp"]
            .iter()
            .filter_map(mtime)
            .collect();
    if let Ok(entries) = std::fs::read_dir("/var/lib/apt/lists") {
        times.extend(
            entries
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with("InRelease"))
                .filter_map(|e| mtime(e.path())),
        );
    }
    times.into_iter().max()
}

/// `APT::Periodic::Unattended-Upgrade "1";` en `apt-config dump`.
pub fn periodic_enabled(dump: &str, key: &str) -> bool {
    dump.lines().any(|l| {
        l.trim().strip_prefix(key).is_some_and(|rest| {
            rest.trim().trim_end_matches(';').trim_matches('"').trim() != "0" && !rest.trim().is_empty()
        })
    })
}

pub async fn collect(system: Option<&SystemFacts>) -> (ScanSection, PackageFacts, Option<String>) {
    let mut checks = Vec::new();
    let mut facts = PackageFacts::default();
    let mut note = None;

    match stdout("apt", &["list", "--upgradable"], 90).await {
        Ok(out) => {
            let up = parse_upgradable(&out);
            checks.push(check(
                "Actualizaciones pendientes",
                if up.names.is_empty() {
                    "ninguna".into()
                } else {
                    format!("{}: {}", up.names.len(), list(&up.names, 30))
                },
                if up.names.is_empty() { CheckStatus::Ok } else { CheckStatus::Warn },
            ));
            checks.push(check(
                "De seguridad",
                if up.security.is_empty() {
                    "ninguna".into()
                } else {
                    format!("{}: {}", up.security.len(), list(&up.security, 30))
                },
                if up.security.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
            ));
            facts.upgradable = Some(up);
        }
        Err(e) => {
            note = Some(format!("apt no respondió: {e:#}"));
            checks.push(check("Actualizaciones pendientes", "no se pudo consultar apt", CheckStatus::Info));
        }
    }

    if let Some(at) = lists_updated() {
        let days = now_secs().saturating_sub(at) / 86_400;
        facts.lists_age_days = Some(days);
        checks.push(check(
            "Último apt update",
            format!("{} (hace {days} días)", local_time(at)),
            match days {
                0..=7 => CheckStatus::Ok,
                8..=14 => CheckStatus::Warn,
                _ => CheckStatus::Bad,
            },
        ));
    }

    facts.unattended_installed = run("dpkg-query", &["-W", "-f=${Status}", "unattended-upgrades"], 10)
        .await
        .is_ok_and(|o| o.success && o.stdout.contains("install ok installed"));
    if facts.unattended_installed
        && let Ok(dump) = stdout("apt-config", &["dump"], 10).await
    {
        facts.unattended_enabled = periodic_enabled(&dump, "APT::Periodic::Unattended-Upgrade");
    }
    checks.push(check(
        "Actualizaciones automáticas (unattended-upgrades)",
        match (facts.unattended_installed, facts.unattended_enabled) {
            (true, true) => "instalado y activado",
            (true, false) => "instalado pero no activado (falta APT::Periodic::Unattended-Upgrade)",
            (false, _) => "no instalado",
        },
        if facts.unattended_enabled { CheckStatus::Ok } else { CheckStatus::Warn },
    ));

    if let Some(sys) = system {
        checks.push(match &sys.newer_kernel {
            Some(n) => check(
                "Kernel",
                format!("corre {} pero está instalado {n}: falta reiniciar", sys.running_kernel),
                CheckStatus::Warn,
            ),
            None => check("Kernel", format!("corre el más nuevo instalado ({})", sys.running_kernel), CheckStatus::Ok),
        });
    }

    // Repositorios de terceros (sólo nombres de archivo).
    let repos: Vec<String> = std::fs::read_dir("/etc/apt/sources.list.d")
        .map(|d| {
            let mut v: Vec<String> = d
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.ends_with(".list") || n.ends_with(".sources"))
                .filter(|n| n != "debian.sources")
                .collect();
            v.sort();
            v
        })
        .unwrap_or_default();
    checks.push(check("Repositorios extra (sources.list.d)", list(&repos, 15), CheckStatus::Info));

    (section("packages", "Paquetes y actualizaciones", checks), facts, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lista_de_actualizaciones() {
        let out = "Listing...\nopenssl/stable-security 3.5.1-1+deb13u1 amd64 [upgradable from: 3.5.1-1]\nbrave-browser/stable 1.2 amd64 [upgradable from: 1.1]\nlibc6/stable,stable-security 2.41-12 amd64 [upgradable from: 2.41-11]\n";
        let up = parse_upgradable(out);
        assert_eq!(up.names, ["openssl", "brave-browser", "libc6"]);
        assert_eq!(up.security, ["openssl", "libc6"]);
        assert_eq!(parse_upgradable("Listing...\n"), Upgradable::default());
    }

    #[test]
    fn periodic() {
        let dump = "APT::Periodic \"\";\nAPT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n";
        assert!(periodic_enabled(dump, "APT::Periodic::Unattended-Upgrade"));
        assert!(!periodic_enabled("APT::Periodic::Unattended-Upgrade \"0\";", "APT::Periodic::Unattended-Upgrade"));
        assert!(!periodic_enabled("APT::Periodic \"\";", "APT::Periodic::Unattended-Upgrade"));
    }
}
