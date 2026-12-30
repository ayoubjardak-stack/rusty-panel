//! Template: a Velocity proxy with two Paper servers behind it, and plugins on all three.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::set_properties;
use crate::store::{Edition, ServerConfig};
use crate::{api, velocity, AppState};
use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The three servers, in the order they are made.
const ROLES: [&str; 3] = ["proxy", "lobby", "survival"];

#[derive(Serialize)]
pub struct Plugin {
    /// Its name in Modrinth's addresses.
    pub id: &'static str,
    pub name: &'static str,
    pub what: &'static str,
    pub on: &'static [&'static str],
    /// Ticked when the window opens.
    pub picked: bool,
    /// Another plugin that this one can't work without.
    pub needs: Option<&'static str>,
}

pub const PLUGINS: &[Plugin] = &[
    Plugin { id: "luckperms", name: "LuckPerms", what: "ranks and permissions", on: &["proxy", "lobby", "survival"], picked: true, needs: None },
    Plugin { id: "maintenance", name: "Maintenance", what: "close the network to players while you work on it", on: &["proxy"], picked: true, needs: None },
    Plugin { id: "viaversion", name: "ViaVersion", what: "players on newer Minecraft versions can join", on: &["lobby", "survival"], picked: true, needs: None },
    Plugin { id: "viabackwards", name: "ViaBackwards", what: "players on older Minecraft versions can join", on: &["lobby", "survival"], picked: true, needs: Some("viaversion") },
    Plugin { id: "essentialsx", name: "EssentialsX", what: "homes, warps, teleports, kits and money", on: &["lobby", "survival"], picked: true, needs: None },
    Plugin { id: "worldedit", name: "WorldEdit", what: "build and change big areas", on: &["lobby", "survival"], picked: true, needs: None },
    Plugin { id: "worldguard", name: "WorldGuard", what: "protect areas, like your lobby", on: &["lobby", "survival"], picked: true, needs: Some("worldedit") },
    Plugin { id: "coreprotect", name: "CoreProtect", what: "see who broke what, and undo it", on: &["survival"], picked: true, needs: None },
    Plugin { id: "chunky", name: "Chunky", what: "make the map ahead of time, so exploring doesn't lag", on: &["survival"], picked: false, needs: None },
];

/// The plugins for one server, from the ones that were picked. Adds what they need.
pub fn plugins_for(role: &str, picked: &[String]) -> Vec<&'static str> {
    let wanted = |id: &str| picked.iter().any(|p| p == id) || PLUGINS.iter().any(|p| p.needs == Some(id) && picked.iter().any(|x| x == p.id));
    PLUGINS.iter().filter(|p| p.on.contains(&role) && wanted(p.id)).map(|p| p.id).collect()
}

/// What the window shows: the plugins to pick from and the ports the servers would get.
pub async fn options(user: AuthUser) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    Ok(Json(json!({ "plugins": PLUGINS })))
}

#[derive(Deserialize)]
pub struct NewNetwork {
    names: [String; 3],
    #[serde(default)]
    version: String,
    memory_mb: Option<u32>,
    #[serde(default)]
    plugins: Vec<String>,
    #[serde(default)]
    accept_eula: bool,
    /// Start each server as soon as it's installed.
    #[serde(default)]
    start: bool,
}

pub async fn create(State(st): State<AppState>, user: AuthUser, Json(n): Json<NewNetwork>) -> ApiResult<Json<Value>> {
    user.require_admin()?;
    if !n.accept_eula {
        return Err(AppError::bad("You need to accept the Minecraft EULA, because the Paper servers run Mojang's server software"));
    }
    let names: Vec<String> = n.names.iter().map(|x| x.trim().to_string()).collect();
    if names.iter().any(|x| x.is_empty() || x.len() > 60) {
        return Err(AppError::bad("Give each server a name of up to 60 characters"));
    }
    if let Some(p) = n.plugins.iter().find(|p| !PLUGINS.iter().any(|x| x.id == *p)) {
        return Err(AppError::bad(format!("{p} isn't in the template's plugin list")));
    }
    let version = if n.version.trim().is_empty() { "latest" } else { n.version.trim() };
    // Older Paper keeps its proxy settings in another file.
    if version != "latest" && crate::install::cmp_versions(version, "1.19").is_lt() {
        return Err(AppError::bad("Pick Minecraft 1.19 or newer for this template"));
    }
    let memory = n.memory_mb.unwrap_or_else(|| st.store.read(|d| d.settings.default_memory_mb)).clamp(512, 65536);
    let mut made: Vec<ServerConfig> = Vec::new();
    for (role, name) in ROLES.iter().zip(&names) {
        let proxy = *role == "proxy";
        let port = api::free_port(&st, Edition::Java);
        api::check_port(&st, port, None)?;
        let (flavor, version, memory) = if proxy { ("velocity", "latest", 512) } else { ("paper", version, memory) };
        let cfg = ServerConfig::new(name.clone(), Edition::Java, flavor.into(), version.into(), port, memory);
        let dir = st.server_dir(&cfg.id);
        std::fs::create_dir_all(&dir)?;
        if proxy {
            // Made now, so all three servers find the same secret whichever starts first.
            velocity::secret(&dir)?;
        } else {
            api::accept_eula(&dir)?;
            set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("motd", name.clone())])?;
        }
        st.store.write(|d| d.servers.push(cfg.clone()))?;
        made.push(cfg);
    }
    let behind: Vec<String> = made[1..].iter().map(|s| s.id.clone()).collect();
    st.store.write(|d| {
        if let Some(p) = d.servers.iter_mut().find(|s| s.id == made[0].id) {
            p.proxy_servers = behind;
        }
    })?;
    for (role, cfg) in ROLES.iter().zip(&made) {
        let cfg = st.server(&cfg.id)?;
        api::start_install_with(&st, cfg.clone(), cfg.version.clone(), plugins_for(role, &n.plugins), n.start);
    }
    Ok(Json(json!({ "servers": made.iter().map(|s| json!({ "id": s.id, "name": s.name, "port": s.port })).collect::<Vec<_>>() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_go_where_they_belong() {
        let pick = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(plugins_for("proxy", &pick(&["luckperms", "coreprotect"])), ["luckperms"]);
        assert_eq!(plugins_for("lobby", &pick(&["worldguard"])), ["worldedit", "worldguard"]);
        assert_eq!(plugins_for("survival", &pick(&["viabackwards", "coreprotect"])), ["viaversion", "viabackwards", "coreprotect"]);
        assert!(plugins_for("lobby", &[]).is_empty());
        for p in PLUGINS {
            assert!(p.on.iter().all(|r| ROLES.contains(r)));
            assert!(p.needs.map(|n| PLUGINS.iter().any(|x| x.id == n)).unwrap_or(true));
        }
    }
}
