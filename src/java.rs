//! Picks the Java each server needs and downloads it (Eclipse Temurin from Adoptium) the first time.

use crate::runtime::Runtime;
use crate::store::anyhow_lite::Result;
use crate::store::ServerConfig;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

struct Env {
    dir: PathBuf,
    http: reqwest::Client,
}

static ENV: OnceLock<Env> = OnceLock::new();
static SYSTEM_MAJOR: OnceLock<Option<u32>> = OnceLock::new();
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Java versions that can be picked in Config.
pub const CHOICES: &[u32] = &[8, 11, 17, 21, 25];

pub fn init(data_dir: &Path, http: reqwest::Client) {
    let _ = ENV.set(Env { dir: data_dir.join("java"), http });
}

fn adoptium() -> String {
    std::env::var("ADOPTIUM_API_URL").unwrap_or_else(|_| "https://api.adoptium.net".into())
}

/// The Java a Minecraft version needs: 26.1+ needs 25, 1.20.5+ needs 21, 1.18+ needs 17, older needs 8.
pub fn needed_for_minecraft(version: &str) -> Option<u32> {
    let parts: Vec<u32> = version.split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect();
    let major = *parts.first()?;
    if major >= 26 {
        return Some(25);
    }
    if major != 1 {
        return None;
    }
    let minor = parts.get(1).copied().unwrap_or(0);
    let patch = parts.get(2).copied().unwrap_or(0);
    Some(if minor >= 21 || (minor == 20 && patch >= 5) {
        21
    } else if minor >= 17 {
        17
    } else {
        8
    })
}

/// The Java major version this server should use, or None for "the system's Java".
pub fn wanted(cfg: &ServerConfig) -> Option<u32> {
    match cfg.java_version.as_str() {
        "system" => None,
        "auto" | "" => auto(cfg),
        v => v.parse().ok(),
    }
}

/// What "auto" picks for this server.
pub fn auto(cfg: &ServerConfig) -> Option<u32> {
    match cfg.flavor.as_str() {
        // Proxies and non-Java servers use the image's own Java (25), the newest there is:
        // current Velocity builds need Java 25 (class file 69).
        "pumpkin" | "bedrock" | "betteraltay" | "pocketmine" | "waterdogpe" | "velocity" => None,
        _ => needed_for_minecraft(&cfg.version),
    }
}

/// The major version of `java` on the PATH (or JAVA_BIN), read once.
pub fn system_major() -> Option<u32> {
    *SYSTEM_MAJOR.get_or_init(|| {
        let out = std::process::Command::new(crate::runtime::java_bin()).arg("-version").output().ok()?;
        parse_version_output(&String::from_utf8_lossy(&out.stderr))
    })
}

pub fn parse_version_output(text: &str) -> Option<u32> {
    let line = text.lines().find(|l| l.contains(" version \""))?;
    let v = line.split('"').nth(1)?;
    let mut parts = v.split(['.', '_', '-', '+']);
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 { parts.next()?.parse().ok() } else { Some(first) }
}

fn java_exe(home: &Path) -> PathBuf {
    home.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// The path of a Java of this major version that the panel already downloaded.
pub fn installed(major: u32) -> Option<PathBuf> {
    let env = ENV.get()?;
    let exe = java_exe(&env.dir.join(major.to_string()));
    exe.exists().then_some(exe)
}

/// The Java program to run this server with. Downloads it first if needed, showing progress in the console.
pub async fn resolve(cfg: &ServerConfig, rt: &Runtime) -> String {
    match wanted(cfg) {
        None => crate::runtime::java_bin(),
        Some(major) => match ensure(major, rt).await {
            Ok(p) => p,
            Err(e) if e.to_string() == crate::install::CANCELLED => crate::runtime::java_bin(),
            Err(e) => {
                rt.push(format!("[Rusty Panel] Couldn't get Java {major}: {e}. Trying the Java that came with the panel instead."));
                crate::runtime::java_bin()
            }
        },
    }
}

/// Make sure Java `major` is available and return its program path.
pub async fn ensure(major: u32, rt: &Runtime) -> Result<String> {
    if system_major() == Some(major) {
        return Ok(crate::runtime::java_bin());
    }
    if let Some(p) = installed(major) {
        return Ok(p.to_string_lossy().to_string());
    }
    let _guard = LOCK.lock().await;
    if let Some(p) = installed(major) {
        return Ok(p.to_string_lossy().to_string());
    }
    let env = ENV.get().ok_or("Java downloads aren't set up")?;
    std::fs::create_dir_all(&env.dir)?;
    let os = if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "mac" } else { "linux" };
    let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x64" };
    let url = format!("{}/v3/binary/latest/{major}/ga/{os}/{arch}/jre/hotspot/normal/eclipse", adoptium());
    rt.push(format!("[Rusty Panel] This server needs Java {major}. Downloading it once from Adoptium (Eclipse Temurin)..."));
    let archive = env.dir.join(format!("java-{major}.download"));
    crate::install::download_file(&env.http, &url, &archive, rt).await?;
    rt.push(format!("[Rusty Panel] Unpacking Java {major}..."));
    let dir = env.dir.clone();
    let a = archive.clone();
    tokio::task::spawn_blocking(move || unpack(&a, &dir, major)).await??;
    let _ = std::fs::remove_file(&archive);
    let exe = installed(major).ok_or("the Java download had no java program in it")?;
    rt.push(format!("[Rusty Panel] Java {major} is ready."));
    Ok(exe.to_string_lossy().to_string())
}

/// Unpack a .tar.gz or .zip into `target`, leaving out its first `skip` folder levels.
pub fn unpack_tree(archive: &Path, target: &Path, skip: usize) -> Result<()> {
    if target.exists() {
        std::fs::remove_dir_all(target)?;
    }
    std::fs::create_dir_all(target)?;
    let mut head = [0u8; 2];
    std::io::Read::read_exact(&mut std::fs::File::open(archive)?, &mut head)?;
    let strip = |p: &Path| -> Option<PathBuf> {
        let rest: PathBuf = p.components().skip(skip).collect();
        if rest.as_os_str().is_empty() || rest.components().any(|x| !matches!(x, std::path::Component::Normal(_))) {
            None
        } else {
            Some(rest)
        }
    };
    if &head == b"PK" {
        let mut z = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            let Some(name) = e.enclosed_name() else { continue };
            let Some(rel) = strip(&name) else { continue };
            let out = target.join(rel);
            if e.is_dir() {
                std::fs::create_dir_all(&out)?;
            } else {
                if let Some(p) = out.parent() {
                    std::fs::create_dir_all(p)?;
                }
                std::io::copy(&mut e, &mut std::fs::File::create(&out)?)?;
            }
        }
    } else {
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::fs::File::open(archive)?));
        ar.set_preserve_permissions(true);
        for e in ar.entries()? {
            let mut e = e?;
            let path = e.path()?.to_path_buf();
            let Some(rel) = strip(&path) else { continue };
            let out = target.join(rel);
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p)?;
            }
            e.unpack(&out)?;
        }
    }
    Ok(())
}

/// Unpack a Temurin .tar.gz or .zip into java/<major>, dropping its top folder.
pub fn unpack(archive: &Path, java_dir: &Path, major: u32) -> Result<()> {
    let staging = java_dir.join(format!("{major}.part"));
    unpack_tree(archive, &staging, 1)?;
    if !java_exe(&staging).exists() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("the Java download had no bin/java in it".into());
    }
    let target = java_dir.join(major.to_string());
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
    }
    std::fs::rename(&staging, &target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_per_minecraft_version() {
        assert_eq!(needed_for_minecraft("26.4.1"), Some(25));
        assert_eq!(needed_for_minecraft("26.1"), Some(25));
        assert_eq!(needed_for_minecraft("1.21.4"), Some(21));
        assert_eq!(needed_for_minecraft("1.20.6"), Some(21));
        assert_eq!(needed_for_minecraft("1.20.4"), Some(17));
        assert_eq!(needed_for_minecraft("1.18.2"), Some(17));
        assert_eq!(needed_for_minecraft("1.16.5"), Some(8));
        assert_eq!(needed_for_minecraft("1.12.2"), Some(8));
        assert_eq!(needed_for_minecraft("latest"), None);
        let mut cfg = ServerConfig::new("s".into(), crate::store::Edition::Java, "paper".into(), "26.4.1".into(), 25565, 2048);
        assert_eq!(wanted(&cfg), Some(25));
        cfg.java_version = "17".into();
        assert_eq!(wanted(&cfg), Some(17));
        cfg.java_version = "system".into();
        assert_eq!(wanted(&cfg), None);
        cfg.java_version = "auto".into();
        cfg.flavor = "pumpkin".into();
        assert_eq!(wanted(&cfg), None);
    }

    #[test]
    fn version_output() {
        assert_eq!(parse_version_output("openjdk version \"25.0.5.1\" 2026-11-17 LTS"), Some(25));
        assert_eq!(parse_version_output("java version \"1.8.0_402\"\nJava(TM) SE"), Some(8));
        assert_eq!(parse_version_output("Picked up JAVA_TOOL_OPTIONS: x\nopenjdk version \"21.0.5\" 2024-10-15"), Some(21));
    }

    #[test]
    fn unpack_tar_gz() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()));
        let data = b"#!/bin/sh\necho java\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, "jdk-25.0.5+2-jre/bin/java", &data[..]).unwrap();
        let mut h2 = tar::Header::new_gnu();
        h2.set_size(1);
        h2.set_mode(0o644);
        h2.set_cksum();
        b.append_data(&mut h2, "jdk-25.0.5+2-jre/lib/x", &b"x"[..]).unwrap();
        let a = dir.path().join("j.tgz");
        std::fs::write(&a, b.into_inner().unwrap().finish().unwrap()).unwrap();
        unpack(&a, dir.path(), 25).unwrap();
        let exe = dir.path().join("25/bin/java");
        assert!(exe.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o111, 0o111);
        }
    }
}
