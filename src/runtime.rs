//! Running Minecraft server processes: start, stop, console and players.

use crate::store::{Edition, ServerConfig};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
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
        }
    }

    pub fn status(&self) -> Status {
        *self.status.lock().unwrap()
    }

    pub fn set_status(&self, s: Status) {
        *self.status.lock().unwrap() = s;
        let _ = self.tx.send(format!("\u{1}status:{}", serde_json::to_value(s).unwrap().as_str().unwrap()));
    }

    /// Add a line to the console history and send it to everyone watching.
    pub fn push(&self, line: impl Into<String>) {
        let line = line.into();
        let edition = *self.edition.lock().unwrap();
        if let Some(change) = parse_player_line(&line, edition) {
            let mut p = self.players.lock().unwrap();
            match change {
                PlayerChange::Joined(n) => {
                    p.insert(n);
                }
                PlayerChange::Left(n) => {
                    p.remove(&n);
                }
                PlayerChange::List(list) => {
                    *p = list.into_iter().collect();
                }
            }
        }
        {
            let mut c = self.console.lock().unwrap();
            if c.len() >= CONSOLE_LINES {
                c.pop_front();
            }
            c.push_back(line.clone());
        }
        let _ = self.tx.send(line);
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

    pub fn kill(&self) {
        if let Some(tx) = self.kill_tx.lock().unwrap().as_ref() {
            let _ = tx.try_send(());
        }
    }
}

pub enum PlayerChange {
    Joined(String),
    Left(String),
    List(Vec<String>),
}

/// Read joins and leaves from a console line.
pub fn parse_player_line(line: &str, edition: Edition) -> Option<PlayerChange> {
    match edition {
        Edition::Java => {
            let msg = line.rsplit_once("]: ").map(|(_, m)| m).unwrap_or(line).trim();
            if let Some(n) = msg.strip_suffix(" joined the game") {
                return valid_name(n).map(PlayerChange::Joined);
            }
            if let Some(n) = msg.strip_suffix(" left the game") {
                return valid_name(n).map(PlayerChange::Left);
            }
            // "There are 2 of a max of 20 players online: Steve, Alex"
            if msg.starts_with("There are ") && msg.contains("players online:") {
                let list = msg.split_once("players online:").map(|(_, l)| l).unwrap_or("");
                let names = list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                return Some(PlayerChange::List(names));
            }
            None
        }
        Edition::Bedrock => {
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

fn valid_name(n: &str) -> Option<String> {
    let n = n.trim();
    if n.is_empty() || n.len() > 32 || n.contains(' ') && n.split(' ').count() > 3 {
        None
    } else {
        Some(n.to_string())
    }
}

#[derive(Default)]
pub struct Manager {
    runtimes: Mutex<HashMap<String, Arc<Runtime>>>,
}

impl Manager {
    pub fn get(&self, cfg: &ServerConfig) -> Arc<Runtime> {
        let mut map = self.runtimes.lock().unwrap();
        let rt = map.entry(cfg.id.clone()).or_insert_with(|| Arc::new(Runtime::new(cfg.edition))).clone();
        *rt.edition.lock().unwrap() = cfg.edition;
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
        match spawn(cfg, dir, rt.clone()).await {
            Ok(()) => Ok(()),
            Err(e) => {
                rt.push(format!("[Rusty Panel] Could not start: {e}"));
                rt.set_status(Status::Stopped);
                Err(e)
            }
        }
    }

    /// Ask the server to stop, and kill it if it hasn't stopped after the timeout.
    pub async fn stop(&self, cfg: &ServerConfig, timeout: Duration) -> Result<(), String> {
        let rt = self.get(cfg);
        match rt.status() {
            Status::Stopped => return Ok(()),
            Status::Installing => return Err("The server is still installing".into()),
            _ => {}
        }
        rt.set_status(Status::Stopping);
        rt.push("[Rusty Panel] Stopping the server...");
        if rt.send_command("stop").await.is_err() {
            rt.kill();
        }
        let deadline = tokio::time::Instant::now() + timeout;
        while rt.status() != Status::Stopped {
            if tokio::time::Instant::now() > deadline {
                rt.push("[Rusty Panel] The server didn't stop in time, so it was killed.");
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

fn build_command(cfg: &ServerConfig, dir: &Path) -> Result<Command, String> {
    let mut cmd = match cfg.edition {
        Edition::Java => {
            if !dir.join("server.jar").exists() {
                return Err("server.jar is missing. Install the server or upload a jar in Files.".into());
            }
            let mut c = Command::new(java_bin());
            for a in cfg.java_args.split_whitespace() {
                c.arg(a);
            }
            c.arg(format!("-Xms{}M", cfg.memory_mb.min(1024)));
            c.arg(format!("-Xmx{}M", cfg.memory_mb));
            c.args(["-jar", "server.jar", "nogui"]);
            c
        }
        Edition::Bedrock => {
            let exe: PathBuf = if cfg!(windows) { dir.join("bedrock_server.exe") } else { dir.join("bedrock_server") };
            if !exe.exists() {
                return Err("The Bedrock server files are missing. Install the server first.".into());
            }
            let mut c = Command::new(exe);
            c.env("LD_LIBRARY_PATH", dir);
            c
        }
    };
    cmd.current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    Ok(cmd)
}

async fn spawn(cfg: &ServerConfig, dir: &Path, rt: Arc<Runtime>) -> Result<(), String> {
    // Keep the port in server.properties in step with the panel's setting.
    let props = dir.join("server.properties");
    let mut pairs = vec![("server-port", cfg.port.to_string())];
    if cfg.edition == Edition::Bedrock {
        pairs.push(("server-portv6", (cfg.port as u32 + 1).min(65535).to_string()));
    }
    set_properties(&props, &pairs).map_err(|e| e.to_string())?;

    let mut child = build_command(cfg, dir)?.spawn().map_err(|e| format!("{e}"))?;
    rt.players.lock().unwrap().clear();
    *rt.pid.lock().unwrap() = child.id();
    *rt.started_at.lock().unwrap() = Some(chrono::Utc::now().timestamp());
    *rt.stdin.lock().await = child.stdin.take();
    rt.push(format!("[Rusty Panel] Starting {} ({})", cfg.name, cfg.flavor));

    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let ready_markers: &[&str] = match cfg.edition {
        Edition::Java => &["Done (", "For help, type \"help\""],
        Edition::Bedrock => &["Server started."],
    };
    let ready_markers: Vec<String> = ready_markers.iter().map(|s| s.to_string()).collect();
    let r1 = rt.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if r1.status() == Status::Starting && ready_markers.iter().any(|m| line.contains(m.as_str())) {
                r1.push(line);
                r1.set_status(Status::Running);
                continue;
            }
            r1.push(line);
        }
    });
    let r2 = rt.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            r2.push(line);
        }
    });

    let (kill_tx, mut kill_rx) = mpsc::channel::<()>(1);
    *rt.kill_tx.lock().unwrap() = Some(kill_tx);
    let r3 = rt.clone();
    tokio::spawn(async move {
        let code = tokio::select! {
            res = child.wait() => res.ok().and_then(|s| s.code()),
            _ = kill_rx.recv() => {
                let _ = child.kill().await;
                None
            }
        };
        *r3.stdin.lock().await = None;
        *r3.pid.lock().unwrap() = None;
        *r3.started_at.lock().unwrap() = None;
        *r3.kill_tx.lock().unwrap() = None;
        r3.players.lock().unwrap().clear();
        match code {
            Some(c) => r3.push(format!("[Rusty Panel] Server stopped (exit code {c}).")),
            None => r3.push("[Rusty Panel] Server stopped."),
        }
        r3.set_status(Status::Stopped);
    });
    Ok(())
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
