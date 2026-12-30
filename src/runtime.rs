//! Running Minecraft server processes: start, stop, console and players.

use crate::store::{Edition, ServerConfig};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{broadcast, mpsc};

const CONSOLE_LINES: usize = 1000;

#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Stopped,
    Installing,
    Starting,
    Running,
    Stopping,
}

pub struct Runtime {
    pub status: Mutex<Status>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    kill_tx: Mutex<Option<mpsc::Sender<()>>>,
    pub pid: Mutex<Option<u32>>,
    console: Mutex<VecDeque<String>>,
    pub tx: broadcast::Sender<String>,
    pub players: Mutex<BTreeSet<String>>,
    pub started_at: Mutex<Option<i64>>,
    edition: Mutex<Edition>,
    /// Server id and name, for webhooks.
    who: Mutex<(String, String)>,
    /// The server's folder, where Bedrock players' Xbox IDs are remembered.
    dir: Mutex<Option<std::path::PathBuf>>,
    /// Set when the panel asked the server to stop, so the exit isn't taken for a crash.
    stop_requested: std::sync::atomic::AtomicBool,
    /// Set by the Cancel button while a server is installing.
    cancel_install: std::sync::atomic::AtomicBool,
    /// Bots: values that are hidden in the console, like tokens.
    secrets: Mutex<Vec<String>>,
}

/// Lines from a program's output. Unlike tokio's own reader it takes text that isn't UTF-8, keeps
/// only the end state of progress bars, and cuts very long lines so they can't fill the memory.
pub struct Lines<R> {
    r: BufReader<R>,
}

const MAX_LINE: usize = 16 * 1024;

impl<R: AsyncRead + Unpin> Lines<R> {
    pub fn new(r: R) -> Self {
        Lines { r: BufReader::new(r) }
    }

    pub async fn next(&mut self) -> Option<String> {
        let mut line: Vec<u8> = Vec::new();
        loop {
            let chunk = match self.r.fill_buf().await {
                Ok(c) if !c.is_empty() => c,
                _ if line.is_empty() => return None,
                _ => break,
            };
            let end = chunk.iter().position(|b| *b == b'\n');
            let take = end.unwrap_or(chunk.len()).min(MAX_LINE - line.len());
            line.extend_from_slice(&chunk[..take]);
            let whole = end == Some(take);
            self.r.consume(take + whole as usize);
            if whole || line.len() >= MAX_LINE {
                break;
            }
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches('\r');
        Some(text.rsplit('\r').next().unwrap_or(text).to_string())
    }
}

#[cfg(unix)]
pub const KILL: i32 = libc::SIGKILL;
#[cfg(not(unix))]
pub const KILL: i32 = 9;

/// Send a signal to a bot and everything it started (they share a process group).
pub fn signal_group(pid: Option<u32>, signal: i32) {
    #[cfg(unix)]
    if let Some(pid) = pid.filter(|p| *p > 1) {
        // SAFETY: a plain system call. The group is the bot's own, made when it was started.
        unsafe {
            libc::kill(-(pid as i32), signal);
        }
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}

impl Runtime {
    fn new(edition: Edition) -> Self {
        let (tx, _) = broadcast::channel(512);
        Runtime {
            status: Mutex::new(Status::Stopped),
            stdin: tokio::sync::Mutex::new(None),
            kill_tx: Mutex::new(None),
            pid: Mutex::new(None),
            console: Mutex::new(VecDeque::new()),
            tx,
            players: Mutex::new(BTreeSet::new()),
            started_at: Mutex::new(None),
            edition: Mutex::new(edition),
            who: Mutex::new((String::new(), String::new())),
            dir: Mutex::new(None),
            stop_requested: std::sync::atomic::AtomicBool::new(false),
            cancel_install: std::sync::atomic::AtomicBool::new(false),
            secrets: Mutex::new(Vec::new()),
        }
    }

    pub fn status(&self) -> Status {
        *self.status.lock().unwrap()
    }

    pub fn set_status(&self, s: Status) {
        let old = std::mem::replace(&mut *self.status.lock().unwrap(), s);
        if old == Status::Starting && s == Status::Running {
            let bot = *self.edition.lock().unwrap() == Edition::Bot;
            self.emit("start", if bot { "The bot is running." } else { "The server is up and players can join." });
        }
        let _ = self.tx.send(format!("\u{1}status:{}", serde_json::to_value(s).unwrap().as_str().unwrap()));
    }

    /// Send an event about this server to the webhooks.
    pub fn emit(&self, kind: &'static str, text: impl Into<String>) {
        let (id, name) = self.who.lock().unwrap().clone();
        crate::events::emit(kind, &id, &name, text);
    }

    /// Add a line to the console, and act on what it says: joins, leaves and chat.
    pub fn push(&self, line: impl Into<String>) {
        let line = self.show(line);
        let id = self.who.lock().unwrap().0.clone();
        crate::extensions::on_console(&id, &line);
        let edition = *self.edition.lock().unwrap();
        if edition == Edition::Bedrock && line.contains("Player connected: ") {
            if let (Some((name, xuid)), Some(dir)) = (crate::ops::xuid_from_line(&line), self.dir.lock().unwrap().clone()) {
                crate::ops::remember(&dir, &name, &xuid);
            }
        }
        if let Some((name, text)) = parse_chat_line(&line, edition) {
            self.emit("chat", crate::discord::chat_text(&name, &text));
            crate::extensions::on_chat(&id, &name, &text);
        } else if let Some(change) = parse_player_line(&line, edition) {
            let mut p = self.players.lock().unwrap();
            match change {
                PlayerChange::Joined(n) => {
                    if p.insert(n.clone()) {
                        self.emit("join", format!("{n} joined the game."));
                    }
                }
                PlayerChange::Left(n) => {
                    if p.remove(&n) {
                        self.emit("leave", format!("{n} left the game."));
                    }
                }
                PlayerChange::List(list) => {
                    *p = list.into_iter().collect();
                }
            }
        }
    }

    /// Add a line to the console history and send it to everyone watching. Returns the line as shown.
    pub fn show(&self, line: impl Into<String>) -> String {
        let mut line = line.into();
        for s in self.secrets.lock().unwrap().iter() {
            if line.contains(s.as_str()) {
                line = line.replace(s.as_str(), "********");
            }
        }
        {
            let mut c = self.console.lock().unwrap();
            if c.len() >= CONSOLE_LINES {
                c.pop_front();
            }
            c.push_back(line.clone());
        }
        let _ = self.tx.send(line.clone());
        line
    }

    pub fn history(&self) -> Vec<String> {
        self.console.lock().unwrap().iter().cloned().collect()
    }

    pub async fn send_command(&self, cmd: &str) -> Result<(), String> {
        let mut guard = self.stdin.lock().await;
        let stdin = guard.as_mut().ok_or("The server isn't running")?;
        stdin.write_all(format!("{}\n", cmd.trim_end()).as_bytes()).await.map_err(|e| e.to_string())?;
        stdin.flush().await.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn cancel_requested(&self) -> bool {
        self.cancel_install.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_cancel(&self, on: bool) {
        self.cancel_install.store(on, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn kill(&self) {
        self.stop_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(tx) = self.kill_tx.lock().unwrap().as_ref() {
            let _ = tx.try_send(());
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum PlayerChange {
    Joined(String),
    Left(String),
    List(Vec<String>),
}

/// Read joins and leaves from a console line.
pub fn parse_player_line(line: &str, edition: Edition) -> Option<PlayerChange> {
    match edition {
        Edition::Bot => None,
        Edition::Java => {
            // Velocity: "[12:00:00 INFO]: [connected player] Ayub (/1.2.3.4:5) has connected"
            if let Some((_, rest)) = line.split_once("]: [connected player] ") {
                let (name, what) = rest.split_once(" (")?;
                if what.contains(") has connected") {
                    return valid_name(name).map(PlayerChange::Joined);
                }
                if what.contains(") has disconnected") {
                    return valid_name(name).map(PlayerChange::Left);
                }
                return None;
            }
            let msg = line.rsplit_once("]: ").map(|(_, m)| m).unwrap_or(line).trim();
            if let Some(n) = msg.strip_suffix(" joined the game") {
                return valid_name(n).map(PlayerChange::Joined);
            }
            if let Some(n) = msg.strip_suffix(" left the game") {
                return valid_name(n).map(PlayerChange::Left);
            }
            // WaterdogPE: "[/1.2.3.4:5|Ayub] <-> Upstream has connected (...)"
            if let Some((head, _)) = line.split_once("] <-> Upstream has connected") {
                return valid_name(head.rsplit('|').next().unwrap_or("")).map(PlayerChange::Joined);
            }
            if let Some((head, _)) = line.split_once("] -> Upstream has disconnected") {
                return valid_name(head.rsplit('|').next().unwrap_or("")).map(PlayerChange::Left);
            }
            // "There are 2 of a max of 20 players online: Steve, Alex"
            if msg.starts_with("There are ") && msg.contains("players online:") {
                let list = msg.split_once("players online:").map(|(_, l)| l).unwrap_or("");
                // "list uuids" adds " (uuid)" after each name; keep the name alone.
                let names = list
                    .split(',')
                    .map(|n| {
                        let n = n.trim();
                        match n.rsplit_once(" (") {
                            Some((name, rest)) if rest.ends_with(')') => name.trim(),
                            _ => n,
                        }
                    })
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                return Some(PlayerChange::List(names));
            }
            None
        }
        Edition::Bedrock => {
            // BetterAltay: "12:00:00 Server|INFO > Ayub joined the game"
            // PocketMine: "[12:00:00.123] [Server thread/INFO]: Ayub joined the game"
            let msg = php_message(line).unwrap_or(line).trim();
            // Chat, which can say anything.
            if msg.starts_with(['<', '[', '*']) && msg != line {
                return None;
            }
            if let Some(n) = msg.strip_suffix(" joined the game") {
                return valid_name(n).map(PlayerChange::Joined);
            }
            if let Some(n) = msg.strip_suffix(" left the game") {
                return valid_name(n).map(PlayerChange::Left);
            }
            if let Some((_, rest)) = line.split_once("Player connected: ") {
                return valid_name(rest.split(',').next().unwrap_or("")).map(PlayerChange::Joined);
            }
            if let Some((_, rest)) = line.split_once("Player disconnected: ") {
                return valid_name(rest.split(',').next().unwrap_or("")).map(PlayerChange::Left);
            }
            None
        }
    }
}

/// What PocketMine or BetterAltay says in a console line, after its time and level.
fn php_message(line: &str) -> Option<&str> {
    let pocketmine = line.starts_with('[').then(|| line.split_once("]: ")).flatten().filter(|(head, _)| head.contains("] ["));
    pocketmine.or_else(|| line.split_once(" > ")).map(|(_, m)| m)
}

/// Read a chat message from a console line: (player, text). Bedrock Dedicated Server doesn't
/// print chat, so it has none.
pub fn parse_chat_line(line: &str, edition: Edition) -> Option<(String, String)> {
    let msg = match edition {
        Edition::Java => line.split_once("]: ").map(|(_, m)| m)?,
        Edition::Bedrock => php_message(line)?,
        Edition::Bot => return None,
    };
    let msg = msg.strip_prefix("[Not Secure] ").unwrap_or(msg);
    let (name, text) = msg.strip_prefix('<')?.split_once("> ")?;
    let text = text.trim();
    if text.is_empty() { None } else { valid_name(name).map(|n| (n, text.to_string())) }
}

fn valid_name(n: &str) -> Option<String> {
    let n = n.trim();
    if n.is_empty() || n.len() > 32 || n.contains(' ') && n.split(' ').count() > 3 {
        None
    } else {
        Some(n.to_string())
    }
}

/// A server that exited on its own: (server id, exit code).
pub type CrashEvent = (String, Option<i32>);

#[derive(Default)]
pub struct Manager {
    runtimes: Mutex<HashMap<String, Arc<Runtime>>>,
    crash_tx: Mutex<Option<mpsc::UnboundedSender<CrashEvent>>>,
}

impl Manager {
    pub fn set_crash_sender(&self, tx: mpsc::UnboundedSender<CrashEvent>) {
        *self.crash_tx.lock().unwrap() = Some(tx);
    }

    pub fn get(&self, cfg: &ServerConfig) -> Arc<Runtime> {
        let mut map = self.runtimes.lock().unwrap();
        let rt = map.entry(cfg.id.clone()).or_insert_with(|| Arc::new(Runtime::new(cfg.edition))).clone();
        *rt.edition.lock().unwrap() = cfg.edition;
        *rt.who.lock().unwrap() = (cfg.id.clone(), cfg.name.clone());
        if let Some(st) = crate::STATE.get() {
            *rt.dir.lock().unwrap() = Some(st.server_dir(&cfg.id));
        }
        rt
    }

    pub fn existing(&self, id: &str) -> Option<Arc<Runtime>> {
        self.runtimes.lock().unwrap().get(id).cloned()
    }

    pub fn remove(&self, id: &str) {
        self.runtimes.lock().unwrap().remove(id);
    }

    pub fn all(&self) -> Vec<Arc<Runtime>> {
        self.runtimes.lock().unwrap().values().cloned().collect()
    }

    pub async fn start(&self, cfg: &ServerConfig, dir: &Path) -> Result<(), String> {
        let rt = self.get(cfg);
        {
            let mut st = rt.status.lock().unwrap();
            if *st != Status::Stopped {
                return Err(format!("The server is {:?}, not stopped", *st).to_lowercase());
            }
            *st = Status::Starting;
        }
        let _ = rt.tx.send("\u{1}status:starting".into());
        rt.stop_requested.store(false, std::sync::atomic::Ordering::SeqCst);
        rt.set_cancel(false);
        let crash_tx = self.crash_tx.lock().unwrap().clone();
        let mut cfg = cfg.clone();
        let mut bot = None;
        if cfg.edition == Edition::Bot {
            rt.set_status(Status::Installing);
            match crate::bots::prepare(&cfg, dir, &rt, false).await {
                Ok(ready) => {
                    if let Some(st) = crate::STATE.get() {
                        crate::bots::save_result(st, &cfg.id, &ready);
                    }
                    bot = Some(ready);
                    rt.set_status(Status::Starting);
                }
                Err(e) => {
                    let cancelled = e.to_string() == crate::install::CANCELLED;
                    rt.set_cancel(false);
                    rt.push(if cancelled { "[Rusty Panel] Start cancelled.".to_string() } else { format!("[Rusty Panel] Could not start: {e}") });
                    rt.set_status(Status::Stopped);
                    return Err(e.to_string());
                }
            }
            // The variables may have been changed while the bot was being built.
            if let Some(now) = crate::STATE.get().and_then(|st| st.server(&cfg.id).ok()) {
                cfg = now;
            }
        }
        *rt.secrets.lock().unwrap() = crate::bots::secrets(&cfg);
        let cfg = &cfg;
        let java = if cfg.edition == Edition::Java && cfg.flavor != "pumpkin" { crate::java::resolve(cfg, &rt).await } else { java_bin() };
        if rt.cancel_requested() {
            rt.set_cancel(false);
            rt.push("[Rusty Panel] Start cancelled.");
            rt.set_status(Status::Stopped);
            return Err("cancelled".into());
        }
        match spawn(cfg, dir, rt.clone(), crash_tx, &java, bot).await {
            Ok(()) => Ok(()),
            Err(e) => {
                rt.push(format!("[Rusty Panel] Could not start: {e}"));
                rt.set_status(Status::Stopped);
                Err(e)
            }
        }
    }

    /// Ask the server to stop, and kill it if it hasn't stopped after the timeout.
    /// Uses the server's own stop command and shutdown timeout unless `timeout` is given.
    pub async fn stop(&self, cfg: &ServerConfig, timeout: Option<Duration>) -> Result<(), String> {
        let rt = self.get(cfg);
        match rt.status() {
            Status::Stopped => return Ok(()),
            Status::Installing => return Err("The server is still installing".into()),
            _ => {}
        }
        let timeout = timeout.unwrap_or(Duration::from_secs(cfg.shutdown_timeout.clamp(5, 3600) as u64));
        rt.stop_requested.store(true, std::sync::atomic::Ordering::SeqCst);
        rt.set_status(Status::Stopping);
        let what = if cfg.edition == Edition::Bot { "bot" } else { "server" };
        rt.push(format!("[Rusty Panel] Stopping the {what}..."));
        let stop_cmd = if cfg.stop_command.trim().is_empty() { "stop" } else { cfg.stop_command.trim() };
        let by_signal = cfg.edition == Edition::Bot && stop_cmd == crate::bots::STOP_SIGNAL;
        let pid = *rt.pid.lock().unwrap();
        if by_signal {
            #[cfg(unix)]
            signal_group(pid, libc::SIGINT);
        } else if rt.send_command(stop_cmd).await.is_err() {
            rt.kill();
        }
        let started = tokio::time::Instant::now();
        let deadline = started + timeout;
        let mut asked_again = !by_signal;
        while rt.status() != Status::Stopped {
            if !asked_again && started.elapsed() > timeout / 2 {
                asked_again = true;
                #[cfg(unix)]
                signal_group(pid, libc::SIGTERM);
            }
            if tokio::time::Instant::now() > deadline {
                rt.push(format!("[Rusty Panel] The {what} didn't stop in time, so it was killed."));
                rt.kill();
                tokio::time::sleep(Duration::from_secs(2)).await;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(())
    }
}

pub fn java_bin() -> String {
    std::env::var("JAVA_BIN").unwrap_or_else(|_| "java".into())
}

/// Split a command line into words, keeping "quoted parts" together.
pub fn split_command(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                has = true;
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The program and arguments Rusty Panel uses for this server type when no command is set.
pub fn default_launch(cfg: &ServerConfig, dir: &Path) -> Result<Vec<String>, String> {
    match cfg.edition {
        // Worked out by bots::prepare each time a bot starts.
        Edition::Bot => Err("Bots are started another way".into()),
        Edition::Bedrock if cfg.flavor == "betteraltay" => {
            if !dir.join("BetterAltay.phar").exists() || !dir.join("bin/php7/bin/php").exists() {
                return Err("The BetterAltay files are missing. Install them in Update Center.".into());
            }
            Ok(vec!["./bin/php7/bin/php".into(), "BetterAltay.phar".into(), "--no-wizard".into(), "--disable-ansi".into()])
        }
        Edition::Bedrock if cfg.flavor == "pocketmine" => {
            if !dir.join("PocketMine-MP.phar").exists() || !dir.join("bin/php7/bin/php").exists() {
                return Err("The PocketMine-MP files are missing. Install them in Update Center.".into());
            }
            Ok(vec!["./bin/php7/bin/php".into(), "PocketMine-MP.phar".into(), "--no-wizard".into(), "--disable-ansi".into()])
        }
        Edition::Bedrock => {
            let exe = if cfg!(windows) { "bedrock_server.exe" } else { "bedrock_server" };
            if !dir.join(exe).exists() {
                return Err("The Bedrock server files are missing. Install them in Update Center.".into());
            }
            Ok(vec![if cfg!(windows) { exe.to_string() } else { format!("./{exe}") }])
        }
        Edition::Java if cfg.flavor == "pumpkin" => {
            let exe = crate::flavors::pumpkin_exe(dir);
            if !exe.exists() {
                return Err("The Pumpkin program is missing. Install it in Update Center.".into());
            }
            Ok(vec![if cfg!(windows) { "pumpkin.exe".into() } else { "./pumpkin".into() }])
        }
        Edition::Java => {
            let mut args = vec![java_bin()];
            args.extend(split_command(&cfg.java_args));
            args.push(format!("-Xms{}M", cfg.memory_mb.min(1024)));
            args.push(format!("-Xmx{}M", cfg.memory_mb));
            if let Some(file) = crate::flavors::modloader_args_file(dir, &cfg.flavor) {
                if dir.join("user_jvm_args.txt").exists() {
                    args.push("@user_jvm_args.txt".into());
                }
                args.push(format!("@{file}"));
            } else {
                let jar = if cfg.flavor == "quilt" && dir.join("quilt-server-launch.jar").exists() { "quilt-server-launch.jar" } else { "server.jar" };
                if !dir.join(jar).exists() {
                    return Err("server.jar is missing. Install the server or upload a jar in Update Center.".into());
                }
                args.push("-jar".into());
                args.push(jar.into());
            }
            if cfg.flavor != "velocity" {
                args.push("nogui".into());
            }
            Ok(args)
        }
    }
}

/// The command shown in Config, as the panel would run it.
pub fn launch_line(cfg: &ServerConfig, dir: &Path) -> String {
    if !cfg.exec_command.trim().is_empty() {
        return cfg.exec_command.trim().to_string();
    }
    match default_launch(cfg, dir) {
        Ok(a) => a.iter().map(|x| if x.contains(' ') { format!("\"{x}\"") } else { x.clone() }).collect::<Vec<_>>().join(" "),
        Err(_) => String::new(),
    }
}

fn build_command(cfg: &ServerConfig, dir: &Path, java: &str) -> Result<Command, String> {
    let args = if cfg.exec_command.trim().is_empty() { default_launch(cfg, dir)? } else { split_command(&cfg.exec_command) };
    let (program, rest) = args.split_first().ok_or("The start command is empty")?;
    // "java" in the command means the Java this server needs.
    let program = if program == "java" || *program == java_bin() { java } else { program.as_str() };
    // A program like ./bedrock_server is found in the server folder.
    let program_path = if program.starts_with("./") || program.starts_with(".\\") { dir.join(&program[2..]) } else { PathBuf::from(program) };
    let mut cmd = Command::new(program_path);
    cmd.args(rest);
    if cfg.edition == Edition::Java {
        rt_note_java(&mut cmd, java);
    }
    if cfg.edition == Edition::Bedrock {
        cmd.env("LD_LIBRARY_PATH", dir);
    }
    cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    Ok(cmd)
}

/// Names and ports of the servers behind a proxy, in order.
fn backends(cfg: &ServerConfig) -> Vec<(String, u16)> {
    crate::STATE
        .get()
        .map(|st| st.store.read(|d| cfg.proxy_servers.iter().filter_map(|id| d.servers.iter().find(|s| &s.id == id).map(|s| (s.name.clone(), s.port))).collect()))
        .unwrap_or_default()
}

async fn spawn(cfg: &ServerConfig, dir: &Path, rt: Arc<Runtime>, crash_tx: Option<mpsc::UnboundedSender<CrashEvent>>, java: &str, bot: Option<crate::bots::Ready>) -> Result<(), String> {
    // Keep the port in the server's own settings in step with the panel's setting.
    match (cfg.edition, cfg.flavor.as_str()) {
        (Edition::Bot, _) => {}
        (Edition::Java, "pumpkin") => {
            crate::flavors::set_toml_address(&dir.join("pumpkin.toml"), "networking.java", "address", cfg.port).map_err(|e| e.to_string())?;
            if cfg.bedrock_port > 0 {
                crate::flavors::set_pumpkin_bedrock(&dir.join("pumpkin.toml"), cfg.bedrock_port).map_err(|e| e.to_string())?;
            }
        }
        (Edition::Java, "waterdogpe") => {
            let backends = backends(cfg);
            crate::proxy::prepare_waterdog(dir, cfg.port, &backends, cfg.proxy_everyone_server, &cfg.proxy_server_players).map_err(|e| format!("Couldn't write WaterdogPE's config.yml: {e}"))?;
            if backends.is_empty() {
                rt.push("[Rusty Panel] No servers are picked for this proxy yet. Pick them in Config, under Servers behind this proxy.");
            } else {
                rt.push(format!("[Rusty Panel] Servers behind this proxy: {}. Players join {} first.", backends.iter().map(|b| b.0.as_str()).collect::<Vec<_>>().join(", "), backends[0].0));
            }
        }
        (Edition::Java, "velocity") => {
            let backends = backends(cfg);
            crate::velocity::prepare_proxy(dir, cfg.port, &backends).map_err(|e| format!("Couldn't write velocity.toml: {e}"))?;
            if backends.is_empty() {
                rt.push("[Rusty Panel] No servers are picked for this proxy. Pick them in Config, under Servers behind this proxy, or write them in velocity.toml yourself.");
            } else {
                rt.push(format!("[Rusty Panel] Servers behind this proxy: {}. Players join {} first.", backends.iter().map(|b| b.0.as_str()).collect::<Vec<_>>().join(", "), backends[0].0));
            }
        }
        _ => {
            let mut pairs = vec![("server-port", cfg.port.to_string())];
            let props = dir.join("server.properties");
            if cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock" && cfg.beta_apis {
                let dat = crate::addons::world_dir(dir).join("level.dat");
                if dat.exists() {
                    match crate::nbt::enable_beta_apis(&dat) {
                        Ok(true) => rt.push("[Rusty Panel] Turned on Beta APIs for this world."),
                        Ok(false) => {}
                        Err(e) => rt.push(format!("[Rusty Panel] Couldn't turn on Beta APIs in the world's level.dat: {e}")),
                    }
                } else {
                    rt.push("[Rusty Panel] Beta APIs turns on for this world the next time the server starts, once Bedrock has made the world.");
                }
            }
            if cfg.edition == Edition::Bedrock {
                // Behind a WaterdogPE proxy, the proxy checks Xbox sign-ins and this server takes
                // players from it. Turned back on when it's no longer behind a proxy.
                let behind = crate::STATE.get().map(|st| !crate::api::behind_proxy(st, &cfg.id).is_empty()).unwrap_or(false);
                let php = crate::flavors::php_api(&cfg.flavor).is_some();
                let key = if php { "xbox-auth" } else { "online-mode" };
                let (off, on) = if php { ("off", "on") } else { ("false", "true") };
                let marker = dir.join(".rusty-proxy-auth");
                if behind {
                    pairs.push((key, off.to_string()));
                    let _ = std::fs::write(&marker, "Rusty Panel turned off the Xbox sign-in check because a WaterdogPE proxy is in front of this server.\n");
                    rt.push("[Rusty Panel] This server is behind a WaterdogPE proxy, so the proxy checks Xbox sign-ins and this server trusts it.");
                } else if marker.exists() {
                    pairs.push((key, on.to_string()));
                    let _ = std::fs::remove_file(&marker);
                    rt.push("[Rusty Panel] This server isn't behind a proxy any more, so it checks Xbox sign-ins itself again.");
                }
            }
            if cfg.edition == Edition::Java && crate::velocity::can_be_behind(&cfg.flavor) {
                let proxy = crate::STATE.get().and_then(|st| crate::velocity::proxy_of(st, &cfg.id));
                let secret = proxy.as_ref().map(|p| crate::velocity::secret(&p.1)).transpose().map_err(|e| format!("Couldn't read the proxy's secret: {e}"))?;
                match crate::velocity::prepare_backend(dir, secret.as_deref()).map_err(|e| format!("Couldn't connect this server to its proxy: {e}"))? {
                    Some(true) => {
                        pairs.push(("online-mode", "false".into()));
                        rt.push(format!("[Rusty Panel] This server is behind the Velocity proxy {}. The proxy checks Minecraft accounts, and players can only join through it.", proxy.map(|p| p.0).unwrap_or_default()));
                    }
                    Some(false) => {
                        pairs.push(("online-mode", "true".into()));
                        rt.push("[Rusty Panel] This server isn't behind a proxy any more, so it checks Minecraft accounts itself again.");
                    }
                    None => {}
                }
            }
            if cfg.flavor == "pocketmine" {
                pairs.push(("server-portv6", (cfg.port as u32 + 1).min(65535).to_string()));
                crate::flavors::prepare_pocketmine(dir, cfg.port, cfg.public_ip.trim()).map_err(|e| format!("Couldn't set up PocketMine-MP: {e}"))?;
            }
            if cfg.edition == Edition::Bedrock && crate::flavors::php_api(&cfg.flavor).is_none() {
                pairs.push(("server-portv6", (cfg.port as u32 + 1).min(65535).to_string()));
                // Newer Bedrock servers (NetherNet) also use a UDP port setting of their own.
                if property(&props, "server-udp-ports").is_some() {
                    pairs.push(("server-udp-ports", cfg.port.to_string()));
                }
                let ip = cfg.public_ip.trim();
                if !ip.is_empty() {
                    pairs.push(("server-public-ip", ip.to_string()));
                } else if property(&props, "server-public-ip").map(|v| !v.trim().is_empty()).unwrap_or(false) {
                    pairs.push(("server-public-ip", String::new()));
                }
            }
            set_properties(&props, &pairs).map_err(|e| e.to_string())?;
            if cfg.flavor == "crossplay" && !cfg.version.is_empty() {
                let max = crate::update::crossplay_max_cached();
                if !crate::update::within(&cfg.version, &max) {
                    rt.push(format!("[Rusty Panel] Geyser doesn't work with Minecraft {} yet (it works up to {max}), so Bedrock players can't join this server for now. Java players can. When Geyser is updated, open Update Center and press Update to get the new Geyser. Or make a new Java + Bedrock server, which uses Minecraft {max}.", cfg.version));
                }
            }
            if cfg.flavor == "crossplay" && cfg.bedrock_port > 0 {
                if dir.join("plugins/Geyser-Spigot/config.yml").exists() {
                    crate::flavors::set_geyser_config(dir, cfg.bedrock_port).map_err(|e| e.to_string())?;
                } else {
                    rt.push(format!("[Rusty Panel] Geyser makes its settings on this first start. Restart the server once when it's up, so Bedrock players can join on port {} without a Java account.", cfg.bedrock_port));
                }
            }
        }
    }

    let is_bot = cfg.edition == Edition::Bot;
    let mut child = match &bot {
        Some(ready) => crate::bots::start_command(cfg, dir, ready)?,
        None => build_command(cfg, dir, java)?,
    }
    .spawn()
    .map_err(|e| format!("{e}"))?;
    rt.players.lock().unwrap().clear();
    *rt.pid.lock().unwrap() = child.id();
    *rt.started_at.lock().unwrap() = Some(chrono::Utc::now().timestamp());
    *rt.stdin.lock().await = child.stdin.take();
    rt.push(format!("[Rusty Panel] Starting {} ({})", cfg.name, cfg.flavor));

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let ready_markers: &[&str] = match cfg.edition {
        Edition::Java => &["Done (", "For help, type \"help\"", "Started server", "Server started", "Listening on", "listening on"],
        Edition::Bedrock => &["Server started.", "Done ("],
        Edition::Bot => &[],
    };
    let ready_markers: Vec<String> = ready_markers.iter().map(|s| s.to_string()).collect();
    let r1 = rt.clone();
    let bedrock_ops = cfg.edition == Edition::Bedrock && cfg.flavor == "bedrock";
    let op_dir = dir.to_path_buf();
    tokio::spawn(async move {
        let mut lines = Lines::new(stdout);
        while let Some(line) = lines.next().await {
            if r1.status() == Status::Starting && ready_markers.iter().any(|m| line.contains(m.as_str())) {
                r1.push(line);
                r1.set_status(Status::Running);
                continue;
            }
            let reop = if bedrock_ops { crate::ops::spawned_name(&line) } else { None };
            r1.push(line);
            if let Some(name) = reop.filter(|n| crate::ops::name_ops(&op_dir).iter().any(|o| o.eq_ignore_ascii_case(n))) {
                let quoted = if name.contains(' ') { format!("\"{name}\"") } else { name.clone() };
                r1.push(format!("[Rusty Panel] {name} is an operator in Rusty Panel, so they're made op again."));
                let _ = r1.send_command(&format!("op {quoted}")).await;
            }
        }
    });
    let r2 = rt.clone();
    tokio::spawn(async move {
        let mut lines = Lines::new(stderr);
        while let Some(line) = lines.next().await {
            r2.push(line);
        }
    });

    // If a server never prints a line the panel knows, call it running after a while anyway.
    // A bot has no such line, so it's running when it's still there after a moment.
    let r4 = rt.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(if is_bot { 2 } else { 90 })).await;
        if r4.status() == Status::Starting {
            r4.set_status(Status::Running);
        }
    });

    let (kill_tx, mut kill_rx) = mpsc::channel::<()>(1);
    *rt.kill_tx.lock().unwrap() = Some(kill_tx);
    let r3 = rt.clone();
    let server_id = cfg.id.clone();
    let group = if is_bot { child.id() } else { None };
    let what = if is_bot { "bot" } else { "server" };
    let name = if is_bot { "Bot" } else { "Server" };
    tokio::spawn(async move {
        let code = tokio::select! {
            res = child.wait() => res.ok().and_then(|s| s.code()),
            _ = kill_rx.recv() => {
                signal_group(group, KILL);
                let _ = child.kill().await;
                None
            }
        };
        // End anything the bot started and left behind.
        signal_group(group, KILL);
        *r3.stdin.lock().await = None;
        *r3.pid.lock().unwrap() = None;
        *r3.started_at.lock().unwrap() = None;
        *r3.kill_tx.lock().unwrap() = None;
        r3.players.lock().unwrap().clear();
        match code {
            Some(c) => r3.push(format!("[Rusty Panel] {name} stopped (exit code {c}).")),
            None => r3.push(format!("[Rusty Panel] {name} stopped.")),
        }
        let asked = r3.stop_requested.swap(false, std::sync::atomic::Ordering::SeqCst);
        r3.set_status(Status::Stopped);
        if asked {
            r3.emit("stop", format!("The {what} was stopped."));
        }
        if !asked {
            if let Some(tx) = crash_tx {
                let _ = tx.send((server_id, code));
            }
        }
    });
    Ok(())
}

/// Put the chosen Java first on PATH, so tools a server starts use the same Java.
fn rt_note_java(cmd: &mut Command, java: &str) {
    if let Some(bin) = Path::new(java).parent().filter(|p| !p.as_os_str().is_empty()) {
        let old = std::env::var_os("PATH").unwrap_or_default();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(&old));
        if let Ok(joined) = std::env::join_paths(paths) {
            cmd.env("PATH", joined);
        }
        if let Some(home) = bin.parent() {
            cmd.env("JAVA_HOME", home);
        }
    }
}

/// Set keys in a server.properties file, keeping every other line as it was.
pub fn set_properties(path: &Path, pairs: &[(&str, String)]) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    for (k, v) in pairs {
        let prefix = format!("{k}=");
        match lines.iter_mut().find(|l| l.trim_start().starts_with(&prefix)) {
            Some(l) => *l = format!("{k}={v}"),
            None => lines.push(format!("{k}={v}")),
        }
    }
    std::fs::write(path, lines.join("\n") + "\n")
}

pub fn read_properties(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| l.split_once('=').map(|(k, v)| (k.trim().to_string(), v.to_string())))
        .collect()
}

pub fn property(path: &Path, key: &str) -> Option<String> {
    read_properties(path).into_iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(c: Option<PlayerChange>) -> (String, String) {
        match c {
            Some(PlayerChange::Joined(n)) => ("join".into(), n),
            Some(PlayerChange::Left(n)) => ("left".into(), n),
            Some(PlayerChange::List(l)) => ("list".into(), l.join(",")),
            None => ("none".into(), String::new()),
        }
    }

    #[test]
    fn java_players() {
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Steve joined the game", Edition::Java)), ("join".into(), "Steve".into()));
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Steve left the game", Edition::Java)), ("left".into(), "Steve".into()));
        assert_eq!(
            names(parse_player_line("[12:00:01] [Server thread/INFO]: There are 2 of a max of 20 players online: Steve, Alex", Edition::Java)),
            ("list".into(), "Steve,Alex".into())
        );
        assert_eq!(names(parse_player_line("[12:00:01] [Server thread/INFO]: Done (3.2s)!", Edition::Java)).0, "none");
        // "list uuids" puts each player's UUID after their name; the name alone must be kept,
        // or that player's leave isn't matched later.
        assert_eq!(
            names(parse_player_line("[12:00:01] [Server thread/INFO]: There are 2 of a max of 20 players online: Steve (069a79f4-44e9-4726-a5be-fca90e38aaf5), Alex (853c80ef-3c37-49fd-aa49-938b674adae6)", Edition::Java)),
            ("list".into(), "Steve,Alex".into())
        );
    }

    #[test]
    fn velocity_players() {
        let l = |t: &str| names(parse_player_line(t, Edition::Java));
        assert_eq!(l("[17:00:01 INFO]: [connected player] Ayub (/192.168.1.5:51234) has connected"), ("join".into(), "Ayub".into()));
        assert_eq!(l("[17:00:09 INFO]: [connected player] Ayub (/192.168.1.5:51234) has disconnected"), ("left".into(), "Ayub".into()));
        assert_eq!(l("[17:00:02 INFO]: [server connection] Ayub -> lobby has connected").0, "none");
        assert_eq!(l("[17:00:02 INFO]: [connected player] Ayub (/1.2.3.4:5) executed command /server lobby").0, "none");
    }

    #[test]
    fn chat_lines() {
        let c = |t: &str, e| parse_chat_line(t, e);
        let hi = Some(("Steve".to_string(), "hi <all>".to_string()));
        assert_eq!(c("[12:00:01 INFO]: <Steve> hi <all>", Edition::Java), hi);
        assert_eq!(c("[12:00:01] [Async Chat Thread - #0/INFO]: [Not Secure] <Steve> hi <all>", Edition::Java), hi);
        assert_eq!(c("12:00:00 Server|INFO > <Steve> hi <all>", Edition::Bedrock), hi);
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: <Steve> hi <all>", Edition::Bedrock), hi);
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: <Steve> a > <Bob> b", Edition::Bedrock), Some(("Steve".into(), "a > <Bob> b".into())));
        assert_eq!(c("[12:00:00.123] [Server thread/INFO]: Steve joined the game", Edition::Bedrock), None);
        assert_eq!(c("[12:00:01 INFO]: Steve joined the game", Edition::Java), None);
        assert_eq!(c("[12:00:01 INFO]: [Server] <not a player> x", Edition::Java), None);
    }

    #[test]
    fn pocketmine_joins() {
        let p = |t: &str| parse_player_line(t, Edition::Bedrock);
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: Ayoub Mcraft joined the game"), Some(PlayerChange::Joined("Ayoub Mcraft".into())));
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: Steve left the game"), Some(PlayerChange::Left("Steve".into())));
        // Someone who types it in chat hasn't joined.
        assert_eq!(p("[12:00:00.123] [Server thread/INFO]: <Steve> Bob joined the game"), None);
        assert_eq!(p("12:00:00 Server|INFO > <Steve> x > Bob joined the game"), None);
    }

    #[tokio::test]
    async fn odd_output() {
        let mut data = b"one\r\n10%\r50%\r100%\nbad \xff byte\n".to_vec();
        data.extend(vec![b'x'; MAX_LINE + 5]);
        data.extend(b"\nlast");
        let mut l = Lines::new(&data[..]);
        let mut got = Vec::new();
        while let Some(x) = l.next().await {
            got.push(x);
        }
        assert_eq!(got[..3], ["one".to_string(), "100%".into(), "bad \u{fffd} byte".into()]);
        assert_eq!((got[3].len(), got[4].as_str(), got[5].as_str()), (MAX_LINE, "xxxxx", "last"));
    }

    #[test]
    fn bedrock_players() {
        assert_eq!(
            names(parse_player_line("[2026-12-23 10:00:00:000 INFO] Player connected: Ayub, xuid: 2535", Edition::Bedrock)),
            ("join".into(), "Ayub".into())
        );
        assert_eq!(
            names(parse_player_line("[2026-12-23 10:00:00:000 INFO] Player disconnected: Ayub, xuid: 2535, pfid: x", Edition::Bedrock)),
            ("left".into(), "Ayub".into())
        );
    }

    #[test]
    fn command_splitting_and_launch() {
        assert_eq!(split_command(r#"java -Xmx2G -jar "my server.jar" nogui"#), vec!["java", "-Xmx2G", "-jar", "my server.jar", "nogui"]);
        assert_eq!(split_command("  ./bedrock_server  "), vec!["./bedrock_server"]);
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = ServerConfig::new("s".into(), Edition::Java, "forge".into(), "1.20.1".into(), 25565, 4096);
        assert!(default_launch(&cfg, dir.path()).is_err());
        let lib = dir.path().join("libraries/net/minecraftforge/forge/1.20.1-47.2.0");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join(if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" }), "x").unwrap();
        std::fs::write(dir.path().join("user_jvm_args.txt"), "# x").unwrap();
        let a = default_launch(&cfg, dir.path()).unwrap();
        assert!(a.contains(&"@user_jvm_args.txt".to_string()) && a.iter().any(|x| x.starts_with("@libraries/net/minecraftforge/forge/1.20.1-47.2.0/")), "{a:?}");
        assert_eq!(a.last().unwrap(), "nogui");
        cfg.flavor = "velocity".into();
        std::fs::write(dir.path().join("server.jar"), "x").unwrap();
        let v = default_launch(&cfg, dir.path()).unwrap();
        assert_eq!(&v[v.len() - 2..], &["-jar".to_string(), "server.jar".to_string()]);
        cfg.exec_command = "java -jar other.jar".into();
        assert_eq!(launch_line(&cfg, dir.path()), "java -jar other.jar");
    }

    #[test]
    fn properties_keep_other_lines() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("server.properties");
        std::fs::write(&p, "#comment\nmotd=Hi\nserver-port=1\n").unwrap();
        set_properties(&p, &[("server-port", "25566".into()), ("level-name", "world".into())]).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert_eq!(t, "#comment\nmotd=Hi\nserver-port=25566\nlevel-name=world\n");
        assert_eq!(property(&p, "motd").as_deref(), Some("Hi"));
    }
}
