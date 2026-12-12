//! Editor-local configuration: recent files and the palette library.
//!
//! Lives under `$XDG_CONFIG_HOME/voxpad` (or `~/.config/voxpad`); never part of
//! a project or pack file. Written atomically like every other file.

use crate::io_util::{atomic_write, fnv1a64};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const RECENT_CAP: usize = 10;
pub const RECENT_FILE: &str = "recent.ron";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentFiles {
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub palettes: Vec<String>,
}

pub fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("voxpad"));
        }
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config").join("voxpad"))
}

pub fn palettes_dir() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("palettes"))
}

pub fn ensure_palettes_dir() -> Option<PathBuf> {
    let dir = palettes_dir()?;
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

pub fn load_recent() -> RecentFiles {
    let Some(dir) = config_dir() else {
        return RecentFiles::default();
    };
    let Ok(text) = fs::read_to_string(dir.join(RECENT_FILE)) else {
        return RecentFiles::default();
    };
    let mut recent: RecentFiles = ron::from_str(&text).unwrap_or_default();
    recent.projects.truncate(RECENT_CAP);
    recent.palettes.truncate(RECENT_CAP);
    recent
}

pub fn save_recent(recent: &RecentFiles) -> bool {
    let Some(dir) = config_dir() else {
        return false;
    };
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let Ok(text) = ron::ser::to_string_pretty(recent, ron::ser::PrettyConfig::default()) else {
        return false;
    };
    atomic_write(&dir.join(RECENT_FILE), text.as_bytes()).is_ok()
}

/// Move `path` to the front of `list`, deduplicating and capping the list.
pub fn note_recent(list: &mut Vec<String>, path: &Path) {
    let entry = path.to_string_lossy().into_owned();
    list.retain(|item| item != &entry);
    list.insert(0, entry);
    list.truncate(RECENT_CAP);
}

/// Every `.json` palette in the library, sorted by file name.
pub fn palettes_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(reader) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = reader
        .flatten()
        .filter(|entry| entry.file_type().map(|kind| kind.is_file()).unwrap_or(false))
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect();
    out.sort_by(|a, b| {
        a.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .cmp(&b.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
    });
    out
}

pub fn palette_library() -> Vec<PathBuf> {
    palettes_dir()
        .map(|dir| palettes_in(&dir))
        .unwrap_or_default()
}

/// Copy `source` into `dir` unless it already lives there. Same names with
/// identical bytes share the existing copy; different bytes get a content-hash
/// suffix so two palettes never silently clobber each other.
pub fn copy_into_library(dir: &Path, source: &Path) -> Option<PathBuf> {
    let source_canon = fs::canonicalize(source).ok()?;
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if source_canon.parent() == Some(dir_canon.as_path()) {
        return Some(source_canon);
    }
    let bytes = fs::read(source).ok()?;
    fs::create_dir_all(dir).ok()?;
    let name = source.file_name()?.to_string_lossy().into_owned();
    let dest = dir.join(&name);
    if dest.exists() {
        if fs::read(&dest).ok().as_deref() == Some(bytes.as_slice()) {
            return Some(dest);
        }
        let stem = source
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "palette".to_owned());
        let hash = fnv1a64(&bytes);
        let mut dest = dir.join(format!("{stem}-{hash:08x}.json"));
        let mut suffix = 2u32;
        while dest.exists() && fs::read(&dest).ok().as_deref() != Some(bytes.as_slice()) {
            dest = dir.join(format!("{stem}-{hash:08x}-{suffix}.json"));
            suffix += 1;
        }
        if !dest.exists() && atomic_write(&dest, &bytes).is_err() {
            return None;
        }
        return Some(dest);
    }
    atomic_write(&dest, &bytes).ok()?;
    Some(dest)
}

pub fn ensure_library_copy(source: &Path) -> Option<PathBuf> {
    let dir = ensure_palettes_dir()?;
    copy_into_library(&dir, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_list_dedups_and_caps() {
        let mut list = Vec::new();
        for index in 0..(RECENT_CAP + 5) {
            note_recent(&mut list, Path::new(&format!("/tmp/p{index}.voxpad")));
        }
        assert_eq!(list.len(), RECENT_CAP);
        assert_eq!(list[0], format!("/tmp/p{}.voxpad", RECENT_CAP + 4));
        note_recent(&mut list, Path::new("/tmp/p6.voxpad"));
        assert_eq!(list[0], "/tmp/p6.voxpad");
        assert_eq!(list.iter().filter(|item| *item == "/tmp/p6.voxpad").count(), 1);
    }

    #[test]
    fn library_copy_shares_identical_bytes_and_separates_different_ones() {
        let dir = std::env::temp_dir().join(format!("voxpad-config-{}", std::process::id()));
        let src_dir = dir.join("src");
        let lib_dir = dir.join("lib");
        fs::create_dir_all(&src_dir).unwrap();
        let a = src_dir.join("palette.json");
        fs::write(&a, b"one").unwrap();
        let first = copy_into_library(&lib_dir, &a).unwrap();
        assert_eq!(first.file_name().unwrap(), "palette.json");
        assert_eq!(fs::read(&first).unwrap(), b"one");
        // Same source again: same copy.
        assert_eq!(copy_into_library(&lib_dir, &a).unwrap(), first);
        // Different bytes under the same name: a hash-suffixed copy.
        fs::write(&a, b"two").unwrap();
        let second = copy_into_library(&lib_dir, &a).unwrap();
        assert_ne!(second, first);
        assert!(second.file_name().unwrap().to_string_lossy().contains("palette-"));
        assert_eq!(fs::read(&second).unwrap(), b"two");
        // Already in the library: no third copy.
        assert_eq!(copy_into_library(&lib_dir, &second).unwrap(), second);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn palette_library_lists_sorted_json_files_only() {
        let dir = std::env::temp_dir().join(format!("voxpad-palettes-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("b.json"), b"{}").unwrap();
        fs::write(dir.join("a.json"), b"{}").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        let list = palettes_in(&dir);
        let names: Vec<String> = list
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.json", "b.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
