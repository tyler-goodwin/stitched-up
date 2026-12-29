//! Turns stitch runs into a machine-level [`jef::Design`].

use crate::generate::{Block, Pt, plan_with_notes};
use crate::model::{Geometry, RunStyle, Settings, StitchSpec};
use crate::{Error, Project};
use jef::{Design, Op};

#[derive(Debug, Clone)]
pub struct Stats {
    pub stitches: usize,
    pub jumps: usize,
    pub trims: usize,
    pub color_changes: usize,
    pub width_mm: f64,
    pub height_mm: f64,
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub design: Design,
    pub hoop: jef::Hoop,
    pub stats: Stats,
    /// Things worth telling the user that do not stop the file being written.
    pub warnings: Vec<String>,
    /// For each thread block, what to do at the machine when it starts, if anything.
    pub steps: Vec<Option<&'static str>>,
    /// One-click remedies: the index of the warning in `warnings`, and what fixes it.
    pub fixes: Vec<(usize, Fix)>,
}

/// A change to the project that deals with one warning.
#[derive(Debug, Clone, PartialEq)]
pub enum Fix {
    /// Turn on underlay for the fill of object `.0`.
    Underlay(usize),
    /// Set the row spacing of object `.0` (its satin or fill) to `.1` mm.
    Spacing(usize, f64),
    /// Make the satin (or a fill's satin border) of object `.0` this wide (mm).
    SatinWidth(usize, f64),
    /// Sew object `.0`, satin text too big for columns, as a fill.
    FillText(usize),
    /// Split satin wider than 7 mm into side-by-side columns.
    SplitSatin,
    /// Trim long jumps.
    TrimJumps,
    /// Skip the parts of fills that later fills and satin cover.
    Knockout,
    /// Set the stitch length of object `.0` (its running stitch or fill rows) to `.1` mm.
    StitchLength(usize, f64),
}

impl Fix {
    /// The button's label.
    pub fn label(&self) -> &'static str {
        match self {
            Fix::Underlay(_) => "Add underlay",
            Fix::Spacing(..) => "Use 0.4 mm spacing",
            Fix::SatinWidth(..) => "Widen to 1.5 mm",
            Fix::FillText(_) => "Sew as a fill",
            Fix::SplitSatin => "Split wide satin",
            Fix::TrimJumps => "Trim long jumps",
            Fix::Knockout => "Skip fill under fills",
            Fix::StitchLength(..) => "Use a normal stitch length",
        }
    }

    pub fn apply(&self, project: &mut Project) {
        fn object(i: usize, p: &mut Project) -> Option<&mut StitchSpec> {
            p.objects.get_mut(i).map(|o| &mut o.stitch)
        }
        match *self {
            Fix::Underlay(i) => {
                if let Some(StitchSpec::Fill { underlay, .. }) = object(i, project) {
                    *underlay = true;
                }
            }
            Fix::Spacing(i, d) => match object(i, project) {
                Some(StitchSpec::Fill {
                    density_mm,
                    density_end_mm,
                    ..
                }) => {
                    *density_mm = d;
                    *density_end_mm = None;
                }
                Some(
                    StitchSpec::Satin { density_mm, .. } | StitchSpec::Applique { density_mm, .. },
                ) => *density_mm = d,
                _ => {}
            },
            Fix::SatinWidth(i, w) => match object(i, project) {
                Some(
                    StitchSpec::Satin { width_mm, .. } | StitchSpec::Applique { width_mm, .. },
                ) => *width_mm = w,
                Some(StitchSpec::Fill { border_mm, .. }) => *border_mm = w,
                _ => {}
            },
            Fix::FillText(i) => {
                if let Some(o) = project.objects.get_mut(i) {
                    o.stitch = StitchSpec::fill_default();
                }
            }
            Fix::SplitSatin => project.settings.satin_split_mm = MAX_SATIN_WIDTH_MM,
            Fix::TrimJumps => project.settings.trim_jumps = true,
            Fix::Knockout => project.settings.knockout = true,
            Fix::StitchLength(i, l) => match object(i, project) {
                Some(StitchSpec::Running { length_mm, .. }) => *length_mm = l,
                Some(StitchSpec::Fill {
                    stitch_length_mm, ..
                }) => *stitch_length_mm = l,
                _ => {}
            },
        }
    }
}

impl Compiled {
    /// Serialize to JEF bytes. `date` is `YYYYMMDDHHMMSS`; `None` uses the current time.
    pub fn to_jef(&self, date: Option<String>) -> Result<Vec<u8>, Error> {
        Ok(jef::write(
            &self.design,
            &jef::WriteOptions {
                hoop: self.hoop,
                date,
            },
        )?)
    }
}

/// Row spacing under this is too dense to sew cleanly; over `MAX_DENSITY_MM` it leaves gaps.
const MIN_DENSITY_MM: f64 = 0.25;
const MAX_DENSITY_MM: f64 = 0.8;
/// Satin columns wider than this tend to snag.
const MAX_SATIN_WIDTH_MM: f64 = 7.0;
/// Satin narrower than this barely covers anything: its needle holes line up so close that
/// they perforate the fabric and fray the thread.
const MIN_SATIN_WIDTH_MM: f64 = 1.0;
/// Dense fills larger than this (mm²) pucker the fabric without underlay.
const UNDERLAY_AREA_MM2: f64 = 900.0;
/// Satin lettering taller than this has strokes wider than `MAX_SATIN_WIDTH_MM`.
const MAX_SATIN_TEXT_MM: f64 = 30.0;
/// Stitch count above which we warn.
const MAX_STITCHES: usize = 100_000;

/// More needle holes than this within `CROWD_RADIUS_MM` of each other is a pile-up worth a warning.
const CROWD_MAX: usize = 6;
const CROWD_RADIUS_MM: f64 = 0.3;

/// Stitches longer than this (mm) make loose loops that snag.
const MAX_STITCH_LENGTH_MM: f64 = 7.0;
/// Short stitches worth a warning in one object: at least this many, and this share of them.
const SHORT_MIN: usize = 10;
const SHORT_SHARE: f64 = 0.02;

/// For each object with too many stitches shorter than `generate::MIN_STITCH_MM`: its index,
/// how many and how many stitches it has. Patterned lines, cross-stitch and sequins are left
/// out: their short stitches are meant.
fn short_stitch_objects(blocks: &[Block], project: &Project) -> Vec<(usize, usize, usize)> {
    let mut per: std::collections::BTreeMap<usize, (usize, usize)> = Default::default();
    for run in blocks.iter().flat_map(|b| &b.runs) {
        let kind = project.objects.get(run.object).map(|o| &o.stitch);
        let rows = matches!(kind, Some(StitchSpec::Fill { .. }));
        let checked = rows
            || matches!(
                kind,
                Some(
                    StitchSpec::Satin { .. }
                        | StitchSpec::Running {
                            style: RunStyle::Plain,
                            ..
                        }
                )
            );
        if checked {
            let e = per.entry(run.object).or_default();
            e.0 += crate::generate::short_stitches(&run.pts, rows);
            e.1 += run.pts.len().saturating_sub(1);
        }
    }
    per.into_iter()
        .filter(|(_, (short, all))| {
            *short >= SHORT_MIN && *short as f64 > SHORT_SHARE * *all as f64
        })
        .map(|(i, (short, all))| (i, short, all))
        .collect()
}

/// This many fills or satins sewn over the same spot make a stiff, heavy patch that is hard to
/// sew through.
const STACK_MAX: usize = 3;
/// Side of the squares (mm) that stacking is counted in, and how much of it is worth a warning.
const STACK_CELL_MM: f64 = 1.0;
const STACK_AREA_MM2: f64 = 4.0;

/// The area (mm²) where more than `STACK_MAX` fills or satins are sewn on top of each other.
fn stacked_area(blocks: &[Block], project: &Project) -> f64 {
    use std::collections::{HashMap, HashSet};
    let mut cells: HashMap<usize, HashSet<(i64, i64)>> = HashMap::new();
    for run in blocks.iter().flat_map(|b| &b.runs) {
        let dense = project.objects.get(run.object).is_some_and(|o| {
            matches!(
                o.stitch,
                StitchSpec::Fill { .. } | StitchSpec::Satin { .. } | StitchSpec::Applique { .. }
            )
        });
        if !dense {
            continue;
        }
        let set = cells.entry(run.object).or_default();
        for w in run.pts.windows(2) {
            let steps = ((w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]) / (STACK_CELL_MM / 2.0))
                .ceil()
                .max(1.0) as usize;
            for k in 0..=steps {
                let t = k as f64 / steps as f64;
                let p = [
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ];
                set.insert((
                    (p[0] / STACK_CELL_MM).floor() as i64,
                    (p[1] / STACK_CELL_MM).floor() as i64,
                ));
            }
        }
    }
    let mut count: HashMap<(i64, i64), usize> = HashMap::new();
    for c in cells.values().flatten() {
        *count.entry(*c).or_default() += 1;
    }
    count.values().filter(|&&n| n > STACK_MAX).count() as f64 * STACK_CELL_MM * STACK_CELL_MM
}

/// Places where needle holes pile up, across the whole design. Holes of one thread block only:
/// different threads in the same spot are usually meant (a border over a fill). A hole pierced
/// again (as lock stitches do) counts once.
fn crowded_spots(design: &Design) -> usize {
    let mut count = 0;
    let mut seen = std::collections::HashSet::new();
    let mut points = Vec::new();
    for op in design.ops.iter().chain([&Op::ColorChange]) {
        match *op {
            Op::Stitch { x, y } => {
                if seen.insert((x, y)) {
                    points.push([f64::from(x) / UNITS, f64::from(y) / UNITS]);
                }
            }
            Op::ColorChange => {
                count += crate::crowd::crowded_spots(&points, CROWD_RADIUS_MM, CROWD_MAX);
                points.clear();
                seen.clear();
            }
            _ => {}
        }
    }
    count
}

/// Machine units per millimetre.
const UNITS: f64 = 10.0;

fn to_units(p: Pt) -> (i32, i32) {
    ((p[0] * UNITS).round() as i32, (p[1] * UNITS).round() as i32)
}

/// Segments shorter than this (0.3 mm) are too small to lock into.
const MIN_LOCK_SEGMENT: f64 = 3.0;

/// A tie stitch at `from`: sew a short way toward `toward` and come back. Does nothing if the
/// neighbouring segment is too short to take it.
fn lock(ops: &mut Vec<Op>, lock_units: f64, from: (i32, i32), toward: (i32, i32)) {
    let (dx, dy) = ((toward.0 - from.0) as f64, (toward.1 - from.1) as f64);
    let len = dx.hypot(dy);
    if len < MIN_LOCK_SEGMENT {
        return;
    }
    let k = lock_units.min(len / 2.0) / len;
    ops.push(Op::Stitch {
        x: from.0 + (dx * k).round() as i32,
        y: from.1 + (dy * k).round() as i32,
    });
    ops.push(Op::Stitch {
        x: from.0,
        y: from.1,
    });
}

/// The machine commands that sew `blocks` in order.
pub(crate) fn assemble(blocks: &[Block], settings: &Settings) -> Design {
    let trim_len = settings.trim_threshold_mm * UNITS;
    let locks = settings.lock_stitches;
    let lock_units = settings.lock_length_mm * UNITS;

    let join = settings.join_gap_mm * UNITS;
    let mut ops: Vec<Op> = Vec::new();
    let mut threads = Vec::new();
    let mut at = (0, 0);
    // The point sewn just before `at`, used to aim a tie-off along the stitching.
    let mut before: Option<(i32, i32)> = None;
    // The run that ended at `at` already got its tie-off.
    let mut tied_off = false;
    // The next run must start with a tie-in, because a trim cut the thread.
    let mut after_trim = false;

    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            ops.push(Op::ColorChange);
        }
        threads.push(block.color);
        for run in &block.runs {
            let mut pts: Vec<(i32, i32)> = run.pts.iter().map(|&p| to_units(p)).collect();
            pts.dedup();
            let Some(&start) = pts.first() else { continue };

            let d = ((start.0 - at.0) as f64).hypot((start.1 - at.1) as f64);
            // A short gap within one thread can be sewn across.
            let bridged = start != at && d <= join && matches!(ops.last(), Some(Op::Stitch { .. }));
            if bridged {
                ops.push(Op::Stitch {
                    x: start.0,
                    y: start.1,
                });
            }
            let jumped = start != at && !bridged;
            if jumped {
                if settings.trim_jumps
                    && d > trim_len
                    && matches!(ops.last(), Some(Op::Stitch { .. }))
                {
                    if locks
                        && !tied_off
                        && let Some(prev) = before
                    {
                        lock(&mut ops, lock_units, at, prev);
                    }
                    ops.push(Op::Trim);
                    after_trim = true;
                }
                ops.push(Op::Jump {
                    x: start.0,
                    y: start.1,
                });
            }
            // After a jump (or a color change) the needle hasn't sewn anything yet:
            // drop it at the start so the first real stitch has an anchor.
            if jumped || !matches!(ops.last(), Some(Op::Stitch { .. })) {
                ops.push(Op::Stitch {
                    x: start.0,
                    y: start.1,
                });
            }
            if locks
                && (run.lock_start || after_trim)
                && let Some(&next) = pts.get(1)
            {
                lock(&mut ops, lock_units, start, next);
            }
            after_trim = false;
            for &(x, y) in &pts[1..] {
                ops.push(Op::Stitch { x, y });
            }
            at = *pts.last().unwrap();
            before = pts.len().checked_sub(2).map(|k| pts[k]);
            tied_off = false;
            if locks
                && run.lock_end
                && let Some(prev) = before
            {
                lock(&mut ops, lock_units, at, prev);
                tied_off = true;
            }
        }
    }

    Design { threads, ops }
}

/// Counts and size of a design; `None` if it sews nothing.
pub(crate) fn measure(design: &Design) -> Option<Stats> {
    let (min_x, min_y, max_x, max_y) = design.bounds()?;
    (design.stitch_count() > 0).then(|| Stats {
        stitches: design.stitch_count(),
        jumps: design
            .ops
            .iter()
            .filter(|o| matches!(o, Op::Jump { .. }))
            .count(),
        trims: design.ops.iter().filter(|o| matches!(o, Op::Trim)).count(),
        color_changes: design.color_changes(),
        width_mm: (max_x - min_x) as f64 / UNITS,
        height_mm: (max_y - min_y) as f64 / UNITS,
    })
}

/// Area of a ring, positive or negative by its winding.
fn signed_area(r: &[[f64; 2]]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        / 2.0
}

/// Jumps longer than `threshold` (0.1 mm) that end without a trim, so their thread stays on
/// the fabric.
fn loose_jumps(design: &Design, threshold: f64) -> usize {
    // Moving to the first stitch, or after a color change, leaves no thread behind.
    let (mut at, mut from, mut trimmed, mut count) = ((0, 0), None, true, 0);
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } => {
                if let Some((fx, fy)) = from.take() {
                    let d = f64::from(x - fx).hypot(f64::from(y - fy));
                    if !trimmed && d > threshold {
                        count += 1;
                    }
                }
                trimmed = false;
                at = (x, y);
            }
            Op::Jump { .. } => {
                from.get_or_insert(at);
            }
            Op::Trim | Op::ColorChange => trimmed = true,
        }
        if let Op::Jump { x, y } = *op {
            at = (x, y);
        }
    }
    count
}

pub fn compile(project: &Project) -> Result<Compiled, Error> {
    let (blocks, notes) = plan_with_notes(project)?;
    let design = assemble(&blocks, &project.settings);
    let stats = measure(&design).ok_or(Error::Empty)?;
    let (min_x, min_y, max_x, max_y) = design.bounds().ok_or(Error::Empty)?;

    let hoop: jef::Hoop = project.file_hoop().into();
    let (hw, hh) = project.hoop_size();
    let mut warnings = notes;
    let mut fixes: Vec<(usize, Fix)> = Vec::new();
    let (w, h) = (
        (max_x - min_x) as f64 / UNITS,
        (max_y - min_y) as f64 / UNITS,
    );
    let outside = [min_x, max_x]
        .iter()
        .any(|&x| (x as f64).abs() > hw * UNITS / 2.0)
        || [min_y, max_y]
            .iter()
            .any(|&y| (y as f64).abs() > hh * UNITS / 2.0);
    if outside {
        warnings.push(format!(
            "design ({w:.1} x {h:.1} mm, spanning x {:.1}..{:.1}, y {:.1}..{:.1}) does not fit {} centered on the origin",
            min_x as f64 / UNITS, max_x as f64 / UNITS, min_y as f64 / UNITS, max_y as f64 / UNITS, project.hoop_label()
        ));
    }
    for (i, obj) in project
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.hidden)
    {
        if let Geometry::Text { height_mm, .. } = &obj.geometry {
            let (filled, satin) = (
                matches!(obj.stitch, StitchSpec::Fill { .. }),
                matches!(obj.stitch, StitchSpec::Satin { .. }),
            );
            if (filled || satin) && *height_mm < project.settings.min_text_height_mm {
                warnings.push(format!(
                    "object {}: {} text under {} mm tall rarely sews cleanly; use a taller size or a running stitch outline",
                    i + 1,
                    if satin { "satin" } else { "filled" },
                    project.settings.min_text_height_mm
                ));
            }
            if satin && *height_mm > MAX_SATIN_TEXT_MM {
                fixes.push((warnings.len(), Fix::FillText(i)));
                warnings.push(format!(
                    "object {}: satin text over {MAX_SATIN_TEXT_MM} mm tall has strokes wider than a satin column should be; use a fill",
                    i + 1
                ));
            }
        }
    }
    for (i, obj) in project
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.hidden)
    {
        let spacing = match obj.stitch {
            // A fill that fades out is judged by its dense end.
            StitchSpec::Fill {
                density_mm,
                density_end_mm,
                ..
            } => Some(density_mm.min(density_end_mm.unwrap_or(density_mm))),
            StitchSpec::Satin { density_mm, .. } | StitchSpec::Applique { density_mm, .. } => {
                Some(density_mm)
            }
            StitchSpec::Running { .. } | StitchSpec::Cross { .. } | StitchSpec::Sequins { .. } => {
                None
            }
        };
        if let Some(d) = spacing {
            if d < MIN_DENSITY_MM {
                fixes.push((warnings.len(), Fix::Spacing(i, 0.4)));
                warnings.push(format!(
                    "object {}: spacing {d} mm is very dense and may break thread or pucker the fabric",
                    i + 1
                ));
            } else if d > MAX_DENSITY_MM {
                fixes.push((warnings.len(), Fix::Spacing(i, 0.4)));
                warnings.push(format!(
                    "object {}: spacing {d} mm is sparse enough that fabric will show through",
                    i + 1
                ));
            }
        }
        let satin_width = match obj.stitch {
            StitchSpec::Satin { width_mm, .. } | StitchSpec::Applique { width_mm, .. } => {
                Some(width_mm)
            }
            StitchSpec::Fill { border_mm, .. } if border_mm > 0.0 => Some(border_mm),
            _ => None,
        };
        if let Some(width_mm) = satin_width
            && width_mm < MIN_SATIN_WIDTH_MM
        {
            fixes.push((warnings.len(), Fix::SatinWidth(i, 1.5)));
            warnings.push(format!(
                "object {}: satin {width_mm} mm wide is too narrow to cover; its needle holes can cut the fabric and break thread",
                i + 1
            ));
        }
        if let StitchSpec::Fill {
            underlay: false,
            density_mm,
            ..
        } = obj.stitch
            && density_mm <= 0.5
        {
            let area = obj
                .geometry
                .rings()
                .iter()
                .map(|(r, _)| signed_area(r))
                .sum::<f64>()
                .abs();
            if area > UNDERLAY_AREA_MM2 {
                fixes.push((warnings.len(), Fix::Underlay(i)));
                warnings.push(format!(
                    "object {}: a fill this large ({area:.0} mm²) puckers the fabric without underlay",
                    i + 1
                ));
            }
        }
        let split = project.settings.satin_split_mm;
        if let Some(width_mm) = satin_width
            && width_mm > MAX_SATIN_WIDTH_MM
            && !(split > 0.0 && split <= MAX_SATIN_WIDTH_MM)
        {
            fixes.push((warnings.len(), Fix::SplitSatin));
            warnings.push(format!(
                "object {}: satin {width_mm} mm wide is likely to snag or sag; consider a fill",
                i + 1
            ));
        }
    }
    let loose = loose_jumps(&design, project.settings.trim_threshold_mm * UNITS);
    if loose > 0 {
        fixes.push((warnings.len(), Fix::TrimJumps));
        warnings.push(format!(
            "{loose} long jump{} leave{} loose thread to cut by hand; turn on trimming long jumps",
            if loose == 1 { "" } else { "s" },
            if loose == 1 { "s" } else { "" },
        ));
    }
    let crowded = crowded_spots(&design);
    if crowded > 0 {
        warnings.push(format!(
            "{crowded} spot{} where more than {CROWD_MAX} needle holes land within {CROWD_RADIUS_MM} mm, which can cut the fabric and break thread",
            if crowded == 1 { "" } else { "s" },
        ));
    }
    for (i, o) in project
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.hidden)
    {
        let (length, normal, what) = match o.stitch {
            StitchSpec::Running {
                length_mm,
                style: RunStyle::Plain,
                ..
            } => (length_mm, 2.5, "running stitch"),
            StitchSpec::Fill {
                stitch_length_mm, ..
            } => (stitch_length_mm, 3.5, "fill stitch"),
            _ => continue,
        };
        if length > MAX_STITCH_LENGTH_MM {
            fixes.push((warnings.len(), Fix::StitchLength(i, normal)));
            warnings.push(format!(
                "object {}: {length:.1} mm {what}es leave loose loops that snag; keep them under {MAX_STITCH_LENGTH_MM} mm",
                i + 1
            ));
        }
    }
    for (i, short, all) in short_stitch_objects(&blocks, project) {
        warnings.push(format!(
            "object {}: {short} of its {all} stitches are shorter than {} mm, which can shred or break the thread; check for tiny details or very sharp points",
            i + 1,
            crate::generate::MIN_STITCH_MM
        ));
    }
    let stacked = stacked_area(&blocks, project);
    if stacked >= STACK_AREA_MM2 {
        if !project.settings.knockout {
            fixes.push((warnings.len(), Fix::Knockout));
        }
        warnings.push(format!(
            "about {stacked:.0} mm² where more than {STACK_MAX} fills or satins are sewn on top of each other, which makes a stiff patch that is hard to sew through{}",
            if project.settings.knockout { "" } else { "; skipping fill under fills would help" },
        ));
    }
    if design.stitch_count() > MAX_STITCHES {
        warnings.push(format!(
            "design has {} stitches, which is very large for a home machine",
            design.stitch_count()
        ));
    }
    Ok(Compiled {
        design,
        hoop,
        stats,
        warnings,
        steps: blocks.iter().map(|b| b.note).collect(),
        fixes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const EXAMPLE: &str = include_str!("../../../examples/hello.json");

    #[test]
    fn example_compiles_and_survives_a_jef_round_trip() {
        let project = Project::from_json(EXAMPLE).unwrap();
        let compiled = compile(&project).unwrap();
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
        assert!(compiled.stats.stitches > 500);
        assert!(compiled.stats.color_changes >= 2);

        let bytes = compiled.to_jef(Some("20260101000000".into())).unwrap();
        let back = jef::read(&bytes).unwrap();
        assert_eq!(back.design.threads, compiled.design.threads);
        assert_eq!(back.design.stitch_count(), compiled.design.stitch_count());
        assert_eq!(back.design.color_changes(), compiled.design.color_changes());
        assert_eq!(back.design.bounds(), compiled.design.bounds());
        assert_eq!(back.hoop(), Some(compiled.hoop));
    }

    fn one(geometry: &str, stitch: &str, hoop: &str) -> Project {
        Project::from_json(&format!(
            r##"{{"hoop":"{hoop}","objects":[{{"geometry":{geometry},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    #[test]
    fn same_color_neighbours_share_a_block() {
        let p = Project::from_json(
            r##"{"objects":[
              {"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":"#ff0000"},
              {"geometry":{"type":"rect","x":10,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":{"jef":10}}
            ]}"##,
        )
        .unwrap();
        let c = compile(&p).unwrap();
        assert_eq!(c.stats.color_changes, 0);
        assert_eq!(c.design.threads, vec![10]);
    }

    #[test]
    fn warns_when_outside_the_hoop() {
        let p = one(
            r#"{"type":"rect","x":-40,"y":-5,"width":80,"height":10}"#,
            r#"{"type":"running"}"#,
            "50x50",
        );
        let c = compile(&p).unwrap();
        assert_eq!(c.warnings.len(), 1);
        assert!(c.warnings[0].contains("Hoop C (50x50 mm)"));
    }

    #[test]
    fn rejects_bad_parameters() {
        let p = one(
            r#"{"type":"rect","x":0,"y":0,"width":5,"height":5}"#,
            r#"{"type":"fill","density_mm":0}"#,
            "110x110",
        );
        assert!(matches!(compile(&p), Err(Error::Invalid(_))));
        let p = one(
            r#"{"type":"polyline","points":[[0,0]]}"#,
            r#"{"type":"running"}"#,
            "110x110",
        );
        assert!(matches!(compile(&p), Err(Error::Invalid(_))));
    }

    fn lock_project(lock: bool) -> Project {
        Project::from_json(&format!(
            r##"{{"settings":{{"lock_stitches":{lock}}},"objects":[
              {{"geometry":{{"type":"polyline","points":[[0,0],[10,0]]}},"stitch":{{"type":"running","length_mm":5}},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    #[test]
    fn lock_stitches_tie_in_and_tie_off() {
        let off = compile(&lock_project(false)).unwrap().design.ops;
        let on = compile(&lock_project(true)).unwrap().design.ops;
        // Without locks: anchor at 0, then 50 and 100 (5 mm stitches over 10 mm).
        let xs = |ops: &[Op]| -> Vec<(i32, i32)> {
            ops.iter()
                .filter_map(|o| match *o {
                    Op::Stitch { x, y } => Some((x, y)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(xs(&off), vec![(0, 0), (50, 0), (100, 0)]);
        // With locks: tie-in 0 -> 8 -> 0 at the start, tie-off 100 -> 92 -> 100 at the end.
        assert_eq!(
            xs(&on),
            vec![(0, 0), (8, 0), (0, 0), (50, 0), (100, 0), (92, 0), (100, 0)]
        );
    }

    #[test]
    fn lock_length_and_text_threshold_are_settings() {
        let mk = |extra: &str| {
            Project::from_json(&format!(
                r##"{{"settings":{{{extra}}},"objects":[{{"geometry":{{"type":"polyline","points":[[0,0],[30,0]]}},
                "stitch":{{"type":"running","length_mm":10}},"color":"#000000"}}]}}"##
            ))
            .unwrap()
        };
        let reach = |p: &Project| {
            let c = compile(p).unwrap();
            c.design.ops.iter().find_map(|o| match o {
                Op::Stitch { x, .. } if *x != 0 => Some(x.abs()),
                _ => None,
            })
        };
        assert_eq!(reach(&mk("")), Some(8), "default 0.8 mm");
        assert_eq!(reach(&mk(r#""lock_length_mm":1.5"#)), Some(15));

        let text = |min: f64| {
            Project::from_json(&format!(
                r##"{{"settings":{{"min_text_height_mm":{min},"trim_jumps":true}},"objects":[{{"geometry":{{"type":"text","text":"Hi","x":0,"y":0,"height_mm":5}},
                "stitch":{{"type":"fill"}},"color":"#000000"}}]}}"##
            ))
            .unwrap()
        };
        assert!(compile(&text(4.0)).unwrap().warnings.is_empty());
        assert!(!compile(&text(6.0)).unwrap().warnings.is_empty());
    }

    #[test]
    fn satin_text_warnings_cover_small_and_huge_sizes() {
        let mk = |h: f64, stitch: &str| {
            compile(
                &Project::from_json(&format!(
                    r##"{{"hoop":"200x200","settings":{{"trim_jumps":true}},"objects":[{{"geometry":{{"type":"text","text":"Hi","x":-20,"y":10,"height_mm":{h}}},
                    "stitch":{stitch},"color":"#000000"}}]}}"##
                ))
                .unwrap(),
            )
            .unwrap()
            .warnings
        };
        assert!(
            mk(10.0, r#"{"type":"satin"}"#).is_empty(),
            "a normal size is fine"
        );
        assert!(
            mk(3.0, r#"{"type":"satin"}"#)
                .iter()
                .any(|w| w.contains("satin text under"))
        );
        assert!(
            mk(40.0, r#"{"type":"satin"}"#)
                .iter()
                .any(|w| w.contains("use a fill"))
        );
        assert!(
            mk(40.0, r#"{"type":"fill","underlay":true}"#).is_empty(),
            "big filled text is fine"
        );
    }

    fn compound_project(rings: &str, stitch: &str) -> Project {
        Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{{"type":"compound","rings":{rings}}},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    const DONUT: &str = "[[[0,0],[30,0],[30,30],[0,30]],[[10,10],[20,10],[20,20],[10,20]]]";

    #[test]
    fn a_compound_fill_does_not_cross_its_hole() {
        let c = compile(&compound_project(DONUT, r#"{"type":"fill"}"#)).unwrap();
        assert!(c.stats.stitches > 500);
        let mut prev: Option<(i32, i32)> = None;
        for op in &c.design.ops {
            if let Op::Stitch { x, y } = *op {
                if let Some((px, py)) = prev {
                    // Midpoint in mm; the hole is 10..20 in both axes (shrunk a little for tolerance).
                    let (mx, my) = ((x + px) as f64 / 20.0, (y + py) as f64 / 20.0);
                    let in_hole = mx > 10.5 && mx < 19.5 && my > 10.5 && my < 19.5;
                    assert!(!in_hole, "a stitch crosses the hole at ({mx}, {my})");
                }
                prev = Some((x, y));
            } else {
                prev = None;
            }
        }
    }

    #[test]
    fn a_compound_running_stitch_traces_every_ring() {
        let both = compile(&compound_project(DONUT, r#"{"type":"running"}"#)).unwrap();
        let outer_only = compile(&compound_project(
            "[[[0,0],[30,0],[30,30],[0,30]]]",
            r#"{"type":"running"}"#,
        ))
        .unwrap();
        assert!(
            both.stats.stitches > outer_only.stats.stitches,
            "the inner ring is sewn too"
        );
    }

    /// Needle points (mm) of the stitches in a compiled design.
    fn needle_points(c: &Compiled) -> Vec<[f64; 2]> {
        c.design
            .ops
            .iter()
            .filter_map(|op| match *op {
                Op::Stitch { x, y } => Some([x as f64 / 10.0, y as f64 / 10.0]),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_fill_outline_sews_a_lap_around_every_ring_and_is_off_by_default() {
        let plain = compile(&compound_project(DONUT, r#"{"type":"fill"}"#)).unwrap();
        let lapped = compile(&compound_project(
            DONUT,
            r#"{"type":"fill","outline":true}"#,
        ))
        .unwrap();
        assert!(
            lapped.stats.stitches > plain.stats.stitches + 40,
            "{} vs {}",
            lapped.stats.stitches,
            plain.stats.stitches
        );
        // The lap is the tail of the object: its stitches lie on the outer square (0..30) or on the
        // hole's edge (10..20), every one of them, and both rings are visited.
        let extra = needle_points(&lapped).len() - needle_points(&plain).len();
        let tail: Vec<_> = needle_points(&lapped)
            .into_iter()
            .rev()
            .take(extra.saturating_sub(4))
            .collect();
        let on = |p: &[f64; 2], lo: f64, hi: f64| {
            let edge = |v: f64| (v - lo).abs() < 0.11 || (v - hi).abs() < 0.11;
            let within = |v: f64| v > lo - 0.11 && v < hi + 0.11;
            within(p[0]) && within(p[1]) && (edge(p[0]) || edge(p[1]))
        };
        // Coordinates are relative to the hoop center, and the design is the 30 mm square placed
        // as given, so compare in the same space by checking each point against both rings.
        assert!(!tail.is_empty());
        let outer = tail.iter().filter(|p| on(p, 0.0, 30.0)).count();
        let inner = tail.iter().filter(|p| on(p, 10.0, 20.0)).count();
        assert!(
            outer > 10 && inner > 5,
            "outer {outer}, inner {inner} of {}",
            tail.len()
        );
        assert!(
            outer + inner >= tail.len() - 4,
            "stray lap stitches: {outer}+{inner} of {}",
            tail.len()
        );
    }

    fn stacked(knockout: bool, top: &str, settings: &str) -> Compiled {
        compile(
            &Project::from_json(&format!(
                r##"{{"settings":{{"knockout":{knockout}{settings}}},"objects":[
                {{"geometry":{{"type":"rect","x":-20,"y":-20,"width":40,"height":40}},
                  "stitch":{{"type":"fill"}},"color":{{"jef":1}}}},
                {top}]}}"##
            ))
            .unwrap(),
        )
        .unwrap()
    }

    const TOP_FILL: &str = r##"{"geometry":{"type":"rect","x":-10,"y":-10,"width":20,"height":20},
        "stitch":{"type":"fill"},"color":{"jef":2}}"##;

    /// Needle points sewn before the first color change (the bottom object).
    fn first_block(c: &Compiled) -> Vec<[f64; 2]> {
        let mut out = Vec::new();
        for op in &c.design.ops {
            match *op {
                Op::ColorChange => break,
                Op::Stitch { x, y } => out.push([x as f64 / 10.0, y as f64 / 10.0]),
                _ => {}
            }
        }
        out
    }

    fn colored_squares(group: bool, xs_colors: &[(f64, u8)], size: f64) -> Compiled {
        let objects: Vec<String> = xs_colors
            .iter()
            .map(|(x, c)| {
                format!(
                    r##"{{"geometry":{{"type":"rect","x":{x},"y":0,"width":{size},"height":{size}}},"stitch":{{"type":"fill"}},"color":{{"jef":{c}}}}}"##
                )
            })
            .collect();
        compile(
            &Project::from_json(&format!(
                r#"{{"settings":{{"group_colors":{group}}},"objects":[{}]}}"#,
                objects.join(",")
            ))
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn grouping_colors_removes_needless_thread_changes() {
        // red blue red blue red, spread out: 4 changes in file order, 1 when grouped.
        let layout = [(-50.0, 1), (-25.0, 2), (0.0, 1), (25.0, 2), (50.0, 1)];
        let plain = colored_squares(false, &layout, 10.0);
        let grouped = colored_squares(true, &layout, 10.0);
        assert_eq!(plain.stats.color_changes, 4);
        assert_eq!(grouped.stats.color_changes, 1);
        // The same shapes are sewn, so the stitch count barely changes (locks and jumps differ).
        let (a, b) = (plain.stats.stitches as f64, grouped.stats.stitches as f64);
        assert!((a - b).abs() / a < 0.1, "{a} vs {b}");
        assert_eq!(plain.design.threads.len(), 5);
        assert_eq!(grouped.design.threads.len(), 2);
    }

    #[test]
    fn grouping_never_reorders_objects_that_overlap() {
        // Three overlapping squares: red, blue, red. Order is fixed, so 2 changes either way.
        let layout = [(0.0, 1), (5.0, 2), (10.0, 1)];
        assert_eq!(colored_squares(true, &layout, 20.0).stats.color_changes, 2);
        assert_eq!(colored_squares(false, &layout, 20.0).stats.color_changes, 2);
    }

    fn extent(c: &Compiled) -> (f64, f64) {
        let pts = needle_points(c);
        let xs = pts.iter().map(|p| p[0]);
        let ys = pts.iter().map(|p| p[1]);
        (
            xs.clone().fold(f64::MIN, f64::max) - xs.fold(f64::MAX, f64::min),
            ys.clone().fold(f64::MIN, f64::max) - ys.fold(f64::MAX, f64::min),
        )
    }

    fn with_pull(stitch: &str, pull: f64) -> Compiled {
        compile(
            &Project::from_json(&format!(
                r##"{{"settings":{{"pull_compensation_mm":{pull},"lock_stitches":false}},"objects":[
                {{"geometry":{{"type":"rect","x":0,"y":0,"width":20,"height":10}},"stitch":{stitch},"color":{{"jef":1}}}}]}}"##
            ))
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn pull_compensation_lengthens_fill_rows_and_widens_satin() {
        let base = extent(&with_pull(r#"{"type":"fill"}"#, 0.0));
        let more = extent(&with_pull(r#"{"type":"fill"}"#, 0.4));
        assert!((more.0 - base.0 - 0.8).abs() < 0.25, "{base:?} {more:?}");
        assert!(
            (more.1 - base.1).abs() < 0.25,
            "rows are horizontal; height is unchanged"
        );
        let less = extent(&with_pull(r#"{"type":"fill"}"#, -0.4));
        assert!(less.0 < base.0 - 0.5, "{base:?} {less:?}");
        let sb = extent(&with_pull(r#"{"type":"satin","width_mm":3}"#, 0.0));
        let sw = extent(&with_pull(r#"{"type":"satin","width_mm":3}"#, 0.5));
        assert!(sw.0 + sw.1 > sb.0 + sb.1 + 0.8, "{sb:?} {sw:?}");
    }

    #[test]
    fn pull_compensation_is_validated_and_off_by_default() {
        assert_eq!(
            Project::from_json(r#"{"objects":[]}"#)
                .unwrap()
                .settings
                .pull_compensation_mm,
            0.0
        );
        let bad = Project::from_json(r#"{"settings":{"pull_compensation_mm":9},"objects":[
            {"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"fill"},"color":{"jef":1}}]}"#).unwrap();
        assert!(compile(&bad).is_err());
    }

    #[test]
    fn grouping_is_off_by_default() {
        let p = Project::from_json(r#"{"objects":[]}"#).unwrap();
        assert!(!p.settings.group_colors);
    }

    #[test]
    fn grouping_and_knockout_work_together() {
        // A big blue fill with a red fill on top (overlapping), and a far-away red one: the far
        // red joins the other red, but the pair on top of each other keep their order.
        let json = r##"{"settings":{"group_colors":true,"knockout":true},"objects":[
            {"geometry":{"type":"rect","x":0,"y":0,"width":30,"height":30},"stitch":{"type":"fill"},"color":{"jef":2}},
            {"geometry":{"type":"rect","x":50,"y":0,"width":10,"height":10},"stitch":{"type":"fill"},"color":{"jef":1}},
            {"geometry":{"type":"rect","x":10,"y":10,"width":10,"height":10},"stitch":{"type":"fill"},"color":{"jef":1}}]}"##;
        let c = compile(&Project::from_json(json).unwrap()).unwrap();
        // Blue first (it is under the red one), then both reds with one change in between.
        assert_eq!(c.stats.color_changes, 1, "{:?}", c.design.threads);
        assert!(c.warnings.iter().all(|w| !w.contains("covered")));
        // The blue is still cut where the red sits on it.
        let blue: Vec<[f64; 2]> = first_block(&c);
        assert!(
            !blue
                .iter()
                .any(|p| p[0] > 10.6 && p[0] < 19.4 && p[1] > 10.6 && p[1] < 19.4)
        );
    }

    #[test]
    fn knockout_keeps_the_lower_fill_out_of_the_area_a_later_fill_covers() {
        let off = stacked(false, TOP_FILL, "");
        let on = stacked(true, TOP_FILL, "");
        assert!(
            on.stats.stitches < off.stats.stitches,
            "{} vs {}",
            on.stats.stitches,
            off.stats.stitches
        );
        // Without it the bottom fill runs straight through the middle.
        let inside = |p: &[f64; 2], r: f64| p[0].abs() < r && p[1].abs() < r;
        assert!(first_block(&off).iter().any(|p| inside(p, 9.0)));
        // With it, nothing of the bottom fill is inside the top shape shrunk by the 0.3 mm margin
        // (allowing a little for rounding to 0.1 mm).
        let bad: Vec<_> = first_block(&on)
            .into_iter()
            .filter(|p| inside(p, 9.55))
            .collect();
        assert!(
            bad.is_empty(),
            "{} stitches under the top shape, e.g. {:?}",
            bad.len(),
            bad.first()
        );
        // But the margin is kept: the bottom fill does reach in under the edge of the top one.
        assert!(
            first_block(&on)
                .iter()
                .any(|p| inside(p, 10.0) && !inside(p, 9.55)),
            "the bottom fill should run a little way under the top"
        );
        // The top fill is sewn in full.
        assert_eq!(on.stats.color_changes, 1);
    }

    #[test]
    fn a_satin_line_over_a_fill_cuts_it_too() {
        // A 4 mm satin bar across the middle of the square.
        let bar = r##"{"geometry":{"type":"polyline","points":[[-25,0],[25,0]]},
            "stitch":{"type":"satin","width_mm":4},"color":{"jef":2}}"##;
        let off = stacked(false, bar, "");
        let on = stacked(true, bar, "");
        let under = |c: &Compiled| {
            first_block(c)
                .into_iter()
                .filter(|p| p[1].abs() < 1.6)
                .count()
        };
        assert!(
            under(&off) > 20,
            "without knockout the fill runs under the bar"
        );
        assert_eq!(
            under(&on),
            0,
            "half the bar less the 0.3 mm overlap is kept clear"
        );
        // Still reaching in under its edges.
        assert!(
            first_block(&on)
                .iter()
                .any(|p| (1.7..2.0).contains(&p[1].abs()))
        );
        // A sparse satin hides nothing.
        let sparse = bar.replace(r#""width_mm":4"#, r#""width_mm":4,"density_mm":1.2"#);
        assert!(under(&stacked(true, &sparse, "")) > 20);
    }

    #[test]
    fn objects_piled_on_each_other_are_reported_and_knockout_fixes_it() {
        let square = |size: f64, jef: u8| {
            format!(
                r##"{{"geometry":{{"type":"rect","x":{x},"y":{x},"width":{size},"height":{size}}},"stitch":{{"type":"fill"}},"color":{{"jef":{jef}}}}}"##,
                x = -size / 2.0
            )
        };
        let mut project = Project::from_json(&format!(
            r#"{{"settings":{{"knockout":false}},"objects":[{},{},{},{}]}}"#,
            square(40.0, 1),
            square(30.0, 2),
            square(20.0, 3),
            square(10.0, 4)
        ))
        .unwrap();
        let c = compile(&project).unwrap();
        let (k, fix) = c
            .fixes
            .iter()
            .find(|(_, f)| *f == Fix::Knockout)
            .expect("a fix is offered");
        assert!(
            c.warnings[*k].contains("on top of each other"),
            "{:?}",
            c.warnings
        );
        fix.apply(&mut project);
        let fixed = compile(&project).unwrap();
        assert!(
            !fixed
                .warnings
                .iter()
                .any(|w| w.contains("on top of each other")),
            "{:?}",
            fixed.warnings
        );
        // Three layers are fine.
        let three = Project::from_json(&format!(
            r#"{{"settings":{{"knockout":false}},"objects":[{},{},{}]}}"#,
            square(40.0, 1),
            square(30.0, 2),
            square(20.0, 3)
        ))
        .unwrap();
        assert!(
            !compile(&three)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("on top of each other"))
        );
    }

    #[test]
    fn long_stitch_lengths_are_reported_with_a_fix() {
        let mut p = Project::from_json(
            r##"{"objects":[
            {"geometry":{"type":"polyline","points":[[-20,0],[20,0]]},"stitch":{"type":"running","length_mm":9},"color":{"jef":1}},
            {"geometry":{"type":"rect","x":-10,"y":5,"width":20,"height":10},"stitch":{"type":"fill","stitch_length_mm":8},"color":{"jef":2}}]}"##,
        )
        .unwrap();
        let c = compile(&p).unwrap();
        let fixes: Vec<&Fix> = c
            .fixes
            .iter()
            .filter(|(k, _)| c.warnings[*k].contains("loose loops"))
            .map(|(_, f)| f)
            .collect();
        assert_eq!(
            fixes,
            [&Fix::StitchLength(0, 2.5), &Fix::StitchLength(1, 3.5)],
            "{:?}",
            c.warnings
        );
        for f in fixes.into_iter().cloned().collect::<Vec<_>>() {
            f.apply(&mut p);
        }
        assert!(
            !compile(&p)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("loose loops"))
        );
    }

    #[test]
    fn many_short_stitches_are_reported() {
        // A zigzag drawn with 0.3 mm teeth: every point is a sharp turn, so none can be merged.
        let pts: Vec<String> = (0..60)
            .map(|k| {
                format!(
                    "[{},{}]",
                    k as f64 * 0.3,
                    if k % 2 == 0 { 0.0 } else { 0.3 }
                )
            })
            .collect();
        let p = Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{{"type":"polyline","points":[{}]}},"stitch":{{"type":"running"}},"color":{{"jef":1}}}}]}}"##,
            pts.join(",")
        ))
        .unwrap();
        let c = compile(&p).unwrap();
        assert!(
            c.warnings.iter().any(|w| w.contains("shorter than 0.5 mm")),
            "{:?}",
            c.warnings
        );
        // An ordinary design has none.
        let ok = compile(&Project::from_json(EXAMPLE).unwrap()).unwrap();
        assert!(!ok.warnings.iter().any(|w| w.contains("shorter than")));
    }

    #[test]
    fn the_overlap_margin_is_a_setting() {
        let tight = stacked(true, TOP_FILL, r#","knockout_overlap_mm":0"#);
        let none: Vec<_> = first_block(&tight)
            .into_iter()
            .filter(|p| p[0].abs() < 9.9 && p[1].abs() < 9.9)
            .collect();
        assert!(
            none.is_empty(),
            "with no margin nothing may be under the top shape: {none:?}"
        );
        let wide = stacked(true, TOP_FILL, r#","knockout_overlap_mm":1.5"#);
        assert!(
            first_block(&wide).iter().any(|p| {
                let m = p[0].abs().max(p[1].abs());
                (8.4..9.0).contains(&m)
            }),
            "a 1.5 mm margin reaches well under the top shape"
        );
        assert!(compile(&Project::from_json(r#"{"settings":{"knockout_overlap_mm":-1},"objects":[
            {"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"fill"},"color":{"jef":1}}]}"#).unwrap()).is_err());
    }

    #[test]
    fn a_fill_that_is_completely_covered_is_left_out_and_reported() {
        let big_top = r##"{"geometry":{"type":"rect","x":-25,"y":-25,"width":50,"height":50},
            "stitch":{"type":"fill"},"color":{"jef":2}}"##;
        let c = stacked(true, big_top, "");
        assert!(
            c.warnings
                .iter()
                .any(|w| w.contains("object 1") && w.contains("covered")),
            "{:?}",
            c.warnings
        );
        assert_eq!(c.stats.color_changes, 0, "only the top fill is sewn");
        let alone =
            compile(&Project::from_json(&format!(r##"{{"objects":[{big_top}]}}"##)).unwrap())
                .unwrap();
        assert_eq!(c.stats.stitches, alone.stats.stitches);
    }

    #[test]
    fn only_later_fills_and_satin_cut_not_running_or_earlier_objects() {
        let outline = |stitch: &str| {
            format!(
                r##"{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
                "stitch":{stitch},"color":{{"jef":2}}}}"##
            )
        };
        let running = outline(r#"{"type":"running"}"#);
        assert_eq!(
            stacked(true, &running, "").stats.stitches,
            stacked(false, &running, "").stats.stitches,
            "a running outline does not cover"
        );
        let satin = outline(r#"{"type":"satin","width_mm":3}"#);
        // Points of the bottom fill well inside the satin band along the square's edge.
        let in_band = |c: &Compiled| {
            first_block(c)
                .into_iter()
                .filter(|p| (p[0].abs().max(p[1].abs()) - 10.0).abs() < 1.0)
                .count()
        };
        let (off, on) = (
            in_band(&stacked(false, &satin, "")),
            in_band(&stacked(true, &satin, "")),
        );
        // A few are left where the needle travels across to the part inside the outline.
        assert!(
            on * 10 < off,
            "a satin outline does cover: {on} of {off} left"
        );
        // Order matters: a small fill *under* a big one is cut, but a big fill under a small one
        // only loses what the small one covers (checked above); a lone fill is never cut.
        let lone = compile(&Project::from_json(r##"{"settings":{"knockout":true},"objects":[
            {"geometry":{"type":"rect","x":-5,"y":-5,"width":10,"height":10},"stitch":{"type":"fill"},"color":{"jef":1}}]}"##).unwrap()).unwrap();
        let plain = compile(&Project::from_json(r##"{"objects":[
            {"geometry":{"type":"rect","x":-5,"y":-5,"width":10,"height":10},"stitch":{"type":"fill"},"color":{"jef":1}}]}"##).unwrap()).unwrap();
        assert_eq!(lone.stats.stitches, plain.stats.stitches);
    }

    #[test]
    fn knockout_is_off_by_default_so_old_files_sew_the_same() {
        let json = format!(
            r##"{{"objects":[{{"geometry":{{"type":"rect","x":-20,"y":-20,"width":40,"height":40}},"stitch":{{"type":"fill"}},"color":{{"jef":1}}}},{TOP_FILL}]}}"##
        );
        let p = Project::from_json(&json).unwrap();
        assert!(!p.settings.knockout);
        assert_eq!(
            compile(&p).unwrap().stats.stitches,
            stacked(false, TOP_FILL, "").stats.stitches
        );
    }

    #[test]
    fn a_fill_with_a_satin_border_sews_a_column_along_the_edge() {
        let json = |extra: &str| {
            format!(
                r##"{{"objects":[{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
                "stitch":{{"type":"fill"{extra}}},"color":"#000000"}}]}}"##
            )
        };
        let plain = compile(&Project::from_json(&json("")).unwrap()).unwrap();
        let bordered = compile(&Project::from_json(&json(r#","border_mm":2"#)).unwrap()).unwrap();
        // 80 mm of edge at 0.2 mm per half-row: hundreds of extra stitches.
        let added = bordered.stats.stitches - plain.stats.stitches;
        assert!(added > 250, "{added} stitches added");
        // The border is the tail of the object; every stitch of it is within 1 mm (half the width)
        // of the square's edge, and never wanders inside the fill.
        for p in needle_points(&bordered).iter().rev().take(added - 10) {
            let edge_dist = (p[0].abs().max(p[1].abs()) - 10.0).abs();
            assert!(
                edge_dist <= 1.0 + 0.15,
                "{p:?} is {edge_dist} from the edge"
            );
        }
        // It is not applied by default, and a bad width is rejected.
        assert_eq!(
            plain.stats.stitches,
            compile(&Project::from_json(&json(r#","border_mm":0"#)).unwrap())
                .unwrap()
                .stats
                .stitches
        );
        assert!(compile(&Project::from_json(&json(r#","border_mm":-1"#)).unwrap()).is_err());
    }

    #[test]
    fn a_satin_border_goes_around_holes_and_a_wide_one_warns() {
        let plain = compile(&compound_project(DONUT, r#"{"type":"fill"}"#)).unwrap();
        let bordered = compile(&compound_project(
            DONUT,
            r#"{"type":"fill","border_mm":1.5}"#,
        ))
        .unwrap();
        // The hole's edge (40 mm) and the outer edge (120 mm) both get a column.
        let added = bordered.stats.stitches - plain.stats.stitches;
        assert!(added > 700, "{added}");
        let tail: Vec<_> = needle_points(&bordered)
            .into_iter()
            .rev()
            .take(added - 12)
            .collect();
        let near = |p: &[f64; 2], lo: f64, hi: f64| {
            let (dx, dy) = ((p[0] - lo).min(hi - p[0]), (p[1] - lo).min(hi - p[1]));
            let inside = p[0] >= lo && p[0] <= hi && p[1] >= lo && p[1] <= hi;
            let d = if inside { dx.min(dy).abs() } else { 0.0 };
            d <= 0.9
        };
        let on_outer = tail.iter().filter(|p| near(p, 0.0, 30.0)).count();
        let on_hole = tail
            .iter()
            .filter(|p| near(p, 10.0, 20.0) && p[0] > 8.9 && p[0] < 21.1)
            .count();
        assert!(
            on_outer > 100 && on_hole > 30,
            "outer {on_outer}, hole {on_hole}"
        );
        let wide = compile(&compound_project(DONUT, r#"{"type":"fill","border_mm":9}"#)).unwrap();
        assert!(
            wide.warnings.iter().any(|w| w.contains("satin")),
            "{:?}",
            wide.warnings
        );
    }

    #[test]
    fn a_fill_outline_works_on_plain_shapes_and_old_files_load() {
        let json = |extra: &str| {
            format!(
                r##"{{"objects":[{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
                "stitch":{{"type":"fill"{extra}}},"color":"#000000"}}]}}"##
            )
        };
        let old = compile(&Project::from_json(&json("")).unwrap()).unwrap();
        let new = compile(&Project::from_json(&json(r#","outline":true"#)).unwrap()).unwrap();
        // A 20 mm square has an 80 mm perimeter: about 32 stitches at 2.5 mm.
        let added = new.stats.stitches - old.stats.stitches;
        assert!((25..=45).contains(&added), "{added} stitches added");
        // Every added point sits on the square's edge.
        for p in needle_points(&new).iter().rev().take(added - 6) {
            assert!(p[0].abs().max(p[1].abs()) > 9.8, "{p:?} is off the outline");
        }
        assert!(
            Project::from_json(&json(r#","outlin":true"#)).is_err(),
            "typos still fail"
        );
    }

    #[test]
    fn running_stitches_on_finely_flattened_curves_are_not_tiny() {
        // A circle of 400 vertices (0.16 mm apart) sewn as a 2.5 mm running stitch.
        let pts: Vec<String> = (0..400)
            .map(|k| {
                let t = std::f64::consts::TAU * k as f64 / 400.0;
                format!("[{:.4},{:.4}]", 10.0 * t.cos(), 10.0 * t.sin())
            })
            .collect();
        let json = format!(
            r##"{{"objects":[{{"geometry":{{"type":"polyline","points":[{}],"closed":true}},
            "stitch":{{"type":"running","length_mm":2.5}},"color":"#000000"}}]}}"##,
            pts.join(",")
        );
        let c = compile(&Project::from_json(&json).unwrap()).unwrap();
        // Circumference 62.8 mm: about 25 stitches, not 400 (plus a few locks and an anchor).
        assert!(c.stats.stitches < 45, "{} stitches", c.stats.stitches);
        // And it still follows the circle.
        for p in needle_points(&c) {
            assert!(
                (p[0].hypot(p[1]) - 10.0).abs() < 0.3,
                "{p:?} is off the circle"
            );
        }
    }

    #[test]
    fn bad_compound_shapes_are_rejected() {
        for rings in ["[]", "[[[0,0],[1,1]]]"] {
            assert!(
                compile(&compound_project(rings, r#"{"type":"fill"}"#)).is_err(),
                "{rings}"
            );
        }
    }

    #[test]
    fn density_and_size_warnings() {
        let mk = |stitch: &str| {
            Project::from_json(&format!(
                r##"{{"objects":[{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
                "stitch":{stitch},"color":"#000000"}}]}}"##
            ))
            .unwrap()
        };
        let warns = |stitch: &str| compile(&mk(stitch)).unwrap().warnings;
        assert!(warns(r#"{"type":"fill"}"#).is_empty(), "defaults are fine");
        assert!(
            warns(r#"{"type":"fill","density_mm":0.15}"#)
                .iter()
                .any(|w| w.contains("very dense"))
        );
        assert!(
            warns(r#"{"type":"fill","density_mm":1.2}"#)
                .iter()
                .any(|w| w.contains("sparse"))
        );
        assert!(
            warns(r#"{"type":"satin","width_mm":9}"#)
                .iter()
                .any(|w| w.contains("snag"))
        );
        assert!(warns(r#"{"type":"satin","width_mm":4}"#).is_empty());
        // With splitting on, a wide satin is sewn as narrower columns and needs no warning.
        let mut split = mk(r#"{"type":"satin","width_mm":9}"#);
        split.settings.satin_split_mm = 7.0;
        let w = compile(&split).unwrap().warnings;
        assert!(w.is_empty(), "{w:?}");
        let plain = compile(&mk(r#"{"type":"satin","width_mm":9}"#)).unwrap();
        let cut = compile(&split).unwrap();
        assert!(cut.stats.stitches > 0 && cut.stats.jumps >= plain.stats.jumps);
        assert!(
            warns(r#"{"type":"running"}"#).is_empty(),
            "running has no density"
        );
    }

    #[test]
    fn narrow_satin_and_bare_large_fills_are_flagged() {
        let warns = |geometry: &str, stitch: &str| {
            compile(
                &Project::from_json(&format!(
                    r##"{{"settings":{{"trim_jumps":true}},"objects":[{{"geometry":{geometry},"stitch":{stitch},"color":"#000000"}}]}}"##
                ))
                .unwrap(),
            )
            .unwrap()
            .warnings
        };
        let oval = r#"{"type":"ellipse","cx":0,"cy":0,"rx":25,"ry":16}"#;
        let has = |w: Vec<String>, s: &str| w.iter().any(|w| w.contains(s));
        assert!(has(
            warns(oval, r#"{"type":"fill","underlay":true,"border_mm":0.3}"#),
            "too narrow"
        ));
        assert!(has(
            warns(oval, r#"{"type":"satin","width_mm":0.5}"#),
            "too narrow"
        ));
        assert!(warns(oval, r#"{"type":"fill","underlay":true,"border_mm":2.5}"#).is_empty());
        assert!(has(warns(oval, r#"{"type":"fill"}"#), "without underlay"));
        // A small fill, or a sparse one, sews fine without.
        let small = r#"{"type":"ellipse","cx":0,"cy":0,"rx":10,"ry":10}"#;
        assert!(warns(small, r#"{"type":"fill"}"#).is_empty());
        assert!(!has(
            warns(oval, r#"{"type":"fill","density_mm":0.7}"#),
            "without underlay"
        ));
    }

    #[test]
    fn untrimmed_long_jumps_are_counted() {
        let mk = |trim: bool, gap: f64| {
            Project::from_json(&format!(
                r##"{{"settings":{{"trim_jumps":{trim}}},"objects":[
                {{"geometry":{{"type":"polyline","points":[[0,0],[10,0]]}},"stitch":{{"type":"running"}},"color":"#000000"}},
                {{"geometry":{{"type":"polyline","points":[[{a},0],[{b},0]]}},"stitch":{{"type":"running"}},"color":"#000000"}}]}}"##,
                a = 10.0 + gap,
                b = 20.0 + gap
            ))
            .unwrap()
        };
        let loose = |p: &Project| {
            compile(p)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("loose thread"))
        };
        assert!(loose(&mk(false, 20.0)));
        assert!(!loose(&mk(true, 20.0)), "trimmed");
        assert!(!loose(&mk(false, 2.0)), "shorter than the trim threshold");
        // The move from the hoop center to the first stitch leaves no thread.
        let far = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"polyline","points":[[40,40],[50,40]]},"stitch":{"type":"running"},"color":"#000000"}]}"##,
        )
        .unwrap();
        assert!(!loose(&far));
    }

    #[test]
    fn locks_surround_a_trim() {
        let json = r##"{"settings":{"trim_jumps":true},"objects":[
          {"geometry":{"type":"polyline","points":[[0,0],[10,0]]},"stitch":{"type":"running"},"color":"#000000"},
          {"geometry":{"type":"polyline","points":[[30,0],[40,0]]},"stitch":{"type":"running"},"color":"#000000"}]}"##;
        let ops = compile(&Project::from_json(json).unwrap())
            .unwrap()
            .design
            .ops;
        let trim = ops.iter().position(|o| *o == Op::Trim).expect("a trim");
        // The thread end before the trim was tied off by the first object's own tie-off
        // (not doubled up), and the second object starts with a tie-in.
        assert_eq!(ops[trim - 1], Op::Stitch { x: 100, y: 0 });
        assert_eq!(ops[trim - 2], Op::Stitch { x: 92, y: 0 });
        assert_eq!(ops[trim + 1], Op::Jump { x: 300, y: 0 });
        assert_eq!(ops[trim + 2], Op::Stitch { x: 300, y: 0 });
        assert_eq!(ops[trim + 3], Op::Stitch { x: 308, y: 0 });
        assert_eq!(ops[trim + 4], Op::Stitch { x: 300, y: 0 });
    }

    fn text_project(text: &str, height: f64, stitch: &str) -> Project {
        Project::from_json(&format!(
            r##"{{"settings":{{"trim_jumps":true}},"objects":[{{"geometry":{{"type":"text","text":{text:?},"x":-20,"y":5,"height_mm":{height}}},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap()
    }

    #[test]
    fn satin_lettering_does_not_pile_needle_holes_where_strokes_meet() {
        for text in ["W", "S", "AWESOME", "Hex"] {
            let c = compile(&text_project(text, 15.0, r#"{"type":"satin"}"#)).unwrap();
            let spots = crowded_spots(&c.design);
            assert_eq!(spots, 0, "{text}: {spots} crowded spots");
            assert!(
                !c.warnings.iter().any(|w| w.contains("needle holes")),
                "{:?}",
                c.warnings
            );
        }
    }

    #[test]
    fn each_fixable_warning_goes_away_when_its_fix_is_applied() {
        let cases = [
            // A big fill without underlay.
            (
                r#"{"type":"rect","x":-20,"y":-20,"width":40,"height":40}"#,
                r#"{"type":"fill"}"#,
                "underlay",
            ),
            // Narrow satin.
            (
                r#"{"type":"polyline","points":[[0,0],[30,0]]}"#,
                r#"{"type":"satin","width_mm":0.6}"#,
                "narrow",
            ),
            // Too dense, and too sparse.
            (
                r#"{"type":"rect","x":0,"y":0,"width":10,"height":10}"#,
                r#"{"type":"fill","density_mm":0.15,"underlay":true}"#,
                "dense",
            ),
            (
                r#"{"type":"rect","x":0,"y":0,"width":10,"height":10}"#,
                r#"{"type":"fill","density_mm":1.5}"#,
                "sparse",
            ),
            // Wide satin.
            (
                r#"{"type":"polyline","points":[[0,0],[30,0]]}"#,
                r#"{"type":"satin","width_mm":9}"#,
                "snag",
            ),
        ];
        for (geometry, stitch, word) in cases {
            let mut p = Project::from_json(&format!(
                r##"{{"objects":[{{"geometry":{geometry},"stitch":{stitch},"color":"#000000"}}]}}"##
            ))
            .unwrap();
            let c = compile(&p).unwrap();
            let n = c
                .warnings
                .iter()
                .position(|w| w.contains(word))
                .unwrap_or_else(|| panic!("{word}: {:?}", c.warnings));
            let (_, fix) = c
                .fixes
                .iter()
                .find(|(k, _)| *k == n)
                .unwrap_or_else(|| panic!("{word} has no fix"));
            fix.apply(&mut p);
            let after = compile(&p).unwrap().warnings;
            assert!(!after.iter().any(|w| w.contains(word)), "{word}: {after:?}");
        }
        // Loose jumps: two squares far apart, trimming off.
        let mut p = Project::from_json(
            r##"{"objects":[
            {"geometry":{"type":"rect","x":-40,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":"#000000"},
            {"geometry":{"type":"rect","x":30,"y":0,"width":5,"height":5},"stitch":{"type":"running"},"color":"#000000"}]}"##,
        )
        .unwrap();
        let c = compile(&p).unwrap();
        let (_, fix) = c
            .fixes
            .iter()
            .find(|(_, f)| *f == Fix::TrimJumps)
            .expect("offered");
        fix.apply(&mut p);
        assert!(
            !compile(&p)
                .unwrap()
                .warnings
                .iter()
                .any(|w| w.contains("loose"))
        );
    }

    #[test]
    fn older_settings_can_take_the_recommended_ones() {
        let mut s = Settings::default();
        assert!(!s.has_recommended());
        s.satin_split_mm = 5.0;
        s.adopt_recommended();
        assert!(s.has_recommended());
        assert_eq!(s.satin_split_mm, 5.0, "a chosen split stays");
        assert!(Settings::recommended().has_recommended());
    }

    #[test]
    fn a_custom_area_is_labelled_with_the_smallest_hoop_that_holds_it() {
        use crate::model::HoopSpec;
        assert_eq!(HoopSpec::holding(100.0, 60.0), HoopSpec::H110x110);
        assert_eq!(HoopSpec::holding(120.0, 100.0), HoopSpec::H126x110);
        assert_eq!(HoopSpec::holding(130.0, 190.0), HoopSpec::H140x200);
        assert_eq!(HoopSpec::holding(900.0, 900.0), HoopSpec::H280x460);
        let p = Project::from_json(
            r##"{"custom_hoop_mm":[130,190],"objects":[{"geometry":{"type":"rect","x":-5,"y":-5,"width":10,"height":10},
            "stitch":{"type":"running"},"color":"#000000"}]}"##,
        )
        .unwrap();
        assert_eq!(compile(&p).unwrap().hoop, jef::Hoop::H140x200);
    }

    #[test]
    fn piled_up_needle_holes_are_reported() {
        let mut d = Design::default();
        for i in 0..20 {
            // Close together but each a new hole.
            d.ops.push(Op::Stitch { x: i % 5, y: i / 5 });
            d.ops.push(Op::Stitch {
                x: 30 + 10 * i,
                y: 0,
            });
        }
        assert_eq!(crowded_spots(&d), 1);
        // The same hole pierced again and again (lock stitches) is not a pile-up.
        let mut d = Design::default();
        for i in 0..20 {
            d.ops.push(Op::Stitch { x: 0, y: 0 });
            d.ops.push(Op::Stitch {
                x: 30 + 10 * i,
                y: 0,
            });
        }
        assert_eq!(crowded_spots(&d), 0);
    }

    #[test]
    fn text_compiles_to_stitches_inside_its_outline() {
        let p = text_project("Hi", 12.0, r#"{"type":"fill"}"#);
        let c = compile(&p).unwrap();
        assert!(c.stats.stitches > 150, "{}", c.stats.stitches);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        // 12 mm caps on a baseline at y=5: ink spans y -7..5 (in 0.1 mm units: -70..50).
        let (_, min_y, _, max_y) = c.design.bounds().unwrap();
        assert!(
            min_y >= -75 && max_y <= 55 && max_y > 40,
            "y range {min_y}..{max_y}"
        );
    }

    #[test]
    fn the_hole_in_an_o_is_not_sewn_across() {
        let p = text_project("O", 20.0, r#"{"type":"fill","density_mm":0.5}"#);
        let rings = match &p.objects[0].geometry {
            crate::model::Geometry::Text { .. } => p.objects[0].geometry.rings(),
            _ => unreachable!(),
        };
        // The counter is the smaller of the two contours (their order isn't guaranteed).
        let area = |r: &Vec<[f64; 2]>| {
            (0..r.len())
                .map(|i| r[i][0] * r[(i + 1) % r.len()][1] - r[(i + 1) % r.len()][0] * r[i][1])
                .sum::<f64>()
                .abs()
                / 2.0
        };
        assert_eq!(rings.len(), 2);
        let hole = if area(&rings[0].0) < area(&rings[1].0) {
            &rings[0].0
        } else {
            &rings[1].0
        };
        // A stitch "crosses" the counter if its midpoint is inside the hole by a clear margin.
        // Connecting stitches between rows may clip the curved edge by a hair; that is fine.
        let crosses = |q: [f64; 2]| {
            let mut inside = false;
            let mut nearest = f64::INFINITY;
            for i in 0..hole.len() {
                let (a, b) = (hole[i], hole[(i + 1) % hole.len()]);
                if (a[1] > q[1]) != (b[1] > q[1])
                    && q[0] < a[0] + (q[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                {
                    inside = !inside;
                }
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let t = (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / (dx * dx + dy * dy))
                    .clamp(0.0, 1.0);
                nearest = nearest.min((q[0] - a[0] - t * dx).hypot(q[1] - a[1] - t * dy));
            }
            inside && nearest > 0.4
        };
        let ops = compile(&p).unwrap().design.ops;
        let mut prev: Option<(i32, i32)> = None;
        let mut checked = 0;
        for op in &ops {
            match *op {
                Op::Stitch { x, y } => {
                    if let Some(a) = prev {
                        let mid = [(a.0 + x) as f64 / 20.0, (a.1 + y) as f64 / 20.0];
                        assert!(
                            !crosses(mid),
                            "stitch {a:?} -> ({x},{y}) crosses the counter"
                        );
                        checked += 1;
                    }
                    prev = Some((x, y));
                }
                _ => prev = None,
            }
        }
        assert!(checked > 200);
    }

    #[test]
    fn small_filled_text_is_flagged_and_bad_text_is_rejected() {
        let tiny = compile(&text_project("Hi", 3.0, r#"{"type":"fill"}"#)).unwrap();
        assert_eq!(tiny.warnings.len(), 1);
        assert!(tiny.warnings[0].contains("rarely sews cleanly"));
        let outline = compile(&text_project("Hi", 3.0, r#"{"type":"running"}"#)).unwrap();
        assert!(outline.warnings.is_empty());
        assert!(matches!(
            compile(&text_project("   ", 10.0, r#"{"type":"fill"}"#)),
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            compile(&text_project("Hi", 0.0, r#"{"type":"fill"}"#)),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn trims_are_opt_in() {
        let json = |trim: bool| {
            format!(
                r##"{{"settings":{{"trim_jumps":{trim}}},"objects":[
                  {{"geometry":{{"type":"rect","x":0,"y":0,"width":5,"height":5}},"stitch":{{"type":"running"}},"color":"#000000"}},
                  {{"geometry":{{"type":"rect","x":30,"y":0,"width":5,"height":5}},"stitch":{{"type":"running"}},"color":"#000000"}}]}}"##
            )
        };
        assert_eq!(
            compile(&Project::from_json(&json(false)).unwrap())
                .unwrap()
                .stats
                .trims,
            0
        );
        assert_eq!(
            compile(&Project::from_json(&json(true)).unwrap())
                .unwrap()
                .stats
                .trims,
            1
        );
    }

    #[test]
    fn applique_makes_the_machine_stop_twice_with_same_thread_blocks() {
        let p = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"ellipse","cx":0,"cy":0,"rx":12,"ry":9},
                "stitch":{"type":"applique"},"color":{"jef":10}}]}"##,
        )
        .unwrap();
        let c = compile(&p).unwrap();
        assert_eq!(c.stats.color_changes, 2, "placement | tack-down | cover");
        assert_eq!(c.design.threads, vec![10, 10, 10]);
        assert!(c.steps[1].unwrap().contains("lay the fabric"));
        assert!(c.steps[2].unwrap().contains("trim"));
        let cross = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"rect","x":-10,"y":-10,"width":20,"height":20},
                "stitch":{"type":"cross"},"color":{"jef":10}}]}"##,
        )
        .unwrap();
        let c = compile(&cross).unwrap();
        assert!(
            c.stats.stitches > 200 && c.warnings.is_empty(),
            "{:?}",
            c.warnings
        );
    }

    #[test]
    fn a_border_can_have_its_own_thread() {
        let make = |extra: &str| {
            compile(
                &Project::from_json(&format!(
                    r#"{{"objects":[{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
                    "stitch":{{"type":"fill","border_mm":2{extra}}},"color":{{"jef":10}}}}]}}"#
                ))
                .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(make("").design.threads, vec![10]);
        let two = make(r#","border_color":{"jef":2}"#);
        assert_eq!(two.design.threads, vec![10, 2], "the fill, then its border");
        assert_eq!(two.design.color_changes(), 1);
        // Asking for the same thread doesn't stop the machine.
        assert_eq!(
            make(r#","border_color":{"jef":10}"#).design.threads,
            vec![10]
        );
    }

    #[test]
    fn hidden_objects_are_left_out_with_a_note() {
        let project = |hidden: [bool; 2]| {
            let [a, b] = hidden;
            Project::from_json(&format!(
                r#"{{"settings":{{"knockout":true,"group_colors":true,"optimize_order":true}},"objects":[
                {{"hidden":{a},"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},"stitch":{{"type":"fill"}},"color":{{"jef":10}}}},
                {{"hidden":{b},"geometry":{{"type":"rect","x":-12,"y":-12,"width":24,"height":24}},"stitch":{{"type":"fill"}},"color":{{"jef":2}}}}]}}"#
            ))
            .unwrap()
        };
        // The second covers the first completely, unless it is hidden.
        assert_eq!(
            compile(&project([false, false])).unwrap().design.threads,
            vec![2]
        );
        let c = compile(&project([false, true])).unwrap();
        assert_eq!(c.design.threads, vec![10]);
        assert!(
            c.warnings.iter().any(|w| w.contains("1 hidden object")),
            "{:?}",
            c.warnings
        );
        assert!(matches!(compile(&project([true, true])), Err(Error::Empty)));
        // The flag is only written when set.
        assert!(
            !project([false, false])
                .to_json()
                .unwrap()
                .contains("hidden")
        );
    }

    #[test]
    fn every_hoop_is_saved_by_its_size() {
        use crate::model::HoopSpec;
        for hoop in HoopSpec::ALL {
            let (w, h) = jef::Hoop::from(hoop).size_mm();
            let p = Project::from_json(&format!(r#"{{"hoop":"{w}x{h}","objects":[]}}"#)).unwrap();
            assert_eq!(p.hoop, hoop);
        }
    }
}
