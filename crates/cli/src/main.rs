use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use stitched_up_core::{Project, compile, preview};

#[derive(Parser)]
#[command(version, about = "Design JEF embroidery files for Janome machines")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compile a project (.json or .stitched) to a .jef file
    Build {
        input: PathBuf,
        /// Output path (default: the input with a .jef extension)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Also write an SVG preview of the stitches
        #[arg(long)]
        svg: Option<PathBuf>,
    },
    /// Print what is inside a .jef file
    Inspect { input: PathBuf },
    /// Convert an SVG drawing into a project (.stitched, or JSON if the output ends in .json)
    ImportSvg {
        input: PathBuf,
        /// Output path (default: the input with a .stitched extension)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Hoop to fit the artwork to
        #[arg(long, default_value = "110x110")]
        hoop: String,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Build { input, output, svg } => build(&input, output, svg),
        Command::Inspect { input } => inspect(&input),
        Command::ImportSvg {
            input,
            output,
            hoop,
        } => import_svg(&input, output, &hoop),
    }
}

fn build(input: &Path, output: Option<PathBuf>, svg: Option<PathBuf>) -> Result<()> {
    // A project is plain JSON or a single-file container (see `stitched_up_core::store`).
    let raw = std::fs::read(input).with_context(|| format!("reading {}", input.display()))?;
    let project = stitched_up_core::store::open(&raw)
        .with_context(|| format!("parsing {}", input.display()))?
        .project;
    let compiled = compile(&project)?;
    let bytes = compiled.to_jef(None)?;

    let output = output.unwrap_or_else(|| input.with_extension("jef"));
    std::fs::write(&output, &bytes).with_context(|| format!("writing {}", output.display()))?;
    if let Some(path) = svg {
        std::fs::write(&path, preview::svg(&compiled.design))
            .with_context(|| format!("writing {}", path.display()))?;
    }

    let s = &compiled.stats;
    println!(
        "wrote {} ({} bytes): {} stitches, {} jumps, {} trims, {} color changes, {:.1} x {:.1} mm",
        output.display(),
        bytes.len(),
        s.stitches,
        s.jumps,
        s.trims,
        s.color_changes,
        s.width_mm,
        s.height_mm
    );
    for w in &compiled.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn import_svg(input: &Path, output: Option<PathBuf>, hoop: &str) -> Result<()> {
    let svg =
        std::fs::read_to_string(input).with_context(|| format!("reading {}", input.display()))?;
    let mut project = Project::from_json(&format!(r#"{{"hoop":"{hoop}","objects":[]}}"#))
        .with_context(|| format!("unknown hoop '{hoop}'"))?;
    let (n, warnings) = stitched_up_core::svg::import_into(&mut project, &svg)
        .with_context(|| format!("importing {}", input.display()))?;
    // A project is a .stitched file; an explicit .json output writes plain JSON instead (for
    // hand-editing or scripts).
    let output = output.unwrap_or_else(|| input.with_extension("stitched"));
    let bytes = if output
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        project.to_json()?.into_bytes()
    } else {
        stitched_up_core::store::write(&stitched_up_core::store::Container {
            project,
            assets: Default::default(),
        })?
    };
    stitched_up_core::store::save_atomic(&output, &bytes)
        .with_context(|| format!("writing {}", output.display()))?;
    println!("wrote {} ({n} objects)", output.display());
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn inspect(input: &Path) -> Result<()> {
    let bytes = std::fs::read(input).with_context(|| format!("reading {}", input.display()))?;
    let file = jef::read(&bytes)?;
    let d = &file.design;
    println!("date:    {}", file.date);
    match file.hoop() {
        Some(h) => println!("hoop:    {:?}", h),
        None => println!("hoop:    unknown code {}", file.hoop_code),
    }
    if let Some((x0, y0, x1, y1)) = d.bounds() {
        println!(
            "size:    {:.1} x {:.1} mm",
            (x1 - x0) as f64 / 10.0,
            (y1 - y0) as f64 / 10.0
        );
    }
    println!(
        "stitches {}, color changes {}",
        d.stitch_count(),
        d.color_changes()
    );
    for (i, &t) in d.threads.iter().enumerate() {
        match jef::palette::color(t) {
            Some(c) => println!("thread {}: {} ({}) #{:06x}", i + 1, c.name, c.code, c.rgb),
            None => println!("thread {}: stop", i + 1),
        }
    }
    Ok(())
}
