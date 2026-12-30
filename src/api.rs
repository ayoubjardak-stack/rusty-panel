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

fn server_json(st: &AppState, cfg: &ServerConfig) -> Value {
    let rt = st.manager.get(cfg);
    let status = rt.status();
    let pid = *rt.pid.lock().unwrap();
    let is_bot = cfg.edition == Edition::Bot;
    let (cpu, mem) = pid.map(|p| if is_bot { st.group_stats(p) } else { st.process_stats(p) }).unwrap_or((0.0, 0));
    let players: Vec<String> = rt.players.lock().unwrap().iter().cloned().collect();
    let started_at = *rt.started_at.lock().unwrap();
    let max_players = if is_bot { None } else { crate::runtime::property(&st.server_dir(&cfg.id).join("server.properties"), "max-players").and_then(|v| v.trim().parse::<u32>().ok()) };
    json!({
        "bot_main": cfg.bot_main, "isolated": if is_bot { json!(crate::sandbox::available()) } else { Value::Null },
        "discord": cfg.discord,
        "id": cfg.id, "name": cfg.name, "edition": cfg.edition, "flavor": cfg.flavor, "version": cfg.version,
        "port": cfg.port, "memory_mb": cfg.memory_mb, "java_args": cfg.java_args, "auto_start": cfg.auto_start,
        "created": cfg.created, "status": status, "cpu": cpu, "memory_used": mem, "players": players,
        "max_players": max_players, "started_at": started_at,
        "exec_command": cfg.exec_command, "default_command": crate::runtime::launch_line(&ServerConfig { exec_command: String::new(), ..cfg.clone() }, &st.server_dir(&cfg.id)),
        "stop_command": cfg.stop_command, "autostart_delay": cfg.autostart_delay, "shutdown_timeout": cfg.shutdown_timeout,
        "ignored_exit_codes": cfg.ignored_exit_codes, "log_days": cfg.log_days, "crash_detection": cfg.crash_detection,
        "count_players": cfg.count_players, "show_on_status": cfg.show_on_status,
        "addons": crate::flavors::addons(&cfg.flavor),
        "public_ip": cfg.public_ip,
        "bedrock_port": cfg.bedrock_port,
        "proxy_servers": cfg.proxy_servers,
        "proxy_everyone_server": cfg.proxy_everyone_server,
        "proxy_server_players": cfg.proxy_server_players,
        "behind_proxy": behind_proxy(st, &cfg.id),
        "port_open": port_open(cfg),
        "backup_exclude": cfg.backup_exclude, "backup_compress": cfg.backup_compress, "backup_before_update": cfg.backup_before_update,
        "java_version": cfg.java_version, "java_auto": crate::java::auto(cfg), "java_system": crate::java::system_major(),
        "flavor_label": crate::flavors::get(&cfg.flavor).or_else(|| crate::flavors::get_bedrock(&cfg.flavor)).or_else(|| crate::bots::get(&cfg.flavor)).map(|f| f.label).unwrap_or(if cfg.edition == Edition::Bedrock { "Bedrock" } else { "Custom" }),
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
    bedrock_port: Option<u16>,
    /// Bots: start with a small working example.
    #[serde(default)]
    example: bool,
}

/// Write down that the owner accepted Minecraft's EULA for this server.
pub fn accept_eula(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::write(dir.join("eula.txt"), "# Accepted in Rusty Panel (https://aka.ms/MinecraftEULA)\neula=true\n")
}

pub fn check_port(st: &AppState, port: u16, except: Option<&str>) -> ApiResult<()> {
    if port < 1024 {
        return Err(AppError::bad("Pick a port from 1024 up"));
    }
    let clash = st.store.read(|d| {
        d.servers
            .iter()
            .find(|s| Some(s.id.as_str()) != except && (s.port == port || (crate::flavors::bedrock_ports(s.edition, &s.flavor) && s.port as u32 + 1 == port as u32) || (s.bedrock_port > 0 && s.bedrock_port == port)))
            .map(|s| s.name.clone())
    });
    match clash {
        Some(n) => Err(AppError::conflict(format!("Port {port} is already used by {n}"))),
        None => Ok(()),
    }
}

/// The first free port for a new server, inside the ports Docker opens.
pub fn free_port(st: &AppState, edition: Edition) -> u16 {
    let (first, last) = port_choice_range(edition);
    let used: Vec<u16> = st.store.read(|d| {
        d.servers
            .iter()
            .flat_map(|s| {
                let mut v = if crate::flavors::bedrock_ports(s.edition, &s.flavor) { vec![s.port, s.port.saturating_add(1)] } else { vec![s.port] };
                if s.bedrock_port > 0 {
                    v.push(s.bedrock_port);
                }
                v
            })
            .collect()
    });
    let step = if edition == Edition::Java { 1 } else { 2 };
    let need: u16 = if edition == Edition::Java { 0 } else { 1 };
    (first..=last.saturating_sub(need)).step_by(step).find(|p| !used.contains(p) && !used.contains(&(p + need))).unwrap_or(first)
}

pub async fn create_server(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewServer>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let name = n.name.trim().to_string();
    if name.is_empty() || name.len() > 60 {
        return Err(AppError::bad("Give the server a name of up to 60 characters"));
    }
    let flavor = n.flavor.to_lowercase();
    if n.edition == Edition::Bot {
        let cfg = crate::bots::create(&st, name, &flavor, &n.version, n.memory_mb, n.example)?;
        return Ok(Json(server_json(&st, &cfg)));
    }
    let ok = match n.edition {
        Edition::Bot => false,
        Edition::Java => crate::flavors::get(&flavor).is_some(),
        Edition::Bedrock => crate::flavors::get_bedrock(&flavor).is_some(),
    };
    if !ok {
        return Err(AppError::bad("Pick a server type from the list"));
    }
    // WaterdogPE runs on Java, but players join it like a Bedrock server.
    let mut n = n;
    if flavor == "waterdogpe" {
        n.edition = Edition::Java;
    }
    let port_edition = if flavor == "waterdogpe" { Edition::Bedrock } else { n.edition };
    if needs_eula(&flavor) && !n.accept_eula {
        return Err(AppError::bad("You need to accept the Minecraft EULA to run this server, because it runs Mojang's server software"));
    }
    let port = n.port.unwrap_or_else(|| free_port(&st, port_edition));
    check_port(&st, port, None)?;
    // Java + Bedrock servers also get a Bedrock port.
    let bedrock_port = if n.edition == Edition::Java && crate::flavors::takes_bedrock(&flavor) {
        let p = n.bedrock_port.unwrap_or_else(|| free_port(&st, Edition::Bedrock));
        check_port(&st, p, None)?;
        if p == port {
            return Err(AppError::bad("The Java and Bedrock ports must be different"));
        }
        p
    } else {
        0
    };
    let cfg = ServerConfig::new(
        name,
        n.edition,
        flavor.clone(),
        if n.version.trim().is_empty() { "latest".into() } else { n.version.trim().to_string() },
        port,
        n.memory_mb.unwrap_or_else(|| st.store.read(|d| d.settings.default_memory_mb)).clamp(512, 65536),
    );
    let mut cfg = cfg;
    cfg.bedrock_port = bedrock_port;
    if flavor == "waterdogpe" {
        // WaterdogPE shuts down with "end".
        cfg.stop_command = "end".into();
    }
    let dir = st.server_dir(&cfg.id);
    std::fs::create_dir_all(&dir)?;
    if cfg.edition == Edition::Java && flavor != "pumpkin" && flavor != "velocity" && flavor != "waterdogpe" {
        accept_eula(&dir)?;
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
    start_install_with(st, cfg, version, vec![], false);
}

/// The same, then get plugins from Modrinth, and start the server if asked.
pub fn start_install_with(st: &AppState, cfg: ServerConfig, version: String, plugins: Vec<&'static str>, start: bool) {
    let rt = st.manager.get(&cfg);
    rt.set_cancel(false);
    rt.set_status(Status::Installing);
    let st = st.clone();
    tokio::spawn(async move {
        let dir = st.server_dir(&cfg.id);
        let installed_before = dir.join("server.jar").exists() || dir.join("bedrock_server").exists() || dir.join("libraries").exists() || dir.join("pumpkin").exists();
        if cfg.backup_before_update && installed_before {
            rt.push("[Rusty Panel] Making a backup before the update...");
            if let Err(e) = crate::backups::make_backup(&st, &cfg).await {
                rt.push(format!("[Rusty Panel] The backup failed ({e}), so the update was stopped. Turn off \"Back up before updates\" in Config to update anyway."));
                rt.set_status(Status::Stopped);
                return;
            }
        }
        let result = match cfg.edition {
            Edition::Bot => Err("Bots are set up another way".into()),
            Edition::Java => install::install_java(&st.http, &cfg.flavor, &version, &dir, cfg.port, &rt).await,
            Edition::Bedrock if cfg.flavor == "betteraltay" => crate::flavors::install_betteraltay(&st.http, &dir, cfg.port, &rt).await,
            Edition::Bedrock if cfg.flavor == "pocketmine" => crate::flavors::install_pocketmine(&st.http, &dir, cfg.port, &rt).await,
            Edition::Bedrock => install::install_bedrock(&st.http, &dir, cfg.port, &rt).await,
        };
        match result {
            Ok(exact) => {
                let _ = st.store.write(|d| {
                    if let Some(s) = d.servers.iter_mut().find(|s| s.id == cfg.id) {
                        s.version = exact.clone();
                    }
                });
                let minecraft = (cfg.flavor != "velocity").then_some(exact.as_str());
                let loaders = crate::flavors::modrinth_loaders(&cfg.flavor);
                for slug in plugins {
                    if let Err(e) = crate::flavors::install_modrinth(&st.http, slug, loaders, minecraft, &dir.join("plugins"), &rt).await {
                        if e.to_string() == crate::install::CANCELLED {
                            rt.push("[Rusty Panel] Cancelled. The rest of the plugins weren't downloaded.");
                            rt.set_status(Status::Stopped);
                            return;
                        }
                        rt.push(format!("[Rusty Panel] Couldn't get the plugin {e}. The server works without it. You can add it later in the Add-on store."));
                    }
                }
                rt.push(format!("[Rusty Panel] Installed version {exact}.{}", if start { "" } else { " Press Start when you're ready." }));
                rt.emit("install", format!("Installed version {exact}."));
                if start {
                    rt.set_status(Status::Stopped);
                    if let Ok(cfg) = st.server(&cfg.id) {
                        let _ = st.manager.start(&cfg, &dir).await;
                    }
                    return;
                }
            }
            Err(e) if e.to_string() == crate::install::CANCELLED => {
                rt.push("[Rusty Panel] Install cancelled. You can start it again in Update Center.");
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
    exec_command: Option<String>,
    stop_command: Option<String>,
    autostart_delay: Option<u32>,
    shutdown_timeout: Option<u32>,
    ignored_exit_codes: Option<String>,
    log_days: Option<u32>,
    crash_detection: Option<bool>,
    count_players: Option<bool>,
    show_on_status: Option<bool>,
    java_version: Option<String>,
    backup_exclude: Option<Vec<String>>,
    backup_compress: Option<bool>,
    backup_before_update: Option<bool>,
    public_ip: Option<String>,
    bedrock_port: Option<u16>,
    proxy_servers: Option<Vec<String>>,
    proxy_everyone_server: Option<bool>,
    proxy_server_players: Option<Vec<String>>,
    bot_main: Option<String>,
}

pub async fn update_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(u): Json<ServerUpdate>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let is_bot = st.server(&id)?.edition == Edition::Bot;
    // A bot has no port unless it has a web page.
    if let Some(p) = u.port.filter(|p| !(is_bot && *p == 0)) {
        check_port(&st, p, Some(&id))?;
    }
    let bot_main = u.bot_main.as_deref().map(crate::bots::check_main).transpose().map_err(AppError::bad)?;
    if u.proxy_servers.is_some() && st.server(&id)?.flavor == "velocity" {
        let cfg = st.server(&id)?;
        let all = st.store.read(|d| d.servers.clone());
        for x in u.proxy_servers.iter().flatten() {
            let s = all.iter().find(|s| &s.id == x).ok_or_else(|| AppError::bad("Pick servers from the list"))?;
            crate::velocity::check_backend(&cfg, s, &all).map_err(AppError::bad)?;
        }
    } else if let Some(list) = &u.proxy_servers {
        let cfg = st.server(&id)?;
        if cfg.flavor != "waterdogpe" {
            return Err(AppError::bad("Only a proxy has servers behind it"));
        }
        let bad = st.store.read(|d| list.iter().find(|x| *x == &id || !d.servers.iter().any(|s| &s.id == *x && s.edition == Edition::Bedrock)).cloned());
        if bad.is_some() {
            return Err(AppError::bad("Pick Bedrock servers from the list"));
        }
    }
    let players: Option<Vec<String>> = match &u.proxy_server_players {
        None => None,
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for n in list.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
                if n.chars().count() > 32 || n.chars().any(|c| c.is_control()) {
                    return Err(AppError::bad(format!("\"{n}\" isn't a player name")));
                }
                if !out.iter().any(|x| x == n) {
                    out.push(n.to_string());
                }
            }
            if out.len() > 100 {
                return Err(AppError::bad("That's too many names"));
            }
            Some(out)
        }
    };
    if let Some(p) = u.bedrock_port.filter(|p| *p > 0) {
        check_port(&st, p, Some(&id))?;
        if Some(p) == u.port || (u.port.is_none() && st.server(&id)?.port == p) {
            return Err(AppError::bad("The Java and Bedrock ports must be different"));
        }
    }
    if u.java_args.as_deref().map(|a| a.contains("-jar")).unwrap_or(false) {
        return Err(AppError::bad("Java arguments can't include -jar"));
    }
    for (what, v) in [("start command", &u.exec_command), ("stop command", &u.stop_command), ("ignored exit codes", &u.ignored_exit_codes)] {
        if v.as_deref().map(|x| x.contains(['\n', '\r']) || x.len() > 1000).unwrap_or(false) {
            return Err(AppError::bad(format!("The {what} must be one line")));
        }
    }
    if let Some(codes) = &u.ignored_exit_codes {
        if codes.split(',').map(str::trim).filter(|c| !c.is_empty()).any(|c| c.parse::<i32>().is_err()) {
            return Err(AppError::bad("Write ignored exit codes as numbers with commas, like 0, 130"));
        }
    }
    if let Some(j) = &u.java_version {
        let ok = j == "auto" || j == "system" || j.parse::<u32>().map(|m| crate::java::CHOICES.contains(&m)).unwrap_or(false);
        if !ok {
            return Err(AppError::bad("Pick Auto, System or a Java version from the list"));
        }
    }
    if let Some(ip) = u.public_ip.as_deref().map(str::trim).filter(|ip| !ip.is_empty()) {
        if ip.parse::<std::net::IpAddr>().is_err() {
            return Err(AppError::bad("Write the address as numbers, like 192.168.1.20"));
        }
    }
    // Only admins may change what program the panel runs.
    if u.exec_command.as_deref().map(|c| !c.trim().is_empty()).unwrap_or(false) {
        user.require_admin()?;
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
            s.memory_mb = m.clamp(if is_bot { 64 } else { 512 }, 65536);
        }
        if let Some(a) = u.java_args {
            s.java_args = a;
        }
        if let Some(a) = u.auto_start {
            s.auto_start = a;
        }
        if let Some(v) = bot_main {
            s.bot_main = v;
        }
        if let Some(v) = u.exec_command {
            s.exec_command = v.trim().to_string();
        }
        if let Some(v) = u.stop_command {
            s.stop_command = if v.trim().is_empty() { if is_bot { crate::bots::STOP_SIGNAL.into() } else { "stop".into() } } else { v.trim().to_string() };
        }
        if let Some(v) = u.autostart_delay {
            s.autostart_delay = v.min(3600);
        }
        if let Some(v) = u.shutdown_timeout {
            s.shutdown_timeout = v.clamp(5, 3600);
        }
        if let Some(v) = u.ignored_exit_codes {
            s.ignored_exit_codes = v.trim().to_string();
        }
        if let Some(v) = u.log_days {
            s.log_days = v.min(3650);
        }
        if let Some(v) = u.crash_detection {
            s.crash_detection = v;
        }
        if let Some(v) = u.count_players {
            s.count_players = v;
        }
        if let Some(v) = u.show_on_status {
            s.show_on_status = v;
        }
        if let Some(v) = u.java_version {
            s.java_version = v;
        }
        if let Some(v) = u.backup_exclude {
            s.backup_exclude = v.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && p.len() < 300).take(100).collect();
        }
        if let Some(v) = u.backup_compress {
            s.backup_compress = v;
        }
        if let Some(v) = u.backup_before_update {
            s.backup_before_update = v;
        }
        if let Some(v) = u.public_ip {
            s.public_ip = v.trim().to_string();
        }
        if let Some(p) = u.bedrock_port {
            if crate::flavors::takes_bedrock(&s.flavor) && p > 0 {
                s.bedrock_port = p;
            }
        }
        if let Some(list) = &u.proxy_servers {
            let mut l: Vec<String> = Vec::new();
            for x in list {
                if !l.contains(x) {
                    l.push(x.clone());
                }
            }
            s.proxy_servers = l;
        }
        if let Some(v) = &players {
            s.proxy_server_players = v.clone();
        }
        if let Some(v) = u.proxy_everyone_server {
            s.proxy_everyone_server = v;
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
        // Setting up a bot can take minutes, so the browser doesn't wait for it.
        "start" | "restart" if cfg.edition == Edition::Bot => {
            if a.action == "start" && st.manager.get(&cfg).status() != Status::Stopped {
                return Err(AppError::conflict("The bot is already running or being set up"));
            }
            let (st, cfg, dir) = (st.clone(), cfg.clone(), dir.clone());
            tokio::spawn(async move {
                if st.manager.stop(&cfg, None).await.is_ok() {
                    let _ = st.manager.start(&cfg, &dir).await;
                }
            });
        }
        "start" => st.manager.start(&cfg, &dir).await.map_err(AppError::bad)?,
        "stop" => st.manager.stop(&cfg, None).await.map_err(AppError::bad)?,
        "restart" => {
            st.manager.stop(&cfg, None).await.map_err(AppError::bad)?;
            st.manager.start(&cfg, &dir).await.map_err(AppError::bad)?;
        }
        "kill" => st.manager.get(&cfg).kill(),
        _ => return Err(AppError::bad("Unknown action")),
    }
    let what = match a.action.as_str() { "start" => "Started the server", "stop" => "Stopped the server", "restart" => "Restarted the server", _ => "Killed the server" };
    crate::events::audit(&st, &user.0.username, what, &id, "");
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
    if let Some(h) = proxy_hint(&cfg.flavor, &c.command) {
        rt.push(h);
    }
    crate::events::audit(&st, &user.0.username, "Sent a command", &id, c.command.trim());
    Ok(Json(json!({ "ok": true })))
}

/// A tip for commands that WaterdogPE's console doesn't have or can't do.
pub fn proxy_hint(flavor: &str, cmd: &str) -> Option<String> {
    if flavor != "waterdogpe" {
        return None;
    }
    let cmd = cmd.trim().trim_start_matches('/');
    let first = cmd.split_whitespace().next().unwrap_or("").to_lowercase();
    let tip = match first.as_str() {
        "op" | "deop" | "kick" | "ban" | "pardon" | "allowlist" | "whitelist" => {
            "WaterdogPE has no such command. Use the Players tab of the server behind the proxy instead. It handles names with spaces."
        }
        "list" => "WaterdogPE's command for this is wdlist.",
        "stop" => "WaterdogPE's command to stop is end, or use the Stop button.",
        "server" | "send" if cmd.contains('"') || cmd.split_whitespace().count() > 3 => {
            "WaterdogPE's console can't take a name with spaces. In the game, the player can type /server name to move themselves."
        }
        _ => return None,
    };
    Some(format!("[Rusty Panel] {tip}"))
}

/// WaterdogPE: its own settings from config.yml.
pub async fn waterdog_settings(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("These are WaterdogPE settings"));
    }
    let path = st.server_dir(&id).join("config.yml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(Json(json!({ "exists": path.exists(), "settings": crate::proxy::read_settings(&text) })))
}

pub async fn save_waterdog_settings(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(s): Json<crate::proxy::WaterdogSettings>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("These are WaterdogPE settings"));
    }
    if s.motd.chars().count() > 120 || s.sub_motd.chars().count() > 120 || s.name.chars().count() > 60 {
        return Err(AppError::bad("Keep the messages under 120 characters and the name under 60"));
    }
    if s.max_players == 0 || s.max_players > 10000 {
        return Err(AppError::bad("Max players must be from 1 to 10000"));
    }
    let dir = st.server_dir(&id);
    let path = dir.join("config.yml");
    if !path.exists() {
        let backends: Vec<(String, u16)> = st.store.read(|d| cfg.proxy_servers.iter().filter_map(|x| d.servers.iter().find(|v| &v.id == x).map(|v| (v.name.clone(), v.port))).collect());
        crate::proxy::prepare_waterdog(&dir, cfg.port, &backends, cfg.proxy_everyone_server, &cfg.proxy_server_players)?;
    }
    let text = std::fs::read_to_string(&path)?;
    std::fs::write(&path, crate::proxy::write_settings(&text, &s))?;
    crate::events::audit(&st, &user.0.username, "Changed WaterdogPE settings", &id, "");
    Ok(Json(json!({ "exists": true, "settings": crate::proxy::read_settings(&std::fs::read_to_string(&path)?) })))
}

fn level_dat(st: &AppState, id: &str) -> std::path::PathBuf {
    crate::addons::world_dir(&st.server_dir(id)).join("level.dat")
}

/// Bedrock only: is Beta APIs on for the world?
/// WaterdogPE's config.yml without its comment lines, for the editor in Config.
pub async fn waterdog_config(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("This is WaterdogPE's settings file"));
    }
    let path = st.server_dir(&id).join("config.yml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(Json(json!({ "exists": path.exists(), "text": crate::proxy::without_comments(&text) })))
}

#[derive(Deserialize)]
pub struct ConfigText {
    text: String,
}

/// Save config.yml from the editor. The old file is kept as config.yml.bak.
pub async fn save_waterdog_config(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ConfigText>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.flavor != "waterdogpe" {
        return Err(AppError::bad("This is WaterdogPE's settings file"));
    }
    let text = b.text.replace("\r\n", "\n");
    crate::proxy::check_config(&text).map_err(AppError::bad)?;
    let dir = st.server_dir(&id);
    let path = dir.join("config.yml");
    if path.exists() {
        std::fs::copy(&path, dir.join("config.yml.bak"))?;
    }
    let text = if text.ends_with('\n') { text } else { text + "\n" };
    std::fs::write(&path, text)?;
    crate::events::audit(&st, &user.0.username, "Edited WaterdogPE's config.yml", &id, &cfg.name);
    Ok(Json(json!({ "ok": true })))
}

pub async fn beta_apis(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.edition != Edition::Bedrock {
        return Err(AppError::bad("Beta APIs is a Bedrock world setting"));
    }
    let dat = level_dat(&st, &id);
    let in_world = if dat.exists() { crate::nbt::beta_apis_on(&dat).ok() } else { None };
    Ok(Json(json!({
        "on": cfg.beta_apis || in_world == Some(true),
        "in_world": in_world == Some(true),
        "world_exists": dat.exists(),
        "pending": cfg.beta_apis && in_world != Some(true),
    })))
}

/// Bedrock only: turn Beta APIs on for the world. There is no way back.
pub async fn enable_beta_apis(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.edition != Edition::Bedrock {
        return Err(AppError::bad("Beta APIs is a Bedrock world setting"));
    }
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before turning on Beta APIs"));
    }
    let dat = level_dat(&st, &id);
    let changed_now = if dat.exists() {
        crate::nbt::enable_beta_apis(&dat).map_err(|e| AppError::bad(format!("Couldn't change the world's level.dat: {e}")))?;
        true
    } else {
        false
    };
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.beta_apis = true;
        }
    })?;
    let rt = st.manager.get(&cfg);
    rt.push(if changed_now {
        "[Rusty Panel] Beta APIs is now on for this world. It can't be turned off.".to_string()
    } else {
        "[Rusty Panel] Beta APIs will be turned on for this world the first time it exists: start the server once, stop it, and start it again.".to_string()
    });
    crate::events::audit(&st, &user.0.username, "Turned on Beta APIs", &id, "");
    Ok(Json(json!({ "on": true, "in_world": changed_now, "world_exists": dat.exists(), "pending": !changed_now })))
}

#[derive(Deserialize)]
pub struct ReinstallBody {
    #[serde(default)]
    version: String,
}

pub async fn reinstall(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ReinstallBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    if cfg.edition == Edition::Bot {
        if st.manager.get(&cfg).status() != Status::Stopped {
            return Err(AppError::conflict("Stop the bot before setting it up again"));
        }
        let mut cfg = cfg;
        if !b.version.trim().is_empty() {
            cfg.version = b.version.trim().to_string();
        }
        crate::bots::start_setup(&st, cfg.clone(), true);
        return Ok(Json(server_json(&st, &cfg)));
    }
    if cfg.flavor == "custom" {
        return Err(AppError::bad("Custom servers are updated by uploading a new server.jar in Files"));
    }
    if st.manager.get(&cfg).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before updating it"));
    }
    let mut v = if b.version.trim().is_empty() { "latest".to_string() } else { b.version.trim().to_string() };
    // A Java + Bedrock server whose world is newer than what Geyser works with keeps its version:
    // Minecraft can't open a world in an older version. The update then gets the newest plugins.
    if cfg.flavor == "crossplay" && v == "latest" && !cfg.version.is_empty() && !crate::update::within(&cfg.version, &crate::update::crossplay_max(&st.http).await) {
        v = cfg.version.clone();
    }
    start_install(&st, cfg.clone(), v);
    Ok(Json(server_json(&st, &cfg)))
}

/// The Cancel button while a server is installing.
pub async fn cancel_install(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    if rt.status() != Status::Installing && rt.status() != Status::Starting {
        return Err(AppError::conflict("Nothing is downloading for this server"));
    }
    rt.set_cancel(true);
    rt.push("[Rusty Panel] Cancelling...");
    Ok(Json(json!({ "ok": true })))
}

/// Install server software from an uploaded file (a Bedrock server zip or a Java jar).
pub async fn install_upload(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    crate::bots::guard(&st, &user, &id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    // Read the upload first, so the browser gets a clear answer instead of a broken connection.
    let staging = st.data_dir.join("tmp").join(uuid::Uuid::new_v4().to_string());
    let saved = crate::files::save_multipart(&staging, mp).await?;
    if rt.status() != Status::Stopped {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(AppError::conflict("Stop the server before installing new server files"));
    }
    if cfg.edition == Edition::Bot {
        let (dir, s) = (st.server_dir(&id), saved.clone());
        let placed = tokio::task::spawn_blocking(move || crate::bots::place_upload(&s, &dir)).await;
        let _ = std::fs::remove_dir_all(&staging);
        let n = placed??;
        rt.push(format!("[Rusty Panel] Uploaded {n} {}.", if n == 1 { "file" } else { "files" }));
        crate::bots::start_setup(&st, cfg.clone(), false);
        return Ok(Json(server_json(&st, &cfg)));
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
    rt.emit("install", "Server files were uploaded and installed.");
    Ok(Json(server_json(&st, &st.server(&id)?)))
}

/// Live console: sends the history, then every new line; takes commands typed in the browser.
pub async fn console_ws(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, ws: WebSocketUpgrade) -> ApiResult<Response> {
    user.require_server(&id)?;
    let cfg = st.server(&id)?;
    let rt = st.manager.get(&cfg);
    let who = user.0.username.clone();
    let can_send = user.has_permission("commands");
    Ok(ws.on_upgrade(move |socket| console_loop(socket, rt, st, who, id, can_send)))
}

async fn console_loop(mut socket: WebSocket, rt: std::sync::Arc<crate::runtime::Runtime>, st: AppState, who: String, sid: String, can_send: bool) {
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
                        if !cmd.trim().is_empty() && !can_send {
                            let msg = json!({ "t": "line", "d": "[Rusty Panel] You aren't allowed to send console commands. Ask an admin." });
                            if socket.send(Message::Text(msg.to_string().into())).await.is_err() { break; }
                        } else if !cmd.trim().is_empty() {
                            crate::events::audit(&st, &who, "Sent a command", &sid, cmd.trim());
                            rt.push(format!("> {}", cmd.trim()));
                            if let Err(e) = rt.send_command(&cmd).await {
                                rt.push(format!("[Rusty Panel] {e}"));
                            } else if let Some(h) = st.server(&sid).ok().and_then(|c| proxy_hint(&c.flavor, &cmd)) {
                                rt.push(h);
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
    if cfg.edition == Edition::Bot {
        return Err(AppError::bad("Bots have no players"));
    }
    let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.to_string() };
    // PocketMine and BetterAltay use the same commands as Java servers.
    let words = if crate::flavors::php_api(&cfg.flavor).is_some() { Edition::Java } else { cfg.edition };
    let cmd = match (words, p.action.as_str()) {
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
    if cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock" && matches!(p.action.as_str(), "op" | "deop") {
        return bedrock_op(&st, &cfg, &rt, name, p.action == "op").await;
    }
    rt.push(format!("> {cmd}"));
    rt.send_command(&cmd).await.map_err(AppError::bad)?;
    if cfg.edition == Edition::Java {
        let _ = rt.send_command("list").await;
    }
    Ok(Json(json!({ "ok": true })))
}

/// Make a Bedrock Dedicated Server player op, or take it away. The `op` command only reaches
/// players who are online, so permissions.json is also changed by Xbox ID when it's known,
/// and the name is kept so the panel can op them again when they spawn.
async fn bedrock_op(st: &AppState, cfg: &ServerConfig, rt: &std::sync::Arc<crate::runtime::Runtime>, name: &str, make: bool) -> ApiResult<Json<Value>> {
    let dir = st.server_dir(&cfg.id);
    let (shown, xuid) = match name.strip_prefix("xuid:") {
        Some(x) if !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()) => (format!("Xbox ID {x}"), Some(x.to_string())),
        _ => (name.to_string(), crate::ops::xuid_of(&dir, name)),
    };
    let running = rt.status() == crate::runtime::Status::Running;
    let online = running && rt.players.lock().unwrap().iter().any(|p| p.eq_ignore_ascii_case(name));
    if let Some(x) = &xuid {
        crate::ops::set_permission(&dir, x, if make { Some("operator") } else { None })?;
    }
    // Kept by name too, so it sticks where Bedrock gets no Xbox ID, like behind a proxy.
    if !name.starts_with("xuid:") {
        crate::ops::set_name_op(&dir, name, make)?;
    }
    if online {
        let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.to_string() };
        let cmd = format!("{} {quoted}", if make { "op" } else { "deop" });
        rt.push(format!("> {cmd}"));
        rt.send_command(&cmd).await.map_err(AppError::bad)?;
    } else if running && xuid.is_some() {
        rt.push("> permission reload".to_string());
        let _ = rt.send_command("permission reload").await;
    }
    let note = match (online, running) {
        (true, _) => "",
        (false, true) => " It takes effect when they join.",
        (false, false) => " It takes effect when the server starts.",
    };
    Ok(Json(json!({ "ok": true, "message": format!("{shown} {}.{note}", if make { "is now an operator" } else { "is no longer an operator" }) })))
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
        Edition::Bot => json!({ "ops": [], "banned": [], "whitelist": [], "seen": [] }),
        Edition::Java => json!({
            "ops": read_names("ops.json", "name"),
            "banned": read_names("banned-players.json", "name"),
            "whitelist": read_names("whitelist.json", "name"),
            "seen": read_names("usercache.json", "name"),
        }),
        Edition::Bedrock if crate::flavors::php_api(&cfg.flavor).is_some() => {
            // One name a line. In the ban list the date and reason follow it: "name|date|by|until|reason".
            let names = |file: &str| -> Vec<String> { std::fs::read_to_string(dir.join(file)).unwrap_or_default().lines().map(|l| l.split('|').next().unwrap_or("").trim()).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect() };
            json!({ "ops": names("ops.txt"), "banned": names("banned-players.txt"), "whitelist": names("white-list.txt"), "seen": [] })
        }
        Edition::Bedrock => {
            let ops = crate::ops::operators(&dir);
            json!({
                "ops": ops.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                "op_ids": ops.iter().map(|(_, i)| i).collect::<Vec<_>>(),
                "banned": [],
                "whitelist": read_names("allowlist.json", "name"),
                "seen": crate::ops::seen(&dir).into_keys().collect::<Vec<_>>(),
            })
        }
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
    if cfg.edition == Edition::Bot {
        return Err(AppError::bad("Bots have no server.properties. Use the Variables tab."));
    }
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

pub async fn flavors(_user: AuthUser) -> Json<Value> {
    Json(json!({ "java": crate::flavors::JAVA, "bedrock": crate::flavors::BEDROCK, "bot": crate::bots::LANGUAGES, "bot_examples": crate::bots::LANGUAGES.iter().filter(|l| crate::bots::has_starter(l.id)).map(|l| l.id).collect::<Vec<_>>(), "behind_velocity": crate::flavors::JAVA.iter().filter(|f| crate::velocity::can_be_behind(f.id)).map(|f| f.id).collect::<Vec<_>>() }))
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
        "ports": { "java": range_text(open_ports(Edition::Java)), "bedrock": range_text(open_ports(Edition::Bedrock)), "extra": range_text(port_range("RUSTY_EXTRA_PORTS")) },
    }))
}

/// A port range like "25500-25600" (or one port) from an environment variable.
pub fn port_range(var: &str) -> Option<(u16, u16)> {
    let v = std::env::var(var).ok()?;
    let v = v.trim();
    let (a, b) = v.split_once('-').unwrap_or((v, v));
    let (a, b): (u16, u16) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a <= b).then_some((a, b))
}

/// The ports Docker opens for each edition, when the panel was told (see docker-compose.yml).
fn open_ports(edition: Edition) -> Option<(u16, u16)> {
    port_range(match edition {
        Edition::Java => "RUSTY_JAVA_PORTS",
        Edition::Bedrock => "RUSTY_BEDROCK_PORTS",
        Edition::Bot => "RUSTY_EXTRA_PORTS",
    })
}

/// Where the panel looks for a free port for a new server: the usual port when it is open,
/// otherwise the start of the open range.
pub fn port_choice_range(edition: Edition) -> (u16, u16) {
    let usual = if edition == Edition::Java { 25565 } else { 19132 };
    match open_ports(edition) {
        Some((a, b)) if (a..=b).contains(&usual) => (usual, b),
        Some((a, b)) => (a, b),
        None => (usual, usual + 99),
    }
}

fn range_text(r: Option<(u16, u16)>) -> Value {
    match r {
        Some((a, b)) if a == b => json!(a.to_string()),
        Some((a, b)) => json!(format!("{a}-{b}")),
        None => Value::Null,
    }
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
        "curseforge_proxy": s.curseforge_proxy, "curseforge_proxy_default": crate::store::default_cf_proxy(),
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
    curseforge_proxy: Option<String>,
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
    if let Some(p) = &b.curseforge_proxy {
        let p = p.trim();
        if !p.is_empty() && (!(p.starts_with("https://") || p.starts_with("http://")) || p.len() > 200 || p.contains(char::is_whitespace)) {
            return Err(AppError::bad("Write the proxy as a web address, like https://cfproxy.fly.dev"));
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
        if let Some(p) = b.curseforge_proxy {
            d.settings.curseforge_proxy = p.trim().trim_end_matches('/').to_string();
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

// ---------- metrics ----------

#[derive(Deserialize)]
pub struct MetricsQuery {
    #[serde(default)]
    hours: Option<u32>,
}

pub async fn metrics(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, axum::extract::Query(q): axum::extract::Query<MetricsQuery>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    st.server(&id)?;
    let since = chrono::Utc::now().timestamp() - q.hours.unwrap_or(1).clamp(1, 24) as i64 * 3600;
    let samples: Vec<crate::background::Sample> = st.metrics.lock().unwrap().get(&id).map(|v| v.iter().filter(|s| s.t >= since).copied().collect()).unwrap_or_default();
    Ok(Json(json!({ "samples": samples, "every": crate::background::SAMPLE_EVERY.as_secs() })))
}

// ---------- schedules ----------

#[derive(Deserialize)]
pub struct ScheduleBody {
    name: String,
    action: String,
    #[serde(default)]
    command: String,
    every: u32,
    unit: String,
    #[serde(default = "yes")]
    enabled: bool,
    /// First run as unix time; empty means one interval from now.
    #[serde(default)]
    first_run: Option<i64>,
    #[serde(default)]
    once: bool,
    #[serde(default)]
    warn: bool,
}

fn yes() -> bool {
    true
}

fn check_schedule(b: &ScheduleBody) -> ApiResult<()> {
    if b.name.trim().is_empty() || b.name.len() > 60 {
        return Err(AppError::bad("Give the schedule a name of up to 60 characters"));
    }
    if !["start", "stop", "restart", "command", "backup"].contains(&b.action.as_str()) {
        return Err(AppError::bad("Pick what the schedule does"));
    }
    if b.action == "command" && b.command.trim().is_empty() {
        return Err(AppError::bad("Write the command to send"));
    }
    if !["minutes", "hours", "days"].contains(&b.unit.as_str()) || b.every == 0 || b.every > 10000 {
        return Err(AppError::bad("Pick how often it runs"));
    }
    if b.unit == "minutes" && b.every < 1 {
        return Err(AppError::bad("Schedules run at most once a minute"));
    }
    Ok(())
}

pub async fn list_schedules(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    Ok(Json(json!({ "schedules": st.server(&id)?.schedules })))
}

pub async fn create_schedule(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<ScheduleBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    check_schedule(&b)?;
    let mut job = crate::store::Schedule {
        id: uuid::Uuid::new_v4().to_string(),
        name: b.name.trim().to_string(),
        action: b.action,
        command: b.command.trim().to_string(),
        every: b.every,
        unit: b.unit,
        enabled: b.enabled,
        next_run: 0,
        last_run: None,
        once: b.once,
        warn: b.warn,
    };
    let now = chrono::Utc::now().timestamp();
    job.next_run = b.first_run.filter(|t| *t > now).unwrap_or(now + job.interval_secs());
    let saved = job.clone();
    st.store.write(|d| -> ApiResult<()> {
        let s = d.servers.iter_mut().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        if s.schedules.len() >= 50 {
            return Err(AppError::bad("A server can have up to 50 schedules"));
        }
        s.schedules.push(job);
        Ok(())
    })??;
    Ok(Json(json!(saved)))
}

pub async fn update_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>, Json(b): Json<ScheduleBody>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    check_schedule(&b)?;
    let now = chrono::Utc::now().timestamp();
    let job = st.store.write(|d| -> ApiResult<crate::store::Schedule> {
        let s = d.servers.iter_mut().find(|s| s.id == id).ok_or_else(|| AppError::not_found("No such server"))?;
        let j = s.schedules.iter_mut().find(|j| j.id == sid).ok_or_else(|| AppError::not_found("No such schedule"))?;
        let timing_changed = j.every != b.every || j.unit != b.unit || (b.enabled && !j.enabled) || j.once != b.once;
        j.once = b.once;
        j.warn = b.warn;
        j.name = b.name.trim().to_string();
        j.action = b.action.clone();
        j.command = b.command.trim().to_string();
        j.every = b.every;
        j.unit = b.unit.clone();
        j.enabled = b.enabled;
        if let Some(t) = b.first_run.filter(|t| *t > now) {
            j.next_run = t;
        } else if timing_changed || j.next_run < now {
            j.next_run = now + j.interval_secs();
        }
        Ok(j.clone())
    })??;
    Ok(Json(json!(job)))
}

pub async fn delete_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.schedules.retain(|j| j.id != sid);
        }
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn run_schedule(State(st): State<AppState>, user: AuthUser, Path((id, sid)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    user.require_server(&id)?;
    let job = st.server(&id)?.schedules.into_iter().find(|j| j.id == sid).ok_or_else(|| AppError::not_found("No such schedule"))?;
    let st2 = st.clone();
    tokio::spawn(async move { crate::background::run_job(&st2, &id, &job).await });
    Ok(Json(json!({ "ok": true })))
}

// ---------- public status page ----------

/// Servers marked "show on public status page". Open to anyone; shows no player names.
pub async fn public_status(State(st): State<AppState>) -> Json<Value> {
    let name = st.store.read(|d| d.settings.panel_name.clone());
    let servers: Vec<Value> = st
        .store
        .read(|d| d.servers.clone())
        .iter()
        .filter(|s| s.show_on_status)
        .map(|s| {
            let rt = st.manager.get(s);
            let max = crate::runtime::property(&st.server_dir(&s.id).join("server.properties"), "max-players").and_then(|v| v.trim().parse::<u32>().ok());
            json!({ "name": s.name, "edition": s.edition, "version": s.version, "status": rt.status(), "players": rt.players.lock().unwrap().len(), "max_players": max, "port": s.port })
        })
        .collect();
    Json(json!({ "panel_name": name, "servers": servers }))
}

/// HTTPS certificate: which one is used.
pub async fn get_https(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(match crate::tls::get() {
        Some(t) => {
            let mut v = t.info();
            v["enabled"] = json!(true);
            v
        }
        None => json!({ "enabled": false, "wanted": crate::tls::wanted() }),
    }))
}

/// Use the admin's own certificate and key (PEM files). Used at once, no restart.
pub async fn put_https(user: AuthUser, mut mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let tls = crate::tls::get().ok_or_else(|| AppError::bad("HTTPS is turned off (RUSTY_HTTPS=off)"))?;
    let (mut cert, mut key) = (None, None);
    while let Some(field) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let name = field.name().unwrap_or_default().to_string();
        let bytes = field.bytes().await.map_err(|e| AppError::bad(e.to_string()))?;
        if bytes.len() > 1_000_000 {
            return Err(AppError::bad("That file is too big for a certificate"));
        }
        match name.as_str() {
            "cert" => cert = Some(bytes),
            "key" => key = Some(bytes),
            _ => {}
        }
    }
    let (Some(cert), Some(key)) = (cert, key) else { return Err(AppError::bad("Pick both the certificate file and the key file")) };
    tls.install(&cert, &key).map_err(|e| AppError::bad(e.to_string()))?;
    let mut v = tls.info();
    v["enabled"] = json!(true);
    Ok(Json(v))
}

/// Go back to a new self-signed certificate.
pub async fn reset_https(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let tls = crate::tls::get().ok_or_else(|| AppError::bad("HTTPS is turned off (RUSTY_HTTPS=off)"))?;
    tls.reset().map_err(|e| AppError::bad(e.to_string()))?;
    let mut v = tls.info();
    v["enabled"] = json!(true);
    Ok(Json(v))
}

// ---- Webhooks ----

#[derive(Deserialize)]
pub struct WebhookBody {
    #[serde(default)]
    name: String,
    url: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default)]
    servers: Vec<String>,
    #[serde(default = "yes_default")]
    enabled: bool,
}

fn yes_default() -> bool {
    true
}

fn check_webhook(b: &WebhookBody) -> ApiResult<crate::store::Webhook> {
    let url = b.url.trim();
    let parsed = reqwest::Url::parse(url).map_err(|_| AppError::bad("Paste the full webhook address, starting with https://"))?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err(AppError::bad("The webhook address must start with https:// or http://"));
    }
    let events: Vec<String> = b.events.iter().filter(|e| crate::events::KINDS.iter().any(|(k, _)| k == e)).cloned().collect();
    if events.is_empty() {
        return Err(AppError::bad("Pick at least one event"));
    }
    let kind = if b.kind == "discord" || (b.kind.is_empty() && parsed.host_str().map(|h| h.ends_with("discord.com") || h.ends_with("discordapp.com")).unwrap_or(false)) { "discord" } else { "json" };
    let name = if b.name.trim().is_empty() { parsed.host_str().unwrap_or("Webhook").to_string() } else { b.name.trim().chars().take(60).collect() };
    Ok(crate::store::Webhook { id: uuid::Uuid::new_v4().to_string(), name, url: url.to_string(), kind: kind.into(), events, servers: b.servers.clone(), enabled: b.enabled })
}

/// Webhook addresses hold a secret, so only the start of one is shown again.
fn webhook_json(h: &crate::store::Webhook) -> Value {
    let shown = match reqwest::Url::parse(&h.url) {
        Ok(u) => format!("{}://{}{}", u.scheme(), u.host_str().unwrap_or(""), if u.path().len() > 1 { "/…" } else { "" }),
        Err(_) => "…".into(),
    };
    json!({ "id": h.id, "name": h.name, "url": shown, "kind": h.kind, "events": h.events, "servers": h.servers, "enabled": h.enabled })
}

pub async fn list_webhooks(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let hooks = st.store.read(|d| d.settings.webhooks.clone());
    Ok(Json(json!({
        "webhooks": hooks.iter().map(webhook_json).collect::<Vec<_>>(),
        "events": crate::events::KINDS.iter().map(|(k, n)| json!({ "id": k, "name": n })).collect::<Vec<_>>(),
    })))
}

pub async fn add_webhook(State(st): State<AppState>, user: AuthUser, Json(b): Json<WebhookBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let h = check_webhook(&b)?;
    st.store.write(|d| -> ApiResult<()> {
        if d.settings.webhooks.len() >= 50 {
            return Err(AppError::bad("That's the most webhooks the panel keeps"));
        }
        d.settings.webhooks.push(h.clone());
        Ok(())
    })??;
    Ok(Json(webhook_json(&h)))
}

#[derive(Deserialize)]
pub struct WebhookPatch {
    name: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    events: Option<Vec<String>>,
    servers: Option<Vec<String>>,
    enabled: Option<bool>,
}

pub async fn update_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>, Json(p): Json<WebhookPatch>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let old = st.store.read(|d| d.settings.webhooks.iter().find(|h| h.id == wid).cloned()).ok_or_else(|| AppError::not_found("No such webhook"))?;
    let body = WebhookBody {
        name: p.name.unwrap_or(old.name.clone()),
        url: p.url.filter(|u| !u.trim().is_empty()).unwrap_or(old.url.clone()),
        kind: p.kind.unwrap_or(old.kind.clone()),
        events: p.events.unwrap_or(old.events.clone()),
        servers: p.servers.unwrap_or(old.servers.clone()),
        enabled: p.enabled.unwrap_or(old.enabled),
    };
    let mut h = check_webhook(&body)?;
    h.id = wid.clone();
    st.store.write(|d| {
        if let Some(x) = d.settings.webhooks.iter_mut().find(|x| x.id == wid) {
            *x = h.clone();
        }
    })?;
    Ok(Json(webhook_json(&h)))
}

pub async fn delete_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    st.store.write(|d| d.settings.webhooks.retain(|h| h.id != wid))?;
    Ok(Json(json!({ "ok": true })))
}

/// Send a test message, and say what the other side answered.
pub async fn test_webhook(State(st): State<AppState>, user: AuthUser, Path(wid): Path<String>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let h = st.store.read(|d| d.settings.webhooks.iter().find(|h| h.id == wid).cloned()).ok_or_else(|| AppError::not_found("No such webhook"))?;
    let ev = crate::events::Event { kind: "start", server_id: String::new(), server_name: "Test".into(), text: "This is a test from Rusty Panel. Webhooks work!".into() };
    let panel = st.store.read(|d| d.settings.panel_name.clone());
    crate::events::send(&st.http, &h, &ev, &panel).await.map_err(|e| AppError::bad(format!("The webhook didn't take it: {e}")))?;
    Ok(Json(json!({ "ok": true })))
}

// ---- Audit log ----

pub async fn audit_log(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(json!({ "entries": crate::events::read_audit(&st, 500) })))
}

// ---- Import and clone ----

/// Folders the panel can import from: the old data folder Docker shows at RUSTY_IMPORT.
fn import_root() -> Option<std::path::PathBuf> {
    std::env::var("RUSTY_IMPORT").ok().map(std::path::PathBuf::from).filter(|p| p.is_dir())
}

/// Does this folder look like a Minecraft server? Returns the edition.
fn looks_like_server(dir: &std::path::Path) -> Option<Edition> {
    if dir.join("bedrock_server").exists() || dir.join("bedrock_server.exe").exists() {
        return Some(Edition::Bedrock);
    }
    let has_jar = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).any(|e| e.path().extension().map(|x| x == "jar").unwrap_or(false));
    (has_jar || dir.join("server.properties").exists() || dir.join("libraries").is_dir()).then_some(Edition::Java)
}

/// Server folders that can be imported from the old data folder (for example a Crafty server copied there).
pub async fn import_sources(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let mut found = Vec::new();
    if let Some(root) = import_root() {
        for top in std::fs::read_dir(&root).into_iter().flatten().filter_map(|e| e.ok()) {
            let name = top.file_name().to_string_lossy().to_string();
            if !top.path().is_dir() || ["servers", "backups", "java", "certs", "tmp"].contains(&name.as_str()) {
                if name == "servers" {
                    // Old Rusty Panel servers are copied on their own, but list loose ones too.
                }
                continue;
            }
            // The folder itself, or folders one level down (like a copied "servers" folder from Crafty).
            if let Some(ed) = looks_like_server(&top.path()) {
                found.push(json!({ "path": name, "edition": ed }));
            } else {
                for sub in std::fs::read_dir(top.path()).into_iter().flatten().filter_map(|e| e.ok()).filter(|e| e.path().is_dir()) {
                    if let Some(ed) = looks_like_server(&sub.path()) {
                        found.push(json!({ "path": format!("{name}/{}", sub.file_name().to_string_lossy()), "edition": ed }));
                    }
                }
            }
        }
    }
    Ok(Json(json!({ "available": import_root().is_some(), "folders": found })))
}

/// After the files are in place: pick the server jar, fix the port, and save the server.
fn finish_import(st: &AppState, name: String, edition: Edition, flavor: String, port: Option<u16>, memory: Option<u32>, dir: &std::path::Path, id: String) -> ApiResult<ServerConfig> {
    let mut notes = Vec::new();
    if edition == Edition::Bedrock {
        if !dir.join("bedrock_server").exists() {
            return Err(AppError::bad("That has no bedrock_server in it. Import the folder of a Bedrock Dedicated Server (Linux version)."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir.join("bedrock_server"), std::fs::Permissions::from_mode(0o755));
        }
    } else if flavor == "custom" && !dir.join("server.jar").exists() {
        // Use the biggest jar at the top as server.jar.
        let jar = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()).filter(|e| e.path().extension().map(|x| x == "jar").unwrap_or(false)).max_by_key(|e| e.metadata().map(|m| m.len()).unwrap_or(0));
        match jar {
            Some(j) => {
                std::fs::rename(j.path(), dir.join("server.jar"))?;
                notes.push(format!("Renamed {} to server.jar.", j.file_name().to_string_lossy()));
            }
            None if dir.join("libraries").is_dir() => notes.push("No server jar found. If this is a Forge or NeoForge server, pick that type in Config.".into()),
            None => notes.push("No server jar found. Upload one as server.jar in Files.".into()),
        }
    }
    let port = port.unwrap_or_else(|| free_port(st, edition));
    check_port(st, port, None)?;
    let memory = memory.unwrap_or_else(|| st.store.read(|d| d.settings.default_memory_mb)).clamp(512, 65536);
    let mut cfg = ServerConfig::new(name, edition, flavor, "imported".into(), port, memory);
    cfg.id = id;
    if edition == Edition::Java {
        let _ = set_properties(&dir.join("server.properties"), &[("server-port", port.to_string())]);
    } else {
        let _ = set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("server-portv6", (port as u32 + 1).min(65535).to_string())]);
    }
    st.store.write(|d| d.servers.push(cfg.clone()))?;
    let rt = st.manager.get(&cfg);
    rt.push(format!("[Rusty Panel] Imported the server on port {port}."));
    for n in notes {
        rt.push(format!("[Rusty Panel] {n}"));
    }
    Ok(cfg)
}

/// Copy a folder, keeping file modes.
fn copy_tree(from: &std::path::Path, to: &std::path::Path, skip: &[&str]) -> std::io::Result<u64> {
    let mut n = 0;
    let keep = |e: &walkdir::DirEntry| e.depth() != 1 || !skip.contains(&e.file_name().to_string_lossy().as_ref());
    for entry in walkdir::WalkDir::new(from).follow_links(false).into_iter().filter_entry(keep).filter_map(|e| e.ok()) {
        let rel = entry.path().strip_prefix(from).unwrap_or(entry.path());
        let out = to.join(rel);
        if entry.file_type().is_dir() {
            std::fs::create_dir_all(&out)?;
        } else if entry.file_type().is_file() {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            std::fs::copy(entry.path(), &out)?;
            n += 1;
        }
    }
    Ok(n)
}

/// If a zip holds one folder with everything in it, use what's inside that folder.
fn lift_single_folder(dir: &std::path::Path) -> std::io::Result<()> {
    let entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    if entries.len() == 1 && entries[0].path().is_dir() && looks_like_server(dir).is_none() {
        let inner = entries[0].path();
        let tmp = dir.with_extension("lift");
        std::fs::rename(&inner, &tmp)?;
        std::fs::remove_dir_all(dir)?;
        std::fs::rename(&tmp, dir)?;
    }
    Ok(())
}

/// Import an existing server: upload a zip of its folder, or pick a folder from the old data folder.
pub async fn import_server(State(st): State<AppState>, user: AuthUser, mut mp: axum::extract::Multipart) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let (mut name, mut edition, mut flavor, mut port, mut memory, mut folder) = (String::new(), String::new(), String::from("custom"), None, None, String::new());
    let id = uuid::Uuid::new_v4().to_string();
    let staging = st.data_dir.join("tmp").join(format!("import-{id}.zip"));
    let mut got_zip = false;
    while let Some(mut field) = mp.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        match field.name().unwrap_or_default() {
            "file" => {
                use tokio::io::AsyncWriteExt;
                let mut f = tokio::fs::File::create(&staging).await?;
                while let Some(chunk) = field.chunk().await.map_err(|e| AppError::bad(e.to_string()))? {
                    f.write_all(&chunk).await?;
                }
                f.flush().await?;
                got_zip = true;
            }
            "name" => name = field.text().await.unwrap_or_default(),
            "edition" => edition = field.text().await.unwrap_or_default(),
            "flavor" => flavor = field.text().await.unwrap_or_default(),
            "port" => port = field.text().await.ok().and_then(|t| t.trim().parse::<u16>().ok()),
            "memory_mb" => memory = field.text().await.ok().and_then(|t| t.trim().parse::<u32>().ok()),
            "folder" => folder = field.text().await.unwrap_or_default(),
            _ => {}
        }
    }
    let name = name.trim().chars().take(60).collect::<String>();
    if name.is_empty() {
        let _ = std::fs::remove_file(&staging);
        return Err(AppError::bad("Give the server a name"));
    }
    let dir = st.server_dir(&id);
    let result: ApiResult<()> = async {
        if got_zip {
            let (z, d) = (staging.clone(), dir.clone());
            tokio::task::spawn_blocking(move || -> ApiResult<()> {
                crate::backups::unzip_into(&z, &d).map_err(|e| AppError::bad(format!("That isn't a zip of a server folder ({e})")))?;
                lift_single_folder(&d)?;
                Ok(())
            })
            .await
            .map_err(|e| AppError::bad(e.to_string()))??;
        } else if !folder.trim().is_empty() {
            let root = import_root().ok_or_else(|| AppError::bad("There's no folder to import from"))?;
            let rel = std::path::Path::new(folder.trim());
            if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return Err(AppError::bad("Pick a folder from the list"));
            }
            let src = root.join(rel);
            if !src.is_dir() {
                return Err(AppError::bad("That folder isn't there any more"));
            }
            let d = dir.clone();
            tokio::task::spawn_blocking(move || copy_tree(&src, &d, &[])).await.map_err(|e| AppError::bad(e.to_string()))??;
        } else {
            return Err(AppError::bad("Pick a zip of the server folder, or a folder to import"));
        }
        Ok(())
    }
    .await;
    let _ = std::fs::remove_file(&staging);
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    let edition = match edition.as_str() {
        "bedrock" => Edition::Bedrock,
        "java" => Edition::Java,
        _ => looks_like_server(&dir).unwrap_or(Edition::Java),
    };
    let flavor = if edition == Edition::Bedrock { "bedrock".to_string() } else if crate::flavors::get(&flavor).is_some() { flavor } else { "custom".into() };
    match finish_import(&st, name, edition, flavor, port, memory, &dir, id) {
        Ok(cfg) => Ok(Json(server_json(&st, &cfg))),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

#[derive(Deserialize)]
pub struct CloneBody {
    #[serde(default)]
    name: String,
}

/// Make a copy of a stopped server, with its files, config and schedules, on a new port.
pub async fn clone_server(State(st): State<AppState>, user: AuthUser, Path(id): Path<String>, Json(b): Json<CloneBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let src = st.server(&id)?;
    if st.manager.get(&src).status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before cloning it, so the copy has whole world files"));
    }
    let mut cfg = src.clone();
    cfg.id = uuid::Uuid::new_v4().to_string();
    cfg.name = if b.name.trim().is_empty() { format!("{} (copy)", src.name) } else { b.name.trim().to_string() }.chars().take(60).collect();
    if cfg.port > 0 {
        cfg.port = free_port(&st, if cfg.flavor == "waterdogpe" { Edition::Bedrock } else { cfg.edition });
    }
    // Two bots with one token would answer everything twice, so the copy needs its own.
    for v in cfg.bot_env.iter_mut().filter(|v| v.secret) {
        v.value.clear();
    }
    cfg.bot_stamp.clear();
    cfg.discord = None;
    if cfg.flavor == "velocity" {
        // A server can be behind one Velocity proxy only.
        cfg.proxy_servers.clear();
    }
    let skip = if cfg.edition == Edition::Bot { crate::bots::REBUILT } else { &[] };
    if cfg.bedrock_port > 0 {
        cfg.bedrock_port = 0;
        cfg.bedrock_port = free_port(&st, Edition::Bedrock);
    }
    cfg.auto_start = false;
    cfg.created = chrono::Utc::now().timestamp();
    for j in cfg.schedules.iter_mut() {
        j.id = uuid::Uuid::new_v4().to_string();
    }
    let (from, to) = (st.server_dir(&id), st.server_dir(&cfg.id));
    let n = tokio::task::spawn_blocking(move || copy_tree(&from, &to, skip)).await.map_err(|e| AppError::bad(e.to_string()))??;
    let dir = st.server_dir(&cfg.id);
    if cfg.edition == Edition::Java {
        let _ = set_properties(&dir.join("server.properties"), &[("server-port", cfg.port.to_string())]);
    } else if cfg.edition == Edition::Bedrock {
        let _ = set_properties(&dir.join("server.properties"), &[("server-port", cfg.port.to_string()), ("server-portv6", (cfg.port as u32 + 1).min(65535).to_string())]);
    }
    st.store.write(|d| d.servers.push(cfg.clone()))?;
    let rt = st.manager.get(&cfg);
    if cfg.edition == Edition::Bot {
        rt.push(format!("[Rusty Panel] Copied {n} files from {}. Secret variables, like tokens, were left empty: fill them in, then press Start.", src.name));
    } else {
        rt.push(format!("[Rusty Panel] Copied {n} files from {} onto port {}.", src.name, cfg.port));
    }
    Ok(Json(server_json(&st, &cfg)))
}

/// The names of the WaterdogPE proxies that have this server behind them.
/// Server types that run Mojang's own server code, so the Minecraft EULA applies.
/// Pumpkin, BetterAltay, Velocity and WaterdogPE are written by others.
pub fn needs_eula(flavor: &str) -> bool {
    !matches!(flavor, "pumpkin" | "betteraltay" | "pocketmine" | "velocity" | "waterdogpe")
}

pub fn behind_proxy(st: &AppState, id: &str) -> Vec<String> {
    st.store.read(|d| d.servers.iter().filter(|p| matches!(p.flavor.as_str(), "waterdogpe" | "velocity") && p.proxy_servers.iter().any(|x| x == id)).map(|p| p.name.clone()).collect())
}

/// Is the server's port inside the range Docker opens? None when the panel doesn't know the range.
fn port_open(cfg: &ServerConfig) -> Option<bool> {
    if cfg.edition == Edition::Bot {
        let (a, b) = open_ports(Edition::Bot)?;
        return Some(cfg.port == 0 || (a..=b).contains(&cfg.port));
    }
    let two = crate::flavors::bedrock_ports(cfg.edition, &cfg.flavor);
    let (a, b) = open_ports(if two { Edition::Bedrock } else { Edition::Java })?;
    Some(cfg.port >= a && cfg.port <= b && (!two || cfg.port < b))
}

#[cfg(test)]
mod tests {
    use super::proxy_hint;

    #[test]
    fn proxy_hints() {
        assert!(proxy_hint("waterdogpe", "op \"Ayoub Mcraft\"").unwrap().contains("Players tab"));
        assert!(proxy_hint("waterdogpe", "list").unwrap().contains("wdlist"));
        assert!(proxy_hint("waterdogpe", "server moded-server \"Ayoub Mcraft\"").unwrap().contains("spaces"));
        assert!(proxy_hint("waterdogpe", "server moded-server Steve").is_none());
        assert!(proxy_hint("bedrock", "op Steve").is_none());
    }
}
