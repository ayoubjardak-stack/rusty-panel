//! An extension's .zip: what must be in it, and what it may ask for.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// What an extension can ask for: (id, name for people, what to know before allowing it, risky).
pub const PERMISSIONS: &[(&str, &str, &str, bool)] = &[
    ("servers.read", "See your servers", "Names, status, version, port, memory use and who is playing, and when a server starts, stops or crashes.", false),
    ("console.read", "Read the console and chat", "Everything your servers write in their Terminal, including chat and players' IP addresses.", true),
    ("console.write", "Send console commands", "It can do what you can do in the Terminal: make someone op, ban players, change the world.", true),
    ("power", "Start, stop and restart servers", "Players are disconnected when it stops or restarts a server.", false),
    ("backups", "Make backups", "It can make new backups. It can't download, restore or delete them.", false),
    ("files.read", "Read server files", "It can read the files in a server's folder, like plugin settings, which can hold passwords. It can't change files.", true),
    ("network", "Use the internet", "Only the websites listed here, and nothing on your home network.", false),
];

const MAX_FILES: usize = 200;
const MAX_UNPACKED: u64 = 20 * 1024 * 1024;
const MAX_ICON: usize = 256 * 1024;
const MAX_CODE: usize = 4 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    /// The version of the extension API it was made for.
    pub api: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub website: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Websites it may talk to, with the "network" permission.
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub settings: Vec<Field>,
}

/// A setting the owner fills in on the Extensions page.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Field {
    pub key: String,
    pub label: String,
    #[serde(rename = "type", default = "text")]
    pub kind: String,
    #[serde(default)]
    pub help: String,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub options: Vec<String>,
}

fn text() -> String {
    "text".into()
}

pub const API: u32 = 1;

fn line(what: &str, v: &str, min: usize, max: usize) -> Result<(), String> {
    let n = v.chars().count();
    if n < min || n > max || v.chars().any(hidden) {
        return Err(format!("extension.json: \"{what}\" must be one line of {min} to {max} characters"));
    }
    Ok(())
}

/// Control characters, and the ones that turn text around or hide it.
fn hidden(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

pub fn valid_id(id: &str) -> bool {
    (2..=40).contains(&id.len()) && !id.starts_with('-') && !id.ends_with('-') && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && id != "example" && id != "pages"
}

/// A normal website name, like api.example.com. Not an address in numbers, and not this computer.
pub fn valid_host(h: &str) -> bool {
    let labels: Vec<&str> = h.split('.').collect();
    h.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        && labels.last().is_some_and(|l| l.chars().any(|c| c.is_ascii_alphabetic()) && !matches!(*l, "local" | "localhost" | "internal" | "lan" | "home" | "arpa"))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{FEFF}')).map_err(|e| format!("extension.json isn't right: {e}"))?;
        if m.api != API {
            return Err(format!("This extension is made for version {} of the extension API, and this panel has version {API}.{}", m.api, if m.api > API { " Update Rusty Panel first." } else { "" }));
        }
        if !valid_id(&m.id) {
            return Err("extension.json: \"id\" must be 2 to 40 small letters, digits and dashes, like player-greeter".into());
        }
        line("name", &m.name, 1, 60)?;
        line("version", &m.version, 1, 30)?;
        line("author", &m.author, 0, 60)?;
        line("description", &m.description, 0, 300)?;
        line("website", &m.website, 0, 200)?;
        if !m.website.is_empty() && !m.website.starts_with("https://") {
            return Err("extension.json: \"website\" must start with https://".into());
        }
        for p in &m.permissions {
            if !PERMISSIONS.iter().any(|(id, ..)| id == p) {
                return Err(format!("extension.json: there is no permission \"{p}\". The permissions are: {}", PERMISSIONS.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")));
            }
        }
        if m.hosts.len() > 20 {
            return Err("extension.json: \"hosts\" can have 20 websites at most".into());
        }
        if let Some(h) = m.hosts.iter().find(|h| !valid_host(h)) {
            return Err(format!("extension.json: \"{h}\" in \"hosts\" must be a website's name only, in small letters, like api.example.com"));
        }
        if m.hosts.is_empty() == m.permissions.iter().any(|p| p == "network") {
            return Err("extension.json: the \"network\" permission and \"hosts\" (the websites it talks to) go together".into());
        }
        if m.settings.len() > 40 {
            return Err("extension.json: an extension can have 40 settings at most".into());
        }
        for (i, f) in m.settings.iter().enumerate() {
            if f.key.is_empty() || f.key.len() > 40 || !f.key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || f.key.starts_with("__") || m.settings[..i].iter().any(|o| o.key == f.key) {
                return Err(format!("extension.json: the setting key \"{}\" must be letters, digits and _, and used once", f.key));
            }
            line("label", &f.label, 1, 80)?;
            line("help", &f.help, 0, 300)?;
            if !matches!(f.kind.as_str(), "text" | "long" | "number" | "switch" | "choice" | "secret") {
                return Err(format!("extension.json: the setting \"{}\" has the type \"{}\". The types are: text, long, number, switch, choice, secret", f.key, f.kind));
            }
            if f.kind == "choice" && (f.options.is_empty() || f.options.len() > 50) {
                return Err(format!("extension.json: the setting \"{}\" needs 1 to 50 \"options\"", f.key));
            }
            if f.kind == "secret" && !f.default.is_null() {
                return Err(format!("extension.json: the setting \"{}\" is a secret, so it can't have a default", f.key));
            }
            if !f.default.is_null() {
                f.check(&f.default)?;
            }
        }
        Ok(m)
    }

    /// Every setting's value: what the owner saved, or else the default.
    pub fn values(&self, saved: &Map<String, Value>) -> Map<String, Value> {
        self.settings.iter().map(|f| (f.key.clone(), saved.get(&f.key).filter(|v| f.check(v).is_ok()).cloned().unwrap_or_else(|| f.fallback()))).collect()
    }
}

impl Field {
    pub fn check(&self, v: &Value) -> Result<(), String> {
        let ok = match self.kind.as_str() {
            "number" => v.is_number(),
            "switch" => v.is_boolean(),
            "choice" => v.as_str().is_some_and(|s| self.options.iter().any(|o| o == s)),
            "long" => v.as_str().is_some_and(|s| s.len() <= 20_000),
            _ => v.as_str().is_some_and(|s| s.len() <= 2000 && !s.contains(['\n', '\r'])),
        };
        if ok { Ok(()) } else { Err(format!("The value for \"{}\" isn't right", self.label)) }
    }

    fn fallback(&self) -> Value {
        if !self.default.is_null() {
            return self.default.clone();
        }
        match self.kind.as_str() {
            "number" => 0.into(),
            "switch" => false.into(),
            "choice" => self.options.first().cloned().unwrap_or_default().into(),
            _ => "".into(),
        }
    }
}

/// Unpack an extension's .zip into `to` and check it.
pub fn unpack(zip_path: &Path, to: &Path) -> Result<Manifest, String> {
    let file = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "That isn't a .zip file. An extension is a .zip with extension.json and main.js in it.".to_string())?;
    // GitHub's "Download ZIP" puts everything in one folder.
    let names: Vec<String> = zip.file_names().map(|n| n.replace('\\', "/")).filter(|n| !junk(n)).collect();
    let root = names.iter().filter_map(|n| n.strip_suffix("extension.json")).filter(|p| p.is_empty() || (p.ends_with('/') && p.matches('/').count() == 1)).min_by_key(|p| p.len());
    let Some(root) = root.map(String::from) else {
        return Err("There's no extension.json in this .zip, so it isn't a Rusty Panel extension. Minecraft plugins and add-ons go in a server's Add-ons tab.".into());
    };
    if zip.len() > MAX_FILES * 3 {
        return Err(format!("An extension can have {MAX_FILES} files at most"));
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let (mut left, mut count) = (MAX_UNPACKED, 0);
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("The .zip is damaged: {e}"))?;
        let name = f.name().replace('\\', "/");
        let Some(rel) = name.strip_prefix(&root).filter(|r| !r.is_empty() && !r.ends_with('/') && !junk(r)) else { continue };
        if f.is_symlink() || !f.is_file() {
            return Err(format!("\"{rel}\" is a link. An extension can only have normal files."));
        }
        let parts: Vec<&str> = rel.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(':') || p.chars().any(|c| c.is_control())) {
            return Err(format!("The .zip has a file with a name that isn't allowed: {rel:?}"));
        }
        if parts.iter().any(|p| p.starts_with('.')) {
            continue; // .git, .github, .gitignore
        }
        count += 1;
        if count > MAX_FILES {
            return Err(format!("An extension can have {MAX_FILES} files at most"));
        }
        let mut bytes = Vec::new();
        f.by_ref().take(left + 1).read_to_end(&mut bytes).map_err(|e| format!("The .zip is damaged: {e}"))?;
        left = left.checked_sub(bytes.len() as u64).ok_or("This extension is too big. It can be 20 MB unpacked at most.")?;
        let out: PathBuf = parts.iter().fold(to.to_path_buf(), |p, s| p.join(s));
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(&out, bytes).map_err(|e| e.to_string())?;
    }
    check(to)
}

fn junk(name: &str) -> bool {
    name.starts_with("__MACOSX/") || name.ends_with(".DS_Store")
}

/// Check an unpacked extension.
fn check(dir: &Path) -> Result<Manifest, String> {
    let m = manifest(dir)?;
    if !dir.join("main.js").is_file() {
        return Err("There's no main.js next to extension.json. That's the extension's program.".into());
    }
    scripts(dir)?;
    if let Ok(icon) = std::fs::read(dir.join("icon.png")) {
        if !icon.starts_with(b"\x89PNG\r\n\x1a\n") || icon.len() > MAX_ICON {
            return Err("icon.png must be a PNG picture of 256 KB at most".into());
        }
    }
    if dir.join("page.html").exists() && std::fs::read_to_string(dir.join("page.html")).is_err() {
        return Err("page.html must be text saved as UTF-8".into());
    }
    Ok(m)
}

pub fn manifest(dir: &Path) -> Result<Manifest, String> {
    Manifest::parse(&std::fs::read_to_string(dir.join("extension.json")).map_err(|e| format!("extension.json can't be read: {e}"))?)
}

/// Every .js file, by its path in the extension.
pub fn scripts(dir: &Path) -> Result<Map<String, Value>, String> {
    let mut out = Map::new();
    let mut size = 0;
    for e in walkdir::WalkDir::new(dir).into_iter().flatten().filter(|e| e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "js")) {
        let rel = e.path().strip_prefix(dir).map_err(|e| e.to_string())?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let text = std::fs::read_to_string(e.path()).map_err(|_| format!("{rel} must be text saved as UTF-8"))?;
        size += text.len();
        if size > MAX_CODE {
            return Err("The .js files are too big. They can be 4 MB together at most.".into());
        }
        out.insert(rel, text.into());
    }
    Ok(out)
}

/// Pack files into a .zip.
pub fn pack(files: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, text) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        z.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(z.finish().map_err(|e| e.to_string())?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"api":1,"id":"my-ext","name":"My ext","version":"1.0"}"#;

    fn try_zip(files: &[(&str, &str)]) -> Result<(Manifest, tempfile::TempDir), String> {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("e.zip"), pack(files).unwrap()).unwrap();
        unpack(&d.path().join("e.zip"), &d.path().join("out")).map(|m| (m, d))
    }

    #[test]
    fn reads_a_zip() {
        let (m, d) = try_zip(&[("extension.json", GOOD), ("main.js", "1"), ("lib/a.js", "2"), (".git/config", "x")]).unwrap();
        assert_eq!(m.id, "my-ext");
        assert_eq!(scripts(&d.path().join("out")).unwrap().keys().collect::<Vec<_>>(), ["lib/a.js", "main.js"]);
        assert!(!d.path().join("out/.git").exists());
        // The way GitHub packs a repo.
        let (_, d) = try_zip(&[("my-ext-main/extension.json", GOOD), ("my-ext-main/main.js", "1")]).unwrap();
        assert!(d.path().join("out/main.js").exists());
    }

    #[test]
    fn refuses_bad_zips() {
        let e = |f: &[(&str, &str)]| try_zip(f).err().unwrap();
        assert!(e(&[("plugin.yml", "")]).contains("no extension.json"));
        assert!(e(&[("extension.json", GOOD)]).contains("main.js"));
        for bad in ["../evil.js", "a/../../evil.js", "/evil.js", "a//b.js", "C:/x.js", "..\\evil.js"] {
            assert!(e(&[("extension.json", GOOD), ("main.js", "1"), (bad, "x")]).contains("isn't allowed"), "{bad}");
        }
        assert!(e(&[("extension.json", GOOD), ("main.js", "1"), ("icon.png", "<svg>")]).contains("PNG"));
        let big = "x".repeat(MAX_UNPACKED as usize + 1);
        assert!(e(&[("extension.json", GOOD), ("main.js", "1"), ("big.txt", &big)]).contains("too big"));
        let many: Vec<(String, String)> = (0..201).map(|i| (format!("f{i}.txt"), String::new())).collect();
        let mut many: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        many.push(("extension.json", GOOD));
        assert!(e(&many).contains("200 files"));
    }

    #[test]
    fn checks_the_manifest() {
        let with = |extra: &str| Manifest::parse(&GOOD.replace('}', &format!(",{extra}}}")));
        assert!(with(r#""permissions":["console.write"]"#).is_ok());
        assert!(with(r#""permissions":["root"]"#).unwrap_err().contains("no permission"));
        assert!(with(r#""permissions":["network"]"#).is_err());
        assert!(with(r#""hosts":["a.com"]"#).is_err());
        assert!(with(r#""permissions":["network"],"hosts":["api.example.com"]"#).is_ok());
        for bad in ["localhost", "127.0.0.1", "192.168.1.50", "nas.local", "*.example.com", "a.com/x", "a.com:80", "A.com", "[::1]"] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert!(Manifest::parse(&GOOD.replace("my-ext", "../x")).is_err());
        assert!(Manifest::parse(&GOOD.replace("\"api\":1", "\"api\":2")).unwrap_err().contains("Update Rusty Panel"));
        assert!(Manifest::parse(&GOOD.replace("My ext", "My\u{202E}ext")).is_err());
        assert!(with(r#""website":"javascript:alert(1)""#).is_err());
        assert!(with(r#""settings":[{"key":"t","label":"T","type":"secret","default":"x"}]"#).is_err());
        let m = with(r#""settings":[{"key":"n","label":"N","type":"number","default":3},{"key":"c","label":"C","type":"choice","options":["a","b"]}]"#).unwrap();
        let v = m.values(&serde_json::from_str(r#"{"n":"wrong","c":"b","gone":1}"#).unwrap());
        assert_eq!(serde_json::to_value(v).unwrap(), serde_json::json!({ "n": 3, "c": "b" }));
    }
}
