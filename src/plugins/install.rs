//! Putting a plugin folder on disk: unpacking a downloaded zip, copying the
//! starter set, and swapping a folder in without ever leaving a half one.
//!
//! Everything is unpacked into a hidden staging folder beside the plugins,
//! checked, and only then renamed into place. A failure at any point removes
//! the staging folder and leaves what was installed untouched.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest, Sha256};

use super::manifest::{Manifest, valid_id};

pub const MANIFEST_FILE: &str = "plugin.toml";
/// Largest download accepted.
pub const MAX_ZIP_BYTES: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DEPTH: usize = 8;
const MAX_COMPONENT_BYTES: usize = 128;
const STAGING: &str = ".install-";
const BACKUP: &str = ".old-";
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

static NEXT: AtomicUsize = AtomicUsize::new(0);

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

/// What the catalog promises about a download.
pub struct Expected<'a> {
    pub id: &'a str,
    pub version: &'a str,
    pub sha256: &'a str,
}

fn unique(dir: &Path, prefix: &str, id: &str) -> PathBuf {
    dir.join(format!(
        "{prefix}{id}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Removes its folder unless told to keep it.
struct Staging {
    path: PathBuf,
    keep: bool,
}

impl Staging {
    fn new(dir: &Path, id: &str) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        let path = unique(dir, STAGING, id);
        std::fs::create_dir(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(Self { path, keep: false })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Checks one path inside an archive: relative, `/`-separated, no `.` or
/// `..`, nothing Windows would treat specially (drive letters, streams,
/// device names, trailing dots or spaces).
fn safe_components(name: &str) -> Result<Vec<&str>, String> {
    let bad = || format!("unsafe path {name:?} in the plugin archive");
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    if trimmed.is_empty() || trimmed.starts_with('/') {
        return Err(bad());
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() > MAX_DEPTH {
        return Err(bad());
    }
    for part in &parts {
        let stem = part.split('.').next().unwrap_or("").to_ascii_lowercase();
        let unsafe_part = part.is_empty()
            || *part == "."
            || *part == ".."
            || part.len() > MAX_COMPONENT_BYTES
            || part.ends_with(['.', ' '])
            || part.chars().any(|c| {
                c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
            || RESERVED.contains(&stem.as_str());
        if unsafe_part {
            return Err(bad());
        }
    }
    Ok(parts)
}

fn write_limited(path: &Path, reader: &mut dyn Read, limit: u64) -> Result<u64, String> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let written = std::io::copy(&mut reader.take(limit + 1), &mut file)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if written > limit {
        return Err("a file in the plugin archive is too large".to_owned());
    }
    Ok(written)
}

fn unpack(bytes: &[u8], into: &Path) -> Result<(), String> {
    let invalid = |error: zip::result::ZipError| format!("not a valid plugin archive: {error}");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(invalid)?;
    if archive.len() > MAX_ENTRIES {
        return Err(format!(
            "the plugin archive has more than {MAX_ENTRIES} entries"
        ));
    }
    archive.validate_header_consistency().map_err(invalid)?;
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(invalid)?;
        if entry.is_symlink() {
            return Err("the plugin archive contains a link".to_owned());
        }
        if entry.encrypted() {
            return Err("the plugin archive is encrypted".to_owned());
        }
        let name = entry.name().map_err(invalid)?.into_owned();
        let parts = safe_components(&name)?;
        if !seen.insert(parts.join("/").to_ascii_lowercase()) {
            return Err(format!("duplicate path {name:?} in the plugin archive"));
        }
        let target = parts
            .iter()
            .fold(into.to_path_buf(), |path, part| path.join(part));
        if entry.is_dir() {
            std::fs::create_dir_all(&target)
                .map_err(|error| format!("{}: {error}", target.display()))?;
            continue;
        }
        if !entry.is_file() {
            return Err(format!(
                "{name:?} in the plugin archive is not a plain file"
            ));
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        let allowed = MAX_FILE_BYTES.min(MAX_TOTAL_BYTES - total);
        total += write_limited(&target, &mut entry, allowed)?;
    }
    Ok(())
}

/// The manifest of the folder at `dir`, with the checks a downloaded plugin
/// must pass: it parses, its entry file is there, and it is the plugin and
/// version that were asked for.
fn check_folder(dir: &Path, expected: &Expected) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST_FILE))
        .map_err(|_| format!("the plugin archive has no {MANIFEST_FILE} at its top level"))?;
    let manifest = Manifest::parse(&text).map_err(|error| format!("{MANIFEST_FILE}: {error}"))?;
    if manifest.id != expected.id {
        return Err(format!(
            "the archive holds plugin {:?}, not {:?}",
            manifest.id, expected.id
        ));
    }
    if manifest.version != expected.version {
        return Err(format!(
            "the archive holds version {}, the catalog lists {}",
            manifest.version, expected.version
        ));
    }
    let entry = dir.join(&manifest.entry);
    if !entry.is_file() || safe_components(&manifest.entry).is_err() {
        return Err(format!("entry file {:?} is missing", manifest.entry));
    }
    Ok(manifest)
}

/// Renames the staged folder to `dir/id`, keeping the old folder aside until
/// the new one is in place; on failure the old one is put back.
fn swap_in(staging: &mut Staging, dir: &Path, id: &str, replace: bool) -> Result<(), String> {
    let target = dir.join(id);
    let backup = unique(dir, BACKUP, id);
    let had_old = target.exists();
    if had_old && !replace {
        return Err(format!("a folder named {id} already exists"));
    }
    if had_old {
        std::fs::rename(&target, &backup)
            .map_err(|error| format!("could not replace the installed plugin: {error}"))?;
    }
    if let Err(error) = std::fs::rename(&staging.path, &target) {
        if had_old {
            let _ = std::fs::rename(&backup, &target);
        }
        return Err(format!("could not move the plugin into place: {error}"));
    }
    staging.keep = true;
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
    }
    Ok(())
}

/// Whether `dir` holds a folder whose name is `id` up to letter case (Windows
/// treats those as one folder), and whether one of them is spelled exactly
/// `id`.
fn existing(dir: &Path, id: &str) -> (bool, bool) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (false, false);
    };
    let mut any = false;
    let mut exact = false;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.eq_ignore_ascii_case(id) {
            any = true;
            exact |= name == id;
        }
    }
    (any, exact)
}

/// Installs the plugin in `bytes` as `dir/<id>`: the download must hash to
/// `expected.sha256` and hold exactly the plugin the catalog named. An
/// existing folder of that name (in any letter case) is replaced only when
/// `replace` is set, which is for updating the plugin installed from the
/// catalog; otherwise it is the owner's and is left alone.
pub fn install_zip(
    dir: &Path,
    expected: &Expected,
    bytes: &[u8],
    replace: bool,
) -> Result<Manifest, String> {
    if !valid_id(expected.id) {
        return Err(format!("invalid plugin id {:?}", expected.id));
    }
    let (any, exact) = existing(dir, expected.id);
    if any && !(replace && exact) {
        return Err(format!(
            "a folder named {} already exists in the plugins folder",
            expected.id
        ));
    }
    if bytes.len() > MAX_ZIP_BYTES {
        return Err("the download is too large".to_owned());
    }
    if !sha256_hex(bytes).eq_ignore_ascii_case(expected.sha256) {
        return Err("the download does not match the catalog's checksum".to_owned());
    }
    let mut staging = Staging::new(dir, expected.id)?;
    unpack(bytes, &staging.path)?;
    let manifest = check_folder(&staging.path, expected)?;
    swap_in(&mut staging, dir, expected.id, replace)?;
    Ok(manifest)
}

fn copy_tree(from: &Path, to: &Path, depth: usize, total: &mut u64) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("starter plugin is nested too deeply".to_owned());
    }
    let read = |error: std::io::Error| format!("{}: {error}", from.display());
    for entry in std::fs::read_dir(from).map_err(read)? {
        let entry = entry.map_err(read)?;
        let kind = entry.file_type().map_err(read)?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            std::fs::create_dir(&target)
                .map_err(|error| format!("{}: {error}", target.display()))?;
            copy_tree(&entry.path(), &target, depth + 1, total)?;
        } else if kind.is_file() {
            let mut source = std::fs::File::open(entry.path()).map_err(read)?;
            *total += write_limited(&target, &mut source, MAX_FILE_BYTES)?;
            if *total > MAX_TOTAL_BYTES {
                return Err("starter plugin is too large".to_owned());
            }
        }
    }
    Ok(())
}

/// Copies every plugin folder of `starter` that `plugins` does not have yet
/// and returns their ids, and whether every one that needed copying was. Links and anything but plain files and folders are
/// skipped; a folder that fails to copy is not left behind.
pub fn seed_starter(starter: &Path, plugins: &Path) -> (Vec<String>, bool) {
    let Ok(entries) = std::fs::read_dir(starter) else {
        return (Vec::new(), false);
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|id| valid_id(id))
        .collect();
    ids.sort();
    let mut copied = Vec::new();
    let mut complete = true;
    for id in ids {
        if plugins.join(&id).exists() || !starter.join(&id).join(MANIFEST_FILE).is_file() {
            continue;
        }
        let Ok(mut staging) = Staging::new(plugins, &id) else {
            complete = false;
            continue;
        };
        let mut total = 0;
        let copied_over = copy_tree(&starter.join(&id), &staging.path, 0, &mut total)
            .and_then(|()| swap_in(&mut staging, plugins, &id, false));
        match copied_over {
            Ok(()) => copied.push(id),
            Err(_) => complete = false,
        }
    }
    (copied, complete)
}

/// Tidies up after an install that was cut short: staging folders go, and a
/// plugin whose folder was moved aside but never replaced comes back.
pub fn recover(plugins: &Path) {
    let Ok(entries) = std::fs::read_dir(plugins) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with(STAGING) {
            let _ = std::fs::remove_dir_all(entry.path());
        } else if let Some(rest) = name.strip_prefix(BACKUP) {
            let id = rest.rsplitn(3, '-').nth(2).unwrap_or("");
            let target = plugins.join(id);
            if valid_id(id) && !target.exists() {
                let _ = std::fs::rename(entry.path(), target);
            } else {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
}
