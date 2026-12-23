//! Rusty Panel: a web panel for Minecraft Java and Bedrock servers.

mod addons;
mod api;
mod auth;
mod background;
mod backups;
mod curseforge;
mod error;
mod files;
mod flavors;
mod install;
mod java;
mod runtime;
mod store;
mod tls;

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
    /// Host CPU %, used and total memory bytes.
    pub fn host_stats(&self) -> (f32, u64, u64) {
        let mut sys = self.sys.lock().unwrap();
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        (sys.global_cpu_usage(), sys.used_memory(), sys.total_memory())
    }
}

macro_rules! asset {
    ($path:literal, $mime:literal) => {
        get(|| async { ([(header::CONTENT_TYPE, $mime), (header::CACHE_CONTROL, "no-cache")], include_str!(concat!("../web/", $path))).into_response() })
    };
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
        .route("/users", get(auth::list_users).post(auth::create_user))
        .route("/users/{id}", put(auth::update_user).delete(auth::delete_user))
        .route("/system", get(api::system))
        .route("/settings", get(api::get_settings).put(api::put_settings))
        .route("/https", get(api::get_https).post(api::put_https))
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
        .route("/servers/{id}/addons/remove", post(addons::remove));

    Router::new()
        .route("/", asset!("index.html", "text/html; charset=utf-8"))
        .route("/app.js", asset!("app.js", "text/javascript; charset=utf-8"))
        .route("/style.css", asset!("style.css", "text/css; charset=utf-8"))
        .route("/logo.svg", asset!("logo.svg", "image/svg+xml"))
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
fn import_old_data(from: &std::path::Path, to: &std::path::Path) {
    if to.join("panel.json").exists() || !from.join("panel.json").exists() {
        return;
    }
    tracing::info!("Copying your servers from {} into the Docker volume. This happens once and can take a few minutes...", from.display());
    let started = std::time::Instant::now();
    let (mut files, mut bytes, mut last) = (0u64, 0u64, std::time::Instant::now());
    for entry in walkdir::WalkDir::new(from).into_iter().filter_map(|e| e.ok()) {
        let Ok(rel) = entry.path().strip_prefix(from) else { continue };
        if rel.as_os_str().is_empty() || rel.starts_with("tmp") || rel == std::path::Path::new("panel.json") {
            continue;
        }
        let out = to.join(rel);
        let ok = if entry.file_type().is_dir() {
            std::fs::create_dir_all(&out).is_ok()
        } else if entry.file_type().is_file() {
            if let Some(p) = out.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            match std::fs::copy(entry.path(), &out) {
                Ok(n) => {
                    files += 1;
                    bytes += n;
                    #[cfg(unix)]
                    if let Ok(m) = entry.metadata() {
                        let _ = std::fs::set_permissions(&out, m.permissions());
                    }
                    true
                }
                Err(_) => false,
            }
        } else {
            true
        };
        if !ok {
            tracing::warn!("Couldn't copy {}", entry.path().display());
        }
        if last.elapsed() >= std::time::Duration::from_secs(5) {
            last = std::time::Instant::now();
            tracing::info!("Copied {files} files ({} MB) so far...", bytes / 1_048_576);
        }
    }
    // panel.json goes last, so a copy that was cut off is started again next time.
    let _ = std::fs::remove_file(to.join("panel.json"));
    match std::fs::copy(from.join("panel.json"), to.join("panel.json")) {
        Ok(_) => tracing::info!("Copied {files} files ({} MB) in {:.0} s. Your old data folder was left as it was.", bytes / 1_048_576, started.elapsed().as_secs_f64()),
        Err(e) => tracing::warn!("Couldn't copy panel.json: {e}"),
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let data_dir = PathBuf::from(std::env::var("RUSTY_DATA").unwrap_or_else(|_| "./data".into()));
    let port: u16 = std::env::var("RUSTY_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8000);
    if let Ok(from) = std::env::var("RUSTY_IMPORT") {
        import_old_data(std::path::Path::new(&from), &data_dir);
    }
    let state = match build_state(data_dir.clone()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Rusty Panel couldn't open its data folder {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };

    let (crash_tx, crash_rx) = tokio::sync::mpsc::unbounded_channel();
    state.manager.set_crash_sender(crash_tx);
    background::start(state.clone(), crash_rx);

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

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind the panel port");
    let shutdown_state = state.clone();
    let shutdown = async move {
        shutdown_signal().await;
        tracing::info!("Stopping all servers before exit...");
        let servers = shutdown_state.store.read(|d| d.servers.clone());
        let stops = servers.iter().map(|cfg| shutdown_state.manager.stop(cfg, Some(Duration::from_secs(45))));
        futures_util::future::join_all(stops).await;
    };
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
    let app = router(state);
    match tls {
        Some(t) => {
            tracing::info!("Rusty Panel {} is running on https://localhost:{port}", env!("CARGO_PKG_VERSION"));
            tls::serve(listener, app, t, shutdown).await;
        }
        None => {
            tracing::info!("Rusty Panel {} is running on http://localhost:{port}", env!("CARGO_PKG_VERSION"));
            axum::serve(listener, app).with_graceful_shutdown(shutdown).await.expect("panel server");
        }
    }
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
