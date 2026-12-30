//! The Extensions page's API, and the pages that extensions add to the panel.

use super::{folder, granted, halt, launch, live, package, package_dir, saved, Run};
use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::store::ExtensionState;
use crate::AppState;
use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MAX_UPLOAD: usize = 10 * 1024 * 1024;
const GUIDE: &str = include_str!("../../docs/EXTENSIONS.md");

/// Uploaded extensions that wait for the owner to look at what they ask for.
static WAITING: Mutex<Option<HashMap<String, (Instant, package::Manifest)>>> = Mutex::new(None);

/// Installing one is letting a program in, so it takes an admin who really signed in, not a key.
fn owner(user: &AuthUser) -> ApiResult<()> {
    user.require_admin()?;
    if user.1 {
        return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Extensions can't be changed with an API key. Sign in to the panel."));
    }
    Ok(())
}

fn permissions(m: &package::Manifest) -> Vec<Value> {
    package::PERMISSIONS
        .iter()
        .filter(|(id, ..)| m.permissions.iter().any(|p| p == id))
        .map(|(id, name, note, risky)| json!({ "id": id, "name": name, "note": note, "risky": risky, "hosts": if *id == "network" { m.hosts.clone() } else { vec![] } }))
        .collect()
}

fn describe(st: &AppState, s: &ExtensionState) -> Value {
    let dir = package_dir(st, &s.id);
    let l = live(&s.id);
    let run = match *l.run.lock().unwrap() {
        Run::Off => "off",
        Run::Starting => "starting",
        Run::Running => "running",
        Run::Restarting => "restarting",
    };
    let pid = l.process.lock().unwrap().as_ref().and_then(|p| p.pid);
    let memory = pid.map_or(0, |p| st.process_stats(p).1);
    let base = json!({
        "id": s.id, "enabled": s.enabled, "status": run, "memory": memory, "error": s.error, "installed": s.installed,
        "all_servers": s.all_servers, "servers": s.servers, "open_to_users": s.open_to_users,
    });
    let more = match package::manifest(&dir) {
        Ok(m) => {
            let mut values = m.values(&s.settings);
            for f in m.settings.iter().filter(|f| f.kind == "secret") {
                let set = values.get(&f.key).and_then(Value::as_str).is_some_and(|v| !v.is_empty());
                values.insert(f.key.clone(), json!({ "set": set }));
            }
            json!({
                "name": m.name, "version": m.version, "author": m.author, "description": m.description, "website": m.website,
                "permissions": permissions(&m), "granted": granted(s, &m), "fields": m.settings, "settings": values,
                "page": dir.join("page.html").is_file(), "icon": dir.join("icon.png").is_file(),
            })
        }
        Err(e) => json!({ "name": s.id, "version": "?", "author": "", "description": "", "website": "", "permissions": [], "granted": [], "fields": [], "settings": {}, "page": false, "icon": false, "error": e }),
    };
    let mut out = base;
    if let (Some(o), Some(m)) = (out.as_object_mut(), more.as_object()) {
        o.extend(m.clone());
    }
    out
}

fn find(st: &AppState, id: &str) -> ApiResult<ExtensionState> {
    saved(st, id).ok_or_else(|| AppError::not_found("That extension isn't installed"))
}

pub async fn list(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let all = st.store.read(|d| d.extensions.clone());
    Ok(Json(json!({ "off": !super::allowed(), "extensions": all.iter().map(|e| describe(&st, e)).collect::<Vec<_>>() })))
}

/// Unpack an uploaded .zip and say what it asks for. Nothing runs until the owner installs it.
pub async fn review(State(st): State<AppState>, user: AuthUser, mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    owner(&user)?;
    let token = uuid::Uuid::new_v4().to_string();
    let tmp = st.data_dir.join("tmp").join(format!("ext-{token}"));
    let t = tmp.clone();
    let result = async {
        let files = crate::files::save_multipart(&t.join("upload"), mp).await?;
        let zip = files.first().cloned().ok_or_else(|| AppError::bad("Pick the extension's .zip file"))?;
        tokio::task::spawn_blocking(move || package::unpack(&zip, &t.join("package"))).await?.map_err(AppError::bad)
    }
    .await;
    let m = match result {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err(e);
        }
    };
    let _ = std::fs::remove_dir_all(tmp.join("upload"));
    {
        let mut w = WAITING.lock().unwrap();
        let w = w.get_or_insert_with(HashMap::new);
        // Uploads that were never installed don't stay.
        let old: Vec<String> = w.iter().filter(|(_, (t, _))| t.elapsed() > Duration::from_secs(3600)).map(|(k, _)| k.clone()).collect();
        for k in old {
            w.remove(&k);
            let _ = std::fs::remove_dir_all(st.data_dir.join("tmp").join(format!("ext-{k}")));
        }
        w.insert(token.clone(), (Instant::now(), m.clone()));
    }
    let update = saved(&st, &m.id).map(|s| {
        let old = package::manifest(&package_dir(&st, &s.id)).ok();
        let had = |p: &String| old.as_ref().is_some_and(|o| o.permissions.contains(p));
        json!({
            "version": old.as_ref().map(|o| o.version.clone()), "author": old.as_ref().map(|o| o.author.clone()),
            "granted": s.granted, "all_servers": s.all_servers, "servers": s.servers,
            "new": m.permissions.iter().filter(|p| !had(p)).cloned().collect::<Vec<_>>(),
            "new_hosts": m.hosts.iter().filter(|h| !s.hosts.contains(h)).cloned().collect::<Vec<_>>(),
        })
    });
    Ok(Json(json!({
        "token": token, "id": m.id, "name": m.name, "version": m.version, "author": m.author, "description": m.description, "website": m.website,
        "permissions": permissions(&m), "page": tmp.join("package/page.html").is_file(), "update": update,
    })))
}

#[derive(Deserialize)]
pub struct Install {
    token: String,
    #[serde(default)]
    granted: Vec<String>,
    #[serde(default)]
    all_servers: bool,
    #[serde(default)]
    servers: Vec<String>,
}

/// Install what `review` showed, with the rights the owner picked, and start it.
pub async fn install(State(st): State<AppState>, user: AuthUser, Json(b): Json<Install>) -> ApiResult<Json<Value>> {
    owner(&user)?;
    let (_, m) = WAITING.lock().unwrap().as_mut().and_then(|w| w.remove(&b.token)).ok_or_else(|| AppError::not_found("Upload the extension again. It waited too long, or the panel was restarted."))?;
    let tmp = st.data_dir.join("tmp").join(format!("ext-{}", b.token));
    let was = saved(&st, &m.id);
    halt(&m.id);
    let to = package_dir(&st, &m.id);
    std::fs::create_dir_all(folder(&st, &m.id))?;
    if to.exists() {
        std::fs::remove_dir_all(&to)?;
    }
    std::fs::rename(tmp.join("package"), &to)?;
    let _ = std::fs::remove_dir_all(&tmp);
    let granted: Vec<String> = m.permissions.iter().filter(|p| b.granted.contains(p)).cloned().collect();
    let new = ExtensionState {
        id: m.id.clone(),
        enabled: true,
        hosts: if granted.iter().any(|p| p == "network") { m.hosts.clone() } else { vec![] },
        granted,
        all_servers: b.all_servers,
        servers: b.servers,
        settings: was.as_ref().map(|w| w.settings.clone()).unwrap_or_default(),
        open_to_users: was.as_ref().is_some_and(|w| w.open_to_users),
        installed: chrono::Utc::now().timestamp(),
        error: String::new(),
    };
    st.store.write(|d| match d.extensions.iter_mut().find(|e| e.id == m.id) {
        Some(e) => *e = new.clone(),
        None => d.extensions.push(new.clone()),
    })?;
    let what = if was.is_some() { "Updated an extension" } else { "Installed an extension" };
    crate::events::audit(&st, &user.0.username, what, "", &format!("{} {} with: {}", m.name, m.version, if new.granted.is_empty() { "no permissions".into() } else { new.granted.join(", ") }));
    launch(&st, &m.id);
    Ok(Json(describe(&st, &find(&st, &m.id)?)))
}

#[derive(Deserialize)]
pub struct Change {
    enabled: Option<bool>,
    granted: Option<Vec<String>>,
    all_servers: Option<bool>,
    servers: Option<Vec<String>>,
    open_to_users: Option<bool>,
    /// Only the settings to change. A secret left out stays as it is.
    settings: Option<Map<String, Value>>,
}

pub async fn change(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(c): Json<Change>) -> ApiResult<Json<Value>> {
    owner(&user)?;
    find(&st, &id)?;
    let m = package::manifest(&package_dir(&st, &id)).map_err(AppError::bad)?;
    for (k, v) in c.settings.iter().flatten() {
        m.settings.iter().find(|f| &f.key == k).ok_or_else(|| AppError::bad(format!("There's no setting \"{k}\"")))?.check(v).map_err(AppError::bad)?;
    }
    let mut did = Vec::new();
    let on = st.store.write(|d| {
        let Some(e) = d.extensions.iter_mut().find(|e| e.id == id) else { return false };
        if let Some(v) = c.enabled {
            e.enabled = v;
            e.error.clear();
            did.push(if v { "turned on" } else { "turned off" });
        }
        if let Some(v) = &c.granted {
            e.granted = m.permissions.iter().filter(|p| v.contains(p)).cloned().collect();
            e.hosts = if e.granted.iter().any(|p| p == "network") { m.hosts.clone() } else { vec![] };
            did.push("permissions");
        }
        if let Some(v) = c.all_servers {
            e.all_servers = v;
            did.push("servers");
        }
        if let Some(v) = c.servers {
            e.servers = v;
        }
        if let Some(v) = c.open_to_users {
            e.open_to_users = v;
            did.push("who can open its page");
        }
        if let Some(v) = c.settings {
            e.settings.extend(v);
            e.settings.retain(|k, _| m.settings.iter().any(|f| &f.key == k));
            did.push("settings");
        }
        e.enabled
    })?;
    crate::events::audit(&st, &user.0.username, "Changed an extension", "", &format!("{}: {}", m.name, did.join(", ")));
    if on { launch(&st, &id) } else { halt(&id) }
    Ok(Json(describe(&st, &find(&st, &id)?)))
}

pub async fn restart(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    owner(&user)?;
    if !find(&st, &id)?.enabled {
        return Err(AppError::conflict("Turn the extension on first"));
    }
    launch(&st, &id);
    Ok(Json(json!({ "ok": true })))
}

/// Remove an extension with its files, settings and everything it saved.
pub async fn remove(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    owner(&user)?;
    find(&st, &id)?;
    super::forget(&id);
    st.store.write(|d| d.extensions.retain(|e| e.id != id))?;
    let dir = folder(&st, &id);
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    crate::events::audit(&st, &user.0.username, "Removed an extension", "", &id);
    Ok(Json(json!({ "ok": true })))
}

pub async fn log(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    find(&st, &id)?;
    let l = live(&id);
    let lines: Vec<Value> = l.log.lock().unwrap().iter().map(|(t, level, text)| json!({ "time": t, "level": level, "text": text })).collect();
    Ok(Json(json!({ "lines": lines })))
}

pub async fn icon(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let s = find(&st, &id)?;
    if !user.is_admin() && !s.open_to_users {
        return Err(AppError::forbidden());
    }
    let png = std::fs::read(package_dir(&st, &s.id).join("icon.png")).map_err(|_| AppError::not_found("No icon"))?;
    Ok(([(header::CONTENT_TYPE, "image/png"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CACHE_CONTROL, "no-cache")], png).into_response())
}

// ---- The extension's own page ----

fn can_open(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<ExtensionState> {
    let s = find(st, id)?;
    if !user.is_admin() && !s.open_to_users {
        return Err(AppError::forbidden());
    }
    if !s.enabled || !super::allowed() {
        return Err(AppError::conflict("This extension is off"));
    }
    Ok(s)
}

/// The pages this user can open, for the menu.
pub async fn pages(State(st): State<AppState>, user: AuthUser) -> Json<Value> {
    let all = st.store.read(|d| d.extensions.clone());
    let list: Vec<Value> = all
        .iter()
        .filter(|e| can_open(&st, &user, &e.id).is_ok() && package_dir(&st, &e.id).join("page.html").is_file())
        .filter_map(|e| package::manifest(&package_dir(&st, &e.id)).ok())
        .map(|m| json!({ "id": m.id, "name": m.name, "author": m.author }))
        .collect();
    Json(json!({ "pages": list }))
}

/// What the page's frame may do: run its own code and show itself. It gets an origin of its own
/// (the sandbox), so it can't use the panel's sign-in, and it can't load or send anything itself.
const PAGE_RULES: &str = "sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; frame-ancestors 'self'; webrtc 'block'";

pub async fn page(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Response> {
    let s = can_open(&st, &user, &id)?;
    let html = std::fs::read_to_string(package_dir(&st, &s.id).join("page.html")).map_err(|_| AppError::not_found("This extension has no page"))?;
    let (theme, accent) = st.store.read(|d| (d.settings.theme.clone(), d.settings.accent.clone()));
    let theme = if theme == "light" { "light" } else { "dark" };
    let accent = if accent.len() == 7 && accent.starts_with('#') && accent[1..].chars().all(|c| c.is_ascii_hexdigit()) { accent } else { "#e8743b".into() };
    let doc = format!(
        "<!doctype html><html data-theme=\"{theme}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><style>:root{{--accent:{accent}}}\n{}</style><script>{}</script></head>\n{html}",
        include_str!("page.css"),
        include_str!("page.js")
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, PAGE_RULES),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_DNS_PREFETCH_CONTROL, "off"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        doc,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct Ask {
    name: String,
    #[serde(default)]
    data: Value,
}

/// The page asks its extension something. The panel's own page passes it on.
pub async fn ask(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(a): Json<Ask>) -> ApiResult<Json<Value>> {
    can_open(&st, &user, &id)?;
    if a.name.len() > 100 {
        return Err(AppError::bad("That name is too long"));
    }
    let r = live(&id).ask(&a.name, a.data, &user.0).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "ok": r })))
}

/// The example extension with the guide, ready to change and upload.
pub async fn example(user: AuthUser) -> ApiResult<Response> {
    user.require_admin()?;
    let zip = package::pack(&example_files()).map_err(AppError::bad)?;
    Ok(([(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=\"player-greeter.zip\"")], zip).into_response())
}

pub fn example_files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("extension.json", include_str!("../../examples/extensions/player-greeter/extension.json")),
        ("main.js", include_str!("../../examples/extensions/player-greeter/main.js")),
        ("page.html", include_str!("../../examples/extensions/player-greeter/page.html")),
        ("GUIDE.md", GUIDE),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_a_good_extension() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("e.zip"), package::pack(&example_files()).unwrap()).unwrap();
        let m = package::unpack(&d.path().join("e.zip"), &d.path().join("out")).unwrap();
        assert_eq!(m.id, "player-greeter");
        assert!(d.path().join("out/page.html").exists());
    }

    /// The guide has to name everything there is, so it can't fall behind.
    #[test]
    fn the_guide_is_complete() {
        for (id, ..) in package::PERMISSIONS {
            assert!(GUIDE.contains(&format!("`{id}`")), "{id}");
        }
    }
}
