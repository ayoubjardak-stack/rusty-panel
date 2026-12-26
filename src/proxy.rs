//! WaterdogPE, a proxy that joins Bedrock servers behind one address, and BetterAltay helpers.
//!
//! Rusty Panel writes WaterdogPE's config.yml: the address it listens on, its NetherNet port,
//! the Bedrock servers behind it (players join the first one) and whether everyone may use
//! /server. WaterdogPE rewrites the file with comments on its first start, so later edits
//! change only those lines and keep everything else.

use crate::error::{ApiResult, AppError};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The permission WaterdogPE's /server command checks. Its lang.ini maps the command's
/// "waterdog.command.server.permission" to this node.
pub const SERVER_PERMISSION: &str = "waterdog.player.transfer";
/// The node 0.7.0 to 0.7.4 wrote by mistake; taken out again.
const OLD_SERVER_PERMISSION: &str = "waterdog.command.server.permission";
/// What a named player gets: /server, and wdlist to see who's on.
const PLAYER_PERMISSIONS: [&str; 2] = ["waterdog.player.transfer", "waterdog.player.list"];

/// A name WaterdogPE accepts for a server, from the panel's name: "My Survival!" -> "my-survival".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "server".into() } else { out }
}

/// Names for the servers behind the proxy, made unique.
pub fn backend_names(backends: &[(String, u16)]) -> Vec<(String, u16)> {
    let mut seen: Vec<String> = Vec::new();
    backends
        .iter()
        .map(|(n, p)| {
            let base = slug(n);
            let mut name = base.clone();
            let mut i = 2;
            while seen.contains(&name) {
                name = format!("{base}-{i}");
                i += 1;
            }
            seen.push(name.clone());
            (name, *p)
        })
        .collect()
}

fn servers_block(backends: &[(String, u16)]) -> Vec<String> {
    let mut v = vec!["servers:".to_string()];
    for (name, port) in backend_names(backends) {
        v.push(format!("  {name}:"));
        v.push(format!("    address: 127.0.0.1:{port}"));
        v.push("    server_type: bedrock".into());
    }
    if backends.is_empty() {
        v[0] = "servers: {}".into();
    }
    v
}

/// The config.yml Rusty Panel writes before WaterdogPE's first start. WaterdogPE adds the rest.
pub fn first_config(port: u16, backends: &[(String, u16)], everyone_server: bool) -> String {
    let names = backend_names(backends);
    let mut out = vec!["# Made by Rusty Panel. WaterdogPE adds its other settings on the first start.".to_string(), "listener:".into(), format!("  host: 0.0.0.0:{port}")];
    out.push("  priorities:".into());
    match names.first() {
        Some((n, _)) => out.push(format!("  - {n}")),
        None => out.push("  - lobby".into()),
    }
    out.extend(servers_block(backends));
    out.push("nethernet:".into());
    out.push(format!("  webrtc_port: {}", port as u32 + 1));
    out.push("permissions_default:".into());
    for p in default_permissions(everyone_server) {
        out.push(format!("- {p}"));
    }
    out.join("\n") + "\n"
}

fn default_permissions(everyone_server: bool) -> Vec<&'static str> {
    let mut v = vec!["waterdog.command.help", "waterdog.command.info", "waterdog.command.me"];
    if everyone_server {
        v.push(SERVER_PERMISSION);
    }
    v
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// The lines of a top-level section, as (start, end) with end exclusive. The section ends at the
/// next line that starts at column 0 (a key or a comment).
fn top_block(lines: &[String], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| l.starts_with(&format!("{key}:")))?;
    // A list under a top-level key can start at column 0 ("- item"), so that still belongs to it.
    let end = (start + 1..lines.len()).find(|&i| !lines[i].trim().is_empty() && indent_of(&lines[i]) == 0 && !lines[i].starts_with("- ")).unwrap_or(lines.len());
    Some((start, end))
}

/// Sets `section.key: value` for a scalar value, adding it if it isn't there.
fn set_nested(lines: &mut Vec<String>, section: &str, key: &str, value: &str) {
    match top_block(lines, section) {
        Some((s, e)) => {
            let want = format!("{key}:");
            if let Some(i) = (s + 1..e).find(|&i| indent_of(&lines[i]) == 2 && lines[i].trim_start().starts_with(&want)) {
                lines[i] = format!("  {key}: {value}");
            } else {
                lines.insert(s + 1, format!("  {key}: {value}"));
            }
        }
        None => {
            lines.push(format!("{section}:"));
            lines.push(format!("  {key}: {value}"));
        }
    }
}

/// Sets `section.key` to a list, replacing the old one.
fn set_nested_list(lines: &mut Vec<String>, section: &str, key: &str, items: &[String]) {
    let Some((s, e)) = top_block(lines, section) else { return };
    let want = format!("{key}:");
    let new: Vec<String> = std::iter::once(format!("  {key}:")).chain(items.iter().map(|i| format!("  - {i}"))).collect();
    if let Some(i) = (s + 1..e).find(|&i| indent_of(&lines[i]) == 2 && lines[i].trim_start().starts_with(&want)) {
        let mut j = i + 1;
        while j < e && (lines[j].trim_start().starts_with("- ") && indent_of(&lines[j]) >= 2) {
            j += 1;
        }
        lines.splice(i..j, new);
    } else {
        lines.splice(s + 1..s + 1, new);
    }
}

fn yaml_key(k: &str) -> String {
    format!("\"{}\"", k.replace('\\', "\\\\").replace('"', "\\\""))
}

fn parse_key(line: &str) -> Option<String> {
    let t = line.trim();
    let k = t.strip_suffix(':').or_else(|| t.strip_suffix(": []")).or_else(|| t.strip_suffix(":[]"))?.trim();
    let k = if (k.starts_with('"') && k.ends_with('"') && k.len() >= 2) || (k.starts_with('\'') && k.ends_with('\'') && k.len() >= 2) {
        k[1..k.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\").replace("''", "'")
    } else {
        k.to_string()
    };
    (!k.is_empty()).then_some(k)
}

/// The players in config.yml's permissions block, in order, with their permissions.
pub fn read_player_permissions(lines: &[String]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let Some((s, e)) = top_block(lines, "permissions") else { return out };
    for l in &lines[s + 1..e] {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Some(item) = t.strip_prefix("- ") {
            if let Some(last) = out.last_mut() {
                last.1.push(item.trim().trim_matches('"').trim_matches('\'').to_string());
            }
        } else if indent_of(l) >= 2 {
            if let Some(k) = parse_key(l) {
                out.push((k, Vec::new()));
            }
        }
    }
    out
}

/// Gives the named players /server and wdlist, and takes them from players named before
/// (`previous`) who aren't named now. Other entries in the block are kept.
pub fn set_player_permissions(lines: &mut Vec<String>, players: &[String], previous: &[String]) {
    let mut map = read_player_permissions(lines);
    // WaterdogPE's example entries.
    map.retain(|(k, _)| k != "alemiz003" && k != "TobiasDev");
    for (k, perms) in map.iter_mut() {
        if previous.iter().any(|p| p == k) && !players.iter().any(|p| p == k) {
            perms.retain(|x| !PLAYER_PERMISSIONS.contains(&x.as_str()));
        }
    }
    for p in players {
        let i = match map.iter().position(|(k, _)| k == p) {
            Some(i) => i,
            None => {
                map.push((p.clone(), Vec::new()));
                map.len() - 1
            }
        };
        for perm in PLAYER_PERMISSIONS {
            if !map[i].1.iter().any(|x| x == perm) {
                map[i].1.push(perm.to_string());
            }
        }
    }
    map.retain(|(_, v)| !v.is_empty());
    let block: Vec<String> = if map.is_empty() {
        vec!["permissions: {}".into()]
    } else {
        std::iter::once("permissions:".to_string())
            .chain(map.iter().flat_map(|(k, v)| std::iter::once(format!("  {}:", yaml_key(k))).chain(v.iter().map(|p| format!("  - {p}")))))
            .collect()
    };
    match top_block(lines, "permissions") {
        Some((s, e)) => {
            let end = if e > s + 1 && lines[e - 1].trim().is_empty() { e - 1 } else { e };
            lines.splice(s..end, block);
        }
        None => lines.extend(block),
    }
}

/// Changes the panel's lines in an existing config.yml and keeps everything else.
pub fn update_config(text: &str, port: u16, backends: Option<&[(String, u16)]>, everyone_server: bool) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    set_nested(&mut lines, "listener", "host", &format!("0.0.0.0:{port}"));
    set_nested(&mut lines, "nethernet", "webrtc_port", &(port as u32 + 1).to_string());
    if let Some(b) = backends {
        let names = backend_names(b);
        if let Some((first, _)) = names.first() {
            set_nested_list(&mut lines, "listener", "priorities", &[first.clone()]);
        }
        let block = servers_block(b);
        match top_block(&lines, "servers") {
            Some((s, e)) => {
                // Keep a blank line before the next section.
                let end = if e > s + 1 && lines[e - 1].trim().is_empty() { e - 1 } else { e };
                lines.splice(s..end, block);
            }
            None => lines.extend(block),
        }
    }
    // Everyone may use /server, or not.
    match top_block(&lines, "permissions_default") {
        Some((s, e)) => {
            let mut items: Vec<String> = lines[s + 1..e].iter().filter_map(|l| l.trim().strip_prefix("- ").map(|x| x.trim().to_string())).collect();
            if lines[s].contains("[]") {
                items.clear();
            }
            items.retain(|i| i != SERVER_PERMISSION && i != OLD_SERVER_PERMISSION);
            if everyone_server {
                items.push(SERVER_PERMISSION.into());
            }
            let end = if e > s + 1 && lines[e - 1].trim().is_empty() { e - 1 } else { e };
            let mut block = vec![if items.is_empty() { "permissions_default: []".to_string() } else { "permissions_default:".to_string() }];
            block.extend(items.iter().map(|i| format!("- {i}")));
            lines.splice(s..end, block);
        }
        None => {
            lines.push("permissions_default:".into());
            for p in default_permissions(everyone_server) {
                lines.push(format!("- {p}"));
            }
        }
    }
    lines.join("\n") + "\n"
}

const NAMED_FILE: &str = ".rusty-proxy-players.json";

/// Writes or updates WaterdogPE's config.yml before it starts. `players` get /server even
/// when not everyone does.
pub fn prepare_waterdog(dir: &Path, port: u16, backends: &[(String, u16)], everyone_server: bool, players: &[String]) -> std::io::Result<()> {
    let path = dir.join("config.yml");
    let text = if path.exists() {
        let old = std::fs::read_to_string(&path)?;
        update_config(&old, port, if backends.is_empty() { None } else { Some(backends) }, everyone_server)
    } else {
        first_config(port, backends, everyone_server)
    };
    let previous: Vec<String> = std::fs::read_to_string(dir.join(NAMED_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    if !players.is_empty() || !previous.is_empty() || lines.iter().any(|l| l.starts_with("permissions:")) {
        set_player_permissions(&mut lines, players, &previous);
    }
    std::fs::write(dir.join(NAMED_FILE), serde_json::to_string(players).unwrap_or_else(|_| "[]".into()))?;
    std::fs::write(path, lines.join("\n") + "\n")
}

/// config.yml without its comment lines, for the editor in Config.
pub fn without_comments(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in text.lines() {
        if l.trim_start().starts_with('#') {
            continue;
        }
        // Keep empty lines only between top-level sections, so the file reads compactly.
        if l.trim().is_empty() {
            continue;
        }
        if !l.starts_with(' ') && !l.starts_with('-') && !out.is_empty() {
            out.push("");
        }
        out.push(l);
    }
    while out.first().is_some_and(|l| l.trim().is_empty()) {
        out.remove(0);
    }
    out.join("\n").trim_end().to_string() + "\n"
}

/// A quick check that edited config.yml text is something WaterdogPE can read.
pub fn check_config(text: &str) -> Result<(), String> {
    if text.len() > 512 * 1024 {
        return Err("config.yml is too big".into());
    }
    for (i, l) in text.lines().enumerate() {
        let lead: String = l.chars().take_while(|c| c.is_whitespace()).collect();
        if lead.contains('\t') {
            return Err(format!("Line {} starts with a tab. YAML needs spaces.", i + 1));
        }
    }
    let lines: Vec<String> = text.lines().map(String::from).collect();
    for key in ["listener", "servers"] {
        if top_block(&lines, key).is_none() {
            return Err(format!("config.yml needs its \"{key}:\" section"));
        }
    }
    Ok(())
}

// ---------- WaterdogPE's own settings, shown in Config ----------

fn unquote(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
        let inner = &v[1..v.len() - 1];
        if v.starts_with('"') { inner.replace("\\\"", "\"").replace("\\\\", "\\") } else { inner.replace("''", "'") }
    } else {
        v.to_string()
    }
}

/// A YAML string in double quotes, on one line.
fn quoted(s: &str) -> String {
    let one_line: String = s.chars().filter(|c| *c != '\n' && *c != '\r').collect();
    format!("\"{}\"", one_line.replace('\\', "\\\\").replace('"', "\\\""))
}

fn get_nested(lines: &[String], section: &str, key: &str) -> Option<String> {
    let (s, e) = top_block(lines, section)?;
    let want = format!("{key}:");
    (s + 1..e).find(|&i| indent_of(&lines[i]) == 2 && lines[i].trim_start().starts_with(&want)).map(|i| unquote(lines[i].trim_start()[want.len()..].trim()))
}

fn get_top(lines: &[String], key: &str) -> Option<String> {
    let want = format!("{key}:");
    lines.iter().find(|l| l.starts_with(&want)).map(|l| unquote(l[want.len()..].trim()))
}

fn set_top(lines: &mut Vec<String>, key: &str, value: &str) {
    let want = format!("{key}:");
    match lines.iter().position(|l| l.starts_with(&want)) {
        Some(i) => lines[i] = format!("{key}: {value}"),
        None => lines.push(format!("{key}: {value}")),
    }
}

#[derive(serde::Deserialize, serde::Serialize, Debug, Clone, PartialEq)]
pub struct WaterdogSettings {
    pub motd: String,
    pub sub_motd: String,
    pub name: String,
    pub max_players: u32,
    pub online_mode: bool,
}

impl Default for WaterdogSettings {
    fn default() -> Self {
        WaterdogSettings { motd: "§bWaterdog§3PE".into(), sub_motd: "WaterdogPE Proxy".into(), name: "WaterdogPE".into(), max_players: 20, online_mode: true }
    }
}

pub fn read_settings(text: &str) -> WaterdogSettings {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let d = WaterdogSettings::default();
    WaterdogSettings {
        motd: get_nested(&lines, "listener", "motd").unwrap_or(d.motd),
        sub_motd: get_nested(&lines, "listener", "sub_motd").unwrap_or(d.sub_motd),
        name: get_nested(&lines, "listener", "name").unwrap_or(d.name),
        max_players: get_nested(&lines, "listener", "max_players").and_then(|v| v.parse().ok()).unwrap_or(d.max_players),
        online_mode: get_top(&lines, "online_mode").map(|v| v != "false").unwrap_or(d.online_mode),
    }
}

pub fn write_settings(text: &str, s: &WaterdogSettings) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    set_nested(&mut lines, "listener", "motd", &quoted(&s.motd));
    set_nested(&mut lines, "listener", "sub_motd", &quoted(&s.sub_motd));
    set_nested(&mut lines, "listener", "name", &quoted(&s.name));
    set_nested(&mut lines, "listener", "max_players", &s.max_players.to_string());
    set_top(&mut lines, "online_mode", if s.online_mode { "true" } else { "false" });
    lines.join("\n") + "\n"
}

// ---------- WaterdogPE plugins from CloudburstMC ----------

fn cloudburst() -> String {
    std::env::var("CLOUDBURST_URL").unwrap_or_else(|_| "https://cloudburstmc.org".into())
}

const CATEGORY: &str = "/resources/categories/waterdogpe-plugins.32/";

static CACHE: Mutex<Option<(Instant, Vec<Value>)>> = Mutex::new(None);

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ")
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    unescape(out.split_whitespace().collect::<Vec<_>>().join(" ").as_str())
}

/// Plugins on one page of CloudburstMC's WaterdogPE plugin list (a XenForo resource list).
pub fn parse_plugin_page(html: &str, base: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for chunk in html.split("structItem--resource").skip(1) {
        let Some(t) = chunk.find("structItem-title") else { continue };
        let title_part = &chunk[t..];
        let Some(h) = title_part.find("href=\"/resources/") else { continue };
        let rest = &title_part[h + 6..];
        let Some(q) = rest.find('"') else { continue };
        let path = &rest[..q];
        // Only plugin pages like /resources/maintenance.752/
        let slug_ok = path.trim_start_matches("/resources/").trim_end_matches('/').chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
        if !slug_ok || path.contains("..") || path.matches('/').count() != 3 {
            continue;
        }
        let after = &rest[q..];
        let title = after.find('>').and_then(|a| after[a + 1..].find("</a>").map(|b| strip_tags(&after[a + 1..a + 1 + b]))).unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let tagline = chunk
            .find("structItem-resourceTagLine")
            .and_then(|i| chunk[i..].find('>').map(|a| i + a + 1))
            .and_then(|s| chunk[s..].find('<').map(|e| strip_tags(&chunk[s..s + e])))
            .unwrap_or_default();
        let author = chunk.find("data-author=\"").map(|i| {
            let r = &chunk[i + 13..];
            unescape(&r[..r.find('"').unwrap_or(0)])
        });
        let icon = chunk.find("src=\"/data/resource_icons/").map(|i| {
            let r = &chunk[i + 5..];
            format!("{base}{}", &r[..r.find('"').unwrap_or(0)])
        });
        out.push(json!({
            "id": path.trim_start_matches("/resources/").trim_end_matches('/'),
            "title": title,
            "description": if tagline.is_empty() { "Download it on CloudburstMC, then upload the .jar here.".to_string() } else { tagline },
            "author": author.filter(|a| !a.is_empty()).unwrap_or_else(|| "CloudburstMC".into()),
            "icon": icon,
            "downloads": 0,
            "source": "cloudburst",
            "url": format!("{base}{path}"),
            "external": true,
        }));
    }
    out
}

async fn all_plugins(http: &reqwest::Client) -> Result<Vec<Value>, String> {
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(6 * 3600) {
            return Ok(v.clone());
        }
    }
    let base = cloudburst();
    let mut all: Vec<Value> = Vec::new();
    for page in 1..=6 {
        let url = if page == 1 { format!("{base}{CATEGORY}") } else { format!("{base}{CATEGORY}?page={page}") };
        let r = http.get(&url).timeout(Duration::from_secs(15)).send().await.map_err(|e| format!("Couldn't reach CloudburstMC ({e})"))?;
        if !r.status().is_success() {
            if page == 1 {
                return Err(format!("CloudburstMC answered {}", r.status()));
            }
            break;
        }
        let items = parse_plugin_page(&r.text().await.unwrap_or_default(), &base);
        let before = all.len();
        for i in items {
            if !all.iter().any(|x| x["id"] == i["id"]) {
                all.push(i);
            }
        }
        if all.len() == before {
            break;
        }
    }
    *CACHE.lock().unwrap() = Some((Instant::now(), all.clone()));
    Ok(all)
}

pub async fn search_plugins(http: &reqwest::Client, q: &str, offset: u32) -> ApiResult<Value> {
    let all = all_plugins(http).await.map_err(AppError::bad)?;
    let q = q.trim().to_lowercase();
    let hits: Vec<Value> = all
        .into_iter()
        .filter(|i| q.is_empty() || i["title"].as_str().unwrap_or("").to_lowercase().contains(&q) || i["description"].as_str().unwrap_or("").to_lowercase().contains(&q))
        .collect();
    let total = hits.len();
    let page: Vec<Value> = hits.into_iter().skip(offset as usize).take(30).collect();
    Ok(json!({ "items": page, "total": total }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(slug("My Survival!"), "my-survival");
        assert_eq!(slug("  "), "server");
        let n = backend_names(&[("Lobby".into(), 19132), ("lobby".into(), 19134), ("Survival".into(), 19136)]);
        assert_eq!(n.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), vec!["lobby", "lobby-2", "survival"]);
    }

    #[test]
    fn first_and_updated_config() {
        let b = vec![("Lobby".to_string(), 19132u16), ("Survival".to_string(), 19134u16)];
        let c = first_config(19150, &b, true);
        assert!(c.contains("  host: 0.0.0.0:19150\n  priorities:\n  - lobby\n"));
        assert!(c.contains("  survival:\n    address: 127.0.0.1:19134\n    server_type: bedrock"));
        assert!(c.contains("- waterdog.player.transfer"));
        assert!(c.contains("  webrtc_port: 19151"));
        assert!(!c.contains("- waterdog.command.server.permission"));
        // What WaterdogPE writes back, shortened.
        let wd = "# Waterdog Main Configuration file\n\nlistener:\n\n  # The address\n  host: 0.0.0.0:19150\n\n  # prio\n  priorities:\n  - lobby\n\n  motd: §bWaterdog\n\n# A list of all downstream servers\nservers:\n  lobby:\n    address: 127.0.0.1:19132\n    server_type: bedrock\n  survival:\n    address: 127.0.0.1:19134\n    server_type: bedrock\n\n# NetherNet\nnethernet:\n\n  # port\n  webrtc_port: 19151\n\n  signaling: x\n\npermissions_default:\n- waterdog.command.help\n- waterdog.command.server.permission\n\n# debug\nenable_debug: false\n";
        let u = update_config(wd, 19160, Some(&[("Hub".to_string(), 19140u16)]), false);
        assert!(u.contains("  host: 0.0.0.0:19160"), "{u}");
        assert!(u.contains("  priorities:\n  - hub\n"), "{u}");
        assert!(u.contains("servers:\n  hub:\n    address: 127.0.0.1:19140\n    server_type: bedrock\n\n# NetherNet"), "{u}");
        assert!(!u.contains("survival"), "{u}");
        assert!(u.contains("  webrtc_port: 19161"), "{u}");
        assert!(u.contains("permissions_default:\n- waterdog.command.help\n\n# debug"), "{u}");
        assert!(u.contains("  motd: §bWaterdog") && u.contains("enable_debug: false") && u.contains("  signaling: x"), "{u}");
        // No servers picked: the servers list is left as it is.
        let keep = update_config(wd, 19150, None, true);
        assert!(keep.contains("  survival:\n    address: 127.0.0.1:19134"));
    }

    #[test]
    fn player_permissions_and_comments() {
        let mut l: Vec<String> = "listener:\n  host: 0.0.0.0:1\nservers: {}\n# a comment\npermissions:\n  TobiasDev:\n  - waterdog.player.transfer\n  Old:\n  - waterdog.player.transfer\n  - my.plugin.perm\n\n# next\npermissions_default:\n- waterdog.command.help".lines().map(String::from).collect();
        set_player_permissions(&mut l, &["Ayoub Mcraft".to_string()], &["Old".to_string()]);
        let t = l.join("\n");
        assert!(t.contains("permissions:\n  \"Old\":\n  - my.plugin.perm\n  \"Ayoub Mcraft\":\n  - waterdog.player.transfer\n  - waterdog.player.list\n\n# next"), "{t}");
        assert!(!t.contains("TobiasDev"));
        let back = read_player_permissions(&l);
        assert_eq!(back[1].0, "Ayoub Mcraft");
        set_player_permissions(&mut l, &[], &["Ayoub Mcraft".to_string()]);
        assert!(l.join("\n").contains("permissions:\n  \"Old\":"));
        let c = without_comments("# top\n\nlistener:\n  # inner\n  host: x\n\n\n# c\n\nservers: {}\n");
        assert_eq!(c, "listener:\n  host: x\n\nservers: {}\n");
        assert_eq!(without_comments("listener:\n\n  host: x\n\n  motd: y\nperms:\n- a\n\n- b\n"), "listener:\n  host: x\n  motd: y\n\nperms:\n- a\n- b\n");
        assert!(check_config(&c).is_ok());
        assert!(check_config("listener:\n\thost: x\nservers: {}").is_err());
        assert!(check_config("servers: {}").is_err());
    }

    #[test]
    fn settings_read_and_write() {
        let wd = "listener:\n  host: 0.0.0.0:19150\n  motd: §bWaterdog§3PE\n  sub_motd: WaterdogPE Proxy\n  max_players: 20\nservers: {}\nonline_mode: true\nenable_debug: false\n";
        let s = read_settings(wd);
        assert_eq!(s, WaterdogSettings::default());
        let new = WaterdogSettings { motd: "§aAyub's \"Network\"".into(), sub_motd: "Lobby".into(), name: "Ayub".into(), max_players: 50, online_mode: false };
        let out = write_settings(wd, &new);
        assert!(out.contains("  motd: \"§aAyub's \\\"Network\\\"\"\n"), "{out}");
        assert!(out.contains("  max_players: 50") && out.contains("online_mode: false") && out.contains("enable_debug: false") && out.contains("  host: 0.0.0.0:19150"), "{out}");
        assert_eq!(read_settings(&out), new);
        let multi = WaterdogSettings { motd: "a\nb".into(), ..WaterdogSettings::default() };
        assert!(write_settings(wd, &multi).contains("  motd: \"ab\""));
    }

    #[test]
    fn plugin_list_page() {
        let html = r#"<div class="structItem structItem--resource js-inlineModContainer" data-author="alemiz">
<div class="structItem-iconContainer"><img src="/data/resource_icons/0/752.jpg?1600000000" alt="x"></div>
<div class="structItem-title"><a href="/resources/maintenance.752/" class="" data-tp-primary="on">Maintenance &amp; More</a> <span class="u-muted">1.2</span></div>
<div class="structItem-resourceTagLine">Per-server &amp; global maintenance</div></div>
<div class="structItem structItem--resource" data-author="">
<div class="structItem-title"><a href="/resources/milo.938/">Milo</a></div></div>
<div class="structItem structItem--resource"><div class="structItem-title"><a href="/resources/../evil/x/">Bad</a></div></div>"#;
        let items = parse_plugin_page(html, "https://cloudburstmc.org");
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[0]["title"], "Maintenance & More");
        assert_eq!(items[0]["description"], "Per-server & global maintenance");
        assert_eq!(items[0]["author"], "alemiz");
        assert_eq!(items[0]["url"], "https://cloudburstmc.org/resources/maintenance.752/");
        assert_eq!(items[0]["icon"], "https://cloudburstmc.org/data/resource_icons/0/752.jpg?1600000000");
        assert_eq!(items[1]["author"], "CloudburstMC");
        assert!(items[1]["icon"].is_null());
    }
}

