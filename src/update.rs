//! "Which version is this, and is there a newer one?" for the panel's About box.
//!
//! The newest version is read from a small JSON file next to the installer on Ayoub's site,
//! like {"version": "0.6.3", "date": "2026-12-24", "notes": "..."}.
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
const DEFAULT_URL: &str = "https://ayoubcraft.vercel.app/rusty-panel/version.json";

struct Checked {
    at: Instant,
    when: String,
    result: Result<Value, String>,
}

static LAST: Mutex<Option<Checked>> = Mutex::new(None);

fn url() -> String {
    std::env::var("RUSTY_UPDATE_URL").unwrap_or_else(|_| DEFAULT_URL.into())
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
    let r = http.get(url()).timeout(Duration::from_secs(8)).send().await.map_err(|e| format!("couldn't reach the update site ({e})"))?;
    if !r.status().is_success() {
        return Err(format!("the update site answered {}", r.status()));
    }
    let v: Value = r.json().await.map_err(|_| "the update site didn't send a version file".to_string())?;
    let version = v["version"].as_str().map(str::trim).filter(|s| !s.is_empty() && s.len() < 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
    let Some(version) = version else { return Err("the version file has no version in it".into()) };
    let short = |k: &str, max: usize| v[k].as_str().map(|s| s.chars().take(max).collect::<String>()).unwrap_or_default();
    Ok(json!({ "version": version, "date": short("date", 20), "notes": short("notes", 400) }))
}

#[derive(Deserialize)]
pub struct VersionQuery {
    #[serde(default)]
    refresh: bool,
}

pub async fn version(State(st): State<AppState>, _user: AuthUser, Query(q): Query<VersionQuery>) -> ApiResult<Json<Value>> {
    let mut out = json!({ "current": VERSION, "copyright": COPYRIGHT, "license": "MIT", "checking": enabled() });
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
}
