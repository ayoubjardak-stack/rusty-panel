//! Bots: programs in Python, Node.js, Rust, Go or Java, or any other program, that run next to the
//! Minecraft servers with the same console, files, backups and schedules.
//!
//! Before a bot starts, `prepare` gets its language (kept in data/runtimes and shared by all bots),
//! installs the libraries in its list, and builds it if the language needs that. The bot, and
//! everything its setup runs, stays in its own folder (see sandbox.rs).

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::flavors::{Addons, Flavor};
use crate::install::CANCELLED;
use crate::runtime::{split_command, Lines, Runtime, Status};
use crate::store::{anyhow_lite::Result, Edition, EnvVar, ServerConfig};
use crate::{sandbox, AppState};
use axum::extract::{Path as AxPath, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;

pub const LANGUAGES: &[Flavor] = &[
    Flavor { id: "python", label: "Python", group: "Languages", addons: Addons::None, note: "Runs main.py or bot.py. Libraries listed in requirements.txt are installed for you." },
    Flavor { id: "node", label: "Node.js (JavaScript or TypeScript)", group: "Languages", addons: Addons::None, note: "Runs the start script or main file in package.json, or index.js. Libraries in package.json are installed for you, and a build script is run if there is one." },
    Flavor { id: "rust", label: "Rust", group: "Languages", addons: Addons::None, note: "Builds your Cargo project before it starts. The first build takes a few minutes. You can also upload a program that's already built for Linux." },
    Flavor { id: "go", label: "Go", group: "Languages", addons: Addons::None, note: "Builds your Go project before it starts. You can also upload a program that's already built for Linux." },
    Flavor { id: "jar", label: "Java (.jar)", group: "Languages", addons: Addons::None, note: "Runs a bot packed as a .jar, like a JDA bot. Upload the .jar with its libraries inside." },
    Flavor { id: "program", label: "Other program", group: "Other", addons: Addons::None, note: "Runs a Linux program or a .sh script that you upload." },
];

pub fn get(id: &str) -> Option<&'static Flavor> {
    LANGUAGES.iter().find(|f| f.id == id)
}

/// Folders that are made again by setup, so backups, copies and uploads leave them out.
pub const REBUILT: &[&str] = &[".venv", "node_modules", "target", ".cache", ".tmp"];

/// The example bot for a language: (path, text).
fn starter(lang: &str) -> &'static [(&'static str, &'static str)] {
    match lang {
        "python" => &[("main.py", include_str!("starters/python/main.py")), ("requirements.txt", include_str!("starters/python/requirements.txt"))],
        "node" => &[("index.js", include_str!("starters/node/index.js")), ("package.json", include_str!("starters/node/package.json"))],
        "rust" => &[("src/main.rs", include_str!("starters/rust/src/main.rs")), ("Cargo.toml", include_str!("starters/rust/Cargo.toml.txt"))],
        "go" => &[("main.go", include_str!("starters/go/main.go.txt")), ("go.mod", include_str!("starters/go/go.mod.txt"))],
        _ => &[],
    }
}

pub fn has_starter(lang: &str) -> bool {
    !starter(lang).is_empty()
}

// ---------- finding what to run ----------

/// A regular file in the bot's folder that isn't too big to read. Links are not followed.
fn read_small(dir: &Path, name: &str) -> Option<String> {
    let p = dir.join(name);
    let md = std::fs::symlink_metadata(&p).ok()?;
    if !md.is_file() || md.len() > 4_000_000 {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

fn is_file(dir: &Path, name: &str) -> bool {
    std::fs::symlink_metadata(dir.join(name)).map(|m| m.is_file()).unwrap_or(false)
}

/// The first of `names` that exists, or the only file at the top with one of the endings.
pub fn find_main(dir: &Path, names: &[&str], endings: &[&str]) -> Option<String> {
    if let Some(n) = names.iter().find(|n| is_file(dir, n)) {
        return Some(n.to_string());
    }
    let found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| endings.iter().any(|x| n.ends_with(x)))
        .collect();
    if found.len() == 1 { found.into_iter().next() } else { None }
}

/// The only Linux program (ELF file) at the top of the folder.
fn find_program(dir: &Path) -> Option<String> {
    let is_elf = |p: &Path| {
        let mut head = [0u8; 4];
        std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && &head == b"\x7fELF"
    };
    let found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false) && is_elf(&e.path()))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    if found.len() == 1 { found.into_iter().next() } else { None }
}

/// A start script that only runs one file with node, like "node index.js". Running it directly
/// gives the bot the stop signal and shows its real memory use, instead of npm's.
pub fn plain_node_script(script: &str) -> Option<Vec<String>> {
    if script.contains(['&', '|', ';', '<', '>', '$', '`', '*', '(', '%', '\\']) {
        return None;
    }
    let words = split_command(script);
    (words.len() > 1 && words[0] == "node").then_some(words)
}

/// A file name inside the bot's folder, as typed in Config.
pub fn check_main(name: &str) -> std::result::Result<String, String> {
    let n = name.trim().replace('\\', "/");
    let n = n.trim_start_matches("./").to_string();
    let bad = n.starts_with(['/', '-']) || n.len() > 200 || n.contains(['\n', '\r', '\0']) || Path::new(&n).components().any(|c| !matches!(c, std::path::Component::Normal(_)));
    if bad { Err("Write the main file as a path inside the bot's folder, like src/main.py".into()) } else { Ok(n) }
}

fn hash(parts: &[String]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

// ---------- running things in the bot's folder ----------

/// Settings of the panel that setup and bots need to reach the internet behind a company proxy.
/// Nothing else of the panel's own environment reaches a bot.
const PASSED_ON: &[&str] = &["TZ", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "no_proxy", "SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS", "PIP_CERT", "REQUESTS_CA_BUNDLE", "CARGO_HTTP_CAINFO", "JAVA_TOOL_OPTIONS"];

/// Names Rusty Panel sets itself.
const RESERVED: &[&str] = &["PATH", "HOME", "TMPDIR", "PWD", "LD_LIBRARY_PATH", "LD_PRELOAD"];

fn runtimes() -> Result<PathBuf> {
    Ok(crate::STATE.get().ok_or("the panel isn't ready")?.data_dir.join("runtimes"))
}

struct Place<'a> {
    dir: &'a Path,
    /// Folders put in front on PATH.
    bins: Vec<PathBuf>,
}

impl Place<'_> {
    /// A command that runs in the bot's folder and can't leave it.
    fn command(&self, args: &[String]) -> Result<Command> {
        let (program, rest) = args.split_first().ok_or("The start command is empty")?;
        let mut cmd = Command::new(if program.contains('/') && !program.starts_with('/') { self.dir.join(program.trim_start_matches("./")) } else { PathBuf::from(program) });
        let old = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
        let path = std::env::join_paths(self.bins.iter().cloned().chain(std::env::split_paths(&old)))?;
        let tmp = self.dir.join(".tmp");
        let cache = self.dir.join(".cache");
        for d in [&tmp, &cache] {
            // A link here could lead the panel outside the bot's folder, so it's replaced.
            if d.is_symlink() {
                std::fs::remove_file(d)?;
            }
            std::fs::create_dir_all(d)?;
        }
        cmd.args(rest).current_dir(self.dir).env_clear();
        for k in PASSED_ON {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
        cmd.env("PATH", path)
            .env("HOME", &cache)
            .env("TMPDIR", &tmp)
            .env("LANG", "C.UTF-8")
            .env("PYTHONUNBUFFERED", "1")
            .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
            .env("NO_UPDATE_NOTIFIER", "1")
            .env("npm_config_cache", cache.join("npm"))
            .env("CARGO_HOME", cache.join("cargo"))
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_TERM_PROGRESS_WHEN", "never")
            .env("GOPATH", cache.join("go"))
            .env("GOCACHE", cache.join("go-build"));
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        let data = crate::STATE.get().map(|s| s.data_dir.canonicalize()).transpose()?;
        let read = data.iter().flat_map(|d| [d.join("runtimes"), d.join("java")]).collect();
        sandbox::limit(&mut cmd, &sandbox::Access { write: vec![self.dir.to_path_buf()], read }).map_err(|e| format!("couldn't keep the bot in its own folder ({e})"))?;
        Ok(cmd)
    }

    /// Run one setup step and show what it prints. With `capture`, its output is returned instead.
    async fn step(&self, rt: &Arc<Runtime>, args: &[&str], capture: bool) -> Result<String> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let mut child = self.command(&args)?.stdin(Stdio::null()).spawn().map_err(|e| format!("couldn't run {}: {e}", args[0]))?;
        let pid = child.id();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(bool, String)>();
        let (mut out, mut err, tx2) = (Lines::new(child.stdout.take().unwrap()), Lines::new(child.stderr.take().unwrap()), tx.clone());
        tokio::spawn(async move { while let Some(l) = out.next().await { if tx.send((true, l)).is_err() { break } } });
        tokio::spawn(async move { while let Some(l) = err.next().await { if tx2.send((false, l)).is_err() { break } } });
        let mut captured = String::new();
        let mut take = |(stdout, line): (bool, String)| {
            if capture && stdout {
                if captured.len() < 20_000_000 {
                    captured.push_str(&line);
                    captured.push('\n');
                }
            } else if !line.trim().is_empty() {
                rt.push(line);
            }
        };
        let status = loop {
            tokio::select! {
                Some(l) = rx.recv() => take(l),
                s = child.wait() => break s?,
                _ = tokio::time::sleep(std::time::Duration::from_millis(300)) => {}
            }
            if rt.cancel_requested() {
                crate::runtime::signal_group(pid, crate::runtime::KILL);
                let _ = child.kill().await;
                return Err(CANCELLED.into());
            }
        };
        // The last lines can arrive just after the program ends.
        while let Ok(Some(l)) = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv()).await {
            take(l);
        }
        if status.success() { Ok(captured) } else { Err(format!("\"{}\" didn't work (exit code {}). The lines above say why.", shown(&args), status.code().unwrap_or(-1)).into()) }
    }
}

/// The start of a command, short enough for a message.
fn shown(args: &[String]) -> String {
    let name = args[0].rsplit('/').next().unwrap_or("");
    std::iter::once(name).chain(args.iter().skip(1).map(String::as_str)).filter(|a| !a.starts_with("--")).take(4).collect::<Vec<_>>().join(" ")
}

// ---------- languages ----------

static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn arch(x64: &'static str, arm64: &'static str) -> &'static str {
    if cfg!(target_arch = "aarch64") { arm64 } else { x64 }
}

fn plain_version(v: &str) -> bool {
    v.split('.').count() == 3 && v.split('.').all(|p| p.parse::<u32>().is_ok())
}

/// Node.js versions: the newest long-term one first, then the newest of each other line from 18 up.
pub fn parse_node_versions(v: &Value) -> Vec<String> {
    let all: Vec<(String, bool)> = v
        .as_array()
        .map(|a| a.iter().filter_map(|x| Some((x["version"].as_str()?.trim_start_matches('v').to_string(), x["lts"].is_string()))).filter(|(v, _)| plain_version(v)).collect())
        .unwrap_or_default();
    let major = |v: &str| v.split('.').next().and_then(|m| m.parse::<u32>().ok()).unwrap_or(0);
    let mut out: Vec<String> = all.iter().find(|(_, lts)| *lts).map(|(v, _)| v.clone()).into_iter().collect();
    for (v, _) in &all {
        if major(v) >= 18 && !out.iter().any(|o| major(o) == major(v)) {
            out.push(v.clone());
        }
    }
    out
}

/// Go versions from the module proxy's list, newest first: the newest of each of the last lines.
pub fn parse_go_versions(list: &str, platform: &str) -> Vec<String> {
    let mut all: Vec<String> = list.lines().filter_map(|l| l.trim().strip_prefix("v0.0.1-go")?.strip_suffix(&format!(".{platform}")).map(String::from)).filter(|v| plain_version(v)).collect();
    all.sort_by(|a, b| crate::install::cmp_versions(b, a));
    let line = |v: &str| v.rsplit_once('.').map(|(l, _)| l.to_string()).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for v in all {
        if !out.iter().any(|o| line(o) == line(&v)) {
            out.push(v);
        }
    }
    out.truncate(6);
    out
}

/// Where languages come from. Each can be changed, for example to a mirror.
fn source(var: &str, usual: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| usual.into())
}
fn node_dist() -> String {
    source("NODE_DIST_URL", "https://nodejs.org/dist")
}
fn go_toolchains() -> String {
    source("GO_TOOLCHAIN_URL", "https://proxy.golang.org/golang.org/toolchain/@v")
}
fn rust_dist() -> String {
    source("RUST_DIST_URL", "https://static.rust-lang.org")
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
    let host = url.split('/').nth(2).unwrap_or(url);
    let r = http.get(url).send().await.map_err(|e| format!("couldn't reach {host} ({})", crate::install::error_chain(&e)))?;
    if r.status().is_success() { Ok(r) } else { Err(format!("{host} answered {}", r.status()).into()) }
}

/// Versions to pick from for a language. Empty when there is only one.
pub async fn versions(http: &reqwest::Client, lang: &str) -> Result<Vec<String>> {
    Ok(match lang {
        "node" => parse_node_versions(&fetch(http, &format!("{}/index.json", node_dist())).await?.json().await?),
        "go" => parse_go_versions(&fetch(http, &format!("{}/list", go_toolchains())).await?.text().await?, arch("linux-amd64", "linux-arm64")),
        _ => vec![],
    })
}

/// The exact version to use, and its folder. Downloads it the first time.
async fn ensure_download(http: &reqwest::Client, lang: &str, version: &str, rt: &Arc<Runtime>) -> Result<(String, PathBuf)> {
    let base = runtimes()?.join(lang);
    let version = if plain_version(version) { version.to_string() } else { versions(http, lang).await?.into_iter().next().ok_or("no version was listed")? };
    let home = base.join(&version);
    let _guard = LOCK.lock().await;
    if home.exists() {
        return Ok((version, home));
    }
    std::fs::create_dir_all(&base)?;
    let (name, url) = if lang == "node" {
        ("Node.js", format!("{}/v{version}/node-v{version}-linux-{}.tar.gz", node_dist(), arch("x64", "arm64")))
    } else {
        ("Go", format!("{}/v0.0.1-go{version}.{}.zip", go_toolchains(), arch("linux-amd64", "linux-arm64")))
    };
    rt.push(format!("[Rusty Panel] Downloading {name} {version}. It's kept for your other bots too..."));
    let archive = base.join(format!("{version}.download"));
    crate::install::download_file(http, &url, &archive, rt).await?;
    rt.push(format!("[Rusty Panel] Unpacking {name} {version}..."));
    let (a, staging, target, is_go) = (archive.clone(), base.join(format!("{version}.part")), home.clone(), lang == "go");
    tokio::task::spawn_blocking(move || -> Result<()> {
        // Go's files are two folders deep in its zip: golang.org/toolchain@.../
        crate::java::unpack_tree(&a, &staging, if is_go { 2 } else { 1 })?;
        #[cfg(unix)]
        if is_go {
            use std::os::unix::fs::PermissionsExt;
            for e in ["bin", "pkg/tool"].iter().flat_map(|d| walkdir::WalkDir::new(staging.join(d))).flatten().filter(|e| e.file_type().is_file()) {
                std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(0o755))?;
            }
        }
        std::fs::rename(&staging, &target)?;
        let _ = std::fs::remove_file(&a);
        Ok(())
    })
    .await??;
    drop_unused(lang, &base, &version);
    Ok((version, home))
}

/// Delete downloaded versions that no bot uses any more.
fn drop_unused(lang: &str, base: &Path, keep: &str) {
    let Some(st) = crate::STATE.get() else { return };
    let used: Vec<String> = st.store.read(|d| d.servers.iter().filter(|s| s.edition == Edition::Bot && s.flavor == lang).map(|s| s.version.clone()).collect());
    for e in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if plain_version(&n) && n != keep && !used.contains(&n) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Rust's stable toolchain, from rustup. Returns its bin folder.
async fn ensure_rust(http: &reqwest::Client, update: bool, rt: &Arc<Runtime>) -> Result<PathBuf> {
    let base = runtimes()?.join("rust");
    let triple = arch("x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu");
    let bin = base.join("toolchains").join(format!("stable-{triple}")).join("bin");
    let _guard = LOCK.lock().await;
    if bin.join("cargo").exists() && !update {
        return Ok(bin);
    }
    std::fs::create_dir_all(&base)?;
    rt.push("[Rusty Panel] Getting the newest stable Rust. It's kept for your other bots too...");
    let init = base.join("rustup-init");
    crate::install::download_file(http, &format!("{}/rustup/dist/{triple}/rustup-init", rust_dist()), &init, rt).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&init, std::fs::Permissions::from_mode(0o755))?;
    }
    let out = Command::new(&init)
        .args(["-y", "--no-modify-path", "--profile", "minimal", "--default-toolchain", "stable"])
        .env("RUSTUP_HOME", &base)
        .env("CARGO_HOME", base.join("cargo"))
        .env("RUSTUP_INIT_SKIP_PATH_CHECK", "yes")
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::select! {
        o = out => o.map_err(|e| format!("couldn't run Rust's installer: {e}"))?,
        _ = cancelled(rt) => return Err(CANCELLED.into()),
    };
    let _ = std::fs::remove_file(&init);
    if !out.status.success() || !bin.join("cargo").exists() {
        let text = String::from_utf8_lossy(&out.stderr).trim().lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" ");
        return Err(format!("Rust's installer didn't finish: {text}").into());
    }
    Ok(bin)
}

async fn cancelled(rt: &Arc<Runtime>) {
    while !rt.cancel_requested() {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

/// "3.12.3" from "Python 3.12.3", or "1.92.0" from "rustc 1.92.0 (...)".
fn version_of(program: &Path) -> Option<String> {
    let out = std::process::Command::new(program).arg("--version").output().ok()?;
    String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).map(String::from)
}

// ---------- setup ----------

/// A bot that is ready to start.
pub struct Ready {
    pub args: Vec<String>,
    pub bins: Vec<PathBuf>,
    pub version: String,
    pub stamp: String,
}

/// Get everything the bot needs and work out how to start it. Libraries are installed again only
/// when their list changed, or with `force`.
pub async fn prepare(cfg: &ServerConfig, dir: &Path, rt: &Arc<Runtime>, force: bool) -> Result<Ready> {
    let http = &crate::STATE.get().ok_or("the panel isn't ready")?.http;
    let dir = &dir.canonicalize()?;
    let mut place = Place { dir, bins: vec![] };
    let main = check_main(&cfg.bot_main)?;
    if !main.is_empty() && !is_file(dir, &main) {
        return Err(format!("{main} isn't in the bot's folder. Upload it in Files, or change the main file in Config.").into());
    }
    let main = Some(main).filter(|m| !m.is_empty());
    let mut ready = Ready { args: vec![], bins: vec![], version: cfg.version.clone(), stamp: String::new() };
    match cfg.flavor.as_str() {
        "python" => {
            let python = which("python3").ok_or("Python isn't installed on this computer")?;
            ready.version = version_of(&python).unwrap_or_default();
            let main = main.or_else(|| find_main(dir, &["main.py", "bot.py", "app.py", "run.py", "index.py", "src/main.py", "src/bot.py"], &[".py"]));
            let (reqs, project) = (read_small(dir, "requirements.txt"), read_small(dir, "pyproject.toml"));
            ready.stamp = hash(&[ready.version.clone(), reqs.clone().unwrap_or_default(), project.clone().unwrap_or_default()]);
            if force || ready.stamp != cfg.bot_stamp || !dir.join(".venv/bin/python").exists() {
                rt.push(format!("[Rusty Panel] Setting up Python {} for this bot...", ready.version));
                place.step(rt, &["python3", "-m", "venv", "--clear", ".venv"], false).await?;
                let pip = [".venv/bin/python", "-m", "pip", "install", "--no-input", "--progress-bar", "off"];
                if reqs.is_some() {
                    rt.push("[Rusty Panel] Installing the libraries in requirements.txt...");
                    place.step(rt, &[&pip[..], &["-r", "requirements.txt"]].concat(), false).await?;
                } else if project.is_some() {
                    rt.push("[Rusty Panel] Installing the project in pyproject.toml...");
                    place.step(rt, &[&pip[..], &["."]].concat(), false).await?;
                } else {
                    rt.push("[Rusty Panel] There's no requirements.txt, so no libraries were installed.");
                }
            }
            place.bins.push(dir.join(".venv/bin"));
            let main = main.ok_or("No main.py or bot.py was found. Upload your bot in Files, or set its main file in Config.")?;
            ready.args = vec![".venv/bin/python".into(), main];
        }
        "node" => {
            let (version, home) = ensure_download(http, "node", &cfg.version, rt).await?;
            place.bins.push(home.join("bin"));
            ready.version = version;
            let text = read_small(dir, "package.json");
            let package: Value = match &text {
                Some(t) => serde_json::from_str(t).map_err(|e| format!("package.json has a mistake in it: {e}"))?,
                None => Value::Null,
            };
            let lock = read_small(dir, "package-lock.json");
            if let Some(t) = &text {
                let stamp = |lock: Option<String>| hash(&[ready.version.clone(), t.clone(), lock.unwrap_or_default()]);
                ready.stamp = stamp(lock.clone());
                if force || ready.stamp != cfg.bot_stamp || !dir.join("node_modules").exists() {
                    rt.push("[Rusty Panel] Installing the libraries in package.json...");
                    let quiet = ["--no-audit", "--no-fund", "--loglevel=error"];
                    place.step(rt, &[&["npm", if lock.is_some() { "ci" } else { "install" }][..], &quiet].concat(), false).await?;
                    std::fs::create_dir_all(dir.join("node_modules"))?;
                    // npm install writes package-lock.json.
                    ready.stamp = stamp(read_small(dir, "package-lock.json"));
                }
                if package["scripts"]["build"].is_string() {
                    rt.push("[Rusty Panel] Running the build script...");
                    place.step(rt, &["npm", "run", "build", "--silent"], false).await?;
                }
            }
            let from_package = || {
                let script = package["scripts"]["start"].as_str()?;
                Some(plain_node_script(script).unwrap_or_else(|| ["npm", "start", "--silent"].map(String::from).to_vec()))
            };
            let found = || {
                let named = package["main"].as_str().and_then(|m| check_main(m).ok()).filter(|m| is_file(dir, m));
                named.or_else(|| find_main(dir, &["index.js", "bot.js", "main.js", "index.mjs", "index.ts", "bot.ts", "main.ts", "src/index.js", "src/bot.js", "dist/index.js", "src/index.ts"], &[".js", ".mjs", ".cjs", ".ts"]))
            };
            ready.args = match main {
                Some(m) => vec!["node".into(), m],
                None => from_package().or_else(|| found().map(|m| vec!["node".into(), m])).ok_or("No index.js or start script was found. Upload your bot in Files, or set its main file in Config.")?,
            };
        }
        "rust" if is_file(dir, "Cargo.toml") => {
            let bin = ensure_rust(http, force, rt).await?;
            ready.version = version_of(&bin.join("rustc")).unwrap_or_default();
            place.bins.push(bin);
            rt.push("[Rusty Panel] Building the bot. Only what changed is built again...");
            let out = place.step(rt, &["cargo", "build", "--release", "--message-format=json-render-diagnostics"], true).await?;
            let built = cargo_programs(&out);
            let pick = main.as_deref().and_then(|m| m.rsplit('/').next()).map(|m| m.trim_end_matches(".rs")).and_then(|m| built.iter().find(|(n, _)| n == m)).or_else(|| built.first());
            let path = pick.map(|(_, p)| p.clone()).ok_or("The Cargo project built, but it has no program to run (no src/main.rs).")?;
            ready.args = vec![path];
        }
        "go" if is_file(dir, "go.mod") => {
            let (version, home) = ensure_download(http, "go", &cfg.version, rt).await?;
            ready.version = version;
            place.bins.push(home.join("bin"));
            let stamp = |dir: &Path| hash(&[read_small(dir, "go.mod").unwrap_or_default(), read_small(dir, "go.sum").unwrap_or_default()]);
            if force || stamp(dir) != cfg.bot_stamp {
                rt.push("[Rusty Panel] Getting the libraries in go.mod...");
                place.step(rt, &["go", "mod", "tidy"], false).await?;
            }
            ready.stamp = stamp(dir);
            rt.push("[Rusty Panel] Building the bot. Only what changed is built again...");
            let folder = main.as_deref().and_then(|m| m.rsplit_once('/')).map(|(f, _)| format!("./{f}")).unwrap_or_else(|| ".".into());
            place.step(rt, &["go", "build", "-o", ".cache/bot", &folder], false).await?;
            ready.args = vec![".cache/bot".into()];
        }
        "jar" => {
            let java = crate::java::resolve(cfg, rt).await;
            if let Some(bin) = Path::new(&java).parent().filter(|p| !p.as_os_str().is_empty()) {
                place.bins.push(bin.to_path_buf());
            }
            let jar = main.or_else(|| find_main(dir, &["bot.jar", "app.jar"], &[".jar"])).ok_or("No .jar was found. Upload your bot's .jar in Files. If there are several, set the main file in Config.")?;
            ready.args = vec![java];
            ready.args.extend(split_command(&cfg.java_args));
            ready.args.extend([format!("-Xmx{}M", cfg.memory_mb), "-XX:-UsePerfData".into(), format!("-Djava.io.tmpdir={}", dir.join(".tmp").display()), "-jar".into(), jar]);
        }
        // Another program, or a Rust or Go bot that was uploaded already built.
        lang => {
            let start = main.or_else(|| find_program(dir)).or_else(|| if lang == "program" { find_main(dir, &["start.sh", "run.sh"], &[".sh"]) } else { None });
            let start = match (start, lang) {
                (Some(s), _) => s,
                (None, _) if !cfg.exec_command.trim().is_empty() => String::new(),
                (None, "rust") => return Err("No Cargo.toml was found. Upload your Cargo project in Files, or a program that's already built for Linux.".into()),
                (None, "go") => return Err("No go.mod was found. Upload your Go project in Files, or a program that's already built for Linux.".into()),
                _ => return Err("No program was found. Upload it in Files, and set its name as the main file in Config if there are several.".into()),
            };
            if !start.is_empty() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(dir.join(&start), std::fs::Permissions::from_mode(0o755))?;
                }
                ready.args = if start.ends_with(".sh") { vec!["sh".into(), start] } else { vec![format!("./{start}")] };
            }
        }
    }
    if !cfg.exec_command.trim().is_empty() {
        ready.args = split_command(&cfg.exec_command);
    }
    ready.bins = place.bins;
    Ok(ready)
}

/// Programs that `cargo build` made: (name, path), from its JSON lines.
pub fn cargo_programs(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["target"]["kind"].as_array().map(|k| k.iter().any(|x| x == "bin")).unwrap_or(false))
        .filter_map(|v| Some((v["target"]["name"].as_str()?.to_string(), v["executable"].as_str()?.to_string())))
        .collect()
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The command that starts a prepared bot, with its variables.
pub fn start_command(cfg: &ServerConfig, dir: &Path, ready: &Ready) -> std::result::Result<Command, String> {
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
    let mut cmd = Place { dir: &dir, bins: ready.bins.clone() }.command(&ready.args).map_err(|e| e.to_string())?;
    for v in cfg.bot_env.iter().filter(|v| !v.value.is_empty()) {
        cmd.env(&v.name, &v.value);
    }
    if cfg.port > 0 {
        cmd.env("PORT", cfg.port.to_string());
    }
    cmd.stdin(Stdio::piped());
    Ok(cmd)
}

/// Values that must not show in the console. Very short ones would hide ordinary text.
pub fn secrets(cfg: &ServerConfig) -> Vec<String> {
    cfg.bot_env.iter().filter(|v| v.secret && v.value.len() >= 6).map(|v| v.value.clone()).collect()
}

/// Remember the version and the library list that a setup ended with.
pub fn save_result(st: &AppState, id: &str, ready: &Ready) {
    let _ = st.store.write(|d| {
        if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
            s.version = ready.version.clone();
            s.bot_stamp = ready.stamp.clone();
        }
    });
}

/// Set the bot up in the background, with progress in its console.
pub fn start_setup(st: &AppState, cfg: ServerConfig, force: bool) {
    let rt = st.manager.get(&cfg);
    rt.set_cancel(false);
    rt.set_status(Status::Installing);
    let st = st.clone();
    tokio::spawn(async move {
        match prepare(&cfg, &st.server_dir(&cfg.id), &rt, force).await {
            Ok(ready) => {
                save_result(&st, &cfg.id, &ready);
                let empty: Vec<&str> = cfg.bot_env.iter().filter(|v| v.secret && v.value.is_empty()).map(|v| v.name.as_str()).collect();
                rt.push(if empty.is_empty() {
                    "[Rusty Panel] The bot is ready. Press Start.".to_string()
                } else {
                    format!("[Rusty Panel] The bot is ready. Fill in {} in the Variables tab, then press Start.", empty.join(" and "))
                });
                rt.emit("install", "The bot was set up.");
            }
            Err(e) if e.to_string() == CANCELLED => rt.push("[Rusty Panel] Setup cancelled. It goes on when you press Start."),
            Err(e) => rt.push(format!("[Rusty Panel] Setup stopped: {e}")),
        }
        rt.set_status(Status::Stopped);
    });
}

// ---------- HTTP handlers ----------

/// Bots run what's in their files. Where they can't be kept in their own folder, that code could
/// read the whole panel, so then only admins may change it.
pub fn guard(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<()> {
    let is_bot = st.store.read(|d| d.servers.iter().any(|s| s.id == id && s.edition == Edition::Bot));
    if is_bot && !user.is_admin() && !sandbox::available() {
        return Err(AppError::new(axum::http::StatusCode::FORBIDDEN, "Only admins can change this bot's files, because this computer can't keep bots in their own folder"));
    }
    Ok(())
}

/// Make a new bot. Called by api::create_server, which has checked that the user is an admin.
pub fn create(st: &AppState, name: String, lang: &str, version: &str, memory_mb: Option<u32>, example: bool) -> ApiResult<ServerConfig> {
    get(lang).ok_or_else(|| AppError::bad("Pick a language from the list"))?;
    let mut cfg = ServerConfig::new(name, Edition::Bot, lang.into(), version.trim().into(), 0, memory_mb.unwrap_or(512).clamp(64, 65536));
    cfg.stop_command = STOP_SIGNAL.into();
    cfg.shutdown_timeout = 20;
    cfg.count_players = false;
    cfg.backup_before_update = false;
    cfg.backup_exclude = REBUILT.iter().map(|s| s.to_string()).collect();
    let dir = st.server_dir(&cfg.id);
    std::fs::create_dir_all(&dir)?;
    let files = if example { starter(lang) } else { &[] };
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap_or(&dir))?;
        std::fs::write(p, text.replace("\r\n", "\n"))?;
    }
    if !files.is_empty() {
        cfg.bot_env.push(EnvVar { name: "DISCORD_TOKEN".into(), value: String::new(), secret: true });
    }
    st.store.write(|d| d.servers.push(cfg.clone()))?;
    if files.is_empty() {
        st.manager.get(&cfg).push("[Rusty Panel] Upload your bot's files in Files (a .zip in Setup is easiest), then press Start.");
    } else {
        start_setup(st, cfg.clone(), false);
    }
    Ok(cfg)
}

/// The stop "command" that means a Ctrl+C signal, like in a terminal.
pub const STOP_SIGNAL: &str = "^C";

fn variables_json(cfg: &ServerConfig) -> Value {
    json!({ "variables": cfg.bot_env.iter().map(|v| json!({ "name": v.name, "secret": v.secret, "set": !v.value.is_empty(), "value": if v.secret { "" } else { v.value.as_str() } })).collect::<Vec<_>>() })
}

fn bot(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<ServerConfig> {
    user.require_server(id)?;
    let cfg = st.server(id)?;
    if cfg.edition == Edition::Bot { Ok(cfg) } else { Err(AppError::bad("Only bots have this")) }
}

pub async fn variables(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Value>> {
    Ok(Json(variables_json(&bot(&st, &user, &id)?)))
}

#[derive(Deserialize)]
pub struct NewVar {
    name: String,
    /// Left out keeps the saved value.
    value: Option<String>,
    #[serde(default)]
    secret: bool,
}

#[derive(Deserialize)]
pub struct VarsBody {
    variables: Vec<NewVar>,
}

/// Work out the new list. A secret's old value is kept when no new one comes, but only as a secret.
pub fn merge_vars(old: &[EnvVar], new: Vec<NewVar>) -> std::result::Result<Vec<EnvVar>, String> {
    let mut out: Vec<EnvVar> = Vec::new();
    for n in new {
        let name = n.name.trim().to_string();
        if name.is_empty() || name.len() > 100 || name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("\"{name}\" can't be a variable name. Use letters, numbers and _, like DISCORD_TOKEN."));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(format!("{name} is set by Rusty Panel. Pick another name."));
        }
        if out.iter().any(|v| v.name == name) {
            return Err(format!("{name} is in the list twice"));
        }
        let value = match n.value {
            Some(v) if v.contains('\0') || v.len() > 20_000 => return Err(format!("The value of {name} is too long or has odd characters")),
            Some(v) => v.trim_end_matches(['\r', '\n']).to_string(),
            None => match old.iter().find(|v| v.name == name) {
                Some(v) if v.secret && !n.secret => return Err(format!("Type the value of {name} again to stop hiding it")),
                Some(v) => v.value.clone(),
                None => String::new(),
            },
        };
        out.push(EnvVar { name, value, secret: n.secret });
    }
    if out.len() > 100 { Err("That's too many variables".into()) } else { Ok(out) }
}

pub async fn save_variables(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>, Json(b): Json<VarsBody>) -> ApiResult<Json<Value>> {
    let cfg = bot(&st, &user, &id)?;
    let vars = merge_vars(&cfg.bot_env, b.variables).map_err(AppError::bad)?;
    let cfg = st.store.write(|d| {
        let s = d.servers.iter_mut().find(|s| s.id == id)?;
        s.bot_env = vars;
        Some(s.clone())
    })?;
    Ok(Json(variables_json(&cfg.ok_or_else(|| AppError::not_found("No such server"))?)))
}

/// Put uploaded files in the bot's folder: the contents of a .zip, or the files themselves.
/// Files that are already there and not in the upload stay.
pub fn place_upload(files: &[PathBuf], dir: &Path) -> ApiResult<usize> {
    let mut n = 0;
    for f in files {
        let is_zip = f.extension().map(|x| x.eq_ignore_ascii_case("zip")).unwrap_or(false);
        if !is_zip {
            copy_in(f, dir, &f.file_name().unwrap_or_default().to_string_lossy())?;
            n += 1;
            continue;
        }
        let out = f.with_extension("unzipped");
        crate::backups::unzip_into(f, &out).map_err(|e| AppError::bad(format!("That .zip couldn't be opened ({e})")))?;
        // A zip often holds one folder with everything in it.
        let top: Vec<PathBuf> = std::fs::read_dir(&out).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        let root = if top.len() == 1 && top[0].is_dir() { top[0].clone() } else { out };
        let walk = walkdir::WalkDir::new(&root).into_iter().filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            e.depth() != 1 || !(REBUILT.contains(&name.as_ref()) || name == "venv" || name == "__MACOSX")
        });
        for e in walk.flatten().filter(|e| e.file_type().is_file()) {
            let rel = e.path().strip_prefix(&root).unwrap_or(e.path());
            copy_in(e.path(), dir, &rel.to_string_lossy())?;
            n += 1;
        }
    }
    if n == 0 { Err(AppError::bad("There were no files in that upload")) } else { Ok(n) }
}

fn copy_in(from: &Path, dir: &Path, rel: &str) -> ApiResult<()> {
    let to = crate::files::safe_join(dir, rel)?;
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    std::fs::copy(from, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, value: Option<&str>, secret: bool) -> NewVar {
        NewVar { name: name.into(), value: value.map(String::from), secret }
    }

    #[test]
    fn finds_the_main_file() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]), None);
        std::fs::write(d.path().join("cool.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]).as_deref(), Some("cool.py"));
        std::fs::write(d.path().join("other.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]), None);
        std::fs::write(d.path().join("main.py"), "").unwrap();
        assert_eq!(find_main(d.path(), &["main.py"], &[".py"]).as_deref(), Some("main.py"));
        assert_eq!(check_main("./src\\bot.py").unwrap(), "src/bot.py");
        for bad in ["../x.py", "/etc/passwd", "-c", "a/../../b"] {
            assert!(check_main(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn node_start_scripts() {
        assert_eq!(plain_node_script("node --env-file=.env src/index.js").unwrap(), ["node", "--env-file=.env", "src/index.js"]);
        assert!(plain_node_script("tsc && node dist/index.js").is_none());
        assert!(plain_node_script("nodemon index.js").is_none());
        assert!(plain_node_script("node").is_none());
    }

    #[test]
    fn version_lists() {
        let v = json!([
            {"version":"v27.0.0-alpha.0.6.0","lts":false}, {"version":"v26.3.0","lts":false}, {"version":"v24.12.0","lts":"Krypton"},
            {"version":"v24.11.0","lts":"Krypton"}, {"version":"v22.21.0","lts":"Jod"}, {"version":"v16.1.0","lts":"Old"}]);
        assert_eq!(parse_node_versions(&v), ["24.12.0", "26.3.0", "22.21.0"]);
        let l = "v0.0.1-go1.27.4.linux-amd64\nv0.0.1-go1.27.5.linux-amd64\nv0.0.1-go1.27.5.linux-arm64\nv0.0.1-go1.28rc1.linux-amd64\nv0.0.1-go1.26.10.linux-amd64\nv0.0.1-go1.26.9.linux-amd64";
        assert_eq!(parse_go_versions(l, "linux-amd64"), ["1.27.5", "1.26.10"]);
    }

    #[test]
    fn variables_keep_secrets_hidden() {
        let old = vec![EnvVar { name: "TOKEN".into(), value: "abc123456".into(), secret: true }];
        assert_eq!(merge_vars(&old, vec![var("TOKEN", None, true)]).unwrap(), old);
        assert_eq!(merge_vars(&old, vec![var("TOKEN", Some("new"), true)]).unwrap()[0].value, "new");
        // Unticking "secret" must not show the old value.
        assert!(merge_vars(&old, vec![var("TOKEN", None, false)]).is_err());
        for bad in ["", "1A", "A B", "A=B", "PATH", "LD_PRELOAD"] {
            assert!(merge_vars(&[], vec![var(bad, Some("x"), false)]).is_err(), "{bad}");
        }
        assert!(merge_vars(&[], vec![var("A", None, false), var("A", None, false)]).is_err());
        let mut cfg = ServerConfig::new("b".into(), Edition::Bot, "python".into(), String::new(), 0, 512);
        cfg.bot_env = vec![old[0].clone(), EnvVar { name: "MODE".into(), value: "test".into(), secret: false }];
        let shown = variables_json(&cfg).to_string();
        assert!(!shown.contains("abc123456") && shown.contains("\"value\":\"test\""), "{shown}");
        assert_eq!(secrets(&cfg), ["abc123456"]);
    }

    #[test]
    fn uploads_stay_inside() {
        use std::io::Write;
        let d = tempfile::tempdir().unwrap();
        let (up, bot) = (d.path().join("up"), d.path().join("bot"));
        std::fs::create_dir_all(&up).unwrap();
        std::fs::create_dir_all(&bot).unwrap();
        std::fs::write(bot.join("data.db"), "keep").unwrap();
        let z = up.join("bot.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&z).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (n, t) in [("mybot/main.py", "print(1)"), ("mybot/cogs/a.py", "x"), ("mybot/.venv/bin/python", "no"), ("mybot/node_modules/x.js", "no")] {
            w.start_file(n, o).unwrap();
            w.write_all(t.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        assert_eq!(place_upload(std::slice::from_ref(&z), &bot).unwrap(), 2);
        assert!(bot.join("cogs/a.py").exists() && !bot.join(".venv").exists() && bot.join("data.db").exists());
        // A link that the bot made must not lead an upload out of its folder.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.path().join("not-there-yet.jar"), bot.join("evil.jar")).unwrap();
            let f = up.join("evil.jar");
            std::fs::write(&f, "x").unwrap();
            assert!(place_upload(&[f], &bot).is_err());
            assert!(!d.path().join("not-there-yet.jar").exists());
        }
    }

    #[test]
    fn cargo_output() {
        let out = r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"serde"},"executable":null}
{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"my-bot"},"executable":"/x/target/release/my-bot"}
{"reason":"build-finished","success":true}"#;
        assert_eq!(cargo_programs(out), [("my-bot".to_string(), "/x/target/release/my-bot".to_string())]);
    }
}
