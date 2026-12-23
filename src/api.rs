//! Server list, creation, power actions, console, players, properties and settings.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::{read_properties, set_properties, Status};
use crate::store::{CatalogEntry, Edition, ServerConfig, Settings};
use crate::{install, AppState};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

fn server_json(st: &AppState, cfg: &ServerConfig) -> Value {
    let rt = st.manager.get(cfg);
    let status = rt.status();
    let pid = *rt.pid.lock().unwrap();
    let (cpu, mem) = pid.map(|p| st.process_stats(p)).unwrap_or((0.0, 0));
    let players: Vec<String> = rt.players.lock().unwrap().iter().cloned().collect();
    let started_at = *rt.started_at.lock().unwrap();
    let max_players = crate::runtime::property(&st.server_dir(&cfg.id).join("server.properties"), "max-players").and_then(|v| v.trim().parse::<u32>().ok());
    json!({
        "id": cfg.id, "name": cfg.name, "edition": cfg.edition, "flavor": cfg.flavor, "version": cfg.version,
        "port": cfg.port, "memory_mb": cfg.memory_mb, "java_args": cfg.java_args, "auto_start": cfg.auto_start,
        "created": cfg.created, "status": status, "cpu": cpu, "memory_used": mem, "players": players,
        "max_players": max_players, "started_at": started_at,
    })
}

pub async fn list_servers(State(st): State<AppState>, user: AuthUser) -> Json<Vec<Value>> {
    let servers = st.store.read(|d| d.servers.clone());
    Json(servers.iter().filter(|s| user.can_access(&s.id)).map(|s| server_json(&st, s)).collect())
}

pub async fn get_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct NewServer {
    name: String,
    edition: Edition,
    flavor: String,
    #[serde(default)]
    version: String,
    port: Option<u16>,
    memory_mb: Option<u32>,
    #[serde(default)]
    accept_eula: bool,
}

fn check_port(st: &AppState, port: u16, except: Option<&str>) -> ApiResult<()> {
    if port < 1024 {
        return Err(AppError::bad("Pick a port from 1024 up"));
    }
    let clash = st.store.read(|d| d.servers.iter().find(|s| Some(s.id.as_str()) != except && (s.port == port || (s.edition == Edition::Bedrock && s.port as u32 + 1 == port as u32))).map(|s| s.name.clone()));
    match clash {
        Some(n) => Err(AppError::conflict(format!("Port {port} is already used by {n}"))),
        None => Ok(()),
    }
}

pub async fn create_server(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewServer>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let name = n.name.trim().to_string();
    if name.is_empty() || name.len() > 60 {
        return Err(AppError::bad("Give the server a name of up to 60 characters"));
    }
    let flavor = n.flavor.to_lowercase();
    match (n.edition, flavor.as_str()) {
        (Edition::Java, "vanilla" | "paper" | "custom") | (Edition::Bedrock, "bedrock") => {}
        _ => return Err(AppError::bad("Java servers can be vanilla, paper or custom; Bedrock servers are bedrock")),
    }
    if !n.accept_eula {
        return Err(AppError::bad("You need to accept the Minecraft EULA to run a server"));
    }
    let default_port = if n.edition == Edition::Java { 25565 } else { 19132 };
    let port = match n.port {
        Some(p) => p,
        None => {
            let used: Vec<u16> = st.store.read(|d| d.servers.iter().flat_map(|s| [s.port, s.port.saturating_add(1)]).collect());
            (default_port..default_port + 100).step_by(2).find(|p| !used.contains(p)).unwrap_or(default_port)
        }
    };
    check_port(&st, port, None)?;
    let cfg = ServerConfig {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        edition: n.edition,
        flavor: flavor.clone(),
        version: if n.version.trim().is_empty() { "latest".into() } else { n.version.trim().to_string() },
        port,
        memory_mb: n.memory_mb.unwrap_or_else(|| st.store.read(|d| d.settings.default_memory_mb)).clamp(512, 65536),
        java_args: String::new(),
        auto_start: false,
        created: chrono::Utc::now().timestamp(),
    };
    let dir = st.server_dir(&cfg.id);
    std::fs::create_dir_all(&dir)?;
    if cfg.edition == Edition::Java {
        std::fs::write(dir.join("eula.txt"), "# Accepted in Rusty Panel (https://aka.ms/MinecraftEULA)\neula=true\n")?;
        set_properties(&dir.join("server.properties"), &[("server-port", port.to_string())])?;
    }
    st.store.write(|d| d.servers.push(cfg.clone()))?;
    if flavor != "custom" {
        start_install(&st, cfg.clone(), cfg.version.clone());
    } else {
        st.manager.get(&cfg).push("[Rusty Panel] Upload your server jar as server.jar in Files, then press Start.");
    }
    Ok(Json(server_json(&st, &cfg)))
}

/// Download or update the server software in the background, showing progress in the console.
pub fn start_install(st: &AppState, cfg: ServerConfig, version: String) {
    let rt = st.manager.get(&cfg);
    rt.set_status(Status::Installing);
    let st = st.clone();
    tokio::spawn(async move {
        let dir = st.server_dir(&cfg.id);
        let result = match cfg.edition {
            Edition::Java => install::install_java(&st.http, &cfg.flavor, &version, &dir, cfg.port, &rt).await,
            Edition::Bedrock => install::install_bedrock(&st.http, &dir, cfg.port, &rt).await,
        };
        match result {
            Ok(exact) => {
                let _ = st.store.write(|d| {
                    if let Some(s) = d.servers.iter_mut().find(|s| s.id == cfg.id) {
                        s.version = exact.clone();
                    }
                });
                rt.push(format!("[Rusty Panel] Installed version {exact}. Press Start when you're ready."));
            }
            Err(e) => {
                rt.push(format!("[Rusty Panel] Install failed: {e}"));
                let where_ = if cfg.edition == Edition::Bedrock { "the Bedrock server zip (Ubuntu version) from minecraft.net" } else { "a server jar" };
                rt.push(format!("[Rusty Panel] You can try again in Update Center, or upload {where_} there yourself."));
            }
        }
        rt.set_status(Status::Stopped);
    });
}

#[derive(Deserialize)]
pub struct ServerUpdate {
    name: Option<String>,
    port: Option<u16>,
    memory_mb: Option<u32>,
    java_args: Option<String>,
    auto_start: Option<bool>,
}

pub async fn update_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(u): Json<ServerUpdate>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    if let Some(p) = u.port {
        check_port(&st, p, Some(&id))?;
    }
    if u.java_args.as_deref().map(|a| a.contains("-jar")).unwrap_or(false) {
        return Err(AppError::bad("Java arguments can't include -jar"));
    }
    let cfg = st.store.write(|d| -> ApiResult<ServerConfig> {
        let s = d.servers.iter_mut().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        if let Some(n) = u.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            s.name = n.chars().take(60).collect();
        }
        if let Some(p) = u.port {
            s.port = p;
        }
        if let Some(m) = u.memory_mb {
            s.memory_mb = m.clamp(512, 65536);
        }
        if let Some(a) = u.java_args {
            s.java_args = a;
        }
        if let Some(a) = u.auto_start {
            s.auto_start = a;
        }
        Ok(s.clone())
    })??;
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    #[serde(default)]
    delete_backups: bool,
}

pub async fn delete_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<DeleteQuery>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let cfg = st.server(&id)?;
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before deleting it"));
    }
    st.store.write(|d| {
        d.servers.retain(|s| s.id != id);
        for u in d.users.iter_mut() {
            u.servers.retain(|s| s != &id);
        }
    })?;
    st.manager.remove(&id);
    let dir = st.server_dir(&id);
    if dir.exists() {
        std::fs::remove_dir_all(dir)?;
    }
    if q.delete_backups && st.backup_dir(&id).exists() {
        std::fs::remove_dir_all(st.backup_dir(&id))?;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Action {
    action: String,
}

pub async fn power(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(a): Json<Action>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    match a.action.as_str() {
        "start" => st.manager.start(&cfg, &dir).await.map_err(AppError::bad)?,
        "stop" => st.manager.stop(&cfg, Duration::from_secs(60)).await.map_err(AppError::bad)?,
        "restart" => {
            st.manager.stop(&cfg, Duration::from_secs(60)).await.map_err(AppError::bad)?;
            st.manager.start(&cfg, &dir).await.map_err(AppError::bad)?;
        }
        "kill" => st.manager.get(&cfg).kill(),
        _ => return Err(AppError::bad("Unknown action")),
    }
    Ok(Json(server_json(&st, &cfg)))
}

#[derive(Deserialize)]
pub struct CommandBody {
    command: String,
}

pub async fn command(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(c): Json<CommandBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    rt.push(format!("> {}", c.command.trim()));
    rt.send_command(&c.command).await.map_err(AppError::bad)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct ReinstallBody {
    #[serde(default)]
    version: String,
}

pub async fn reinstall(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ReinstallBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor == "custom" {
        return Err(AppError::bad("Custom servers are updated by uploading a new server.jar in Files"));
    }
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before updating it"));
    }
    let v = if b.version.trim().is_empty() { "latest".to_string() } else { b.version.trim().to_string() };
    start_install(&st, cfg.clone(), v);
    Ok(Json(server_json(&st, &cfg)))
}

/// Install server software from an uploaded file (a Bedrock server zip or a Java jar).
pub async fn install_upload(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    // Read the upload first, so the browser gets a clear answer instead of a broken connection.
    let staging = st.data_dir.join("tmp").join(uuid::Uuid::new_v4().to_string());
    let saved = crate::files::save_multipart(&staging, mp).await?;
    if rt.status() != Status::Stopped {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(AppError::conflict("Stop the server before installing new server files"));
    }
    let file = saved.first().cloned().ok_or_else(|| AppError::bad("Pick a file to upload"))?;
    rt.set_status(Status::Installing);
    rt.push(format!("[Rusty Panel] Installing server files from {}...", file.file_name().unwrap_or_default().to_string_lossy()));
    let dir = st.server_dir(&id);
    let (edition, port) = (cfg.edition, cfg.port);
    let result = tokio::task::spawn_blocking(move || install::install_uploaded(edition, &file, &dir, port)).await;
    let _ = std::fs::remove_dir_all(&staging);
    rt.set_status(Status::Stopped);
    let version = result?.map_err(|e| {
        rt.push(format!("[Rusty Panel] Install failed: {e}"));
        AppError::bad(e.to_string())
    })?;
    if cfg.edition == Edition::Bedrock && !version.is_empty() {
        st.store.write(|d| {
            if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
                s.version = version.clone();
            }
        })?;
    }
    rt.push("[Rusty Panel] Server files installed. Press Start when you're ready.");
    Ok(Json(server_json(&st, &st.server(&id)?)))
}

/// Live console: sends the history, then every new line; takes commands typed in the browser.
pub async fn console_ws(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    Ok(ws.on_upgrade(move |socket| console_loop(socket, rt)))
}

async fn console_loop(mut socket: WebSocket, rt: std::sync::Arc<crate::runtime::Runtime>) {
    let mut rx = rt.tx.subscribe();
    let hello = json!({ "t": "history", "d": rt.history(), "status": rt.status() });
    if socket.send(Message::Text(hello.to_string().into())).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            msg = rx.recv() => {
                let frame = match msg {
                    Ok(line) => match line.strip_prefix("\u{1}status:") {
                        Some(s) => json!({ "t": "status", "d": s }),
                        None => json!({ "t": "line", "d": line }),
                    },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                };
                if socket.send(Message::Text(frame.to_string().into())).await.is_err() { break; }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        let cmd = t.to_string();
                        if !cmd.trim().is_empty() {
                            rt.push(format!("> {}", cmd.trim()));
                            if let Err(e) = rt.send_command(&cmd).await {
                                rt.push(format!("[Rusty Panel] {e}"));
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
}

#[derive(Deserialize)]
pub struct PlayerAction {
    action: String,
    name: String,
}

pub async fn player_action(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(p): Json<PlayerAction>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let name = p.name.trim();
    if name.is_empty() || name.len() > 32 || name.contains(['\n', '\r']) {
        return Err(AppError::bad("That isn't a player name"));
    }
    let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.to_string() };
    let cmd = match (cfg.edition, p.action.as_str()) {
        (_, "kick") => format!("kick {quoted}"),
        (_, "op") => format!("op {quoted}"),
        (_, "deop") => format!("deop {quoted}"),
        (Edition::Java, "ban") => format!("ban {quoted}"),
        (Edition::Java, "pardon") => format!("pardon {quoted}"),
        (Edition::Java, "whitelist") => format!("whitelist add {quoted}"),
        (Edition::Bedrock, "whitelist") => format!("allowlist add {quoted}"),
        (Edition::Java, "unwhitelist") => format!("whitelist remove {quoted}"),
        (Edition::Bedrock, "unwhitelist") => format!("allowlist remove {quoted}"),
        _ => return Err(AppError::bad("That action isn't available for this server")),
    };
    let rt = st.manager.get(&cfg);
    rt.push(format!("> {cmd}"));
    rt.send_command(&cmd).await.map_err(AppError::bad)?;
    if cfg.edition == Edition::Java {
        let _ = rt.send_command("list").await;
    }
    Ok(Json(json!({ "ok": true })))
}

/// Players that have been on the server before, read from the server's own files.
pub async fn known_players(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let dir = st.server_dir(&id);
    let read_names = |file: &str, key: &str| -> Vec<String> {
        std::fs::read_to_string(dir.join(file))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| e[key].as_str().map(String::from))
            .collect()
    };
    let out = match cfg.edition {
        Edition::Java => json!({
            "ops": read_names("ops.json", "name"),
            "banned": read_names("banned-players.json", "name"),
            "whitelist": read_names("whitelist.json", "name"),
            "seen": read_names("usercache.json", "name"),
        }),
        Edition::Bedrock => json!({
            "ops": [], "banned": [],
            "whitelist": read_names("allowlist.json", "name"),
            "seen": [],
        }),
    };
    Ok(Json(out))
}

pub async fn get_properties(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    st.server(&id)?;
    let props = read_properties(&st.server_dir(&id).join("server.properties"));
    Ok(Json(json!({ "properties": props })))
}

#[derive(Deserialize)]
pub struct PropsBody {
    properties: Vec<(String, String)>,
}

pub async fn put_properties(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<PropsBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let mut pairs: Vec<(&str, String)> = Vec::new();
    for (k, v) in &b.properties {
        if k.is_empty() || k.contains(['=', '\n', '\r']) || v.contains(['\n', '\r']) {
            return Err(AppError::bad(format!("'{k}' isn't a valid setting")));
        }
        if k == "server-port" {
            continue; // The panel's port setting decides this.
        }
        pairs.push((k.as_str(), v.clone()));
    }
    set_properties(&st.server_dir(&cfg.id).join("server.properties"), &pairs)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn versions(State(st): State<AppState>, _user: AuthUser, Path(flavor): Path<String>) -> ApiResult<Json<Value>> {
    let v = install::versions(&st.http, &flavor).await.map_err(|e| AppError::bad(format!("Couldn't load versions: {e}")))?;
    Ok(Json(json!({ "versions": v })))
}

pub async fn system(State(st): State<AppState>, _user: AuthUser) -> Json<Value> {
    let (cpu, used, total) = st.host_stats();
    let running = st.manager.all().iter().filter(|r| r.status() == Status::Running).count();
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"), "cpu": cpu, "memory_used": used, "memory_total": total,
        "servers": st.store.read(|d| d.servers.len()), "running": running,
    }))
}

/// Look of the panel; public so the sign-in page can use it too.
pub async fn appearance(State(st): State<AppState>) -> Json<Value> {
    let s = st.store.read(|d| d.settings.clone());
    Json(json!({ "panel_name": s.panel_name, "theme": s.theme, "accent": s.accent }))
}

fn settings_json(s: &Settings) -> Value {
    json!({
        "panel_name": s.panel_name, "theme": s.theme, "accent": s.accent,
        "default_memory_mb": s.default_memory_mb, "max_backups": s.max_backups,
        "bedrock_catalog": s.bedrock_catalog,
        "curseforge_key_set": !s.curseforge_api_key.trim().is_empty() || std::env::var("CURSEFORGE_API_KEY").map(|k| !k.trim().is_empty()).unwrap_or(false),
        "curseforge_key_from_env": s.curseforge_api_key.trim().is_empty() && std::env::var("CURSEFORGE_API_KEY").map(|k| !k.trim().is_empty()).unwrap_or(false),
    })
}

pub async fn get_settings(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(settings_json(&st.store.read(|d| d.settings.clone()))))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    bedrock_catalog: Option<Vec<CatalogEntry>>,
    /// A new key; an empty string removes the saved key.
    curseforge_api_key: Option<String>,
    panel_name: Option<String>,
    theme: Option<String>,
    accent: Option<String>,
    default_memory_mb: Option<u32>,
    max_backups: Option<u32>,
}

pub async fn put_settings(State(st): State<AppState>, user: AuthUser, Json(b): Json<SettingsBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if let Some(k) = &b.curseforge_api_key {
        if k.len() > 200 || k.chars().any(|c| c.is_control()) {
            return Err(AppError::bad("That doesn't look like a CurseForge API key"));
        }
    }
    if let Some(n) = &b.panel_name {
        if n.trim().is_empty() || n.chars().count() > 40 {
            return Err(AppError::bad("The panel name needs 1 to 40 characters"));
        }
    }
    if let Some(t) = &b.theme {
        if t != "dark" && t != "light" {
            return Err(AppError::bad("The theme is dark or light"));
        }
    }
    if let Some(a) = &b.accent {
        if !(a.len() == 7 && a.starts_with('#') && a[1..].chars().all(|c| c.is_ascii_hexdigit())) {
            return Err(AppError::bad("Pick the accent colour as #rrggbb"));
        }
    }
    if let Some(m) = b.default_memory_mb {
        if !(512..=65536).contains(&m) {
            return Err(AppError::bad("Default memory is 512 to 65536 MB"));
        }
    }
    if b.max_backups.map(|m| m > 1000).unwrap_or(false) {
        return Err(AppError::bad("Keep at most 1000 backups, or 0 to keep them all"));
    }
    for c in b.bedrock_catalog.iter().flatten() {
        let ok = c.repo.split('/').count() == 2 && c.repo.chars().all(|ch| ch.is_ascii_alphanumeric() || "-_./".contains(ch)) && !c.repo.contains("..");
        if !ok || c.name.trim().is_empty() {
            return Err(AppError::bad(format!("'{}' needs a name and a GitHub repo written as owner/repo", c.name)));
        }
    }
    let s = st.store.write(|d| {
        if let Some(c) = b.bedrock_catalog {
            d.settings.bedrock_catalog = c;
        }
        if let Some(k) = b.curseforge_api_key {
            d.settings.curseforge_api_key = k.trim().to_string();
        }
        if let Some(n) = b.panel_name {
            d.settings.panel_name = n.trim().to_string();
        }
        if let Some(t) = b.theme {
            d.settings.theme = t;
        }
        if let Some(a) = b.accent {
            d.settings.accent = a.to_lowercase();
        }
        if let Some(m) = b.default_memory_mb {
            d.settings.default_memory_mb = m;
        }
        if let Some(m) = b.max_backups {
            d.settings.max_backups = m;
        }
        d.settings.clone()
    })?;
    Ok(Json(settings_json(&s)))
}
