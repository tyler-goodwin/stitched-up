//! Desktop editor for stitched-up.
//!
//! ```text
//! stitched-up-app [project.json|.stitched] [--select N[,N...]] [--view design|stitches|both]
//!                  [--render out.png [--size WxH]]
//! ```
//! `--render` paints the UI to a PNG with a software rasterizer and exits. It never opens a
//! window, so it is safe to run from scripts and agent sessions.

// A windowed program: without this Windows opens a console next to the editor. Output of
// `--render` still reaches a pipe or file, just not an interactive console.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod canvas;
mod compiler;
mod edit;
mod fonts;
mod headless;
mod panels;
mod persist;
mod refs;
mod tess;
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
            "--render" => args.render = Some(value("--render")?.into()),
            "--size" => {
                let v = value("--size")?;
                let parse = |s: &str| {
                    s.parse::<usize>()
                        .ok()
                        .filter(|&n| (100..=8000).contains(&n))
                };
                args.size = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((parse(w)?, parse(h)?)))
                    .map(Some)
                    .ok_or("--size needs WIDTHxHEIGHT, e.g. 1360x860")?;
            }
            "--select" => {
                args.select = value("--select")?
                    .split(',')
                    .map(|n| n.trim().parse())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "--select needs numbers, e.g. 1 or 0,2")?;
            }
            "--view" => {
                args.mode = Some(match value("--view")?.as_str() {
                    "design" => ViewMode::Design,
                    "stitches" => ViewMode::Stitches,
                    "both" => ViewMode::Both,
                    other => return Err(format!("unknown view {other:?}")),
                })
            }
            "--stitch" => {
                args.stitch = Some(
                    value("--stitch")?
                        .parse()
                        .map_err(|_| "--stitch needs a number")?,
                );
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => args.file = Some(a.into()),
        }
    }
    Ok(args)
}

/// The icon of the window and the taskbar.
fn icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .map(|i| i.into_rgba8())
        .unwrap_or_default();
    egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

fn main() -> eframe::Result {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    if let Some(out) = args.render.clone() {
        let (w, h) = args.size.unwrap_or((1360, 860));
        let mut app = App::from_args(args);
        match headless::render_to_png(&mut app, w, h, &out) {
            Ok(()) => {
                println!("wrote {}", out.display());
                return Ok(());
            }
            Err(e) => {
                eprintln!("render failed: {e}");
                std::process::exit(1);
            }
        }
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([800.0, 500.0])
            .with_title("Stitched Up")
            .with_icon(icon()),
        ..Default::default()
    };
    eframe::run_native(
        "stitched-up",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc, args)))),
    )
}
