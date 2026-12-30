//! Built-in add-on store.
//! Java: plugins and data packs from Modrinth. Bedrock: .mcaddon/.mcpack packs from
//! GitHub releases in the panel's catalog, or uploaded by hand.

use crate::flavors::php_api;
use crate::auth::AuthUser;
use crate::error::{upstream, ApiResult, AppError};
use crate::runtime::property;
use crate::store::{anyhow_lite::Result, CatalogEntry, Edition, ServerConfig};
use crate::AppState;
use axum::extract::{Multipart, Path as AxPath, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

pub fn modrinth() -> String {
    std::env::var("MODRINTH_API_URL").unwrap_or_else(|_| "https://api.modrinth.com/v2".into())
}
pub fn github_api() -> String {
    std::env::var("GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into())
}

// ---------- Java (Modrinth) ----------

/// Which Modrinth loaders fit a Java server flavor.
fn loaders_for(flavor: &str) -> Vec<&'static str> {
    crate::flavors::modrinth_loaders(flavor).to_vec()
}

fn is_modded(flavor: &str) -> bool {
    crate::flavors::addons(flavor) == crate::flavors::Addons::Mods
}

/// Store kinds for a Java server type: (id, label).
fn java_kinds(flavor: &str) -> Vec<(&'static str, &'static str)> {
    use crate::flavors::Addons;
    match crate::flavors::addons(flavor) {
        Addons::Plugins => vec![("plugin", "Plugins"), ("datapack", "Data packs")],
        Addons::Mods => vec![("mod", "Mods"), ("datapack", "Data packs")],
        Addons::Proxy => vec![("plugin", "Proxy plugins")],
        Addons::Vanilla => vec![("datapack", "Data packs")],
        Addons::None => vec![],
    }
}

pub fn modrinth_search_url(query: &str, kind: &str, cfg: &ServerConfig, offset: u32) -> String {
    let mut facets: Vec<Vec<String>> = Vec::new();
    if kind == "datapack" {
        facets.push(vec!["project_type:datapack".into()]);
    } else {
        if kind == "mod" {
            facets.push(vec!["project_type:mod".into()]);
        } else {
            facets.push(vec!["project_type:plugin".into(), "project_type:mod".into()]);
        }
        let l = loaders_for(&cfg.flavor);
        if !l.is_empty() {
            facets.push(l.iter().map(|x| format!("categories:{x}")).collect());
        }
    }
    if !cfg.version.is_empty() && cfg.version != "latest" {
        facets.push(vec![format!("versions:{}", cfg.version)]);
    }
    let facets = serde_json::to_string(&facets).unwrap();
    format!(
        "{}/search?query={}&facets={}&limit=20&offset={}&index=relevance",
        modrinth(),
        urlencoding::encode(query),
        urlencoding::encode(&facets),
        offset
    )
}

#[derive(Serialize)]
pub struct StoreItem {
    pub id: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub icon: Option<String>,
    pub downloads: u64,
    pub source: String,
    pub url: String,
}

pub fn parse_modrinth_hits(v: &Value) -> Vec<StoreItem> {
    v["hits"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|h| StoreItem {
                    id: h["project_id"].as_str().unwrap_or_default().into(),
                    title: h["title"].as_str().unwrap_or_default().into(),
                    description: h["description"].as_str().unwrap_or_default().into(),
                    author: h["author"].as_str().unwrap_or_default().into(),
                    icon: h["icon_url"].as_str().filter(|s| !s.is_empty()).map(String::from),
                    downloads: h["downloads"].as_u64().unwrap_or(0),
                    source: "modrinth".into(),
                    url: format!("https://modrinth.com/project/{}", h["slug"].as_str().unwrap_or_default()),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Pick the newest Modrinth version file that fits the server. Returns (url, filename).
pub fn pick_modrinth_file(versions: &Value) -> Option<(String, String)> {
    let v = versions.as_array()?.first()?;
    let files = v["files"].as_array()?;
    let f = files.iter().find(|f| f["primary"] == true).or_else(|| files.first())?;
    Some((f["url"].as_str()?.to_string(), f["filename"].as_str()?.to_string()))
}

fn safe_file_name(name: &str) -> Option<String> {
    let n = Path::new(name).file_name()?.to_string_lossy().to_string();
    if n.is_empty() || n.starts_with('.') {
        None
    } else {
        Some(n)
    }
}

fn java_target_dir(dir: &Path, kind: &str) -> PathBuf {
    match kind {
        "datapack" => {
            let level = property(&dir.join("server.properties"), "level-name").unwrap_or_else(|| "world".into());
            dir.join(level).join("datapacks")
        }
        "mod" => dir.join("mods"),
        _ => dir.join("plugins"),
    }
}

/// Where a .jar add-on goes for this server type.
fn jar_kind(flavor: &str) -> &'static str {
    if is_modded(flavor) { "mod" } else { "plugin" }
}

// ---------- Bedrock packs ----------

#[derive(Debug, Clone, PartialEq)]
pub struct InstalledPack {
    pub uuid: String,
    pub version: Value,
    pub name: String,
    pub behavior: bool,
    pub folder: String,
}

fn strip_json_comments(s: &str) -> String {
    s.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

fn parse_manifest(bytes: &[u8]) -> Option<(String, Value, String, bool)> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let v: Value = serde_json::from_str(text).or_else(|_| serde_json::from_str(&strip_json_comments(text))).ok()?;
    let header = &v["header"];
    let uuid = header["uuid"].as_str()?.to_string();
    let version = match &header["version"] {
        Value::Array(a) => Value::Array(a.clone()),
        Value::String(s) => Value::Array(s.split(['.', '-']).take(3).map(|p| json!(p.parse::<u64>().unwrap_or(0))).collect()),
        _ => json!([1, 0, 0]),
    };
    let name = header["name"].as_str().unwrap_or("pack").to_string();
    let modules = v["modules"].as_array().cloned().unwrap_or_default();
    let is_resource = modules.iter().any(|m| m["type"] == "resources");
    Some((uuid, version, name, !is_resource))
}

fn clean_name(name: &str) -> String {
    // Drop Minecraft colour codes like "§a" and anything unsafe for a folder name.
    let mut out = String::new();
    let mut skip = false;
    for c in name.chars() {
        if skip {
            skip = false;
            continue;
        }
        if c == '§' {
            skip = true;
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if c == ' ' || c == '.' {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() { "pack".into() } else { out.chars().take(40).collect() }
}

/// Install every pack found in an .mcaddon/.mcpack/.zip into a Bedrock server and
/// turn it on for the server's world.
pub fn install_bedrock_packs(server_dir: &Path, bytes: &[u8]) -> Result<Vec<InstalledPack>> {
    let mut installed = Vec::new();
    install_from_zip(server_dir, bytes, &mut installed, 0)?;
    if installed.is_empty() {
        return Err("No Bedrock pack (manifest.json) was found in that file".into());
    }
    let world = world_dir(server_dir);
    std::fs::create_dir_all(&world)?;
    for pack in &installed {
        let list = world.join(if pack.behavior { "world_behavior_packs.json" } else { "world_resource_packs.json" });
        let mut arr: Vec<Value> = std::fs::read_to_string(&list).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        arr.retain(|e| e["pack_id"] != pack.uuid.as_str());
        arr.push(json!({ "pack_id": pack.uuid, "version": pack.version }));
        std::fs::write(&list, serde_json::to_string_pretty(&arr)?)?;
    }
    Ok(installed)
}

fn install_from_zip(server_dir: &Path, bytes: &[u8], out: &mut Vec<InstalledPack>, depth: u8) -> Result<()> {
    if depth > 3 {
        return Ok(());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    let names: Vec<String> = (0..zip.len()).filter_map(|i| zip.by_index(i).ok().and_then(|e| e.enclosed_name().map(|p| p.to_string_lossy().replace('\\', "/")))).collect();

    // Packs nested inside an .mcaddon.
    for n in names.iter().filter(|n| n.ends_with(".mcpack") || n.ends_with(".mcaddon")) {
        let mut buf = Vec::new();
        zip.by_name(n)?.read_to_end(&mut buf)?;
        install_from_zip(server_dir, &buf, out, depth + 1)?;
    }

    // Folders holding a manifest.json (use the shallowest one per folder tree).
    let mut roots: Vec<String> = names
        .iter()
        .filter(|n| n.ends_with("manifest.json") && (n.as_str() == "manifest.json" || n.ends_with("/manifest.json")))
        .map(|n| n.trim_end_matches("manifest.json").to_string())
        .collect();
    roots.sort_by_key(|r| r.matches('/').count());
    let mut chosen: Vec<String> = Vec::new();
    for r in roots {
        if !chosen.iter().any(|c| r.starts_with(c.as_str())) {
            chosen.push(r);
        }
    }

    for root in chosen {
        let mut mbuf = Vec::new();
        zip.by_name(&format!("{root}manifest.json"))?.read_to_end(&mut mbuf)?;
        let Some((uuid, version, name, behavior)) = parse_manifest(&mbuf) else { continue };
        let folder = format!("{}_{}", clean_name(&name), &uuid.chars().filter(|c| c.is_ascii_hexdigit()).take(8).collect::<String>());
        let base = server_dir.join(if behavior { "behavior_packs" } else { "resource_packs" }).join(&folder);
        if base.exists() {
            std::fs::remove_dir_all(&base)?;
        }
        std::fs::create_dir_all(&base)?;
        for n in names.iter().filter(|n| n.starts_with(root.as_str()) && !n.ends_with('/')) {
            let rel = &n[root.len()..];
            if rel.ends_with(".mcpack") || rel.ends_with(".mcaddon") {
                continue;
            }
            let dest = base.join(rel);
            if let Some(p) = dest.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut buf = Vec::new();
            zip.by_name(n)?.read_to_end(&mut buf)?;
            std::fs::write(dest, buf)?;
        }
        let name = readable(&base, &name);
        out.push(InstalledPack { uuid, version, name, behavior, folder });
    }
    Ok(())
}

pub fn world_dir(server_dir: &Path) -> PathBuf {
    let level = property(&server_dir.join("server.properties"), "level-name").unwrap_or_else(|| "Bedrock level".into());
    server_dir.join("worlds").join(level)
}

/// Drop Minecraft colour and format codes like "§b" from a name shown to people.
pub fn strip_codes(s: &str) -> String {
    let mut out = String::new();
    let mut skip = false;
    for c in s.chars() {
        if skip {
            skip = false;
        } else if c == '§' {
            skip = true;
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A text from the pack's language file, for names like "pack.name".
fn lang_text(pack_dir: &Path, key: &str) -> Option<String> {
    let texts = pack_dir.join("texts");
    let mut files = vec![texts.join("en_US.lang"), texts.join("en_GB.lang")];
    if let Ok(rd) = std::fs::read_dir(&texts) {
        files.extend(rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|x| x == "lang").unwrap_or(false)));
    }
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        for line in text.trim_start_matches('\u{feff}').lines() {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == key {
                    let v = v.split("\t#").next().unwrap_or(v).split("##").next().unwrap_or(v).trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

/// What people see for a pack: the language file's text for keys like "pack.name", without colour codes.
fn readable(pack_dir: &Path, raw: &str) -> String {
    let raw = raw.trim();
    let text = if looks_like_key(raw) { lang_text(pack_dir, raw).unwrap_or_else(|| raw.to_string()) } else { raw.to_string() };
    strip_codes(&text)
}

fn looks_like_key(raw: &str) -> bool {
    !raw.is_empty() && !raw.contains(' ') && raw.contains('.') && raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// A name for a pack whose language file is missing: its folder name, made readable.
fn folder_name(dir: &Path) -> String {
    let f = dir.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    f.replace(['_', '-'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Details about an installed pack, read from its folder.
#[derive(Debug, Clone)]
struct PackInfo {
    uuid: String,
    version: Value,
    name: String,
    description: String,
    behavior: bool,
    deps: Vec<String>,
    dir: PathBuf,
}

fn pack_info(dir: &Path, behavior: bool) -> Option<PackInfo> {
    let bytes = std::fs::read(dir.join("manifest.json")).ok()?;
    let (uuid, version, raw_name, _) = parse_manifest(&bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    let v: Value = serde_json::from_str(text).or_else(|_| serde_json::from_str(&strip_json_comments(text))).unwrap_or(Value::Null);
    let raw_desc = v["header"]["description"].as_str().unwrap_or("");
    let deps = v["dependencies"].as_array().map(|a| a.iter().filter_map(|d| d["uuid"].as_str().map(String::from)).collect()).unwrap_or_default();
    let mut name = readable(dir, &raw_name);
    if looks_like_key(&name) || name.is_empty() {
        name = folder_name(dir);
    }
    let mut description = readable(dir, raw_desc);
    if looks_like_key(&description) {
        description = String::new();
    }
    Some(PackInfo { uuid, version, name, description, behavior, deps, dir: dir.to_path_buf() })
}

/// A name with words like "BP", "[RP]" or "Behavior Pack" taken off, to match the two halves of one add-on.
fn base_name(name: &str) -> String {
    let lower = name.to_lowercase();
    let words: Vec<String> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()) && !["b", "r", "v", "bp", "rp", "behavior", "behaviour", "resource", "resources", "pack", "packs"].contains(w))
        .map(String::from)
        .collect();
    words.join(" ")
}

/// Take "BP", "[RP]", "Behavior Pack" and the like off the end of a name shown for a whole add-on.
fn tidy_group_name(name: &str) -> String {
    // Brackets that hold only a version and a BP/RP mark, like "[1.0.9 B]" or "(Behavior)".
    let mut n = String::new();
    let mut rest = name;
    while let Some(start) = rest.find(['[', '(']) {
        let close = if rest[start..].starts_with('[') { ']' } else { ')' };
        let Some(len) = rest[start..].find(close) else { break };
        let inner = &rest[start + 1..start + len];
        n.push_str(&rest[..start]);
        if !is_mark(inner) {
            n.push_str(&rest[start..=start + len]);
        }
        rest = &rest[start + len + 1..];
    }
    n.push_str(rest);
    let mut n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let before = n.clone();
        for suffix in ["[BP]", "[RP]", "(BP)", "(RP)", " BP", " RP", " Behavior Pack", " Behaviour Pack", " Resource Pack", " Behavior", " Behaviour", " Resources", " Resource", "-BP", "-RP", "_BP", "_RP"] {
            if n.len() > suffix.len() && n.to_lowercase().ends_with(&suffix.to_lowercase()) {
                n.truncate(n.len() - suffix.len());
                n = n.trim_end_matches([' ', '-', '_', '|']).to_string();
            }
        }
        // A version at the end, shown as its own tag.
        if let Some((head, last)) = n.rsplit_once(' ') {
            if is_version(last) && !head.trim().is_empty() {
                n = head.trim_end_matches([' ', '-', '_', '|']).to_string();
            }
        }
        if n == before {
            break;
        }
    }
    if n.is_empty() { name.to_string() } else { n }
}

fn is_version(w: &str) -> bool {
    let w = w.trim_start_matches(['v', 'V']);
    w.contains('.') && w.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// True for "1.0.9 B", "BP", "Behavior", "v2 RP" and the like.
fn is_mark(inner: &str) -> bool {
    let words: Vec<String> = inner.split(|c: char| c.is_whitespace() || c == ',' || c == '|').filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect();
    !words.is_empty()
        && words.iter().all(|w| is_version(w) || w.chars().all(|c| c.is_ascii_digit()) || ["b", "r", "bp", "rp", "behavior", "behaviour", "resource", "resources", "pack", "addon", "add-on"].contains(&w.as_str()))
}

fn version_text(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("."),
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

/// The add-ons turned on for the world, with the behavior and resource halves of one add-on together.
pub fn installed_addons(server_dir: &Path) -> Vec<Value> {
    let enabled = list_bedrock_packs(server_dir);
    let infos: Vec<PackInfo> = enabled
        .iter()
        .filter_map(|p| pack_info(&server_dir.join(if p.behavior { "behavior_packs" } else { "resource_packs" }).join(&p.folder), p.behavior))
        .collect();
    let mut used = vec![false; infos.len()];
    let mut out = Vec::new();
    for i in 0..infos.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut group = vec![i];
        // Its other half: a pack it depends on, one that depends on it, or one with the same name.
        let partner = (0..infos.len()).find(|&j| {
            !used[j] && infos[j].behavior != infos[i].behavior && (infos[i].deps.contains(&infos[j].uuid) || infos[j].deps.contains(&infos[i].uuid))
        }).or_else(|| (0..infos.len()).find(|&j| !used[j] && infos[j].behavior != infos[i].behavior && !base_name(&infos[i].name).is_empty() && base_name(&infos[j].name) == base_name(&infos[i].name)));
        if let Some(j) = partner {
            used[j] = true;
            group.push(j);
        }
        group.sort_by_key(|&k| !infos[k].behavior);
        let main = &infos[group[0]];
        let name = tidy_group_name(&main.name);
        let description = group.iter().map(|&k| infos[k].description.clone()).find(|d| !d.is_empty()).unwrap_or_default();
        let icon = group.iter().map(|&k| &infos[k]).find(|p| p.dir.join("pack_icon.png").exists()).map(|p| p.uuid.clone());
        let parts: Vec<&str> = group.iter().map(|&k| if infos[k].behavior { "Behavior" } else { "Resource" }).collect();
        out.push(json!({
            "id": group.iter().map(|&k| infos[k].uuid.clone()).collect::<Vec<_>>().join(","),
            "name": if name.is_empty() { "Unnamed pack".to_string() } else { name },
            "description": description,
            "version": version_text(&main.version),
            "parts": parts,
            "icon": icon,
        }));
    }
    out
}

/// Packs turned on for the world, with names read from their manifests.
pub fn list_bedrock_packs(server_dir: &Path) -> Vec<InstalledPack> {
    let mut known: Vec<InstalledPack> = Vec::new();
    for (folder, behavior) in [("behavior_packs", true), ("resource_packs", false)] {
        let Ok(rd) = std::fs::read_dir(server_dir.join(folder)) else { continue };
        for e in rd.flatten() {
            if let Ok(b) = std::fs::read(e.path().join("manifest.json")) {
                if let Some((uuid, version, name, _)) = parse_manifest(&b) {
                    known.push(InstalledPack { uuid, version, name, behavior, folder: e.file_name().to_string_lossy().into() });
                }
            }
        }
    }
    let world = world_dir(server_dir);
    let mut out = Vec::new();
    for (file, behavior) in [("world_behavior_packs.json", true), ("world_resource_packs.json", false)] {
        let arr: Vec<Value> = std::fs::read_to_string(world.join(file)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        for e in arr {
            let id = e["pack_id"].as_str().unwrap_or_default();
            if let Some(k) = known.iter().find(|k| k.uuid == id && k.behavior == behavior) {
                out.push(k.clone());
            }
        }
    }
    out
}

pub fn remove_bedrock_pack(server_dir: &Path, uuid: &str) -> Result<()> {
    let world = world_dir(server_dir);
    for file in ["world_behavior_packs.json", "world_resource_packs.json"] {
        let p = world.join(file);
        if let Ok(t) = std::fs::read_to_string(&p) {
            let mut arr: Vec<Value> = serde_json::from_str(&t).unwrap_or_default();
            arr.retain(|e| e["pack_id"] != uuid);
            std::fs::write(&p, serde_json::to_string_pretty(&arr)?)?;
        }
    }
    for pack in list_all_pack_folders(server_dir) {
        if pack.0 == uuid {
            std::fs::remove_dir_all(pack.1)?;
        }
    }
    Ok(())
}

fn list_all_pack_folders(server_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for folder in ["behavior_packs", "resource_packs"] {
        let Ok(rd) = std::fs::read_dir(server_dir.join(folder)) else { continue };
        for e in rd.flatten() {
            if let Ok(b) = std::fs::read(e.path().join("manifest.json")) {
                if let Some((uuid, ..)) = parse_manifest(&b) {
                    out.push((uuid, e.path()));
                }
            }
        }
    }
    out
}

/// The release asset to install from a GitHub "latest release" answer.
pub fn pick_release_asset(release: &Value) -> Option<(String, String)> {
    let assets = release["assets"].as_array()?;
    for ext in [".mcaddon", ".mcpack", ".zip"] {
        if let Some(a) = assets.iter().find(|a| a["name"].as_str().map(|n| n.to_lowercase().ends_with(ext)).unwrap_or(false)) {
            return Some((a["browser_download_url"].as_str()?.to_string(), a["name"].as_str()?.to_string()));
        }
    }
    None
}

pub struct Installed {
    pub names: Vec<String>,
    pub hint: String,
}

const RESTART: &str = "Restart the server to load it.";

/// Put a downloaded add-on file where it belongs on the server.
pub fn install_file(dir: &Path, edition: Edition, flavor: &str, kind: &str, name: &str, bytes: &[u8]) -> Result<Installed> {
    let fname = safe_file_name(name).ok_or("Bad file name")?;
    let lower = fname.to_lowercase();
    match edition {
        Edition::Bot => Err("Bots don't take add-ons".into()),
        Edition::Java => {
            let target = if lower.ends_with(".jar") && kind != "datapack" {
                java_target_dir(dir, jar_kind(flavor))
            } else if lower.ends_with(".zip") {
                java_target_dir(dir, "datapack")
            } else {
                return Err(format!("{fname} isn't a .jar plugin or mod, or a .zip data pack").into());
            };
            std::fs::create_dir_all(&target)?;
            std::fs::write(target.join(&fname), bytes)?;
            Ok(Installed { names: vec![fname], hint: RESTART.into() })
        }
        Edition::Bedrock => {
            if lower.ends_with(".mcworld") || (kind == "map" && is_world_zip(bytes)) {
                let world = install_bedrock_world(dir, &fname, bytes)?;
                let hint = format!("The world was saved as \"{world}\". To play it, set level-name to {world} in Config and restart.");
                return Ok(Installed { names: vec![world], hint });
            }
            let packs = install_bedrock_packs(dir, bytes)?;
            Ok(Installed { names: packs.into_iter().map(|p| p.name).collect(), hint: RESTART.into() })
        }
    }
}

fn is_world_zip(bytes: &[u8]) -> bool {
    zip::ZipArchive::new(Cursor::new(bytes))
        .map(|mut z| (0..z.len()).any(|i| z.by_index(i).map(|e| e.name().ends_with("level.dat")).unwrap_or(false)))
        .unwrap_or(false)
}

/// Unpack a Bedrock world (.mcworld) into its own folder under worlds/. Returns the folder name.
pub fn install_bedrock_world(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
    let names: Vec<String> = (0..zip.len()).filter_map(|i| zip.by_index(i).ok().and_then(|e| e.enclosed_name().map(|p| p.to_string_lossy().replace('\\', "/")))).collect();
    let level = names.iter().filter(|n| n.ends_with("level.dat")).min_by_key(|n| n.len()).ok_or("That file has no world in it (no level.dat)")?;
    let prefix = level.trim_end_matches("level.dat").to_string();
    let stem = Path::new(file_name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "world".into());
    let base = clean_name(&stem);
    let worlds = dir.join("worlds");
    let mut folder = base.clone();
    let mut n = 2;
    while worlds.join(&folder).exists() {
        folder = format!("{base}_{n}");
        n += 1;
    }
    let target = worlds.join(&folder);
    std::fs::create_dir_all(&target)?;
    for name in names.iter().filter(|x| x.starts_with(prefix.as_str()) && !x.ends_with('/')) {
        let dest = target.join(&name[prefix.len()..]);
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut buf = Vec::new();
        zip.by_name(name)?.read_to_end(&mut buf)?;
        std::fs::write(dest, buf)?;
    }
    Ok(folder)
}

// ---------- HTTP handlers ----------

/// Where add-ons can come from for this server, and which kinds each offers.
pub async fn sources(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let cf_access = crate::curseforge::access(&st);
    let cf_ready = cf_access.is_some();
    let cf_proxy = matches!(cf_access, Some(crate::curseforge::Access::Proxy(_)));
    let cf_kinds: Vec<Value> = crate::curseforge::kinds_for(&cfg).iter().map(|(k, label, _)| json!({ "id": k, "label": label })).collect();
    let mut out = Vec::new();
    match cfg.edition {
        Edition::Bot => {}
        Edition::Java if cfg.flavor == "waterdogpe" => {
            out.push(json!({ "id": "cloudburst", "label": "CloudburstMC", "ready": true, "external": true, "kinds": [{ "id": "plugin", "label": "WaterdogPE plugins" }] }));
        }
        Edition::Java => {
            let kinds: Vec<Value> = java_kinds(&cfg.flavor).into_iter().map(|(k, l)| json!({ "id": k, "label": l })).collect();
            if !kinds.is_empty() {
                out.push(json!({ "id": "modrinth", "label": "Modrinth", "ready": true, "kinds": kinds }));
            }
        }
        Edition::Bedrock if php_api(&cfg.flavor).is_some() => {
            let label = format!("Plugins for {}", if cfg.flavor == "pocketmine" { "PocketMine" } else { "BetterAltay" });
            out.push(json!({ "id": "poggit", "label": "Poggit", "ready": true, "kinds": [{ "id": "plugin", "label": label }] }));
        }
        Edition::Bedrock => {
            out.push(json!({ "id": "catalog", "label": "Rusty Panel catalog", "ready": true, "kinds": [{ "id": "addon", "label": "Add-ons" }] }));
            out.push(json!({ "id": "vatonage", "label": "Vatonage", "ready": true, "external": true, "kinds": [{ "id": "addon", "label": "Add-ons and modpacks" }] }));
        }
    }
    if !cf_kinds.is_empty() && php_api(&cfg.flavor).is_none() {
        let cf = json!({ "id": "curseforge", "label": "CurseForge", "ready": cf_ready, "proxy": cf_proxy, "kinds": cf_kinds });
        // Bedrock servers open the store on CurseForge; Java servers on Modrinth.
        if cfg.edition == Edition::Bedrock { out.insert(0, cf) } else { out.push(cf) }
    }
    Ok(Json(json!({ "sources": out })))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    source: String,
    #[serde(default)]
    q: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    offset: u32,
}

pub async fn search(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Query(q): Query<SearchQuery>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if q.source == "curseforge" {
        return Ok(Json(crate::curseforge::search(&st, &cfg, &q.q, &q.kind, q.offset).await?));
    }
    if q.source == "poggit" {
        return Ok(Json(crate::poggit::search(&st.http, &q.q, q.offset, php_api(&cfg.flavor).unwrap_or(5)).await?));
    }
    if q.source == "cloudburst" {
        return Ok(Json(crate::proxy::search_plugins(&st.http, &q.q, q.offset).await?));
    }
    if q.source == "vatonage" {
        return Ok(Json(crate::vatonage::search(&st.http, &q.q, q.offset).await?));
    }
    match cfg.edition {
        Edition::Bot => Err(AppError::bad("Bots don't take add-ons")),
        Edition::Java => {
            let url = modrinth_search_url(&q.q, &q.kind, &cfg, q.offset);
            let v: Value = st.http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(upstream("Modrinth"))?.json().await.map_err(upstream("Modrinth"))?;
            Ok(Json(json!({ "items": parse_modrinth_hits(&v), "total": v["total_hits"] })))
        }
        Edition::Bedrock => {
            let needle = q.q.to_lowercase();
            let items: Vec<Value> = st
                .store
                .read(|d| d.settings.bedrock_catalog.clone())
                .into_iter()
                .filter(|c| needle.is_empty() || c.name.to_lowercase().contains(&needle) || c.description.to_lowercase().contains(&needle))
                .map(|c| json!({ "id": c.repo, "title": c.name, "description": c.description, "author": c.repo.split('/').next().unwrap_or(""), "icon": null, "downloads": 0, "source": "github", "url": format!("https://github.com/{}", c.repo) }))
                .collect();
            let total = items.len();
            Ok(Json(json!({ "items": items, "total": total })))
        }
    }
}

#[derive(Deserialize)]
pub struct InstallBody {
    id: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    source: String,
}

pub async fn install(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<InstallBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    let rt = st.manager.get(&cfg);
    if b.source == "poggit" {
        let Some(api) = php_api(&cfg.flavor) else {
            return Err(AppError::bad("Poggit plugins are for PocketMine and BetterAltay servers"));
        };
        let (name, bytes) = crate::poggit::download(&st.http, &b.id, api).await?;
        let target = dir.join("plugins");
        std::fs::create_dir_all(&target)?;
        std::fs::write(target.join(&name), &bytes)?;
        rt.push(format!("[Rusty Panel] Installed {name} from Poggit. Restart the server to load it."));
        return Ok(Json(json!({ "installed": [name], "hint": "Restart the server to load it." })));
    }
    if b.source == "curseforge" {
        let (bytes, name) = crate::curseforge::download(&st, &cfg, &b.id, &b.kind).await?;
        let d = dir.clone();
        let edition = cfg.edition;
        let kind = b.kind.clone();
        let flavor = cfg.flavor.clone();
        let installed = tokio::task::spawn_blocking(move || install_file(&d, edition, &flavor, &kind, &name, &bytes)).await?.map_err(|e| AppError::bad(e.to_string()))?;
        rt.push(format!("[Rusty Panel] Installed {} from CurseForge. {}", installed.names.join(", "), installed.hint));
        return Ok(Json(json!({ "installed": installed.names, "hint": installed.hint })));
    }
    match cfg.edition {
        Edition::Bot => Err(AppError::bad("Bots don't take add-ons")),
        Edition::Java => {
            if !b.id.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(AppError::bad("That isn't a Modrinth project"));
            }
            let mut url = format!("{}/project/{}/version?", modrinth(), b.id);
            let loaders: Vec<&str> = if b.kind == "datapack" { vec!["datapack"] } else { loaders_for(&cfg.flavor) };
            let kind = if b.kind == "datapack" { "datapack" } else { jar_kind(&cfg.flavor) };
            if !loaders.is_empty() {
                url.push_str(&format!("loaders={}&", urlencoding::encode(&serde_json::to_string(&loaders)?)));
            }
            if !cfg.version.is_empty() && cfg.version != "latest" {
                url.push_str(&format!("game_versions={}", urlencoding::encode(&serde_json::to_string(&[&cfg.version])?)));
            }
            let versions: Value = st.http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(upstream("Modrinth"))?.json().await.map_err(upstream("Modrinth"))?;
            let (file_url, filename) = pick_modrinth_file(&versions).ok_or_else(|| AppError::bad(format!("No version of that fits {} {}", cfg.flavor, cfg.version)))?;
            let filename = safe_file_name(&filename).ok_or_else(|| AppError::bad("Bad file name"))?;
            let target = java_target_dir(&dir, kind);
            std::fs::create_dir_all(&target)?;
            let bytes = st.http.get(&file_url).send().await.and_then(|r| r.error_for_status()).map_err(upstream("Modrinth"))?.bytes().await.map_err(upstream("Modrinth"))?;
            std::fs::write(target.join(&filename), &bytes)?;
            rt.push(format!("[Rusty Panel] Installed {filename}. Restart the server to load it."));
            Ok(Json(json!({ "installed": [filename] })))
        }
        Edition::Bedrock => {
            let entry: CatalogEntry = st
                .store
                .read(|d| d.settings.bedrock_catalog.iter().find(|c| c.repo == b.id).cloned())
                .ok_or_else(|| AppError::bad("That add-on isn't in the catalog"))?;
            let release: Value = st
                .http
                .get(format!("{}/repos/{}/releases/latest", github_api(), entry.repo))
                .header("Accept", "application/vnd.github+json")
                .send()
                .await
                .map_err(upstream("GitHub"))?
                .error_for_status()
                .map_err(|_| AppError::bad(format!("Couldn't read the newest release of {}. Is the repo public with a release?", entry.repo)))?
                .json()
                .await
                .map_err(upstream("GitHub"))?;
            let (url, name) = pick_release_asset(&release).ok_or_else(|| AppError::bad("The newest release has no .mcaddon or .mcpack file"))?;
            let bytes = st.http.get(&url).send().await.and_then(|r| r.error_for_status()).map_err(upstream("GitHub"))?.bytes().await.map_err(upstream("GitHub"))?;
            let d = dir.clone();
            let packs = tokio::task::spawn_blocking(move || install_bedrock_packs(&d, &bytes)).await?.map_err(|e| AppError::bad(e.to_string()))?;
            rt.push(format!("[Rusty Panel] Installed {name}: {}. Restart the server to load it.", packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")));
            Ok(Json(json!({ "installed": packs.iter().map(|p| &p.name).collect::<Vec<_>>() })))
        }
    }
}

pub async fn upload(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, mp: Multipart) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    let rt = st.manager.get(&cfg);
    let staging = st.data_dir.join("tmp").join(uuid::Uuid::new_v4().to_string());
    let saved = crate::files::save_multipart(&staging, mp).await?;
    let mut names = Vec::new();
    let result: ApiResult<()> = async {
        for f in &saved {
            let fname = f.file_name().unwrap().to_string_lossy().to_string();
            let lower = fname.to_lowercase();
            match cfg.edition {
                Edition::Java if lower.ends_with(".jar") => {
                    let t = java_target_dir(&dir, jar_kind(&cfg.flavor));
                    std::fs::create_dir_all(&t)?;
                    std::fs::copy(f, t.join(&fname))?;
                    names.push(fname);
                }
                Edition::Java if lower.ends_with(".zip") => {
                    let t = java_target_dir(&dir, "datapack");
                    std::fs::create_dir_all(&t)?;
                    std::fs::copy(f, t.join(&fname))?;
                    names.push(fname);
                }
                Edition::Bedrock if php_api(&cfg.flavor).is_some() && lower.ends_with(".phar") => {
                    let t = dir.join("plugins");
                    std::fs::create_dir_all(&t)?;
                    std::fs::copy(f, t.join(&fname))?;
                    names.push(fname);
                }
                Edition::Bedrock if php_api(&cfg.flavor).is_some() => {
                    return Err(AppError::bad("PocketMine and BetterAltay take plugins as .phar files"));
                }
                Edition::Bedrock if lower.ends_with(".mcaddon") || lower.ends_with(".mcpack") || lower.ends_with(".zip") => {
                    let bytes = std::fs::read(f)?;
                    let d = dir.clone();
                    let packs = tokio::task::spawn_blocking(move || install_bedrock_packs(&d, &bytes)).await?.map_err(|e| AppError::bad(e.to_string()))?;
                    names.extend(packs.into_iter().map(|p| p.name));
                }
                _ => return Err(AppError::bad(format!("{fname}: Java servers take .jar plugins or .zip data packs, Bedrock servers take .mcaddon or .mcpack files"))),
            }
        }
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    rt.push(format!("[Rusty Panel] Installed {}. Restart the server to load it.", names.join(", ")));
    Ok(Json(json!({ "installed": names })))
}

pub async fn installed(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    let items: Vec<Value> = match cfg.edition {
        Edition::Bot => vec![],
        Edition::Bedrock if php_api(&cfg.flavor).is_some() => {
            let mut v = Vec::new();
            if let Ok(rd) = std::fs::read_dir(dir.join("plugins")) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.ends_with(".phar") {
                        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                        v.push(json!({ "id": format!("phar:{n}"), "name": n.trim_end_matches(".phar").replace(['_', '-'], " "), "file": n, "kind": "plugin", "parts": ["Plugin"], "size": size }));
                    }
                }
            }
            v
        }
        Edition::Java => {
            let mut v = Vec::new();
            for (kind, d) in [("plugin", dir.join("plugins")), ("mod", dir.join("mods")), ("datapack", java_target_dir(&dir, "datapack"))] {
                if let Ok(rd) = std::fs::read_dir(&d) {
                    for e in rd.flatten() {
                        let n = e.file_name().to_string_lossy().to_string();
                        if (kind != "datapack" && n.ends_with(".jar")) || (kind == "datapack" && (n.ends_with(".zip") || e.path().is_dir())) {
                            let shown = n.trim_end_matches(".jar").trim_end_matches(".zip").replace(['_', '-'], " ");
                            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                            v.push(json!({ "id": format!("{kind}:{n}"), "name": shown, "file": n, "kind": kind, "parts": [match kind { "plugin" => "Plugin", "mod" => "Mod", _ => "Data pack" }], "size": size }));
                        }
                    }
                }
            }
            v
        }
        Edition::Bedrock => installed_addons(&dir),
    };
    Ok(Json(json!({ "items": items })))
}

/// A Bedrock pack's icon (pack_icon.png), for the Installed list.
pub async fn icon(State(st): State<AppState>, user: AuthUser, AxPath((id, uuid)): AxPath<(String, String)>) -> ApiResult<axum::response::Response> {
    use axum::response::IntoResponse;
    user.require_server(&id)?;
    let dir = st.server_dir(&id);
    let folder = list_all_pack_folders(&dir).into_iter().find(|(u, p)| u == &uuid && p.join("pack_icon.png").exists()).map(|(_, p)| p).ok_or_else(|| AppError::not_found("No icon"))?;
    let path = folder.join("pack_icon.png");
    if std::fs::metadata(&path).map(|m| m.len() > 4_000_000).unwrap_or(true) {
        return Err(AppError::not_found("No icon"));
    }
    let bytes = std::fs::read(path)?;
    Ok(([(axum::http::header::CONTENT_TYPE, "image/png"), (axum::http::header::CACHE_CONTROL, "private, max-age=3600")], bytes).into_response())
}

#[derive(Deserialize)]
pub struct RemoveBody {
    /// One add-on (a Bedrock add-on's packs joined with commas).
    #[serde(default)]
    id: String,
    /// Several add-ons at once.
    #[serde(default)]
    ids: Vec<String>,
}

pub async fn remove(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<RemoveBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    let mut all = b.ids.clone();
    if !b.id.is_empty() {
        all.push(b.id.clone());
    }
    if all.is_empty() {
        return Err(AppError::bad("Pick at least one add-on"));
    }
    let mut removed = 0;
    for one in &all {
        match cfg.edition {
            Edition::Bot => return Err(AppError::bad("Bots don't take add-ons")),
            Edition::Java => {
                let (kind, name) = one.split_once(':').ok_or_else(|| AppError::bad("Bad add-on id"))?;
                let name = safe_file_name(name).ok_or_else(|| AppError::bad("Bad add-on id"))?;
                let p = java_target_dir(&dir, if kind == "datapack" || kind == "mod" { kind } else { "plugin" }).join(name);
                if p.is_dir() { std::fs::remove_dir_all(p)? } else { std::fs::remove_file(p).map_err(|_| AppError::not_found("Not installed"))? }
            }
            Edition::Bedrock if php_api(&cfg.flavor).is_some() => {
                let name = one.strip_prefix("phar:").and_then(safe_file_name).filter(|n| n.ends_with(".phar")).ok_or_else(|| AppError::bad("Bad add-on id"))?;
                std::fs::remove_file(dir.join("plugins").join(name)).map_err(|_| AppError::not_found("Not installed"))?;
            }
            Edition::Bedrock => {
                for uuid in one.split(',').map(str::trim).filter(|u| !u.is_empty()) {
                    remove_bedrock_pack(&dir, uuid).map_err(|e| AppError::bad(e.to_string()))?;
                }
            }
        }
        removed += 1;
    }
    Ok(Json(json!({ "ok": true, "removed": removed })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn pack_zip(prefix: &str, uuid: &str, kind: &str, name: &str) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        w.start_file(format!("{prefix}manifest.json"), o).unwrap();
        let m = json!({"format_version":2,"header":{"name":name,"uuid":uuid,"version":[1,2,3]},"modules":[{"type":kind,"uuid":"m-1","version":[1,0,0]}]});
        w.write_all(m.to_string().as_bytes()).unwrap();
        w.start_file(format!("{prefix}entities/car.json"), o).unwrap();
        w.write_all(b"{}").unwrap();
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn installs_mcaddon_with_two_packs() {
        let bp = pack_zip("", "aaaaaaaa-1111-2222-3333-444444444444", "data", "§aCars BP");
        let rp = pack_zip("Cars RP/", "bbbbbbbb-1111-2222-3333-444444444444", "resources", "Cars RP");
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("Cars_BP.mcpack", o).unwrap();
        w.write_all(&bp).unwrap();
        w.start_file("Cars_RP.mcpack", o).unwrap();
        w.write_all(&rp).unwrap();
        let addon = w.finish().unwrap().into_inner();

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("server.properties"), "level-name=My World\n").unwrap();
        let packs = install_bedrock_packs(dir.path(), &addon).unwrap();
        assert_eq!(packs.len(), 2);
        assert!(dir.path().join("behavior_packs/Cars_BP_aaaaaaaa/entities/car.json").exists());
        assert!(dir.path().join("resource_packs/Cars_RP_bbbbbbbb/manifest.json").exists());
        let wb: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("worlds/My World/world_behavior_packs.json")).unwrap()).unwrap();
        assert_eq!(wb[0]["pack_id"], "aaaaaaaa-1111-2222-3333-444444444444");
        assert_eq!(wb[0]["version"], json!([1, 2, 3]));

        // Installing again replaces rather than duplicates.
        install_bedrock_packs(dir.path(), &addon).unwrap();
        let listed = list_bedrock_packs(dir.path());
        assert_eq!(listed.len(), 2);

        remove_bedrock_pack(dir.path(), "aaaaaaaa-1111-2222-3333-444444444444").unwrap();
        assert_eq!(list_bedrock_packs(dir.path()).len(), 1);
        assert!(!dir.path().join("behavior_packs/Cars_BP_aaaaaaaa").exists());
    }

    #[test]
    fn modrinth_parsing() {
        let v = json!({"hits":[{"project_id":"abc","slug":"worldedit","title":"WorldEdit","description":"Edit","author":"enginehub","icon_url":"","downloads":5}],"total_hits":1});
        let h = parse_modrinth_hits(&v);
        assert_eq!(h[0].title, "WorldEdit");
        assert!(h[0].icon.is_none());
        let vers = json!([{"files":[{"url":"https://cdn/x-src.jar","filename":"x-src.jar","primary":false},{"url":"https://cdn/x.jar","filename":"x.jar","primary":true}]}]);
        assert_eq!(pick_modrinth_file(&vers).unwrap().1, "x.jar");
        let cfg = ServerConfig::new("s".into(), Edition::Java, "paper".into(), "1.21.4".into(), 25565, 2048);
        let url = modrinth_search_url("world edit", "plugin", &cfg, 0);
        assert!(url.contains("query=world%20edit"));
        assert!(url.contains("versions%3A1.21.4"));
    }

    #[test]
    fn installs_world_and_java_files() {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("Sky Island/level.dat", o).unwrap();
        w.write_all(b"dat").unwrap();
        w.start_file("Sky Island/db/CURRENT", o).unwrap();
        w.write_all(b"x").unwrap();
        let world = w.finish().unwrap().into_inner();
        let dir = tempfile::tempdir().unwrap();
        let r = install_file(dir.path(), Edition::Bedrock, "bedrock", "map", "Sky Island.mcworld", &world).unwrap();
        assert_eq!(r.names, vec!["Sky_Island"]);
        assert!(dir.path().join("worlds/Sky_Island/db/CURRENT").exists());
        let r2 = install_file(dir.path(), Edition::Bedrock, "bedrock", "map", "Sky Island.mcworld", &world).unwrap();
        assert_eq!(r2.names, vec!["Sky_Island_2"]);
        install_file(dir.path(), Edition::Java, "paper", "plugin", "Cool.jar", b"jar").unwrap();
        install_file(dir.path(), Edition::Java, "fabric", "mod", "Sodium.jar", b"jar").unwrap();
        assert!(dir.path().join("mods/Sodium.jar").exists());
        assert!(dir.path().join("plugins/Cool.jar").exists());
        install_file(dir.path(), Edition::Java, "paper", "datapack", "pack.zip", b"zip").unwrap();
        assert!(dir.path().join("world/datapacks/pack.zip").exists());
        assert!(install_file(dir.path(), Edition::Java, "paper", "plugin", "x.exe", b"").is_err());
        assert!(install_file(dir.path(), Edition::Java, "paper", "plugin", "../evil.jar", b"").map(|r| r.names == vec!["evil.jar"]).unwrap());
    }

    #[test]
    fn release_asset_prefers_mcaddon() {
        let r = json!({"assets":[{"name":"source.zip","browser_download_url":"https://x/s.zip"},{"name":"MyAddon_V1.2.mcaddon","browser_download_url":"https://x/v.mcaddon"}]});
        assert_eq!(pick_release_asset(&r).unwrap().0, "https://x/v.mcaddon");
    }
}

#[cfg(test)]
mod tidy_tests {
    use super::*;
    use std::io::Write;

    fn write_pack(dir: &Path, uuid: &str, kind: &str, name: &str, deps: &[&str], lang: Option<&str>) {
        std::fs::create_dir_all(dir.join("texts")).unwrap();
        let m = json!({"format_version":2,"header":{"name":name,"description":"pack.description","uuid":uuid,"version":[1,2,10]},"modules":[{"type":kind,"uuid":format!("{uuid}-m"),"version":[1,0,0]}],"dependencies": deps.iter().map(|d| json!({"uuid": d, "version":[1,0,0]})).collect::<Vec<_>>()});
        std::fs::write(dir.join("manifest.json"), m.to_string()).unwrap();
        if let Some(l) = lang {
            std::fs::File::create(dir.join("texts/en_US.lang")).unwrap().write_all(l.as_bytes()).unwrap();
        }
    }

    #[test]
    fn names_and_groups() {
        assert_eq!(strip_codes("§bAdmin§d+§r §7v3.0.0 §8[BP]"), "Admin+ v3.0.0 [BP]");
        assert_eq!(tidy_group_name("Admin+ v3.0.0 [BP]"), "Admin+");
        assert_eq!(tidy_group_name("Cars Behavior Pack"), "Cars");
        assert_eq!(tidy_group_name(&strip_codes("§6[§b1.0.9 B§6] §dAlylica's Myths & Magic")), "Alylica's Myths & Magic");
        assert_eq!(tidy_group_name("OP Guns v4.0.2 (Behavior)"), "OP Guns");
        assert_eq!(tidy_group_name(&strip_codes("§l§aRanzie's §4Rise & Survive 1.2.0")), "Ranzie's Rise & Survive");
        assert_eq!(tidy_group_name("Visual Effects for Rise&Survive 1.2 (Might cause lag)"), "Visual Effects for Rise&Survive 1.2 (Might cause lag)");
        assert_eq!(base_name("[1.0.9 B] Alylica's Myths & Magic"), base_name("[1.0.9 R] Alylica's Myths & Magic"));
        let d = tempfile::tempdir().unwrap();
        let s = d.path();
        std::fs::write(s.join("server.properties"), "level-name=W\n").unwrap();
        write_pack(&s.join("behavior_packs/a"), "aaaa", "data", "pack.name", &["bbbb"], Some("pack.name=Ore Boost\t#\npack.description=More ores\n"));
        write_pack(&s.join("resource_packs/b"), "bbbb", "resources", "pack.name", &[], Some("pack.name=Ore Boost RP\n"));
        write_pack(&s.join("behavior_packs/c"), "cccc", "data", "§bTrains §7[BP]", &[], None);
        write_pack(&s.join("resource_packs/d"), "dddd", "resources", "Trains [RP]", &[], None);
        write_pack(&s.join("behavior_packs/Lonely_Mod-BP"), "eeee", "data", "pack.name", &[], None);
        std::fs::write(s.join("behavior_packs/c/pack_icon.png"), b"png").unwrap();
        std::fs::create_dir_all(s.join("worlds/W")).unwrap();
        std::fs::write(s.join("worlds/W/world_behavior_packs.json"), r#"[{"pack_id":"aaaa","version":[1,2,10]},{"pack_id":"cccc","version":[1,2,10]},{"pack_id":"eeee","version":[1,2,10]}]"#).unwrap();
        std::fs::write(s.join("worlds/W/world_resource_packs.json"), r#"[{"pack_id":"bbbb","version":[1,2,10]},{"pack_id":"dddd","version":[1,2,10]}]"#).unwrap();
        let items = installed_addons(s);
        assert_eq!(items.len(), 3, "{items:?}");
        assert_eq!(items[0]["name"], "Ore Boost");
        assert_eq!(items[0]["description"], "More ores");
        assert_eq!(items[0]["id"], "aaaa,bbbb");
        assert_eq!(items[0]["version"], "1.2.10");
        assert_eq!(items[1]["name"], "Trains");
        assert_eq!(items[1]["id"], "cccc,dddd");
        assert_eq!(items[1]["icon"], "cccc");
        assert_eq!(items[2]["parts"], json!(["Behavior"]));
        assert_eq!(items[2]["name"], "Lonely Mod");
        assert_eq!(items[2]["description"], "");
    }
}
