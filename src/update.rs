//! "Which version is this, and is there a newer one?" for the panel's About box.
//!
//! The newest version is read from a small JSON file next to the installer on Ayoub's site,
//! like {"version": "0.6.3", "date": "2026-12-24", "notes": "..."}.
//! It is read from rusty-panel.vercel.app, or the old ayoubcraft.vercel.app file if that fails.
//! Set RUSTY_UPDATE_URL to read it from somewhere else, or RUSTY_UPDATE_CHECK=off to never check.

use crate::auth::AuthUser;
use crate::error::ApiResult;
use crate::AppState;
use axum::{
    extract::{Query, State},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COPYRIGHT: &str = "© 2026 Ayoub Jardak";
/// Where anyone can get the source code, as the GPL asks.
pub const SOURCE: &str = "https://github.com/ayoubjardak-stack/rusty-panel";
/// Where the newest version is read: the Rusty Panel site first, then the old place on ayoubcraft.
const DEFAULT_URLS: [&str; 2] = ["https://rusty-panel.vercel.app/version.json", "https://ayoubcraft.vercel.app/rusty-panel/version.json"];

struct Checked {
    at: Instant,
    when: String,
    result: Result<Value, String>,
}

static LAST: Mutex<Option<Checked>> = Mutex::new(None);

fn urls() -> Vec<String> {
    match std::env::var("RUSTY_UPDATE_URL") {
        Ok(u) if !u.trim().is_empty() => vec![u.trim().to_string()],
        _ => DEFAULT_URLS.iter().map(|s| s.to_string()).collect(),
    }
}

fn enabled() -> bool {
    !matches!(std::env::var("RUSTY_UPDATE_CHECK").as_deref(), Ok("off" | "0" | "false" | "no"))
}

/// True when `latest` is a higher version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    let num = |s: &str| -> Vec<u32> { s.trim().trim_start_matches(['v', 'V']).split(['.', '-']).map_while(|x| x.parse().ok()).collect() };
    let (l, c) = (num(latest), num(current));
    !l.is_empty() && l > c
}

async fn fetch(http: &reqwest::Client) -> Result<Value, String> {
    let mut last = String::from("no update site set");
    for u in urls() {
        match fetch_one(http, &u).await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

async fn fetch_one(http: &reqwest::Client, url: &str) -> Result<Value, String> {
    let r = http.get(url).timeout(Duration::from_secs(8)).send().await.map_err(|e| format!("couldn't reach the update site ({e})"))?;
    if !r.status().is_success() {
        return Err(format!("the update site answered {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|_| "the update site didn't send a version file".to_string())?;
    let version = v["version"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.len() < 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
    let Some(version) = version else { return Err("the version file has no version in it".into()) };
    let short = |k: &str, max: usize| v[k].as_str().map(|s| s.chars().take(max).collect::<String>()).unwrap_or_default();
    let max = short("crossplay_max", 20);
    let max = if max.chars().all(|c| c.is_ascii_digit() || c == '.') { max } else { String::new() };
    Ok(json!({ "version": version, "date": short("date", 20), "notes": short("notes", 400), "crossplay_max": max }))
}

/// The newest Minecraft version that Geyser works with. Geyser needs an update for each new
/// Minecraft version, so "Java + Bedrock" servers stay on this one until Geyser catches up.
/// RUSTY_CROSSPLAY_MAX wins, then "crossplay_max" in the version file, then the built-in one.
pub const CROSSPLAY_MAX: &str = "26.3";

pub fn crossplay_max_cached() -> String {
    if let Ok(v) = std::env::var("RUSTY_CROSSPLAY_MAX") {
        if !v.trim().is_empty() {
            return v.trim().to_string();
        }
    }
    let last = LAST.lock().unwrap();
    last.as_ref()
        .and_then(|c| c.result.as_ref().ok())
        .and_then(|v| v["crossplay_max"].as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| CROSSPLAY_MAX.to_string())
}

/// Same, but reads the version file first if it hasn't been read yet.
pub async fn crossplay_max(http: &reqwest::Client) -> String {
    let need = enabled() && std::env::var("RUSTY_CROSSPLAY_MAX").is_err() && LAST.lock().unwrap().is_none();
    if need {
        let result = fetch(http).await;
        *LAST.lock().unwrap() = Some(Checked { at: Instant::now(), when: chrono_now(), result });
    }
    crossplay_max_cached()
}

/// True when `version` is at or below `max`, where "26.3" allows 26.3, 26.3.1, 26.3.2 and older.
pub fn within(version: &str, max: &str) -> bool {
    let num = |s: &str| -> Vec<u32> { s.trim().split(['.', '-']).map_while(|x| x.parse().ok()).collect() };
    let (v, m) = (num(version), num(max));
    if v.is_empty() || m.is_empty() {
        return true;
    }
    let head: Vec<u32> = v.iter().take(m.len()).cloned().collect();
    head <= m
}

#[derive(Deserialize)]
pub struct VersionQuery {
    #[serde(default)]
    refresh: bool,
}

pub async fn version(State(st): State<AppState>, _user: AuthUser, Query(q): Query<VersionQuery>) -> ApiResult<Json<Value>> {
    let mut out = json!({ "current": VERSION, "copyright": COPYRIGHT, "license": "GNU GPL version 3", "source": SOURCE, "checking": enabled() });
    if !enabled() {
        return Ok(Json(out));
    }
    // Ask again after 6 hours, or 30 minutes after a failed check, or when asked to.
    let fresh = {
        let last = LAST.lock().unwrap();
        last.as_ref().filter(|c| !q.refresh && c.at.elapsed() < if c.result.is_ok() { Duration::from_secs(6 * 3600) } else { Duration::from_secs(1800) }).map(|c| (c.result.clone(), c.when.clone()))
    };
    let (result, when) = match fresh {
        Some(x) => x,
        None => {
            let result = fetch(&st.http).await;
            let when = chrono_now();
            *LAST.lock().unwrap() = Some(Checked { at: Instant::now(), when: when.clone(), result: result.clone() });
            (result, when)
        }
    };
    out["checked_at"] = json!(when);
    match result {
        Ok(v) => {
            out["latest"] = v["version"].clone();
            out["latest_date"] = v["date"].clone();
            out["notes"] = v["notes"].clone();
            out["update_available"] = json!(is_newer(v["version"].as_str().unwrap_or(""), VERSION));
        }
        Err(e) => out["error"] = json!(e),
    }
    Ok(Json(out))
}

fn chrono_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    secs.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_versions() {
        assert!(is_newer("0.6.4", "0.6.3"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0.0", "0.6.3"));
        assert!(!is_newer("0.6.3", "0.6.3"));
        assert!(!is_newer("0.6.2", "0.6.3"));
        assert!(!is_newer("", "0.6.3"));
    }

    #[test]
    fn crossplay_cap() {
        assert!(within("26.3", "26.3"));
        assert!(within("26.3.2", "26.3"));
        assert!(within("1.21.4", "26.3"));
        assert!(!within("26.4", "26.3"));
        assert!(!within("26.4.1", "26.3"));
        assert!(within("26.4.1", "26.4"));
    }
}
