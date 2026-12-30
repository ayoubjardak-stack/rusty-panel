//! Poggit, the PocketMine plugin site, as a store for PocketMine and BetterAltay servers.
//!
//! Poggit publishes its approved releases as JSON. BetterAltay runs plugins made for
//! PocketMine API 3 and PocketMine itself runs API 5, so only releases for that API are shown.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::error::{ApiResult, AppError};

/// Poggit's whole list, as it came.
static CACHE: Mutex<Option<(Instant, Arc<Value>)>> = Mutex::new(None);

fn base() -> String {
    std::env::var("POGGIT_URL").unwrap_or_else(|_| "https://poggit.pmmp.io".into()).trim_end_matches('/').to_string()
}

/// True when one of the release's API ranges has this PocketMine API in it.
fn fits_api(release: &Value, api: u32) -> bool {
    let major = |v: &Value| v.as_str().and_then(|s| s.split('.').next()).and_then(|s| s.parse::<u32>().ok());
    release["api"].as_array().is_some_and(|ranges| ranges.iter().any(|r| major(&r["from"]).is_some_and(|from| from <= api && major(&r["to"]).unwrap_or(from) >= api)))
}

fn safe_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Turn Poggit's release list into store items, newest release per plugin.
pub fn parse_releases(list: &Value, base: &str, api: u32) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for r in list.as_array().into_iter().flatten() {
        let name = r["name"].as_str().unwrap_or("");
        if !safe_name(name) || !fits_api(r, api) || out.iter().any(|x| x["id"] == name) {
            continue;
        }
        let icon = r["icon_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string);
        out.push(json!({
            "id": name,
            "title": name,
            "description": r["tagline"].as_str().unwrap_or(""),
            "author": r["repo_name"].as_str().and_then(|n| n.split('/').next()).unwrap_or(""),
            "icon": icon,
            "downloads": r["downloads"].as_u64().unwrap_or(0),
            "version": r["version"].as_str().unwrap_or(""),
            "source": "poggit",
            "url": format!("{base}/p/{name}"),
            "artifact": r["artifact_url"].as_str().unwrap_or(""),
        }));
    }
    out.sort_by(|a, b| b["downloads"].as_u64().cmp(&a["downloads"].as_u64()));
    out
}

async fn all(http: &reqwest::Client, api: u32) -> ApiResult<Vec<Value>> {
    let base = base();
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < Duration::from_secs(6 * 3600) {
            return Ok(parse_releases(v, &base, api));
        }
    }
    let url = format!("{base}/releases.min.json?fields=name,version,artifact_url,api,tagline,icon_url,downloads,repo_name");
    let r = http.get(&url).timeout(Duration::from_secs(60)).send().await.map_err(|e| AppError::bad(format!("Couldn't reach Poggit ({e})")))?;
    if !r.status().is_success() {
        return Err(AppError::bad(format!("Poggit answered {}", r.status())));
    }
    let list: Value = r.json().await.map_err(|e| AppError::bad(format!("Poggit sent something unexpected ({e})")))?;
    let items = parse_releases(&list, &base, api);
    *CACHE.lock().unwrap() = Some((Instant::now(), Arc::new(list)));
    Ok(items)
}

pub async fn search(http: &reqwest::Client, q: &str, offset: u32, api: u32) -> ApiResult<Value> {
    let q = q.trim().to_lowercase();
    let hits: Vec<Value> = all(http, api)
        .await?
        .into_iter()
        .filter(|i| q.is_empty() || i["title"].as_str().unwrap_or("").to_lowercase().contains(&q) || i["description"].as_str().unwrap_or("").to_lowercase().contains(&q))
        .map(|mut i| {
            i.as_object_mut().map(|o| o.remove("artifact"));
            i
        })
        .collect();
    let total = hits.len();
    let page: Vec<Value> = hits.into_iter().skip(offset as usize).take(30).collect();
    Ok(json!({ "items": page, "total": total }))
}

/// Download the newest release of a plugin for this API. Returns (file name, bytes).
pub async fn download(http: &reqwest::Client, name: &str, api: u32) -> ApiResult<(String, Vec<u8>)> {
    if !safe_name(name) {
        return Err(AppError::bad("That isn't a Poggit plugin"));
    }
    let item = all(http, api).await?.into_iter().find(|i| i["id"] == name).ok_or_else(|| AppError::bad(format!("Poggit has no version of that plugin for PocketMine API {api}")))?;
    let base = base();
    let artifact = item["artifact"].as_str().unwrap_or("").trim_end_matches('/');
    // Only download from Poggit itself.
    if !artifact.starts_with(&format!("{base}/")) {
        return Err(AppError::bad("Poggit gave an unexpected download link"));
    }
    let url = format!("{artifact}/{name}.phar");
    let r = http.get(&url).timeout(Duration::from_secs(300)).send().await.map_err(|e| AppError::bad(format!("Couldn't download from Poggit ({e})")))?;
    if !r.status().is_success() {
        return Err(AppError::bad(format!("Poggit answered {}", r.status())));
    }
    let bytes = r.bytes().await.map_err(|e| AppError::bad(format!("The download broke off ({e})")))?.to_vec();
    if bytes.len() < 4 {
        return Err(AppError::bad("Poggit sent an empty file"));
    }
    Ok((format!("{name}.phar"), bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_right_api_newest_and_safe() {
        let list = json!([
            { "name": "EconomyAPI", "version": "5.7.2", "artifact_url": "https://poggit.pmmp.io/r/1", "api": [{ "from": "3.0.0", "to": "3.28.0" }], "tagline": "Money", "downloads": 900, "repo_name": "onebone/EconomyS", "icon_url": "https://x/i.png" },
            { "name": "EconomyAPI", "version": "5.7.1", "artifact_url": "https://poggit.pmmp.io/r/0", "api": [{ "from": "3.0.0", "to": "3.0.0" }], "downloads": 5 },
            { "name": "NewOnly", "version": "1.0", "artifact_url": "https://poggit.pmmp.io/r/2", "api": [{ "from": "5.0.0", "to": "5.9.0" }], "downloads": 50 },
            { "name": "../evil", "version": "1", "artifact_url": "https://poggit.pmmp.io/r/3", "api": [{ "from": "3.0.0", "to": "3.1.0" }] },
            { "name": "Small", "version": "2", "artifact_url": "https://poggit.pmmp.io/r/4", "api": [{ "from": "3.5.0", "to": "4.0.0" }], "downloads": 10, "icon_url": "http://not-https" }
        ]);
        let items = parse_releases(&list, "https://poggit.pmmp.io", 3);
        let names: Vec<&str> = items.iter().map(|i| i["id"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["EconomyAPI", "Small"]);
        assert_eq!(items[0]["version"], "5.7.2");
        assert_eq!(items[0]["author"], "onebone");
        assert_eq!(items[0]["url"], "https://poggit.pmmp.io/p/EconomyAPI");
        assert!(items[1]["icon"].is_null());
        // PocketMine itself runs API 5.
        let five = parse_releases(&list, "https://poggit.pmmp.io", 5);
        assert_eq!(five.iter().map(|i| i["id"].as_str().unwrap()).collect::<Vec<_>>(), vec!["NewOnly"]);
    }
}
