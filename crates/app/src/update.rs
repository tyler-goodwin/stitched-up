//! Updating the program from this project's GitHub releases.
//!
//! A release is tagged `vX.Y.Z` and carries a zip of the exe signed with zipsign (see
//! `docs/releasing.md`). The check compares that version with this build's `Cargo.toml` version
//! only; the commit hash in the menu bar plays no part. Pre-releases (`v1.2.0-beta`) are never
//! offered. Checking and installing run on a worker thread, so the window never waits on the
//! network.

use semver::Version;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const REPO_OWNER: &str = "tyler-goodwin";
pub const REPO_NAME: &str = "stitched-up";
const BIN_NAME: &str = "stitched-up-app";

/// The ed25519 key that release zips are signed with. Its private half is not in the repository.
const VERIFYING_KEY: self_update::VerifyingKey = *include_bytes!("../assets/release-signing.pub");

/// Where releases come from. The real one is GitHub; tests use a stand-in.
pub trait Source: Send + Sync {
    /// The versions of every published release (tags with any leading `v` removed).
    fn versions(&self) -> Result<Vec<String>, String>;
    /// Download the release `version`, check its signature and replace the running exe.
    fn install(&self, version: &Version) -> Result<(), String>;
}

pub struct GitHub;

impl Source for GitHub {
    fn versions(&self) -> Result<Vec<String>, String> {
        let releases = self_update::backends::github::ReleaseList::configure()
            .repo_owner(REPO_OWNER)
            .repo_name(REPO_NAME)
            .build()
            .and_then(|l| l.fetch())
            .map_err(|e| format!("couldn't reach GitHub: {e}"))?;
        Ok(releases
            .all()
            .iter()
            .map(|r| r.version().to_string())
            .collect())
    }

    fn install(&self, version: &Version) -> Result<(), String> {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(BIN_NAME));
        self_update::backends::github::Update::configure()
            .repo_owner(REPO_OWNER)
            .repo_name(REPO_NAME)
            .bin_name(BIN_NAME)
            .current_version(env!("CARGO_PKG_VERSION"))
            .release_tag(format!("v{version}"))
            .verifying_keys([VERIFYING_KEY])
            .check_install_path_writable(true)
            .unattended()
            .show_download_progress(false)
            .build()
            .and_then(|u| u.update())
            .map(|_| ())
            .map_err(|e| install_error(&e, &exe))
    }
}

/// What to tell the user when an update couldn't be installed.
fn install_error(e: &self_update::Error, exe: &std::path::Path) -> String {
    let folder = exe
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| exe.display().to_string());
    match e {
        self_update::Error::InstallPathNotWritable { .. } => format!(
            "The update was not installed: this account can't change files in {folder}. \
             Move the program to a folder you own (your Desktop or Documents, say) and update \
             again, or download the zip from the releases page and replace the program by hand."
        ),
        self_update::Error::Signature(_) | self_update::Error::NoSignatures(_) => {
            "The update was not installed: the download isn't signed with this program's key, \
             so it can't be trusted."
                .into()
        }
        self_update::Error::Io(io) if io.kind() == std::io::ErrorKind::PermissionDenied => format!(
            "The update was not installed: Windows refused to replace {} ({io}). Move the \
             program to a folder you own and update again, or replace it by hand.",
            exe.display()
        ),
        e => format!("The update was not installed: {e}"),
    }
}

/// The newest stable release newer than `current`, from a list of release versions. Versions
/// that aren't semver, and pre-releases, are skipped.
pub fn newer_release(versions: &[String], current: &Version) -> Option<Version> {
    versions
        .iter()
        .filter_map(|v| Version::parse(v.trim().trim_start_matches('v')).ok())
        .filter(|v| v.pre.is_empty() && v > current)
        .max()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    UpToDate,
    Available(Version),
    Installing(Version),
    /// The new exe is in place; it runs from the next start.
    Installed(Version),
    CheckFailed(String),
    InstallFailed(String),
}

pub struct Updater {
    source: Arc<dyn Source>,
    status: Arc<Mutex<Status>>,
    pub current: Version,
    /// Work on a thread. Tests run inline so a frame sees the result.
    background: bool,
    /// The user asked for this check, so "up to date" and failures are worth saying.
    pub manual: bool,
    /// The user closed the dialog; it stays closed until something new happens.
    pub dismissed: bool,
}

impl Updater {
    pub fn new(source: Arc<dyn Source>, background: bool) -> Updater {
        Updater {
            source,
            status: Arc::new(Mutex::new(Status::Idle)),
            current: Version::parse(env!("CARGO_PKG_VERSION"))
                .expect("the crate version is semver"),
            background,
            manual: false,
            dismissed: false,
        }
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or(Status::Idle)
    }

    fn busy(&self) -> bool {
        matches!(self.status(), Status::Checking | Status::Installing(_))
    }

    fn run(&self, job: impl FnOnce() -> Status + Send + 'static) {
        let status = self.status.clone();
        let work = move || {
            let done = job();
            if let Ok(mut s) = status.lock() {
                *s = done;
            }
        };
        if self.background {
            std::thread::spawn(work);
        } else {
            work();
        }
    }

    fn set(&self, s: Status) {
        if let Ok(mut st) = self.status.lock() {
            *st = s;
        }
    }

    /// Look for a newer release. `manual` is a check the user asked for.
    pub fn check(&mut self, manual: bool) {
        if self.busy() || matches!(self.status(), Status::Installed(_)) {
            self.dismissed = false;
            return;
        }
        self.manual = manual;
        self.dismissed = false;
        self.set(Status::Checking);
        let (source, current) = (self.source.clone(), self.current.clone());
        self.run(move || match source.versions() {
            Ok(v) => match newer_release(&v, &current) {
                Some(new) => Status::Available(new),
                None => Status::UpToDate,
            },
            Err(e) => Status::CheckFailed(e),
        });
    }

    /// Download and install the release that the last check found.
    pub fn install(&mut self) {
        let Status::Available(version) = self.status() else {
            return;
        };
        self.dismissed = false;
        self.set(Status::Installing(version.clone()));
        let source = self.source.clone();
        self.run(move || match source.install(&version) {
            Ok(()) => Status::Installed(version),
            Err(e) => Status::InstallFailed(e),
        });
    }

    /// Whether the dialog has something to show.
    pub fn wants_dialog(&self) -> bool {
        if self.dismissed {
            return false;
        }
        match self.status() {
            Status::Idle | Status::Checking => self.manual && self.status() == Status::Checking,
            Status::UpToDate | Status::CheckFailed(_) => self.manual,
            _ => true,
        }
    }
}

/// The page of release `version` on GitHub.
pub fn release_page(version: &Version) -> String {
    format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases/tag/v{version}")
}

/// Start the installed exe again, opening `file`, and end this process.
pub fn restart(file: Option<&std::path::Path>) -> String {
    match self_update::restart::restart_with(file.into_iter().map(|p| p.as_os_str())) {
        Ok(never) => match never {},
        Err(e) => format!("Couldn't restart the program ({e}). Close it and start it again."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn only_newer_stable_releases_are_offered() {
        let tags: Vec<String> = [
            "0.1.0",
            "v0.3.0",
            "0.2.5",
            "0.4.0-beta.1",
            "nightly",
            "1.0.0-rc1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(newer_release(&tags, &v("0.1.0")), Some(v("0.3.0")));
        assert_eq!(newer_release(&tags, &v("0.3.0")), None);
        assert_eq!(newer_release(&tags, &v("0.9.0")), None);
        assert_eq!(newer_release(&[], &v("0.1.0")), None);
    }

    #[test]
    fn the_key_is_a_real_ed25519_key() {
        assert_eq!(VERIFYING_KEY.len(), 32);
        assert!(VERIFYING_KEY.iter().any(|&b| b != 0));
    }

    #[test]
    fn a_folder_that_needs_admin_rights_gets_a_clear_message() {
        let e = self_update::Error::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        let m = install_error(
            &e,
            std::path::Path::new(r"C:\Program Files\Stitched Up\stitched-up-app.exe"),
        );
        assert!(
            m.contains(r"C:\Program Files\Stitched Up") && m.contains("not installed"),
            "{m}"
        );
    }
}
