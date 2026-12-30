//! Jobs that run on their own: crash restarts, schedules, metrics and old log cleanup.

use crate::runtime::{CrashEvent, Status};
use crate::store::Schedule;
use crate::AppState;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// One metrics sample, taken every 30 seconds while a server runs.
#[derive(Serialize, Clone, Copy)]
pub struct Sample {
    pub t: i64,
    pub cpu: f32,
    pub mem: u64,
    pub players: u32,
}

/// 24 hours of samples at one every 30 seconds.
pub const MAX_SAMPLES: usize = 2880;
pub const SAMPLE_EVERY: Duration = Duration::from_secs(30);

pub fn start(st: AppState, crash_rx: mpsc::UnboundedReceiver<CrashEvent>) {
    tokio::spawn(crash_supervisor(st.clone(), crash_rx));
    tokio::spawn(scheduler(st.clone()));
    tokio::spawn(sampler(st.clone()));
    tokio::spawn(log_cleaner(st));
}

/// Restart a server that stopped without being asked, unless its exit code is on the ignore list.
async fn crash_supervisor(st: AppState, mut rx: mpsc::UnboundedReceiver<CrashEvent>) {
    let mut recent: HashMap<String, Vec<Instant>> = HashMap::new();
    while let Some((id, code)) = rx.recv().await {
        let Ok(cfg) = st.server(&id) else { continue };
        let rt = st.manager.get(&cfg);
        let what = if cfg.edition == crate::store::Edition::Bot { "bot" } else { "server" };
        let shown = code.map(|c| c.to_string()).unwrap_or_else(|| "none".into());
        if code.map(|c| cfg.ignored_codes().contains(&c)).unwrap_or(false) {
            rt.emit("stop", format!("The {what} stopped on its own (exit code {shown})."));
            continue;
        }
        rt.emit("crash", format!("The {what} crashed (exit code {shown}).{}", if cfg.crash_detection { " Rusty Panel is restarting it." } else { "" }));
        if !cfg.crash_detection {
            rt.push(format!("[Rusty Panel] The {what} stopped on its own (exit code {shown}). Crash detection is off, so it stays stopped."));
            continue;
        }
        let times = recent.entry(id.clone()).or_default();
        times.retain(|t| t.elapsed() < Duration::from_secs(600));
        if times.len() >= 3 {
            rt.push(format!("[Rusty Panel] The {what} crashed 3 times in 10 minutes, so Rusty Panel stopped restarting it. Check the console for the cause."));
            continue;
        }
        times.push(Instant::now());
        rt.push(format!("[Rusty Panel] The {what} crashed (exit code {shown}). Restarting it in 5 seconds..."));
        let st2 = st.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            if let Ok(cfg) = st2.server(&cfg.id) {
                let dir = st2.server_dir(&cfg.id);
                let _ = st2.manager.start(&cfg, &dir).await;
            }
        });
    }
}

/// Run due schedules every few seconds.
async fn scheduler(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        let now = chrono::Utc::now().timestamp();
        let due: Vec<(String, Schedule)> = st.store.read(|d| {
            d.servers.iter().flat_map(|s| s.schedules.iter().filter(|j| j.enabled && j.next_run <= now).map(|j| (s.id.clone(), j.clone()))).collect()
        });
        for (sid, job) in due {
            // Move the next run forward first, so a slow job never runs twice.
            let _ = st.store.write(|d| {
                if let Some(j) = d.servers.iter_mut().find(|s| s.id == sid).and_then(|s| s.schedules.iter_mut().find(|j| j.id == job.id)) {
                    if j.once {
                        j.enabled = false;
                    } else {
                        j.next_run = next_after(j, now);
                    }
                    j.last_run = Some(now);
                }
            });
            let st2 = st.clone();
            tokio::spawn(async move { run_job(&st2, &sid, &job).await });
        }
    }
}

/// The first run time after `now`, keeping the schedule's rhythm.
pub fn next_after(job: &Schedule, now: i64) -> i64 {
    let step = job.interval_secs();
    let mut next = job.next_run;
    if next <= now {
        let behind = (now - next) / step + 1;
        next += behind * step;
    }
    next
}

pub async fn run_job(st: &AppState, server_id: &str, job: &Schedule) {
    let Ok(cfg) = st.server(server_id) else { return };
    let rt = st.manager.get(&cfg);
    let dir = st.server_dir(server_id);
    rt.push(format!("[Rusty Panel] Schedule \"{}\": {}", job.name, job.action));
    if job.warn && cfg.edition != crate::store::Edition::Bot && rt.status() == Status::Running && (job.action == "restart" || job.action == "stop") {
        let what = if job.action == "restart" { "restarting" } else { "stopping" };
        let _ = rt.send_command(&format!("say The server is {what} in 30 seconds")).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
    let result: Result<(), String> = match job.action.as_str() {
        "start" => {
            if rt.status() == Status::Stopped { st.manager.start(&cfg, &dir).await } else { Ok(()) }
        }
        "stop" => st.manager.stop(&cfg, None).await,
        "restart" => match st.manager.stop(&cfg, None).await {
            Ok(()) => st.manager.start(&cfg, &dir).await,
            Err(e) => Err(e),
        },
        "command" => {
            let mut r = Ok(());
            for line in job.command.lines().map(str::trim).filter(|l| !l.is_empty()) {
                rt.push(format!("> {line}"));
                if let Err(e) = rt.send_command(line).await {
                    r = Err(e);
                    break;
                }
            }
            r
        }
        "backup" => crate::backups::make_backup(st, &cfg).await.map(|_| ()),
        other => Err(format!("unknown action {other}")),
    };
    if let Err(e) = result {
        rt.push(format!("[Rusty Panel] Schedule \"{}\" didn't run: {e}", job.name));
    }
}

/// Record CPU, memory and players of running servers.
async fn sampler(st: AppState) {
    let mut tick = tokio::time::interval(SAMPLE_EVERY);
    loop {
        tick.tick().await;
        let servers = st.store.read(|d| d.servers.clone());
        let now = chrono::Utc::now().timestamp();
        for cfg in servers {
            let rt = st.manager.get(&cfg);
            if rt.status() != Status::Running && rt.status() != Status::Starting {
                continue;
            }
            let pid = *rt.pid.lock().unwrap();
            let (cpu, mem) = pid.map(|p| st.process_stats(p)).unwrap_or((0.0, 0));
            let players = rt.players.lock().unwrap().len() as u32;
            let mut m = st.metrics.lock().unwrap();
            let q = m.entry(cfg.id.clone()).or_insert_with(VecDeque::new);
            if q.len() >= MAX_SAMPLES {
                q.pop_front();
            }
            q.push_back(Sample { t: now, cpu, mem, players });
        }
    }
}

/// Delete old files in each server's logs/ folder, for servers with a log limit.
async fn log_cleaner(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(3600));
    loop {
        tick.tick().await;
        for cfg in st.store.read(|d| d.servers.clone()).into_iter().filter(|s| s.log_days > 0) {
            let dir = st.server_dir(&cfg.id).join("logs");
            let days = cfg.log_days;
            let removed = tokio::task::spawn_blocking(move || clean_logs(&dir, days)).await.unwrap_or(0);
            if removed > 0 {
                st.manager.get(&cfg).push(format!("[Rusty Panel] Deleted {removed} log file(s) older than {days} days."));
            }
        }
    }
}

pub fn clean_logs(dir: &std::path::Path, days: u32) -> usize {
    // A link could lead to another server's files.
    if dir.is_symlink() {
        return 0;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let limit = std::time::SystemTime::now() - Duration::from_secs(days as u64 * 86400);
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name == "latest.log" || !e.path().is_file() {
            continue;
        }
        if e.metadata().and_then(|m| m.modified()).map(|t| t < limit).unwrap_or(false) && std::fs::remove_file(e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(next: i64, every: u32, unit: &str) -> Schedule {
        Schedule { id: "j".into(), name: "n".into(), action: "restart".into(), command: String::new(), every, unit: unit.into(), enabled: true, next_run: next, last_run: None, once: false, warn: false }
    }

    #[test]
    fn next_run_keeps_rhythm() {
        let j = job(1000, 8, "hours");
        assert_eq!(next_after(&j, 1000), 1000 + 8 * 3600);
        // Panel was off for a day: jump to the next slot after now, not run 3 times.
        assert_eq!(next_after(&j, 1000 + 25 * 3600), 1000 + 32 * 3600);
        assert_eq!(next_after(&job(5000, 10, "minutes"), 100), 5000);
    }

    #[test]
    fn log_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("latest.log"), "x").unwrap();
        std::fs::write(dir.path().join("2026-01-01-1.log.gz"), "x").unwrap();
        assert_eq!(clean_logs(dir.path(), 1), 0);
        let old = std::time::SystemTime::now() - Duration::from_secs(3 * 86400);
        let f = std::fs::File::options().write(true).open(dir.path().join("2026-01-01-1.log.gz")).unwrap();
        f.set_modified(old).unwrap();
        let f2 = std::fs::File::options().write(true).open(dir.path().join("latest.log")).unwrap();
        f2.set_modified(old).unwrap();
        assert_eq!(clean_logs(dir.path(), 1), 1);
        assert!(dir.path().join("latest.log").exists());
    }
}
