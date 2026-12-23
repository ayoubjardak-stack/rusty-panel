//! Download server software: Vanilla and Paper for Java (other types are in flavors.rs), Mojang's Bedrock Dedicated Server.

use crate::runtime::{set_properties, Runtime};
use crate::store::anyhow_lite::Result;
use futures_util::StreamExt;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use tokio::io::AsyncWriteExt;

pub const MOJANG_MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
fn paper_api() -> String {
    format!("{}/paper", std::env::var("PAPER_API_URL").unwrap_or_else(|_| "https://fill.papermc.io/v3/projects".into()))
}
pub const BEDROCK_LINKS: &str = "https://net-secondary.web.minecraft-services.net/api/v1.0/download/links";

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(concat!("RustyPanel/", env!("CARGO_PKG_VERSION"), " (https://github.com/ayoubjardak-stack/rusty-panel)"))
        .build()
        .expect("http client")
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    let host = url.split('/').nth(2).unwrap_or(url).to_string();
    let r = http.get(url).send().await.map_err(|e| format!("couldn't reach {host} ({})", error_chain(&e)))?;
    let r = r.error_for_status().map_err(|e| format!("{host} answered with an error ({})", e.status().map(|s| s.to_string()).unwrap_or_default()))?;
    Ok(r.json().await?)
}

/// Versions that can be installed for a flavor, newest first.
pub async fn versions(http: &reqwest::Client, flavor: &str) -> Result<Vec<String>> {
    match flavor {
        "vanilla" => {
            let v = get_json(http, MOJANG_MANIFEST).await?;
            Ok(parse_mojang_releases(&v))
        }
        "paper" => {
            let v = get_json(http, &paper_api()).await?;
            Ok(parse_paper_versions(&v))
        }
        "bedrock" => Ok(vec!["latest".into()]),
        other => crate::flavors::versions(http, other).await,
    }
}

pub fn parse_mojang_releases(v: &Value) -> Vec<String> {
    v["versions"]
        .as_array()
        .map(|a| a.iter().filter(|x| x["type"] == "release").filter_map(|x| x["id"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

pub fn parse_paper_versions(v: &Value) -> Vec<String> {
    parse_paper_versions_with(v, false)
}

/// PaperMC's version list. `snapshots` keeps versions like "3.4.0-SNAPSHOT" (Velocity uses those).
pub fn parse_paper_versions_with(v: &Value, snapshots: bool) -> Vec<String> {
    let ok = |id: &str| if snapshots { !id.contains("pre") && !id.contains("rc") } else { id.split('.').all(|p| p.parse::<u32>().is_ok()) };
    let mut out: Vec<String> = v["versions"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x["version"]["id"].as_str().or_else(|| x.as_str()).map(String::from)).filter(|id| ok(id)).collect())
        .unwrap_or_default();
    // Fallback for the older shape {"versions": {"1.21": ["1.21.4", ...]}}.
    if out.is_empty() {
        if let Some(map) = v["versions"].as_object() {
            for list in map.values() {
                if let Some(a) = list.as_array() {
                    out.extend(a.iter().filter_map(|x| x.as_str().map(String::from)).filter(|id| ok(id)));
                }
            }
            out.sort_by(|a, b| cmp_versions(b, a));
        }
    }
    out
}

/// The newest stable build's download link (or the newest build if none is stable).
pub fn pick_paper_build(builds: &Value) -> Option<String> {
    let arr = builds.as_array()?;
    let url = |b: &Value| b["downloads"]["server:default"]["url"].as_str().map(String::from);
    let newest = |stable: bool| {
        arr.iter()
            .filter(|b| !stable || b["channel"].as_str().map(|c| c.eq_ignore_ascii_case("stable")).unwrap_or(false))
            .filter(|b| url(b).is_some())
            .max_by_key(|b| b["id"].as_i64().unwrap_or(0))
    };
    newest(true).or_else(|| newest(false)).and_then(url)
}

pub fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let num = |s: &str| -> Vec<u32> { s.split(['.', '-']).map_while(|x| x.parse().ok()).collect() };
    let (pa, pb) = (num(a), num(b));
    pa.cmp(&pb)
}

async fn latest_mojang(http: &reqwest::Client) -> Result<String> {
    let v = get_json(http, MOJANG_MANIFEST).await?;
    Ok(v["latest"]["release"].as_str().ok_or("Mojang didn't list a latest release")?.to_string())
}

async fn java_jar_url(http: &reqwest::Client, flavor: &str, version: &str) -> Result<(String, String)> {
    match flavor {
        "vanilla" => {
            let version = if version == "latest" || version.is_empty() { latest_mojang(http).await? } else { version.to_string() };
            let manifest = get_json(http, MOJANG_MANIFEST).await?;
            let url = manifest["versions"]
                .as_array()
                .and_then(|a| a.iter().find(|x| x["id"] == version.as_str()))
                .and_then(|x| x["url"].as_str())
                .ok_or_else(|| format!("Minecraft {version} wasn't found"))?
                .to_string();
            let meta = get_json(http, &url).await?;
            let jar = meta["downloads"]["server"]["url"].as_str().ok_or_else(|| format!("Minecraft {version} has no server download"))?;
            Ok((jar.to_string(), version))
        }
        "paper" => {
            let version = if version == "latest" || version.is_empty() {
                versions(http, "paper").await?.into_iter().next().ok_or("Paper listed no versions")?
            } else {
                version.to_string()
            };
            let builds = get_json(http, &format!("{}/versions/{version}/builds", paper_api())).await?;
            let url = pick_paper_build(&builds).ok_or_else(|| format!("Paper {version} has no build to download"))?;
            Ok((url, version))
        }
        other => Err(format!("Rusty Panel can't download '{other}' servers. Upload server.jar in Files instead.").into()),
    }
}

/// A browser-like User-Agent. minecraft.net refuses or drops downloads from unknown programs.
pub const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// The whole cause of an error, like "error sending request: connection reset".
pub fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        let s = c.to_string();
        if !out.contains(&s) {
            out.push_str(": ");
            out.push_str(&s);
        }
        cur = c.source();
    }
    out
}

fn needs_browser_ua(url: &str) -> bool {
    let host = url.split('/').nth(2).unwrap_or("");
    host.ends_with("minecraft.net")
}

pub async fn download_file(http: &reqwest::Client, url: &str, dest: &Path, rt: &Runtime) -> Result<()> {
    match download_reqwest(http, url, dest, rt).await {
        Ok(()) => Ok(()),
        Err(first) => {
            rt.push(format!("[Rusty Panel] Download problem: {first}"));
            rt.push("[Rusty Panel] Trying again with curl...");
            match download_curl(url, dest).await {
                Ok(()) => Ok(()),
                Err(second) => Err(format!("{first}. curl also failed: {second}").into()),
            }
        }
    }
}

async fn download_reqwest(http: &reqwest::Client, url: &str, dest: &Path, rt: &Runtime) -> Result<()> {
    let host = url.split('/').nth(2).unwrap_or(url).to_string();
    let mut req = http.get(url);
    if needs_browser_ua(url) {
        req = req
            .header(reqwest::header::USER_AGENT, BROWSER_UA)
            .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header(reqwest::header::ACCEPT_LANGUAGE, "en-US,en;q=0.9");
    }
    let resp = req.send().await.map_err(|e| format!("couldn't reach {host} ({})", error_chain(&e)))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("{host} answered {status} for {url}").into());
    }
    let total = resp.content_length();
    let tmp = dest.with_extension("part");
    let mut file = tokio::fs::File::create(&tmp).await?;
    let mut stream = resp.bytes_stream();
    let mut got: u64 = 0;
    let mut last_report = 0u64;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| format!("the download from {host} broke off after {} MB ({})", got / 1_048_576, error_chain(&e)))?;
        got += chunk.len() as u64;
        file.write_all(&chunk).await?;
        if got - last_report > 8 * 1024 * 1024 {
            last_report = got;
            match total {
                Some(t) => rt.push(format!("[Rusty Panel] Downloaded {} of {} MB", got / 1_048_576, t / 1_048_576)),
                None => rt.push(format!("[Rusty Panel] Downloaded {} MB", got / 1_048_576)),
            }
        }
    }
    file.flush().await?;
    drop(file);
    if total.map(|t| t != got).unwrap_or(false) || got == 0 {
        return Err(format!("the download from {host} was incomplete ({got} bytes)").into());
    }
    tokio::fs::rename(&tmp, dest).await?;
    Ok(())
}

/// Second try with the curl program, which some download sites accept more readily.
async fn download_curl(url: &str, dest: &Path) -> Result<()> {
    let tmp = dest.with_extension("part");
    let out = tokio::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "30", "-A", BROWSER_UA, "-H", "Accept-Language: en-US,en;q=0.9", "-o"])
        .arg(&tmp)
        .arg(url)
        .output()
        .await
        .map_err(|e| format!("curl isn't available ({e})"))?;
    if !out.status.success() {
        let _ = tokio::fs::remove_file(&tmp).await;
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if msg.is_empty() { format!("curl exit code {}", out.status.code().unwrap_or(-1)) } else { msg }.into());
    }
    tokio::fs::rename(&tmp, dest).await?;
    Ok(())
}

/// Install (or update) a Java server jar. Returns the exact version installed.
pub async fn install_java(http: &reqwest::Client, flavor: &str, version: &str, dir: &Path, port: u16, rt: &Runtime) -> Result<String> {
    let exact = if flavor == "vanilla" || flavor == "paper" {
        let (url, exact) = java_jar_url(http, flavor, version).await?;
        rt.push(format!("[Rusty Panel] Downloading {flavor} {exact}..."));
        download_file(http, &url, &dir.join("server.jar"), rt).await?;
        exact
    } else {
        crate::flavors::install(http, flavor, version, dir, rt).await?
    };
    if flavor == "pumpkin" || flavor == "velocity" {
        return Ok(exact);
    }
    if !dir.join("server.properties").exists() {
        set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("motd", "A Rusty Panel server".into())])?;
    }
    Ok(exact)
}

pub const BEDROCK_PAGE: &str = "https://www.minecraft.net/en-us/download/server/bedrock";

pub fn bedrock_url_from_page(page: &str) -> Option<String> {
    let os = if cfg!(windows) { "bin-win" } else { "bin-linux" };
    let start = page.find(&format!("https://www.minecraft.net/bedrockdedicatedserver/{os}/bedrock-server-"))?;
    let rest = &page[start..];
    let end = rest.find(".zip")? + 4;
    Some(rest[..end].to_string())
}

pub fn bedrock_linux_url(v: &Value) -> Option<String> {
    let links = v["result"]["links"].as_array()?;
    let want = if cfg!(windows) { "serverBedrockWindows" } else { "serverBedrockLinux" };
    links.iter().find(|l| l["downloadType"] == want).and_then(|l| l["downloadUrl"].as_str()).map(String::from)
}

/// Files a Bedrock update must never overwrite.
const BEDROCK_KEEP: &[&str] = &["server.properties", "allowlist.json", "permissions.json", "whitelist.json"];

/// Install (or update) the Bedrock Dedicated Server. Returns the version from the file name.
pub async fn install_bedrock(http: &reqwest::Client, dir: &Path, port: u16, rt: &Runtime) -> Result<String> {
    let url = match get_json(http, BEDROCK_LINKS).await.ok().and_then(|l| bedrock_linux_url(&l)) {
        Some(u) => u,
        None => {
            // Fall back to reading the link from minecraft.net's download page.
            let page = http
                .get(BEDROCK_PAGE)
                .header(reqwest::header::USER_AGENT, BROWSER_UA)
                .header("Accept-Language", "en-US")
                .send()
                .await
                .map_err(|e| format!("couldn't reach minecraft.net ({})", error_chain(&e)))?
                .text()
                .await?;
            bedrock_url_from_page(&page).ok_or("couldn't find the Bedrock server download on minecraft.net")?
        }
    };
    let version = url.rsplit('/').next().unwrap_or("").trim_start_matches("bedrock-server-").trim_end_matches(".zip").to_string();
    rt.push(format!("[Rusty Panel] Downloading Bedrock Dedicated Server {version}..."));
    let zip_path = dir.join("bedrock-download.zip");
    download_file(http, &url, &zip_path, rt).await?;
    rt.push("[Rusty Panel] Unpacking...");
    let d = dir.to_path_buf();
    tokio::task::spawn_blocking(move || extract_bedrock(&zip_path, &d)).await??;
    set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("server-portv6", (port as u32 + 1).min(65535).to_string())])?;
    Ok(version)
}

/// Install server software from a file the user uploaded: a Bedrock server zip, or a Java server jar.
pub fn install_uploaded(edition: crate::store::Edition, file: &Path, dir: &Path, port: u16) -> Result<String> {
    match edition {
        crate::store::Edition::Bedrock => {
            let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            {
                let mut z = zip::ZipArchive::new(std::fs::File::open(file).map_err(|e| e.to_string())?).map_err(|_| "That file isn't a zip")?;
                let has_server = (0..z.len()).any(|i| z.by_index(i).map(|e| e.name() == "bedrock_server" || e.name() == "bedrock_server.exe").unwrap_or(false));
                if !has_server {
                    return Err("That zip has no bedrock_server in it. Download the Ubuntu (Linux) Bedrock server zip from minecraft.net.".into());
                }
            }
            let staged = dir.join("bedrock-download.zip");
            std::fs::copy(file, &staged)?;
            extract_bedrock(&staged, dir)?;
            set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("server-portv6", (port as u32 + 1).min(65535).to_string())])?;
            Ok(name.trim_start_matches("bedrock-server-").trim_end_matches(".zip").to_string())
        }
        crate::store::Edition::Java => {
            let mut head = [0u8; 2];
            std::io::Read::read_exact(&mut std::fs::File::open(file)?, &mut head).map_err(|_| "That file is empty")?;
            if &head != b"PK" {
                return Err("That isn't a .jar file".into());
            }
            std::fs::copy(file, dir.join("server.jar"))?;
            Ok("custom".into())
        }
    }
}

pub fn extract_bedrock(zip_path: &Path, dir: &Path) -> Result<()> {
    let file = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dir.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        let name = rel.to_string_lossy().to_string();
        if BEDROCK_KEEP.contains(&name.as_str()) && out.exists() {
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf)?;
        std::fs::write(&out, buf)?;
        #[cfg(unix)]
        if name == "bedrock_server" {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    std::fs::remove_file(zip_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mojang_releases_only() {
        let v = json!({"latest":{"release":"1.21.4"},"versions":[{"id":"24w01a","type":"snapshot"},{"id":"1.21.4","type":"release"},{"id":"1.21.3","type":"release"}]});
        assert_eq!(parse_mojang_releases(&v), vec!["1.21.4", "1.21.3"]);
    }

    #[test]
    fn paper_versions_both_shapes() {
        let v3 = json!({"versions":[{"version":{"id":"1.21.4"}},{"version":{"id":"1.21.4-rc1"}},{"version":{"id":"1.21.3"}}]});
        assert_eq!(parse_paper_versions(&v3), vec!["1.21.4", "1.21.3"]);
        let old = json!({"versions":{"1.20":["1.20.1","1.20.6"],"1.21":["1.21.4"]}});
        assert_eq!(parse_paper_versions(&old), vec!["1.21.4", "1.20.6", "1.20.1"]);
    }

    #[test]
    fn paper_build_pick() {
        let b = json!([{"id":10,"channel":"STABLE","downloads":{"server:default":{"url":"https://x/10.jar"}}},
                       {"id":12,"channel":"STABLE","downloads":{"server:default":{"url":"https://x/12.jar"}}},
                       {"id":13,"channel":"ALPHA","downloads":{"server:default":{"url":"https://x/13.jar"}}}]);
        assert_eq!(pick_paper_build(&b).as_deref(), Some("https://x/12.jar"));
        let only_alpha = json!([{"id":3,"channel":"ALPHA","downloads":{"server:default":{"url":"https://x/3.jar"}}}]);
        assert_eq!(pick_paper_build(&only_alpha).as_deref(), Some("https://x/3.jar"));
        let v3 = json!({"project":{"id":"paper"},"versions":{"1.21":["1.21.4","1.21.4-rc1","1.21"],"1.20":["1.20.6"]}});
        assert_eq!(parse_paper_versions(&v3), vec!["1.21.4", "1.21", "1.20.6"]);
    }

    #[test]
    fn bedrock_page_link() {
        let page = r#"<a href="https://www.minecraft.net/bedrockdedicatedserver/bin-win/bedrock-server-1.21.50.07.zip">w</a><a href="https://www.minecraft.net/bedrockdedicatedserver/bin-linux/bedrock-server-1.21.50.07.zip">l</a>"#;
        if !cfg!(windows) {
            assert_eq!(bedrock_url_from_page(page).as_deref(), Some("https://www.minecraft.net/bedrockdedicatedserver/bin-linux/bedrock-server-1.21.50.07.zip"));
        }
    }

    #[test]
    fn bedrock_link() {
        let v = json!({"result":{"links":[{"downloadType":"serverBedrockWindows","downloadUrl":"https://x/w.zip"},{"downloadType":"serverBedrockLinux","downloadUrl":"https://x/bedrock-server-1.21.50.07.zip"}]}});
        if !cfg!(windows) {
            assert_eq!(bedrock_linux_url(&v).as_deref(), Some("https://x/bedrock-server-1.21.50.07.zip"));
        }
    }

    #[test]
    fn bedrock_update_keeps_config() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("server.properties"), "server-name=Mine\n").unwrap();
        let zp = dir.path().join("b.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("server.properties", o).unwrap();
        w.write_all(b"server-name=Default\n").unwrap();
        w.start_file("bedrock_server", o).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();
        extract_bedrock(&zp, dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("server.properties")).unwrap(), "server-name=Mine\n");
        assert!(dir.path().join("bedrock_server").exists());
        assert!(!zp.exists());
    }
}
