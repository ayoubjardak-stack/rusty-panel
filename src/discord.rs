//! Links servers to channels in the owner's own Discord server: chat both ways, joins and leaves,
//! and starts, stops and crashes. `!status` in the channel shows who's online.
//!
//! The panel signs in to Discord itself with a bot token from the owner, so nothing runs anywhere
//! else. One token serves every server; each server is linked to a channel of its own choice.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::events::Event;
use crate::runtime::Status;
use crate::store::{DiscordLink, Edition, ServerConfig};
use crate::AppState;
use axum::extract::{Path as AxPath, State};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, Notify};
use tokio_tungstenite::tungstenite::Message;

fn api() -> String {
    std::env::var("DISCORD_API_URL").unwrap_or_else(|_| "https://discord.com/api/v10".into())
}

struct Guild {
    name: String,
    /// Text channels: id and name.
    channels: BTreeMap<String, String>,
}

#[derive(Default)]
struct Live {
    /// off, connecting, on or error
    state: &'static str,
    error: String,
    bot_name: String,
    app_id: String,
    guilds: BTreeMap<String, Guild>,
    /// Channels the bot couldn't write in, and why.
    failed: BTreeMap<String, String>,
}

static LIVE: Mutex<Live> = Mutex::new(Live { state: "off", error: String::new(), bot_name: String::new(), app_id: String::new(), guilds: BTreeMap::new(), failed: BTreeMap::new() });
/// Woken when the token or a link changes.
static CHANGED: Notify = Notify::const_new();
static OUT: OnceLock<mpsc::UnboundedSender<(String, String)>> = OnceLock::new();

const GUILDS: u64 = 1;
const GUILD_MESSAGES: u64 = 1 << 9;
const MESSAGE_CONTENT: u64 = 1 << 15;
/// See a channel and write in it.
const PERMISSIONS: u64 = 1 << 10 | 1 << 11;

// ---------- to Discord ----------

/// Discord's formatting characters, shown as they are.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\*_~`|[]".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A chat line from the game, as shown in Discord.
pub fn chat_text(name: &str, text: &str) -> String {
    format!("**{}**: {}", escape(name), escape(&text.replace('§', "")))
}

/// What to write in Discord for an event, if its link wants it.
pub fn message_for(link: &DiscordLink, ev: &Event, shared: bool) -> Option<String> {
    let name = escape(&ev.server_name);
    match ev.kind {
        "chat" if link.chat_to_discord => Some(if shared { format!("[{name}] {}", ev.text) } else { ev.text.clone() }),
        "join" | "leave" if link.joins => Some(if shared { format!("[{name}] {}", escape(&ev.text)) } else { escape(&ev.text) }),
        "start" | "stop" | "crash" if link.status => Some(format!("**{name}**: {}", escape(&ev.text))),
        _ => None,
    }
}

fn linked_to(st: &AppState, channel: &str) -> Vec<ServerConfig> {
    st.store.read(|d| d.servers.iter().filter(|s| s.discord.as_ref().map(|l| l.channel_id == channel).unwrap_or(false)).cloned().collect())
}

pub fn on_event(st: &AppState, ev: &Event) {
    let Some(link) = st.store.read(|d| d.servers.iter().find(|s| s.id == ev.server_id).and_then(|s| s.discord.clone())) else { return };
    if let Some(m) = message_for(&link, ev, linked_to(st, &link.channel_id).len() > 1) {
        send(&link.channel_id, m);
    }
}

fn send(channel: &str, text: String) {
    if let Some(tx) = OUT.get() {
        let _ = tx.send((channel.to_string(), text));
    }
}

/// Discord takes about one message a second per channel, so lines that come together go together.
async fn sender(st: AppState, mut rx: mpsc::UnboundedReceiver<(String, String)>) {
    while let Some((channel, text)) = rx.recv().await {
        let mut waiting: BTreeMap<String, Vec<String>> = BTreeMap::from([(channel, vec![text])]);
        tokio::time::sleep(Duration::from_millis(700)).await;
        while let Ok((c, t)) = rx.try_recv() {
            waiting.entry(c).or_default().push(t);
        }
        let token = st.store.read(|d| d.settings.discord_token.clone());
        if token.is_empty() {
            continue;
        }
        for (channel, lines) in waiting {
            for text in pack(&lines) {
                let r = post(&st.http, &token, &channel, &text).await;
                let mut live = LIVE.lock().unwrap();
                match r {
                    Ok(()) => live.failed.remove(&channel),
                    Err(e) => live.failed.insert(channel.clone(), e),
                };
            }
        }
    }
}

/// Join lines into messages of at most 1900 characters (Discord's limit is 2000).
pub fn pack(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        let l: String = l.chars().take(1900).collect();
        match out.last_mut() {
            Some(m) if m.chars().count() + l.chars().count() < 1900 => {
                m.push('\n');
                m.push_str(&l);
            }
            _ => out.push(l),
        }
    }
    out
}

async fn post(http: &reqwest::Client, token: &str, channel: &str, text: &str) -> Result<(), String> {
    for _ in 0..4 {
        let r = http
            .post(format!("{}/channels/{channel}/messages", api()))
            .header("Authorization", format!("Bot {token}"))
            .timeout(Duration::from_secs(20))
            // Nobody in the game may ping @everyone or a person.
            .json(&json!({ "content": text, "allowed_mentions": { "parse": [] } }))
            .send()
            .await
            .map_err(|e| format!("Couldn't reach Discord ({})", crate::install::error_chain(&e)))?;
        let code = r.status();
        if code.is_success() {
            return Ok(());
        }
        let body: Value = r.json().await.unwrap_or_default();
        if code.as_u16() == 429 {
            tokio::time::sleep(Duration::from_secs_f64(body["retry_after"].as_f64().unwrap_or(2.0).clamp(0.1, 60.0))).await;
            continue;
        }
        return Err(match code.as_u16() {
            401 => "Discord didn't accept the bot token".into(),
            403 => "The bot may not write in that channel. In Discord, give it View Channel and Send Messages there.".into(),
            404 => "That channel is gone from Discord".into(),
            _ => format!("Discord answered {code}: {}", body["message"].as_str().unwrap_or("")),
        });
    }
    Err("Discord is asking the bot to slow down".into())
}

// ---------- from Discord ----------

pub fn start(st: AppState) {
    // The panel's TLS uses ring; the connection to Discord needs one picked for the whole program.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = OUT.set(tx);
    tokio::spawn(sender(st.clone(), rx));
    tokio::spawn(async move {
        let mut wait = 2;
        loop {
            let token = st.store.read(|d| d.settings.discord_token.clone());
            if token.is_empty() {
                *LIVE.lock().unwrap() = Live { state: "off", ..Default::default() };
                CHANGED.notified().await;
                continue;
            }
            LIVE.lock().unwrap().state = "connecting";
            let end = session(&st, &token).await;
            let was_on = LIVE.lock().unwrap().state == "on";
            match end {
                End::Changed => wait = 2,
                End::Fatal(e) => {
                    tracing::warn!("Discord: {e}");
                    *LIVE.lock().unwrap() = Live { state: "error", error: e, ..Default::default() };
                    CHANGED.notified().await;
                    wait = 2;
                }
                End::Lost(e) => {
                    tracing::info!("Discord connection ended ({e}), trying again");
                    if was_on {
                        wait = 2;
                    }
                    {
                        let mut l = LIVE.lock().unwrap();
                        l.state = "connecting";
                        l.error = e;
                    }
                    tokio::select! { _ = tokio::time::sleep(Duration::from_secs(wait)) => {}, _ = CHANGED.notified() => {} }
                    wait = (wait * 2).min(300);
                }
            }
        }
    });
}

enum End {
    Changed,
    /// Trying again won't help until the owner changes something.
    Fatal(String),
    Lost(String),
}

/// Reading messages is a setting that the owner has to turn on in Discord, so only ask for it
/// when a link needs it.
fn intents(st: &AppState) -> u64 {
    let reads = st.store.read(|d| d.servers.iter().any(|s| s.discord.as_ref().map(|l| l.chat_to_game).unwrap_or(false)));
    GUILDS | if reads { GUILD_MESSAGES | MESSAGE_CONTENT } else { 0 }
}

fn close_reason(code: u16) -> End {
    match code {
        4004 => End::Fatal("Discord didn't accept the bot token. Copy it again from the Discord Developer Portal.".into()),
        4013 | 4014 => End::Fatal("Turn on Message Content Intent for your bot: in the Discord Developer Portal, open your app, then Bot, and switch it on. Then press Try again.".into()),
        4010..=4012 => End::Fatal(format!("Discord refused the connection (code {code})")),
        _ => End::Lost(format!("code {code}")),
    }
}

/// One connection to Discord, until it ends.
async fn session(st: &AppState, token: &str) -> End {
    let r = st.http.get(format!("{}/gateway/bot", api())).header("Authorization", format!("Bot {token}")).timeout(Duration::from_secs(20)).send().await;
    let url = match r {
        Err(e) => return End::Lost(format!("couldn't reach Discord: {}", crate::install::error_chain(&e))),
        Ok(r) if r.status().as_u16() == 401 => return close_reason(4004),
        Ok(r) if !r.status().is_success() => return End::Lost(format!("Discord answered {}", r.status())),
        Ok(r) => match r.json::<Value>().await.ok().and_then(|v| v["url"].as_str().map(String::from)) {
            Some(u) => u,
            None => return End::Lost("Discord gave no address to connect to".into()),
        },
    };
    let asked = intents(st);
    let mut ws = match tokio::time::timeout(Duration::from_secs(20), tokio_tungstenite::connect_async(format!("{}/?v=10&encoding=json", url.trim_end_matches('/')))).await {
        Ok(Ok((ws, _))) => ws,
        Ok(Err(e)) => return End::Lost(format!("couldn't connect: {e}")),
        Err(_) => return End::Lost("connecting took too long".into()),
    };
    let mut seq = Value::Null;
    let mut beat = tokio::time::interval(Duration::from_secs(3600));
    let (mut greeted, mut answered) = (false, true);
    loop {
        let msg = tokio::select! {
            m = ws.next() => m,
            _ = beat.tick() => {
                // The first tick comes at once, before Discord has said hello.
                if !greeted {
                    continue;
                }
                if !answered {
                    return End::Lost("Discord stopped answering".into());
                }
                answered = false;
                if ws.send(Message::text(json!({ "op": 1, "d": seq }).to_string())).await.is_err() {
                    return End::Lost("the connection broke".into());
                }
                continue;
            }
            _ = CHANGED.notified() => {
                let now = st.store.read(|d| d.settings.discord_token.clone());
                if now != token || intents(st) != asked {
                    let _ = ws.close(None).await;
                    return End::Changed;
                }
                continue;
            }
        };
        let text = match msg {
            Some(Ok(Message::Text(t))) => t,
            Some(Ok(Message::Close(Some(f)))) => return close_reason(f.code.into()),
            Some(Ok(Message::Close(None))) | None => return End::Lost("Discord closed the connection".into()),
            Some(Err(e)) => return End::Lost(e.to_string()),
            Some(Ok(_)) => continue,
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
        match v["op"].as_u64() {
            Some(10) => {
                let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41250).max(100);
                beat = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_millis(ms / 2), Duration::from_millis(ms));
                greeted = true;
                let me = json!({ "op": 2, "d": { "token": token, "intents": asked, "properties": { "os": "linux", "browser": "rusty-panel", "device": "rusty-panel" } } });
                if ws.send(Message::text(me.to_string())).await.is_err() {
                    return End::Lost("the connection broke".into());
                }
            }
            Some(11) => answered = true,
            Some(1) => {
                let _ = ws.send(Message::text(json!({ "op": 1, "d": seq }).to_string())).await;
            }
            Some(7) => return End::Lost("Discord asked to connect again".into()),
            Some(9) => return End::Lost("Discord ended the session".into()),
            Some(0) => {
                seq = v["s"].clone();
                on_dispatch(st, v["t"].as_str().unwrap_or(""), &v["d"]);
            }
            _ => {}
        }
    }
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// Channels that people write in: text (0) and announcements (5).
fn is_text(c: &Value) -> bool {
    matches!(c["type"].as_u64(), Some(0 | 5))
}

fn on_dispatch(st: &AppState, kind: &str, d: &Value) {
    let mut live = LIVE.lock().unwrap();
    match kind {
        "READY" => {
            let failed = std::mem::take(&mut live.failed);
            *live = Live { state: "on", bot_name: text(&d["user"]["username"]), app_id: text(&d["application"]["id"]), failed, ..Default::default() };
        }
        "GUILD_CREATE" => {
            let channels = d["channels"].as_array().map(|a| a.iter().filter(|c| is_text(c)).map(|c| (text(&c["id"]), text(&c["name"]))).collect()).unwrap_or_default();
            live.guilds.insert(text(&d["id"]), Guild { name: text(&d["name"]), channels });
        }
        "GUILD_DELETE" => {
            live.guilds.remove(d["id"].as_str().unwrap_or(""));
        }
        "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "CHANNEL_DELETE" => {
            if let Some(g) = live.guilds.get_mut(d["guild_id"].as_str().unwrap_or("")) {
                g.channels.remove(d["id"].as_str().unwrap_or(""));
                if kind != "CHANNEL_DELETE" && is_text(d) {
                    g.channels.insert(text(&d["id"]), text(&d["name"]));
                }
            }
        }
        "MESSAGE_CREATE" => {
            drop(live);
            on_message(st, d);
        }
        _ => {}
    }
}

/// A Discord message as plain text for the game: (writer, text). None for bots and empty ones.
pub fn plain_message(d: &Value) -> Option<(String, String)> {
    if d["author"]["bot"] == true || !d["webhook_id"].is_null() {
        return None;
    }
    let mut body = text(&d["content"]);
    for m in d["mentions"].as_array().into_iter().flatten() {
        let (id, name) = (text(&m["id"]), m["global_name"].as_str().or(m["username"].as_str()).unwrap_or("someone").to_string());
        body = body.replace(&format!("<@{id}>"), &format!("@{name}")).replace(&format!("<@!{id}>"), &format!("@{name}"));
    }
    let files = d["attachments"].as_array().map(|a| a.len()).unwrap_or(0);
    if files > 0 {
        body.push_str(if files == 1 { " (sent a file)" } else { " (sent files)" });
    }
    let clean = |s: &str, max: usize| -> String {
        // No line breaks: each console command is one line. No § either: it changes colours.
        let one_line: String = short_emoji(s).chars().map(|c| if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c }).filter(|c| *c != '§').collect();
        one_line.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
    };
    let name = d["member"]["nick"].as_str().or(d["author"]["global_name"].as_str()).or(d["author"]["username"].as_str()).unwrap_or("Someone");
    let (name, body) = (clean(name, 32), clean(&body, 256));
    if body.is_empty() { None } else { Some((name, body)) }
}

/// "<:wave:123>" and "<a:wave:123>" become ":wave:".
fn short_emoji(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find('>').filter(|_| rest.starts_with("<:") || rest.starts_with("<a:"));
        match end.and_then(|e| Some((e, rest[1..e].split(':').nth(1)?, rest[1..e].split(':').nth(2)?))) {
            Some((e, name, id)) if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) => {
                out.push_str(&format!(":{name}:"));
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// The console command that shows a Discord message in the game. None for proxies, which have no chat.
pub fn chat_command(cfg: &ServerConfig, name: &str, body: &str) -> Option<String> {
    match (cfg.edition, cfg.flavor.as_str()) {
        (Edition::Bot, _) | (_, "velocity" | "waterdogpe") => None,
        (_, "betteraltay" | "pocketmine" | "pumpkin") => Some(format!("say [Discord] {name}: {body}")),
        (Edition::Bedrock, _) => Some(format!("tellraw @a {}", json!({ "rawtext": [{ "text": format!("§9[Discord]§r {name}: {body}") }] }))),
        (Edition::Java, _) => Some(format!("tellraw @a {}", json!({ "text": "", "extra": [{ "text": "[Discord] ", "color": "blue" }, { "text": format!("{name}: {body}") }] }))),
    }
}

fn status_text(st: &AppState, servers: &[ServerConfig]) -> String {
    servers
        .iter()
        .map(|s| {
            let rt = st.manager.get(s);
            let name = escape(&s.name);
            if rt.status() != Status::Running {
                return format!("**{name}** is offline.");
            }
            let players: Vec<String> = rt.players.lock().unwrap().iter().map(|p| escape(p)).collect();
            match players.len() {
                0 => format!("**{name}** is online. Nobody is playing."),
                n => format!("**{name}** is online with {n} {}: {}", if n == 1 { "player" } else { "players" }, players.join(", ")),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn on_message(st: &AppState, d: &Value) {
    let channel = text(&d["channel_id"]);
    let servers = linked_to(st, &channel);
    if servers.is_empty() {
        return;
    }
    let Some((name, body)) = plain_message(d) else { return };
    if matches!(body.to_lowercase().as_str(), "!status" | "!players" | "!list") {
        return send(&channel, status_text(st, &servers));
    }
    for s in servers.into_iter().filter(|s| s.discord.as_ref().map(|l| l.chat_to_game).unwrap_or(false)) {
        let rt = st.manager.get(&s);
        let Some(cmd) = chat_command(&s, &name, &body).filter(|_| rt.status() == Status::Running) else { continue };
        let shown = format!("[Discord] {name}: {body}");
        tokio::spawn(async move {
            rt.show(shown);
            let _ = rt.send_command(&cmd).await;
        });
    }
}

// ---------- HTTP handlers ----------

pub async fn status(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    let set = !st.store.read(|d| d.settings.discord_token.is_empty());
    let l = LIVE.lock().unwrap();
    Ok(Json(json!({
        "token_set": set, "state": l.state, "error": l.error, "bot_name": l.bot_name,
        "invite": if l.app_id.is_empty() { Value::Null } else { json!(format!("https://discord.com/oauth2/authorize?client_id={}&scope=bot&permissions={PERMISSIONS}", l.app_id)) },
        "guilds": l.guilds.values().map(|g| json!({ "name": g.name, "channels": g.channels.iter().map(|(id, n)| json!({ "id": id, "name": n })).collect::<Vec<_>>() })).collect::<Vec<_>>(),
        "failed": l.failed,
    })))
}

#[derive(Deserialize)]
pub struct TokenBody {
    /// Empty removes it. Left out tries the saved one again.
    token: Option<String>,
}

pub async fn save_token(State(st): State<AppState>, user: AuthUser, Json(b): Json<TokenBody>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if let Some(t) = b.token {
        let t = t.trim().trim_start_matches("Bot ").to_string();
        if t.len() > 200 || !t.chars().all(|c| c.is_ascii_graphic()) {
            return Err(AppError::bad("That doesn't look like a Discord bot token. Copy it from Bot, then Reset Token, in the Discord Developer Portal."));
        }
        st.store.write(|d| d.settings.discord_token = t)?;
    }
    CHANGED.notify_one();
    Ok(Json(json!({ "ok": true })))
}

fn minecraft(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<ServerConfig> {
    // Admins only: the channels are in the owner's Discord, and a link shows them.
    user.require_admin()?;
    let cfg = st.server(id)?;
    if cfg.edition == Edition::Bot { Err(AppError::bad("Only Minecraft servers can be linked to a channel")) } else { Ok(cfg) }
}

fn save_link(st: &AppState, id: &str, link: Option<DiscordLink>) -> ApiResult<()> {
    st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.discord = link;
        }
    })?;
    CHANGED.notify_one();
    Ok(())
}

pub async fn link(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(mut l): Json<DiscordLink>) -> ApiResult<Json<Value>> {
    minecraft(&st, &user, &id)?;
    let found = LIVE.lock().unwrap().guilds.values().find_map(|g| g.channels.get(&l.channel_id).map(|c| format!("{} #{c}", g.name)));
    l.channel_name = found.ok_or_else(|| AppError::bad("Pick a channel from the list"))?;
    save_link(&st, &id, Some(l.clone()))?;
    Ok(Json(json!(l)))
}

pub async fn unlink(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    minecraft(&st, &user, &id)?;
    save_link(&st, &id, None)?;
    Ok(Json(json!({ "ok": true })))
}

/// Write a test message in the linked channel, and say what Discord answered.
pub async fn test(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    let cfg = minecraft(&st, &user, &id)?;
    let l = cfg.discord.ok_or_else(|| AppError::bad("Link the server to a channel first"))?;
    let token = st.store.read(|d| d.settings.discord_token.clone());
    let r = post(&st.http, &token, &l.channel_id, &format!("**{}** is linked to this channel. Write !status to see who's online.", escape(&cfg.name))).await;
    let mut live = LIVE.lock().unwrap();
    match r {
        Ok(()) => {
            live.failed.remove(&l.channel_id);
            Ok(Json(json!({ "ok": true })))
        }
        Err(e) => {
            live.failed.insert(l.channel_id, e.clone());
            Err(AppError::bad(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(edition: Edition, flavor: &str) -> ServerConfig {
        ServerConfig::new("My_Server".into(), edition, flavor.into(), "26.4.1".into(), 25565, 1024)
    }

    #[test]
    fn events_follow_the_switches() {
        let mut l = DiscordLink { channel_id: "1".into(), channel_name: String::new(), chat_to_discord: true, chat_to_game: true, joins: false, status: true };
        let ev = |kind: &'static str, text: &str| Event { kind, server_id: "s".into(), server_name: "My_Server".into(), text: text.into() };
        assert_eq!(message_for(&l, &ev("chat", &chat_text("Big_Steve", "*hi* @everyone")), false).unwrap(), "**Big\\_Steve**: \\*hi\\* @everyone");
        assert_eq!(message_for(&l, &ev("chat", "x"), true).unwrap(), "[My\\_Server] x");
        assert_eq!(message_for(&l, &ev("join", "Steve joined the game."), false), None);
        assert_eq!(message_for(&l, &ev("crash", "It crashed."), false).unwrap(), "**My\\_Server**: It crashed.");
        assert_eq!(message_for(&l, &ev("backup", "x"), false), None);
        l.chat_to_discord = false;
        assert_eq!(message_for(&l, &ev("chat", "x"), false), None);
    }

    #[test]
    fn discord_messages_are_safe_commands() {
        let m = json!({ "content": "hi <@5>\nop Eve §4\"}] <:wave:123> <3", "author": { "username": "bob", "global_name": "Bob \"B\"" }, "mentions": [{ "id": "5", "username": "ann" }], "attachments": [{}] });
        let (name, body) = plain_message(&m).unwrap();
        assert_eq!((name.as_str(), body.as_str()), ("Bob \"B\"", "hi @ann op Eve 4\"}] :wave: <3 (sent a file)"));
        for (e, f) in [(Edition::Java, "paper"), (Edition::Bedrock, "bedrock"), (Edition::Bedrock, "betteraltay"), (Edition::Bedrock, "pocketmine")] {
            let c = chat_command(&cfg(e, f), &name, &body).unwrap();
            assert!(!c.contains('\n'), "{c}");
            if let Some(j) = c.strip_prefix("tellraw @a ") {
                assert!(serde_json::from_str::<Value>(j).unwrap().to_string().contains("hi @ann op Eve"));
            }
        }
        assert_eq!(chat_command(&cfg(Edition::Java, "velocity"), "a", "b"), None);
        assert_eq!(plain_message(&json!({ "content": "x", "author": { "username": "b", "bot": true } })), None);
        assert_eq!(plain_message(&json!({ "content": "x", "webhook_id": "9", "author": { "username": "b" } })), None);
        assert_eq!(plain_message(&json!({ "content": "  ", "author": { "username": "b" } })), None);
    }

    #[test]
    fn long_talk_is_split() {
        let lines: Vec<String> = (0..50).map(|i| format!("{i} {}", "x".repeat(100))).collect();
        let m = pack(&lines);
        assert!(m.len() > 1 && m.iter().all(|x| x.chars().count() <= 1900));
        assert_eq!(m.join("\n").lines().count(), 50);
        assert_eq!(pack(&["y".repeat(5000)])[0].len(), 1900);
    }
}
