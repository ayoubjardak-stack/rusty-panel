//! Panel data (users, servers, settings) kept in one JSON file.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    User,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct User {
    pub id: String,
    pub username: String,
    pub password_hash: String,
    pub role: Role,
    /// Servers a normal user may manage (admins can manage all).
    #[serde(default)]
    pub servers: Vec<String>,
    pub created: i64,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Edition {
    Java,
    Bedrock,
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
            panel_name: default_panel_name(),
            theme: default_theme(),
            accent: default_accent(),
            default_memory_mb: default_memory(),
            max_backups: 0,
        }
    }
}

pub fn default_catalog() -> Vec<CatalogEntry> {
    vec![
        CatalogEntry {
            name: "VehiclesExpansion".into(),
            description: "Cars, planes, trains and more for Bedrock.".into(),
            repo: "ayoubjardak-stack/Car-s".into(),
        },
    ]
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Data {
    #[serde(default)]
    pub users: Vec<User>,
    #[serde(default)]
    pub servers: Vec<ServerConfig>,
    #[serde(default)]
    pub settings: Settings,
}

pub struct Store {
    path: PathBuf,
    data: RwLock<Data>,
}

impl Store {
    pub fn open(path: &Path) -> anyhow_lite::Result<Store> {
        let data = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            serde_json::from_str(&text)?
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
                id: "u1".into(),
                username: "ayub".into(),
                password_hash: "x".into(),
                role: Role::Admin,
                servers: vec![],
                created: 0,
            })
        })
        .unwrap();
        let s2 = Store::open(&p).unwrap();
        assert_eq!(s2.read(|d| d.users[0].username.clone()), "ayub");
        assert_eq!(s2.read(|d| d.settings.bedrock_catalog.len()), 1);
    }
}
