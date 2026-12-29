//! Records which git commit this was built from, so builds on different computers can be
//! compared (`stitched_up_core::BUILD`).

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn main() {
    // Rebuild when the commit changes, and when any source changes (for the "modified" mark).
    for path in [
        "../../.git/HEAD",
        "../../.git/refs/heads",
        "../../.git/packed-refs",
        "../../.git/index",
        "..",
        "build.rs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let build = match git(&["rev-parse", "--short=8", "HEAD"]) {
        Some(hash) => {
            let date = git(&["log", "-1", "--format=%cd", "--date=short"]).unwrap_or_default();
            let modified = git(&["status", "--porcelain", "--untracked-files=no"])
                .is_some_and(|s| !s.is_empty());
            let modified = if modified { ", modified" } else { "" };
            format!("{version} ({hash} {date}{modified})")
        }
        None => format!("{version} (unknown commit)"),
    };
    println!("cargo:rustc-env=STITCHED_UP_BUILD={build}");
}
