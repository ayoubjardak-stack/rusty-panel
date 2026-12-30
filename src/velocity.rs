//! Velocity: joins Java servers behind one address.
//!
//! When servers are picked for a Velocity proxy, Rusty Panel writes them in velocity.toml and sets
//! up "modern forwarding": the proxy checks Minecraft accounts and signs each player with a secret,
//! and the servers behind it only take players that carry it. So players can't skip the proxy.

use crate::store::{Edition, ServerConfig};
use crate::AppState;
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, Item, Table};

/// Server types that understand Velocity's forwarding without an extra mod.
pub fn can_be_behind(flavor: &str) -> bool {
    matches!(flavor, "paper" | "purpur" | "leaf" | "folia")
}

/// The Velocity proxy that has this server behind it: (name, folder).
pub fn proxy_of(st: &AppState, id: &str) -> Option<(String, PathBuf)> {
    st.store
        .read(|d| d.servers.iter().find(|p| p.flavor == "velocity" && p.proxy_servers.iter().any(|x| x == id)).map(|p| (p.name.clone(), p.id.clone())))
        .map(|(n, id)| (n, st.server_dir(&id)))
}

/// May this server go behind this proxy? The error says why not.
pub fn check_backend(proxy: &ServerConfig, s: &ServerConfig, all: &[ServerConfig]) -> Result<(), String> {
    if s.edition != Edition::Java || !can_be_behind(&s.flavor) {
        return Err(format!("{} can't go behind Velocity. Pick Paper, Purpur, Leaf or Folia servers.", s.name));
    }
    match all.iter().find(|p| p.id != proxy.id && p.flavor == "velocity" && p.proxy_servers.contains(&s.id)) {
        Some(p) => Err(format!("{} is already behind {}", s.name, p.name)),
        None => Ok(()),
    }
}

const SECRET_FILE: &str = "forwarding.secret";

/// The proxy's forwarding secret. Made the first time it's needed.
pub fn secret(proxy_dir: &Path) -> std::io::Result<String> {
    let p = proxy_dir.join(SECRET_FILE);
    let old = std::fs::read_to_string(&p).unwrap_or_default().trim().to_string();
    if !old.is_empty() {
        return Ok(old);
    }
    use rand::Rng;
    let new: String = rand::rngs::OsRng.sample_iter(&rand::distributions::Alphanumeric).take(32).map(char::from).collect();
    std::fs::create_dir_all(proxy_dir)?;
    std::fs::write(&p, &new)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(new)
}

/// Velocity's own default settings, without the example servers. Newer versions of Velocity add
/// their new settings to it by themselves.
const FIRST_CONFIG: &str = r#"# Config version. Do not change this
config-version = "2.7"

# What port should the proxy be bound to? Rusty Panel sets the port.
bind = "0.0.0.0:25565"

# The message in the server list, in MiniMessage format.
motd = "<#e8743b>A Velocity network"
show-max-players = 500

# Should players be checked with Mojang? Keep this on.
online-mode = true
force-key-authentication = true
prevent-client-proxy-connections = false

# How players are passed on to your servers. "modern" is the safe one.
player-info-forwarding-mode = "none"
forwarding-secret-file = "forwarding.secret"

announce-forge = false
kick-existing-players = false
ping-passthrough = "DISABLED"
enable-player-address-logging = true

[servers]
# Rusty Panel writes the servers you pick in Config here.
try = []

[forced-hosts]

[advanced]
compression-threshold = 256
compression-level = -1
login-ratelimit = 3000
connection-timeout = 5000
read-timeout = 30000
haproxy-protocol = false
tcp-fast-open = false
bungee-plugin-message-channel = true
show-ping-requests = false
failover-on-unexpected-server-disconnect = true
announce-proxy-commands = true
log-command-executions = false
log-player-connections = true
accepts-transfers = false

[query]
enabled = false
port = 25565
map = "Velocity"
show-plugins = false
"#;

fn is_local(addr: &str) -> bool {
    let host = addr.rsplit_once(':').map(|(h, _)| h).unwrap_or(addr);
    matches!(host, "127.0.0.1" | "localhost" | "0.0.0.0" | "[::1]")
}

/// velocity.toml with the panel's port and the picked servers. Everything else stays as it was,
/// also servers on other computers that the owner added. With no servers picked, only the port is set.
pub fn update_config(text: &str, port: u16, backends: &[(String, u16)]) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("it has a mistake in it: {e}"))?;
    let host = doc.get("bind").and_then(Item::as_str).and_then(|b| b.rsplit_once(':')).map(|(h, _)| h.to_string()).unwrap_or_else(|| "0.0.0.0".into());
    set(doc.as_table_mut(), "bind", format!("{host}:{port}"));
    if backends.is_empty() {
        return Ok(doc.to_string());
    }
    set(doc.as_table_mut(), "player-info-forwarding-mode", "modern");
    set(doc.as_table_mut(), "forwarding-secret-file", SECRET_FILE);
    // "try" is the join order's own key, so a server can't have that name.
    let names: Vec<(String, u16)> = crate::proxy::backend_names(backends).into_iter().map(|(n, p)| (if n == "try" { "try-server".into() } else { n }, p)).collect();
    let servers = doc.entry("servers").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("[servers] isn't a table")?;
    let old: Vec<String> = servers.iter().filter(|(k, v)| *k != "try" && (v.as_str().map(is_local).unwrap_or(true) || names.iter().any(|(n, _)| n == k))).map(|(k, _)| k.to_string()).collect();
    for k in old {
        servers.remove(&k);
    }
    let mut order: Array = names.iter().map(|(n, _)| n.as_str()).collect();
    // Keep the owner's own remote servers in the join order, after the picked ones.
    let kept: Vec<String> = servers.get("try").and_then(Item::as_array).map(|a| a.iter().filter_map(|v| v.as_str()).filter(|n| servers.contains_key(n) && *n != "try").map(String::from).collect()).unwrap_or_default();
    for k in kept {
        order.push(k);
    }
    for (name, port) in &names {
        set(servers, name, format!("127.0.0.1:{port}"));
    }
    servers.remove("try");
    servers.insert("try", Item::Value(order.into()));
    // Velocity won't start when a forced host points at a server that isn't there.
    let known: Vec<String> = servers.iter().map(|(k, _)| k.to_string()).collect();
    if let Some(hosts) = doc.get_mut("forced-hosts").and_then(Item::as_table_mut) {
        hosts.retain(|_, v| v.as_array().map(|a| a.iter().all(|n| n.as_str().map(|n| known.iter().any(|k| k == n)).unwrap_or(false))).unwrap_or(false));
    }
    Ok(doc.to_string())
}

/// Set a value and keep the comments around it.
fn set(t: &mut Table, key: &str, v: impl Into<toml_edit::Value>) {
    let mut v: toml_edit::Value = v.into();
    match t.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *v.decor_mut() = old.decor().clone();
            *old = v;
        }
        None => {
            t.insert(key, Item::Value(v));
        }
    }
}

/// Write velocity.toml before the proxy starts.
pub fn prepare_proxy(dir: &Path, port: u16, backends: &[(String, u16)]) -> Result<(), String> {
    let path = dir.join("velocity.toml");
    // Velocity only makes its secret when it makes velocity.toml, and won't start without one.
    if !path.exists() || !backends.is_empty() {
        secret(dir).map_err(|e| e.to_string())?;
    }
    let text = if path.exists() { std::fs::read_to_string(&path).map_err(|e| e.to_string())? } else { FIRST_CONFIG.to_string() };
    let new = update_config(&text, port, backends)?;
    std::fs::write(path, new).map_err(|e| e.to_string())
}

// ---------- the servers behind the proxy ----------

/// Set a value deep in a YAML file like paper-global.yml, keeping every other line.
/// Parents that are missing are added.
pub fn set_yaml(text: &str, path: &[&str], value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let skip = |l: &str| l.trim().is_empty() || l.trim_start().starts_with('#');
    // The lines that belong to the parent found so far, and how deep its keys are.
    let (mut from, mut to, mut depth) = (0, lines.len(), 0);
    for (i, key) in path.iter().enumerate() {
        let last = i + 1 == path.len();
        if let Some(d) = lines[from..to].iter().find(|l| !skip(l)).map(|l| indent(l)) {
            depth = d;
        }
        let found = (from..to).find(|n| {
            let l = &lines[*n];
            !skip(l) && indent(l) == depth && l.trim_start().split(':').next().map(|k| k.trim_matches(['\'', '"']) == *key).unwrap_or(false)
        });
        let pad = " ".repeat(depth);
        match found {
            Some(n) if last => {
                lines[n] = format!("{pad}{key}: {value}");
                // The old value can be a list on the lines under it.
                while lines.get(n + 1).is_some_and(|l| !skip(l) && (indent(l) > depth || indent(l) == depth && l.trim_start().starts_with("- "))) {
                    lines.remove(n + 1);
                }
            }
            Some(n) => {
                // "velocity: {}" can't take lines under it.
                lines[n] = format!("{pad}{key}:");
                from = n + 1;
                to = (from..to).find(|m| !skip(&lines[*m]) && indent(&lines[*m]) <= depth).unwrap_or(to);
                depth += 2;
            }
            None => {
                let mut add = Vec::new();
                for (j, k) in path[i..].iter().enumerate() {
                    let pad = " ".repeat(depth + j * 2);
                    add.push(if i + j + 1 == path.len() { format!("{pad}{k}: {value}") } else { format!("{pad}{k}:") });
                }
                lines.splice(to..to, add);
                break;
            }
        }
    }
    lines.join("\n") + "\n"
}

const MARKER: &str = ".rusty-velocity";

/// Get a Paper server ready to take players from its proxy, or undo that when it has none any more.
/// Returns Some(true) when it's behind a proxy, Some(false) when that was just undone, and None for
/// a server that Rusty Panel never put behind one.
pub fn prepare_backend(dir: &Path, secret: Option<&str>) -> std::io::Result<Option<bool>> {
    let marker = dir.join(MARKER);
    if secret.is_none() && !marker.exists() {
        return Ok(None);
    }
    let path = dir.join("config/paper-global.yml");
    std::fs::create_dir_all(dir.join("config"))?;
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let on = secret.is_some();
    for (k, v) in [("enabled", on.to_string()), ("online-mode", "true".into()), ("secret", format!("'{}'", secret.unwrap_or("").replace('\'', "''")))] {
        text = set_yaml(&text, &["proxies", "velocity", k], &v);
    }
    std::fs::write(&path, text)?;
    if on {
        std::fs::write(&marker, "Rusty Panel put this server behind a Velocity proxy.\n")?;
    } else {
        std::fs::remove_file(&marker)?;
    }
    Ok(Some(on))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(list: &[(&str, u16)]) -> Vec<(String, u16)> {
        list.iter().map(|(n, p)| (n.to_string(), *p)).collect()
    }

    #[test]
    fn first_config() {
        let t = update_config(FIRST_CONFIG, 25601, &b(&[("My Lobby", 25602), ("Survival", 25603)])).unwrap();
        let d: DocumentMut = t.parse().unwrap();
        assert_eq!(d["bind"].as_str(), Some("0.0.0.0:25601"));
        assert_eq!(d["player-info-forwarding-mode"].as_str(), Some("modern"));
        assert_eq!(d["servers"]["my-lobby"].as_str(), Some("127.0.0.1:25602"));
        assert_eq!(d["servers"]["survival"].as_str(), Some("127.0.0.1:25603"));
        let order: Vec<&str> = d["servers"]["try"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(order, ["my-lobby", "survival"]);
        assert!(t.contains("# Should players be checked"));
        // Running it again changes nothing.
        assert_eq!(update_config(&t, 25601, &b(&[("My Lobby", 25602), ("Survival", 25603)])).unwrap(), t);
    }

    #[test]
    fn owners_config_is_kept() {
        let own = "bind = \"0.0.0.0:25577\" # port\nmotd = \"Mine\"\n[servers]\nlobby = \"127.0.0.1:30066\"\nfactions = \"127.0.0.1:30067\"\nfar = \"10.0.0.9:25565\"\ntry = [\n    \"lobby\",\n    \"far\"\n]\n[forced-hosts]\n\"lobby.example.com\" = [\n    \"lobby\"\n]\n\"factions.example.com\" = [\"factions\"]\n\"far.example.com\" = [\"far\"]\n";
        let only_port = update_config(own, 25565, &[]).unwrap();
        assert_eq!(only_port, own.replace("25577", "25565"));
        let t = update_config(own, 25565, &b(&[("Lobby", 25566)])).unwrap();
        let d: DocumentMut = t.parse().unwrap();
        assert_eq!(d["motd"].as_str(), Some("Mine"));
        assert_eq!(d["servers"]["lobby"].as_str(), Some("127.0.0.1:25566"));
        assert_eq!(d["servers"]["far"].as_str(), Some("10.0.0.9:25565"));
        assert!(d["servers"].get("factions").is_none());
        let order: Vec<&str> = d["servers"]["try"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(order, ["lobby", "far"]);
        let hosts = d["forced-hosts"].as_table().unwrap();
        assert!(hosts.contains_key("lobby.example.com") && hosts.contains_key("far.example.com") && !hosts.contains_key("factions.example.com"), "{t}");
        assert!(update_config("bind = ", 1, &[]).is_err());
    }

    #[test]
    fn paper_config() {
        let real = "# This is the global configuration file for Paper.\n_version: 31\nchunk-loading-basic:\n  autoconfig-send-distance: true\nproxies:\n  bungee-cord:\n    online-mode: true\n  proxy-protocol: false\n  velocity:\n    enabled: false\n    online-mode: true\n    secret: ''\nspark:\n  enabled: true\n  enable-immediately: false\n";
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config/paper-global.yml");
        assert_eq!(prepare_backend(dir.path(), None).unwrap(), None);
        assert!(!p.exists());
        // A new server: Paper adds the rest of its settings itself.
        assert_eq!(prepare_backend(dir.path(), Some("abc")).unwrap(), Some(true));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "proxies:\n  velocity:\n    enabled: true\n    online-mode: true\n    secret: 'abc'\n");
        // A server that has run before.
        std::fs::write(&p, real).unwrap();
        prepare_backend(dir.path(), Some("abc")).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), real.replace("    enabled: false\n", "    enabled: true\n").replace("secret: ''", "secret: 'abc'"));
        // Taken out of the network.
        assert_eq!(prepare_backend(dir.path(), None).unwrap(), Some(false));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), real);
        assert_eq!(prepare_backend(dir.path(), None).unwrap(), None);
    }

    #[test]
    fn yaml_with_missing_parents() {
        assert_eq!(set_yaml("a: 1\nproxies:\n  proxy-protocol: false\nz: 2\n", &["proxies", "velocity", "enabled"], "true"), "a: 1\nproxies:\n  proxy-protocol: false\n  velocity:\n    enabled: true\nz: 2\n");
        assert_eq!(set_yaml("a: 1\n", &["proxies", "x"], "1"), "a: 1\nproxies:\n  x: 1\n");
    }
}
