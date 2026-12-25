//! Little-endian NBT, the format of Bedrock's level.dat, and the Beta APIs switch that lives in it.
//!
//! A Bedrock level.dat is an 8-byte header (storage version, then the length of the rest, both
//! little-endian 32-bit) followed by one unnamed compound tag.

use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    /// The element type and the elements.
    List(u8, Vec<Tag>),
    /// Keeps the order the file had.
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::ByteArray(_) => 7,
            Tag::String(_) => 8,
            Tag::List(..) => 9,
            Tag::Compound(_) => 10,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Tag> {
        match self {
            Tag::Compound(v) => v.iter().find(|(k, _)| k == key).map(|(_, t)| t),
            _ => None,
        }
    }

    /// Sets a key in a compound, keeping its place if it's already there.
    pub fn set(&mut self, key: &str, value: Tag) {
        if let Tag::Compound(v) = self {
            if let Some(slot) = v.iter_mut().find(|(k, _)| k == key) {
                slot.1 = value;
            } else {
                v.push((key.to_string(), value));
            }
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Tag> {
        match self {
            Tag::Compound(v) => v.iter_mut().find(|(k, _)| k == key).map(|(_, t)| t),
            _ => None,
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    depth: usize,
}

type R<T> = Result<T, String>;

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or("bad length")?;
        let s = self.b.get(self.at..end).ok_or("the file ends too early")?;
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.take(1)?[0])
    }
    fn i16(&mut self) -> R<i16> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u16(&mut self) -> R<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i32(&mut self) -> R<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn i64(&mut self) -> R<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn len(&mut self) -> R<usize> {
        let n = self.i32()?;
        if n < 0 || n as usize > self.b.len() {
            return Err("bad length".into());
        }
        Ok(n as usize)
    }
    fn string(&mut self) -> R<String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn payload(&mut self, id: u8) -> R<Tag> {
        Ok(match id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(self.i16()?),
            3 => Tag::Int(self.i32()?),
            4 => Tag::Long(self.i64()?),
            5 => Tag::Float(f32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            6 => Tag::Double(f64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            7 => {
                let n = self.len()?;
                Tag::ByteArray(self.take(n)?.iter().map(|b| *b as i8).collect())
            }
            8 => Tag::String(self.string()?),
            9 => {
                self.enter()?;
                let el = self.u8()?;
                let n = self.len()?;
                let mut v = Vec::new();
                for _ in 0..n {
                    v.push(self.payload(el)?);
                }
                self.depth -= 1;
                Tag::List(el, v)
            }
            10 => {
                self.enter()?;
                let mut v = Vec::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    v.push((name, self.payload(t)?));
                }
                self.depth -= 1;
                Tag::Compound(v)
            }
            11 => {
                let n = self.len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.i32()?);
                }
                Tag::IntArray(v)
            }
            12 => {
                let n = self.len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(self.i64()?);
                }
                Tag::LongArray(v)
            }
            other => return Err(format!("unknown tag type {other}")),
        })
    }
    fn enter(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > 512 {
            return Err("nested too deep".into());
        }
        Ok(())
    }
}

fn write_payload(out: &mut Vec<u8>, t: &Tag) {
    let ws = |out: &mut Vec<u8>, s: &str| {
        out.extend((s.len() as u16).to_le_bytes());
        out.extend(s.as_bytes());
    };
    match t {
        Tag::Byte(v) => out.push(*v as u8),
        Tag::Short(v) => out.extend(v.to_le_bytes()),
        Tag::Int(v) => out.extend(v.to_le_bytes()),
        Tag::Long(v) => out.extend(v.to_le_bytes()),
        Tag::Float(v) => out.extend(v.to_le_bytes()),
        Tag::Double(v) => out.extend(v.to_le_bytes()),
        Tag::ByteArray(v) => {
            out.extend((v.len() as i32).to_le_bytes());
            out.extend(v.iter().map(|b| *b as u8));
        }
        Tag::String(s) => ws(out, s),
        Tag::List(el, v) => {
            out.push(*el);
            out.extend((v.len() as i32).to_le_bytes());
            for x in v {
                write_payload(out, x);
            }
        }
        Tag::Compound(v) => {
            for (k, x) in v {
                out.push(x.id());
                ws(out, k);
                write_payload(out, x);
            }
            out.push(0);
        }
        Tag::IntArray(v) => {
            out.extend((v.len() as i32).to_le_bytes());
            for x in v {
                out.extend(x.to_le_bytes());
            }
        }
        Tag::LongArray(v) => {
            out.extend((v.len() as i32).to_le_bytes());
            for x in v {
                out.extend(x.to_le_bytes());
            }
        }
    }
}

/// Reads a Bedrock level.dat: (storage version, root compound and its name).
pub fn read_level_dat(bytes: &[u8]) -> R<(i32, String, Tag)> {
    if bytes.len() < 8 {
        return Err("level.dat is too short".into());
    }
    let version = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
    let mut r = Reader { b: &bytes[8..], at: 0, depth: 0 };
    let id = r.u8()?;
    if id != 10 {
        return Err("level.dat doesn't start with a compound".into());
    }
    let name = r.string()?;
    let root = r.payload(10)?;
    Ok((version, name, root))
}

pub fn write_level_dat(version: i32, name: &str, root: &Tag) -> Vec<u8> {
    let mut body = vec![10u8];
    body.extend((name.len() as u16).to_le_bytes());
    body.extend(name.as_bytes());
    write_payload(&mut body, root);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend(version.to_le_bytes());
    out.extend((body.len() as i32).to_le_bytes());
    out.extend(body);
    out
}

/// Bedrock calls the Beta APIs experiment "gametest" in level.dat.
const BETA_KEY: &str = "gametest";

fn is_one(t: Option<&Tag>) -> bool {
    matches!(t, Some(Tag::Byte(1)) | Some(Tag::Int(1)) | Some(Tag::Short(1)))
}

/// Is Beta APIs on in this world's level.dat?
pub fn beta_apis_on(level_dat: &Path) -> R<bool> {
    let bytes = std::fs::read(level_dat).map_err(|e| e.to_string())?;
    let (_, _, root) = read_level_dat(&bytes)?;
    Ok(is_one(root.get("experiments").and_then(|e| e.get(BETA_KEY))))
}

/// Turns Beta APIs on in level.dat (and level.dat_old next to it). Keeps a copy of the old file
/// as level.dat.before-beta. Returns false when it was already on.
pub fn enable_beta_apis(level_dat: &Path) -> R<bool> {
    let bytes = std::fs::read(level_dat).map_err(|e| e.to_string())?;
    let (version, name, mut root) = read_level_dat(&bytes)?;
    if is_one(root.get("experiments").and_then(|e| e.get(BETA_KEY))) {
        return Ok(false);
    }
    if !matches!(root.get("experiments"), Some(Tag::Compound(_))) {
        root.set("experiments", Tag::Compound(Vec::new()));
    }
    let exp = root.get_mut("experiments").unwrap();
    exp.set(BETA_KEY, Tag::Byte(1));
    exp.set("experiments_ever_used", Tag::Byte(1));
    exp.set("saved_with_toggled_experiments", Tag::Byte(1));
    let out = write_level_dat(version, &name, &root);
    // Check that what we write reads back the same before replacing the world's file.
    let (_, _, again) = read_level_dat(&out)?;
    if again != root {
        return Err("the new level.dat didn't read back the same".into());
    }
    let backup = level_dat.with_file_name("level.dat.before-beta");
    if !backup.exists() {
        std::fs::write(&backup, &bytes).map_err(|e| e.to_string())?;
    }
    let tmp = level_dat.with_file_name("level.dat.rusty-tmp");
    std::fs::write(&tmp, &out).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, level_dat).map_err(|e| e.to_string())?;
    let old = level_dat.with_file_name("level.dat_old");
    if old.exists() {
        let _ = std::fs::write(&old, &out);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let root = Tag::Compound(vec![
            ("LevelName".into(), Tag::String("Bedrock level".into())),
            ("GameType".into(), Tag::Int(0)),
            ("RandomSeed".into(), Tag::Long(-1234567890123)),
            ("lightningLevel".into(), Tag::Float(0.5)),
            ("lastOpenedWithVersion".into(), Tag::List(3, vec![Tag::Int(1), Tag::Int(26), Tag::Int(71)])),
            ("abilities".into(), Tag::Compound(vec![("flySpeed".into(), Tag::Float(0.05)), ("mayfly".into(), Tag::Byte(0))])),
            ("experiments".into(), Tag::Compound(vec![("experiments_ever_used".into(), Tag::Byte(0))])),
        ]);
        write_level_dat(10, "", &root)
    }

    #[test]
    fn round_trip_and_enable() {
        let bytes = sample();
        let (v, name, root) = read_level_dat(&bytes).unwrap();
        assert_eq!((v, name.as_str()), (10, ""));
        assert_eq!(write_level_dat(v, &name, &root), bytes, "writing back gives the same bytes");
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("level.dat");
        std::fs::write(&p, &bytes).unwrap();
        std::fs::write(d.path().join("level.dat_old"), &bytes).unwrap();
        assert!(!beta_apis_on(&p).unwrap());
        assert!(enable_beta_apis(&p).unwrap());
        assert!(beta_apis_on(&p).unwrap());
        assert!(beta_apis_on(&d.path().join("level.dat_old")).unwrap());
        assert!(!enable_beta_apis(&p).unwrap(), "already on");
        let (_, _, after) = read_level_dat(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(after.get("RandomSeed"), Some(&Tag::Long(-1234567890123)), "other settings kept");
        assert_eq!(after.get("experiments").unwrap().get("experiments_ever_used"), Some(&Tag::Byte(1)));
        assert_eq!(std::fs::read(d.path().join("level.dat.before-beta")).unwrap(), bytes, "backup of the old file");
    }

    #[test]
    fn world_without_experiments() {
        let root = Tag::Compound(vec![("LevelName".into(), Tag::String("W".into()))]);
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("level.dat");
        std::fs::write(&p, write_level_dat(9, "", &root)).unwrap();
        assert!(enable_beta_apis(&p).unwrap());
        assert!(beta_apis_on(&p).unwrap());
    }

    #[test]
    fn bad_files_are_refused() {
        assert!(read_level_dat(b"short").is_err());
        assert!(read_level_dat(&[10, 0, 0, 0, 3, 0, 0, 0, 8, 0, 0]).is_err());
        let mut bad = sample();
        bad.truncate(bad.len() - 5);
        assert!(read_level_dat(&bad).is_err());
    }
}
