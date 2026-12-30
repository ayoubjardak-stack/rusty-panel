//! Extensions: small JavaScript programs, made by anyone, that add things to the panel.
//!
//! - `package.rs`: the .zip and its extension.json
//! - `host.rs` and `prelude.js`: the locked-in process each extension runs in
//! - this file: starts and stops those processes, and does what they ask, if the owner allowed it
//! - `http.rs`: the Extensions page's API, and the pages extensions add
//!
//! An extension never gets users, passwords, API keys, tokens or the panel's settings, and it can't
//! change files: on a Minecraft server a changed file can become a program with the panel's rights.

pub mod host;
pub mod http;
pub mod package;

use crate::runtime::Status;
use crate::store::{Edition, ExtensionState, Role, ServerConfig};
use crate::AppState;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

const LOG_LINES: usize = 500;
/// The longest message taken from an extension.
const MAX_MESSAGE: usize = 2 * 1024 * 1024;
const MAX_STORAGE: usize = 1024 * 1024;
const MAX_READ: u64 = 1024 * 1024;
/// An extension that says nothing for this long, even to a ping, is stuck.
const SILENT: Duration = Duration::from_secs(60);

#[derive(Clone, PartialEq, Debug)]
pub enum Run {
    Off,
    Starting,
    Running,
    /// It stopped by itself and is started again soon.
    Restarting,
}

/// One installed extension while the panel runs.
struct Live {
    id: String,
    log: Mutex<VecDeque<(i64, &'static str, String)>>,
    run: Mutex<Run>,
    /// The running process: a number that changes with each start, its pipe, and its process id.
    process: Mutex<Option<Process>>,
    answers: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    /// Who asked for each page request that is still open.
    askers: Mutex<HashMap<u64, String>>,
    events: Mutex<HashSet<String>>,
    limits: Mutex<HashMap<&'static str, VecDeque<Instant>>>,
    crashes: Mutex<Vec<Instant>>,
    heard: Mutex<Instant>,
    storage: Mutex<Option<Map<String, Value>>>,
    missed: AtomicU64,
}

struct Process {
    run: u64,
    tx: mpsc::Sender<String>,
    stop: mpsc::Sender<()>,
    pid: Option<u32>,
}

static LIVE: OnceLock<RwLock<HashMap<String, Arc<Live>>>> = OnceLock::new();
static STATE: OnceLock<AppState> = OnceLock::new();
static COUNT: AtomicU64 = AtomicU64::new(1);

fn all() -> &'static RwLock<HashMap<String, Arc<Live>>> {
    LIVE.get_or_init(Default::default)
}

fn live(id: &str) -> Arc<Live> {
    if let Some(l) = all().read().unwrap().get(id) {
        return l.clone();
    }
    all().write().unwrap().entry(id.into()).or_insert_with(|| Arc::new(Live::new(id))).clone()
}

/// RUSTY_EXTENSIONS=off starts the panel with every extension off, for when one causes trouble.
pub fn allowed() -> bool {
    !std::env::var("RUSTY_EXTENSIONS").is_ok_and(|v| matches!(v.to_lowercase().as_str(), "off" | "no" | "false" | "0"))
}

pub fn folder(st: &AppState, id: &str) -> PathBuf {
    st.data_dir.join("extensions").join(id)
}

pub fn package_dir(st: &AppState, id: &str) -> PathBuf {
    folder(st, id).join("package")
}

fn saved(st: &AppState, id: &str) -> Option<ExtensionState> {
    st.store.read(|d| d.extensions.iter().find(|e| e.id == id).cloned())
}

/// What the owner allowed, out of what the extension asks for.
fn granted(state: &ExtensionState, m: &package::Manifest) -> Vec<String> {
    m.permissions.iter().filter(|p| state.granted.contains(p)).cloned().collect()
}

/// Start the extensions that are on, when the panel starts.
pub fn start_all(st: &AppState) {
    let _ = STATE.set(st.clone());
    let on: Vec<String> = st.store.read(|d| d.extensions.iter().filter(|e| e.enabled).map(|e| e.id.clone()).collect());
    if !allowed() {
        if !on.is_empty() {
            tracing::info!("Extensions are off (RUSTY_EXTENSIONS=off)");
        }
        return;
    }
    for id in on {
        launch(st, &id);
    }
    tokio::spawn(watch());
}

/// Ask every extension for a sign of life now and then, and stop the ones that don't give one.
async fn watch() {
    let mut tick = tokio::time::interval(Duration::from_secs(15));
    loop {
        tick.tick().await;
        let list: Vec<Arc<Live>> = all().read().unwrap().values().cloned().collect();
        for l in list {
            let Some((tx, stop)) = l.process.lock().unwrap().as_ref().map(|p| (p.tx.clone(), p.stop.clone())) else { continue };
            if l.heard.lock().unwrap().elapsed() > SILENT {
                l.note("error", "[Rusty Panel] The extension stopped answering, so it was stopped.");
                let _ = stop.try_send(());
                continue;
            }
            let _ = tx.try_send(r#"{"t":"ping"}"#.into());
            let missed = l.missed.swap(0, Ordering::Relaxed);
            if missed > 0 {
                l.note("warn", &format!("[Rusty Panel] The extension is too slow, so it missed {missed} events."));
            }
        }
    }
}

/// Start an extension, or start it again with its newest files, settings and permissions.
pub fn launch(st: &AppState, id: &str) {
    halt(id);
    if !allowed() {
        return;
    }
    let l = live(id);
    *l.run.lock().unwrap() = Run::Starting;
    if let Err(e) = l.clone().spawn(st) {
        l.note("error", &format!("[Rusty Panel] Couldn't start: {e}"));
        switch_off(st, &l, &e);
    }
}

/// Stop an extension's process, if it runs.
pub fn halt(id: &str) {
    let l = live(id);
    let p = l.process.lock().unwrap().take();
    if let Some(p) = p {
        let _ = p.stop.try_send(());
    }
    *l.run.lock().unwrap() = Run::Off;
    l.events.lock().unwrap().clear();
    l.answers.lock().unwrap().clear();
    l.askers.lock().unwrap().clear();
}

/// Forget a removed extension.
pub fn forget(id: &str) {
    halt(id);
    all().write().unwrap().remove(id);
}

/// Turn an extension off because of `why`, and remember that for the Extensions page.
fn switch_off(st: &AppState, l: &Live, why: &str) {
    halt(&l.id);
    let _ = st.store.write(|d| {
        if let Some(e) = d.extensions.iter_mut().find(|e| e.id == l.id) {
            e.enabled = false;
            e.error = why.chars().take(500).collect();
        }
    });
    crate::events::audit(st, "Rusty Panel", "Turned off an extension", "", &format!("{}: {}", l.id, why.lines().next().unwrap_or("")));
}

// ---- What happens on the servers, for extensions that listen ----

fn listening(name: &str) -> Vec<Arc<Live>> {
    all().read().unwrap().values().filter(|l| l.events.lock().unwrap().contains(name)).cloned().collect()
}

fn tell(name: &str, server_id: &str, more: Value) {
    let list = listening(name);
    if list.is_empty() {
        return;
    }
    let Some(st) = STATE.get() else { return };
    let Ok(cfg) = st.server(server_id) else { return };
    // A bot's output can hold anything, so it stays with the bot.
    if cfg.edition == Edition::Bot && matches!(name, "console" | "chat") {
        return;
    }
    let mut data = json!({ "server": { "id": cfg.id, "name": cfg.name }, "time": chrono::Utc::now().timestamp() });
    if let (Some(d), Some(m)) = (data.as_object_mut(), more.as_object()) {
        d.extend(m.clone());
    }
    for l in list {
        if saved(st, &l.id).is_some_and(|s| s.all_servers || s.servers.iter().any(|x| x == server_id)) {
            l.event(name, &data);
        }
    }
}

/// A server started, stopped, crashed, and so on.
pub fn on_event(ev: &crate::events::Event) {
    let mut more = json!({ "text": ev.text });
    let player = match ev.kind {
        "chat" => return, // on_chat has it as the player wrote it
        "join" => ev.text.strip_suffix(" joined the game."),
        "leave" => ev.text.strip_suffix(" left the game."),
        _ => None,
    };
    if let Some(p) = player {
        more["player"] = p.into();
    }
    tell(ev.kind, &ev.server_id, more);
}

pub fn on_chat(server_id: &str, player: &str, text: &str) {
    tell("chat", server_id, json!({ "player": player, "text": text }));
}

pub fn on_console(server_id: &str, line: &str) {
    tell("console", server_id, json!({ "line": line }));
}

impl Live {
    fn new(id: &str) -> Self {
        Live {
            id: id.into(),
            log: Default::default(),
            run: Mutex::new(Run::Off),
            process: Default::default(),
            answers: Default::default(),
            askers: Default::default(),
            events: Default::default(),
            limits: Default::default(),
            crashes: Default::default(),
            heard: Mutex::new(Instant::now()),
            storage: Default::default(),
            missed: AtomicU64::new(0),
        }
    }

    fn note(&self, level: &'static str, text: &str) {
        let mut log = self.log.lock().unwrap();
        if log.len() >= LOG_LINES {
            log.pop_front();
        }
        log.push_back((chrono::Utc::now().timestamp(), level, text.chars().take(2000).collect()));
    }

    /// Is this still the process that runs now?
    fn current(&self, run: u64) -> bool {
        self.process.lock().unwrap().as_ref().is_some_and(|p| p.run == run)
    }

    fn event(&self, name: &str, data: &Value) {
        let line = json!({ "t": "event", "name": name, "data": data }).to_string();
        if let Some(p) = self.process.lock().unwrap().as_ref() {
            // Leave room in the pipe for answers.
            if p.tx.capacity() < 100 || p.tx.try_send(line).is_err() {
                self.missed.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// At most `max` times in `secs` seconds.
    fn limit(&self, what: &'static str, max: usize, secs: u64) -> Result<(), String> {
        let mut all = self.limits.lock().unwrap();
        let q = all.entry(what).or_default();
        while q.front().is_some_and(|t| t.elapsed() > Duration::from_secs(secs)) {
            q.pop_front();
        }
        if q.len() >= max {
            return Err(format!("Too many {what}: an extension can do {max} in {secs} seconds"));
        }
        q.push_back(Instant::now());
        Ok(())
    }

    fn spawn(self: Arc<Self>, st: &AppState) -> Result<(), String> {
        let state = saved(st, &self.id).ok_or("It isn't installed")?;
        let dir = package_dir(st, &self.id);
        let m = package::manifest(&dir)?;
        let init = json!({
            "t": "init",
            "files": package::scripts(&dir)?,
            "info": {
                "id": m.id, "name": m.name, "version": m.version, "panel": env!("CARGO_PKG_VERSION"),
                "granted": granted(&state, &m), "settings": m.values(&state.settings),
            },
        });
        let mut cmd = tokio::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        cmd.arg(host::ARG).env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        if let Some(tz) = std::env::var_os("TZ") {
            cmd.env("TZ", tz);
        }
        let mut child = cmd.spawn().map_err(|e| format!("its program couldn't be started: {e}"))?;
        let run = COUNT.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::channel::<String>(1000);
        let (stop, mut stopped) = mpsc::channel::<()>(1);
        let _ = tx.try_send(init.to_string());
        *self.heard.lock().unwrap() = Instant::now();
        *self.storage.lock().unwrap() = None;
        *self.process.lock().unwrap() = Some(Process { run, tx: tx.clone(), stop, pid: child.id() });

        let mut stdin = child.stdin.take().ok_or("no pipe")?;
        tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() {
                    break;
                }
            }
        });
        let stderr = child.stderr.take().ok_or("no pipe")?;
        let me = self.clone();
        tokio::spawn(async move {
            let mut lines = crate::runtime::Lines::new(stderr);
            while let Some(line) = lines.next().await {
                me.note("error", &line);
            }
        });
        let stdout = child.stdout.take().ok_or("no pipe")?;
        let (st, me) = (st.clone(), self.clone());
        tokio::spawn(async move {
            let mut out = BufReader::new(stdout);
            let mut fatal: Option<String> = None;
            let read = async {
                while let Some(line) = message(&mut out).await {
                    if let Ok(v) = serde_json::from_slice::<Value>(&line) {
                        me.take(&st, run, &tx, v, &mut fatal);
                    }
                }
            };
            tokio::select! { _ = read => {}, _ = stopped.recv() => {} }
            let _ = child.kill().await;
            me.ended(&st, run, fatal);
        });
        Ok(())
    }

    /// One message from the extension's process.
    fn take(self: &Arc<Self>, st: &AppState, run: u64, tx: &mpsc::Sender<String>, v: Value, fatal: &mut Option<String>) {
        if !self.current(run) {
            return;
        }
        *self.heard.lock().unwrap() = Instant::now();
        match v["t"].as_str().unwrap_or("") {
            "ready" => *self.run.lock().unwrap() = Run::Running,
            "sub" => {
                if let Some(name) = v["name"].as_str().filter(|n| n.len() < 20) {
                    let needs = if matches!(name, "chat" | "console") { "console.read" } else { "servers.read" };
                    if self.has(st, needs) {
                        self.events.lock().unwrap().insert(name.into());
                    }
                }
            }
            "log" => match self.limit("log lines", 300, 60) {
                Ok(()) => self.note(level(&v["level"]), v["text"].as_str().unwrap_or("")),
                Err(_) => {
                    if self.limit("log warnings", 1, 60).is_ok() {
                        self.note("warn", "[Rusty Panel] The extension writes too much in its log, so some lines are left out.");
                    }
                }
            },
            "slow" => {
                self.note("error", v["text"].as_str().unwrap_or(""));
                if self.limit("slow runs", 5, 600).is_err() {
                    switch_off(st, self, "It kept running for too long, over and over, so Rusty Panel turned it off.");
                }
            }
            "stuck" => self.note("error", v["text"].as_str().unwrap_or("")),
            "fatal" => *fatal = Some(v["text"].as_str().unwrap_or("unknown error").chars().take(2000).collect()),
            "res" => {
                let Some(n) = v["n"].as_u64() else { return };
                self.askers.lock().unwrap().remove(&n);
                if let Some(a) = self.answers.lock().unwrap().remove(&n) {
                    let _ = a.send(match v["err"].as_str() {
                        Some(e) => Err(e.chars().take(500).collect()),
                        None => Ok(v["ok"].clone()),
                    });
                }
            }
            "call" => {
                let (me, st, tx) = (self.clone(), st.clone(), tx.clone());
                tokio::spawn(async move {
                    let r = me.call(&st, v["fn"].as_str().unwrap_or(""), &v["args"], v["page"].as_u64()).await;
                    let r = match r {
                        Ok(ok) => json!({ "ok": ok }),
                        Err(err) => json!({ "err": err }),
                    };
                    let _ = tx.send(json!({ "t": "ret", "n": v["n"], "r": r }).to_string()).await;
                });
            }
            _ => {}
        }
    }

    /// The process is gone. If nobody asked for that, start it again, but not forever.
    fn ended(self: &Arc<Self>, st: &AppState, run: u64, fatal: Option<String>) {
        if !self.current(run) {
            return;
        }
        halt(&self.id);
        if let Some(e) = fatal {
            self.note("error", &e);
            return switch_off(st, self, &format!("It couldn't start: {e}"));
        }
        let times = {
            let mut c = self.crashes.lock().unwrap();
            c.retain(|t| t.elapsed() < Duration::from_secs(600));
            c.push(Instant::now());
            c.len()
        };
        if times >= 3 {
            self.crashes.lock().unwrap().clear();
            self.note("error", "[Rusty Panel] The extension crashed 3 times in 10 minutes, so it was turned off.");
            return switch_off(st, self, "It crashed 3 times in 10 minutes, so Rusty Panel turned it off.");
        }
        self.note("error", "[Rusty Panel] The extension crashed. Starting it again in 5 seconds.");
        *self.run.lock().unwrap() = Run::Restarting;
        let (me, st) = (self.clone(), st.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if *me.run.lock().unwrap() == Run::Restarting && saved(&st, &me.id).is_some_and(|s| s.enabled) {
                launch(&st, &me.id);
            }
        });
    }

    fn has(&self, st: &AppState, perm: &str) -> bool {
        let Some(s) = saved(st, &self.id) else { return false };
        s.granted.iter().any(|p| p == perm) && package::manifest(&package_dir(st, &self.id)).is_ok_and(|m| m.permissions.iter().any(|p| p == perm))
    }

    /// Ask the extension something for its page, as this user.
    pub async fn ask(&self, name: &str, data: Value, user: &crate::store::User) -> Result<Value, String> {
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let line = json!({ "t": "page", "n": n, "name": name, "data": data, "user": { "name": user.username, "admin": user.role == Role::Admin } }).to_string();
        self.answers.lock().unwrap().insert(n, tx);
        self.askers.lock().unwrap().insert(n, user.id.clone());
        let sent = self.process.lock().unwrap().as_ref().is_some_and(|p| p.tx.try_send(line).is_ok());
        let r = if sent { tokio::time::timeout(Duration::from_secs(30), rx).await } else { Ok(Ok(Err("The extension isn't running".into()))) };
        self.answers.lock().unwrap().remove(&n);
        self.askers.lock().unwrap().remove(&n);
        match r {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("The extension stopped before it answered".into()),
            Err(_) => Err("The extension didn't answer in 30 seconds".into()),
        }
    }

    // ---- What an extension can ask the panel to do ----

    async fn call(&self, st: &AppState, name: &str, a: &Value, page: Option<u64>) -> Result<Value, String> {
        let state = saved(st, &self.id).ok_or("The extension isn't installed any more")?;
        let m = package::manifest(&package_dir(st, &self.id))?;
        let granted = granted(&state, &m);
        // While it answers a page, it can't do more than the person who opened the page.
        let user = match page {
            None => None,
            Some(n) => {
                let id = self.askers.lock().unwrap().get(&n).cloned().ok_or("That page request is over")?;
                Some(st.store.read(|d| d.users.iter().find(|u| u.id == id).cloned()).ok_or("That user is gone")?)
            }
        };
        let user = user.filter(|u| u.role != Role::Admin);
        let need = |perm: &str| if granted.iter().any(|p| p == perm) { Ok(()) } else { Err(format!("The owner of this panel didn't allow \"{perm}\" for this extension")) };
        let may = |perm: &str| match &user {
            Some(u) if !u.permissions.iter().any(|p| p == perm) => Err("You aren't allowed to do that on this panel. Ask an admin.".to_string()),
            _ => Ok(()),
        };
        let sees = |id: &str| (state.all_servers || state.servers.iter().any(|s| s == id)) && user.as_ref().is_none_or(|u| u.servers.iter().any(|s| s == id));
        let text = |k: &str| a[k].as_str().unwrap_or("");
        let server = || -> Result<ServerConfig, String> { st.server(text("id")).ok().filter(|s| sees(&s.id)).ok_or_else(|| "There's no such server, or this extension wasn't given it".into()) };
        let not_bot = |cfg: ServerConfig| if cfg.edition == Edition::Bot { Err("Extensions can't do that with a bot".to_string()) } else { Ok(cfg) };
        let who = format!("{} (extension)", m.name);

        match name {
            "storage.get" => self.stored(st, |s| Ok((s.get(text("key")).cloned().unwrap_or(Value::Null), false))),
            "storage.keys" => self.stored(st, |s| Ok((s.keys().cloned().collect::<Vec<_>>().into(), false))),
            "storage.remove" => self.stored(st, |s| Ok((Value::Null, s.remove(text("key")).is_some()))),
            "storage.set" => {
                self.limit("storage changes", 300, 60)?;
                let key = text("key");
                if key.is_empty() || key.len() > 200 {
                    return Err("A storage key must be 1 to 200 characters".into());
                }
                self.stored(st, |s| {
                    let old = s.insert(key.into(), a["value"].clone());
                    if serde_json::to_string(s).map_or(true, |t| t.len() > MAX_STORAGE) {
                        match old {
                            Some(o) => s.insert(key.into(), o),
                            None => s.remove(key),
                        };
                        return Err("The extension's storage is full (1 MB)".into());
                    }
                    Ok((Value::Null, true))
                })
            }
            "servers.list" => {
                need("servers.read")?;
                let list = st.store.read(|d| d.servers.clone());
                Ok(list.iter().filter(|s| sees(&s.id)).map(|s| about(st, s)).collect::<Vec<_>>().into())
            }
            "servers.get" => {
                need("servers.read")?;
                Ok(about(st, &server()?))
            }
            "servers.console" => {
                need("console.read")?;
                let rt = st.manager.get(&not_bot(server()?)?);
                let mut lines = rt.history();
                let n = a["lines"].as_f64().unwrap_or(100.0).clamp(1.0, 1000.0) as usize;
                Ok(lines.split_off(lines.len().saturating_sub(n)).into())
            }
            "servers.command" => {
                need("console.write")?;
                may("commands")?;
                let cfg = not_bot(server()?)?;
                let cmd = text("command").trim();
                if cmd.is_empty() || cmd.chars().count() > 1000 || cmd.chars().any(|c| c.is_control()) {
                    return Err("A command must be one line of 1 to 1000 characters".into());
                }
                self.limit("console commands", 60, 10)?;
                let rt = st.manager.get(&cfg);
                rt.send_command(cmd).await?;
                rt.show(format!("[{}] > {cmd}", m.name));
                // The audit log keeps the last few thousand lines, so one extension can't fill it up.
                if self.limit("audited commands", 200, 3600).is_ok() {
                    crate::events::audit(st, &who, "Sent a command", &cfg.id, cmd);
                } else if self.limit("audit notes", 1, 3600).is_ok() {
                    crate::events::audit(st, &who, "Sends many commands", &cfg.id, "More than 200 in an hour. The rest are only in the servers' Terminal.");
                }
                Ok(Value::Null)
            }
            "servers.power" => {
                need("power")?;
                may("power")?;
                let cfg = server()?;
                self.limit("starts and stops", 20, 600)?;
                let (rt, st2) = (st.manager.get(&cfg), st.clone());
                let (now, action) = (rt.status(), text("action").to_string());
                let what = match action.as_str() {
                    "start" if now != Status::Stopped => return Err("The server isn't stopped".into()),
                    "stop" | "restart" if now != Status::Running && now != Status::Starting => return Err("The server isn't running".into()),
                    "start" => "Started the server",
                    "stop" => "Stopped the server",
                    "restart" => "Restarted the server",
                    _ => return Err("Unknown action".into()),
                };
                rt.show(format!("[{}] {what}.", m.name));
                crate::events::audit(st, &who, what, &cfg.id, "");
                tokio::spawn(async move {
                    let dir = st2.server_dir(&cfg.id);
                    if action != "start" && st2.manager.stop(&cfg, None).await.is_err() {
                        return;
                    }
                    if action != "stop" {
                        let _ = st2.manager.start(&cfg, &dir).await;
                    }
                });
                Ok(Value::Null)
            }
            "servers.backup" => {
                need("backups")?;
                may("backups")?;
                let cfg = not_bot(server()?)?;
                self.limit("backups", 10, 3600)?;
                crate::events::audit(st, &who, "Made a backup", &cfg.id, "");
                let st = st.clone();
                tokio::spawn(async move {
                    if let Err(e) = crate::backups::make_backup(&st, &cfg).await {
                        st.manager.get(&cfg).show(format!("[Rusty Panel] The backup an extension asked for failed: {e}"));
                    }
                });
                Ok(Value::Null)
            }
            "servers.files" | "servers.readFile" => {
                need("files.read")?;
                may("files")?;
                let cfg = not_bot(server()?)?;
                self.limit("file reads", 300, 60)?;
                let (root, path, list) = (st.server_dir(&cfg.id), text("path").to_string(), name == "servers.files");
                tokio::task::spawn_blocking(move || if list { list_files(&root, &path) } else { read_file(&root, &path) }).await.map_err(|e| e.to_string())?
            }
            "fetch" => {
                need("network")?;
                self.limit("web requests", 60, 60)?;
                let hosts: Vec<String> = m.hosts.iter().filter(|h| state.hosts.contains(h)).cloned().collect();
                fetch(&m.id, &hosts, a).await
            }
            _ => Err(format!("This version of Rusty Panel has no \"{name}\" for extensions")),
        }
    }

    /// Use the extension's own storage. Saved when `f` says it changed.
    fn stored(&self, st: &AppState, f: impl FnOnce(&mut Map<String, Value>) -> Result<(Value, bool), String>) -> Result<Value, String> {
        let path = folder(st, &self.id).join("storage.json");
        let mut held = self.storage.lock().unwrap();
        let map = held.get_or_insert_with(|| std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default());
        let (value, changed) = f(map)?;
        if changed {
            let tmp = path.with_extension("json.tmp");
            let text = serde_json::to_string(map).map_err(|e| e.to_string())?;
            std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)).map_err(|e| format!("The storage couldn't be saved: {e}"))?;
        }
        Ok(value)
    }
}

fn level(v: &Value) -> &'static str {
    match v.as_str() {
        Some("error") => "error",
        Some("warn") => "warn",
        _ => "info",
    }
}

/// One line from the process, or None when it ends or sends something far too long.
async fn message(r: &mut (impl tokio::io::AsyncBufRead + Unpin)) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        let chunk = r.fill_buf().await.ok().filter(|c| !c.is_empty())?;
        let end = chunk.iter().position(|b| *b == b'\n');
        let n = end.unwrap_or(chunk.len());
        line.extend_from_slice(&chunk[..n]);
        r.consume(n + end.is_some() as usize);
        if end.is_some() {
            return Some(line);
        }
        if line.len() > MAX_MESSAGE {
            return None;
        }
    }
}

/// What an extension sees of a server.
fn about(st: &AppState, cfg: &ServerConfig) -> Value {
    let rt = st.manager.get(cfg);
    let pid = *rt.pid.lock().unwrap();
    let (cpu, memory) = pid.map(|p| if cfg.edition == Edition::Bot { st.group_stats(p) } else { st.process_stats(p) }).unwrap_or((0.0, 0));
    let players: Vec<String> = rt.players.lock().unwrap().iter().cloned().collect();
    let started = *rt.started_at.lock().unwrap();
    json!({
        "id": cfg.id, "name": cfg.name, "edition": cfg.edition, "type": cfg.flavor, "version": cfg.version, "port": cfg.port,
        "status": rt.status(), "players": players, "startedAt": started, "cpu": cpu, "memory": memory, "memoryLimitMb": cfg.memory_mb,
        "maxPlayers": crate::runtime::property(&st.server_dir(&cfg.id).join("server.properties"), "max-players").and_then(|v| v.trim().parse::<u32>().ok()),
    })
}

/// Files extensions never see: the panel's own notes, and the secret a proxy shares with its servers.
fn kept_back(path: &str) -> bool {
    path.replace('\\', "/").split('/').any(|p| p.starts_with('.') && p != "." || p.eq_ignore_ascii_case("forwarding.secret"))
}

fn list_files(root: &std::path::Path, path: &str) -> Result<Value, String> {
    if kept_back(path) {
        return Err("Extensions can't read that".into());
    }
    let dir = crate::files::safe_join(root, path).map_err(|e| e.message)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir).map_err(|_| "That folder doesn't exist")?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(md) = e.metadata() else { continue };
        if !kept_back(&name) && out.len() < 1000 {
            let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            out.push(json!({ "name": name, "folder": md.is_dir(), "size": if md.is_dir() { 0 } else { md.len() }, "modified": modified }));
        }
    }
    Ok(out.into())
}

fn read_file(root: &std::path::Path, path: &str) -> Result<Value, String> {
    if kept_back(path) {
        return Err("Extensions can't read that".into());
    }
    let p = crate::files::safe_join(root, path).map_err(|e| e.message)?;
    // Where the file really is may have another name than the path says, through a link.
    let real = p.canonicalize().map_err(|_| "That file doesn't exist")?;
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let inside = real.strip_prefix(&base).map_err(|_| "That path isn't allowed")?;
    if kept_back(&inside.to_string_lossy()) {
        return Err("Extensions can't read that".into());
    }
    let md = std::fs::metadata(&real).map_err(|e| e.to_string())?;
    if !md.is_file() || md.len() > MAX_READ {
        return Err("Only files up to 1 MB can be read".into());
    }
    let text = String::from_utf8(std::fs::read(&real).map_err(|e| e.to_string())?).map_err(|_| "That file isn't text")?;
    if real.file_name().is_some_and(|n| n == "server.properties") {
        return Ok(without_passwords(&text).into());
    }
    Ok(text.into())
}

/// server.properties holds the passwords for remote control of the server.
fn without_passwords(text: &str) -> String {
    let secret = |k: &str| k.contains("password") || k.contains("secret") || k.contains("token");
    text.lines()
        .map(|l| match l.split_once(['=', ':']) {
            Some((k, v)) if !v.trim().is_empty() && secret(&k.to_lowercase()) => format!("{k}=********"),
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// ---- Web requests ----

/// An address on the internet, not on this computer or the home network.
fn public(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_broadcast() || v.is_multicast() || v.is_documentation() || o[0] == 0 || o[0] >= 240
                || (o[0] == 100 && (64..128).contains(&o[1])) || (o[0] == 192 && o[1] == 0 && o[2] == 0) || (o[0] == 198 && (18..20).contains(&o[1])))
        }
        std::net::IpAddr::V6(v) => {
            let s = v.segments();
            // Only 2000::/3 is the public internet. Two parts of it carry an IPv4 address inside.
            (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && (s[1] == 0 || s[1] == 0xdb8))
        }
    }
}

/// Websites the panel's owner lets extensions reach on the home network, like a Home Assistant:
/// RUSTY_EXTENSION_LOCAL_HOSTS=homeassistant.example.com
fn local_hosts() -> Vec<String> {
    std::env::var("RUSTY_EXTENSION_LOCAL_HOSTS").unwrap_or_default().split(',').map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect()
}

struct PublicOnly;

impl reqwest::dns::Resolve for PublicOnly {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let found: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let local = local_hosts().contains(&host);
            let ok: Vec<std::net::SocketAddr> = found.into_iter().filter(|a| local || public(a.ip())).collect();
            if ok.is_empty() {
                return Err(format!("{host} is on the home network, which extensions can't reach").into());
            }
            Ok(Box::new(ok.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

fn web() -> &'static reqwest::Client {
    static WEB: OnceLock<reqwest::Client> = OnceLock::new();
    WEB.get_or_init(|| {
        reqwest::Client::builder()
            .dns_resolver(Arc::new(PublicOnly))
            // A redirect could lead to another website, so the extension gets to see it instead.
            .redirect(reqwest::redirect::Policy::none())
            // A proxy would look the name up itself, past the check above.
            .no_proxy()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("web client")
    })
}

async fn fetch(id: &str, hosts: &[String], a: &Value) -> Result<Value, String> {
    let url = reqwest::Url::parse(a["url"].as_str().unwrap_or("")).map_err(|_| "That isn't a web address")?;
    let host = url.host_str().unwrap_or("").to_string();
    if !hosts.contains(&host) {
        return Err(format!("This extension isn't allowed to talk to {host}"));
    }
    if url.scheme() != "https" && !(url.scheme() == "http" && local_hosts().contains(&host)) {
        return Err("The address must start with https://".into());
    }
    let method = match a["method"].as_str().unwrap_or("GET") {
        m @ ("GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD") => reqwest::Method::from_bytes(m.as_bytes()).map_err(|e| e.to_string())?,
        m => return Err(format!("{m} requests aren't possible")),
    };
    let mut req = web().request(method, url).header("User-Agent", format!("RustyPanel/{} ({id})", env!("CARGO_PKG_VERSION")));
    for (k, v) in a["headers"].as_object().into_iter().flatten() {
        let v = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
        if ["host", "content-length", "connection", "transfer-encoding", "upgrade", "te", "trailer"].contains(&k.to_lowercase().as_str()) {
            return Err(format!("The header {k} can't be set"));
        }
        let name = reqwest::header::HeaderName::from_bytes(k.as_bytes()).map_err(|_| format!("The header {k:?} isn't right"))?;
        let value = reqwest::header::HeaderValue::from_str(&v).map_err(|_| format!("The value of the header {k} isn't right"))?;
        req = req.header(name, value);
    }
    if let Some(b) = a["body"].as_str() {
        req = req.body(b.to_string());
    }
    let mut res = req.send().await.map_err(|e| crate::install::error_chain(&e))?;
    let status = res.status().as_u16();
    let headers: Map<String, Value> = res.headers().iter().filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.into()))).collect();
    let mut body = Vec::new();
    while let Some(c) = res.chunk().await.map_err(|e| crate::install::error_chain(&e))? {
        body.extend_from_slice(&c);
        if body.len() as u64 > MAX_READ {
            return Err("The answer is too big. An extension can read 1 MB.".into());
        }
    }
    Ok(json!({ "status": status, "headers": headers, "text": String::from_utf8_lossy(&body) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_network_is_off_limits() {
        for ip in ["127.0.0.1", "10.0.0.1", "172.17.0.1", "192.168.1.50", "169.254.169.254", "100.64.0.1", "0.0.0.0", "255.255.255.255", "224.0.0.1", "::1", "::", "fe80::1", "fd00::1", "::ffff:192.168.1.1", "64:ff9b::c0a8:101", "2002:c0a8:101::1"] {
            assert!(!public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "140.82.121.4", "2606:4700::1111"] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn some_files_stay_hidden() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("world/stats")).unwrap();
        std::fs::write(r.join("world/stats/a.json"), "{}").unwrap();
        std::fs::write(r.join(".rusty-players.json"), "x").unwrap();
        std::fs::write(r.join("forwarding.secret"), "x").unwrap();
        std::fs::write(r.join("server.properties"), "motd=Hi\nrcon.password=hunter2\nmanagement-server-secret=abc\nrcon.port=1\n").unwrap();
        assert_eq!(read_file(r, "world/stats/a.json").unwrap(), "{}");
        for bad in [".rusty-players.json", "forwarding.secret", "world/../../x", "world/./../forwarding.secret", "/etc/passwd", "world"] {
            assert!(read_file(r, bad).is_err(), "{bad}");
        }
        let props = read_file(r, "server.properties").unwrap();
        let props = props.as_str().unwrap();
        assert!(props.contains("motd=Hi") && props.contains("rcon.port=1") && !props.contains("hunter2") && !props.contains("abc"));
        let names = list_files(r, "").unwrap().to_string();
        assert!(names.contains("world") && !names.contains("forwarding") && !names.contains(".rusty"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(r.join("forwarding.secret"), r.join("innocent.txt")).unwrap();
            assert!(read_file(r, "innocent.txt").is_err());
        }
    }
}
