//! Red: fotos con `ss`, interfaces, firewall, Tailscale y comparación entre fotos.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use anyhow::Result;
use ceci_protocol::{CheckStatus, NetInterface, NetScope, NetSocket, NetworkSnapshot, ScanSection};
use serde_json::Value;

use super::util::{check, list, read, run, section, stdout, units_state};
use crate::security::now_ms;

/// Tope de conexiones por foto (para no guardar miles).
const MAX_CONNECTIONS: usize = 400;
const MAX_PEERS: usize = 100;

// ---------------------------------------------------------------- ss

/// Separa `host:puerto` de `ss` (`[fe80::1]%wlan0:546`, `0.0.0.0:*`, `*:22`…).
/// Devuelve el host sin corchetes ni `%interfaz` y el puerto (`None` si es `*`).
pub fn split_addr(s: &str) -> Option<(String, Option<u16>)> {
    let colon = s.rfind(':')?;
    let (host, port) = (&s[..colon], &s[colon + 1..]);
    let port = if port == "*" { None } else { Some(port.parse().ok()?) };
    let host = host.split('%').next().unwrap_or(host);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port))
}

/// Alcance de una dirección.
pub fn scope_of(host: &str) -> NetScope {
    if matches!(host, "*" | "0.0.0.0" | "::") {
        return NetScope::All;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => scope_v4(ip),
        Ok(IpAddr::V6(ip)) => match ip.to_ipv4_mapped() {
            Some(v4) => scope_v4(v4),
            None => scope_v6(ip),
        },
        Err(_) => NetScope::Public,
    }
}

fn scope_v4(ip: Ipv4Addr) -> NetScope {
    let o = ip.octets();
    if ip.is_unspecified() {
        NetScope::All
    } else if ip.is_loopback() {
        NetScope::Loopback
    } else if o[0] == 100 && (64..128).contains(&o[1]) {
        NetScope::Tailscale
    } else if ip.is_private() || ip.is_link_local() {
        NetScope::Lan
    } else {
        NetScope::Public
    }
}

fn scope_v6(ip: Ipv6Addr) -> NetScope {
    let s = ip.segments();
    if ip.is_unspecified() {
        NetScope::All
    } else if ip.is_loopback() {
        NetScope::Loopback
    } else if s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0 {
        NetScope::Tailscale
    } else if (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xfe00) == 0xfc00 {
        NetScope::Lan
    } else {
        NetScope::Public
    }
}

/// Primer proceso de `users:(("nombre",pid=123,fd=4),…)`.
pub fn parse_users(s: &str) -> Option<(String, u32)> {
    let rest = s.strip_prefix("users:((\"")?;
    let end = rest.find('"')?;
    let name = rest[..end].to_string();
    let pid = rest[end..].split("pid=").nth(1).and_then(|p| p.split([',', ')']).next()).and_then(|p| p.parse().ok())?;
    Some((name, pid))
}

/// Una línea de `ss -H -tunp` / `ss -H -tulpn`.
pub fn parse_ss_line(line: &str) -> Option<NetSocket> {
    let f: Vec<&str> = line.split_whitespace().collect();
    if f.len() < 6 {
        return None;
    }
    let proto = f[0].to_string();
    if proto != "tcp" && proto != "udp" {
        return None;
    }
    let (local_addr, local_port) = split_addr(f[4])?;
    let peer = split_addr(f[5]).filter(|(h, p)| p.is_some() && !matches!(h.as_str(), "*" | "0.0.0.0" | "::"));
    let (process, pid) = match f[6..].iter().find_map(|s| parse_users(s)) {
        Some((name, pid)) => (Some(name), Some(pid)),
        None => (None, None),
    };
    Some(NetSocket {
        scope: scope_of(&local_addr),
        proto,
        local_addr,
        local_port: local_port.unwrap_or(0),
        peer_addr: peer.as_ref().map(|(h, _)| h.clone()),
        peer_port: peer.and_then(|(_, p)| p),
        state: f[1].to_string(),
        process,
        pid,
    })
}

/// Parsea la salida de `ss` sacando duplicados (SO_REUSEPORT repite líneas).
pub fn parse_ss(text: &str) -> Vec<NetSocket> {
    let mut seen = HashSet::new();
    text.lines()
        .filter_map(parse_ss_line)
        .filter(|s| {
            seen.insert((s.proto.clone(), s.local_addr.clone(), s.local_port, s.peer_addr.clone(), s.peer_port, s.pid))
        })
        .collect()
}

/// `ip:puerto` (con corchetes si es IPv6).
pub fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }
}

/// Una foto de la red. La nota dice cuántos puertos no muestran dueño.
pub async fn snapshot() -> Result<(NetworkSnapshot, Option<String>)> {
    let listening = parse_ss(&stdout("ss", &["-H", "-tulpn"], 15).await?);
    let mut connections = parse_ss(&stdout("ss", &["-H", "-tunp"], 15).await?);
    connections.retain(|c| c.peer_addr.is_some());
    connections.truncate(MAX_CONNECTIONS);
    let hidden = listening.iter().filter(|s| s.process.is_none()).count();
    let note = (hidden > 0).then(|| format!("sin root no se ve el dueño de {hidden} puertos"));
    Ok((NetworkSnapshot { at: now_ms(), listening, connections }, note))
}

/// Puerto en escucha, para comparar fotos.
fn listen_key(s: &NetSocket) -> (String, String, u16) {
    (s.proto.clone(), s.local_addr.clone(), s.local_port)
}

fn who(s: &NetSocket) -> String {
    s.process.as_ref().map(|p| format!(" ({p})")).unwrap_or_default()
}

/// Cambios entre fotos: puertos nuevos o cerrados, conexiones que siguieron
/// abiertas en todas las fotos y procesos con muchas conexiones.
pub fn changes(snaps: &[NetworkSnapshot]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, pair) in snaps.windows(2).enumerate() {
        let before: BTreeMap<_, _> = pair[0].listening.iter().map(|s| (listen_key(s), s)).collect();
        let after: BTreeMap<_, _> = pair[1].listening.iter().map(|s| (listen_key(s), s)).collect();
        for (k, s) in &after {
            if !before.contains_key(k) {
                out.push(format!(
                    "nuevo puerto {}/{} en {}{} (foto {})",
                    s.local_port,
                    s.proto,
                    s.local_addr,
                    who(s),
                    i + 2
                ));
            }
        }
        for (k, s) in &before {
            if !after.contains_key(k) {
                out.push(format!(
                    "dejó de escuchar {}/{} en {}{} (foto {})",
                    s.local_port,
                    s.proto,
                    s.local_addr,
                    who(s),
                    i + 2
                ));
            }
        }
    }

    // Conexiones que estuvieron en todas las fotos.
    if snaps.len() > 1 {
        let key = |c: &NetSocket| (c.proto.clone(), c.local_port, c.peer_addr.clone(), c.peer_port);
        let mut common: BTreeSet<_> = snaps[0]
            .connections
            .iter()
            .filter(|c| c.peer_addr.as_deref().is_some_and(|p| scope_of(p) != NetScope::Loopback))
            .map(key)
            .collect();
        for snap in &snaps[1..] {
            let these: HashSet<_> = snap.connections.iter().map(key).collect();
            common.retain(|k| these.contains(k));
        }
        let last = snaps.last().map(|s| &s.connections[..]).unwrap_or_default();
        let lasting: Vec<String> = last
            .iter()
            .filter(|c| common.contains(&key(c)))
            .map(|c| {
                format!(
                    "{}{} → {}",
                    c.proto,
                    who(c),
                    host_port(c.peer_addr.as_deref().unwrap_or(""), c.peer_port.unwrap_or(0))
                )
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        for l in lasting.iter().take(30) {
            out.push(format!("conexión abierta en las {} fotos: {l}", snaps.len()));
        }
        if lasting.len() > 30 {
            out.push(format!("… y {} conexiones sostenidas más", lasting.len() - 30));
        }
    }

    // Procesos con muchas conexiones a otras máquinas.
    let mut busiest: BTreeMap<String, usize> = BTreeMap::new();
    for snap in snaps {
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for c in &snap.connections {
            if c.peer_addr.as_deref().is_some_and(|p| scope_of(p) != NetScope::Loopback)
                && let Some(p) = &c.process
            {
                *count.entry(p.clone()).or_default() += 1;
            }
        }
        for (p, n) in count {
            let e = busiest.entry(p).or_default();
            *e = (*e).max(n);
        }
    }
    for (p, n) in busiest.into_iter().filter(|(_, n)| *n >= 25) {
        out.push(format!("{p} llegó a tener {n} conexiones a otras máquinas"));
    }
    out
}

/// Destinos remotos únicos (sin loopback): `ip:puerto proceso`.
pub fn remote_peers(snaps: &[NetworkSnapshot]) -> Vec<String> {
    let mut peers = BTreeSet::new();
    for c in snaps.iter().flat_map(|s| &s.connections) {
        let (Some(addr), Some(port)) = (&c.peer_addr, c.peer_port) else { continue };
        if scope_of(addr) == NetScope::Loopback {
            continue;
        }
        let proc = c.process.as_deref().unwrap_or("?");
        peers.insert(format!("{} {proc}", host_port(addr, port)));
    }
    peers.into_iter().take(MAX_PEERS).collect()
}

// ---------------------------------------------------------------- interfaces

pub fn parse_ip_addr(json: &str) -> Vec<NetInterface> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    items
        .iter()
        .filter_map(|i| {
            let name = i.get("ifname")?.as_str()?.to_string();
            let state = i.get("operstate").and_then(Value::as_str).unwrap_or("?").to_string();
            let addresses = i
                .get("addr_info")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some(format!("{}/{}", x.get("local")?.as_str()?, x.get("prefixlen")?.as_u64()?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(NetInterface { name, state, addresses })
        })
        .collect()
}

pub async fn interfaces() -> Vec<NetInterface> {
    match stdout("ip", &["-j", "addr"], 10).await {
        Ok(out) => parse_ip_addr(&out),
        Err(e) => {
            tracing::debug!("ip addr: {e:#}");
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------- firewall

#[derive(Debug, Default, Clone)]
pub struct Firewall {
    pub active: bool,
    pub text: String,
}

pub async fn firewall() -> Firewall {
    let states = units_state(&["nftables", "ufw", "firewalld"], false).await;
    let is = |u: &str| states.get(u).is_some_and(|s| s == "active");
    // ufw.service queda "active" aunque ufw esté deshabilitado: manda ufw.conf.
    let ufw_enabled = read("/etc/ufw/ufw.conf")
        .is_some_and(|c| c.lines().any(|l| l.trim().replace('"', "").eq_ignore_ascii_case("ENABLED=yes")));
    let mut active = Vec::new();
    if is("nftables") {
        active.push("nftables");
    }
    if is("ufw") && ufw_enabled {
        active.push("ufw");
    }
    if is("firewalld") {
        active.push("firewalld");
    }
    if !active.is_empty() {
        return Firewall {
            active: true,
            text: format!("{} activo; las reglas no se pueden leer sin root", active.join(" y ")),
        };
    }
    let installed: Vec<&str> = ["nft", "iptables", "ufw", "firewall-cmd"]
        .into_iter()
        .filter(|p| super::util::find_program(p).is_some())
        .collect();
    let mut text = "No hay firewall activo (nftables/ufw/firewalld inactivos)".to_string();
    if is("ufw") && !ufw_enabled {
        text.push_str("; ufw está instalado pero deshabilitado (ENABLED=no)");
    } else if !installed.is_empty() {
        text.push_str(&format!("; hay herramientas instaladas: {}", installed.join(", ")));
    }
    Firewall { active: false, text }
}

// ---------------------------------------------------------------- tailscale

#[derive(Debug, Default, Clone)]
pub struct Tailscale {
    pub running: bool,
    pub ssh: bool,
    pub funnel: bool,
    pub serve: bool,
}

/// Tailscale: estado general, sin guardar nombres ni IPs de los pares.
async fn tailscale(checks: &mut Vec<ceci_protocol::ScanCheck>) -> Option<Tailscale> {
    let status = stdout("tailscale", &["status", "--json"], 10).await.ok()?;
    let status: Value = serde_json::from_str(&status).ok()?;
    let state = status.get("BackendState").and_then(Value::as_str).unwrap_or("?").to_string();
    let peers = status.get("Peer").and_then(Value::as_object).map_or(0, |p| p.len());
    let exit = status.get("ExitNodeStatus").is_some_and(|v| !v.is_null());
    let mut ts = Tailscale { running: state == "Running", ..Default::default() };
    checks.push(check(
        "Tailscale",
        format!("{state}, {peers} pares{}", if exit { ", sale a internet por un exit node" } else { "" }),
        if ts.running { CheckStatus::Ok } else { CheckStatus::Info },
    ));

    if let Some(prefs) =
        stdout("tailscale", &["debug", "prefs"], 10).await.ok().and_then(|p| serde_json::from_str::<Value>(&p).ok())
    {
        let flag = |k: &str| prefs.get(k).and_then(Value::as_bool).unwrap_or(false);
        ts.ssh = flag("RunSSH");
        let routes = prefs.get("AdvertiseRoutes").and_then(Value::as_array).map_or(0, |r| r.len());
        let mut extra = vec![format!("Tailscale SSH {}", if ts.ssh { "activado" } else { "desactivado" })];
        if flag("ShieldsUp") {
            extra.push("shields up (no acepta conexiones entrantes)".into());
        }
        if routes > 0 {
            extra.push(format!("anuncia {routes} rutas (subnet router)"));
        }
        if flag("RunWebClient") {
            extra.push("cliente web activo (puerto 5252)".into());
        }
        checks.push(check("Tailscale: opciones", extra.join(", "), CheckStatus::Info));
    }

    if let Ok(serve) = stdout("tailscale", &["serve", "status", "--json"], 10).await
        && let Ok(serve) = serde_json::from_str::<Value>(&serve)
    {
        ts.serve = serve.as_object().is_some_and(|o| !o.is_empty());
        ts.funnel = serve
            .get("AllowFunnel")
            .and_then(Value::as_object)
            .is_some_and(|f| f.values().any(|v| v.as_bool() == Some(true)));
        let (value, status) = match (ts.funnel, ts.serve) {
            (true, _) => ("Funnel activo: algo queda publicado en internet", CheckStatus::Bad),
            (false, true) => ("Serve activo: publica algo dentro de la tailnet", CheckStatus::Warn),
            _ => ("nada publicado", CheckStatus::Ok),
        };
        checks.push(check("Tailscale Serve/Funnel", value, status));
    }
    Some(ts)
}

// ---------------------------------------------------------------- sección Red

#[derive(Debug, Default, Clone)]
pub struct NetFacts {
    pub firewall: Firewall,
    pub tailscale: Option<Tailscale>,
}

/// Sección "Red" con datos fijos (se arma con la primera foto).
pub async fn section_red(firewall: Firewall) -> (ScanSection, NetFacts) {
    let mut checks = Vec::new();
    checks.push(check(
        "Firewall",
        firewall.text.clone(),
        if firewall.active { CheckStatus::Ok } else { CheckStatus::Warn },
    ));

    let ip_forward = read("/proc/sys/net/ipv4/ip_forward").is_some_and(|v| v.trim() == "1");
    checks.push(check(
        "Reenvío IPv4 (ip_forward)",
        if ip_forward { "activado (Docker lo necesita)" } else { "desactivado" },
        CheckStatus::Info,
    ));

    if let Ok(out) = stdout("ip", &["-j", "route", "show", "default"], 10).await
        && let Ok(Value::Array(routes)) = serde_json::from_str::<Value>(&out)
    {
        let routes: Vec<String> = routes
            .iter()
            .map(|r| {
                let via = r.get("gateway").and_then(Value::as_str).unwrap_or("directa");
                let dev = r.get("dev").and_then(Value::as_str).unwrap_or("?");
                format!("{via} por {dev}")
            })
            .collect();
        checks.push(check("Ruta por defecto", list(&routes, 4), CheckStatus::Info));
    }

    let dns: Vec<String> = read("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver").map(|s| s.trim().to_string()))
        .collect();
    checks.push(check("Servidores DNS (/etc/resolv.conf)", list(&dns, 6), CheckStatus::Info));

    let tailscale = tailscale(&mut checks).await;
    if tailscale.is_none() {
        checks.push(check("Tailscale", "no se pudo consultar", CheckStatus::Info));
    }

    if let Ok(out) = run("docker", &["network", "ls", "--format", "{{.Name}} ({{.Driver}})"], 10).await
        && out.success
    {
        let nets: Vec<String> = out
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !matches!(*l, "bridge (bridge)" | "host (host)" | "none (null)"))
            .map(String::from)
            .collect();
        checks.push(check(
            "Redes de Docker propias",
            if nets.is_empty() { "ninguna (sólo las de fábrica)".into() } else { list(&nets, 10) },
            CheckStatus::Info,
        ));
    }

    (section("red", "Red", checks), NetFacts { firewall, tailscale })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direcciones_de_ss() {
        assert_eq!(split_addr("0.0.0.0:22"), Some(("0.0.0.0".into(), Some(22))));
        assert_eq!(split_addr("[::]:*"), Some(("::".into(), None)));
        assert_eq!(split_addr("*:5353"), Some(("*".into(), Some(5353))));
        assert_eq!(
            split_addr("[fe80::1234:5678:9abc:def0]%wlp2s0:546"),
            Some(("fe80::1234:5678:9abc:def0".into(), Some(546)))
        );
        assert_eq!(split_addr("100.101.102.103%tailscale0:54350"), Some(("100.101.102.103".into(), Some(54350))));
        assert_eq!(split_addr("[::ffff:127.0.0.1]:631"), Some(("::ffff:127.0.0.1".into(), Some(631))));
        assert_eq!(split_addr("basura"), None);
    }

    #[test]
    fn alcances() {
        assert_eq!(scope_of("127.0.0.53"), NetScope::Loopback);
        assert_eq!(scope_of("::1"), NetScope::Loopback);
        assert_eq!(scope_of("::ffff:127.0.0.1"), NetScope::Loopback);
        assert_eq!(scope_of("100.101.102.103"), NetScope::Tailscale);
        assert_eq!(scope_of("100.63.0.1"), NetScope::Public);
        assert_eq!(scope_of("fd7a:115c:a1e0::1234:5678"), NetScope::Tailscale);
        assert_eq!(scope_of("192.168.1.10"), NetScope::Lan);
        assert_eq!(scope_of("172.17.0.1"), NetScope::Lan);
        assert_eq!(scope_of("fe80::1"), NetScope::Lan);
        assert_eq!(scope_of("fd00::1"), NetScope::Lan);
        assert_eq!(scope_of("0.0.0.0"), NetScope::All);
        assert_eq!(scope_of("::"), NetScope::All);
        assert_eq!(scope_of("*"), NetScope::All);
        assert_eq!(scope_of("8.8.8.8"), NetScope::Public);
        assert_eq!(scope_of("2001:4860::8888"), NetScope::Public);
    }

    #[test]
    fn lineas_de_ss() {
        let s = parse_ss_line(
            "tcp LISTEN 0      128          100.101.102.103:7878  0.0.0.0:* users:((\"ceci-worker\",pid=27746,fd=9))",
        )
        .unwrap();
        assert_eq!(s.proto, "tcp");
        assert_eq!(s.state, "LISTEN");
        assert_eq!(s.local_port, 7878);
        assert_eq!(s.scope, NetScope::Tailscale);
        assert_eq!(s.process.as_deref(), Some("ceci-worker"));
        assert_eq!(s.pid, Some(27746));
        assert_eq!(s.peer_addr, None);

        let s = parse_ss_line("udp UNCONN 0 0 [fe80::1234:5678:9abc:def0]%wlp2s0:546 [::]:*").unwrap();
        assert_eq!(s.local_addr, "fe80::1234:5678:9abc:def0");
        assert_eq!(s.scope, NetScope::Lan);
        assert_eq!(s.process, None);

        let s = parse_ss_line(
            "tcp ESTAB 0 0 192.168.1.20:42482 203.0.113.7:443 users:((\"brave\",pid=10,fd=3),(\"brave\",pid=11,fd=3))",
        )
        .unwrap();
        assert_eq!(s.peer_addr.as_deref(), Some("203.0.113.7"));
        assert_eq!(s.peer_port, Some(443));
        assert_eq!(s.pid, Some(10));

        let s = parse_ss_line("tcp ESTAB 0 0 [::1]:5432 [::1]:40000").unwrap();
        assert_eq!(s.scope, NetScope::Loopback);
        assert!(parse_ss_line("").is_none());
        assert!(parse_ss_line("Netid State Recv-Q Send-Q Local Peer").is_none());
    }

    #[test]
    fn duplicados_y_cambios() {
        let a = "udp UNCONN 0 0 0.0.0.0:41641 0.0.0.0:*\nudp UNCONN 0 0 0.0.0.0:41641 0.0.0.0:*\n";
        assert_eq!(parse_ss(a).len(), 1);
        let snap = |listen: &str, conns: &str| NetworkSnapshot {
            at: 0,
            listening: parse_ss(listen),
            connections: parse_ss(conns),
        };
        let conn = "tcp ESTAB 0 0 192.168.1.2:40000 1.2.3.4:443 users:((\"curl\",pid=5,fd=3))";
        let snaps = [
            snap("tcp LISTEN 0 1 0.0.0.0:22 0.0.0.0:*", conn),
            snap("tcp LISTEN 0 1 0.0.0.0:22 0.0.0.0:*\ntcp LISTEN 0 1 0.0.0.0:8080 0.0.0.0:*", conn),
            snap("tcp LISTEN 0 1 0.0.0.0:8080 0.0.0.0:*", conn),
        ];
        let c = changes(&snaps);
        assert!(c.iter().any(|l| l.starts_with("nuevo puerto 8080/tcp") && l.contains("foto 2")));
        assert!(c.iter().any(|l| l.starts_with("dejó de escuchar 22/tcp") && l.contains("foto 3")));
        assert!(c.iter().any(|l| l.contains("1.2.3.4:443") && l.contains("curl")));
        assert_eq!(remote_peers(&snaps), ["1.2.3.4:443 curl"]);
    }

    #[test]
    fn interfaces_de_ip_json() {
        let json = r#"[{"ifname":"lo","operstate":"UNKNOWN","addr_info":[{"family":"inet","local":"127.0.0.1","prefixlen":8}]},{"ifname":"enp4s0","operstate":"DOWN","addr_info":[]}]"#;
        let i = parse_ip_addr(json);
        assert_eq!(i.len(), 2);
        assert_eq!(i[0].addresses, ["127.0.0.1/8"]);
        assert_eq!(i[1].state, "DOWN");
    }
}
