//! The fonts installed on this computer, for the font list.

use eframe::egui::Context;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub type FontList = Arc<Vec<(String, PathBuf)>>;

/// Finds the fonts in the background the first time they are asked for.
#[derive(Default)]
pub struct Installed {
    found: Arc<Mutex<Option<FontList>>>,
    started: bool,
}

impl Installed {
    /// Every usable font by name, or `None` while still looking.
    pub fn list(&mut self, ctx: &Context) -> Option<FontList> {
        if !self.started {
            self.started = true;
            let (found, ctx) = (self.found.clone(), ctx.clone());
            std::thread::spawn(move || {
                let list = scan(&folders());
                *found.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(list));
                ctx.request_repaint();
            });
        }
        self.found.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn folders() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    if cfg!(windows) {
        let system = var("WINDIR").map(|d| d.join("Fonts"));
        let user = var("LOCALAPPDATA").map(|d| d.join("Microsoft/Windows/Fonts"));
        system.into_iter().chain(user).collect()
    } else {
        let user = var("HOME").map(|d| d.join(".local/share/fonts"));
        ["/usr/share/fonts", "/usr/local/share/fonts"]
            .into_iter()
            .map(PathBuf::from)
            .chain(user)
            .collect()
    }
}

/// The TrueType and OpenType fonts under `folders` that can be used, sorted by name.
pub fn scan(folders: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut todo: Vec<PathBuf> = folders.to_vec();
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            // `file_type` does not follow links, so a looping link can't trap us.
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(path);
            } else if let Some(name) = name_of(&path) {
                out.push((name, path));
            }
        }
    }
    out.sort_by_key(|(name, _)| name.to_lowercase());
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn name_of(path: &Path) -> Option<String> {
    let file = path.file_name()?.to_string_lossy();
    if !stitched_up_core::text::is_font_name(&file) {
        return None;
    }
    stitched_up_core::text::font_name(&std::fs::read(path).ok()?)
}
