//! The single-file project container: a zip holding `project.json` and `assets/<hash>.<ext>`.
//!
//! Every project is saved as one of these (a `.stitched` file), since plain JSON can't carry
//! binary assets (reference JEF files, images). [`open`] also reads plain project JSON, sniffing
//! the zip signature, so hand-written `.json` projects and older saves keep working. Only what this module writes is read back: entries
//! are stored (not compressed; assets are PNG/JEF already and the JSON is small), sizes stay under
//! 4 GiB, and there is no zip64, encryption or multi-disk support.
//!
//! [`save_atomic`] writes a temporary file beside the target, flushes it to disk and renames it
//! over the target, so a crash leaves either the old file or the new one, never a mix. (It
//! uses `std::fs::rename`, which replaces an existing file on Windows; `ReplaceFileW` would add
//! backup-file semantics we don't need.)

use crate::{Error, Project};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

const PROJECT_NAME: &str = "project.json";
const ASSET_DIR: &str = "assets/";
const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const END_SIG: u32 = 0x0605_4b50;
/// A fixed DOS date (1980-01-01) so identical content gives identical bytes.
const DOS_DATE: u16 = 0x0021;

/// A project plus the binary files it refers to, keyed by asset name (`assets/<hash>.<ext>`).
#[derive(Debug, Clone, PartialEq)]
pub struct Container {
    pub project: Project,
    pub assets: BTreeMap<String, Vec<u8>>,
}

/// Whether `bytes` start like a zip file (a container) rather than JSON text.
pub fn is_container(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Read a project file of either kind: a container, or plain project JSON (no assets).
///
/// Fonts in the container become available to text (see [`crate::text::register_font`]).
pub fn open(bytes: &[u8]) -> Result<Container, Error> {
    if is_container(bytes) {
        let c = read(bytes)?;
        for (name, bytes) in &c.assets {
            if crate::text::is_font_name(name) {
                crate::text::register_font(name, bytes);
            }
        }
        return Ok(c);
    }
    let text =
        std::str::from_utf8(bytes).map_err(|_| Error::Invalid("not a project file".into()))?;
    Ok(Container {
        project: Project::from_json(text)?,
        assets: BTreeMap::new(),
    })
}

/// The name under which `bytes` are stored: a content hash plus the extension (lowercased, no
/// dot), so equal files share one entry.
pub fn asset_name(bytes: &[u8], ext: &str) -> String {
    let (a, b) = hash128(bytes);
    let ext: String = ext
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    format!("{ASSET_DIR}{a:016x}{b:016x}.{ext}")
}

/// Two 64-bit FNV-1a hashes with different bases, plus the length mixed in: enough to tell
/// files apart inside one project (this is not a security hash).
fn hash128(bytes: &[u8]) -> (u64, u64) {
    let (mut a, mut b) = (0xcbf2_9ce4_8422_2325u64, 0x8422_2325_cbf2_9ce4u64);
    for &x in bytes {
        a = (a ^ u64::from(x)).wrapping_mul(0x0000_0100_0000_01b3);
        b = (b ^ u64::from(x).rotate_left(5)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    (a, b ^ (bytes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *slot = c;
        }
        t
    });
    !data.iter().fold(!0u32, |c, &b| {
        table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8)
    })
}

/// Serialize a container as zip bytes.
pub fn write(c: &Container) -> Result<Vec<u8>, Error> {
    let json = c.project.to_json()?;
    let mut entries: Vec<(&str, &[u8])> = vec![(PROJECT_NAME, json.as_bytes())];
    for (name, data) in &c.assets {
        if !name.starts_with(ASSET_DIR) || name.contains("..") {
            return Err(Error::Invalid(format!("bad asset name {name:?}")));
        }
        entries.push((name, data));
    }
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in &entries {
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let crc = crc32(data);
        let name_len = name.len() as u16;
        // Local header.
        out.extend_from_slice(&LOCAL_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&DOS_DATE.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra length
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // Central directory entry.
        central.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by
        central.extend_from_slice(&20u16.to_le_bytes()); // needed
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&DOS_DATE.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let dir_offset = u32::try_from(out.len()).map_err(|_| too_big())?;
    let dir_size = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    out.extend_from_slice(&END_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&dir_size.to_le_bytes());
    out.extend_from_slice(&dir_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

fn too_big() -> Error {
    Error::Invalid("project is too large for the container format (4 GiB)".into())
}

fn bad(what: &str) -> Error {
    Error::Invalid(format!("damaged project container: {what}"))
}

fn u16_at(b: &[u8], at: usize) -> Result<u16, Error> {
    b.get(at..at + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
        .ok_or_else(|| bad("truncated"))
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, Error> {
    b.get(at..at + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .ok_or_else(|| bad("truncated"))
}

/// Parse a container. Every entry's CRC is checked.
pub fn read(bytes: &[u8]) -> Result<Container, Error> {
    // The end-of-central-directory record is in the last 22 + 65535 bytes.
    let from = bytes.len().saturating_sub(22 + 65535);
    let end = (from..bytes.len().saturating_sub(21))
        .rev()
        .find(|&i| u32_at(bytes, i).is_ok_and(|s| s == END_SIG))
        .ok_or_else(|| bad("no directory (is the file cut short?)"))?;
    let count = usize::from(u16_at(bytes, end + 10)?);
    let dir_size = u32_at(bytes, end + 12)? as usize;
    let dir_offset = u32_at(bytes, end + 16)? as usize;
    if dir_offset.checked_add(dir_size).is_none_or(|e| e > end) {
        return Err(bad("directory out of range"));
    }
    let mut at = dir_offset;
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for _ in 0..count {
        if u32_at(bytes, at)? != CENTRAL_SIG {
            return Err(bad("bad directory entry"));
        }
        let method = u16_at(bytes, at + 10)?;
        let crc = u32_at(bytes, at + 16)?;
        let size = u32_at(bytes, at + 24)? as usize;
        let name_len = usize::from(u16_at(bytes, at + 28)?);
        let extra_len = usize::from(u16_at(bytes, at + 30)?);
        let comment_len = usize::from(u16_at(bytes, at + 32)?);
        let local = u32_at(bytes, at + 42)? as usize;
        let name = bytes
            .get(at + 46..at + 46 + name_len)
            .ok_or_else(|| bad("truncated name"))?;
        let name = String::from_utf8(name.to_vec()).map_err(|_| bad("bad name"))?;
        at += 46 + name_len + extra_len + comment_len;
        if method != 0 {
            return Err(Error::Invalid(format!(
                "{name} is compressed; only containers saved by stitched-up can be opened"
            )));
        }
        if u32_at(bytes, local)? != LOCAL_SIG {
            return Err(bad("bad entry header"));
        }
        let (n, e) = (
            usize::from(u16_at(bytes, local + 26)?),
            usize::from(u16_at(bytes, local + 28)?),
        );
        let start = local + 30 + n + e;
        let data = bytes
            .get(start..start + size)
            .ok_or_else(|| bad("entry cut short"))?;
        if crc32(data) != crc {
            return Err(bad(&format!("{name} fails its checksum")));
        }
        files.insert(name, data.to_vec());
    }
    let json = files
        .remove(PROJECT_NAME)
        .ok_or_else(|| bad("no project.json"))?;
    let json = String::from_utf8(json).map_err(|_| bad("project.json is not text"))?;
    let project = Project::from_json(&json)?;
    let assets = files
        .into_iter()
        .filter(|(n, _)| n.starts_with(ASSET_DIR) && !n.contains(".."))
        .collect();
    Ok(Container { project, assets })
}

/// Write `bytes` to `path` so that a crash leaves the old file or the new one, never a mix:
/// write and flush a temporary file next to it, then rename it over the target.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name in the path")
    })?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = match dir {
        Some(d) => d.join(&tmp_name),
        None => tmp_name.into(),
    };
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Container {
        let project = Project::from_json(
            r##"{"name":"box","objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"fill"},"color":"#000000"}]}"##,
        )
        .unwrap();
        let mut assets = BTreeMap::new();
        for data in [&b"first asset"[..], &[0u8, 1, 2, 255, 254][..]] {
            assets.insert(asset_name(data, "bin"), data.to_vec());
        }
        Container { project, assets }
    }

    #[test]
    fn a_container_round_trips_and_is_recognized() {
        let c = sample();
        let bytes = write(&c).unwrap();
        assert!(is_container(&bytes));
        assert_eq!(read(&bytes).unwrap(), c);
        assert_eq!(open(&bytes).unwrap(), c);
        // The same content always gives the same bytes.
        assert_eq!(write(&c).unwrap(), bytes);
    }

    #[test]
    fn plain_json_still_opens() {
        let json = sample().project.to_json().unwrap();
        let opened = open(json.as_bytes()).unwrap();
        assert!(opened.assets.is_empty());
        assert_eq!(opened.project, sample().project);
        assert!(open(b"\xff\xfe not json").is_err());
    }

    #[test]
    fn equal_files_share_a_name_and_names_are_safe() {
        assert_eq!(asset_name(b"abc", "PNG"), asset_name(b"abc", ".png"));
        assert_ne!(asset_name(b"abc", "png"), asset_name(b"abd", "png"));
        assert!(asset_name(b"abc", "png").starts_with("assets/"));
        assert!(asset_name(b"abc", "p/../n").ends_with(".pn"));
        let mut c = sample();
        c.assets.insert("../evil".into(), vec![1]);
        assert!(write(&c).is_err());
    }

    #[test]
    fn damage_is_detected_at_every_truncation_and_for_flipped_bits() {
        let bytes = write(&sample()).unwrap();
        // Cutting the file anywhere never yields a project that differs from the original: it
        // either fails or (only when nothing was lost) reads back the same thing.
        for len in 0..bytes.len() {
            if let Ok(c) = read(&bytes[..len]) {
                assert_eq!(c, sample(), "a cut at {len} gave a different project");
            }
        }
        // Flipping any single bit inside an entry's data is caught by the checksums.
        let data_start = 30 + PROJECT_NAME.len();
        for byte in [data_start, data_start + 10, bytes.len() / 2] {
            for bit in 0..8 {
                let mut broken = bytes.clone();
                broken[byte] ^= 1 << bit;
                if let Ok(c) = read(&broken) {
                    assert_eq!(c, sample(), "flip of bit {bit} at {byte} went unnoticed");
                }
            }
        }
        // A deflate-compressed entry is refused with a clear message.
        let mut deflated = bytes.clone();
        let central = deflated
            .windows(4)
            .position(|w| w == CENTRAL_SIG.to_le_bytes())
            .unwrap();
        deflated[central + 10] = 8;
        let err = read(&deflated).unwrap_err().to_string();
        assert!(err.contains("compressed"), "{err}");
    }

    #[test]
    fn atomic_save_replaces_the_file_and_leaves_no_temporary_behind() {
        let dir = std::env::temp_dir().join(format!("stitched-up-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("design.stitched");
        save_atomic(&path, b"old contents").unwrap();
        save_atomic(&path, b"new contents").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new contents");
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        // Saving into a missing folder fails cleanly and creates nothing.
        assert!(save_atomic(&dir.join("nope/x.stitched"), b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
