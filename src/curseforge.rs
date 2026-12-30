//! CurseForge (api.curseforge.com) for the add-on store, for Java and Bedrock.
//! CurseForge needs an API key, which the admin adds in Panel settings.

use crate::error::{ApiResult, AppError};
use crate::store::{Edition, ServerConfig};
use crate::AppState;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

pub fn base() -> String {
    std::env::var("CURSEFORGE_API_URL").unwrap_or_else(|_| "https://api.curseforge.com".into())
}

/// How the panel reaches CurseForge: straight with the admin's own key, or through a public proxy without one.
#[derive(Clone)]
pub enum Access {
    Key(String),
    Proxy(String),
}

impl Access {
    fn url(&self) -> String {
        match self {
            Access::Key(_) => base(),
            Access::Proxy(p) => p.trim_end_matches('/').to_string(),
        }
    }
    fn key(&self) -> Option<&str> {
        match self {
            Access::Key(k) => Some(k),
            Access::Proxy(_) => None,
        }
    }
}

/// The admin's key if there is one, otherwise the proxy from Panel settings (if any).
pub fn access(st: &AppState) -> Option<Access> {
    if let Some(k) = api_key(st) {
        return Some(Access::Key(k));
    }
    let p = st.store.read(|d| d.settings.curseforge_proxy.clone());
    let p = p.trim();
    if p.is_empty() { None } else { Some(Access::Proxy(p.to_string())) }
}

/// Known game ids, used if the games list can't be read.
const JAVA_GAME_ID: i64 = 432;
const BEDROCK_GAME_ID: i64 = 78022;

/// Store kinds and the CurseForge class names that match them.
type Kind = (&'static str, &'static str, &'static [&'static str]);
const PLUGIN: Kind = ("plugin", "Plugins", &["bukkit plugins", "plugins"]);
const DATAPACK: Kind = ("datapack", "Data packs", &["data packs", "datapacks"]);
const MOD: Kind = ("mod", "Mods", &["mods"]);

/// CurseForge kinds for a server, by its type.
pub fn kinds_for(cfg: &ServerConfig) -> Vec<Kind> {
    use crate::flavors::Addons;
    match cfg.edition {
        Edition::Bot => vec![],
        Edition::Bedrock => kinds(Edition::Bedrock).to_vec(),
        Edition::Java => match crate::flavors::addons(&cfg.flavor) {
            Addons::Plugins => vec![PLUGIN, DATAPACK],
            Addons::Mods => vec![MOD, DATAPACK],
            Addons::Vanilla => vec![DATAPACK],
            Addons::Proxy | Addons::None => vec![],
        },
    }
}

pub fn kinds(edition: Edition) -> &'static [Kind] {
    match edition {
        Edition::Bot => &[],
        Edition::Java => &[PLUGIN, DATAPACK, MOD],
        Edition::Bedrock => &[
            ("addon", "Add-ons", &["addons", "add-ons"]),
            ("texture", "Texture packs", &["texture packs", "resource packs"]),
            ("map", "Maps", &["maps", "worlds"]),
        ],
    }
}

#[derive(Default)]
pub struct Cache {
    /// edition -> (game id, class name (lowercase) -> class id)
    classes: Mutex<HashMap<&'static str, (i64, HashMap<String, i64>)>>,
}

pub fn api_key(st: &AppState) -> Option<String> {
    let k = st.store.read(|d| d.settings.curseforge_api_key.clone());
    let k = if k.trim().is_empty() { std::env::var("CURSEFORGE_API_KEY").unwrap_or_default() } else { k };
    let k = k.trim().to_string();
    if k.is_empty() { None } else { Some(k) }
}

async fn get(st: &AppState, acc: &Access, path_and_query: &str) -> ApiResult<Value> {
    let mut req = st.http.get(format!("{}{}", acc.url(), path_and_query)).header("Accept", "application/json").timeout(Duration::from_secs(30));
    if let Some(k) = acc.key() {
        req = req.header("x-api-key", k);
    }
    let via = if acc.key().is_some() { "CurseForge" } else { "the CurseForge proxy" };
    let resp = req
        .send()
        .await
        .map_err(|e| AppError::new(axum::http::StatusCode::BAD_GATEWAY, format!("Couldn't reach {via} ({})", crate::install::error_chain(&e))))?;
    match resp.status().as_u16() {
        200 => Ok(resp.json().await.map_err(|e| AppError::new(axum::http::StatusCode::BAD_GATEWAY, format!("{via} sent something unexpected: {e}")))?),
        401 | 403 if acc.key().is_some() => Err(AppError::bad("CurseForge didn't accept the API key. Check it in Panel settings.")),
        429 => Err(AppError::new(
            axum::http::StatusCode::TOO_MANY_REQUESTS,
            format!("{via} is busy right now (too many requests). Wait a minute, or add your own free CurseForge key in Panel settings."),
        )),
        401 | 403 => Err(AppError::new(axum::http::StatusCode::BAD_GATEWAY, "The CurseForge proxy refused the request. Add your own free CurseForge key in Panel settings.")),
        404 => Err(AppError::not_found("CurseForge doesn't have that")),
        code => Err(AppError::new(axum::http::StatusCode::BAD_GATEWAY, format!("CurseForge answered with an error ({code})"))),
    }
}

fn edition_key(e: Edition) -> &'static str {
    match e {
        Edition::Java => "minecraft",
        Edition::Bedrock => "minecraft-bedrock",
        Edition::Bot => "",
    }
}

/// Find CurseForge's game id for the edition and its classes (Plugins, Addons...).
async fn game_and_classes(st: &AppState, key: &Access, edition: Edition) -> ApiResult<(i64, HashMap<String, i64>)> {
    let slug = edition_key(edition);
    if let Some(c) = st.curseforge.classes.lock().unwrap().get(slug) {
        return Ok(c.clone());
    }
    let mut game_id = None;
    let mut index = 0;
    while game_id.is_none() && index < 500 {
        let page = get(st, key, &format!("/v1/games?index={index}&pageSize=50")).await?;
        game_id = find_game(&page, slug);
        let got = page["data"].as_array().map(|a| a.len()).unwrap_or(0);
        if got < 50 {
            break;
        }
        index += 50;
    }
    let game_id = game_id.unwrap_or(if edition == Edition::Java { JAVA_GAME_ID } else { BEDROCK_GAME_ID });
    let cats = get(st, key, &format!("/v1/categories?gameId={game_id}&classesOnly=true")).await?;
    let classes = parse_classes(&cats);
    let out = (game_id, classes);
    st.curseforge.classes.lock().unwrap().insert(slug, out.clone());
    Ok(out)
}

pub fn find_game(page: &Value, slug: &str) -> Option<i64> {
    page["data"].as_array()?.iter().find(|g| g["slug"] == slug).and_then(|g| g["id"].as_i64())
}

pub fn parse_classes(v: &Value) -> HashMap<String, i64> {
    v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|c| c["isClass"].as_bool().unwrap_or(true))
                .filter_map(|c| Some((c["name"].as_str()?.to_lowercase(), c["id"].as_i64()?)))
                .collect()
        })
        .unwrap_or_default()
}

pub fn class_for(edition: Edition, kind: &str, classes: &HashMap<String, i64>) -> Option<i64> {
    let (_, _, names) = kinds(edition).iter().find(|(k, _, _)| *k == kind)?;
    names.iter().find_map(|n| classes.get(*n).copied())
}

/// Java versions on CurseForge are written like "1.21.4"; Bedrock versions don't match the server's build number.
fn version_filter(cfg: &ServerConfig) -> Option<String> {
    if cfg.edition == Edition::Java && cfg.version != "latest" && !cfg.version.is_empty() {
        Some(cfg.version.clone())
    } else {
        None
    }
}

pub fn parse_search(v: &Value) -> Vec<Value> {
    v["data"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| {
                    json!({
                        "id": m["id"].as_i64().map(|i| i.to_string()).unwrap_or_default(),
                        "title": m["name"].as_str().unwrap_or_default(),
                        "description": m["summary"].as_str().unwrap_or_default(),
                        "author": m["authors"].as_array().and_then(|a| a.first()).and_then(|a| a["name"].as_str()).unwrap_or_default(),
                        "icon": m["logo"]["thumbnailUrl"].as_str().filter(|s| !s.is_empty()),
                        "downloads": m["downloadCount"].as_f64().unwrap_or(0.0) as u64,
                        "source": "curseforge",
                        "url": m["links"]["websiteUrl"].as_str().unwrap_or("https://www.curseforge.com"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub async fn search(st: &AppState, cfg: &ServerConfig, q: &str, kind: &str, offset: u32) -> ApiResult<Value> {
    let key = access(st).ok_or_else(no_key)?;
    let (game_id, classes) = game_and_classes(st, &key, cfg.edition).await?;
    let class_id = class_for(cfg.edition, kind, &classes).ok_or_else(|| AppError::bad("CurseForge has no section for that kind of add-on"))?;
    let mut url = format!(
        "/v1/mods/search?gameId={game_id}&classId={class_id}&searchFilter={}&sortField=2&sortOrder=desc&pageSize=20&index={offset}",
        urlencoding::encode(q.trim())
    );
    if let Some(v) = version_filter(cfg) {
        url.push_str(&format!("&gameVersion={}", urlencoding::encode(&v)));
        if kind == "mod" {
            if let Some(l) = crate::flavors::curseforge_loader(&cfg.flavor) {
                url.push_str(&format!("&modLoaderType={l}"));
            }
        }
    }
    let v = get(st, &key, &url).await?;
    let total = v["pagination"]["totalCount"].as_u64().unwrap_or(0).min(10_000);
    Ok(json!({ "items": parse_search(&v), "total": total }))
}

/// The newest file that can be downloaded outside CurseForge. Returns (url, file name).
pub fn pick_file(v: &Value) -> Result<(String, String), &'static str> {
    let mut files: Vec<&Value> = v["data"].as_array().map(|a| a.iter().collect()).unwrap_or_default();
    if files.is_empty() {
        return Err("none");
    }
    files.sort_by(|a, b| b["fileDate"].as_str().unwrap_or("").cmp(a["fileDate"].as_str().unwrap_or("")));
    files
        .iter()
        .find_map(|f| Some((f["downloadUrl"].as_str().filter(|u| !u.is_empty())?.to_string(), f["fileName"].as_str()?.to_string())))
        .ok_or("blocked")
}

/// Download the right file for a CurseForge project. Returns (bytes, file name).
pub async fn download(st: &AppState, cfg: &ServerConfig, mod_id: &str, kind: &str) -> ApiResult<(Vec<u8>, String)> {
    if mod_id.is_empty() || !mod_id.chars().all(|c| c.is_ascii_digit()) {
        return Err(AppError::bad("That isn't a CurseForge project"));
    }
    let key = access(st).ok_or_else(no_key)?;
    let mut url = format!("/v1/mods/{mod_id}/files?pageSize=50");
    if let Some(v) = version_filter(cfg) {
        url.push_str(&format!("&gameVersion={}", urlencoding::encode(&v)));
        if kind == "mod" {
            if let Some(l) = crate::flavors::curseforge_loader(&cfg.flavor) {
                url.push_str(&format!("&modLoaderType={l}"));
            }
        }
    }
    let files = get(st, &key, &url).await?;
    let (file_url, name) = match pick_file(&files) {
        Ok(f) => f,
        Err("blocked") => {
            return Err(AppError::bad(
                "The author of this add-on only allows downloads on the CurseForge site. Download it there and use Upload here instead.",
            ))
        }
        Err(_) => return Err(AppError::bad(format!("No file of this add-on fits {} {}", cfg.flavor, cfg.version))),
    };
    // CurseForge's file servers want the key with every download.
    let mut req = st.http.get(&file_url);
    if let Some(k) = key.key() {
        req = req.header("x-api-key", k);
    }
    let resp = req.send().await.map_err(crate::error::upstream("CurseForge"))?;
    if matches!(resp.status().as_u16(), 401 | 403) && key.key().is_none() {
        return Err(AppError::bad(
            "CurseForge now needs an API key to download files. Add your free key in Panel settings, or download the file on the CurseForge site and use Upload.",
        ));
    }
    let bytes = resp.error_for_status().map_err(crate::error::upstream("CurseForge"))?.bytes().await.map_err(crate::error::upstream("CurseForge"))?;
    Ok((bytes.to_vec(), name))
}

fn no_key() -> AppError {
    AppError::bad("CurseForge is off: there's no API key and no proxy in Panel settings.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_and_classes() {
        let games = json!({"data":[{"id":432,"slug":"minecraft"},{"id":78022,"slug":"minecraft-bedrock"}]});
        assert_eq!(find_game(&games, "minecraft-bedrock"), Some(78022));
        let cats = json!({"data":[{"id":5,"name":"Bukkit Plugins","isClass":true},{"id":6945,"name":"Data Packs","isClass":true},{"id":99,"name":"Tech","isClass":false}]});
        let c = parse_classes(&cats);
        assert_eq!(class_for(Edition::Java, "plugin", &c), Some(5));
        assert_eq!(class_for(Edition::Java, "datapack", &c), Some(6945));
        assert!(!c.contains_key("tech"));
        let b = parse_classes(&json!({"data":[{"id":4984,"name":"Addons"},{"id":6929,"name":"Maps"}]}));
        assert_eq!(class_for(Edition::Bedrock, "addon", &b), Some(4984));
        assert_eq!(class_for(Edition::Bedrock, "map", &b), Some(6929));
        assert_eq!(class_for(Edition::Bedrock, "texture", &b), None);
    }

    #[test]
    fn search_and_files() {
        let s = json!({"data":[{"id":123,"name":"WorldEdit","summary":"Edit","authors":[{"name":"sk89q"}],"logo":{"thumbnailUrl":"https://x/i.png"},"downloadCount":1.5e7,"links":{"websiteUrl":"https://www.curseforge.com/minecraft/bukkit-plugins/worldedit"}}],"pagination":{"totalCount":1}});
        let items = parse_search(&s);
        assert_eq!(items[0]["id"], "123");
        assert_eq!(items[0]["downloads"], 15_000_000);
        let files = json!({"data":[
            {"fileName":"old.jar","downloadUrl":"https://x/old.jar","fileDate":"2024-01-01T00:00:00Z"},
            {"fileName":"new.jar","downloadUrl":null,"fileDate":"2025-01-01T00:00:00Z"},
            {"fileName":"mid.jar","downloadUrl":"https://x/mid.jar","fileDate":"2024-06-01T00:00:00Z"}]});
        assert_eq!(pick_file(&files).unwrap().1, "mid.jar");
        assert_eq!(pick_file(&json!({"data":[{"fileName":"a","downloadUrl":null,"fileDate":"x"}]})), Err("blocked"));
        assert_eq!(pick_file(&json!({"data":[]})), Err("none"));
    }
}
