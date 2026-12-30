//! Download server software: Vanilla and Paper for Java (other types are in flavors.rs), Mojang's Bedrock Dedicated Server.

use crate::runtime::{set_properties, Runtime};
use crate::store::anyhow_lite::Result;
use futures_util::StreamExt;
use serde_json::Value;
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
        .connect_timeout(std::time::Duration::from_secs(20))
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
        // Only the versions Geyser works with.
        "crossplay" => {
            let v = get_json(http, &paper_api()).await?;
            let max = crate::update::crossplay_max(http).await;
            Ok(parse_paper_versions(&v).into_iter().filter(|x| crate::update::within(x, &max)).collect())
        }
        "bedrock" => Ok(vec!["latest".into()]),
        lang if crate::bots::get(lang).is_some() => crate::bots::versions(http, lang).await,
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
        Err(first) if first.to_string() == CANCELLED => Err(first),
        Err(first) => {
            rt.push(format!("[Rusty Panel] Download problem: {first}"));
            rt.push("[Rusty Panel] Trying again with curl...");
            match download_curl(url, dest, rt).await {
                Ok(()) => Ok(()),
                Err(second) => Err(format!("{first}. curl also failed: {second}").into()),
            }
        }
    }
}

/// Where downloads are written first: the container's own temp folder, which is much faster than a
/// folder shared with Windows. The finished file is then moved into place in one go.
fn scratch_path(dest: &Path) -> std::path::PathBuf {
    let name = dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "download".into());
    std::env::temp_dir().join(format!("rusty-panel-{}-{name}.part", uuid::Uuid::new_v4()))
}

/// Move a finished download into place, copying when it is on another drive.
async fn move_into_place(from: &Path, dest: &Path) -> Result<()> {
    if tokio::fs::rename(from, dest).await.is_err() {
        let tmp = dest.with_extension("part");
        tokio::fs::copy(from, &tmp).await?;
        tokio::fs::rename(&tmp, dest).await?;
        let _ = tokio::fs::remove_file(from).await;
    }
    Ok(())
}

pub fn mb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1_048_576.0)
}

const STALL: std::time::Duration = std::time::Duration::from_secs(45);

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
    let tmp = scratch_path(dest);
    // A big buffer means few, large writes, which matters a lot on Docker Desktop's shared folders.
    let mut file = tokio::io::BufWriter::with_capacity(4 * 1024 * 1024, tokio::fs::File::create(&tmp).await?);
    let mut stream = resp.bytes_stream();
    let started = std::time::Instant::now();
    let mut last = started;
    let mut got: u64 = 0;
    let result: Result<()> = async {
        loop {
            if rt.cancel_requested() {
                return Err(CANCELLED.into());
            }
            let next = tokio::time::timeout(STALL, stream.next()).await.map_err(|_| format!("the download from {host} stalled for {} seconds", STALL.as_secs()))?;
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(|e| format!("the download from {host} broke off after {} MB ({})", mb(got), error_chain(&e)))?;
            got += chunk.len() as u64;
            file.write_all(&chunk).await?;
            if last.elapsed().as_secs_f64() >= 2.0 {
                last = std::time::Instant::now();
                let speed = got as f64 / started.elapsed().as_secs_f64().max(0.001) / 1_048_576.0;
                match total {
                    Some(t) => rt.push(format!("[Rusty Panel] Downloaded {} of {} MB ({:.0}%) at {speed:.1} MB/s", mb(got), mb(t), got as f64 * 100.0 / t.max(1) as f64)),
                    None => rt.push(format!("[Rusty Panel] Downloaded {} MB at {speed:.1} MB/s", mb(got))),
                }
            }
        }
        file.flush().await?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if total.map(|t| t != got).unwrap_or(false) || got == 0 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("the download from {host} was incomplete ({got} bytes)").into());
    }
    let secs = started.elapsed().as_secs_f64();
    rt.push(format!("[Rusty Panel] Downloaded {} MB in {secs:.1} s ({:.1} MB/s)", mb(got), got as f64 / secs.max(0.001) / 1_048_576.0));
    move_into_place(&tmp, dest).await?;
    Ok(())
}

pub const CANCELLED: &str = "cancelled";

/// Second try with the curl program, which some download sites accept more readily.
async fn download_curl(url: &str, dest: &Path, rt: &Runtime) -> Result<()> {
    let tmp = scratch_path(dest);
    let mut child = tokio::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "30", "--speed-limit", "1024", "--speed-time", "45", "-A", BROWSER_UA, "-H", "Accept-Language: en-US,en;q=0.9", "-o"])
        .arg(&tmp)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("curl isn't available ({e})"))?;
    let status = loop {
        if rt.cancel_requested() {
            let _ = child.kill().await;
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(CANCELLED.into());
        }
        if let Some(st) = child.try_wait()? {
            break st;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    };
    if !status.success() {
        let _ = tokio::fs::remove_file(&tmp).await;
        let mut msg = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = tokio::io::AsyncReadExt::read_to_string(&mut e, &mut msg).await;
        }
        let msg = msg.trim().to_string();
        return Err(if msg.is_empty() { format!("curl exit code {}", status.code().unwrap_or(-1)) } else { msg }.into());
    }
    move_into_place(&tmp, dest).await?;
    Ok(())
}

/// Install (or update) a Java server jar. Returns the exact version installed.
pub async fn install_java(http: &reqwest::Client, flavor: &str, version: &str, dir: &Path, port: u16, rt: &Runtime) -> Result<String> {
    let exact = if flavor == "vanilla" || flavor == "paper" || flavor == "crossplay" {
        let jar_flavor = if flavor == "crossplay" { "paper" } else { flavor };
        let version = if flavor == "crossplay" && (version == "latest" || version.is_empty()) {
            let max = crate::update::crossplay_max(http).await;
            let pick = versions(http, "crossplay").await?.into_iter().next().ok_or_else(|| format!("Paper has no version that Geyser works with (Minecraft {max} or older)"))?;
            rt.push(format!("[Rusty Panel] Geyser works with Minecraft {max} and older for now, so this server uses Paper {pick}. Java players on newer versions can still join, thanks to ViaVersion."));
            pick
        } else {
            version.to_string()
        };
        let version = version.as_str();
        let (url, exact) = java_jar_url(http, jar_flavor, version).await?;
        rt.push(format!("[Rusty Panel] Downloading {jar_flavor} {exact}..."));
        download_file(http, &url, &dir.join("server.jar"), rt).await?;
        if flavor == "crossplay" {
            crate::flavors::install_crossplay_plugins(http, dir, rt).await?;
        }
        exact
    } else {
        crate::flavors::install(http, flavor, version, dir, rt).await?
    };
    if flavor == "pumpkin" || flavor == "velocity" || flavor == "waterdogpe" {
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
pub async fn install_bedrock(http: &reqwest::Client, dir: &Path, port: u16, rt: &std::sync::Arc<Runtime>) -> Result<String> {
    let links = std::env::var("BEDROCK_LINKS_URL").unwrap_or_else(|_| BEDROCK_LINKS.into());
    let url = match get_json(http, &links).await.ok().and_then(|l| bedrock_linux_url(&l)) {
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
    // Keep the zip inside the container: reading it from a Windows folder shared into Docker is slow.
    let zip_path = std::env::temp_dir().join(format!("rusty-panel-bedrock-{}.zip", uuid::Uuid::new_v4()));
    let downloaded = download_file(http, &url, &zip_path, rt).await;
    if let Err(e) = downloaded {
        let _ = std::fs::remove_file(&zip_path);
        return Err(e);
    }
    rt.push("[Rusty Panel] Unpacking...");
    let (d, z, r) = (dir.to_path_buf(), zip_path.clone(), rt.clone());
    let unpacked = tokio::task::spawn_blocking(move || extract_bedrock(&z, &d, Some(&r))).await;
    let _ = std::fs::remove_file(&zip_path);
    unpacked??;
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
            extract_bedrock(file, dir, None)?;
            set_properties(&dir.join("server.properties"), &[("server-port", port.to_string()), ("server-portv6", (port as u32 + 1).min(65535).to_string())])?;
            Ok(name.trim_start_matches("bedrock-server-").trim_end_matches(".zip").to_string())
        }
        crate::store::Edition::Bot => Err("Bots take their files another way".into()),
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

/// Unpack a Bedrock server zip into the server folder.
///
/// The zip holds thousands of small files. Writing them one after another is very slow on a
/// Windows folder shared into Docker, so folders are made once up front and the files are
/// written by several threads at the same time. Progress goes to the console every 2 seconds.
pub fn extract_bedrock(zip_path: &Path, dir: &Path, rt: Option<&Runtime>) -> Result<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let started = std::time::Instant::now();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(zip_path)?)?;
    // First pass: decide what to write, and make every folder once.
    let mut jobs: Vec<(usize, std::path::PathBuf, bool)> = Vec::new();
    let mut merge_properties: Vec<(usize, std::path::PathBuf)> = Vec::new();
    let mut dirs = std::collections::BTreeSet::new();
    for i in 0..zip.len() {
        let entry = zip.by_index_raw(i)?;
        let Some(rel) = entry.enclosed_name() else { continue };
        let out = dir.join(&rel);
        if entry.is_dir() {
            dirs.insert(out);
            continue;
        }
        let name = rel.to_string_lossy().replace('\\', "/");
        if name == "server.properties" && out.exists() {
            // Take Mojang's new file (it may have new settings) and put the owner's values back on top.
            merge_properties.push((i, out));
            continue;
        }
        if BEDROCK_KEEP.contains(&name.as_str()) && out.exists() {
            continue;
        }
        if let Some(p) = out.parent() {
            dirs.insert(p.to_path_buf());
        }
        jobs.push((i, out, name == "bedrock_server"));
    }
    for (i, out) in merge_properties {
        let mut fresh = String::new();
        std::io::Read::read_to_string(&mut zip.by_index(i)?, &mut fresh)?;
        let mine = crate::runtime::read_properties(&out);
        std::fs::write(&out, fresh)?;
        let pairs: Vec<(&str, String)> = mine.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        set_properties(&out, &pairs)?;
    }
    drop(zip);
    for d in &dirs {
        std::fs::create_dir_all(d)?;
    }
    let total = jobs.len();
    if let Some(rt) = rt {
        rt.push(format!("[Rusty Panel] Unpacking {total} files..."));
    }
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let failure: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(4, 16);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let run = || -> Result<()> {
                    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(zip_path)?))?;
                    loop {
                        if stop.load(Ordering::SeqCst) {
                            return Ok(());
                        }
                        if rt.map(|r| r.cancel_requested()).unwrap_or(false) {
                            return Err(CANCELLED.into());
                        }
                        let n = next.fetch_add(1, Ordering::SeqCst);
                        let Some((index, out, exec)) = jobs.get(n) else { return Ok(()) };
                        let mut entry = zip.by_index(*index)?;
                        let file = std::fs::File::create(out).map_err(|e| format!("couldn't write {}: {e}", out.display()))?;
                        let mut w = std::io::BufWriter::with_capacity(256 * 1024, file);
                        std::io::copy(&mut entry, &mut w).map_err(|e| format!("couldn't write {}: {e}", out.display()))?;
                        std::io::Write::flush(&mut w)?;
                        drop(w);
                        #[cfg(unix)]
                        if *exec {
                            use std::os::unix::fs::PermissionsExt;
                            std::fs::set_permissions(out, std::fs::Permissions::from_mode(0o755))?;
                        }
                        #[cfg(not(unix))]
                        let _ = exec;
                        done.fetch_add(1, Ordering::SeqCst);
                    }
                };
                if let Err(e) = run() {
                    stop.store(true, Ordering::SeqCst);
                    let mut f = failure.lock().unwrap();
                    if f.is_none() {
                        *f = Some(e.to_string());
                    }
                }
            });
        }
        // Report progress while the workers run.
        if let Some(rt) = rt {
            let mut last = std::time::Instant::now();
            while done.load(Ordering::SeqCst) < total && !stop.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                if last.elapsed() >= std::time::Duration::from_secs(2) {
                    last = std::time::Instant::now();
                    let d = done.load(Ordering::SeqCst);
                    rt.push(format!("[Rusty Panel] Unpacked {d} of {total} files ({}%)", if total == 0 { 100 } else { d * 100 / total }));
                }
            }
        }
    });
    if let Some(e) = failure.into_inner().unwrap() {
        return Err(e.into());
    }
    if let Some(rt) = rt {
        rt.push(format!("[Rusty Panel] Unpacked {total} files in {:.1} s", started.elapsed().as_secs_f64()));
    }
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
        w.write_all(b"# comment\nserver-name=Default\ngamemode=survival\nserver-udp-ports=19132\n").unwrap();
        w.start_file("bedrock_server", o).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();
        extract_bedrock(&zp, dir.path(), None).unwrap();
        let props = std::fs::read_to_string(dir.path().join("server.properties")).unwrap();
        assert!(props.contains("server-name=Mine\n") && props.contains("gamemode=survival") && props.contains("server-udp-ports=19132") && !props.contains("Default"), "{props}");
        assert!(dir.path().join("bedrock_server").exists());
    }

    #[test]
    fn bedrock_unpacks_many_files() {
        use std::io::Write;
        let src = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let zp = src.path().join("b.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.add_directory("behavior_packs/", o).unwrap();
        for i in 0..3000 {
            w.start_file(format!("behavior_packs/pack{}/item{i}.json", i % 37), o).unwrap();
            write!(w, "{{\"n\":{i}}}").unwrap();
        }
        w.start_file("bedrock_server", o).unwrap();
        w.write_all(b"#!/bin/sh\n").unwrap();
        w.finish().unwrap();
        extract_bedrock(&zp, dir.path(), None).unwrap();
        for i in [0, 1234, 2999] {
            let got = std::fs::read_to_string(dir.path().join(format!("behavior_packs/pack{}/item{i}.json", i % 37))).unwrap();
            assert_eq!(got, format!("{{\"n\":{i}}}"));
        }
        let count = walkdir::WalkDir::new(dir.path()).into_iter().filter(|e| e.as_ref().unwrap().file_type().is_file()).count();
        assert_eq!(count, 3001);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.path().join("bedrock_server")).unwrap().permissions().mode() & 0o111, 0o111);
        }
    }
}
