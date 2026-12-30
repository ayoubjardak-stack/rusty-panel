//! Things that happen to servers (started, stopped, crashed, backed up, players joining) are
//! sent to webhooks, like Crafty: Discord, or any address that takes JSON (Slack, Mattermost,
//! Home Assistant and others read the "text" field).
//!
//! Also keeps the audit log: who did what in the panel, newest last, in data/audit.jsonl.

use crate::store::Webhook;
use crate::AppState;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::OnceLock;
use tokio::sync::mpsc;

#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub kind: &'static str,
    pub server_id: String,
    pub server_name: String,
    pub text: String,
}

/// The kinds of event a webhook can listen to, with names for people.
pub const KINDS: &[(&str, &str)] = &[
    ("start", "Server started"),
    ("stop", "Server stopped"),
    ("crash", "Server crashed"),
    ("backup", "Backup made"),
    ("join", "Player joined"),
    ("leave", "Player left"),
    ("install", "Server installed or updated"),
];

static TX: OnceLock<mpsc::UnboundedSender<Event>> = OnceLock::new();

/// Queue an event for the webhooks. Cheap, and never waits.
pub fn emit(kind: &'static str, server_id: &str, server_name: &str, text: impl Into<String>) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(Event { kind, server_id: server_id.into(), server_name: server_name.into(), text: text.into() });
    }
}

pub fn start(st: AppState) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let _ = TX.set(tx);
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            crate::discord::on_event(&st, &ev);
            crate::extensions::on_event(&ev);
            let hooks: Vec<Webhook> = st.store.read(|d| d.settings.webhooks.clone());
            for hook in hooks.into_iter().filter(|h| h.wants(&ev)) {
                let http = st.http.clone();
                let ev = ev.clone();
                let panel = st.store.read(|d| d.settings.panel_name.clone());
                tokio::spawn(async move {
                    if let Err(e) = send(&http, &hook, &ev, &panel).await {
                        tracing::warn!("Webhook {} failed: {e}", hook.name);
                    }
                });
            }
        }
    });
}

impl Webhook {
    pub fn wants(&self, ev: &Event) -> bool {
        self.enabled && self.events.iter().any(|e| e == ev.kind) && (self.servers.is_empty() || self.servers.iter().any(|s| s == &ev.server_id))
    }
}

fn colour(kind: &str) -> u32 {
    match kind {
        "start" | "join" => 0x3fb950,
        "stop" | "leave" => 0x8b949e,
        "crash" => 0xf85149,
        _ => 0xe8743b,
    }
}

pub fn payload(hook: &Webhook, ev: &Event, panel: &str) -> Value {
    let title = KINDS.iter().find(|(k, _)| *k == ev.kind).map(|(_, n)| *n).unwrap_or(ev.kind);
    if hook.kind == "discord" {
        json!({
            "username": panel,
            "embeds": [{ "title": format!("{title}: {}", ev.server_name), "description": ev.text, "color": colour(ev.kind), "timestamp": chrono::Utc::now().to_rfc3339() }]
        })
    } else {
        json!({
            "event": ev.kind, "title": title, "server": ev.server_name, "server_id": ev.server_id,
            "message": ev.text, "text": format!("{title}: {} - {}", ev.server_name, ev.text),
            "panel": panel, "time": chrono::Utc::now().timestamp(),
        })
    }
}

pub async fn send(http: &reqwest::Client, hook: &Webhook, ev: &Event, panel: &str) -> Result<(), String> {
    let r = http
        .post(&hook.url)
        .timeout(std::time::Duration::from_secs(15))
        .json(&payload(hook, ev, panel))
        .send()
        .await
        .map_err(|e| crate::install::error_chain(&e))?;
    if r.status().is_success() {
        Ok(())
    } else {
        let code = r.status();
        let body: String = r.text().await.unwrap_or_default().chars().take(200).collect();
        Err(format!("{code} {body}"))
    }
}

// ---- Audit log ----

#[derive(Serialize, serde::Deserialize, Clone)]
pub struct AuditEntry {
    pub time: i64,
    pub user: String,
    pub action: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub detail: String,
}

static AUDIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const AUDIT_KEEP: usize = 5000;

pub fn audit(st: &AppState, user: &str, action: &str, server_id: &str, detail: &str) {
    let server = if server_id.is_empty() { String::new() } else { st.store.read(|d| d.servers.iter().find(|s| s.id == server_id).map(|s| s.name.clone())).unwrap_or_else(|| server_id.to_string()) };
    let entry = AuditEntry { time: chrono::Utc::now().timestamp(), user: user.into(), action: action.into(), server, detail: detail.chars().take(300).collect() };
    let path = st.data_dir.join("audit.jsonl");
    let _g = AUDIT_LOCK.lock().unwrap();
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}", serde_json::to_string(&entry).unwrap_or_default());
    }
    // Keep the file from growing forever.
    if std::fs::metadata(&path).map(|m| m.len() > 4_000_000).unwrap_or(false) {
        let all = read_audit_file(&path);
        let keep = &all[all.len().saturating_sub(AUDIT_KEEP)..];
        let text: String = keep.iter().map(|e| serde_json::to_string(e).unwrap_or_default() + "\n").collect();
        let _ = std::fs::write(&path, text);
    }
}

fn read_audit_file(path: &std::path::Path) -> Vec<AuditEntry> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

pub fn read_audit(st: &AppState, limit: usize) -> Vec<AuditEntry> {
    let _g = AUDIT_LOCK.lock().unwrap();
    let all = read_audit_file(&st.data_dir.join("audit.jsonl"));
    let mut v: Vec<AuditEntry> = all.into_iter().rev().take(limit).collect();
    v.shrink_to_fit();
    v
}

/// A name for an API call that changed something, for the audit log.
pub fn describe(method: &str, path: &str) -> Option<(String, String)> {
    let p = path.trim_start_matches("/api/");
    let parts: Vec<&str> = p.split('/').collect();
    let server = if parts.first() == Some(&"servers") { parts.get(1).map(|s| s.to_string()).unwrap_or_default() } else { String::new() };
    let what = match (method, parts.as_slice()) {
        ("POST", ["servers"]) => "Created a server",
        ("POST", ["networks"]) => "Created a Velocity network",
        ("PUT", ["servers", _, "variables"]) => "Changed a bot's variables",
        ("PUT", ["servers", _, "discord"]) => "Linked a server to Discord",
        ("DELETE", ["servers", _, "discord"]) => "Unlinked a server from Discord",
        ("PUT", ["discord"]) => "Changed the Discord bot",
        ("POST", ["import"]) => "Imported a server",
        ("PUT", ["servers", _]) => "Changed server config",
        ("DELETE", ["servers", _]) => "Deleted a server",
        ("POST", ["servers", _, "clone"]) => "Cloned a server",
        ("POST", ["servers", _, "reinstall"]) => "Installed or updated the server",
        ("POST", ["servers", _, "install-upload"]) => "Uploaded server files",
        ("POST", ["servers", _, "cancel"]) => "Cancelled an install",
        ("PUT", ["servers", _, "properties"]) => "Changed server.properties",
        ("POST", ["servers", _, "players", ..]) => "Changed players",
        ("POST", ["servers", _, "schedules"]) => "Added a schedule",
        ("PUT", ["servers", _, "schedules", _]) => "Changed a schedule",
        ("DELETE", ["servers", _, "schedules", _]) => "Deleted a schedule",
        ("POST", ["servers", _, "schedules", _, "run"]) => "Ran a schedule",
        ("PUT", ["servers", _, "files", ..]) | ("POST", ["servers", _, "files", ..]) => "Changed files",
        ("DELETE", ["servers", _, "files", ..]) => "Deleted files",
        ("POST", ["servers", _, "backups"]) => "Made a backup",
        ("POST", ["servers", _, "backups", _, "restore"]) => "Restored a backup",
        ("DELETE", ["servers", _, "backups", _]) => "Deleted a backup",
        ("POST", ["servers", _, "addons", ..]) => "Changed add-ons",
        ("POST", ["users"]) => "Added a user",
        ("PUT", ["users", _]) => "Changed a user",
        ("DELETE", ["users", _]) => "Deleted a user",
        ("PUT", ["settings"]) => "Changed panel settings",
        ("POST", ["webhooks"]) | ("PUT", ["webhooks", ..]) | ("DELETE", ["webhooks", ..]) => "Changed webhooks",
        ("POST", ["https"]) | ("POST", ["https", "reset"]) => "Changed the HTTPS certificate",
        ("POST", ["me", "password"]) => "Changed own password",
        ("POST", ["me", "2fa", ..]) | ("DELETE", ["me", "2fa"]) => "Changed two-factor sign-in",
        ("POST", ["me", "keys"]) => "Made an API key",
        ("DELETE", ["me", "keys", _]) => "Deleted an API key",
        // Power and commands are logged by their handlers with more detail; reads aren't logged.
        _ => return None,
    };
    Some((what.to_string(), server))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_names() {
        assert_eq!(describe("DELETE", "/api/servers/abc/backups/x.zip").unwrap(), ("Deleted a backup".to_string(), "abc".to_string()));
        assert_eq!(describe("POST", "/api/servers/abc/power"), None);
        assert_eq!(describe("PUT", "/api/settings").unwrap().0, "Changed panel settings");
    }

    #[test]
    fn webhook_payloads() {
        let ev = Event { kind: "crash", server_id: "s1".into(), server_name: "Survival".into(), text: "exit code 1".into() };
        let mut h = Webhook { id: "w".into(), name: "d".into(), url: "https://x".into(), kind: "discord".into(), events: vec!["crash".into()], servers: vec![], enabled: true };
        let p = payload(&h, &ev, "Rusty Panel");
        assert_eq!(p["embeds"][0]["title"], "Server crashed: Survival");
        assert!(h.wants(&ev));
        h.servers = vec!["other".into()];
        assert!(!h.wants(&ev));
        h.kind = "json".into();
        let p = payload(&h, &ev, "Rusty Panel");
        assert_eq!(p["event"], "crash");
        assert!(p["text"].as_str().unwrap().contains("Survival"));
    }
}
