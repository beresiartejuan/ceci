//! Kernel y endurecimiento: sysctl, AppArmor, Secure Boot, vulnerabilidades
//! de CPU y módulos que "manchan" el kernel.

use ceci_protocol::{CheckStatus, ScanSection};

use super::util::{check, list, read, section};

/// Un sysctl a revisar: ruta bajo /proc/sys, nombre y si el valor está bien.
struct Sysctl {
    path: &'static str,
    ok: fn(i64) -> bool,
    want: &'static str,
    why: &'static str,
}

const SYSCTLS: &[Sysctl] = &[
    Sysctl { path: "kernel/kptr_restrict", ok: |v| v >= 1, want: "≥ 1", why: "oculta direcciones del kernel" },
    Sysctl { path: "kernel/dmesg_restrict", ok: |v| v == 1, want: "1", why: "sólo root lee dmesg" },
    Sysctl {
        path: "kernel/yama/ptrace_scope",
        ok: |v| v >= 1,
        want: "≥ 1",
        why: "un proceso no puede leer la memoria de otro del mismo usuario",
    },
    Sysctl { path: "kernel/unprivileged_bpf_disabled", ok: |v| v >= 1, want: "≥ 1", why: "BPF sólo para root" },
    Sysctl { path: "kernel/perf_event_paranoid", ok: |v| v >= 2, want: "≥ 2", why: "limita perf a usuarios comunes" },
    Sysctl { path: "fs/protected_symlinks", ok: |v| v == 1, want: "1", why: "evita ataques con enlaces en /tmp" },
    Sysctl { path: "fs/protected_hardlinks", ok: |v| v == 1, want: "1", why: "evita ataques con enlaces duros" },
    Sysctl { path: "fs/protected_fifos", ok: |v| v >= 1, want: "≥ 1", why: "protege FIFOs en carpetas compartidas" },
    Sysctl {
        path: "fs/protected_regular",
        ok: |v| v >= 1,
        want: "≥ 1",
        why: "protege archivos en carpetas compartidas",
    },
    Sysctl {
        path: "fs/suid_dumpable",
        ok: |v| v == 0,
        want: "0",
        why: "programas setuid no dejan volcados de memoria",
    },
    Sysctl { path: "net/ipv4/tcp_syncookies", ok: |v| v == 1, want: "1", why: "resiste inundaciones SYN" },
    Sysctl {
        path: "net/ipv4/conf/all/accept_redirects",
        ok: |v| v == 0,
        want: "0",
        why: "ignora redirecciones ICMP (desvío de tráfico en la LAN)",
    },
    Sysctl {
        path: "net/ipv6/conf/all/accept_redirects",
        ok: |v| v == 0,
        want: "0",
        why: "ignora redirecciones ICMPv6",
    },
    Sysctl {
        path: "net/ipv4/conf/all/send_redirects",
        ok: |v| v == 0,
        want: "0",
        why: "no manda redirecciones (no es un router)",
    },
    Sysctl {
        path: "net/ipv4/conf/all/accept_source_route",
        ok: |v| v == 0,
        want: "0",
        why: "rechaza paquetes con ruta de origen",
    },
    Sysctl {
        path: "kernel/sysrq",
        ok: |v| v != 1,
        want: "≠ 1",
        why: "SysRq completo permite matar procesos desde el teclado",
    },
];

/// Banderas de `/proc/sys/kernel/tainted`, por bit.
const TAINT: &[(u32, char, &str)] = &[
    (0, 'P', "módulo propietario"),
    (1, 'F', "módulo cargado a la fuerza"),
    (3, 'R', "módulo descargado a la fuerza"),
    (4, 'M', "error de hardware (machine check)"),
    (5, 'B', "página de memoria dañada"),
    (6, 'U', "pedido desde espacio de usuario"),
    (7, 'D', "el kernel tuvo un oops"),
    (8, 'A', "tabla ACPI reemplazada"),
    (9, 'W', "el kernel emitió una advertencia"),
    (10, 'C', "módulo de staging"),
    (11, 'I', "parche de firmware"),
    (12, 'O', "módulo fuera del árbol"),
    (13, 'E', "módulo sin firmar"),
    (14, 'L', "bloqueo suave"),
    (15, 'K', "parche en caliente"),
];

/// Descripción de las banderas activas de `tainted`.
pub fn taint_flags(value: u64) -> Vec<String> {
    TAINT.iter().filter(|(bit, _, _)| value & (1 << bit) != 0).map(|(_, c, d)| format!("{c}: {d}")).collect()
}

/// Valor de Secure Boot desde efivars: 4 bytes de atributos y el dato.
pub fn secure_boot(bytes: &[u8]) -> Option<bool> {
    (bytes.len() >= 5).then(|| bytes[4] == 1)
}

#[derive(Debug, Default, Clone)]
pub struct KernelFacts {
    pub aslr: Option<i64>,
    /// `ruta = valor (quiero X: por qué)`.
    pub weak: Vec<String>,
    pub apparmor: Option<bool>,
    pub secure_boot: Option<bool>,
    pub vulnerable: Vec<String>,
    /// Módulos fuera del árbol o sin firmar.
    pub foreign_modules: Vec<String>,
    pub taint: u64,
}

fn sysctl(path: &str) -> Option<i64> {
    read(format!("/proc/sys/{path}")).and_then(|v| v.split_whitespace().next().and_then(|x| x.parse().ok()))
}

pub fn collect() -> (ScanSection, KernelFacts) {
    let mut checks = Vec::new();
    let mut facts = KernelFacts { aslr: sysctl("kernel/randomize_va_space"), ..Default::default() };

    checks.push(match facts.aslr {
        Some(2) => check("ASLR (kernel.randomize_va_space)", "2 (completo)", CheckStatus::Ok),
        Some(v) => check("ASLR (kernel.randomize_va_space)", format!("{v} (debería ser 2)"), CheckStatus::Bad),
        None => check("ASLR (kernel.randomize_va_space)", "no se pudo leer", CheckStatus::Info),
    });
    for s in SYSCTLS {
        let name = s.path.replace('/', ".");
        let Some(v) = sysctl(s.path) else { continue };
        let ok = (s.ok)(v);
        if !ok {
            facts.weak.push(format!("{name} = {v} (conviene {}: {})", s.want, s.why));
        }
        checks.push(check(name, v.to_string(), if ok { CheckStatus::Ok } else { CheckStatus::Warn }));
    }
    // rp_filter efectivo: el mayor entre all y default (como hace el kernel por interfaz).
    let rp =
        [sysctl("net/ipv4/conf/all/rp_filter"), sysctl("net/ipv4/conf/default/rp_filter")].into_iter().flatten().max();
    if let Some(rp) = rp {
        let ok = rp >= 1;
        if !ok {
            facts
                .weak
                .push(format!("net.ipv4.conf.*.rp_filter = {rp} (conviene 1 o 2: descarta paquetes con origen falso)"));
        }
        checks.push(check(
            "net.ipv4.conf.{all,default}.rp_filter",
            rp.to_string(),
            if ok { CheckStatus::Ok } else { CheckStatus::Warn },
        ));
    }
    if let Some(v) = sysctl("net/ipv4/ip_forward") {
        checks.push(check(
            "net.ipv4.ip_forward",
            if v == 1 { "1 (Docker y Tailscale lo usan)".into() } else { v.to_string() },
            CheckStatus::Info,
        ));
    }

    facts.apparmor = read("/sys/module/apparmor/parameters/enabled").map(|v| v.trim() == "Y");
    checks.push(match facts.apparmor {
        Some(true) => check("AppArmor", "activado (los perfiles requieren root)", CheckStatus::Ok),
        Some(false) => check("AppArmor", "desactivado", CheckStatus::Warn),
        None => check("AppArmor", "no disponible", CheckStatus::Warn),
    });

    let efi = std::path::Path::new("/sys/firmware/efi").exists();
    facts.secure_boot = std::fs::read("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c")
        .ok()
        .and_then(|b| secure_boot(&b));
    checks.push(match (efi, facts.secure_boot) {
        (false, _) => check("Secure Boot", "no aplica (arranque BIOS legacy)", CheckStatus::Info),
        (true, Some(true)) => check("Secure Boot", "activado", CheckStatus::Ok),
        (true, Some(false)) => check("Secure Boot", "desactivado", CheckStatus::Warn),
        (true, None) => check("Secure Boot", "no se pudo leer", CheckStatus::Info),
    });
    // "[none] integrity confidentiality": el elegido va entre corchetes.
    if let Some(text) = read("/sys/kernel/security/lockdown") {
        let mode = text.split_whitespace().find_map(|w| w.strip_prefix('[')?.strip_suffix(']')).unwrap_or(&text);
        checks.push(check("Lockdown del kernel", mode.to_string(), CheckStatus::Info));
    }

    // Vulnerabilidades de CPU.
    if let Ok(dir) = std::fs::read_dir("/sys/devices/system/cpu/vulnerabilities") {
        let mut all: Vec<(String, String)> =
            dir.flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, read(e.path())?))).collect();
        all.sort();
        facts.vulnerable =
            all.iter().filter(|(_, v)| v.starts_with("Vulnerable")).map(|(n, v)| format!("{n}: {v}")).collect();
        let mitigated = all.iter().filter(|(_, v)| v.starts_with("Mitigation")).count();
        checks.push(check(
            "Vulnerabilidades de CPU",
            if facts.vulnerable.is_empty() {
                format!("ninguna sin mitigar ({mitigated} mitigadas)")
            } else {
                facts.vulnerable.join("\n")
            },
            if facts.vulnerable.is_empty() { CheckStatus::Ok } else { CheckStatus::Bad },
        ));
    }

    // Kernel "manchado" y módulos responsables.
    facts.taint = sysctl("kernel/tainted").unwrap_or(0).max(0) as u64;
    if let Ok(dir) = std::fs::read_dir("/sys/module") {
        let mut mods: Vec<String> = dir
            .flatten()
            .filter_map(|e| {
                let t = read(e.path().join("taint"))?;
                let t = t.trim();
                (!t.is_empty()).then(|| format!("{} ({t})", e.file_name().to_string_lossy()))
            })
            .collect();
        mods.sort();
        facts.foreign_modules = mods;
    }
    checks.push(if facts.taint == 0 {
        check("Kernel manchado (tainted)", "no", CheckStatus::Ok)
    } else {
        check(
            "Kernel manchado (tainted)",
            format!("{}: {}", facts.taint, taint_flags(facts.taint).join(", ")),
            CheckStatus::Warn,
        )
    });
    if !facts.foreign_modules.is_empty() {
        checks.push(check("Módulos fuera del árbol o sin firmar", list(&facts.foreign_modules, 15), CheckStatus::Warn));
    }

    (section("kernel", "Kernel y endurecimiento", checks), facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banderas_de_taint() {
        assert!(taint_flags(0).is_empty());
        let f = taint_flags((1 << 12) | (1 << 13) | 1);
        assert_eq!(f.len(), 3);
        assert!(f[0].starts_with("P:"));
        assert!(f[2].starts_with("E:"));
    }

    #[test]
    fn secure_boot_de_efivars() {
        assert_eq!(secure_boot(&[6, 0, 0, 0, 1]), Some(true));
        assert_eq!(secure_boot(&[6, 0, 0, 0, 0]), Some(false));
        assert_eq!(secure_boot(&[6, 0]), None);
    }
}
