//! Things the app remembers between runs: the recent-files list and an autosave of unsaved work.
//!
//! Everything lives in one config directory. The app only touches it when a `Store` has been
//! attached (the real window does; `--render` and the tests don't, unless a test points one at
//! a scratch directory), so running tests never writes to a user's real config.

use std::io;
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 8;

/// The per-user config directory, or `None` if the platform gives us nowhere to put it.
/// `STITCHED_UP_CONFIG_DIR` overrides it.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("STITCHED_UP_CONFIG_DIR") {
        return Some(PathBuf::from(d));
    }
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("stitched-up"))
}

/// Move `path` to the front of `list`, dropping any earlier copy and anything past the cap.
pub fn push_recent(list: &mut Vec<PathBuf>, path: PathBuf) {
    list.retain(|p| p != &path);
    list.insert(0, path);
    list.truncate(MAX_RECENT);
}

#[derive(Clone, Debug)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    fn recent_file(&self) -> PathBuf {
        self.dir.join("recent.txt")
    }
    fn autosave_file(&self) -> PathBuf {
        self.dir.join("autosave.stitched")
    }
    /// Where versions before the container format left their autosave.
    fn legacy_autosave_file(&self) -> PathBuf {
        self.dir.join("autosave.json")
    }
    fn autosave_meta(&self) -> PathBuf {
        self.dir.join("autosave.path")
    }

    /// The recent files, newest first. Files that no longer exist are dropped.
    pub fn load_recent(&self) -> Vec<PathBuf> {
        std::fs::read_to_string(self.recent_file())
            .map(|s| {
                s.lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(PathBuf::from)
                    .filter(|p| p.exists())
                    .take(MAX_RECENT)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn save_recent(&self, list: &[PathBuf]) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
        std::fs::write(self.recent_file(), text)
    }

    /// Save the unsaved project (its file bytes: JSON or a container) and the file it came from.
    pub fn write_autosave(&self, bytes: &[u8], origin: Option<&Path>) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        // Write the project last: its presence is what marks an autosave as complete.
        std::fs::write(
            self.autosave_meta(),
            origin.map(|p| p.display().to_string()).unwrap_or_default(),
        )?;
        let tmp = self.dir.join("autosave.stitched.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, self.autosave_file())?;
        let _ = std::fs::remove_file(self.legacy_autosave_file());
        Ok(())
    }

    /// A leftover autosave: the project file's bytes and the file it was opened from.
    pub fn read_autosave(&self) -> Option<(Vec<u8>, Option<PathBuf>)> {
        let json = std::fs::read(self.autosave_file())
            .or_else(|_| std::fs::read(self.legacy_autosave_file()))
            .ok()?;
        let origin = std::fs::read_to_string(self.autosave_meta())
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        Some((json, origin))
    }

    fn prefs_file(&self) -> PathBuf {
        self.dir.join("settings.txt")
    }

    /// Check for a newer release at startup (on unless turned off).
    pub fn load_check_updates(&self) -> bool {
        std::fs::read_to_string(self.prefs_file())
            .map(|s| !s.lines().any(|l| l.trim() == "check_updates=false"))
            .unwrap_or(true)
    }

    pub fn save_check_updates(&self, on: bool) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.prefs_file(), format!("check_updates={on}\n"))
    }

    pub fn clear_autosave(&self) {
        let _ = std::fs::remove_file(self.autosave_file());
        let _ = std::fs::remove_file(self.legacy_autosave_file());
        let _ = std::fs::remove_file(self.autosave_meta());
    }
}

#[cfg(test)]
/// A fresh scratch directory under the system temp dir.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("stitched-up-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_list_is_most_recent_first_deduplicated_and_capped() {
        let mut list = Vec::new();
        for i in 0..12 {
            push_recent(&mut list, PathBuf::from(format!("f{i}.json")));
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], PathBuf::from("f11.json"));
        push_recent(&mut list, PathBuf::from("f8.json"));
        assert_eq!(list[0], PathBuf::from("f8.json"));
        assert_eq!(
            list.iter().filter(|p| p.as_os_str() == "f8.json").count(),
            1
        );
        assert_eq!(list.len(), MAX_RECENT);
    }

    #[test]
    fn recent_files_round_trip_and_forget_deleted_files() {
        let dir = scratch("recent");
        let store = Store::new(dir.clone());
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.json"), dir.join("b.json"));
        std::fs::write(&a, "{}").unwrap();
        std::fs::write(&b, "{}").unwrap();
        store.save_recent(&[b.clone(), a.clone()]).unwrap();
        assert_eq!(store.load_recent(), vec![b.clone(), a.clone()]);
        std::fs::remove_file(&b).unwrap();
        assert_eq!(
            store.load_recent(),
            vec![a],
            "a deleted file drops off the list"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_update_check_is_on_until_turned_off() {
        let dir = scratch("prefs");
        let store = Store::new(dir.clone());
        assert!(store.load_check_updates());
        store.save_check_updates(false).unwrap();
        assert!(!store.load_check_updates());
        store.save_check_updates(true).unwrap();
        assert!(store.load_check_updates());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn autosave_round_trips_and_clears() {
        let dir = scratch("autosave");
        let store = Store::new(dir.clone());
        assert!(store.read_autosave().is_none());
        store
            .write_autosave(b"{\"objects\":[]}", Some(Path::new("C:/x/design.json")))
            .unwrap();
        let (json, origin) = store.read_autosave().unwrap();
        assert_eq!(json, b"{\"objects\":[]}");
        assert_eq!(origin, Some(PathBuf::from("C:/x/design.json")));
        store.write_autosave(b"{}", None).unwrap();
        assert_eq!(
            store.read_autosave().unwrap().1,
            None,
            "an unsaved new design has no origin"
        );
        store.clear_autosave();
        assert!(store.read_autosave().is_none());
        store.clear_autosave(); // clearing twice is fine
        // An autosave left by an older version (plain autosave.json) is still found.
        std::fs::write(dir.join("autosave.json"), "{}").unwrap();
        assert_eq!(store.read_autosave().unwrap().0, b"{}");
        store.clear_autosave();
        assert!(store.read_autosave().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
