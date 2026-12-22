//! SSH: configuración efectiva de sshd, en qué direcciones escucha, claves
//! autorizadas (sin guardarlas) y fail2ban.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ceci_protocol::{CheckStatus, NetScope, NetworkSnapshot, ScanSection};

use super::util::{check, home, list, octal, section, tilde, units_state};

/// Configuración efectiva de sshd (con los valores por defecto de Debian).
#[derive(Debug, Clone, PartialEq)]
pub struct SshConfig {
    pub ports: Vec<u16>,
    pub listen: Vec<String>,
    pub permit_root_login: String,
    pub password_auth: bool,
    pub kbd_interactive: bool,
    pub pubkey_auth: bool,
    pub permit_empty: bool,
    pub x11: bool,
    pub use_pam: bool,
    pub allow_users: Vec<String>,
    pub allow_groups: Vec<String>,
    pub max_auth_tries: u32,
}

impl SshConfig {
    /// Se puede entrar con contraseña (directa o por PAM/teclado interactivo).
    pub fn password_login(&self) -> bool {
        self.password_auth || (self.kbd_interactive && self.use_pam)
    }
}

/// Opciones que se acumulan en vez de quedarse con la primera.
const MULTI: &[&str] = &["port", "listenaddress", "allowusers", "allowgroups", "denyusers", "denygroups"];

/// Separa `Clave valor` o `Clave=valor`; la clave en minúsculas.
fn split_option(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let key = line[..end].to_ascii_lowercase();
    let value = line[end..].trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
    Some((key, value.trim_matches('"').to_string()))
}

/// Reemplaza las líneas `Include` por el contenido de los archivos.
/// `load(patrón)` devuelve el texto de cada archivo que coincide, en orden.
pub fn expand_includes(text: &str, load: &mut dyn FnMut(&str) -> Vec<String>, depth: u32) -> String {
    let mut out = String::new();
    for line in text.lines() {
        match split_option(line) {
            Some((key, value)) if key == "include" && depth < 8 => {
                for pattern in value.split_whitespace() {
                    for inner in load(pattern) {
                        out.push_str(&expand_includes(&inner, load, depth + 1));
                        out.push('\n');
                    }
                }
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// Opciones efectivas: gana la primera aparición, salvo las acumulables. Lo que
/// viene después del primer `Match` se ignora (son excepciones condicionales).
pub fn parse_options(text: &str) -> HashMap<String, Vec<String>> {
    let mut opts: HashMap<String, Vec<String>> = HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = split_option(line) else { continue };
        if key == "match" {
            break;
        }
        // Alias viejo.
        let key = if key == "challengeresponseauthentication" { "kbdinteractiveauthentication".into() } else { key };
        let entry = opts.entry(key.clone()).or_default();
        if MULTI.contains(&key.as_str()) {
            entry.extend(value.split_whitespace().map(String::from));
        } else if entry.is_empty() {
            entry.push(value);
        }
    }
    opts
}

pub fn effective(opts: &HashMap<String, Vec<String>>) -> SshConfig {
    let one = |k: &str, default: &str| {
        opts.get(k).and_then(|v| v.first()).cloned().unwrap_or_else(|| default.into()).to_ascii_lowercase()
    };
    let yes = |k: &str, default: bool| {
        let v = one(k, if default { "yes" } else { "no" });
        v == "yes"
    };
    let many = |k: &str| opts.get(k).cloned().unwrap_or_default();
    let mut ports: Vec<u16> = many("port").iter().filter_map(|p| p.parse().ok()).collect();
    if ports.is_empty() {
        ports.push(22);
    }
    SshConfig {
        ports,
        listen: many("listenaddress"),
        permit_root_login: one("permitrootlogin", "prohibit-password"),
        password_auth: yes("passwordauthentication", true),
        kbd_interactive: yes("kbdinteractiveauthentication", true),
        pubkey_auth: yes("pubkeyauthentication", true),
        permit_empty: yes("permitemptypasswords", false),
        x11: yes("x11forwarding", false),
        use_pam: yes("usepam", false),
        allow_users: many("allowusers"),
        allow_groups: many("allowgroups"),
        max_auth_tries: one("maxauthtries", "6").parse().unwrap_or(6),
    }
}

/// Archivos que coinciden con un patrón de `Include` (relativo a /etc/ssh).
fn glob_files(pattern: &str) -> Vec<PathBuf> {
    let path = if pattern.starts_with('/') { PathBuf::from(pattern) } else { Path::new("/etc/ssh").join(pattern) };
    if !pattern.contains(['*', '?', '[']) {
        return vec![path];
    }
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { return vec![] };
    let Ok(matcher) = globset::Glob::new(name).map(|g| g.compile_matcher()) else { return vec![] };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| matcher.is_match(n))).collect())
        .unwrap_or_default();
    files.sort();
    files
}

/// Tipo y comentario de cada clave de `authorized_keys` (nunca la clave).
pub fn describe_keys(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let words: Vec<&str> = l.split_whitespace().collect();
            let at = words
                .iter()
                .position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-"))
                .unwrap_or(0);
            let kind = words.get(at).copied().unwrap_or("?");
            let comment = words.get(at + 2..).map(|c| c.join(" ")).unwrap_or_default();
            let opts = if at > 0 { " con opciones" } else { "" };
            if comment.is_empty() { format!("{kind}{opts}") } else { format!("{kind} {comment}{opts}") }
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct SshFacts {
    pub active: bool,
    pub config: SshConfig,
    /// Direcciones donde escucha y su alcance.
    pub listening: Vec<(String, NetScope)>,
    pub fail2ban: bool,
}

impl SshFacts {
    /// Escucha más allá de esta máquina y de Tailscale.
    pub fn exposed(&self) -> bool {
        self.listening.iter().any(|(_, s)| matches!(s, NetScope::All | NetScope::Lan | NetScope::Public))
    }
}

pub async fn collect(first: Option<&NetworkSnapshot>) -> (ScanSection, SshFacts, Option<String>) {
    let mut checks = Vec::new();
    let mut unreadable = Vec::new();
    let main = std::fs::read_to_string("/etc/ssh/sshd_config");
    let note;
    let config = match &main {
        Ok(text) => {
            let mut load = |pattern: &str| {
                glob_files(pattern)
                    .into_iter()
                    .filter_map(|p| match std::fs::read_to_string(&p) {
                        Ok(t) => Some(t),
                        Err(_) => {
                            unreadable.push(p.display().to_string());
                            None
                        }
                    })
                    .collect()
            };
            let text = expand_includes(text, &mut load, 0);
            note = (!unreadable.is_empty())
                .then(|| format!("sin root no se pudieron leer {} archivos de configuración", unreadable.len()));
            effective(&parse_options(&text))
        }
        Err(_) => {
            note = Some("no se pudo leer /etc/ssh/sshd_config".into());
            effective(&HashMap::new())
        }
    };

    let states = units_state(&["ssh", "sshd", "ssh.socket", "fail2ban"], false).await;
    let is = |u: &str| states.get(u).is_some_and(|s| s == "active");
    let active = is("ssh") || is("sshd") || is("ssh.socket");
    let fail2ban = is("fail2ban");
    checks.push(check(
        "Servidor SSH (sshd)",
        if active {
            "activo"
        } else if main.is_ok() {
            "instalado, inactivo"
        } else {
            "no instalado"
        },
        CheckStatus::Info,
    ));

    let listening: Vec<(String, NetScope)> = first
        .map(|snap| {
            snap.listening
                .iter()
                .filter(|s| s.proto == "tcp" && config.ports.contains(&s.local_port))
                .map(|s| (super::network::host_port(&s.local_addr, s.local_port), s.scope))
                .collect()
        })
        .unwrap_or_default();
    let facts = SshFacts { active, config: config.clone(), listening, fail2ban };

    if active || main.is_ok() {
        let ports: Vec<String> = config.ports.iter().map(u16::to_string).collect();
        checks.push(check("Puertos configurados", ports.join(", "), CheckStatus::Info));
        if !config.listen.is_empty() {
            checks.push(check("ListenAddress", config.listen.join(", "), CheckStatus::Info));
        }
        if active {
            let addrs: Vec<String> =
                facts.listening.iter().map(|(a, s)| format!("{a} ({})", scope_label(*s))).collect();
            checks.push(check(
                "Escucha en",
                if addrs.is_empty() { "no se vio en la foto de red".into() } else { list(&addrs, 8) },
                if facts.exposed() { CheckStatus::Warn } else { CheckStatus::Ok },
            ));
        }
        let root = &config.permit_root_login;
        checks.push(check(
            "PermitRootLogin",
            root.clone(),
            match root.as_str() {
                "yes" => CheckStatus::Bad,
                "no" => CheckStatus::Ok,
                _ => CheckStatus::Info,
            },
        ));
        checks.push(check(
            "Entrar con contraseña",
            format!(
                "{} (PasswordAuthentication {}, KbdInteractiveAuthentication {}, UsePAM {})",
                if config.password_login() { "sí" } else { "no" },
                yes_no(config.password_auth),
                yes_no(config.kbd_interactive),
                yes_no(config.use_pam),
            ),
            match (config.password_login(), facts.exposed()) {
                (false, _) => CheckStatus::Ok,
                (true, true) if active => CheckStatus::Bad,
                (true, _) => CheckStatus::Warn,
            },
        ));
        checks.push(check(
            "PermitEmptyPasswords",
            yes_no(config.permit_empty),
            if config.permit_empty { CheckStatus::Bad } else { CheckStatus::Ok },
        ));
        checks.push(check("PubkeyAuthentication", yes_no(config.pubkey_auth), CheckStatus::Info));
        checks.push(check(
            "X11Forwarding",
            yes_no(config.x11),
            if config.x11 { CheckStatus::Warn } else { CheckStatus::Ok },
        ));
        checks.push(check(
            "MaxAuthTries",
            config.max_auth_tries.to_string(),
            if config.max_auth_tries > 6 { CheckStatus::Warn } else { CheckStatus::Ok },
        ));
        let mut allow = config.allow_users.iter().map(|u| format!("usuario {u}")).collect::<Vec<_>>();
        allow.extend(config.allow_groups.iter().map(|g| format!("grupo {g}")));
        checks.push(check(
            "AllowUsers / AllowGroups",
            if allow.is_empty() { "sin restricción (cualquier cuenta con shell)".into() } else { list(&allow, 10) },
            CheckStatus::Info,
        ));
        if !unreadable.is_empty() {
            checks.push(check("Sin leer (requiere root)", list(&unreadable, 5), CheckStatus::Info));
        }
    }

    // Claves autorizadas y permisos de ~/.ssh.
    let ssh_dir = home().join(".ssh");
    match super::util::mode(&ssh_dir) {
        None => checks.push(check("~/.ssh", "no existe", CheckStatus::Info)),
        Some(m) => {
            checks.push(check(
                "Permisos de ~/.ssh",
                octal(m),
                if m & 0o022 != 0 {
                    CheckStatus::Bad
                } else if m & 0o077 != 0 {
                    CheckStatus::Warn
                } else {
                    CheckStatus::Ok
                },
            ));
            for name in ["authorized_keys", "authorized_keys2"] {
                let path = ssh_dir.join(name);
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let keys = describe_keys(&text);
                checks.push(check(
                    format!("{} ({} claves)", tilde(&path), keys.len()),
                    list(&keys, 10),
                    if keys.is_empty() { CheckStatus::Ok } else { CheckStatus::Info },
                ));
            }
        }
    }

    checks.push(check(
        "fail2ban",
        if fail2ban { "activo (el detalle requiere root)" } else { "inactivo o no instalado" },
        if fail2ban { CheckStatus::Ok } else { CheckStatus::Info },
    ));

    (section("ssh", "SSH", checks), facts, note)
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

pub fn scope_label(s: NetScope) -> &'static str {
    match s {
        NetScope::Loopback => "sólo esta máquina",
        NetScope::Tailscale => "sólo Tailscale",
        NetScope::Lan => "red local",
        NetScope::All => "todas las interfaces",
        NetScope::Public => "IP pública",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valores_por_defecto_de_debian() {
        let c = effective(&parse_options(""));
        assert_eq!(c.ports, [22]);
        assert_eq!(c.permit_root_login, "prohibit-password");
        assert!(c.password_auth);
        assert!(!c.permit_empty);
        assert_eq!(c.max_auth_tries, 6);
        assert!(c.password_login());
    }

    #[test]
    fn gana_la_primera_y_match_se_ignora() {
        let text = "\
# comentario
PasswordAuthentication no
PasswordAuthentication yes
Port 22
Port=2222
KbdInteractiveAuthentication no
UsePAM yes
AllowUsers ana bob
PermitRootLogin \"yes\"
Match User invitado
    PasswordAuthentication yes
    PermitEmptyPasswords yes
";
        let c = effective(&parse_options(text));
        assert!(!c.password_auth);
        assert!(!c.password_login());
        assert_eq!(c.ports, [22, 2222]);
        assert_eq!(c.allow_users, ["ana", "bob"]);
        assert_eq!(c.permit_root_login, "yes");
        assert!(!c.permit_empty);
    }

    #[test]
    fn includes_antes_que_el_archivo_principal() {
        let main =
            "Include /etc/ssh/sshd_config.d/*.conf\nKbdInteractiveAuthentication no\nX11Forwarding yes\nUsePAM yes\n";
        let mut load = |p: &str| {
            assert_eq!(p, "/etc/ssh/sshd_config.d/*.conf");
            vec!["PasswordAuthentication no\nX11Forwarding no\n".to_string()]
        };
        let text = expand_includes(main, &mut load, 0);
        let c = effective(&parse_options(&text));
        assert!(!c.password_auth);
        assert!(!c.x11);
        assert!(!c.password_login());
        // PAM con teclado interactivo también es contraseña.
        let c = effective(&parse_options("PasswordAuthentication no\nKbdInteractiveAuthentication yes\nUsePAM yes"));
        assert!(c.password_login());
        let c = effective(&parse_options("ChallengeResponseAuthentication no\nPasswordAuthentication no\nUsePAM yes"));
        assert!(!c.password_login());
    }

    #[test]
    fn claves_sin_material() {
        let keys = describe_keys(
            "ssh-ed25519 AAAAC3Nza... ana@laptop\n# vieja\n\nfrom=\"10.0.0.1\" ssh-rsa AAAAB3... backup key\necdsa-sha2-nistp256 AAAAE2...\n",
        );
        assert_eq!(keys, ["ssh-ed25519 ana@laptop", "ssh-rsa backup key con opciones", "ecdsa-sha2-nistp256"]);
        assert!(keys.iter().all(|k| !k.contains("AAAA")));
    }
}
