//! Archivos instalados por paquetes (`/var/lib/dpkg/info/*.list`), para saber
//! si algo vino de un paquete o lo puso alguien a mano.

use std::collections::HashSet;

/// Directorios que con /usr-merge son enlaces a `/usr/…`.
const MERGED: &[&str] = &["/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32"];

/// Ruta normalizada para /usr-merge: `/bin/su` y `/usr/bin/su` son la misma.
pub fn normalize(path: &str) -> String {
    for dir in MERGED {
        if let Some(rest) = path.strip_prefix(dir)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("/usr{dir}{rest}");
        }
    }
    path.to_string()
}

/// Todas las rutas que instaló algún paquete, normalizadas.
pub struct Owned(HashSet<String>);

impl Owned {
    pub fn load() -> Self {
        let mut set = HashSet::new();
        if let Ok(entries) = std::fs::read_dir("/var/lib/dpkg/info") {
            for e in entries.flatten() {
                let path = e.path();
                if path.extension().is_none_or(|x| x != "list") {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&path) {
                    set.extend(text.lines().filter(|l| l.starts_with('/')).map(normalize));
                }
            }
        }
        Self(set)
    }

    pub fn from_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        Self(paths.into_iter().map(normalize).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn contains(&self, path: &str) -> bool {
        self.0.contains(&normalize(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usr_merge() {
        assert_eq!(normalize("/bin/su"), "/usr/bin/su");
        assert_eq!(normalize("/sbin/unix_chkpwd"), "/usr/sbin/unix_chkpwd");
        assert_eq!(normalize("/lib64/ld-linux-x86-64.so.2"), "/usr/lib64/ld-linux-x86-64.so.2");
        assert_eq!(normalize("/binario"), "/binario");
        assert_eq!(normalize("/usr/bin/sudo"), "/usr/bin/sudo");
        let owned = Owned::from_paths(["/bin/su", "/usr/bin/sudo", "/usr/lib/dbus-1.0/dbus-daemon-launch-helper"]);
        assert!(owned.contains("/usr/bin/su"));
        assert!(owned.contains("/bin/sudo"));
        assert!(owned.contains("/usr/lib/dbus-1.0/dbus-daemon-launch-helper"));
        assert!(!owned.contains("/usr/local/bin/raro"));
    }
}
