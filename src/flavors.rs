//! Java server types: where their versions and downloads come from, and how they run.

use crate::install::{download_file, error_chain, parse_paper_versions_with, pick_paper_build};
use crate::runtime::Runtime;
use crate::store::anyhow_lite::Result;
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};

/// What a server type can load from the add-on store.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Addons {
    /// Bukkit/Paper plugins in plugins/
    Plugins,
    /// Mods in mods/
    Mods,
    /// Velocity proxy plugins in plugins/
    Proxy,
    /// Data packs only
    Vanilla,
    /// Nothing from the store
    None,
}

#[derive(Serialize, Clone, Copy)]
pub struct Flavor {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub addons: Addons,
    pub note: &'static str,
}

pub const JAVA: &[Flavor] = &[
    Flavor { id: "paper", label: "Paper", group: "Plugins", addons: Addons::Plugins, note: "Fast and the most used. Runs Bukkit, Spigot and Paper plugins." },
    Flavor { id: "crossplay", label: "Java + Bedrock (Paper with Geyser)", group: "Java + Bedrock", addons: Addons::Plugins, note: "A Paper server that Bedrock players can join too. Rusty Panel adds Geyser, Floodgate, ViaVersion and ViaBackwards, and opens a Java port and a Bedrock port. It uses the newest Minecraft version Geyser works with, which can be a little behind the newest Paper; Java players on newer versions still join through ViaVersion." },
    Flavor { id: "purpur", label: "Purpur", group: "Plugins", addons: Addons::Plugins, note: "Paper with many extra settings. Runs Paper plugins." },
    Flavor { id: "leaf", label: "Leaf", group: "Plugins", addons: Addons::Plugins, note: "A Paper fork tuned for speed. Runs Paper plugins." },
    Flavor { id: "folia", label: "Folia", group: "Plugins", addons: Addons::Plugins, note: "Paper with multi-core regions, for big servers. Only plugins made for Folia work." },
    Flavor { id: "vanilla", label: "Vanilla", group: "Plain", addons: Addons::Vanilla, note: "Mojang's own server. No plugins or mods, data packs work." },
    Flavor { id: "fabric", label: "Fabric", group: "Mods", addons: Addons::Mods, note: "Light mod loader. Runs Fabric mods." },
    Flavor { id: "quilt", label: "Quilt", group: "Mods", addons: Addons::Mods, note: "A Fabric fork. Runs Quilt and most Fabric mods." },
    Flavor { id: "forge", label: "Forge", group: "Mods", addons: Addons::Mods, note: "The classic mod loader for big mod packs." },
    Flavor { id: "neoforge", label: "NeoForge", group: "Mods", addons: Addons::Mods, note: "The newer Forge. Runs NeoForge mods." },
    Flavor { id: "velocity", label: "Velocity", group: "Proxy", addons: Addons::Proxy, note: "A proxy that joins several servers into one network. Players join the proxy, not the game servers." },
    Flavor { id: "pumpkin", label: "Pumpkin (Rust, experimental)", group: "Java + Bedrock", addons: Addons::None, note: "A server written in Rust that Java and Bedrock players can both join, on two ports. Still early: many game features are missing, and worlds can break between builds." },
    Flavor { id: "custom", label: "Custom jar", group: "Other", addons: Addons::Plugins, note: "Upload any server jar yourself in Update Center." },
];

/// Server types for Bedrock players. WaterdogPE runs on Java but serves Bedrock players.
pub const BEDROCK: &[Flavor] = &[
    Flavor { id: "bedrock", label: "Bedrock Dedicated Server", group: "Game servers", addons: Addons::None, note: "Mojang's own Bedrock server. Add-ons, texture packs and worlds from the store." },
    Flavor { id: "betteraltay", label: "BetterAltay", group: "Game servers", addons: Addons::None, note: "A Bedrock server written in PHP (a PocketMine-MP fork) that runs PocketMine plugins. It follows Minecraft updates a little after Mojang. Put .phar plugins in the plugins folder in Files." },
    Flavor { id: "pocketmine", label: "PocketMine-MP", group: "Game servers", addons: Addons::None, note: "A Bedrock server written in PHP, made for plugins: minigames, factions and more. It has no mobs or full survival like Mojang's server. The original project stopped in July 2026, so this is the Axolotl-PM team's version, which follows new Minecraft versions and runs the same plugins (API 5)." },
    Flavor { id: "waterdogpe", label: "WaterdogPE (proxy)", group: "Proxy", addons: Addons::None, note: "Joins several Bedrock servers behind one address. Players join the proxy and switch servers with /server. Pick the servers behind it in its Config." },
];

pub fn get(id: &str) -> Option<&'static Flavor> {
    JAVA.iter().find(|f| f.id == id)
}

pub fn get_bedrock(id: &str) -> Option<&'static Flavor> {
    BEDROCK.iter().find(|f| f.id == id)
}

/// Servers that Bedrock players join on a UDP port and the one after it.
pub fn bedrock_ports(edition: crate::store::Edition, flavor: &str) -> bool {
    edition == crate::store::Edition::Bedrock || flavor == "waterdogpe"
}

/// The PocketMine API that a PHP Bedrock server's plugins are made for. None for every other type.
pub fn php_api(flavor: &str) -> Option<u32> {
    match flavor {
        "betteraltay" => Some(3),
        "pocketmine" => Some(5),
        _ => None,
    }
}

pub fn addons(flavor: &str) -> Addons {
    if matches!(flavor, "bedrock" | "betteraltay" | "pocketmine" | "waterdogpe") {
        return Addons::None;
    }
    get(flavor).map(|f| f.addons).unwrap_or(Addons::Plugins)
}

/// Modrinth loader names for a flavor's plugins or mods.
pub fn modrinth_loaders(flavor: &str) -> &'static [&'static str] {
    match flavor {
        "paper" | "purpur" | "leaf" | "custom" | "crossplay" => &["paper", "spigot", "bukkit", "purpur"],
        "folia" => &["folia"],
        "velocity" => &["velocity"],
        "fabric" => &["fabric"],
        "quilt" => &["quilt", "fabric"],
        "forge" => &["forge"],
        "neoforge" => &["neoforge"],
        _ => &[],
    }
}

/// CurseForge's modLoaderType for mod loaders (Forge 1, Fabric 4, Quilt 5, NeoForge 6).
pub fn curseforge_loader(flavor: &str) -> Option<u8> {
    match flavor {
        "forge" => Some(1),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

fn fill(project: &str) -> String {
    format!("{}/{project}", std::env::var("PAPER_API_URL").unwrap_or_else(|_| "https://fill.papermc.io/v3/projects".into()))
}
const PURPUR: &str = "https://api.purpurmc.org/v2/purpur";
const FABRIC_META: &str = "https://meta.fabricmc.net/v2";
const QUILT_META: &str = "https://meta.quiltmc.org/v3";
const QUILT_MAVEN: &str = "https://maven.quiltmc.org/repository/release/org/quiltmc/quilt-installer";
const FORGE_PROMOS: &str = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const NEOFORGE_VERSIONS: &str = "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged/neoforge";

fn github_api() -> String {
    std::env::var("GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into())
}

async fn get_json(http: &reqwest::Client, url: &str) -> Result<Value> {
    let host = url.split('/').nth(2).unwrap_or(url).to_string();
    let mut req = http.get(url);
    if url.contains("api.github.com") || url.starts_with(&github_api()) {
        req = req.header("Accept", "application/vnd.github+json");
    }
    let r = req.send().await.map_err(|e| format!("couldn't reach {host} ({})", error_chain(&e)))?;
    let status = r.status();
    if !status.is_success() {
        return Err(format!("{host} answered {status}").into());
    }
    Ok(r.json().await?)
}

async fn get_text(http: &reqwest::Client, url: &str) -> Result<String> {
    let host = url.split('/').nth(2).unwrap_or(url).to_string();
    let r = http.get(url).send().await.map_err(|e| format!("couldn't reach {host} ({})", error_chain(&e)))?;
    if !r.status().is_success() {
        return Err(format!("{host} answered {}", r.status()).into());
    }
    Ok(r.text().await?)
}

fn sort_desc(mut v: Vec<String>) -> Vec<String> {
    v.sort_by(|a, b| crate::install::cmp_versions(b, a));
    v.dedup();
    v
}

/// Versions for the extra Java server types, newest first.
pub async fn versions(http: &reqwest::Client, flavor: &str) -> Result<Vec<String>> {
    Ok(match flavor {
        "folia" => parse_paper_versions_with(&get_json(http, &fill("folia")).await?, false),
        "velocity" => parse_paper_versions_with(&get_json(http, &fill("velocity")).await?, true),
        "purpur" => {
            let v = get_json(http, PURPUR).await?;
            sort_desc(v["versions"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default())
        }
        "leaf" => parse_leaf_releases(&get_json(http, &format!("{}/repos/Winds-Studio/Leaf/releases?per_page=50", github_api())).await?)
            .into_iter()
            .map(|(v, _)| v)
            .collect(),
        "fabric" => stable_list(&get_json(http, &format!("{FABRIC_META}/versions/game")).await?),
        "quilt" => stable_list(&get_json(http, &format!("{QUILT_META}/versions/game")).await?),
        "forge" => parse_forge_promos(&get_json(http, FORGE_PROMOS).await?).into_iter().map(|(mc, _)| mc).collect(),
        "neoforge" => {
            let v = get_json(http, NEOFORGE_VERSIONS).await?;
            let mut mcs: Vec<String> = neoforge_versions(&v).into_iter().map(|(mc, _)| mc).collect();
            mcs.dedup();
            mcs
        }
        "pumpkin" => vec!["latest".into(), "nightly".into()],
        "waterdogpe" | "betteraltay" | "pocketmine" => vec!["latest".into()],
        _ => vec![],
    })
}

/// Game versions marked stable in Fabric's or Quilt's list.
pub fn stable_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| a.iter().filter(|x| x["stable"].as_bool().unwrap_or(false)).filter_map(|x| x["version"].as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// Leaf release tags look like "ver-1.21.4". Returns (version, jar url), newest first.
pub fn parse_leaf_releases(v: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = v
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|r| !r["draft"].as_bool().unwrap_or(false))
                .filter_map(|r| {
                    let ver = r["tag_name"].as_str()?.strip_prefix("ver-")?.to_string();
                    let jar = r["assets"].as_array()?.iter().find(|x| x["name"].as_str().map(|n| n.ends_with(".jar")).unwrap_or(false))?;
                    Some((ver, jar["browser_download_url"].as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| crate::install::cmp_versions(&b.0, &a.0));
    out
}

/// Forge promotions: (Minecraft version, Forge version), the recommended build if there is one.
pub fn parse_forge_promos(v: &Value) -> Vec<(String, String)> {
    let Some(map) = v["promos"].as_object() else { return vec![] };
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, val) in map {
        let Some(forge) = val.as_str() else { continue };
        let (mc, kind) = match k.rsplit_once('-') {
            Some(x) => x,
            None => continue,
        };
        match out.iter_mut().find(|(m, _)| m == mc) {
            Some(e) if kind == "recommended" => e.1 = forge.to_string(),
            Some(_) => {}
            None => out.push((mc.to_string(), forge.to_string())),
        }
    }
    out.sort_by(|a, b| crate::install::cmp_versions(&b.0, &a.0));
    out
}

/// NeoForge versions mapped to Minecraft versions: 21.4.120 is for 1.21.4, 21.0.5 for 1.21.
/// Returns (Minecraft version, newest NeoForge version), newest first. Betas are skipped.
pub fn neoforge_versions(v: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let list: Vec<String> = v["versions"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    for nf in list.iter().filter(|x| !x.contains("beta") && !x.contains("alpha")) {
        let parts: Vec<&str> = nf.split('.').collect();
        if parts.len() < 3 {
            continue;
        }
        let (Ok(major), Ok(minor)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) else { continue };
        let mc = if major >= 26 {
            if minor == 0 { major.to_string() } else { format!("{major}.{minor}") }
        } else if minor == 0 {
            format!("1.{major}")
        } else {
            format!("1.{major}.{minor}")
        };
        match out.iter_mut().find(|(m, _)| *m == mc) {
            Some(e) => {
                if crate::install::cmp_versions(nf, &e.1).is_gt() {
                    e.1 = nf.clone();
                }
            }
            None => out.push((mc, nf.clone())),
        }
    }
    out.sort_by(|a, b| crate::install::cmp_versions(&b.0, &a.0));
    out
}

/// Pick the Pumpkin download for this computer from a GitHub release.
pub fn pick_pumpkin_asset(release: &Value) -> Option<(String, String)> {
    let assets = release["assets"].as_array()?;
    let os = if cfg!(windows) { "windows" } else { "linux" };
    let arch_words: &[&str] = if cfg!(target_arch = "aarch64") { &["arm64", "aarch64"] } else { &["x86_64", "x86-64", "amd64", "x64"] };
    let mut cands: Vec<(&str, &str)> = assets
        .iter()
        .filter_map(|a| Some((a["name"].as_str()?, a["browser_download_url"].as_str()?)))
        .filter(|(n, _)| {
            let l = n.to_lowercase();
            l.contains(os) && arch_words.iter().any(|w| l.contains(w)) && !l.ends_with(".sha256") && !l.ends_with(".sig") && !l.ends_with(".asc")
        })
        .collect();
    // Prefer the build that runs on every 64-bit PC over the "-v3" one that needs newer CPUs.
    cands.sort_by_key(|(n, _)| (n.to_lowercase().contains("v3"), n.len()));
    cands.first().map(|(n, u)| (u.to_string(), n.to_string()))
}

async fn run_logged(rt: &Runtime, dir: &Path, program: &str, args: &[String]) -> Result<()> {
    rt.push(format!("[Rusty Panel] Running {program} {}", args.join(" ")));
    let mut child = tokio::process::Command::new(program)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("couldn't run {program} ({e}). Java 21 needs to be installed."))?;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let mut lines = BufReader::new(out).lines();
    let mut elines = BufReader::new(err).lines();
    let mut shown = 0usize;
    loop {
        if rt.cancel_requested() {
            let _ = child.kill().await;
            return Err(crate::install::CANCELLED.into());
        }
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {}
            l = lines.next_line() => match l {
                Ok(Some(l)) => { if shown < 400 { rt.push(l); shown += 1; } }
                _ => break,
            },
            l = elines.next_line() => if let Ok(Some(l)) = l { rt.push(l); },
        }
    }
    let status = child.wait().await?;
    if !status.success() {
        return Err(format!("the installer stopped with exit code {}", status.code().unwrap_or(-1)).into());
    }
    Ok(())
}

/// Install one of the extra Java server types. Returns the Minecraft version installed.
pub async fn install(http: &reqwest::Client, flavor: &str, version: &str, dir: &Path, rt: &Runtime) -> Result<String> {
    // Installers need the same Java as the server they set up.
    let java_for = |mc: &str| {
        let mc = mc.to_string();
        async move {
            match crate::java::needed_for_minecraft(&mc) {
                Some(major) => crate::java::ensure(major, rt).await.unwrap_or_else(|_| crate::runtime::java_bin()),
                None => crate::runtime::java_bin(),
            }
        }
    };
    let latest = version.is_empty() || version == "latest";
    let pick = |list: Vec<String>, what: &str| -> Result<String> {
        if latest { list.into_iter().next().ok_or_else(|| format!("{what} listed no versions").into()) } else { Ok(version.to_string()) }
    };
    match flavor {
        "folia" | "velocity" => {
            let v = pick(versions(http, flavor).await?, flavor)?;
            let builds = get_json(http, &format!("{}/versions/{v}/builds", fill(flavor))).await?;
            let url = pick_paper_build(&builds).ok_or_else(|| format!("{flavor} {v} has no build to download"))?;
            rt.push(format!("[Rusty Panel] Downloading {flavor} {v}..."));
            download_file(http, &url, &dir.join("server.jar"), rt).await?;
            Ok(v)
        }
        "purpur" => {
            let v = pick(versions(http, "purpur").await?, "Purpur")?;
            rt.push(format!("[Rusty Panel] Downloading Purpur {v}..."));
            download_file(http, &format!("{PURPUR}/{v}/latest/download"), &dir.join("server.jar"), rt).await?;
            Ok(v)
        }
        "leaf" => {
            let rel = parse_leaf_releases(&get_json(http, &format!("{}/repos/Winds-Studio/Leaf/releases?per_page=50", github_api())).await?);
            let (v, url) = if latest { rel.into_iter().next() } else { rel.into_iter().find(|(x, _)| x == version) }
                .ok_or_else(|| format!("Leaf has no release for {version}"))?;
            rt.push(format!("[Rusty Panel] Downloading Leaf {v}..."));
            download_file(http, &url, &dir.join("server.jar"), rt).await?;
            Ok(v)
        }
        "fabric" => {
            let v = pick(versions(http, "fabric").await?, "Fabric")?;
            let loader = first_stable(&get_json(http, &format!("{FABRIC_META}/versions/loader")).await?).ok_or("Fabric listed no loader")?;
            let installer = first_stable(&get_json(http, &format!("{FABRIC_META}/versions/installer")).await?).ok_or("Fabric listed no installer")?;
            rt.push(format!("[Rusty Panel] Downloading Fabric {loader} for Minecraft {v}..."));
            download_file(http, &format!("{FABRIC_META}/versions/loader/{v}/{loader}/{installer}/server/jar"), &dir.join("server.jar"), rt).await?;
            Ok(v)
        }
        "quilt" => {
            let v = pick(versions(http, "quilt").await?, "Quilt")?;
            let meta = get_text(http, &format!("{QUILT_MAVEN}/maven-metadata.xml")).await?;
            let inst = xml_tag(&meta, "release").or_else(|| xml_tag(&meta, "latest")).ok_or("Quilt's installer list was empty")?;
            let jar = dir.join("quilt-installer.jar");
            rt.push(format!("[Rusty Panel] Downloading the Quilt installer {inst}..."));
            download_file(http, &format!("{QUILT_MAVEN}/{inst}/quilt-installer-{inst}.jar"), &jar, rt).await?;
            let java = java_for(&v).await;
            run_logged(rt, dir, &java, &["-jar".into(), "quilt-installer.jar".into(), "install".into(), "server".into(), v.clone(), "--download-server".into(), "--install-dir=.".into()]).await?;
            let _ = std::fs::remove_file(jar);
            Ok(v)
        }
        "forge" => {
            let promos = parse_forge_promos(&get_json(http, FORGE_PROMOS).await?);
            let (mc, forge) = if latest { promos.into_iter().next() } else { promos.into_iter().find(|(m, _)| m == version) }
                .ok_or_else(|| format!("Forge has no build for Minecraft {version}"))?;
            let full = format!("{mc}-{forge}");
            let jar = dir.join("forge-installer.jar");
            rt.push(format!("[Rusty Panel] Downloading the Forge installer {full}..."));
            download_file(http, &format!("{FORGE_MAVEN}/{full}/forge-{full}-installer.jar"), &jar, rt).await?;
            let java = java_for(&mc).await;
            run_logged(rt, dir, &java, &["-jar".into(), "forge-installer.jar".into(), "--installServer".into()]).await?;
            let _ = std::fs::remove_file(jar);
            let _ = std::fs::remove_file(dir.join("forge-installer.jar.log"));
            Ok(mc)
        }
        "neoforge" => {
            let list = neoforge_versions(&get_json(http, NEOFORGE_VERSIONS).await?);
            let (mc, nf) = if latest { list.into_iter().next() } else { list.into_iter().find(|(m, _)| m == version) }
                .ok_or_else(|| format!("NeoForge has no build for Minecraft {version}"))?;
            let jar = dir.join("neoforge-installer.jar");
            rt.push(format!("[Rusty Panel] Downloading the NeoForge installer {nf}..."));
            download_file(http, &format!("{NEOFORGE_MAVEN}/{nf}/neoforge-{nf}-installer.jar"), &jar, rt).await?;
            let java = java_for(&mc).await;
            run_logged(rt, dir, &java, &["-jar".into(), "neoforge-installer.jar".into(), "--installServer".into()]).await?;
            let _ = std::fs::remove_file(jar);
            Ok(mc)
        }
        "pumpkin" => {
            let tag = if version == "nightly" { "tags/nightly" } else { "latest" };
            let release = get_json(http, &format!("{}/repos/Pumpkin-MC/Pumpkin/releases/{tag}", github_api())).await?;
            let (url, name) = pick_pumpkin_asset(&release).ok_or("Pumpkin's release has no download for this computer")?;
            rt.push(format!("[Rusty Panel] Downloading Pumpkin {} ({name})...", release["tag_name"].as_str().unwrap_or("")));
            let tmp = dir.join("pumpkin-download");
            download_file(http, &url, &tmp, rt).await?;
            let d = dir.to_path_buf();
            let n = name.clone();
            tokio::task::spawn_blocking(move || unpack_pumpkin(&tmp, &n, &d)).await??;
            Ok(if version == "nightly" { "nightly".into() } else { release["tag_name"].as_str().unwrap_or("latest").to_string() })
        }
        "waterdogpe" => {
            let release = get_json(http, &format!("{}/repos/WaterdogPE/WaterdogPE/releases/latest", github_api())).await?;
            let url = release_asset(&release, |n| n == "Waterdog.jar").ok_or("WaterdogPE's newest release has no Waterdog.jar")?;
            let tag = release["tag_name"].as_str().unwrap_or("latest").to_string();
            rt.push(format!("[Rusty Panel] Downloading WaterdogPE {tag}..."));
            download_file(http, &url, &dir.join("server.jar"), rt).await?;
            Ok(tag)
        }
        other => Err(format!("Rusty Panel can't download '{other}' servers").into()),
    }
}

fn first_stable(v: &Value) -> Option<String> {
    let a = v.as_array()?;
    a.iter().find(|x| x["stable"].as_bool().unwrap_or(false)).or_else(|| a.first()).and_then(|x| x["version"].as_str()).map(String::from)
}

pub fn xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some(xml[start..end].trim().to_string())
}

pub fn pumpkin_exe(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) { "pumpkin.exe" } else { "pumpkin" })
}

/// The download may be the program itself, a .zip or a .tar.gz. Saves it as `pumpkin`.
pub fn unpack_pumpkin(tmp: &Path, name: &str, dir: &Path) -> Result<()> {
    let exe = pumpkin_exe(dir);
    let lower = name.to_lowercase();
    let bytes = std::fs::read(tmp)?;
    let is_pumpkin = |n: &str| {
        let base = n.rsplit('/').next().unwrap_or(n).to_lowercase();
        base.starts_with("pumpkin") && !base.ends_with(".txt") && !base.ends_with(".md") && !base.ends_with(".toml")
    };
    let found: Option<Vec<u8>> = if lower.ends_with(".zip") {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&bytes))?;
        let mut out = None;
        for i in 0..z.len() {
            let mut e = z.by_index(i)?;
            if e.is_file() && is_pumpkin(e.name()) {
                let mut b = Vec::new();
                std::io::Read::read_to_end(&mut e, &mut b)?;
                out = Some(b);
                break;
            }
        }
        out
    } else if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::Cursor::new(&bytes)));
        let mut out = None;
        for e in ar.entries()? {
            let mut e = e?;
            let p = e.path()?.to_string_lossy().to_string();
            if e.header().entry_type().is_file() && is_pumpkin(&p) {
                let mut b = Vec::new();
                std::io::Read::read_to_end(&mut e, &mut b)?;
                out = Some(b);
                break;
            }
        }
        out
    } else {
        Some(bytes)
    };
    let bin = found.ok_or("No Pumpkin program was found in the download")?;
    std::fs::write(&exe, bin)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = std::fs::remove_file(tmp);
    Ok(())
}

/// The Forge or NeoForge start-up arguments file written by their installer, if any.
pub fn modloader_args_file(dir: &Path, flavor: &str) -> Option<String> {
    let base = match flavor {
        "forge" => dir.join("libraries/net/minecraftforge/forge"),
        "neoforge" => dir.join("libraries/net/neoforged/neoforge"),
        _ => return None,
    };
    let file = if cfg!(windows) { "win_args.txt" } else { "unix_args.txt" };
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .map(|e| e.path().join(file))
        .filter(|p| p.exists())
        .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p))
        .collect();
    found.sort();
    let p = found.pop()?.1;
    Some(p.strip_prefix(dir).ok()?.to_string_lossy().replace('\\', "/"))
}

/// Keep a TOML address setting such as `address = "0.0.0.0:25565"` in step with the panel's port.
/// `section` is the table it lives in (like "networking.java"), or "" for the top level.
pub fn set_toml_address(path: &Path, section: &str, key: &str, port: u16) -> std::io::Result<()> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut cur = String::new();
    let mut done = false;
    let mut section_end: Option<usize> = None;
    for i in 0..lines.len() {
        let t = lines[i].trim().to_string();
        if t.starts_with('[') && t.ends_with(']') {
            if cur == section && section_end.is_none() {
                section_end = Some(i);
            }
            cur = t.trim_matches(|c| c == '[' || c == ']').trim().to_string();
            continue;
        }
        if cur == section && t.split('=').next().map(|k| k.trim() == key).unwrap_or(false) {
            let host = t.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string()).and_then(|v| v.rsplit_once(':').map(|(h, _)| h.to_string())).unwrap_or_else(|| "0.0.0.0".into());
            lines[i] = format!("{key} = \"{host}:{port}\"");
            done = true;
        }
    }
    if !done {
        let line = format!("{key} = \"0.0.0.0:{port}\"");
        if section.is_empty() {
            lines.insert(0, line);
        } else if let Some(end) = section_end.or(if cur == section { Some(lines.len()) } else { None }) {
            lines.insert(end, line);
        } else {
            lines.push(String::new());
            lines.push(format!("[{section}]"));
            lines.push(line);
        }
    }
    std::fs::write(path, lines.join("\n").trim_start().to_string() + "\n")
}

/// Server types that take Bedrock players on a second port.
pub fn takes_bedrock(flavor: &str) -> bool {
    flavor == "crossplay" || flavor == "pumpkin"
}

fn geyser_api() -> String {
    std::env::var("GEYSER_API_URL").unwrap_or_else(|_| "https://download.geysermc.org/v2".into())
}

/// Plugins a Java + Bedrock server gets: Geyser and Floodgate from GeyserMC, ViaVersion and ViaBackwards from Modrinth.
pub async fn install_crossplay_plugins(http: &reqwest::Client, dir: &Path, rt: &Runtime) -> Result<()> {
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(&plugins)?;
    for (project, file) in [("geyser", "Geyser-Spigot.jar"), ("floodgate", "floodgate-spigot.jar")] {
        rt.push(format!("[Rusty Panel] Downloading {file}..."));
        let url = format!("{}/projects/{project}/versions/latest/builds/latest/downloads/spigot", geyser_api());
        download_file(http, &url, &plugins.join(file), rt).await.map_err(|e| format!("{project}: {e}"))?;
    }
    for slug in ["viaversion", "viabackwards"] {
        install_modrinth(http, slug, &["paper"], None, &plugins, rt).await?;
    }
    Ok(())
}

/// Download a plugin from Modrinth into `plugins`, in place of an older copy. When none is marked
/// for `minecraft` yet, the newest one is used, because most plugins work a version ahead.
pub async fn install_modrinth(http: &reqwest::Client, slug: &str, loaders: &[&str], minecraft: Option<&str>, plugins: &Path, rt: &Runtime) -> Result<()> {
    let base = format!("{}/project/{slug}/version?loaders={}", crate::addons::modrinth(), urlencoding::encode(&serde_json::to_string(loaders)?));
    let mut found = None;
    if let Some(mc) = minecraft {
        let url = format!("{base}&game_versions={}", urlencoding::encode(&serde_json::to_string(&[mc])?));
        found = newest_release(get_json(http, &url).await.map_err(|e| format!("{slug}: {e}"))?);
    }
    let marked = found.is_some() || minecraft.is_none();
    if found.is_none() {
        found = newest_release(get_json(http, &base).await.map_err(|e| format!("{slug}: {e}"))?);
    }
    let (file_url, name) = found.and_then(|v| crate::addons::pick_modrinth_file(&v)).ok_or_else(|| format!("{slug} has no file to download"))?;
    let name = Path::new(&name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| format!("{slug}.jar"));
    std::fs::create_dir_all(plugins)?;
    // Remove older copies so only one version loads.
    for e in std::fs::read_dir(plugins)?.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if n.starts_with(slug) && n.ends_with(".jar") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    rt.push(format!("[Rusty Panel] Downloading {name}..."));
    download_file(http, &file_url, &plugins.join(&name), rt).await.map_err(|e| format!("{slug}: {e}"))?;
    if !marked {
        rt.push(format!("[Rusty Panel] {name} isn't marked for Minecraft {} yet. It's the newest one there is, so check the console for errors from it.", minecraft.unwrap_or("")));
    }
    Ok(())
}

/// Modrinth's version list with a full release in front, if there is one. None when it's empty.
fn newest_release(v: Value) -> Option<Value> {
    let list = v.as_array()?;
    let pick = list.iter().find(|x| x["version_type"] == "release").or_else(|| list.first())?;
    Some(Value::Array(vec![pick.clone()]))
}

/// Keep Geyser's settings in step with the panel: its Bedrock port, and Floodgate sign-in so
/// Bedrock players don't need a Java account. Geyser writes config.yml on its first start.
/// Returns true when the file changed.
pub fn set_geyser_config(dir: &Path, bedrock_port: u16) -> std::io::Result<bool> {
    let path = dir.join("plugins/Geyser-Spigot/config.yml");
    let Ok(text) = std::fs::read_to_string(&path) else { return Ok(false) };
    let floodgate = dir.join("plugins").read_dir().map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().to_lowercase().starts_with("floodgate"))).unwrap_or(false);
    let mut out = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        let t = line.trim_start();
        if indent == 0 && !t.starts_with('#') && t.ends_with(':') {
            section = t.trim_end_matches(':').to_string();
        }
        if section == "bedrock" && indent > 0 && t.starts_with("port:") {
            out.push(format!("{}port: {bedrock_port}", &line[..indent]));
        } else if floodgate && t.starts_with("auth-type:") {
            out.push(format!("{}auth-type: floodgate", &line[..indent]));
        } else {
            out.push(line.to_string());
        }
    }
    let new = out.join("\n") + "\n";
    if new != text {
        std::fs::write(&path, new)?;
        return Ok(true);
    }
    Ok(false)
}

/// Turn on Pumpkin's Bedrock listener at the given port.
pub fn set_pumpkin_bedrock(path: &Path, port: u16) -> std::io::Result<()> {
    set_toml_address(path, "networking.bedrock", "address", port)?;
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut cur = String::new();
    for l in lines.iter_mut() {
        let t = l.trim().to_string();
        if t.starts_with('[') && t.ends_with(']') {
            cur = t.trim_matches(|c| c == '[' || c == ']').trim().to_string();
        } else if cur == "networking.bedrock" && t.split('=').next().map(|k| k.trim() == "enabled").unwrap_or(false) {
            *l = "enabled = true".into();
        }
    }
    std::fs::write(path, lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn geyser_config_follows_panel() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("plugins/Geyser-Spigot")).unwrap();
        std::fs::write(d.path().join("plugins/floodgate-spigot.jar"), b"x").unwrap();
        std::fs::write(d.path().join("plugins/Geyser-Spigot/config.yml"), "# Geyser\nbedrock:\n  # The port\n  address: 0.0.0.0\n  port: 19132\n  clone-remote-port: false\nremote:\n  address: auto\n  port: 25565\n  auth-type: online\n").unwrap();
        assert!(set_geyser_config(d.path(), 19140).unwrap());
        let t = std::fs::read_to_string(d.path().join("plugins/Geyser-Spigot/config.yml")).unwrap();
        assert!(t.contains("bedrock:\n  # The port\n  address: 0.0.0.0\n  port: 19140\n"), "{t}");
        assert!(t.contains("remote:\n  address: auto\n  port: 25565\n  auth-type: floodgate\n"), "{t}");
        assert!(!set_geyser_config(d.path(), 19140).unwrap());
    }

    #[test]
    fn pumpkin_bedrock_on() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pumpkin.toml");
        std::fs::write(&p, "[networking.java]\nenabled = true\naddress = \"0.0.0.0:25565\"\n[networking.bedrock]\nenabled = false\naddress = \"0.0.0.0:19132\"\n").unwrap();
        set_pumpkin_bedrock(&p, 19150).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("[networking.bedrock]\nenabled = true\naddress = \"0.0.0.0:19150\""), "{t}");
        assert!(t.contains("address = \"0.0.0.0:25565\""));
    }

    #[test]
    fn forge_and_neoforge_versions() {
        let p = json!({"promos":{"1.20.1-latest":"47.3.0","1.20.1-recommended":"47.2.0","1.21.4-latest":"54.0.6"}});
        let f = parse_forge_promos(&p);
        assert_eq!(f[0], ("1.21.4".to_string(), "54.0.6".to_string()));
        assert_eq!(f[1], ("1.20.1".to_string(), "47.2.0".to_string()));
        let n = json!({"versions":["21.0.5","21.4.100","21.4.120","21.4.121-beta","20.4.200"]});
        let nv = neoforge_versions(&n);
        assert_eq!(nv[0], ("1.21.4".to_string(), "21.4.120".to_string()));
        assert_eq!(nv[1], ("1.21".to_string(), "21.0.5".to_string()));
        assert_eq!(nv[2].0, "1.20.4");
        let new = neoforge_versions(&json!({"versions":["26.1.0.3","26.1.0.10"]}));
        assert_eq!(new[0], ("26.1".to_string(), "26.1.0.10".to_string()));
    }

    #[test]
    fn leaf_fabric_and_pumpkin() {
        let r = json!([
            {"tag_name":"ver-1.21.4","assets":[{"name":"leaf-1.21.4-525.jar","browser_download_url":"https://x/l4.jar"}]},
            {"tag_name":"ver-26.3","assets":[{"name":"leaf-26.3-39.jar","browser_download_url":"https://x/l26.jar"}]},
            {"tag_name":"other","assets":[]}]);
        let l = parse_leaf_releases(&r);
        assert_eq!(l[0].0, "26.3");
        assert_eq!(l[1].1, "https://x/l4.jar");
        assert_eq!(stable_list(&json!([{"version":"1.21.4","stable":true},{"version":"25w01a","stable":false}])), vec!["1.21.4"]);
        let rel = json!({"assets":[
            {"name":"pumpkin-X64-Linux-v3","browser_download_url":"https://x/v3"},
            {"name":"pumpkin-X64-Linux","browser_download_url":"https://x/plain"},
            {"name":"pumpkin-X64-Linux.sha256","browser_download_url":"https://x/sha"},
            {"name":"pumpkin-X64-Windows.exe","browser_download_url":"https://x/win"}]});
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(pick_pumpkin_asset(&rel).unwrap().0, "https://x/plain");
        }
        assert_eq!(xml_tag("<metadata><versioning><release>0.9.2</release></versioning></metadata>", "release").as_deref(), Some("0.9.2"));
    }

    #[test]
    fn toml_address() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pumpkin.toml");
        set_toml_address(&p, "networking.java", "address", 25570).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "[networking.java]\naddress = \"0.0.0.0:25570\"\n");
        std::fs::write(&p, "motd = \"hi\"\n[networking.java]\nenabled = true\naddress = \"127.0.0.1:25565\"\n[networking.bedrock]\naddress = \"0.0.0.0:19132\"\n").unwrap();
        set_toml_address(&p, "networking.java", "address", 25571).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("[networking.java]\nenabled = true\naddress = \"127.0.0.1:25571\""), "{t}");
        assert!(t.contains("address = \"0.0.0.0:19132\""));
        let v = dir.path().join("velocity.toml");
        std::fs::write(&v, "config-version = \"2.7\"\nbind = \"0.0.0.0:25577\"\n[servers]\nlobby = \"127.0.0.1:30066\"\n").unwrap();
        set_toml_address(&v, "", "bind", 25575).unwrap();
        let t = std::fs::read_to_string(&v).unwrap();
        assert!(t.contains("bind = \"0.0.0.0:25575\"") && t.contains("lobby = \"127.0.0.1:30066\""), "{t}");
    }

    #[test]
    fn unpack_pumpkin_tar_and_raw() {
        let dir = tempfile::tempdir().unwrap();
        let raw = dir.path().join("dl");
        std::fs::write(&raw, b"ELF").unwrap();
        unpack_pumpkin(&raw, "pumpkin-X64-Linux", dir.path()).unwrap();
        assert_eq!(std::fs::read(pumpkin_exe(dir.path())).unwrap(), b"ELF");
        let tgz = dir.path().join("dl2");
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default()));
        let data = b"BIN2";
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        b.append_data(&mut h, "dist/pumpkin", &data[..]).unwrap();
        std::fs::write(&tgz, b.into_inner().unwrap().finish().unwrap()).unwrap();
        unpack_pumpkin(&tgz, "pumpkin-linux.tar.gz", dir.path()).unwrap();
        assert_eq!(std::fs::read(pumpkin_exe(dir.path())).unwrap(), b"BIN2");
    }
}

/// The download link of a release asset whose name fits.
pub fn release_asset(release: &Value, fits: impl Fn(&str) -> bool) -> Option<String> {
    release["assets"].as_array()?.iter().find(|a| a["name"].as_str().map(&fits).unwrap_or(false))?["browser_download_url"].as_str().map(String::from)
}

/// Installs BetterAltay: BetterAltay.phar and, the first time, the PHP it needs. Returns the version.
pub async fn install_betteraltay(http: &reqwest::Client, dir: &Path, port: u16, rt: &Runtime) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let release = get_json(http, &format!("{}/repos/BetterAltayBedrock/BetterAltay/releases/latest", github_api())).await?;
    let phar = release_asset(&release, |n| n == "BetterAltay.phar").ok_or("BetterAltay's newest release has no BetterAltay.phar")?;
    let tag = release["tag_name"].as_str().unwrap_or("latest").trim_start_matches('v').to_string();
    rt.push(format!("[Rusty Panel] Downloading BetterAltay {tag}..."));
    download_file(http, &phar, &dir.join("BetterAltay.phar"), rt).await?;
    if !dir.join("bin/php7/bin/php").exists() {
        let php = get_json(http, &format!("{}/repos/BetterAltayBedrock/PHP-Binaries/releases/tags/pm3-php-8.2-latest", github_api())).await?;
        let arch = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
        let url = release_asset(&php, |n| n.contains("Linux") && n.contains(arch) && n.ends_with(".tar.gz")).ok_or("BetterAltay's PHP download for Linux wasn't found")?;
        rt.push("[Rusty Panel] Downloading the PHP that BetterAltay runs on (only the first time)...");
        install_php(http, &url, dir, rt).await?;
    }
    let props = dir.join("server.properties");
    crate::runtime::set_properties(&props, &[("server-port", port.to_string())])?;
    if crate::runtime::property(&props, "motd").is_none() {
        crate::runtime::set_properties(&props, &[("motd", "A Rusty Panel server".into())])?;
    }
    Ok(tag)
}

/// Downloads the PHP of a PocketMine-like server and unpacks it in the server's bin folder.
async fn install_php(http: &reqwest::Client, url: &str, dir: &Path, rt: &Runtime) -> Result<()> {
    let tmp = dir.join("php-download.tar.gz");
    download_file(http, url, &tmp, rt).await?;
    let d = dir.to_path_buf();
    let t = tmp.clone();
    let unpacked = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        // An older PHP's extensions don't work with a newer PHP.
        if d.join("bin/php7").exists() {
            std::fs::remove_dir_all(d.join("bin/php7"))?;
        }
        let f = std::fs::File::open(&t)?;
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(f));
        ar.set_preserve_permissions(true);
        for entry in ar.entries()? {
            let mut e = entry?;
            // unpack_in refuses paths that leave the folder.
            e.unpack_in(&d)?;
        }
        Ok(())
    })
    .await?;
    let _ = std::fs::remove_file(&tmp);
    unpacked?;
    if !dir.join("bin/php7/bin/php").exists() {
        return Err("The PHP download didn't have bin/php7/bin/php in it".into());
    }
    rt.push("[Rusty Panel] PHP is ready.");
    Ok(())
}

// ---------- PocketMine-MP ----------

/// Who makes PocketMine-MP now. The original team (pmmp) stopped in July 2026 with Minecraft
/// 26.30, and Bedrock only lets players join servers of their own version.
const POCKETMINE: &str = "axolotl-pm";

/// Which PHP is in the server's bin folder.
const PHP_MARKER: &str = "bin/.rusty-php";

/// A version number from a downloaded file, safe to use in an address.
fn plain_version(v: &Value) -> Option<String> {
    v.as_str().filter(|v| !v.is_empty() && v.len() < 24 && v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_digit() || c == '.')).map(String::from)
}

/// Installs PocketMine-MP: PocketMine-MP.phar, the PHP it needs, and its settings file. Returns the version.
pub async fn install_pocketmine(http: &reqwest::Client, dir: &Path, port: u16, rt: &Runtime) -> Result<String> {
    if !cfg!(target_arch = "x86_64") {
        return Err("PocketMine-MP has no PHP download for ARM computers yet. BetterAltay and Mojang's Bedrock server are the other types.".into());
    }
    std::fs::create_dir_all(dir)?;
    let base = std::env::var("GITHUB_URL").unwrap_or_else(|_| "https://github.com".into());
    let raw = std::env::var("GITHUB_RAW_URL").unwrap_or_else(|_| "https://raw.githubusercontent.com".into());
    let info = get_json(http, &format!("{base}/{POCKETMINE}/PocketMine-MP/releases/latest/download/build_info.json")).await?;
    let version = plain_version(&info["base_version"]).ok_or("PocketMine-MP's release info has no version in it")?;
    let php = plain_version(&info["php_version"]).ok_or("PocketMine-MP's release info doesn't say which PHP it needs")?;
    let minecraft = plain_version(&info["mcpe_version"]).unwrap_or_default();
    // PHP first: a new PocketMine-MP can need a newer PHP than the one that's there.
    if std::fs::read_to_string(dir.join(PHP_MARKER)).map(|v| v.trim() != php).unwrap_or(true) || !dir.join("bin/php7/bin/php").exists() {
        rt.push(format!("[Rusty Panel] Downloading PHP {php} for PocketMine-MP..."));
        install_php(http, &format!("{base}/{POCKETMINE}/PHP-Binaries/releases/download/pm5-php-{php}-latest/PHP-{php}-Linux-x86_64-PM5.tar.gz"), dir, rt).await?;
        std::fs::write(dir.join(PHP_MARKER), &php)?;
    }
    rt.push(format!("[Rusty Panel] Downloading PocketMine-MP {version}..."));
    download_file(http, &format!("{base}/{POCKETMINE}/PocketMine-MP/releases/download/{version}/PocketMine-MP.phar"), &dir.join("PocketMine-MP.phar"), rt).await?;
    // Its own settings file, so the port for players is right from the first start.
    if !dir.join("pocketmine.yml").exists() {
        if let Err(e) = download_file(http, &format!("{raw}/{POCKETMINE}/PocketMine-MP/{version}/resources/pocketmine.yml"), &dir.join("pocketmine.yml"), rt).await {
            rt.push(format!("[Rusty Panel] Couldn't get pocketmine.yml ({e}). PocketMine-MP makes it at its first start: restart it once after that, so players can join."));
        }
    }
    let props = dir.join("server.properties");
    crate::runtime::set_properties(&props, &[("server-port", port.to_string())])?;
    for (k, v) in [("motd", "A Rusty Panel server"), ("enable-ipv6", "off")] {
        if crate::runtime::property(&props, k).is_none() {
            crate::runtime::set_properties(&props, &[(k, v.into())])?;
        }
    }
    if !minecraft.is_empty() {
        rt.push(format!("[Rusty Panel] PocketMine-MP {version} is for players on Minecraft Bedrock {}.", minecraft.strip_prefix("1.").unwrap_or(&minecraft)));
    }
    Ok(version)
}

/// Before PocketMine-MP starts: send players' traffic through the server's second port, which
/// Docker opens (it picks any port otherwise), and tell its PHP where its extensions are.
pub fn prepare_pocketmine(dir: &Path, port: u16, public_ip: &str) -> std::io::Result<()> {
    let path = dir.join("pocketmine.yml");
    if let Ok(old) = std::fs::read_to_string(&path) {
        let key = |k: &'static str| ["transport", "nethernet", k];
        let second = port.saturating_add(1);
        let mut text = crate::velocity::set_yaml(&old, &key("ice-udp-mux"), "true");
        text = crate::velocity::set_yaml(&text, &key("port-range"), &format!("[{second}, {second}]"));
        // Written like this only here, so a list the owner typed stays.
        let ours = text.lines().any(|l| l.trim_start().starts_with("advertise-addresses: [\""));
        if !public_ip.is_empty() {
            text = crate::velocity::set_yaml(&text, &key("advertise-addresses"), &format!("[\"{public_ip}\"]"));
        } else if ours {
            text = crate::velocity::set_yaml(&text, &key("advertise-addresses"), "[]");
        }
        if text != old {
            std::fs::write(&path, text)?;
        }
    }
    let ini = dir.join("bin/php7/bin/php.ini");
    let ext = std::fs::read_dir(dir.join("bin/php7/lib/php/extensions")).into_iter().flatten().flatten().find(|e| e.path().is_dir());
    if let (Some(ext), Ok(old)) = (ext, std::fs::read_to_string(&ini)) {
        let full = std::fs::canonicalize(ext.path())?;
        let mut lines: Vec<&str> = old.lines().filter(|l| !l.trim_start().starts_with("extension_dir")).collect();
        let line = format!("extension_dir=\"{}\"", full.display());
        lines.push(&line);
        let text = lines.join("\n") + "\n";
        if text != old {
            std::fs::write(&ini, text)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod pocketmine_tests {
    use super::*;

    #[test]
    fn players_use_the_opened_port() {
        let d = tempfile::tempdir().unwrap();
        let yml = d.path().join("pocketmine.yml");
        std::fs::write(&yml, "settings:\n  language: eng\ntransport:\n  #pick\n  name: nethernet,raknet\n  nethernet:\n    key-file: nethernet.key\n    ice-udp-mux: false\n\n    #range\n    port-range:\n\n    mtu: 1200\n    advertise-addresses:\n    #- 1.2.3.4\n    ice-servers:\n      #x\nworlds:\n  #a\n").unwrap();
        let ext = d.path().join("bin/php7/lib/php/extensions/no-debug-zts-1");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::create_dir_all(d.path().join("bin/php7/bin")).unwrap();
        std::fs::write(d.path().join("bin/php7/bin/php.ini"), "memory_limit=1024M\nextension_dir=\"/build\"\n").unwrap();
        prepare_pocketmine(d.path(), 19140, "192.168.1.20").unwrap();
        let t = std::fs::read_to_string(&yml).unwrap();
        assert!(t.contains("    ice-udp-mux: true\n") && t.contains("    port-range: [19141, 19141]\n") && t.contains("    advertise-addresses: [\"192.168.1.20\"]\n"), "{t}");
        assert!(t.contains("    mtu: 1200\n") && t.contains("  language: eng\n") && t.contains("    #- 1.2.3.4\n"));
        let ini = std::fs::read_to_string(d.path().join("bin/php7/bin/php.ini")).unwrap();
        assert!(ini.starts_with("memory_limit=1024M\n") && !ini.contains("/build") && ini.contains("no-debug-zts-1"));
        // The address goes when it's emptied, and a second start changes nothing.
        prepare_pocketmine(d.path(), 19140, "").unwrap();
        let t = std::fs::read_to_string(&yml).unwrap();
        assert!(t.contains("    advertise-addresses: []\n"));
        prepare_pocketmine(d.path(), 19140, "").unwrap();
        assert_eq!(t, std::fs::read_to_string(&yml).unwrap());
    }

    #[test]
    fn a_list_the_owner_typed_is_replaced_whole() {
        let d = tempfile::tempdir().unwrap();
        let yml = d.path().join("pocketmine.yml");
        std::fs::write(&yml, "transport:\n  nethernet:\n    port-range:\n    - 1\n    - 2\n    mtu: 1200\n    advertise-addresses:\n      - 5.5.5.5\n").unwrap();
        prepare_pocketmine(d.path(), 19140, "").unwrap();
        let t = std::fs::read_to_string(&yml).unwrap();
        assert!(t.contains("    port-range: [19141, 19141]\n    mtu: 1200\n    advertise-addresses:\n      - 5.5.5.5\n"), "{t}");
    }

    #[test]
    fn odd_versions_are_refused() {
        assert_eq!(plain_version(&serde_json::json!("5.53.1")).as_deref(), Some("5.53.1"));
        for bad in ["", "../x", "5.1/../..", "v5", ".."] {
            assert_eq!(plain_version(&serde_json::json!(bad)), None);
        }
    }
}
