//! Zip backups of a server folder.

use crate::auth::AuthUser;
use crate::error::{ApiResult, AppError};
use crate::runtime::Status;
use crate::store::Edition;
use crate::AppState;
use axum::extract::{Path as AxPath, State};
use axum::response::Response;
use axum::Json;
use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Serialize)]
pub struct Backup {
    name: String,
    size: u64,
    created: i64,
}

fn valid_name(name: &str) -> ApiResult<()> {
    if name.ends_with(".zip") && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
        Ok(())
    } else {
        Err(AppError::bad("That isn't a backup name"))
    }
}

/// Is this path (like "logs/latest.log") left out by one of the patterns?
/// A pattern is a folder or file path ("logs", "plugins/dynmap/web"), or "*.ext" for a file type.
pub fn excluded(rel: &str, patterns: &[String]) -> bool {
    patterns.iter().map(|p| p.trim().trim_matches('/').replace('\\', "/")).filter(|p| !p.is_empty()).any(|p| {
        if let Some(ext) = p.strip_prefix("*.") {
            rel.rsplit('/').next().map(|f| f.to_lowercase().ends_with(&format!(".{}", ext.to_lowercase()))).unwrap_or(false)
        } else {
            rel == p || rel.starts_with(&format!("{p}/"))
        }
    })
}

pub fn zip_dir(src: &Path, dest: &Path, exclude: &[String], compress: bool) -> crate::store::anyhow_lite::Result<()> {
    let tmp = dest.with_extension("zip.part");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
    let method = if compress { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
    let opts = zip::write::SimpleFileOptions::default().compression_method(method).large_file(true);
    let mut walk = walkdir::WalkDir::new(src).follow_links(false).into_iter();
    while let Some(entry) = walk.next() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        if rel.as_os_str().is_empty() || entry.file_type().is_symlink() {
            continue;
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        if excluded(&name, exclude) {
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            continue;
        }
        if entry.file_type().is_dir() {
            zip.add_directory(format!("{name}/"), opts)?;
        } else {
            zip.start_file(name, opts)?;
            let mut f = std::fs::File::open(entry.path())?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                zip.write_all(&buf[..n])?;
            }
        }
    }
    zip.finish()?;
    std::fs::rename(tmp, dest)?;
    Ok(())
}

pub fn unzip_into(zip_path: &Path, dest: &Path) -> crate::store::anyhow_lite::Result<()> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        let Some(rel) = e.enclosed_name() else { continue };
        let out = dest.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut f = std::fs::File::create(&out)?;
            std::io::copy(&mut e, &mut f)?;
            #[cfg(unix)]
            if let Some(mode) = e.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))?;
            }
        }
    }
    Ok(())
}

/// Delete the oldest backups so at most `keep` stay (0 keeps all). Returns what was deleted.
pub fn prune(dir: &Path, keep: usize) -> std::io::Result<Vec<String>> {
    if keep == 0 {
        return Ok(vec![]);
    }
    // Names are dates, so sorting by name sorts by age.
    let mut names: Vec<String> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".zip") && valid_name(n).is_ok())
        .collect();
    names.sort();
    let extra = names.len().saturating_sub(keep);
    let gone: Vec<String> = names.into_iter().take(extra).collect();
    for n in &gone {
        std::fs::remove_file(dir.join(n))?;
    }
    Ok(gone)
}

fn check(st: &AppState, user: &AuthUser, id: &str) -> ApiResult<(crate::store::ServerConfig, PathBuf)> {
    user.require_server(id)?;
    let cfg = st.server(id)?;
    let dir = st.backup_dir(id);
    std::fs::create_dir_all(&dir)?;
    Ok((cfg, dir))
}

pub async fn list(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<Vec<Backup>>> {
    let (_, dir) = check(&st, &user, &id)?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(&dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".zip") {
            continue;
        }
        let md = e.metadata()?;
        let created = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        out.push(Backup { name, size: md.len(), created });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created).then(b.name.cmp(&a.name)));
    Ok(Json(out))
}

pub async fn create(State(st): State<AppState>, user: AuthUser, AxPath(id): AxPath<String>) -> ApiResult<Json<serde_json::Value>> {
    let (cfg, _) = check(&st, &user, &id)?;
    let name = make_backup(&st, &cfg).await.map_err(AppError::from)?;
    Ok(Json(serde_json::json!({ "name": name })))
}

/// Make a backup of a server (used by the Backups tab and by schedules). Returns its file name.
pub async fn make_backup(st: &AppState, cfg: &crate::store::ServerConfig) -> Result<String, String> {
    let dir = st.backup_dir(&cfg.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let rt = st.manager.get(cfg);
    let saves = !matches!(cfg.flavor.as_str(), "velocity" | "pumpkin");
    let running = rt.status() == Status::Running && saves && cfg.edition != Edition::Bot;
    // PocketMine and BetterAltay use the same commands as Java servers.
    let words = if crate::flavors::php_api(&cfg.flavor).is_some() { Edition::Java } else { cfg.edition };
    if running {
        // Ask the server to write everything to disk first.
        match words {
            Edition::Java => {
                let _ = rt.send_command("save-off").await;
                let _ = rt.send_command("save-all flush").await;
            }
            Edition::Bedrock => {
                let _ = rt.send_command("save hold").await;
            }
            Edition::Bot => {}
        }
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    let name = format!("{}.zip", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"));
    rt.push(format!("[Rusty Panel] Making backup {name}..."));
    let src = st.server_dir(&cfg.id);
    let dest = dir.join(&name);
    let (exclude, compress) = (cfg.backup_exclude.clone(), cfg.backup_compress);
    let result = tokio::task::spawn_blocking(move || zip_dir(&src, &dest, &exclude, compress)).await.map_err(|e| e.to_string())?;
    if running {
        let _ = match words {
            Edition::Java => rt.send_command("save-on").await,
            Edition::Bedrock => rt.send_command("save resume").await,
            Edition::Bot => Ok(()),
        };
    }
    result.map_err(|e| e.to_string())?;
    rt.push(format!("[Rusty Panel] Backup {name} is done."));
    rt.emit("backup", format!("Backup {name} is done."));
    let keep = st.store.read(|d| d.settings.max_backups) as usize;
    for old in prune(&dir, keep).map_err(|e| e.to_string())? {
        rt.push(format!("[Rusty Panel] Deleted old backup {old} (the panel keeps {keep})."));
    }
    Ok(name)
}

pub async fn download(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Response> {
    let (_, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    let p = dir.join(&name);
    if !p.is_file() {
        return Err(AppError::not_found("That backup doesn't exist"));
    }
    crate::files::stream_file(&p).await
}

pub async fn restore(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    let (cfg, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    let zip_path = dir.join(&name);
    if !zip_path.is_file() {
        return Err(AppError::not_found("That backup doesn't exist"));
    }
    let rt = st.manager.get(&cfg);
    if rt.status() != Status::Stopped {
        return Err(AppError::conflict("Stop the server before restoring a backup"));
    }
    rt.push(format!("[Rusty Panel] Restoring backup {name}..."));
    let server_dir = st.server_dir(&id);
    tokio::task::spawn_blocking(move || -> crate::store::anyhow_lite::Result<()> {
        // Unpack next to the server first, so a broken zip leaves the server untouched.
        let staging = server_dir.with_extension("restoring");
        if staging.exists() {
            std::fs::remove_dir_all(&staging)?;
        }
        std::fs::create_dir_all(&staging)?;
        unzip_into(&zip_path, &staging)?;
        if server_dir.exists() {
            std::fs::remove_dir_all(&server_dir)?;
        }
        std::fs::rename(&staging, &server_dir)?;
        Ok(())
    })
    .await?
    .map_err(|e| AppError::from(e.to_string()))?;
    rt.push(format!("[Rusty Panel] Restored backup {name}."));
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete(State(st): State<AppState>, user: AuthUser, AxPath((id, name)): AxPath<(String, String)>) -> ApiResult<Json<serde_json::Value>> {
    let (_, dir) = check(&st, &user, &id)?;
    valid_name(&name)?;
    std::fs::remove_file(dir.join(&name)).map_err(|_| AppError::not_found("That backup doesn't exist"))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zip_round_trip() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("world/region")).unwrap();
        std::fs::write(src.path().join("world/region/r.0.0.mca"), vec![7u8; 100_000]).unwrap();
        std::fs::write(src.path().join("server.properties"), "a=b\n").unwrap();
        let out = tempfile::tempdir().unwrap();
        let z = out.path().join("b.zip");
        zip_dir(src.path(), &z, &[], true).unwrap();
        let dest = tempfile::tempdir().unwrap();
        unzip_into(&z, dest.path()).unwrap();
        assert_eq!(std::fs::read(dest.path().join("world/region/r.0.0.mca")).unwrap().len(), 100_000);
        assert_eq!(std::fs::read_to_string(dest.path().join("server.properties")).unwrap(), "a=b\n");
        assert!(valid_name("2026-12-23_10-00-00.zip").is_ok());
        assert!(valid_name("../x.zip").is_err());
        for n in ["2026-01-01_00-00-00.zip", "2026-01-02_00-00-00.zip", "2026-01-03_00-00-00.zip"] {
            std::fs::write(out.path().join(n), b"z").unwrap();
        }
        let gone = prune(out.path(), 2).unwrap();
        assert_eq!(gone, vec!["2026-01-01_00-00-00.zip", "2026-01-02_00-00-00.zip"]);
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 2);
    }
}
