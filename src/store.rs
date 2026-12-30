//! Panel data (users, servers, settings) kept in one JSON file.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    #[default]
    User,
}

/// What a normal user may do on the servers they can open (admins can do everything).
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("power", "Start, stop and restart"),
    ("commands", "Send console commands"),
    ("players", "Manage players"),
    ("files", "Use the file manager"),
    ("backups", "Make and restore backups"),
    ("schedule", "Change schedules"),
    ("config", "Change the config"),
    ("addons", "Install add-ons"),
    ("update", "Install and update server software"),
];

pub fn all_permissions() -> Vec<String> {
    PERMISSIONS.iter().map(|(p, _)| p.to_string()).collect()
}

/// A key that lets a script use the API as this user. Only a hash of it is kept.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ApiKey {
    pub id: String,
    pub name: String,
    /// The first characters, so the user can tell keys apart.
    pub prefix: String,
    pub hash: String,
    pub created: i64,
    #[serde(default)]
    pub last_used: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct User {
    /// The version of the first-time disclaimer this user accepted (0 = not yet).
    #[serde(default)]
    pub disclaimer: u32,
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    /// Servers a normal user may manage (admins can manage all).
    #[serde(default)]
    pub servers: Vec<String>,
    pub created: i64,
    #[serde(default = "all_permissions")]
    pub permissions: Vec<String>,
    /// Two-factor sign-in secret (base32), when turned on.
    #[serde(default)]
    pub totp_secret: Option<String>,
    /// A secret being set up, until the first code is confirmed.
    #[serde(default)]
    pub totp_pending: Option<String>,
    /// Hashes of one-time recovery codes for two-factor sign-in.
    #[serde(default)]
    pub recovery_codes: Vec<String>,
    #[serde(default)]
    pub api_keys: Vec<ApiKey>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
    /// Not a Minecraft server: a bot or other program (see bots.rs). `flavor` is its language.
    Bot,
}

/// A setting given to a bot as an environment variable, like DISCORD_TOKEN.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EnvVar {
    pub name: String,
    #[serde(default)]
    pub value: String,
    /// Never sent to the browser again, and hidden in the console.
    #[serde(default)]
    pub secret: bool,
}

/// The Discord channel a server is linked to, and what goes through.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct DiscordLink {
    pub channel_id: String,
    /// Shown in the panel, like "My Discord #survival".
    #[serde(default)]
    pub channel_name: String,
    #[serde(default = "yes")]
    pub chat_to_discord: bool,
    #[serde(default = "yes")]
    pub chat_to_game: bool,
    #[serde(default = "yes")]
    pub joins: bool,
    #[serde(default = "yes")]
    pub status: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServerConfig {
    pub id: String,
    pub name: String,
    pub edition: Edition,
    /// vanilla | paper | custom | bedrock
    pub flavor: String,
    pub version: String,
    pub port: u16,
    pub memory_mb: u32,
    #[serde(default)]
    pub java_args: String,
    #[serde(default)]
    pub auto_start: bool,
    pub created: i64,
    /// Command that starts the server. Empty means Rusty Panel picks it for the server type.
    #[serde(default)]
    pub exec_command: String,
    /// Typed into the console to stop the server.
    #[serde(default = "default_stop")]
    pub stop_command: String,
    /// Seconds to wait before starting with the panel.
    #[serde(default)]
    pub autostart_delay: u32,
    /// Seconds to wait after the stop command before the process is killed.
    #[serde(default = "default_timeout")]
    pub shutdown_timeout: u32,
    /// Exit codes that count as a normal stop, comma separated.
    #[serde(default = "default_ignored")]
    pub ignored_exit_codes: String,
    /// Delete files in logs/ older than this many days. 0 keeps them.
    #[serde(default)]
    pub log_days: u32,
    /// Restart the server when it crashes.
    #[serde(default = "yes")]
    pub crash_detection: bool,
    /// Count this server's players in the dashboard total.
    #[serde(default = "yes")]
    pub count_players: bool,
    /// Show this server on the public status page.
    #[serde(default)]
    pub show_on_status: bool,
    #[serde(default)]
    pub schedules: Vec<Schedule>,
    /// "auto" (pick by Minecraft version), "system", or a major version like "21".
    #[serde(default = "default_java")]
    pub java_version: String,
    /// Folders, files or "*.ext" left out of backups.
    #[serde(default)]
    pub backup_exclude: Vec<String>,
    /// Compress backups (smaller, slower). Off stores files as they are.
    #[serde(default = "yes")]
    pub backup_compress: bool,
    /// Make a backup before installing or updating the server software.
    #[serde(default = "yes")]
    pub backup_before_update: bool,
    /// Bedrock: the address players use to reach this PC, for server-public-ip. Empty leaves it out.
    #[serde(default)]
    pub public_ip: String,
    /// A second port for Bedrock players on Java servers that take both (crossplay with Geyser, Pumpkin). 0 means none.
    #[serde(default)]
    pub bedrock_port: u16,
    /// Bedrock: Beta APIs turned on for the world. It can only be turned on.
    #[serde(default)]
    pub beta_apis: bool,
    /// WaterdogPE: the Bedrock servers behind this proxy, by id. Players join the first one.
    #[serde(default)]
    pub proxy_servers: Vec<String>,
    /// WaterdogPE: everyone may use /server to switch servers.
    #[serde(default = "yes")]
    pub proxy_everyone_server: bool,
    /// Players who may use /server on the proxy even when not everyone may.
    #[serde(default)]
    pub proxy_server_players: Vec<String>,
    /// Bots: the file that is started. Empty means Rusty Panel looks for it.
    #[serde(default)]
    pub bot_main: String,
    /// Bots: environment variables, kept here and not in the bot's folder, so backups don't hold them.
    #[serde(default)]
    pub bot_env: Vec<EnvVar>,
    /// Bots: a hash of the library list that was last installed.
    #[serde(default)]
    pub bot_stamp: String,
    #[serde(default)]
    pub discord: Option<DiscordLink>,
}

fn default_java() -> String {
    "auto".into()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Schedule {
    pub id: String,
    pub name: String,
    /// start | stop | restart | command | backup
    pub action: String,
    #[serde(default)]
    pub command: String,
    pub every: u32,
    /// minutes | hours | days
    pub unit: String,
    pub enabled: bool,
    /// Unix time of the next run.
    pub next_run: i64,
    #[serde(default)]
    pub last_run: Option<i64>,
    /// Runs one time only, then turns itself off.
    #[serde(default)]
    pub once: bool,
    /// Tell players in chat 30 seconds before a restart or stop.
    #[serde(default)]
    pub warn: bool,
}

impl Schedule {
    pub fn interval_secs(&self) -> i64 {
        let mult = match self.unit.as_str() {
            "minutes" => 60,
            "days" => 86400,
            _ => 3600,
        };
        self.every.max(1) as i64 * mult
    }
}

fn default_stop() -> String {
    "stop".into()
}
fn default_timeout() -> u32 {
    60
}
fn default_ignored() -> String {
    "0".into()
}
fn yes() -> bool {
    true
}

impl ServerConfig {
    pub fn new(name: String, edition: Edition, flavor: String, version: String, port: u16, memory_mb: u32) -> Self {
        ServerConfig {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            edition,
            flavor,
            version,
            port,
            memory_mb,
            java_args: String::new(),
            auto_start: false,
            created: chrono::Utc::now().timestamp(),
            exec_command: String::new(),
            stop_command: default_stop(),
            autostart_delay: 0,
            shutdown_timeout: default_timeout(),
            ignored_exit_codes: default_ignored(),
            log_days: 0,
            crash_detection: true,
            count_players: true,
            show_on_status: false,
            schedules: vec![],
            java_version: default_java(),
            backup_exclude: Vec::new(),
            backup_compress: true,
            backup_before_update: true,
            public_ip: String::new(),
            bedrock_port: 0,
            beta_apis: false,
            proxy_servers: Vec::new(),
            proxy_everyone_server: true,
            proxy_server_players: Vec::new(),
            bot_main: String::new(),
            bot_env: Vec::new(),
            bot_stamp: String::new(),
            discord: None,
        }
    }

    pub fn ignored_codes(&self) -> Vec<i32> {
        self.ignored_exit_codes.split(',').filter_map(|c| c.trim().parse().ok()).collect()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CatalogEntry {
    pub name: String,
    pub description: String,
    /// GitHub "owner/repo"; the newest release's .mcaddon/.mcpack is installed.
    pub repo: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    #[serde(default = "default_catalog")]
    pub bedrock_catalog: Vec<CatalogEntry>,
    /// Key for api.curseforge.com, from console.curseforge.com. Never sent to the browser.
    #[serde(default)]
    pub curseforge_api_key: String,
    /// Used for CurseForge when no key is set. Empty turns CurseForge off without a key.
    #[serde(default = "default_cf_proxy")]
    pub curseforge_proxy: String,
    #[serde(default = "default_panel_name")]
    pub panel_name: String,
    /// "dark" or "light"
    #[serde(default = "default_theme")]
    pub theme: String,
    /// Accent colour as #rrggbb
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Memory given to new Java servers
    #[serde(default = "default_memory")]
    pub default_memory_mb: u32,
    /// How many backups to keep per server; older ones are deleted. 0 keeps all.
    #[serde(default)]
    pub max_backups: u32,
    #[serde(default)]
    pub webhooks: Vec<Webhook>,
    /// Token of the owner's own Discord bot, for linking servers. Never sent to the browser.
    #[serde(default)]
    pub discord_token: String,
}

/// Sends server events to Discord or any address that takes JSON.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Webhook {
    pub id: String,
    pub name: String,
    pub url: String,
    /// "discord" or "json"
    pub kind: String,
    /// Event kinds, see events::KINDS
    pub events: Vec<String>,
    /// Server ids; empty means every server.
    #[serde(default)]
    pub servers: Vec<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

pub fn default_cf_proxy() -> String {
    "https://cfproxy.fly.dev".into()
}

fn default_panel_name() -> String {
    "Rusty Panel".into()
}
fn default_theme() -> String {
    "dark".into()
}
fn default_accent() -> String {
    "#e8743b".into()
}
fn default_memory() -> u32 {
    2048
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            bedrock_catalog: default_catalog(),
            curseforge_api_key: String::new(),
            curseforge_proxy: default_cf_proxy(),
            panel_name: default_panel_name(),
            theme: default_theme(),
            accent: default_accent(),
            default_memory_mb: default_memory(),
            max_backups: 0,
            webhooks: Vec::new(),
            discord_token: String::new(),
        }
    }
}

/// The catalog starts empty: add your own GitHub repos in Panel settings.
pub fn default_catalog() -> Vec<CatalogEntry> {
    Vec::new()
}

/// Older versions filled the catalog with a private repo. Take that entry out of saved settings.
fn drop_old_default(c: &mut Vec<CatalogEntry>) {
    c.retain(|e| !(e.repo.eq_ignore_ascii_case("ayoubjardak-stack/Car-s") && e.name == "VehiclesExpansion" && e.description == "Cars, planes, trains and more for Bedrock."));
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Data {
    #[serde(default)]
    pub users: Vec<User>,
    #[serde(default)]
    pub servers: Vec<ServerConfig>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub extensions: Vec<ExtensionState>,
}

/// An installed extension: what the owner decided about it. Its files are in data/extensions/<id>.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct ExtensionState {
    pub id: String,
    pub enabled: bool,
    /// Permissions the owner allowed, see extensions::package::PERMISSIONS.
    #[serde(default)]
    pub granted: Vec<String>,
    /// Websites the owner allowed.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Every server, also ones made later. Otherwise only `servers`.
    #[serde(default)]
    pub all_servers: bool,
    #[serde(default)]
    pub servers: Vec<String>,
    /// The extension's own settings, as the owner filled them in.
    #[serde(default)]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Normal users can open its page too, not only admins.
    #[serde(default)]
    pub open_to_users: bool,
    pub installed: i64,
    /// Why Rusty Panel turned it off, if it did.
    #[serde(default)]
    pub error: String,
}

pub struct Store {
    path: PathBuf,
    data: RwLock<Data>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow_lite::Result<Store> {
        let data = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            let mut d: Data = serde_json::from_str(&text)?;
            drop_old_default(&mut d.settings.bedrock_catalog);
            d
        } else {
            Data::default()
        };
        let store = Store { path: path.to_path_buf(), data: RwLock::new(data) };
        store.save()?;
        Ok(store)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Data) -> T) -> T {
        f(&self.data.read().unwrap())
    }

    /// Change the data and save it to disk.
    pub fn write<T>(&self, f: impl FnOnce(&mut Data) -> T) -> anyhow_lite::Result<T> {
        let out = {
            let mut d = self.data.write().unwrap();
            f(&mut d)
        };
        self.save()?;
        Ok(out)
    }

    fn save(&self) -> anyhow_lite::Result<()> {
        let text = {
            let d = self.data.read().unwrap();
            serde_json::to_string_pretty(&*d)?
        };
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        // It holds password hashes, keys and bot tokens, so only the panel's own user may read it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// A tiny boxed-error alias so the crate needs no extra error library.
pub mod anyhow_lite {
    pub type Error = Box<dyn std::error::Error + Send + Sync>;
    pub type Result<T> = std::result::Result<T, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("panel.json");
        let s = Store::open(&p).unwrap();
        s.write(|d| {
            d.users.push(User {
                disclaimer: 0,
                id: "u1".into(),
                username: "ayub".into(),
                password_hash: "x".into(),
                role: Role::Admin,
                servers: vec![],
                created: 0,
                permissions: all_permissions(),
                ..Default::default()
            })
        })
        .unwrap();
        let s2 = Store::open(&p).unwrap();
        assert_eq!(s2.read(|d| d.users[0].username.clone()), "ayub");
        assert_eq!(s2.read(|d| d.settings.bedrock_catalog.len()), 0);
        // the old built-in private repo is taken out of saved settings, other entries stay
        let mut c = vec![
            CatalogEntry { name: "VehiclesExpansion".into(), description: "Cars, planes, trains and more for Bedrock.".into(), repo: "ayoubjardak-stack/Car-s".into() },
            CatalogEntry { name: "Mine".into(), description: "".into(), repo: "me/mine".into() },
        ];
        drop_old_default(&mut c);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].repo, "me/mine");
    }
}
