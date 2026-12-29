//! Splitting a design for Janome's Giga Hoop (hoop D, 230 x 200 mm).
//!
//! The machine only reaches a hoop B field (140 x 200 mm) at a time. The Giga Hoop is sewn as two
//! files: the first in the right-hand field; then the hoop is taken off, turned half a revolution
//! and clipped back on, which brings the left-hand field under the needle, upside down. So the
//! second file is turned by 180 degrees. Each file is centered on its own field and written as an
//! ordinary hoop B design. The fields share a strip 50 mm wide in the middle of the hoop.
//!
//! Joins never line up perfectly, so as little as possible is cut. Whatever fits one field is sewn
//! whole in it. Wide fills are cut along one straight seam before they are stitched, so each side
//! gets proper rows; anything else is cut where the fewest stitches cross.
//!
//! Everything in the second file is sewn after everything in the first, so an object lying on
//! something of the second file has to go there too.

use crate::compile::{Compiled, assemble, measure};
use crate::generate::{Block, Pt, Run, plan_with_notes};
use crate::knockout;
use crate::model::{Geometry, Object, RunStyle, StitchSpec, UnderlayKind};
use crate::{Error, Project};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Distance of each field's center from the hoop's center.
const FIELD_MM: f64 = 45.0;
/// The strip both fields reach is this far either side of the middle.
pub const SHARED_MM: f64 = 25.0;
/// The outer edge of a field, and half its height.
const REACH_MM: f64 = 115.0;
const HALF_HEIGHT_MM: f64 = 100.0;
/// Each side of a cut runs this far past it, to hide a small misalignment.
const PAST_MM: f64 = 0.5;
/// Cut-off ends shorter than this are dropped.
const SCRAP_MM: f64 = 0.8;
/// A stitch run narrower than this is not worth cutting: it goes to one side whole.
const NARROW_MM: f64 = 20.0;
/// Stitch length of a fill's running lap, as in `generate`.
const LAP_LENGTH_MM: f64 = 2.5;

/// One of the two files.
pub struct Part {
    /// 1 is sewn first (the right-hand field), 2 second (the left-hand one, turned around).
    pub number: u8,
    pub compiled: Compiled,
}

/// `dir/name_1.jef` for part 1 of `dir/name.jef`.
pub fn part_path(path: &Path, number: u8) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = path.extension().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{stem}_{number}.{ext}"))
}

/// Divide the design between the two positions. A position with nothing to sew gets no part. Also
/// returns things worth telling the user.
pub fn split(project: &Project) -> Result<(Vec<Part>, Vec<String>), Error> {
    let chosen = project.settings.giga_cut_mm;
    if chosen.is_some_and(|x| !(-20.0..=20.0).contains(&x)) {
        return Err(Error::Invalid(
            "settings.giga_cut_mm must be between -20 and 20".into(),
        ));
    }
    let seam = chosen.unwrap_or_else(|| fill_seam(project));
    let (blocks, mut notes) = plan_with_notes(&cut_fills(project, seam))?;
    let sides = assign(&blocks, seam, chosen.is_some(), &mut notes);
    let mut parts = Vec::new();
    for (number, mut blocks) in (1u8..).zip(sides) {
        if project.settings.giga_marks && !blocks.is_empty() {
            blocks.insert(0, marks(seam, blocks[0].color));
        }
        let place = |p: Pt| match number {
            1 => [p[0] - FIELD_MM, p[1]],
            _ => [-(p[0] + FIELD_MM), -p[1]],
        };
        let blocks: Vec<Block> = blocks
            .into_iter()
            .map(|mut b| {
                for p in b.runs.iter_mut().flat_map(|r| &mut r.pts) {
                    *p = place(*p);
                }
                b
            })
            .collect();
        let design = assemble(&blocks, &project.settings);
        let Some(stats) = measure(&design) else {
            continue;
        };
        let (x0, y0, x1, y1) = design.bounds().ok_or(Error::Empty)?;
        let (w, h) = (
            ((REACH_MM - FIELD_MM) * 10.0) as i32,
            (HALF_HEIGHT_MM * 10.0) as i32,
        );
        if -x0 > w || x1 > w || -y0 > h || y1 > h {
            return Err(Error::Invalid(
                "the design reaches outside the Giga Hoop (230x200 mm)".into(),
            ));
        }
        parts.push(Part {
            number,
            compiled: Compiled {
                design,
                hoop: jef::Hoop::H140x200,
                stats,
                warnings: Vec::new(),
                steps: blocks.iter().map(|b| b.note).collect(),
                fixes: Vec::new(),
            },
        });
    }
    if parts.is_empty() {
        return Err(Error::Empty);
    }
    Ok((parts, notes))
}

type Box2 = (Pt, Pt);
type Rings = Vec<Vec<Pt>>;

fn join(a: Box2, b: Box2) -> Box2 {
    (
        [a.0[0].min(b.0[0]), a.0[1].min(b.0[1])],
        [a.1[0].max(b.1[0]), a.1[1].max(b.1[1])],
    )
}

fn box_of(pts: &[Pt]) -> Option<Box2> {
    pts.iter().map(|&p| (p, p)).reduce(join)
}

/// How far two boxes overlap on the axis where they overlap least (negative if apart).
fn overlap(a: Box2, b: Box2) -> f64 {
    (a.1[0].min(b.1[0]) - a.0[0].max(b.0[0])).min(a.1[1].min(b.1[1]) - a.0[1].max(b.0[1]))
}

/// Indices of `boxes` in groups whose boxes touch, directly or through others, in order.
fn clusters(boxes: &[Box2]) -> Vec<Vec<usize>> {
    let mut out: Vec<(Box2, Vec<usize>)> = Vec::new();
    for (i, &b) in boxes.iter().enumerate() {
        let (mut b, mut members) = (b, vec![i]);
        while let Some(k) = out.iter().position(|(o, _)| overlap(*o, b) >= 0.0) {
            let (o, more) = out.swap_remove(k);
            b = join(b, o);
            members.extend(more);
        }
        out.push((b, members));
    }
    let mut out: Vec<Vec<usize>> = out
        .into_iter()
        .map(|(_, mut m)| {
            m.sort_unstable();
            m
        })
        .collect();
    out.sort_by_key(|m| m[0]);
    out
}

/// Whether something from `lo` to `hi` (x) is out of reach of both fields.
fn too_wide(b: Box2) -> bool {
    b.0[0] < -SHARED_MM && b.1[0] > SHARED_MM
}

// ---- wide fills, cut as shapes -------------------------------------------------------

/// The outlines a fill's stitches stay inside, and its separate parts, if any part is too wide
/// for one field.
fn wide_fill(project: &Project, o: &Object) -> Option<(Rings, Vec<Vec<usize>>)> {
    let StitchSpec::Fill {
        border_mm,
        inset_mm,
        ..
    } = o.stitch
    else {
        return None;
    };
    if o.hidden {
        return None;
    }
    let st = &project.settings;
    let pull = o.pull_mm.unwrap_or(st.pull_compensation_mm);
    let rings: Vec<Vec<Pt>> = o.geometry.rings().into_iter().map(|r| r.0).collect();
    // As `generate` does: stop under the satin border, then apply the inset.
    let under = border_mm / 2.0 + pull.max(0.0) - st.knockout_overlap_mm;
    let back = if border_mm > 0.0 { under.max(0.0) } else { 0.0 } + inset_mm;
    let rings = knockout::rings_of(&knockout::offset(&knockout::region(&rings), -back));
    let boxes: Vec<Box2> = rings.iter().filter_map(|r| box_of(r)).collect();
    let parts = clusters(&boxes);
    let wide = parts.iter().any(|p| {
        p.iter()
            .map(|&i| boxes[i])
            .reduce(join)
            .is_some_and(too_wide)
    });
    wide.then_some((rings, parts))
}

/// The x extents of every separate part (a letter, say) of the visible objects, with the width
/// of the stitching around its outline.
fn extents(project: &Project) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for o in project.objects.iter().filter(|o| !o.hidden) {
        let text = matches!(o.geometry, Geometry::Text { .. });
        let around = match o.stitch {
            StitchSpec::Satin { width_mm, .. } if !text => width_mm / 2.0,
            StitchSpec::Fill { border_mm, .. } => border_mm / 2.0,
            _ => 0.0,
        } + PAST_MM;
        let rings = o.geometry.rings();
        let boxes: Vec<Box2> = rings.iter().filter_map(|r| box_of(&r.0)).collect();
        for part in clusters(&boxes) {
            if let Some(b) = part.into_iter().map(|i| boxes[i]).reduce(join) {
                out.push((b.0[0] - around, b.1[0] + around));
            }
        }
    }
    out
}

/// Where to cut the wide fills: the x (mm) in the shared strip where the least fill is cut. A cut
/// is avoided if something lies across it that can't be sewn whole on the left, because the
/// left half of the fill would be sewn over it.
fn fill_seam(project: &Project) -> f64 {
    let wide: Vec<Rings> = project
        .objects
        .iter()
        .filter_map(|o| wide_fill(project, o))
        .map(|(rings, _)| rings)
        .collect();
    let height_at = |x: f64| -> f64 {
        wide.iter()
            .map(|rings| {
                let mut ys: Vec<f64> = rings
                    .iter()
                    .flat_map(|r| (0..r.len()).map(move |i| (r[i], r[(i + 1) % r.len()])))
                    .filter(|(a, b)| (a[0] > x) != (b[0] > x))
                    .map(|(a, b)| a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]))
                    .collect();
                ys.sort_by(f64::total_cmp);
                ys.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|y| y[1] - y[0])
                    .sum::<f64>()
            })
            .sum()
    };
    let parts = extents(project);
    let caught = |x: f64| {
        parts
            .iter()
            .filter(|(lo, hi)| *lo >= -SHARED_MM && *lo < x && *hi > SHARED_MM)
            .count() as f64
    };
    // A little is added for distance from the middle, so near ties stay central.
    (-20..=20)
        .map(f64::from)
        .map(|x| {
            (
                x,
                height_at(x + 0.013) + 0.05 * x.abs() + 1000.0 * caught(x),
            )
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0.0, |b| b.0)
}

/// The project with every too-wide fill replaced by a right and a left half, and its border as
/// an object of its own.
fn cut_fills(project: &Project, seam: f64) -> Project {
    let mut out = project.clone();
    // Fills under other fills must be cut away: the lower one may be sewn later now.
    out.settings.knockout = true;
    out.objects.clear();
    for o in &project.objects {
        let Some((rings, parts)) = wide_fill(project, o) else {
            out.objects.push(o.clone());
            continue;
        };
        let (mut right, mut left) = (Vec::new(), Vec::new());
        for part in parts {
            let part: Vec<Vec<Pt>> = part.into_iter().map(|i| rings[i].clone()).collect();
            let Some(b) = part.iter().filter_map(|r| box_of(r)).reduce(join) else {
                continue;
            };
            if too_wide(b) {
                let far = 1.0e4;
                right.extend(knockout::clip_box(
                    &part,
                    [seam - PAST_MM, -far],
                    [far, far],
                ));
                left.extend(knockout::clip_box(
                    &part,
                    [-far, -far],
                    [seam + PAST_MM, far],
                ));
            } else if b.0[0] >= seam {
                right.extend(part);
            } else if b.1[0] <= SHARED_MM {
                left.extend(part);
            } else {
                right.extend(part);
            }
        }
        for rings in [right, left] {
            if rings.is_empty() {
                continue;
            }
            let mut half = o.clone();
            half.geometry = Geometry::Compound { rings };
            if let StitchSpec::Fill {
                border_mm,
                outline,
                inset_mm,
                ..
            } = &mut half.stitch
            {
                (*border_mm, *outline, *inset_mm) = (0.0, false, 0.0);
            }
            out.objects.push(half);
        }
        out.objects.extend(borders(o, &project.settings));
    }
    out
}

/// The running lap and satin border of a fill, as objects around its full outline.
fn borders(o: &Object, st: &crate::model::Settings) -> Vec<Object> {
    let StitchSpec::Fill {
        density_mm,
        underlay_mm,
        outline,
        border_mm,
        border_density_mm,
        border_underlay,
        ref border_color,
        ..
    } = o.stitch
    else {
        return Vec::new();
    };
    let around = |stitch| Object {
        geometry: Geometry::Compound {
            rings: o.geometry.rings().into_iter().map(|r| r.0).collect(),
        },
        stitch,
        color: border_color.clone().unwrap_or_else(|| o.color.clone()),
        pull_mm: Some(o.pull_mm.unwrap_or(st.pull_compensation_mm)),
        ..o.clone()
    };
    let mut out = Vec::new();
    if outline {
        out.push(Object {
            pull_mm: None,
            ..around(StitchSpec::Running {
                length_mm: LAP_LENGTH_MM,
                centerline: false,
                style: RunStyle::Plain,
                motif: Default::default(),
                motif_mm: 5.0,
            })
        });
    }
    if border_mm > 0.0 {
        out.push(around(StitchSpec::Satin {
            width_mm: border_mm,
            density_mm: border_density_mm.unwrap_or(density_mm),
            underlay: border_underlay,
            underlay_kind: if border_mm > 3.0 {
                UnderlayKind::EdgeAndZigzag
            } else {
                UnderlayKind::CenterRun
            },
            underlay_mm,
        }));
    }
    out
}

// ---- everything else, divided as stitches --------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Right,
    Left,
}

/// Where stitches have been sewn, on a grid of `CELL_MM` squares.
#[derive(Default)]
struct Sewn(HashSet<(i32, i32)>);

const CELL_MM: f64 = 0.5;

impl Sewn {
    fn cell(p: Pt) -> (i32, i32) {
        (
            (p[0] / CELL_MM).floor() as i32,
            (p[1] / CELL_MM).floor() as i32,
        )
    }

    /// Points along a stitched line, close enough together to touch every cell it crosses.
    fn along(pts: &[Pt]) -> impl Iterator<Item = Pt> + '_ {
        pts.windows(2).flat_map(|w| {
            let (a, b) = (w[0], w[1]);
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / (CELL_MM / 2.0)).ceil() as usize;
            (0..=n).map(move |k| {
                let t = k as f64 / n.max(1) as f64;
                [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
            })
        })
    }

    fn add(&mut self, pts: &[Pt]) {
        self.0.extend(Self::along(pts).map(Self::cell));
    }

    /// Whether a line runs over these stitches. The narrow strip that both sides of a cut sew
    /// does not count, so there must also be stitches a little further right.
    fn under(&self, pts: &[Pt]) -> bool {
        !self.0.is_empty()
            && Self::along(pts).any(|p| {
                self.0.contains(&Self::cell(p))
                    && self.0.contains(&Self::cell([p[0] + 3.0 * PAST_MM, p[1]]))
            })
    }
}

/// A run (or a piece of one) bound for a side: its place in the plan, its block, and itself.
type Placed = (usize, usize, Run);

/// Share the planned stitches out over the two sides (right first).
/// `fixed`: cut everything at `seam`, rather than where fewest stitches cross.
fn assign(blocks: &[Block], seam: f64, fixed: bool, notes: &mut Vec<String>) -> [Vec<Block>; 2] {
    let runs: Vec<(usize, &Run, Box2)> = blocks
        .iter()
        .enumerate()
        .flat_map(|(b, block)| block.runs.iter().map(move |r| (b, r)))
        .filter_map(|(b, r)| Some((b, r, box_of(&r.pts)?)))
        .collect();
    let mut sides: [Vec<Placed>; 2] = [Vec::new(), Vec::new()];
    // Where the left side has been sewn on: what lies over it must not be sewn before it.
    let mut left_sewn = Sewn::default();
    let mut buried = false;
    let mut start = 0;
    while start < runs.len() {
        let object = runs[start].1.object;
        let count = runs[start..]
            .iter()
            .take_while(|r| r.1.object == object)
            .count();
        let all: Vec<usize> = (start..start + count).collect();
        start += count;
        let bounds = |ids: &[usize]| ids.iter().map(|&i| runs[i].2).reduce(join);
        let whole_side = |ids: &[usize], left_sewn: &Sewn| {
            let b = bounds(ids)?;
            let on_left = ids.iter().any(|&i| left_sewn.under(&runs[i].1.pts));
            let right_ok = b.0[0] >= -SHARED_MM;
            let left_ok = b.1[0] <= SHARED_MM;
            match (right_ok, left_ok) {
                (true, true) if on_left || b.0[0] + b.1[0] < 2.0 * seam => Some(Side::Left),
                (true, _) if !on_left => Some(Side::Right),
                (_, true) => Some(Side::Left),
                // Over something on the left but reaching too far right: cut it.
                _ => None,
            }
        };
        // The whole object on one side if possible, or else its separate parts (letters).
        let groups = if whole_side(&all, &left_sewn).is_some() {
            vec![all]
        } else {
            let boxes: Vec<Box2> = all.iter().map(|&i| runs[i].2).collect();
            clusters(&boxes)
                .into_iter()
                .map(|c| c.into_iter().map(|k| all[k]).collect())
                .collect()
        };
        let mut new_left: Vec<Vec<Pt>> = Vec::new();
        let mut put = |side: Side, i: usize, run: Run| {
            match side {
                Side::Left => new_left.push(run.pts.clone()),
                Side::Right => buried = buried || left_sewn.under(&run.pts),
            }
            sides[side as usize].push((i, runs[i].0, run));
        };
        for group in groups {
            if let Some(side) = whole_side(&group, &left_sewn) {
                for i in group {
                    put(side, i, runs[i].1.clone());
                }
                continue;
            }
            let pts: Vec<&[Pt]> = group.iter().map(|&i| runs[i].1.pts.as_slice()).collect();
            let cut = if fixed { seam } else { best_cut(&pts, seam) };
            for i in group {
                let (_, run, b) = runs[i];
                let middle = (b.0[0] + b.1[0]) / 2.0;
                let narrow = b.1[0] - b.0[0] < NARROW_MM;
                if b.0[0] >= cut - PAST_MM || (narrow && middle >= cut && b.0[0] >= -SHARED_MM) {
                    put(Side::Right, i, run.clone());
                } else if b.1[0] <= cut + PAST_MM || (narrow && b.1[0] <= SHARED_MM) {
                    put(Side::Left, i, run.clone());
                } else {
                    for (side, sign) in [(Side::Right, 1.0), (Side::Left, -1.0)] {
                        for pts in beyond(&run.pts, cut - sign * PAST_MM, sign) {
                            put(
                                side,
                                i,
                                Run {
                                    pts,
                                    lock_start: true,
                                    lock_end: true,
                                    object: run.object,
                                },
                            );
                        }
                    }
                }
            }
        }
        for pts in &new_left {
            left_sewn.add(pts);
        }
    }
    if buried {
        notes.push(
            "something sewn in part 2 may cover part of an object from part 1 that should be on top; check where they meet"
                .into(),
        );
    }
    sides.map(|side| gather(blocks, side))
}

/// Half the length of an alignment cross's arms, and how far it sits from the top and bottom.
const MARK_MM: f64 = 3.0;
const MARK_INSET_MM: f64 = 10.0;
pub const MARK_NOTE: &str = "Alignment marks: on part 2, check they land on part 1's marks before sewing on (re-hoop if not), then unpick them";

/// Two small crosses on the cut, near the top and bottom of the hoop, in hoop coordinates.
fn marks(seam: f64, color: u8) -> Block {
    let y = HALF_HEIGHT_MM - MARK_INSET_MM;
    let cross = |cy: f64| Run {
        pts: vec![
            [seam - MARK_MM, cy],
            [seam + MARK_MM, cy],
            [seam, cy],
            [seam, cy - MARK_MM],
            [seam, cy + MARK_MM],
        ],
        lock_start: false,
        lock_end: false,
        object: 0,
    };
    Block {
        color,
        runs: vec![cross(-y), cross(y)],
        note: Some(MARK_NOTE),
    }
}

/// The x in the shared strip, not left of `seam`, that the fewest stitches cross.
fn best_cut(runs: &[&[Pt]], seam: f64) -> f64 {
    let crossings = |x: f64| {
        runs.iter()
            .flat_map(|r| r.windows(2))
            .filter(|w| (w[0][0] > x) != (w[1][0] > x))
            .count()
    };
    let steps = ((SHARED_MM - 1.0 - seam) * 2.0) as i32;
    (0..=steps)
        .map(|k| seam + f64::from(k) / 2.0)
        // Both edges of the overlap count, as each side is cut at its own.
        .map(|x| (x, crossings(x - PAST_MM) + crossings(x + PAST_MM)))
        .min_by(|a, b| a.1.cmp(&b.1).then(a.0.abs().total_cmp(&b.0.abs())))
        .map_or(seam, |b| b.0)
}

/// The pieces of a line right of `x` (`sign` 1) or left of it (-1).
fn beyond(pts: &[Pt], x: f64, sign: f64) -> Vec<Vec<Pt>> {
    let inside = |p: Pt| (p[0] - x) * sign >= 0.0;
    let mut out: Vec<Vec<Pt>> = Vec::new();
    let mut now: Vec<Pt> = Vec::new();
    for (k, &p) in pts.iter().enumerate() {
        if k > 0 && inside(p) != inside(pts[k - 1]) {
            let q = pts[k - 1];
            let edge = [x, q[1] + (p[1] - q[1]) * (x - q[0]) / (p[0] - q[0])];
            now.push(edge);
            if !inside(p) {
                out.push(std::mem::take(&mut now));
            }
        }
        if inside(p) {
            now.push(p);
        }
    }
    out.push(now);
    out.retain(|r| {
        r.windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum::<f64>()
            >= SCRAP_MM
    });
    out
}

/// One side's runs as blocks, locking the thread wherever a neighbouring run went elsewhere.
fn gather(blocks: &[Block], mut side: Vec<Placed>) -> Vec<Block> {
    side.sort_by_key(|p| p.0); // stable: pieces of one run stay in order
    let n = side.len();
    for k in 0..n {
        if k == 0 || side[k - 1].0 + 1 != side[k].0 {
            side[k].2.lock_start = true;
            if k > 0 {
                side[k - 1].2.lock_end = true;
            }
        }
    }
    if let Some(last) = side.last_mut() {
        last.2.lock_end = true;
    }
    let mut out: Vec<(usize, Block)> = Vec::new();
    for (_, b, run) in side {
        match out.last_mut() {
            // The same block, or the next of the same thread with no stop between.
            Some((from, last))
                if *from == b || (last.color == blocks[b].color && blocks[b].note.is_none()) =>
            {
                *from = b;
                last.runs.push(run);
            }
            _ => out.push((
                b,
                Block {
                    color: blocks[b].color,
                    runs: vec![run],
                    note: blocks[b].note,
                },
            )),
        }
    }
    out.into_iter().map(|(_, b)| b).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jef::Op;

    fn project(objects: &str) -> Project {
        Project::from_json(&format!(
            r#"{{"hoop":"230x200","settings":{{"lock_stitches":false}},"objects":[{objects}]}}"#
        ))
        .unwrap()
    }

    fn rect(x: f64, y: f64, w: f64, h: f64, stitch: &str, jef: u8) -> String {
        format!(
            r#"{{"geometry":{{"type":"rect","x":{x},"y":{y},"width":{w},"height":{h}}},"stitch":{stitch},"color":{{"jef":{jef}}}}}"#
        )
    }

    /// Every stitch segment of a part, put back where it belongs in the hoop, with its thread.
    fn sewn(part: &Part) -> Vec<(u8, Pt, Pt)> {
        let back = |x: i32, y: i32| {
            let p = [f64::from(x) / 10.0, f64::from(y) / 10.0];
            match part.number {
                1 => [p[0] + FIELD_MM, p[1]],
                _ => [-p[0] - FIELD_MM, -p[1]],
            }
        };
        let d = &part.compiled.design;
        let (mut at, mut thread, mut out) = (back(0, 0), 0, Vec::new());
        for op in &d.ops {
            match *op {
                Op::Stitch { x, y } => {
                    out.push((d.threads[thread], at, back(x, y)));
                    at = back(x, y);
                }
                Op::Jump { x, y } => at = back(x, y),
                Op::ColorChange => thread += 1,
                Op::Trim => {}
            }
        }
        out
    }

    fn length(parts: &[Part]) -> f64 {
        parts
            .iter()
            .flat_map(sewn)
            .map(|(_, a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
            .sum()
    }

    fn in_field(part: &Part) {
        let (x0, y0, x1, y1) = part.compiled.design.bounds().unwrap();
        assert!(x0 >= -700 && x1 <= 700 && y0 >= -1000 && y1 <= 1000);
        assert_eq!(part.compiled.hoop, jef::Hoop::H140x200);
    }

    #[test]
    fn a_wide_fill_is_covered_by_the_two_halves_together() {
        let p = project(&rect(-110.0, -90.0, 220.0, 180.0, r#"{"type":"fill"}"#, 10));
        let (parts, notes) = split(&p).unwrap();
        assert_eq!(parts.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
        assert!(notes.is_empty(), "{notes:?}");
        parts.iter().for_each(in_field);
        for part in &parts {
            for (_, a, b) in sewn(part) {
                for q in [a, b] {
                    assert!(q[0].abs() < 110.6 && q[1].abs() < 90.6, "{q:?}");
                }
                // No stitch reaches across the seam by more than the overlap.
                if part.number == 1 {
                    assert!(a[0].min(b[0]) > -1.0);
                } else {
                    assert!(a[0].max(b[0]) < 1.0);
                }
            }
        }
        // As much thread as sewing it whole, plus a little overlap.
        let whole: f64 = plan_with_notes(&p)
            .unwrap()
            .0
            .iter()
            .flat_map(|b| &b.runs)
            .flat_map(|r| r.pts.windows(2))
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        let ratio = length(&parts) / whole;
        assert!((1.0..1.03).contains(&ratio), "{ratio}");
        // And without a jump for every row.
        assert!(parts.iter().all(|p| p.compiled.stats.jumps < 5));
    }

    #[test]
    fn the_second_file_is_turned_around_in_its_own_field() {
        // A small mark at the top left of the hoop.
        let p = project(&rect(-100.0, -90.0, 10.0, 5.0, r#"{"type":"running"}"#, 3));
        let (parts, _) = split(&p).unwrap();
        assert_eq!(parts.len(), 1, "nothing to sew on the right");
        assert_eq!(parts[0].number, 2);
        // x -100..-90 is 55..45 left of that field's center; turned, 45..55 right of it.
        assert_eq!(
            parts[0].compiled.design.bounds().unwrap(),
            (450, 850, 550, 900)
        );
    }

    #[test]
    fn the_cut_can_be_put_where_the_user_wants_it() {
        let mut p = project(
            r#"{"geometry":{"type":"polyline","points":[[-110,0],[110,0]]},"stitch":{"type":"running"},"color":{"jef":1}}"#,
        );
        p.settings.giga_cut_mm = Some(12.0);
        let (parts, _) = split(&p).unwrap();
        let right_start = sewn(&parts[0])
            .into_iter()
            .flat_map(|(_, a, b)| [a[0], b[0]])
            .fold(f64::INFINITY, f64::min);
        assert!(
            (right_start - (12.0 - PAST_MM)).abs() < 0.2,
            "{right_start}"
        );
        p.settings.giga_cut_mm = Some(30.0);
        assert!(split(&p).is_err(), "outside the shared strip");
    }

    #[test]
    fn alignment_marks_start_both_parts_at_the_same_place_in_the_hoop() {
        let mut p = project(&rect(-110.0, -90.0, 220.0, 180.0, r#"{"type":"fill"}"#, 10));
        p.settings.giga_marks = true;
        let (parts, _) = split(&p).unwrap();
        assert_eq!(parts.len(), 2);
        let first: Vec<Vec<(Pt, Pt)>> = parts
            .iter()
            .map(|part| {
                sewn(part)
                    .into_iter()
                    .take(10)
                    .map(|(_, a, b)| (a, b))
                    .collect()
            })
            .collect();
        // The same crosses in hoop coordinates, near the top and bottom, on the cut.
        for part in &first {
            let ys: Vec<f64> = part.iter().map(|(_, b)| b[1]).collect();
            assert!(
                ys.iter()
                    .any(|y| (y.abs() - (HALF_HEIGHT_MM - MARK_INSET_MM)).abs() < MARK_MM + 0.1)
            );
        }
        let ends = |segs: &[(Pt, Pt)]| -> Vec<(i64, i64)> {
            let mut v: Vec<(i64, i64)> = segs
                .iter()
                .map(|(_, b)| ((b[0] * 10.0).round() as i64, (b[1] * 10.0).round() as i64))
                .collect();
            v.sort();
            v.dedup();
            v
        };
        assert_eq!(ends(&first[0]), ends(&first[1]));
        // And the machine stops after them.
        assert!(parts.iter().all(|p| p.compiled.steps[0] == Some(MARK_NOTE)));
    }

    #[test]
    fn small_objects_are_never_cut_even_in_the_middle() {
        let p = project(&rect(-20.0, -20.0, 40.0, 40.0, r#"{"type":"fill"}"#, 10));
        assert_eq!(split(&p).unwrap().0.len(), 1);
    }

    #[test]
    fn a_long_line_is_cut_once_and_both_ends_meet() {
        let p = project(
            r#"{"geometry":{"type":"polyline","points":[[-110,0],[110,0]]},"stitch":{"type":"running"},"color":{"jef":1}}"#,
        );
        let (parts, _) = split(&p).unwrap();
        let reach: Vec<(f64, f64)> = parts
            .iter()
            .map(|p| {
                let xs = || sewn(p).into_iter().flat_map(|(_, a, b)| [a[0], b[0]]);
                (
                    xs().fold(f64::INFINITY, f64::min),
                    xs().fold(f64::NEG_INFINITY, f64::max),
                )
            })
            .collect();
        assert_eq!(parts.len(), 2);
        let (right, left) = (reach[0], reach[1]);
        assert!((right.1 - 110.0).abs() < 0.1 && (left.0 + 110.0).abs() < 0.1);
        let lap = left.1 - right.0;
        assert!((0.5..1.5).contains(&lap), "they overlap by {lap}");
        assert!(parts.iter().all(|p| p.compiled.stats.jumps == 1));
    }

    #[test]
    fn letters_of_wide_text_stay_whole() {
        let p = project(
            r#"{"geometry":{"type":"text","text":"EMBROIDERY","x":-105,"y":10,"height_mm":20},"stitch":{"type":"fill"},"color":{"jef":1}}"#,
        );
        let b = p.objects[0].geometry.bounds().unwrap();
        assert!(b.0[0] < -30.0 && b.1[0] > 30.0 && b.1[0] < 115.0, "{b:?}");
        let (parts, _) = split(&p).unwrap();
        assert_eq!(parts.len(), 2);
        parts.iter().for_each(in_field);
        // A gap between letters separates the sides.
        let edge = |n: usize, f: fn(f64, f64) -> f64, from: f64| {
            sewn(&parts[n])
                .into_iter()
                .flat_map(|(_, a, b)| [a[0], b[0]])
                .fold(from, f)
        };
        let (right, left) = (
            edge(0, f64::min, f64::INFINITY),
            edge(1, f64::max, f64::NEG_INFINITY),
        );
        assert!(right > left, "{right} {left}");
    }

    #[test]
    fn what_lies_on_a_wide_fill_is_never_sewn_before_it() {
        // Satin over the left half of a wide fill, and one over its middle.
        let satin = r#"{"type":"satin","width_mm":3}"#;
        let p = project(
            &[
                rect(-110.0, -90.0, 220.0, 180.0, r#"{"type":"fill"}"#, 10),
                rect(-80.0, -20.0, 30.0, 30.0, satin, 2),
                rect(-10.0, -20.0, 25.0, 30.0, satin, 3),
                rect(40.0, -20.0, 30.0, 30.0, satin, 4),
                rect(-90.0, -60.0, 180.0, 130.0, satin, 5),
            ]
            .join(","),
        );
        let (parts, notes) = split(&p).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        parts.iter().for_each(in_field);
        // Nothing but the fill may come after a thread that lies on it, at the same place.
        let on_top: Vec<Pt> = sewn(&parts[0])
            .into_iter()
            .filter(|s| s.0 != 10)
            .map(|s| s.2)
            .collect();
        for (_, a, b) in sewn(&parts[1]).into_iter().filter(|s| s.0 == 10) {
            let covered = on_top
                .iter()
                .filter(|q| q[0] < a[0].max(b[0]) - 1.1 && q[0] > a[0].min(b[0]) + 1.1)
                .any(|q| (q[1] - a[1]).abs() < 0.1);
            assert!(!covered, "{a:?} {b:?}");
        }
        let threads = |n: usize| parts[n].compiled.design.threads.clone();
        assert!(threads(1).contains(&2) && !threads(0).contains(&2));
        assert!(threads(0).contains(&4) && !threads(1).contains(&4));
        assert!(threads(0).contains(&3) != threads(1).contains(&3), "whole");
        assert!(threads(0).contains(&5) && threads(1).contains(&5), "cut");
    }

    #[test]
    fn letters_over_a_wide_fill_are_not_buried_by_its_second_half() {
        // On an oval the shortest cut is far from the middle, through one of the letters.
        let p = project(
            r#"{"geometry":{"type":"ellipse","cx":0,"cy":0,"rx":108,"ry":90},"stitch":{"type":"fill"},"color":{"jef":10}},
            {"geometry":{"type":"text","text":"GIGA HOOP","x":-80,"y":40,"height_mm":17},"stitch":{"type":"satin","width_mm":2},"color":{"jef":1}}"#,
        );
        let (parts, notes) = split(&p).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        parts.iter().for_each(in_field);
        assert!(parts.iter().all(|p| p.compiled.design.threads.contains(&1)));
    }

    #[test]
    fn a_wide_fill_keeps_its_border_around_the_outside_only() {
        let p = project(&rect(
            -100.0,
            -80.0,
            200.0,
            160.0,
            r#"{"type":"fill","border_mm":3,"border_color":{"jef":2}}"#,
            10,
        ));
        let (parts, _) = split(&p).unwrap();
        for part in &parts {
            assert_eq!(part.compiled.design.threads, vec![10, 2]);
            for (thread, a, _) in sewn(part).into_iter().skip(1) {
                let edge = (a[0].abs() - 100.0).abs() < 2.2 || (a[1].abs() - 80.0).abs() < 2.2;
                assert!(thread != 2 || edge, "border at {a:?}");
            }
        }
    }

    #[test]
    fn a_design_outside_the_hoop_is_refused() {
        let p = project(&rect(-130.0, -20.0, 40.0, 40.0, r#"{"type":"fill"}"#, 10));
        assert!(split(&p).is_err());
        assert!(matches!(split(&project("")), Err(Error::Empty)));
    }

    #[test]
    fn part_files_are_numbered() {
        assert_eq!(
            part_path(Path::new("a/rose.jef"), 2),
            Path::new("a/rose_2.jef")
        );
    }
}
