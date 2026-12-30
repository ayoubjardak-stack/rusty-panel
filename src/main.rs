//! Rusty Panel: a web panel for Minecraft Java and Bedrock servers, and bots.

#![recursion_limit = "256"]

mod addons;
mod api;
mod auth;
mod background;
mod backups;
mod bots;
mod curseforge;
mod discord;
mod error;
mod events;
mod extensions;
mod files;
mod flavors;
mod install;
mod java;
mod nbt;
mod network;
mod ops;
mod poggit;
mod proxy;
mod runtime;
mod sandbox;
mod store;
mod tls;
mod update;
mod vatonage;
mod velocity;

use axum::extract::DefaultBodyLimit;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::Router;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Inner {
    pub data_dir: PathBuf,
    pub store: store::Store,
    pub sessions: auth::Sessions,
    pub manager: runtime::Manager,
    pub http: reqwest::Client,
    pub curseforge: curseforge::Cache,
    pub metrics: Mutex<std::collections::HashMap<String, std::collections::VecDeque<background::Sample>>>,
    sys: Mutex<sysinfo::System>,
}

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

impl Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Inner {
    pub fn server_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("servers").join(id)
    }
    pub fn backup_dir(&self, id: &str) -> PathBuf {
        self.data_dir.join("backups").join(id)
    }
    pub fn server(&self, id: &str) -> error::ApiResult<store::ServerConfig> {
        self.store.read(|d| d.servers.iter().find(|s| s.id == id).cloned()).ok_or_else(|| error::AppError::not_found("No such server"))
    }
    /// CPU % and memory bytes of one process.
    pub fn process_stats(&self, pid: u32) -> (f32, u64) {
        use sysinfo::{Pid, ProcessesToUpdate};
        let mut sys = self.sys.lock().unwrap();
        let pid = Pid::from_u32(pid);
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
        sys.process(pid).map(|p| (p.cpu_usage(), p.memory())).unwrap_or((0.0, 0))
    }
    /// The same for a bot and everything it started, like a program run through npm.
    pub fn group_stats(&self, pid: u32) -> (f32, u64) {
        let mut all = vec![pid];
        let mut i = 0;
        while i < all.len() && all.len() < 200 {
            let kids = std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", all[i])).unwrap_or_default();
            all.extend(kids.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
            i += 1;
        }
        all.into_iter().map(|p| self.process_stats(p)).fold((0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }
    /// Host CPU %, used and total memory bytes.
    pub fn host_stats(&self) -> (f32, u64, u64) {
        let mut sys = self.sys.lock().unwrap();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        (sys.global_cpu_usage(), sys.used_memory(), sys.total_memory())
    }
}

macro_rules! png {
    ($path:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-cache")], &include_bytes!(concat!("../web/", $path))[..]).into_response() })
    };
}

macro_rules! asset {
    ($path:literal, $mime:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, $mime), (header::CACHE_CONTROL, "no-cache")], include_str!(concat!("../web/", $path))).into_response() })
    };
}

/// Write changes made through the API to the audit log: who, what, and on which server.
async fn audit_layer(axum::extract::State(st): axum::extract::State<AppState>, req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let method = req.method().as_str().to_string();
    let path = req.extensions().get::<axum::extract::OriginalUri>().map(|u| u.path().to_string()).unwrap_or_else(|| req.uri().path().to_string());
    let who = if method == "GET" { None } else { auth::username_for(&st, req.headers()) };
    let res = next.run(req).await;
    if let Some(user) = who {
        if res.status().is_success() {
            if let Some((what, server)) = events::describe(&method, &path) {
                events::audit(&st, &user, &what, &server, "");
            }
        }
    }
    res
}

pub fn router(state: AppState) -> Router {
    let api = Router::new()
        .route("/setup", get(auth::setup_status).post(auth::setup))
        .route("/appearance", get(api::appearance))
        .route("/status", get(api::public_status))
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/me", get(auth::me))
        .route("/me/password", post(auth::change_password))
        .route("/me/disclaimer", post(auth::accept_disclaimer))
        .route("/users", get(auth::list_users).post(auth::create_user))
        .route("/users/{id}", put(auth::update_user).delete(auth::delete_user))
        .route("/system", get(api::system))
        .route("/version", get(update::version))
        .route("/settings", get(api::get_settings).put(api::put_settings))
        .route("/https", get(api::get_https).post(api::put_https))
        .route("/me/2fa/start", post(auth::twofa_start))
        .route("/me/2fa/confirm", post(auth::twofa_confirm))
        .route("/me/2fa/off", post(auth::twofa_off))
        .route("/me/keys", get(auth::list_keys).post(auth::create_key))
        .route("/me/keys/{kid}", axum::routing::delete(auth::delete_key))
        .route("/permissions", get(auth::permissions))
        .route("/import", get(api::import_sources).post(api::import_server))
        .route("/extensions", get(extensions::http::list))
        .route("/extensions/review", post(extensions::http::review).layer(DefaultBodyLimit::max(extensions::http::MAX_UPLOAD)))
        .route("/extensions/install", post(extensions::http::install))
        .route("/extensions/example", get(extensions::http::example))
        .route("/extensions/pages", get(extensions::http::pages))
        .route("/extensions/{id}", put(extensions::http::change).delete(extensions::http::remove))
        .route("/extensions/{id}/restart", post(extensions::http::restart))
        .route("/extensions/{id}/log", get(extensions::http::log))
        .route("/extensions/{id}/icon", get(extensions::http::icon))
        .route("/extensions/{id}/page", get(extensions::http::page))
        .route("/extensions/{id}/call", post(extensions::http::ask).layer(DefaultBodyLimit::max(256 * 1024)))
        .route("/networks", get(network::options).post(network::create))
        .route("/discord", get(discord::status).put(discord::save_token))
        .route("/servers/{id}/discord", put(discord::link).delete(discord::unlink))
        .route("/servers/{id}/discord/test", post(discord::test))
        .route("/servers/{id}/variables", get(bots::variables).put(bots::save_variables))
        .route("/servers/{id}/clone", post(api::clone_server))
        .route("/webhooks", get(api::list_webhooks).post(api::add_webhook))
        .route("/webhooks/{wid}", axum::routing::put(api::update_webhook).delete(api::delete_webhook))
        .route("/webhooks/{wid}/test", post(api::test_webhook))
        .route("/audit", get(api::audit_log))
        .route("/https/reset", post(api::reset_https))
        .route("/versions/{flavor}", get(api::versions))
        .route("/flavors", get(api::flavors))
        .route("/servers", get(api::list_servers).post(api::create_server))
        .route("/servers/{id}", get(api::get_server).put(api::update_server).delete(api::delete_server))
        .route("/servers/{id}/power", post(api::power))
        .route("/servers/{id}/metrics", get(api::metrics))
        .route("/servers/{id}/schedules", get(api::list_schedules).post(api::create_schedule))
        .route("/servers/{id}/schedules/{sid}", put(api::update_schedule).delete(api::delete_schedule))
        .route("/servers/{id}/schedules/{sid}/run", post(api::run_schedule))
        .route("/servers/{id}/command", post(api::command))
        .route("/servers/{id}/reinstall", post(api::reinstall))
        .route("/servers/{id}/beta-apis", get(api::beta_apis).post(api::enable_beta_apis))
        .route("/servers/{id}/waterdog/config", get(api::waterdog_config).put(api::save_waterdog_config))
        .route("/servers/{id}/waterdog", get(api::waterdog_settings).put(api::save_waterdog_settings))
        .route("/servers/{id}/install-upload", post(api::install_upload))
        .route("/servers/{id}/cancel", post(api::cancel_install))
        .route("/servers/{id}/console", get(api::console_ws))
        .route("/servers/{id}/players", get(api::known_players).post(api::player_action))
        .route("/servers/{id}/properties", get(api::get_properties).put(api::put_properties))
        .route("/servers/{id}/files", get(files::list))
        .route("/servers/{id}/files/content", get(files::read).put(files::write))
        .route("/servers/{id}/files/download", get(files::download))
        .route("/servers/{id}/files/upload", post(files::upload))
        .route("/servers/{id}/files/mkdir", post(files::mkdir))
        .route("/servers/{id}/files/rename", post(files::rename))
        .route("/servers/{id}/files/delete", post(files::delete))
        .route("/servers/{id}/backups", get(backups::list).post(backups::create))
        .route("/servers/{id}/backups/{name}", get(backups::download).delete(backups::delete))
        .route("/servers/{id}/backups/{name}/restore", post(backups::restore))
        .route("/servers/{id}/addons/sources", get(addons::sources))
        .route("/servers/{id}/addons/search", get(addons::search))
        .route("/servers/{id}/addons/install", post(addons::install))
        .route("/servers/{id}/addons/upload", post(addons::upload))
        .route("/servers/{id}/addons/installed", get(addons::installed))
        .route("/servers/{id}/addons/remove", post(addons::remove))
        .route("/servers/{id}/addons/icon/{uuid}", get(addons::icon))
        .layer(axum::middleware::from_fn_with_state(state.clone(), audit_layer));

    Router::new()
        .route("/", get(|| async {
            // Frames are for extensions' pages, and those can only show something from the panel itself.
            let rules = [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache"), (header::CONTENT_SECURITY_POLICY, "frame-src 'self'")];
            (rules, include_str!("../web/index.html")).into_response()
        }))
        .route("/app.js", asset!("app.js", "text/javascript; charset=utf-8"))
        .route("/style.css", asset!("style.css", "text/css; charset=utf-8"))
        .route("/logo.svg", asset!("logo.svg", "image/svg+xml"))
        // A new name for the icon, so browsers drop the old cached tab icon.
        .route("/rusty-panel-icon.svg", asset!("logo.svg", "image/svg+xml"))
        .route("/icon-192.png", png!("icon-192.png"))
        .route("/apple-touch-icon.png", png!("apple-touch-icon.png"))
        .route("/favicon.ico", png!("icon-192.png"))
        .nest("/api", api)
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024 * 1024))
        .with_state(state)
}

pub fn build_state(data_dir: PathBuf) -> store::anyhow_lite::Result<AppState> {
    for sub in ["servers", "backups", "tmp"] {
        std::fs::create_dir_all(data_dir.join(sub))?;
    }
    let _ = std::fs::remove_dir_all(data_dir.join("tmp"));
    std::fs::create_dir_all(data_dir.join("tmp"))?;
    let store = store::Store::open(&data_dir.join("panel.json"))?;
    let http = install::client();
    java::init(&data_dir, http.clone());
    Ok(AppState(Arc::new(Inner {
        data_dir,
        store,
        sessions: auth::Sessions::default(),
        manager: runtime::Manager::default(),
        http,
        curseforge: curseforge::Cache::default(),
        metrics: Mutex::new(Default::default()),
        sys: Mutex::new(sysinfo::System::new()),
    })))
}

/// Copy servers and settings from an older data folder once, when the data folder is still new.
///
/// docker-compose.yml keeps servers in a Docker volume, which is much faster on Windows than a
/// shared Windows folder. The old `./data` folder is shown to the panel read-only at RUSTY_IMPORT
/// and copied over on the first start. The old folder is left as it was.
static COPIED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static COPIED_MB: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn import_needed(from: &std::path::Path, to: &std::path::Path) -> bool {
    !to.join("panel.json").exists() && from.join("panel.json").exists()
}

/// What the panel shows while it copies old data on its first start.
fn busy_router() -> Router {
    let page = || async {
        let files = COPIED.load(std::sync::atomic::Ordering::Relaxed);
        let mb = COPIED_MB.load(std::sync::atomic::Ordering::Relaxed);
        let html = format!(
            "<!doctype html><html><head><meta charset=utf-8><meta http-equiv=refresh content=3><title>Rusty Panel is getting ready</title>\
             <style>body{{font-family:system-ui,sans-serif;background:#16181d;color:#e6e6e6;display:flex;align-items:center;justify-content:center;height:100vh;margin:0}}\
             .c{{max-width:460px;padding:28px;background:#20232a;border-radius:12px;text-align:center}}h1{{font-size:20px}}p{{color:#a0a4ad}}</style></head>\
             <body><div class=c><h1>Rusty Panel is moving your servers</h1><p>It's copying your servers into its new, faster storage. This happens once and can take a few minutes.</p>\
             <p><b>{files}</b> files copied ({mb} MB) so far.</p><p>This page opens the panel by itself when it's done.</p></div></body></html>"
        );
        ([(header::CACHE_CONTROL, "no-store")], axum::response::Html(html))
    };
    Router::new()
        .route("/healthz", get(|| async { "ok, copying servers" }))
        .route("/api/{*rest}", axum::routing::any(|| async { (axum::http::StatusCode::SERVICE_UNAVAILABLE, axum::Json(serde_json::json!({ "error": "Rusty Panel is copying your servers. Try again in a minute." }))) }))
        .fallback(page)
}

/// Leave out what the panel makes again by itself: downloaded Java, temp files, and server logs.
fn skip_on_import(rel: &std::path::Path) -> bool {
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    match parts.first().map(String::as_str) {
        Some("tmp") | Some("java") | Some("runtimes") | Some("certs") => true,
        Some("panel.json") if parts.len() == 1 => true,
        // servers/<id>/logs and servers/<id>/crash-reports
        Some("servers") => parts.len() >= 3 && (parts[2] == "logs" || parts[2] == "crash-reports"),
        _ => false,
    }
}

fn import_old_data(from: &std::path::Path, to: &std::path::Path) {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    if !import_needed(from, to) {
        return;
    }
    tracing::info!("Copying your servers from {} into the Docker volume. This happens once and can take a few minutes...", from.display());
    let started = std::time::Instant::now();
    // List everything first, and make the folders.
    let mut jobs: Vec<(std::path::PathBuf, std::path::PathBuf, u64)> = Vec::new();
    let mut walk = walkdir::WalkDir::new(from).into_iter();
    while let Some(Ok(entry)) = walk.next() {
        let Ok(rel) = entry.path().strip_prefix(from) else { continue };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if skip_on_import(rel) {
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            continue;
        }
        let out = to.join(rel);
        if entry.file_type().is_dir() {
            let _ = std::fs::create_dir_all(&out);
        } else if entry.file_type().is_file() {
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            // Already copied by an earlier start that was cut off.
            if std::fs::metadata(&out).map(|m| m.len() == size).unwrap_or(false) {
                continue;
            }
            jobs.push((entry.path().to_path_buf(), out, size));
        }
    }
    tracing::info!("{} files to copy.", jobs.len());
    // Copy with many threads: each file over a shared Windows folder is slow, but they can overlap.
    let next = AtomicUsize::new(0);
    let (files, bytes, failed) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for _ in 0..16 {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some((src, out, size)) = jobs.get(i) else { break };
                if let Some(p) = out.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                match std::fs::copy(src, out) {
                    Ok(_) => {
                        #[cfg(unix)]
                        if let Ok(m) = std::fs::metadata(src) {
                            let _ = std::fs::set_permissions(out, m.permissions());
                        }
                        let f = files.fetch_add(1, Ordering::Relaxed) + 1;
                        let b = bytes.fetch_add(*size, Ordering::Relaxed) + size;
                        COPIED.store(f, Ordering::Relaxed);
                        COPIED_MB.store(b / 1_048_576, Ordering::Relaxed);
                    }
                    Err(e) => {
                        failed.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!("Couldn't copy {}: {e}", src.display());
                    }
                }
            });
        }
        let mut last = std::time::Instant::now();
        while next.load(Ordering::SeqCst) < jobs.len() {
            std::thread::sleep(std::time::Duration::from_millis(200));
            if last.elapsed() >= std::time::Duration::from_secs(5) {
                last = std::time::Instant::now();
                tracing::info!("Copied {} of {} files ({} MB) so far...", files.load(Ordering::Relaxed), jobs.len(), bytes.load(Ordering::Relaxed) / 1_048_576);
            }
        }
    });
    let (files, bytes, failed) = (files.into_inner(), bytes.into_inner(), failed.into_inner());
    if failed > 0 {
        tracing::warn!("{failed} files couldn't be copied. The panel starts anyway; the Docker logs above list them.");
    }
    // panel.json goes last, so a copy that was cut off is started again next time.
    match std::fs::copy(from.join("panel.json"), to.join("panel.json")) {
        Ok(_) => tracing::info!("Copied {files} files ({} MB) in {:.0} s. Your old data folder was left as it was.", bytes / 1_048_576, started.elapsed().as_secs_f64()),
        Err(e) => tracing::warn!("Couldn't copy panel.json: {e}"),
    }
}

static APP: std::sync::OnceLock<Router> = std::sync::OnceLock::new();
static STATE: std::sync::OnceLock<AppState> = std::sync::OnceLock::new();

/// Every request goes to the panel once it's ready, and to the progress page before that.
async fn dispatch(req: axum::extract::Request) -> axum::response::Response {
    use tower::ServiceExt;
    let app = APP.get().cloned().unwrap_or_else(busy_router);
    match app.oneshot(req).await {
        Ok(r) => r,
        Err(e) => match e {},
    }
}

fn main() {
    // Each extension runs in a process of its own: this same program, started another way.
    match std::env::args().nth(1).as_deref() {
        Some(extensions::host::ARG) => extensions::host::run(),
        Some(extensions::host::PROBE_ARG) => extensions::host::probe(),
        _ => panel(),
    }
}

#[tokio::main]
async fn panel() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let data_dir = PathBuf::from(std::env::var("RUSTY_DATA").unwrap_or_else(|_| "./data".into()));
    let port: u16 = std::env::var("RUSTY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8000);
    // Open the port first, so the browser always gets an answer, even while the panel gets ready.
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind the panel port");
    let _ = std::fs::create_dir_all(&data_dir);
    let tls = if tls::wanted() {
        match tls::init(&data_dir) {
            Ok(t) => Some(t),
            Err(e) => {
                tracing::warn!("HTTPS is off because the certificate couldn't be loaded: {e}");
                None
            }
        }
    } else {
        None
    };
    let front = Router::new().fallback(dispatch);
    let shutdown = async {
        shutdown_signal().await;
        if let Some(st) = STATE.get() {
            tracing::info!("Stopping all servers before exit...");
            let servers = st.store.read(|d| d.servers.clone());
            let stops = servers.iter().map(|cfg| st.manager.stop(cfg, Some(Duration::from_secs(45))));
            futures_util::future::join_all(stops).await;
        }
    };
    let scheme = if tls.is_some() { "https" } else { "http" };
    let server = tokio::spawn(async move {
        match tls {
            Some(t) => tls::serve(listener, front, t, shutdown).await,
            None => axum::serve(listener, front).with_graceful_shutdown(shutdown).await.expect("panel server"),
        }
    });

    if let Ok(from) = std::env::var("RUSTY_IMPORT") {
        let (f, d) = (PathBuf::from(from), data_dir.clone());
        if import_needed(&f, &d) {
            tracing::info!("The panel at {scheme}://localhost:{port} shows the copy's progress until it's done.");
            let _ = tokio::task::spawn_blocking(move || import_old_data(&f, &d)).await;
        }
    }
    let state = match build_state(data_dir.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Rusty Panel couldn't open its data folder {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let _ = STATE.set(state.clone());
    // Servers that take Bedrock players too (Pumpkin, Java + Bedrock) get a Bedrock port if they have none.
    let need: Vec<String> = state.store.read(|d| d.servers.iter().filter(|s| s.bedrock_port == 0 && flavors::takes_bedrock(&s.flavor)).map(|s| s.id.clone()).collect());
    for id in need {
        let p = api::free_port(&state, store::Edition::Bedrock);
        let _ = state.store.write(|d| {
            if let Some(s) = d.servers.iter_mut().find(|s| s.id == id) {
                s.bedrock_port = p;
            }
        });
    }

    let (crash_tx, crash_rx) = tokio::sync::mpsc::unbounded_channel();
    state.manager.set_crash_sender(crash_tx);
    background::start(state.clone(), crash_rx);
    events::start(state.clone());
    discord::start(state.clone());
    extensions::start_all(&state);

    // Start servers that are set to start with the panel, each after its own delay.
    for cfg in state.store.read(|d| d.servers.clone()).into_iter().filter(|s| s.auto_start) {
        let st = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(cfg.autostart_delay as u64)).await;
            let dir = st.server_dir(&cfg.id);
            if let Err(e) = st.manager.start(&cfg, &dir).await {
                tracing::warn!("auto-start of {} failed: {e}", cfg.name);
            }
        });
    }
    let _ = APP.set(router(state));
    tracing::info!("Rusty Panel {} is running on {scheme}://localhost:{port}", env!("CARGO_PKG_VERSION"));
    let _ = server.await;
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
}
