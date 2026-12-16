//! Desktop editor for stitched-up.
//!
//! ```text
//! stitched-up-app [project.json] [--screenshot out.png] [--select N] [--view design|stitches|both]
//! ```
//! `--screenshot` renders a few frames, saves the window to a PNG and exits, which is how the
//! UI is checked without a person looking at it.

mod app;
mod canvas;
mod edit;
mod panels;
#[cfg(test)]
mod tests;
mod view;

use app::{App, Args, ViewMode};
use eframe::egui;

fn parse_args() -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match a.as_str() {
            "--screenshot" => args.screenshot = Some(value("--screenshot")?.into()),
            "--select" => {
                args.select = Some(
                    value("--select")?
                        .parse()
                        .map_err(|_| "--select needs a number")?,
                )
            }
            "--view" => {
                args.mode = Some(match value("--view")?.as_str() {
                    "design" => ViewMode::Design,
                    "stitches" => ViewMode::Stitches,
                    "both" => ViewMode::Both,
                    other => return Err(format!("unknown view {other:?}")),
                })
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => args.file = Some(a.into()),
        }
    }
    Ok(args)
}

fn main() -> eframe::Result {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([800.0, 500.0])
            .with_title("Stitched Up"),
        ..Default::default()
    };
    eframe::run_native(
        "stitched-up",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc, args)))),
    )
}
