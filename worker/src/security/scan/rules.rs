//! Hallazgos por reglas fijas, calibradas para una PC de escritorio en una
//! red hogareña (detrás de NAT) a la que se entra por Tailscale.

use std::collections::{BTreeMap, BTreeSet};

use ceci_protocol::{NetScope, ScanData, SecurityFinding, SecuritySeverity};

use super::Facts;
use super::network::host_port;
use super::util::{FindingExt, finding, list};

use SecuritySeverity::*;

/// Servicios que no deberían quedar abiertos a la red: puerto, nombre y gravedad.
const SENSITIVE_PORTS: &[(u16, &str, SecuritySeverity)] = &[
    (2375, "la API de Docker sin TLS (control total de la máquina)", Critical),
    (2376, "la API de Docker", High),
    (11434, "Ollama (API sin autenticación)", High),
    (1234, "LM Studio (API sin autenticación)", High),
    (8188, "ComfyUI (sin autenticación)", High),
    (7860, "una interfaz Gradio / Stable Diffusion (sin autenticación)", High),
    (8888, "Jupyter (ejecuta código)", High),
    (6379, "Redis (sin autenticación por defecto)", High),
    (27017, "MongoDB", High),
    (9200, "Elasticsearch", High),
    (11211, "Memcached", High),
    (5984, "CouchDB", High),
    (5432, "PostgreSQL", High),
    (3306, "MySQL/MariaDB", High),
    (2049, "NFS", High),
    (3389, "escritorio remoto (RDP)", High),
    (5900, "VNC", High),
    (5901, "VNC", High),
    (6000, "X11 (pantalla y teclado)", High),
    (139, "Samba", Medium),
    (445, "Samba", Medium),
    (631, "CUPS (impresión)", Low),
];

/// Procesos que son servicios sensibles aunque usen otro puerto.
const SENSITIVE_PROCS: &[(&str, &str)] = &[
    ("ollama", "Ollama (API sin autenticación)"),
    ("redis-server", "Redis"),
    ("mongod", "MongoDB"),
    ("postgres", "PostgreSQL"),
    ("mysqld", "MySQL"),
    ("mariadbd", "MariaDB"),
    ("dockerd", "la API de Docker"),
    ("jupyter-lab", "Jupyter"),
    ("jupyter-noteboo", "Jupyter"),
    ("x11vnc", "VNC"),
    ("Xvnc", "VNC"),
    ("memcached", "Memcached"),
];

/// Puertos UDP normales en un escritorio (DHCP, mDNS, Tailscale, SSDP, NTP).
const BENIGN_UDP: &[u16] = &[68, 546, 5353, 5355, 41641, 1900, 123, 137, 138];

fn exposed(scope: NetScope) -> bool {
    matches!(scope, NetScope::All | NetScope::Lan | NetScope::Public)
}

/// Puertos abiertos más allá de esta máquina y de Tailscale, agrupados por
/// protocolo y puerto (en cualquiera de las fotos).
struct Open {
    addrs: BTreeSet<String>,
    process: Option<String>,
    public: bool,
}

fn open_ports(data: &ScanData) -> BTreeMap<(String, u16), Open> {
    let mut open: BTreeMap<(String, u16), Open> = BTreeMap::new();
    let Some(net) = &data.network else { return open };
    for s in net.snapshots.iter().flat_map(|s| &s.listening) {
        if !exposed(s.scope) {
            continue;
        }
        let entry = open.entry((s.proto.clone(), s.local_port)).or_insert_with(|| Open {
            addrs: BTreeSet::new(),
            process: None,
            public: false,
        });
        entry.addrs.insert(host_port(&s.local_addr, s.local_port));
        entry.public |= s.scope == NetScope::Public;
        if entry.process.is_none() {
            entry.process.clone_from(&s.process);
        }
    }
    open
}

pub fn evaluate(data: &ScanData, facts: &Facts) -> Vec<SecurityFinding> {
    let mut out = Vec::new();
    network(data, facts, &mut out);
    ssh(facts, &mut out);
    users(facts, &mut out);
    processes(data, facts, &mut out);
    resources(data, &mut out);
    persistence(facts, &mut out);
    packages(facts, &mut out);
    kernel(facts, &mut out);
    files(facts, &mut out);
    desktop(facts, &mut out);
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.category.cmp(&b.category)));
    out
}

// ---------------------------------------------------------------- red

fn network(data: &ScanData, facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let ssh_ports: Vec<u16> = facts.ssh.as_ref().map(|s| s.config.ports.clone()).unwrap_or_else(|| vec![22]);
    let mut exposures = 0;
    for ((proto, port), open) in open_ports(data) {
        if proto == "tcp" && ssh_ports.contains(&port) {
            // Lo evalúan las reglas de SSH.
            exposures += 1;
            continue;
        }
        if proto == "udp" && (BENIGN_UDP.contains(&port) || port >= 32768) {
            continue;
        }
        if open.process.as_deref() == Some("tailscaled") {
            continue;
        }
        exposures += 1;
        let by_port = SENSITIVE_PORTS.iter().find(|(p, _, _)| *p == port).map(|(_, n, s)| (*n, *s));
        let by_proc = open
            .process
            .as_deref()
            .and_then(|p| SENSITIVE_PROCS.iter().find(|(name, _)| p == *name))
            .map(|(_, n)| (*n, High));
        let what = by_port.or(by_proc);
        let mut severity = match (&what, proto.as_str()) {
            (Some((_, s)), _) => *s,
            (None, "udp") => Low,
            (None, _) => Medium,
        };
        if open.public && severity < High {
            severity = High;
        }
        let who =
            open.process.as_deref().map_or("un proceso (el dueño no se ve sin root)".to_string(), |p| p.to_string());
        let title = match what {
            Some((name, _)) => format!("{name} abierto a la red en el puerto {port}/{proto}"),
            None => format!("Puerto {port}/{proto} abierto a la red ({who})"),
        };
        let detail = format!(
            "{who} escucha en {} — se puede conectar cualquier equipo de la red local{}, no sólo esta máquina o Tailscale.",
            list(&open.addrs.iter().cloned().collect::<Vec<_>>(), 4),
            if open.public { " e incluso desde internet (IP pública)" } else { "" },
        );
        out.push(
            finding(format!("listen-{proto}-{port}"), severity, "red", title, detail)
                .evidence(open.addrs.iter().cloned().collect::<Vec<_>>().join(", "))
                .fix("Si no hace falta desde otras máquinas, configurarlo para escuchar en 127.0.0.1 (o sólo en la IP de Tailscale); si no, limitarlo con un firewall."),
        );
    }

    let docker_exposed = facts.desktop.as_ref().and_then(|d| d.docker.as_ref()).map_or(0, |d| d.exposed.len());
    if let Some(net) = &facts.net
        && !net.firewall.active
    {
        let (severity, detail) = if exposures + docker_exposed > 0 {
            (
                Medium,
                format!(
                    "No hay firewall activo y hay {} servicio(s) escuchando hacia la red local: nada filtra quién se conecta.",
                    exposures + docker_exposed
                ),
            )
        } else {
            (Low, "No hay firewall activo. Hoy no hay servicios abiertos a la red, pero cualquiera que se abra en el futuro queda expuesto.".to_string())
        };
        out.push(
            finding("no-firewall", severity, "red", "Sin firewall activo", detail)
                .evidence(net.firewall.text.clone())
                .fix("Activar un firewall que deje entrar sólo por Tailscale, p. ej. `sudo ufw default deny incoming && sudo ufw allow in on tailscale0 && sudo ufw enable` (ojo: Docker publica puertos por fuera de ufw)."),
        );
    }

    if let Some(ts) = facts.net.as_ref().and_then(|n| n.tailscale.as_ref())
        && ts.funnel
    {
        out.push(
            finding(
                "tailscale-funnel",
                High,
                "red",
                "Tailscale Funnel publica algo en internet",
                "Funnel hace accesible un servicio de esta máquina desde cualquier lugar de internet, no sólo desde la tailnet.",
            )
            .fix("Revisar con `tailscale funnel status` y apagarlo si no es intencional (`tailscale funnel reset`)."),
        );
    }

    // Conexiones a puertos típicos de pools de minería o shells remotas.
    if let Some(net) = &data.network {
        let odd: BTreeSet<String> = net
            .snapshots
            .iter()
            .flat_map(|s| &s.connections)
            .filter(|c| c.state == "ESTAB")
            .filter(|c| matches!(c.peer_port, Some(3333 | 4444 | 14444 | 45700 | 5555 | 7777)))
            .filter(|c| c.peer_addr.as_deref().is_some_and(|p| super::network::scope_of(p) == NetScope::Public))
            .map(|c| {
                format!(
                    "{} {}",
                    host_port(c.peer_addr.as_deref().unwrap_or(""), c.peer_port.unwrap_or(0)),
                    c.process.as_deref().unwrap_or("?")
                )
            })
            .collect();
        if !odd.is_empty() {
            out.push(
                finding(
                    "connection-odd-port",
                    Medium,
                    "red",
                    "Conexiones a puertos típicos de minería o shells remotas",
                    "Hay conexiones establecidas a internet en puertos que usan los pools de minería (3333, 14444…) o las shells inversas (4444…). Puede ser legítimo, pero conviene ver qué proceso es.",
                )
                .evidence(odd.into_iter().collect::<Vec<_>>().join(", "))
                .fix("Identificar el proceso con `ss -tnp` y revisar su ejecutable y origen."),
            );
        }
    }
}

// ---------------------------------------------------------------- ssh

fn ssh(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(ssh) = &facts.ssh else { return };
    let c = &ssh.config;
    if !ssh.active {
        return;
    }
    let addrs: Vec<String> = ssh.listening.iter().map(|(a, _)| a.clone()).collect();
    let evidence = if addrs.is_empty() { format!("puertos {:?}", c.ports) } else { addrs.join(", ") };

    if c.permit_empty {
        out.push(
            finding(
                "ssh-empty-passwords",
                Critical,
                "ssh",
                "SSH acepta cuentas sin contraseña",
                "PermitEmptyPasswords está en yes: una cuenta sin contraseña puede entrar por SSH sin nada.",
            )
            .evidence("PermitEmptyPasswords yes")
            .fix("Poner `PermitEmptyPasswords no` en /etc/ssh/sshd_config y `sudo systemctl reload ssh`."),
        );
    }
    if c.permit_root_login == "yes" {
        out.push(
            finding(
                "ssh-root-login",
                High,
                "ssh",
                "SSH permite entrar como root",
                "PermitRootLogin está en yes: root puede entrar directo (también con contraseña si está habilitada).",
            )
            .evidence("PermitRootLogin yes")
            .fix("Poner `PermitRootLogin no` (o `prohibit-password`) y recargar sshd."),
        );
    }
    if c.password_login() {
        let (severity, detail) = if ssh.exposed() {
            (
                High,
                format!(
                    "sshd acepta contraseñas y escucha hacia la red local: cualquiera en la LAN (o un equipo comprometido) puede probar contraseñas{}.",
                    if ssh.fail2ban {
                        "; fail2ban está activo, lo que frena los intentos"
                    } else {
                        " sin límite (no hay fail2ban)"
                    }
                ),
            )
        } else {
            (Low, "sshd acepta contraseñas, aunque sólo escucha en esta máquina o en Tailscale.".to_string())
        };
        out.push(
            finding("ssh-password-auth", severity, "ssh", "SSH acepta contraseñas", detail)
                .evidence(format!(
                    "PasswordAuthentication {}, KbdInteractiveAuthentication {}, UsePAM {}; escucha en {evidence}",
                    if c.password_auth { "yes" } else { "no" },
                    if c.kbd_interactive { "yes" } else { "no" },
                    if c.use_pam { "yes" } else { "no" },
                ))
                .fix("Usar sólo claves: `PasswordAuthentication no` y `KbdInteractiveAuthentication no` en un archivo de /etc/ssh/sshd_config.d/, y `sudo systemctl reload ssh`."),
        );
    } else if ssh.exposed() {
        out.push(
            finding(
                "ssh-exposed-lan",
                Low,
                "ssh",
                "SSH escucha hacia la red local",
                "sshd sólo acepta claves, pero escucha en todas las interfaces. Si se entra siempre por Tailscale, puede escuchar sólo ahí.",
            )
            .evidence(evidence.clone())
            .fix("Poner `ListenAddress` con la IP de Tailscale, o filtrar el puerto con un firewall."),
        );
    }
    if c.max_auth_tries > 6 {
        out.push(
            finding(
                "ssh-max-auth-tries",
                Low,
                "ssh",
                "SSH permite muchos intentos por conexión",
                format!("MaxAuthTries está en {}: más intentos de contraseña por conexión.", c.max_auth_tries),
            )
            .fix("Bajarlo a 3–4."),
        );
    }
}

// ---------------------------------------------------------------- usuarios

fn users(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(u) = &facts.users else { return };
    if !u.extra_uid0.is_empty() {
        out.push(
            finding(
                "users-extra-uid0",
                Critical,
                "usuarios",
                "Hay otras cuentas con uid 0 (root)",
                "Cualquier cuenta con uid 0 es root. Además de root no debería haber ninguna: es una puerta trasera típica.",
            )
            .evidence(u.extra_uid0.join(", "))
            .fix("Revisar /etc/passwd y borrar o corregir esas cuentas."),
        );
    }
    for (group, members) in &u.powerful {
        let (severity, why) = match group.as_str() {
            "docker" => (Medium, "el grupo docker equivale a root: puede montar todo el disco en un contenedor"),
            "lxd" | "incus-admin" => (Medium, "el grupo equivale a root: puede crear contenedores privilegiados"),
            "disk" => (Medium, "el grupo disk lee y escribe los discos en crudo (incluido /etc/shadow)"),
            _ => (Low, "el grupo controla máquinas virtuales y puede leer sus discos"),
        };
        out.push(
            finding(
                format!("users-{group}-group"),
                severity,
                "usuarios",
                format!("Usuarios en el grupo {group}"),
                format!("{}: {why}. Si alguien toma esa cuenta (o un programa que corre con ella), es root sin pedir contraseña.", members.join(", ")),
            )
            .evidence(format!("{group}: {}", members.join(", ")))
            .fix(if group == "docker" {
                "Si no hace falta, sacarlo del grupo (`sudo gpasswd -d USUARIO docker`) y usar `sudo docker`, o Docker rootless."
            } else {
                "Si no hace falta, sacar al usuario del grupo (`sudo gpasswd -d USUARIO GRUPO`)."
            }),
        );
    }
}

// ---------------------------------------------------------------- procesos y recursos

fn processes(data: &ScanData, facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(report) = &data.processes else { return };
    let mut by_name: BTreeMap<String, (SecuritySeverity, Vec<String>)> = BTreeMap::new();
    for p in &report.suspicious {
        let severity = facts.suspects.get(&p.pid).copied().unwrap_or(High);
        let e = by_name.entry(p.name.clone()).or_insert((Info, Vec::new()));
        e.0 = e.0.max(severity);
        e.1.push(format!(
            "pid {} ({}): {} — {}",
            p.pid,
            p.user,
            super::util::clip(&p.command, 200),
            p.flags.join("; ")
        ));
    }
    for (name, (severity, evidence)) in by_name {
        out.push(
            finding(
                format!("process-{name}"),
                severity,
                "procesos",
                format!("Proceso sospechoso: {name}"),
                "Este proceso tiene rasgos típicos de malware (ver la evidencia). Puede ser legítimo, pero hay que confirmarlo.",
            )
            .evidence(evidence.join("\n"))
            .fix("Ver qué es con `ls -l /proc/PID/exe`, `cat /proc/PID/cmdline` y su proceso padre; si no se reconoce, matarlo y buscar cómo arrancó (cron, servicios, autostart)."),
        );
    }
}

fn resources(data: &ScanData, out: &mut Vec<SecurityFinding>) {
    let Some(r) = &data.resources else { return };
    if r.samples.len() >= 5 && r.cpu_avg > 90.0 {
        out.push(
            finding(
                "resources-cpu",
                Medium,
                "recursos",
                "CPU saturada durante el escaneo",
                format!("El uso promedio de CPU fue {:.0}% durante unos minutos: algo la está usando a fondo (puede ser trabajo normal o un minero).", r.cpu_avg),
            )
            .fix("Ver los procesos con más CPU en el informe."),
        );
    }
    if r.memory_total_mb > 0 && r.mem_avg_mb * 100 / r.memory_total_mb > 90 {
        out.push(
            finding(
                "resources-memory",
                Medium,
                "recursos",
                "Memoria casi llena",
                format!("Se usó en promedio {} de {} MB de RAM.", r.mem_avg_mb, r.memory_total_mb),
            )
            .fix("Ver los procesos con más memoria en el informe."),
        );
    }
    for d in &r.disks {
        if d.size_mb > 0 && d.used_mb * 100 / d.size_mb > 90 {
            out.push(
                finding(
                    format!("disk-full-{}", d.mount),
                    Medium,
                    "recursos",
                    format!("Disco casi lleno: {}", d.mount),
                    format!(
                        "{} usa {} de {} MB ({}%). Con el disco lleno fallan los logs y las actualizaciones.",
                        d.mount,
                        d.used_mb,
                        d.size_mb,
                        d.used_mb * 100 / d.size_mb
                    ),
                )
                .fix("Liberar espacio (`ncdu`, `sudo apt clean`, `docker system prune`)."),
            );
        }
    }
    let hot: Vec<String> = r
        .temperatures
        .iter()
        .filter(|t| t.celsius > 85.0)
        .map(|t| format!("{}: {:.0} °C", t.label, t.celsius))
        .collect();
    if !hot.is_empty() {
        out.push(
            finding(
                "resources-temperature",
                Medium,
                "recursos",
                "Temperaturas altas",
                "Algún sensor pasa los 85 °C: puede ser carga sostenida, mala ventilación o polvo.",
            )
            .evidence(hot.join(", "))
            .fix("Revisar ventilación y qué está usando CPU."),
        );
    }
}

// ---------------------------------------------------------------- persistencia

fn persistence(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(p) = &facts.persistence else { return };
    if let Some(preload) = &p.preload {
        out.push(
            finding(
                "ld-so-preload",
                High,
                "persistencia",
                "Existe /etc/ld.so.preload",
                "Ese archivo hace que una biblioteca se cargue en todos los programas; casi nunca se usa legítimamente y es una técnica típica de rootkits.",
            )
            .evidence(preload.clone())
            .fix("Ver qué biblioteca carga y de qué paquete viene (`dpkg -S`); si no se reconoce, investigar antes de borrarlo."),
        );
    }
    if !p.recent.is_empty() {
        out.push(
            finding(
                "persistence-recent",
                Low,
                "persistencia",
                "Archivos de arranque modificados en la última semana",
                "Cambiaron archivos que se ejecutan solos (servicios, cron, perfiles de shell). Seguramente fueron cambios propios, pero conviene confirmarlo.",
            )
            .evidence(p.recent.join("\n"))
            .fix("Revisar el contenido de cada archivo."),
        );
    }
    if !p.unpackaged.is_empty() {
        out.push(
            finding(
                "persistence-unpackaged",
                Low,
                "persistencia",
                "Tareas o servicios que no vienen de ningún paquete",
                "Estas entradas de arranque las creó alguien a mano (o un instalador). Conviene saber qué son.",
            )
            .evidence(p.unpackaged.join("\n"))
            .fix("Revisar cada una y borrar las que no se reconozcan."),
        );
    }
}

// ---------------------------------------------------------------- paquetes

fn packages(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    if let Some(p) = &facts.packages {
        let stale = p.lists_age_days.is_some_and(|d| d > 14);
        if let Some(up) = &p.upgradable
            && !up.security.is_empty()
        {
            let severity = if up.security.len() > 10 || stale { High } else { Medium };
            out.push(
                finding(
                    "packages-security-updates",
                    severity,
                    "paquetes",
                    format!("{} actualizaciones de seguridad pendientes", up.security.len()),
                    "Hay parches de seguridad publicados que todavía no están instalados.",
                )
                .evidence(list(&up.security, 40))
                .fix("`sudo apt update && sudo apt upgrade`."),
            );
        }
        if stale {
            out.push(
                finding(
                    "packages-stale-lists",
                    Medium,
                    "paquetes",
                    "Hace mucho que no se buscan actualizaciones",
                    format!("La última vez que se actualizó la lista de paquetes fue hace {} días: puede haber parches de seguridad que el sistema ni conoce.", p.lists_age_days.unwrap_or(0)),
                )
                .fix("`sudo apt update`, y activar las actualizaciones automáticas."),
            );
        }
        if !p.unattended_enabled {
            out.push(
                finding(
                    "packages-no-unattended",
                    Low,
                    "paquetes",
                    "Sin actualizaciones de seguridad automáticas",
                    if p.unattended_installed {
                        "unattended-upgrades está instalado pero no activado: los parches de seguridad no se instalan solos."
                    } else {
                        "unattended-upgrades no está instalado: los parches de seguridad no se instalan solos."
                    },
                )
                .fix("`sudo apt install unattended-upgrades && sudo dpkg-reconfigure -plow unattended-upgrades`."),
            );
        }
    }
    if let Some(why) = facts.system.as_ref().and_then(|s| s.reboot_needed.as_ref()) {
        out.push(
            finding(
                "system-reboot-needed",
                Low,
                "sistema",
                "Falta reiniciar",
                "Hay actualizaciones (por ejemplo del kernel) que no se aplican hasta reiniciar.",
            )
            .evidence(why.clone())
            .fix("Reiniciar cuando se pueda."),
        );
    }
}

// ---------------------------------------------------------------- kernel

fn kernel(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(k) = &facts.kernel else { return };
    if let Some(v) = k.aslr.filter(|v| *v != 2) {
        out.push(
            finding(
                "kernel-aslr",
                High,
                "kernel",
                "ASLR no está completo",
                "Sin aleatorización completa de direcciones es mucho más fácil explotar fallas de memoria.",
            )
            .evidence(format!("kernel.randomize_va_space = {v}"))
            .fix("`echo kernel.randomize_va_space=2 | sudo tee /etc/sysctl.d/90-aslr.conf && sudo sysctl --system`."),
        );
    }
    if !k.weak.is_empty() {
        out.push(
            finding(
                "kernel-sysctl",
                Low,
                "kernel",
                "Ajustes del kernel más laxos que lo recomendado",
                "Algunos parámetros de endurecimiento del kernel no están en el valor recomendado. Ninguno es grave por sí solo en un escritorio.",
            )
            .evidence(k.weak.join("\n"))
            .fix("Ponerlos en un archivo de /etc/sysctl.d/ y aplicar con `sudo sysctl --system` (ip_forward lo necesitan Docker y Tailscale)."),
        );
    }
    if !k.vulnerable.is_empty() {
        out.push(
            finding(
                "kernel-cpu-vulnerabilities",
                Medium,
                "kernel",
                "Vulnerabilidades de CPU sin mitigar",
                "El kernel informa fallas del procesador sin mitigación activa.",
            )
            .evidence(k.vulnerable.join("\n"))
            .fix("Instalar el microcódigo (`intel-microcode` o `amd64-microcode`), actualizar el kernel y no desactivar mitigaciones en la línea de arranque."),
        );
    }
    if k.apparmor == Some(false) {
        out.push(
            finding("kernel-apparmor", Low, "kernel", "AppArmor desactivado", "AppArmor limita lo que pueden hacer algunos programas si se los compromete.")
                .fix("Activarlo (viene por defecto en Debian): revisar la línea de arranque y `sudo systemctl enable --now apparmor`."),
        );
    }
    if k.taint & ((1 << 12) | (1 << 13)) != 0 && !k.foreign_modules.is_empty() {
        out.push(
            finding(
                "kernel-foreign-modules",
                Low,
                "kernel",
                "Módulos del kernel de fuera de Debian",
                "Hay módulos cargados que no vienen del kernel oficial o no están firmados (drivers propietarios, VirtualBox… o un rootkit). Conviene saber cuáles son.",
            )
            .evidence(k.foreign_modules.join(", "))
            .fix("Ver cada uno con `modinfo NOMBRE` y confirmar de qué paquete viene."),
        );
    }
}

// ---------------------------------------------------------------- archivos

fn files(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(f) = &facts.files else { return };
    if !f.suid_unowned.is_empty() {
        out.push(
            finding(
                "files-suid-unowned",
                High,
                "archivos",
                "Programas SUID/SGID que no vienen de ningún paquete",
                "Un programa SUID corre con los permisos de su dueño (normalmente root). Los que no instaló ningún paquete pueden ser una puerta trasera.",
            )
            .evidence(f.suid_unowned.join("\n"))
            .fix("Ver de dónde salió cada uno; si no se reconoce, quitarle el bit (`sudo chmod u-s,g-s RUTA`)."),
        );
    }
    if !f.writable_files.is_empty() || !f.writable_dirs.is_empty() {
        let mut ev = f.writable_files.clone();
        ev.extend(f.writable_dirs.iter().cloned());
        out.push(
            finding(
                "files-world-writable",
                High,
                "archivos",
                "Archivos de sistema que cualquiera puede modificar",
                "Cualquier usuario o programa puede cambiar estos archivos o carpetas del sistema y así ejecutar código como otro usuario o como root.",
            )
            .evidence(ev.join("\n"))
            .fix("`sudo chmod o-w RUTA` (y agregar sticky bit a las carpetas compartidas: `chmod +t`)."),
        );
    }
    if !f.system_bad.is_empty() {
        out.push(
            finding(
                "files-system-perms",
                Critical,
                "archivos",
                "Permisos peligrosos en archivos de cuentas",
                "Archivos como /etc/shadow o /etc/passwd tienen permisos que dejan leer hashes de contraseñas o modificar cuentas.",
            )
            .evidence(f.system_bad.join("\n"))
            .fix("Restaurar: `sudo chmod 640 /etc/shadow /etc/gshadow && sudo chmod 644 /etc/passwd /etc/group && sudo chmod 440 /etc/sudoers`."),
        );
    }
    if let Some(m) = f.config_mode.filter(|m| m & 0o077 != 0) {
        out.push(
            finding(
                "ceci-config-perms",
                Medium,
                "archivos",
                "La config de ceci la pueden leer otros",
                "El archivo de configuración del worker tiene claves de API; sólo debería poder leerlo su dueño.",
            )
            .evidence(format!("{} ({})", super::util::tilde(&crate::config::config_path()), super::util::octal(m)))
            .fix(format!("`chmod 600 {}`", crate::config::config_path().display())),
        );
    }
    if !f.exposed_secrets.is_empty() {
        out.push(
            finding(
                "files-secrets-readable",
                High,
                "archivos",
                "Archivos con credenciales legibles por otros",
                "Estos archivos guardan contraseñas, tokens o claves privadas y los puede leer el grupo u otros usuarios.",
            )
            .evidence(f.exposed_secrets.join("\n"))
            .fix("`chmod 600 ARCHIVO` (y `chmod 700` para carpetas como ~/.gnupg)."),
        );
    }
    if let Some(m) = f.ssh_dir_mode.filter(|m| m & 0o022 != 0) {
        out.push(
            finding(
                "files-ssh-dir",
                Medium,
                "archivos",
                "~/.ssh lo pueden modificar otros",
                "Si otro usuario puede escribir en ~/.ssh, puede agregar su clave en authorized_keys.",
            )
            .evidence(super::util::octal(m))
            .fix("`chmod 700 ~/.ssh`."),
        );
    }
    if let Some(m) = f.home_mode.filter(|m| m & 0o007 != 0) {
        out.push(
            finding(
                "files-home-open",
                Low,
                "archivos",
                "Otros usuarios pueden entrar al home",
                "El home tiene permisos para otros: cualquier cuenta de la máquina (incluidos servicios) puede leer los archivos que no estén protegidos.",
            )
            .evidence(super::util::octal(m))
            .fix("`chmod 700 ~`."),
        );
    }
}

// ---------------------------------------------------------------- escritorio

fn desktop(facts: &Facts, out: &mut Vec<SecurityFinding>) {
    let Some(d) = &facts.desktop else { return };
    let root_encrypted = d.encryption.as_ref().and_then(|e| e.root);
    if let Some(e) = &d.encryption {
        if e.root == Some(false) || e.home == Some(false) {
            out.push(
                finding(
                    "desktop-no-disk-encryption",
                    Low,
                    "escritorio",
                    "El disco no está cifrado",
                    "Si se roban la máquina o el disco, se pueden leer todos los archivos (incluidas las claves de ceci, de SSH y los navegadores).",
                )
                .fix("Cifrar con LUKS requiere reinstalar o migrar; como mínimo, guardar los secretos en un llavero cifrado."),
            );
        } else if !e.plain_swaps.is_empty() {
            out.push(
                finding(
                    "desktop-swap-plain",
                    Low,
                    "escritorio",
                    "La swap no está cifrada",
                    "El disco está cifrado pero la swap no: pedazos de memoria (contraseñas, claves) pueden quedar escritos en claro.",
                )
                .evidence(e.plain_swaps.join(", "))
                .fix("Usar swap cifrada (crypttab con clave aleatoria) o zram."),
            );
        }
    }
    if !d.autologin.is_empty() {
        let severity = if root_encrypted == Some(true) { Low } else { Medium };
        out.push(
            finding(
                "desktop-autologin",
                severity,
                "escritorio",
                "Inicio de sesión automático",
                "Al prender la máquina entra sola a la sesión: cualquiera con acceso físico usa la cuenta sin contraseña.",
            )
            .evidence(d.autologin.join(", "))
            .fix("Desactivar el inicio automático en el gestor de sesión."),
        );
    }
    if let Some(docker) = &d.docker {
        for e in &docker.exposed {
            let name = e.split(' ').next().unwrap_or("contenedor");
            out.push(
                finding(
                    format!("docker-port-{name}"),
                    Medium,
                    "escritorio",
                    format!("Contenedor {name} publicado en todas las interfaces"),
                    "Docker publica el puerto en 0.0.0.0 y además se salta las reglas de ufw: queda abierto a toda la red local.",
                )
                .evidence(e.clone())
                .fix("Publicarlo sólo en localhost (`-p 127.0.0.1:PUERTO:PUERTO`) o en la IP de Tailscale."),
            );
        }
        if !docker.risky.is_empty() {
            out.push(
                finding(
                    "docker-host-access",
                    High,
                    "escritorio",
                    "Contenedores con acceso total al host",
                    "Un contenedor privilegiado, con el socket de Docker o con la raíz montada puede tomar control de la máquina si lo comprometen.",
                )
                .evidence(docker.risky.join("\n"))
                .fix("Quitar `--privileged`, el montaje del socket o de / si no son imprescindibles."),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::scan::network::parse_ss;
    use ceci_protocol::{NetworkReport, NetworkSnapshot};

    fn data(listen: &str) -> ScanData {
        let snap = NetworkSnapshot { at: 0, listening: parse_ss(listen), connections: vec![] };
        ScanData { network: Some(NetworkReport { snapshots: vec![snap], ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn puertos_abiertos() {
        let d = data(
            "tcp LISTEN 0 1 127.0.0.1:11434 0.0.0.0:*\n\
             tcp LISTEN 0 1 0.0.0.0:11434 0.0.0.0:*\n\
             tcp LISTEN 0 1 0.0.0.0:22 0.0.0.0:*\n\
             tcp LISTEN 0 1 100.100.1.1:7878 0.0.0.0:* users:((\"ceci-worker\",pid=1,fd=9))\n\
             tcp LISTEN 0 1 [::]:8000 [::]:* users:((\"python3\",pid=2,fd=3))\n\
             udp UNCONN 0 0 0.0.0.0:41641 0.0.0.0:*\n\
             udp UNCONN 0 0 0.0.0.0:5353 0.0.0.0:*\n\
             tcp LISTEN 0 1 0.0.0.0:2375 0.0.0.0:*",
        );
        let f = evaluate(&d, &Facts::default());
        let get = |id: &str| f.iter().find(|x| x.id == id);
        assert_eq!(get("listen-tcp-11434").unwrap().severity, High);
        assert_eq!(get("listen-tcp-8000").unwrap().severity, Medium);
        assert_eq!(get("listen-tcp-2375").unwrap().severity, Critical);
        assert!(get("listen-tcp-22").is_none());
        assert!(get("listen-tcp-7878").is_none());
        assert!(get("listen-udp-41641").is_none());
        assert!(get("listen-udp-5353").is_none());
        // Ordenados de más grave a menos.
        assert_eq!(f[0].severity, Critical);
    }
}
