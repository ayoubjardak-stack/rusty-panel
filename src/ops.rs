//! Bedrock operators.
//!
//! Bedrock Dedicated Server keeps operators in permissions.json by Xbox ID (xuid), not by
//! name, and its `op` command only works on players who are online. Rusty Panel remembers
//! the xuid of each player who joins (from "Player connected: Name, xuid: 123"), so it can
//! show operators by name and make someone op while they're offline.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

const SEEN: &str = ".rusty-players.json";
/// Operators kept by name. Behind a proxy Bedrock gets no Xbox ID and can't save op itself,
/// so Rusty Panel ops these players again each time they spawn.
const NAME_OPS: &str = ".rusty-ops.json";

pub fn name_ops(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join(NAME_OPS)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn set_name_op(dir: &Path, name: &str, on: bool) -> std::io::Result<()> {
    let mut list = name_ops(dir);
    list.retain(|n| !n.eq_ignore_ascii_case(name));
    if on {
        list.push(name.to_string());
    }
    std::fs::write(dir.join(NAME_OPS), serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()))
}

/// The player's name from a Bedrock "Player Spawned: Name xuid: ..." line.
pub fn spawned_name(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("Player Spawned: ")?;
    let name = rest.split_once(" xuid:").map(|(n, _)| n).unwrap_or(rest).trim();
    (!name.is_empty() && name.len() <= 32).then(|| name.to_string())
}

/// Name and xuid from a Bedrock "Player connected" line.
pub fn xuid_from_line(line: &str) -> Option<(String, String)> {
    let (_, rest) = line.split_once("Player connected: ")?;
    let (name, rest) = rest.split_once(", xuid: ")?;
    let xuid: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let name = name.trim();
    (!name.is_empty() && name.len() <= 32 && !xuid.is_empty() && xuid.len() <= 20).then(|| (name.to_string(), xuid))
}

/// Players this server has seen: name -> xuid.
pub fn seen(dir: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(dir.join(SEEN)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Remember a player's xuid. Returns true when something changed.
pub fn remember(dir: &Path, name: &str, xuid: &str) -> bool {
    let mut m = seen(dir);
    if m.get(name).map(String::as_str) == Some(xuid) {
        return false;
    }
    // A name can change on Xbox; keep one name per xuid.
    m.retain(|_, x| x != xuid);
    m.insert(name.to_string(), xuid.to_string());
    std::fs::write(dir.join(SEEN), serde_json::to_string_pretty(&m).unwrap_or_default()).is_ok()
}

/// The xuid of a player by name, ignoring upper and lower case.
pub fn xuid_of(dir: &Path, name: &str) -> Option<String> {
    let m = seen(dir);
    m.get(name).cloned().or_else(|| m.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, x)| x.clone()))
}

fn read_permissions(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("permissions.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write_permissions(dir: &Path, list: &[Value]) -> std::io::Result<()> {
    std::fs::write(dir.join("permissions.json"), serde_json::to_string_pretty(list).unwrap_or_else(|_| "[]".into()))
}

/// Operators as (shown name, id for removing): the player's name when known, else their xuid.
pub fn operators(dir: &Path) -> Vec<(String, String)> {
    let names: BTreeMap<String, String> = seen(dir).into_iter().map(|(n, x)| (x, n)).collect();
    read_permissions(dir)
        .iter()
        .filter(|e| e["permission"].as_str() == Some("operator"))
        .filter_map(|e| e["xuid"].as_str())
        .map(|x| match names.get(x) {
            Some(n) => (n.clone(), n.clone()),
            None => (format!("Xbox ID {x}"), format!("xuid:{x}")),
        })
        .chain(name_ops(dir).into_iter().map(|n| (n.clone(), n)))
        .fold(Vec::new(), |mut acc: Vec<(String, String)>, e| {
            if !acc.iter().any(|(n, _)| n.eq_ignore_ascii_case(&e.0)) {
                acc.push(e);
            }
            acc
        })
}

/// Set a player's permission in permissions.json: "operator", or None to take them out.
pub fn set_permission(dir: &Path, xuid: &str, permission: Option<&str>) -> std::io::Result<()> {
    let mut list = read_permissions(dir);
    list.retain(|e| e["xuid"].as_str() != Some(xuid));
    if let Some(p) = permission {
        list.push(json!({ "permission": p, "xuid": xuid }));
    }
    write_permissions(dir, &list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xuids_and_operators() {
        assert_eq!(xuid_from_line("[2026-12-26 01:00:00:000 INFO] Player connected: Ayoub Mcraft, xuid: 2535412345678901"), Some(("Ayoub Mcraft".into(), "2535412345678901".into())));
        assert_eq!(xuid_from_line("[INFO] Player connected: Steve, xuid: "), None);
        let d = tempfile::tempdir().unwrap();
        assert!(remember(d.path(), "Ayoub Mcraft", "111"));
        assert!(!remember(d.path(), "Ayoub Mcraft", "111"));
        assert_eq!(xuid_of(d.path(), "ayoub mcraft").as_deref(), Some("111"));
        std::fs::write(d.path().join("permissions.json"), r#"[{"permission":"member","xuid":"111"},{"permission":"operator","xuid":"999"}]"#).unwrap();
        set_permission(d.path(), "111", Some("operator")).unwrap();
        let ops = operators(d.path());
        assert_eq!(ops, vec![("Xbox ID 999".to_string(), "xuid:999".to_string()), ("Ayoub Mcraft".to_string(), "Ayoub Mcraft".to_string())]);
        set_permission(d.path(), "999", None).unwrap();
        assert_eq!(operators(d.path()).len(), 1);
        set_name_op(d.path(), "Steve Two", true).unwrap();
        set_name_op(d.path(), "Ayoub Mcraft", true).unwrap();
        assert_eq!(operators(d.path()).len(), 2);
        assert_eq!(spawned_name("[INFO] Player Spawned: Ayoub Mcraft xuid: , pfid: ").as_deref(), Some("Ayoub Mcraft"));
        // a renamed player keeps one entry
        remember(d.path(), "Ayoub New", "111");
        assert_eq!(seen(d.path()).len(), 1);
    }
}
