//! Turns shapes plus stitch settings into stitch runs, in millimetres.
//!
//! A *run* is a sequence of points sewn one after another with no jump in
//! between. Everything here is geometry; rounding to machine units and jump
//! handling happen in [`crate::compile`].

use crate::Error;
use crate::model::{
    FillStyle, Geometry, Motif, Project, RunStyle, Stagger, StitchSpec, TackStyle, UnderlayKind,
};

pub type Pt = [f64; 2];

/// Consecutive objects of the same color share a block (no color change between them).
#[derive(Debug, Clone)]
pub struct Block {
    pub color: u8,
    pub runs: Vec<Run>,
    /// What to do at the machine when this block starts (appliqué stops).
    pub note: Option<&'static str>,
}

/// One connected sequence of stitch points.
#[derive(Debug, Clone)]
pub struct Run {
    pub pts: Vec<Pt>,
    /// First run of an object: it gets a tie-in (lock) stitch when locks are enabled.
    pub lock_start: bool,
    /// Last run of an object: it gets a tie-off.
    pub lock_end: bool,
    /// Index of the object this belongs to.
    pub object: usize,
}

struct Ring {
    pts: Vec<Pt>,
    closed: bool,
}

fn invalid<T>(index: usize, msg: impl std::fmt::Display) -> Result<T, Error> {
    Err(Error::Invalid(format!("object {index}: {msg}")))
}

/// Objects closer than this (mm) are treated as possibly overlapping when grouping colors.
const ORDER_MARGIN_MM: f64 = 1.0;

/// The area an object's stitches can reach: its bounding box, grown by half a satin's width.
fn sewn_area(o: &crate::model::Object) -> Option<(Pt, Pt)> {
    let (lo, hi) = o.geometry.bounds()?;
    let grow = match o.stitch {
        StitchSpec::Satin { width_mm, .. } => width_mm / 2.0,
        StitchSpec::Applique {
            width_mm,
            offset_mm,
            ..
        } => width_mm / 2.0 + offset_mm.max(0.0),
        StitchSpec::Fill {
            border_mm,
            inset_mm,
            ..
        } => (border_mm / 2.0).max(-inset_mm),
        StitchSpec::Running {
            style: RunStyle::Motif,
            motif_mm,
            ..
        } => motif_mm / 2.0,
        _ => 0.0,
    } + o.pull_mm.unwrap_or(0.0).max(0.0);
    Some(([lo[0] - grow, lo[1] - grow], [hi[0] + grow, hi[1] + grow]))
}

/// Whether a fill or satin is dense enough all over to hide what is under it.
fn hides(s: &StitchSpec) -> bool {
    matches!(
        *s,
        StitchSpec::Fill {
            style,
            density_mm,
            density_end_mm,
            ..
        } if style != FillStyle::Motif
            && density_mm.max(density_end_mm.unwrap_or(0.0)) <= COVER_DENSITY_MM
    ) || matches!(*s, StitchSpec::Satin { density_mm, .. } if density_mm <= COVER_DENSITY_MM)
}

/// Rows further apart than this let the fabric (or a fill below) show through.
const COVER_DENSITY_MM: f64 = 0.8;

/// A fill's area, kept to cut it by the fills sewn after it (see `crate::knockout`).
struct Cover {
    bbox: (Pt, Pt),
    region: Vec<Vec<Vec<Pt>>>,
    /// The region pulled in by the overlap margin: what it hides of the fills below it.
    shrunk: Vec<Vec<Vec<Pt>>>,
}

/// Generate the stitch runs for every object, grouped into color blocks.
pub fn plan(project: &Project) -> Result<Vec<Block>, Error> {
    plan_with_notes(project).map(|(blocks, _)| blocks)
}

/// Like [`plan`], plus notes about what was left out (an object completely covered by later
/// fills when `settings.knockout` is on).
pub fn plan_with_notes(project: &Project) -> Result<(Vec<Block>, Vec<String>), Error> {
    let max_stitch = project.settings.max_stitch_mm;
    let st = &project.settings;
    if !(st.lock_length_mm > 0.0
        && st.underlay_spacing_mm > 0.0
        && st.satin_underlay_length_mm > 0.0
        && st.min_text_height_mm >= 0.0)
    {
        return Err(Error::Invalid(
            "settings: lock_length_mm, underlay_spacing_mm and satin_underlay_length_mm must be positive".into(),
        ));
    }
    if !(max_stitch > 0.5) {
        return Err(Error::Invalid(
            "settings.max_stitch_mm must be greater than 0.5".into(),
        ));
    }
    if !st.pull_compensation_mm.is_finite() || st.pull_compensation_mm.abs() > 3.0 {
        return Err(Error::Invalid(
            "settings.pull_compensation_mm must be between -3 and 3".into(),
        ));
    }
    if !(0.2..=3.0).contains(&st.edge_underlay_inset_mm) {
        return Err(Error::Invalid(
            "settings.edge_underlay_inset_mm must be between 0.2 and 3".into(),
        ));
    }
    if !(0.0..=2.0).contains(&st.push_compensation_mm) {
        return Err(Error::Invalid(
            "settings.push_compensation_mm must be between 0 and 2".into(),
        ));
    }
    if let Some(i) = project
        .objects
        .iter()
        .position(|o| o.pull_mm.is_some_and(|v| !v.is_finite() || v.abs() > 3.0))
    {
        return invalid(i, "pull_mm must be between -3 and 3");
    }
    if !(st.join_gap_mm >= 0.0) || !st.join_gap_mm.is_finite() {
        return Err(Error::Invalid(
            "settings.join_gap_mm must be zero (off) or positive".into(),
        ));
    }
    if !st.satin_split_mm.is_finite() || st.satin_split_mm < 0.0 {
        return Err(Error::Invalid(
            "settings.satin_split_mm must be zero (off) or positive".into(),
        ));
    }
    let split = st.satin_split_mm;
    if !(st.knockout_overlap_mm >= 0.0) || !st.knockout_overlap_mm.is_finite() {
        return Err(Error::Invalid(
            "settings.knockout_overlap_mm must be zero or positive".into(),
        ));
    }
    let covers: Vec<Option<Cover>> = if st.knockout {
        project
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| {
                if o.hidden {
                    return None;
                }
                let rings = rings(i, &o.geometry).ok()?;
                let pts: Vec<Vec<Pt>> = rings.iter().map(|r| r.pts.clone()).collect();
                let region = match o.stitch {
                    StitchSpec::Fill { .. } => crate::knockout::region(&pts),
                    // Lettering and two-rail satin fill their outline.
                    StitchSpec::Satin { .. }
                        if matches!(o.geometry, Geometry::Text { .. } | Geometry::Rails { .. }) =>
                    {
                        crate::knockout::region(&pts)
                    }
                    StitchSpec::Satin { width_mm, .. } => crate::knockout::bands(
                        &rings
                            .iter()
                            .map(|r| (&r.pts[..], r.closed))
                            .collect::<Vec<_>>(),
                        width_mm,
                    ),
                    _ => return None,
                };
                Some(Cover {
                    bbox: crate::knockout::bbox(&pts)?,
                    shrunk: crate::knockout::shrink(&region, st.knockout_overlap_mm),
                    region,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut notes: Vec<String> = Vec::new();
    let mut blocks: Vec<Block> = Vec::new();
    // Where the needle is after the objects planned so far (only tracked when it is used).
    let mut at: Option<Pt> = None;
    let smart = st.smart_travel;
    let shown: Vec<usize> = (0..project.objects.len())
        .filter(|&i| !project.objects[i].hidden)
        .collect();
    if shown.len() < project.objects.len() && !shown.is_empty() {
        notes.push(format!(
            "{} hidden object(s) will not be sewn",
            project.objects.len() - shown.len()
        ));
    }
    let mut schedule = (st.group_colors || st.optimize_order).then(|| {
        let items: Vec<crate::order::Item> = shown
            .iter()
            .map(|&i| &project.objects[i])
            .map(|o| crate::order::Item {
                color: o.color.resolve().unwrap_or(0),
                bbox: sewn_area(o),
            })
            .collect();
        let outlines = if st.optimize_order {
            shown
                .iter()
                .map(|&i| &project.objects[i])
                .map(|o| o.geometry.rings().into_iter().flat_map(|r| r.0).collect())
                .collect()
        } else {
            Vec::new()
        };
        crate::order::Scheduler::new(
            items,
            outlines,
            ORDER_MARGIN_MM + st.knockout_overlap_mm,
            st.group_colors,
        )
    });
    let mut listed = shown.iter().copied();
    while let Some(i) = match &mut schedule {
        Some(s) => s.next(at).map(|k| shown[k]),
        None => listed.next(),
    } {
        let obj = &project.objects[i];
        let pull = obj.pull_mm.unwrap_or(st.pull_compensation_mm);
        let color = obj
            .color
            .resolve()
            .map_err(|e| Error::Invalid(format!("object {i}: {e}")))?;
        let rings = rings(i, &obj.geometry)?;
        // The part of a fill still visible after later fills are sewn over it.
        let mut visible: Option<Vec<Ring>> = None;
        if let Some(Some(me)) = covers.get(i)
            && matches!(obj.stitch, StitchSpec::Fill { .. })
        {
            let later: Vec<&Vec<Vec<Vec<Pt>>>> = covers[i + 1..]
                .iter()
                .zip(&project.objects[i + 1..])
                .filter(|(_, o)| hides(&o.stitch))
                .filter_map(|(c, _)| c.as_ref())
                .filter(|c| crate::knockout::boxes_overlap(me.bbox, c.bbox))
                .map(|c| &c.shrunk)
                .collect();
            if !later.is_empty() {
                let left = crate::knockout::visible(&me.region, &later);
                if left.is_empty() {
                    notes.push(format!(
                        "object {}: completely covered by later fills, so it was left out",
                        i + 1
                    ));
                    continue;
                }
                visible = Some(
                    left.into_iter()
                        .map(|pts| Ring { pts, closed: true })
                        .collect(),
                );
            }
        }
        let target: &[Ring] = visible.as_deref().unwrap_or(&rings);
        if let StitchSpec::Applique {
            width_mm,
            density_mm,
            ref guide_color,
            tack,
            offset_mm,
        } = obj.stitch
        {
            if !(width_mm > 0.0) || !(density_mm > 0.0) {
                return invalid(i, "appliqué width_mm and density_mm must be positive");
            }
            if rings.iter().any(|r| r.pts.len() < 3) {
                return invalid(i, "an appliqué needs at least 3 points per outline");
            }
            let guide = match guide_color {
                Some(c) => c
                    .resolve()
                    .map_err(|e| Error::Invalid(format!("object {i}: {e}")))?,
                None => color,
            };
            if !offset_mm.is_finite() || offset_mm.abs() > 20.0 {
                return invalid(i, "appliqué offset_mm must be between -20 and 20");
            }
            let moved = (offset_mm != 0.0).then(|| offset_rings(&rings, offset_mm));
            let cover: Vec<Vec<Pt>> = moved
                .as_deref()
                .unwrap_or(&rings)
                .iter()
                .flat_map(|r| {
                    let c = Ring {
                        pts: r.pts.clone(),
                        closed: true,
                    };
                    satin_columns(&c, (width_mm + 2.0 * pull).max(0.2), density_mm, split)
                })
                .collect();
            // Placement, then tack-down, then the cover. Each is its own block, so the machine
            // stops (a color change) for the fabric to be laid and trimmed.
            let steps = [
                (
                    guide,
                    outline_runs(&rings, APPLIQUE_PLACEMENT_MM),
                    "Appliqué: sews the placement line",
                ),
                (
                    guide,
                    match tack {
                        TackStyle::Run => outline_runs(&rings, APPLIQUE_TACK_MM),
                        TackStyle::Zigzag => order_runs(
                            rings
                                .iter()
                                .map(|r| {
                                    let c = Ring {
                                        pts: r.pts.clone(),
                                        closed: true,
                                    };
                                    satin(&c, APPLIQUE_ZIGZAG_MM, 2.0 * APPLIQUE_TACK_MM)
                                })
                                .collect(),
                        ),
                    },
                    "Appliqué: lay the fabric over the placement line, then sew to tack it down",
                ),
                (
                    color,
                    order_runs(cover),
                    "Appliqué: trim the fabric close to the tack-down line, then sew the cover",
                ),
            ];
            for (n, (c, runs, note)) in steps.into_iter().enumerate() {
                let runs = finish_runs(runs, max_stitch, i, false);
                if runs.is_empty() {
                    continue;
                }
                if let Some(p) = runs.last().and_then(|r| r.pts.last()) {
                    at = Some(*p);
                }
                match blocks.last_mut() {
                    Some(b) if n == 0 && b.color == c => b.runs.extend(runs),
                    _ => blocks.push(Block {
                        color: c,
                        runs,
                        note: Some(note),
                    }),
                }
            }
            continue;
        }
        // A fill's border in a thread of its own, sewn after the fill.
        let mut border: Option<(u8, Vec<Vec<Pt>>)> = None;
        let runs: Vec<Vec<Pt>> = match obj.stitch {
            StitchSpec::Applique { .. } => unreachable!("handled above"),
            StitchSpec::Cross {
                size_mm,
                angle_deg,
                partial,
            } => {
                if !(size_mm >= 0.5) || !size_mm.is_finite() {
                    return invalid(i, "cross stitch size_mm must be at least 0.5");
                }
                if rings.iter().any(|r| r.pts.len() < 3) {
                    return invalid(i, "cross stitch needs at least 3 points per outline");
                }
                if !angle_deg.is_finite() {
                    return invalid(i, "cross stitch angle_deg must be a number");
                }
                let turn = angle_deg.to_radians();
                let mut runs = cross_stitch(&rotate_rings(target, -turn), size_mm, partial);
                for p in runs.iter_mut().flatten() {
                    *p = rot(*p, turn);
                }
                join_runs(order_runs(runs), target, smart)
            }
            StitchSpec::Sequins { diameter_mm } => {
                if !(diameter_mm >= 1.0) || !diameter_mm.is_finite() {
                    return invalid(i, "sequin diameter_mm must be at least 1");
                }
                if rings.iter().any(|r| r.pts.len() < 3) {
                    return invalid(i, "sequins need at least 3 points per outline");
                }
                sequin_points(target, diameter_mm)
            }
            StitchSpec::Running {
                length_mm,
                centerline,
                style,
                motif,
                motif_mm,
            } => {
                if !(motif_mm >= 1.0) || !motif_mm.is_finite() {
                    return invalid(i, "motif_mm must be at least 1");
                }
                let sew = |r: &Ring| match style {
                    RunStyle::Plain => running(r, length_mm),
                    RunStyle::Bean => crate::patterns::bean(&running(r, length_mm)),
                    RunStyle::Chain => crate::patterns::chain(&running(r, length_mm)),
                    RunStyle::Motif => {
                        let mut pts = r.pts.clone();
                        if r.closed {
                            pts.push(pts[0]);
                        }
                        crate::patterns::motif_line(&pts, motif, motif_mm)
                    }
                };
                if !(length_mm > 0.0) {
                    return invalid(i, "running length_mm must be positive");
                }
                if centerline && matches!(obj.geometry, Geometry::Text { .. }) {
                    // One line down each stroke of every glyph.
                    let contours: Vec<Vec<Pt>> = rings.iter().map(|r| r.pts.clone()).collect();
                    let lines: Vec<Vec<Pt>> = crate::skeleton::satin_strokes(&contours, 0.4, 0.0)
                        .into_iter()
                        .filter(|s| s.center.len() >= 2)
                        .map(|s| {
                            sew(&Ring {
                                pts: s.center,
                                closed: false,
                            })
                        })
                        .collect();
                    order_runs(lines)
                } else {
                    let mut here = at.filter(|_| smart);
                    let mut runs = Vec::new();
                    // An object's own pull setting grows its closed outlines, so a line around a
                    // compensated fill still meets its edge.
                    let grown = obj
                        .pull_mm
                        .filter(|&p| p != 0.0 && rings.iter().all(|r| r.closed && r.pts.len() >= 3))
                        .map(|p| offset_rings(&rings, p))
                        .filter(|g| !g.is_empty());
                    for r in grown.as_deref().unwrap_or(&rings) {
                        let r = match here {
                            Some(h) => orient(r, h),
                            None => Ring {
                                pts: r.pts.clone(),
                                closed: r.closed,
                            },
                        };
                        let run = sew(&r);
                        here = run.last().copied().filter(|_| smart);
                        runs.push(run);
                    }
                    runs
                }
            }
            StitchSpec::Satin {
                width_mm,
                density_mm,
                underlay: underlay_on,
                underlay_kind,
                underlay_mm,
            } => {
                if !(width_mm > 0.0) || !(density_mm > 0.0) {
                    return invalid(i, "satin width_mm and density_mm must be positive");
                }
                if underlay_mm.is_some_and(|v| !(v > 0.0)) {
                    return invalid(i, "satin underlay_mm must be positive");
                }
                // Wide columns get underlay automatically (and the kind picked by width).
                let auto = !underlay_on
                    && st.auto_underlay_mm > 0.0
                    && width_mm > st.auto_underlay_mm
                    && !matches!(obj.geometry, Geometry::Text { .. });
                let underlay = underlay_on || auto;
                let kind = if auto {
                    if width_mm > AUTO_EDGE_ZIGZAG_MM {
                        UnderlayKind::EdgeAndZigzag
                    } else {
                        UnderlayKind::CenterRun
                    }
                } else {
                    underlay_kind
                };
                let run_len = underlay_mm.unwrap_or(st.satin_underlay_length_mm);
                let zigzag_gap = underlay_mm.unwrap_or(st.underlay_spacing_mm);
                if let Geometry::Rails { left, right } = &obj.geometry {
                    let mut runs = Vec::new();
                    if underlay {
                        runs.extend(rails_underlay(left, right, kind, run_len, zigzag_gap));
                    }
                    runs.push(two_rail_satin(left, right, density_mm, pull));
                    chain_reversing(runs)
                } else if matches!(obj.geometry, Geometry::Text { .. }) {
                    // Lettering: satin columns along each stroke of every glyph (the stroke's own
                    // width sets the column width, so `width_mm` isn't used).
                    let contours: Vec<Vec<Pt>> = rings.iter().map(|r| r.pts.clone()).collect();
                    let len = run_len;
                    let strokes = crate::skeleton::satin_strokes(&contours, density_mm, pull);
                    let mut runs = Vec::new();
                    // Links run down the middle of the strokes, where columns cover them.
                    let router = st
                        .optimize_order
                        .then(|| crate::skeleton::Router::new(&contours))
                        .flatten();
                    let link = |runs: Vec<Vec<Pt>>| match &router {
                        Some(r) => r.link(runs, LINK_MAX_MM),
                        None => runs,
                    };
                    if underlay_on {
                        let under: Vec<Vec<Pt>> = strokes
                            .iter()
                            .filter(|s| s.center.len() >= 2)
                            .map(|s| {
                                running(
                                    &Ring {
                                        pts: s.center.clone(),
                                        closed: false,
                                    },
                                    len,
                                )
                            })
                            .collect();
                        runs.extend(link(order_runs(under)));
                    }
                    let columns = strokes.into_iter().map(|s| s.zigzag).collect();
                    runs.extend(link(order_runs(columns)));
                    // Where strokes meet, their columns fan into one spot: leave some drops out.
                    crate::crowd::thin(runs, CROWD_RADIUS_MM, CROWD_MAX)
                } else {
                    let mut runs = Vec::new();
                    let mut here = at.filter(|_| smart);
                    for r in &rings {
                        let oriented;
                        let r = match here {
                            Some(h) => {
                                oriented = orient(r, h);
                                &oriented
                            }
                            None => r,
                        };
                        let mut own = Vec::new();
                        if underlay {
                            own.extend(satin_underlay_runs(r, width_mm, kind, run_len, zigzag_gap));
                        }
                        own.extend(satin_columns(
                            r,
                            (width_mm + 2.0 * pull).max(0.2),
                            density_mm,
                            split,
                        ));
                        let mut own = chain_reversing(own);
                        if smart {
                            // The underlay and the column it lies under share one strip, so a
                            // short stitch from one to the next is hidden by the satin.
                            own = join_close(own, (width_mm + 2.0 * pull).max(0.2));
                        }
                        here = own.last().and_then(|p| p.last()).copied().filter(|_| smart);
                        runs.extend(own);
                    }
                    crate::crowd::thin(runs, CROWD_RADIUS_MM, CROWD_MAX)
                }
            }
            StitchSpec::Fill {
                density_mm,
                angle_deg,
                stitch_length_mm,
                underlay,
                outline,
                border_mm,
                underlay_mm,
                underlay_edge,
                border_density_mm,
                border_underlay,
                ref border_color,
                style,
                angle_end_deg,
                stagger,
                density_end_mm,
                inset_mm,
                motif,
                motif_mm,
            } => {
                if density_end_mm.is_some_and(|v| !(v > 0.0)) {
                    return invalid(i, "fill density_end_mm must be positive");
                }
                if !inset_mm.is_finite() || inset_mm.abs() > 10.0 {
                    return invalid(i, "fill inset_mm must be between -10 and 10");
                }
                if !(motif_mm >= 1.0) || !motif_mm.is_finite() {
                    return invalid(i, "motif_mm must be at least 1");
                }
                if !(density_mm > 0.0) || !(stitch_length_mm > 0.0) || !angle_deg.is_finite() {
                    return invalid(i, "fill density_mm and stitch_length_mm must be positive");
                }
                if underlay_mm.is_some_and(|v| !(v > 0.0)) {
                    return invalid(i, "fill underlay_mm must be positive");
                }
                if border_density_mm.is_some_and(|v| !(v > 0.0)) {
                    return invalid(i, "fill border_density_mm must be positive");
                }
                if !(border_mm >= 0.0) || !border_mm.is_finite() {
                    return invalid(i, "fill border_mm must be zero or positive");
                }
                if rings.iter().any(|r| r.pts.len() < 3) {
                    return invalid(i, "a fill needs at least 3 points per outline");
                }
                // The satin border hides the edge, so with knockout the fill stops where the
                // border starts (keeping the usual overlap under it).
                let cut_back = border_mm / 2.0 + pull.max(0.0) - st.knockout_overlap_mm;
                let inset: Option<Vec<Ring>> = (st.knockout && border_mm > 0.0 && cut_back > 0.0)
                    .then(|| {
                        let pts: Vec<Vec<Pt>> = target.iter().map(|r| r.pts.clone()).collect();
                        let region =
                            crate::knockout::shrink(&crate::knockout::region(&pts), cut_back);
                        crate::knockout::rings_of(&region)
                            .into_iter()
                            .map(|pts| Ring { pts, closed: true })
                            .collect()
                    });
                let target: &[Ring] = inset.as_deref().unwrap_or(target);
                let moved = (inset_mm != 0.0).then(|| offset_rings(target, -inset_mm));
                let target: &[Ring] = moved.as_deref().unwrap_or(target);
                if target.is_empty() {
                    notes.push(format!(
                        "object {}: the fill inset leaves nothing to sew",
                        i + 1
                    ));
                }
                let mut runs = Vec::new();
                if underlay_edge {
                    // A running stitch just inside each outline, starting near the needle.
                    let mut here = at.filter(|_| smart);
                    for ring in offset_rings(target, -st.edge_underlay_inset_mm) {
                        let ring = match here {
                            Some(h) => orient(&ring, h),
                            None => ring,
                        };
                        let lap = running(&ring, st.satin_underlay_length_mm);
                        here = lap.last().copied().filter(|_| smart);
                        bridge_onto(&mut runs, vec![lap], target, smart);
                    }
                }
                if underlay {
                    // Sparse layer across the top rows (perpendicular), sewn first.
                    let under = fill(
                        target,
                        underlay_mm.unwrap_or(project.settings.underlay_spacing_mm),
                        angle_deg + 90.0,
                        stitch_length_mm,
                    );
                    let under = join_runs(order_runs(under), target, smart);
                    bridge_onto(&mut runs, under, target, smart);
                }
                // Where the needle is when the top layer starts.
                let before_top = if underlay || underlay_edge {
                    runs.last().and_then(|r: &Vec<Pt>| r.last()).copied()
                } else {
                    at
                };
                // Loops and motifs have no row ends to lengthen: grow the shape they fill instead.
                let grown;
                let looped = if pull != 0.0 && style != FillStyle::Tatami {
                    grown = offset_rings(target, pull);
                    &grown[..]
                } else {
                    target
                };
                let top = match style {
                    FillStyle::Contour => contour_runs(looped, density_mm, stitch_length_mm),
                    FillStyle::Spiral => {
                        let pts: Vec<Vec<Pt>> = looped.iter().map(|r| r.pts.clone()).collect();
                        let levels = crate::knockout::insets(&pts, density_mm);
                        crate::patterns::spirals(&levels, density_mm)
                            .into_iter()
                            .map(|pts| running(&Ring { pts, closed: false }, stitch_length_mm))
                            .collect()
                    }
                    FillStyle::Motif => motif_fill(looped, angle_deg, motif, motif_mm),
                    FillStyle::Tatami => {
                        let end = angle_end_deg.unwrap_or(angle_deg);
                        if !end.is_finite() {
                            return invalid(i, "fill angle_end_deg must be a finite number");
                        }
                        let fade = (density_mm, density_end_mm.unwrap_or(density_mm));
                        let make = |turn: f64| {
                            order_runs(fill_varying(
                                target,
                                // Seen from the other side, the fade runs the other way.
                                if turn == 0.0 { fade } else { (fade.1, fade.0) },
                                (angle_deg + turn, end + turn),
                                stitch_length_mm,
                                (pull, st.push_compensation_mm),
                                stagger,
                            ))
                        };
                        let first = make(0.0);
                        // Rows turned half a revolution cover the same area but start from the
                        // opposite side: take whichever begins nearer the needle.
                        match (before_top, first.first()) {
                            (Some(a), Some(f)) if smart => {
                                let flipped = make(180.0);
                                match flipped.first() {
                                    Some(g) if dist(a, g[0]) + 1e-9 < dist(a, f[0]) => flipped,
                                    _ => first,
                                }
                            }
                            _ => first,
                        }
                    }
                };
                // The top layer hides a travel stitch from the underlay to where it starts.
                let mut top = join_runs(top, target, smart).into_iter();
                bridge_onto(&mut runs, top.next().into_iter().collect(), target, smart);
                runs.extend(top);
                let own = match border_color {
                    Some(c) if outline || border_mm > 0.0 => c
                        .resolve()
                        .map(Some)
                        .map_err(|e| Error::Invalid(format!("object {i}: border color: {e}")))?,
                    _ => None,
                };
                let inside = own
                    .filter(|&c| c != color)
                    .map(|c| (c, std::mem::take(&mut runs)));
                if outline {
                    let from = runs.last().and_then(|r| r.last()).copied();
                    runs.extend(outline_laps(&rings, from, OUTLINE_LENGTH_MM));
                }
                if border_mm > 0.0 {
                    let width = (border_mm + 2.0 * pull).max(0.2);
                    let bd = border_density_mm.unwrap_or(density_mm);
                    // With smart travel each ring starts nearest where the needle is.
                    let from = runs
                        .last()
                        .and_then(|r| r.last())
                        .copied()
                        .filter(|_| smart);
                    let closed = |r: &Ring| {
                        let r = Ring {
                            pts: r.pts.clone(),
                            closed: true,
                        };
                        match from {
                            Some(p) => orient(&r, p),
                            None => r,
                        }
                    };
                    let joined_from = runs.len();
                    if border_underlay {
                        let kind = if border_mm > AUTO_EDGE_ZIGZAG_MM {
                            UnderlayKind::EdgeAndZigzag
                        } else {
                            UnderlayKind::CenterRun
                        };
                        let run_len = underlay_mm.unwrap_or(st.satin_underlay_length_mm);
                        let gap = underlay_mm.unwrap_or(st.underlay_spacing_mm);
                        for r in &rings {
                            let c = closed(r);
                            let mut own = satin_underlay_runs(&c, border_mm, kind, run_len, gap);
                            own.extend(satin_columns(&c, width, bd, split));
                            let own = chain_reversing(own);
                            runs.extend(if smart { join_close(own, width) } else { own });
                        }
                    } else {
                        let columns = rings
                            .iter()
                            .flat_map(|r| satin_columns(&closed(r), width, bd, split))
                            .collect();
                        runs.extend(order_runs(columns));
                    }
                    // Sew from the fill to the border along the outline, under the border.
                    if smart && joined_from > 0 && joined_from < runs.len() {
                        let next = runs.remove(joined_from);
                        let prev = &mut runs[joined_from - 1];
                        let band = width / 2.0 + ON_EDGE_MM;
                        match border_link(&rings, *prev.last().unwrap(), next[0], band) {
                            Some(way) => {
                                prev.extend(way);
                                prev.extend(next);
                            }
                            None => runs.insert(joined_from, next),
                        }
                    }
                }
                match inside {
                    Some((c, fill)) => {
                        border = Some((c, runs));
                        fill
                    }
                    None => runs,
                }
            }
        };
        // Patterned lines, cross-stitch and sequins place every needle point on purpose. In satin
        // a stitch this short is travel or underlay, or the tip of a column narrower than it.
        let merge = matches!(
            obj.stitch,
            StitchSpec::Fill { .. }
                | StitchSpec::Satin { .. }
                | StitchSpec::Running {
                    style: RunStyle::Plain,
                    ..
                }
        );
        for (color, runs) in std::iter::once((color, runs)).chain(border) {
            let runs = finish_runs(runs, max_stitch, i, merge);
            if let Some(p) = runs.last().and_then(|r| r.pts.last()) {
                at = Some(*p);
            }
            match blocks.last_mut() {
                Some(b) if b.color == color => b.runs.extend(runs),
                _ => blocks.push(Block {
                    color,
                    runs,
                    note: None,
                }),
            }
        }
    }
    Ok((blocks, notes))
}

/// Stitches shorter than this (mm) can shred or break the thread, and add needle holes for
/// nothing.
pub(crate) const MIN_STITCH_MM: f64 = 0.5;

/// A needle point where the path turns by more than this (radians) is a corner or a row end,
/// and is never merged away.
const SHARP_TURN: f64 = 1.0;

/// Whether point `i` of `pts` is an end, or a point where the path turns sharply.
fn sharp_point(pts: &[Pt], i: usize) -> bool {
    if i == 0 || i + 1 >= pts.len() {
        return true;
    }
    let (a, b, c) = (pts[i - 1], pts[i], pts[i + 1]);
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
    (u[0] * v[1] - u[1] * v[0])
        .atan2(u[0] * v[0] + u[1] * v[1])
        .abs()
        > SHARP_TURN
}

/// How many stitches of `pts` are shorter than `MIN_STITCH_MM`. With `rows`, the hop between two
/// sharp turns doesn't count: in a fill that is the step from one row to the next, as far
/// apart as the rows.
pub(crate) fn short_stitches(pts: &[Pt], rows: bool) -> usize {
    (0..pts.len().saturating_sub(1))
        .filter(|&i| {
            let d = dist(pts[i], pts[i + 1]);
            d > 0.0
                && d < MIN_STITCH_MM
                && !(rows && sharp_point(pts, i) && sharp_point(pts, i + 1))
        })
        .count()
}

/// `pts` with stitches shorter than `MIN_STITCH_MM` merged into their neighbours by dropping a
/// needle point between them. Only points on a nearly straight stretch go (the tail of a row,
/// travel along a finely curved edge): ends, corners and row turns stay, so rows still reach
/// the edge. No merged stitch is longer than `max`.
fn merge_short(pts: &[Pt], max: f64) -> Vec<Pt> {
    let n = pts.len();
    let mut out: Vec<usize> = Vec::with_capacity(n);
    for i in 0..n {
        if let Some(&j) = out.last()
            && dist(pts[j], pts[i]) < MIN_STITCH_MM
        {
            // Skip this point (the next stitch then starts from the last one kept)...
            if !sharp_point(pts, i) && dist(pts[j], pts[i + 1]) <= max {
                continue;
            }
            // ...or, if this one is a corner or the end, drop the one before it.
            if !sharp_point(pts, j)
                && out.len() >= 2
                && dist(pts[out[out.len() - 2]], pts[i]) <= max
            {
                out.pop();
            }
        }
        out.push(i);
    }
    out.into_iter().map(|i| pts[i]).collect()
}

/// Cap stitch length, drop empty runs and mark the object's first and last run for locks. With
/// `merge`, very short stitches are merged into their neighbours first.
fn finish_runs(runs: Vec<Vec<Pt>>, max_stitch: f64, object: usize, merge: bool) -> Vec<Run> {
    let mut runs: Vec<Run> = runs
        .into_iter()
        .map(|r| {
            if merge {
                merge_short(&r, max_stitch)
            } else {
                r
            }
        })
        .map(|r| subdivide(&r, max_stitch))
        .filter(|r| !r.is_empty())
        .map(|pts| Run {
            pts,
            lock_start: false,
            lock_end: false,
            object,
        })
        .collect();
    if let Some(first) = runs.first_mut() {
        first.lock_start = true;
    }
    if let Some(last) = runs.last_mut() {
        last.lock_end = true;
    }
    runs
}

/// Running stitch of `length` mm around every ring, nearest ring next.
fn outline_runs(rings: &[Ring], length: f64) -> Vec<Vec<Pt>> {
    let runs = rings
        .iter()
        .map(|r| {
            running(
                &Ring {
                    pts: r.pts.clone(),
                    closed: true,
                },
                length,
            )
        })
        .collect();
    order_runs(runs)
}

/// X-shaped cross stitches over the cells (`size` mm square, gridded from the shape's top-left)
/// inside the rings. A row of neighbouring cells is sewn as one zig-zag of diagonals out and the
/// opposite diagonals back, so the only straight stitch is the turn at the row's far end. With
/// `partial`, cells the outline cuts get a half stitch (one diagonal) or quarter stitches
/// (corner to center) on the covered side; without it a cell is all or nothing by its center.
fn cross_stitch(rings: &[Ring], size: f64, partial: bool) -> Vec<Vec<Pt>> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in rings.iter().flat_map(|r| r.pts.iter()) {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    if !(hi[0] > lo[0] && hi[1] > lo[1]) {
        return Vec::new();
    }
    // A hair short, so a shape an exact number of cells wide doesn't gain an empty one.
    let count = |len: f64| (len / size - 1e-6).ceil().max(1.0) as usize;
    let (cols, rows) = (count(hi[0] - lo[0]), count(hi[1] - lo[1]));
    let mut runs = Vec::new();
    for row in 0..rows {
        let (y0, y1) = (lo[1] + row as f64 * size, lo[1] + (row + 1) as f64 * size);
        let x = |c: usize| lo[0] + c as f64 * size;
        let mut start: Option<usize> = None;
        for col in 0..=cols {
            let center = [x(col) + size / 2.0, (y0 + y1) / 2.0];
            // Corners in order around the cell; opposite corners are two apart.
            let corners = [
                [x(col), y0],
                [x(col + 1), y0],
                [x(col + 1), y1],
                [x(col), y1],
            ];
            // Halfway from the center to a corner stands for that quarter.
            let has = corners.map(|c| {
                let q = [(c[0] + center[0]) / 2.0, (c[1] + center[1]) / 2.0];
                col < cols && inside_rings(rings, q)
            });
            let filled = if partial {
                has.iter().all(|&h| h)
            } else {
                col < cols && inside_rings(rings, center)
            };
            if partial && !filled {
                let diagonal = (0..2).find(|&k| has[k] && has[k + 2]);
                if let Some(k) = diagonal {
                    runs.push(vec![corners[k], corners[k + 2]]);
                }
                for k in 0..4 {
                    if has[k] && diagonal.is_none_or(|d| k % 2 != d) {
                        runs.push(vec![corners[k], center]);
                    }
                }
            }
            match (filled, start) {
                (true, None) => start = Some(col),
                (false, Some(first)) => {
                    start = None;
                    let y = |c: usize, flip: bool| {
                        if (c - first).is_multiple_of(2) != flip {
                            y1
                        } else {
                            y0
                        }
                    };
                    let mut run: Vec<Pt> = (first..=col).map(|c| [x(c), y(c, false)]).collect();
                    run.extend((first..=col).rev().map(|c| [x(c), y(c, true)]));
                    runs.push(run);
                }
                _ => {}
            }
        }
    }
    runs
}

/// Sequin placement points: a staggered grid `1.05 * diameter` apart whose points lie inside the
/// rings, rows sewn alternately left to right and back. Neighbouring points in a row form a run.
fn sequin_points(rings: &[Ring], diameter: f64) -> Vec<Vec<Pt>> {
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in rings.iter().flat_map(|r| r.pts.iter()) {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    if !(hi[0] > lo[0] && hi[1] > lo[1]) {
        return Vec::new();
    }
    let gap = diameter * 1.05;
    let row_step = gap * 0.866;
    let mut runs = Vec::new();
    let mut row = 0usize;
    loop {
        let y = lo[1] + gap / 2.0 + row as f64 * row_step;
        if y > hi[1] {
            break;
        }
        let shift = if row % 2 == 1 { gap / 2.0 } else { 0.0 };
        let mut current: Vec<Pt> = Vec::new();
        let mut finished: Vec<Vec<Pt>> = Vec::new();
        let mut k = 0;
        loop {
            let x = lo[0] + gap / 2.0 + shift + k as f64 * gap;
            if x > hi[0] {
                break;
            }
            if inside_rings(rings, [x, y]) {
                current.push([x, y]);
            } else if !current.is_empty() {
                finished.push(std::mem::take(&mut current));
            }
            k += 1;
        }
        if !current.is_empty() {
            finished.push(current);
        }
        if row % 2 == 1 {
            finished.reverse();
            finished.iter_mut().for_each(|r| r.reverse());
        }
        runs.extend(finished);
        row += 1;
    }
    runs
}

/// Reorder runs so the needle travels less between them: starting from the first run, repeatedly
/// go to the run whose nearer end is closest to where we are, reversing it if we enter at its end.
/// Every point is kept; only run order and direction change.
fn order_runs(mut runs: Vec<Vec<Pt>>) -> Vec<Vec<Pt>> {
    if runs.len() < 3 {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len());
    let mut current = runs.remove(0);
    loop {
        let end = *current.last().expect("runs are non-empty");
        out.push(current);
        if runs.is_empty() {
            return out;
        }
        let mut best = (0, f64::INFINITY, false);
        for (i, r) in runs.iter().enumerate() {
            let (to_start, to_end) = (dist(end, r[0]), dist(end, *r.last().unwrap()));
            if to_start < best.1 {
                best = (i, to_start, false);
            }
            if to_end < best.1 {
                best = (i, to_end, true);
            }
        }
        current = runs.swap_remove(best.0);
        if best.2 {
            current.reverse();
        }
    }
}

fn rings(index: usize, g: &Geometry) -> Result<Vec<Ring>, Error> {
    let finite = |vals: &[f64]| vals.iter().all(|v| v.is_finite());
    match g {
        Geometry::Polyline { points, .. } => {
            if points.len() < 2 {
                return invalid(index, "a polyline needs at least 2 points");
            }
            if !points.iter().all(|p| finite(p)) {
                return invalid(index, "polyline has a non-finite coordinate");
            }
        }
        &Geometry::Rect {
            x,
            y,
            width,
            height,
        } => {
            if !finite(&[x, y, width, height]) || !(width > 0.0) || !(height > 0.0) {
                return invalid(index, "rect needs a positive width and height");
            }
        }
        &Geometry::Ellipse { cx, cy, rx, ry } => {
            if !finite(&[cx, cy, rx, ry]) || !(rx > 0.0) || !(ry > 0.0) {
                return invalid(index, "ellipse needs positive radii");
            }
        }
        Geometry::Text {
            text,
            x,
            y,
            height_mm,
            letter_spacing_mm,
            angle_deg,
            font_file,
            path,
            ..
        } => {
            if !finite(&[*x, *y, *height_mm, *letter_spacing_mm, *angle_deg]) || !(*height_mm > 0.0)
            {
                return invalid(index, "text needs a positive height_mm");
            }
            if !path.iter().all(|p| finite(p)) {
                return invalid(index, "text path has a non-finite coordinate");
            }
            if path.len() == 1 {
                return invalid(index, "a text path needs at least 2 points");
            }
            if let Some(file) = font_file
                && let Err(e) = crate::text::check_font_file(file)
            {
                return invalid(index, e);
            }
            if text.trim().is_empty() {
                return invalid(index, "text is empty");
            }
        }
        Geometry::Rails { left, right } => {
            if left.len() < 2 || right.len() < 2 {
                return invalid(
                    index,
                    "a two-rail shape needs at least 2 points on each rail",
                );
            }
            if !left.iter().chain(right.iter()).all(|p| finite(p)) {
                return invalid(index, "two-rail shape has a non-finite coordinate");
            }
        }
        Geometry::Curve { paths } => {
            if paths.is_empty() || paths.iter().any(|p| p.nodes.len() < 2) {
                return invalid(index, "a curve needs at least 2 nodes per path");
            }
            let mut pts = paths
                .iter()
                .flat_map(|p| &p.nodes)
                .flat_map(|n| [Some(n.at), n.handle_in, n.handle_out])
                .flatten();
            if !pts.all(|p| finite(&p)) {
                return invalid(index, "curve has a non-finite coordinate");
            }
        }
        Geometry::Compound { rings } => {
            if rings.is_empty() || rings.iter().any(|r| r.len() < 3) {
                return invalid(
                    index,
                    "a compound shape needs outlines of at least 3 points",
                );
            }
            if !rings.iter().flatten().all(|p| finite(p)) {
                return invalid(index, "compound shape has a non-finite coordinate");
            }
        }
    }
    let rings: Vec<Ring> = g
        .rings()
        .into_iter()
        .map(|(pts, closed)| Ring { pts, closed })
        .collect();
    if rings.is_empty() {
        return invalid(
            index,
            "the shape has no drawable outline (text with no drawable characters?)",
        );
    }
    Ok(rings)
}

/// Longest connecting stitch we'll sew across the inside of a fill instead of jumping.
const MAX_TRAVEL_MM: f64 = 3.0;

/// Even-odd point-in-shape test over all rings (so holes count as outside).
fn inside_rings(rings: &[Ring], p: Pt) -> bool {
    let mut inside = false;
    for r in rings {
        let n = r.pts.len();
        for i in 0..n {
            let (a, b) = (r.pts[i], r.pts[(i + 1) % n]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
            {
                inside = !inside;
            }
        }
    }
    inside
}

/// Whether the straight segment `a`-`b` stays inside the shape along its whole length.
fn segment_inside(rings: &[Ring], a: Pt, b: Pt) -> bool {
    let len = dist(a, b);
    let steps = (len / 0.4).ceil().max(2.0) as usize;
    (1..steps).all(|i| {
        let t = i as f64 / steps as f64;
        inside_rings(rings, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t])
    })
}

/// Join consecutive runs with a travel stitch where the straight line between them stays inside
/// the shape (and is short), so the machine doesn't jump. Runs separated by a gap outside the
/// shape (separate letters, a hole in the way) stay separate.
fn join_inside(runs: Vec<Vec<Pt>>, rings: &[Ring]) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = Vec::with_capacity(runs.len());
    for run in runs {
        if let Some(prev) = out.last_mut() {
            let (from, to) = (*prev.last().unwrap(), run[0]);
            if dist(from, to) <= MAX_TRAVEL_MM && segment_inside(rings, from, to) {
                prev.extend(run);
                continue;
            }
        }
        out.push(run);
    }
    out
}

/// [`join_inside`], and with `smart` also [`join_along_edges`] for what is left.
fn join_runs(runs: Vec<Vec<Pt>>, rings: &[Ring], smart: bool) -> Vec<Vec<Pt>> {
    let joined = join_inside(runs, rings);
    if smart {
        join_along_edges(joined, rings, EDGE_TRAVEL_MAX_MM)
    } else {
        joined
    }
}

/// How far inside the outline a fill's edge-run underlay is sewn by default (mm): far enough
/// that the top layer's row ends cover it.
#[cfg(test)]
const EDGE_UNDERLAY_INSET_MM: f64 = 0.6;

/// Longest travel stitch from a fill's underlay to its top layer, which hides it (mm).
const LAYER_TRAVEL_MAX_MM: f64 = 30.0;

/// The points to sew between `from` and `to` (both excluded) to get from the end of a layer to
/// the start of the one sewn over it: nothing for a straight line inside the shape, or a way
/// along its edge. `None` if neither works.
fn bridge(rings: &[Ring], from: Pt, to: Pt) -> Option<Vec<Pt>> {
    if dist(from, to) <= LAYER_TRAVEL_MAX_MM && segment_inside(rings, from, to) {
        return Some(Vec::new());
    }
    edge_path(rings, from, to, EDGE_TRAVEL_MAX_MM)
}

/// Add `more` to `runs`. With `smart`, each is joined to the run before by a [`bridge`] where
/// one exists: for underlay, which the top layer covers, travel inside the shape is hidden.
fn bridge_onto(runs: &mut Vec<Vec<Pt>>, more: Vec<Vec<Pt>>, rings: &[Ring], smart: bool) {
    for run in more {
        if run.is_empty() {
            continue;
        }
        if smart
            && let Some(prev) = runs.last_mut()
            && let Some(way) = bridge(rings, *prev.last().unwrap(), run[0])
        {
            prev.extend(way);
            prev.extend(run);
        } else {
            runs.push(run);
        }
    }
}

/// The way from `from` to `to` along the outline, for two points within `band` of it (the
/// strip a satin border covers): onto the outline, along it, and off to `to` (excluded).
fn border_link(rings: &[Ring], from: Pt, to: Pt, band: f64) -> Option<Vec<Pt>> {
    let mut best: Option<(f64, Vec<Pt>)> = None;
    for ring in rings.iter().filter(|r| r.pts.len() >= 3) {
        let (Some((_, a, da)), Some((_, b, db))) =
            (nearest_on_ring(ring, from), nearest_on_ring(ring, to))
        else {
            continue;
        };
        if da > band || db > band {
            continue;
        }
        let one = [Ring {
            pts: ring.pts.clone(),
            closed: true,
        }];
        let Some(path) = edge_path(&one, a, b, EDGE_TRAVEL_MAX_MM) else {
            continue;
        };
        let length: f64 = path.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>() + da + db;
        if best.as_ref().is_none_or(|(l, _)| length < *l) {
            best = Some((length, path));
        }
    }
    best.map(|(_, p)| p)
}

/// Longest detour along the edge of a shape that replaces a jump (mm).
const EDGE_TRAVEL_MAX_MM: f64 = 30.0;
/// How far from the outline a run's end may be and still count as being on it (mm).
const ON_EDGE_MM: f64 = 0.5;

/// Where the ring's boundary is nearest to `p`: segment index, the point, and the distance.
fn nearest_on_ring(ring: &Ring, p: Pt) -> Option<(usize, Pt, f64)> {
    let n = ring.pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring.pts[i], ring.pts[(i + 1) % n]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let l2 = d[0] * d[0] + d[1] * d[1];
            let t = if l2 < 1e-18 {
                0.0
            } else {
                (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
            };
            let q = [a[0] + d[0] * t, a[1] + d[1] * t];
            (i, q, dist(p, q))
        })
        .min_by(|x, y| x.2.total_cmp(&y.2))
}

/// The points to sew from `from` to `to` along a ring's boundary the short way round, if both
/// are on the same ring and the way is at most `max` long.
fn edge_path(rings: &[Ring], from: Pt, to: Pt, max: f64) -> Option<Vec<Pt>> {
    let mut best: Option<(f64, Vec<Pt>)> = None;
    for ring in rings.iter().filter(|r| r.pts.len() >= 3) {
        let (Some((i, a, da)), Some((j, b, db))) =
            (nearest_on_ring(ring, from), nearest_on_ring(ring, to))
        else {
            continue;
        };
        if da > ON_EDGE_MM || db > ON_EDGE_MM {
            continue;
        }
        let n = ring.pts.len();
        // Forward: a, vertices i+1..=j, b. Backward: a, vertices i, i-1, .., j+1, b.
        let mut fwd = vec![a];
        let mut k = i;
        while k != j {
            k = (k + 1) % n;
            fwd.push(ring.pts[k]);
        }
        fwd.push(b);
        let mut back = vec![a];
        let mut k = (i + 1) % n;
        while k != (j + 1) % n {
            k = (k + n - 1) % n;
            back.push(ring.pts[k]);
        }
        back.push(b);
        if i == j {
            fwd = vec![a, b];
            back = fwd.clone();
        }
        let length = |p: &[Pt]| p.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
        let path = if length(&fwd) <= length(&back) {
            fwd
        } else {
            back
        };
        let total = length(&path) + da + db;
        if total <= max && best.as_ref().is_none_or(|(t, _)| total < *t) {
            best = Some((total, path));
        }
    }
    best.map(|(_, p)| p)
}

/// Like [`edge_path`] for two points on different outlines (the edge of a shape and the edge of a
/// hole in it): along the first outline, straight across the shape where it is narrowest, then
/// along the second.
fn edge_path_across(rings: &[Ring], from: Pt, to: Pt, max: f64) -> Option<Vec<Pt>> {
    let on = |p: Pt| {
        rings
            .iter()
            .enumerate()
            .filter(|(_, r)| r.pts.len() >= 3)
            .filter_map(|(k, r)| nearest_on_ring(r, p).map(|(_, _, d)| (k, d)))
            .filter(|&(_, d)| d <= ON_EDGE_MM)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    };
    let (ka, kb) = (on(from)?, on(to)?);
    if ka == kb {
        return None;
    }
    let (ra, rb) = (&rings[ka], &rings[kb]);
    let one = |r: &Ring| {
        [Ring {
            pts: r.pts.clone(),
            closed: true,
        }]
    };
    let (one_a, one_b) = (one(ra), one(rb));
    // Candidate crossings: from points along the first outline to the nearest point of the
    // second, best by a straight-line estimate of the whole way.
    let mut cands: Vec<(f64, Pt, Pt)> = Vec::new();
    let step = (ra.pts.len() / 200).max(1);
    for &pa in ra.pts.iter().step_by(step) {
        let Some((_, pb, gap)) = nearest_on_ring(rb, pa) else {
            continue;
        };
        let guess = dist(from, pa) + gap + dist(pb, to);
        if guess <= max {
            cands.push((guess, pa, pb));
        }
    }
    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    let length = |p: &[Pt]| p.windows(2).map(|w| dist(w[0], w[1])).sum::<f64>();
    let mut best: Option<(f64, Vec<Pt>)> = None;
    for &(_, pa, pb) in cands.iter().take(8) {
        // Step just off the edges, so the crossing is tested inside the shape.
        let (ia, ib) = (lerp_pt(pa, pb, 0.02), lerp_pt(pb, pa, 0.02));
        if !segment_inside(rings, ia, ib) {
            continue;
        }
        let (Some(first), Some(second)) = (
            edge_path(&one_a, from, pa, max),
            edge_path(&one_b, pb, to, max),
        ) else {
            continue;
        };
        let total = length(&first) + dist(pa, pb) + length(&second);
        if total <= max && best.as_ref().is_none_or(|(t, _)| total < *t) {
            let mut path = first;
            path.extend(second);
            best = Some((total, path));
        }
    }
    best.map(|(_, p)| p)
}

fn lerp_pt(a: Pt, b: Pt, t: f64) -> Pt {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// Join consecutive runs by sewing along the shape's edge from one's end to the next's start,
/// instead of leaving a jump, when both ends sit on the same outline and the way along it is short.
fn join_along_edges(runs: Vec<Vec<Pt>>, rings: &[Ring], max: f64) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = Vec::with_capacity(runs.len());
    for run in runs {
        if let Some(prev) = out.last_mut()
            && let Some(path) = edge_path(rings, *prev.last().unwrap(), run[0], max)
                .or_else(|| edge_path_across(rings, *prev.last().unwrap(), run[0], max))
        {
            prev.extend(path);
            prev.extend(run);
            continue;
        }
        out.push(run);
    }
    out
}

/// The ring started at its vertex nearest `from` (closed), or reversed if its far end is nearer
/// (open), so sewing it begins close to where the needle is.
fn orient(r: &Ring, from: Pt) -> Ring {
    let mut pts = r.pts.clone();
    if r.closed {
        if let Some(k) =
            (0..pts.len()).min_by(|&a, &b| dist(pts[a], from).total_cmp(&dist(pts[b], from)))
        {
            pts.rotate_left(k);
        }
    } else if let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        && dist(last, from) < dist(first, from)
    {
        pts.reverse();
    }
    Ring {
        pts,
        closed: r.closed,
    }
}

fn dist(a: Pt, b: Pt) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Insert points so no segment is longer than `max`; original points are kept.
pub(crate) fn subdivide(pts: &[Pt], max: f64) -> Vec<Pt> {
    let Some(&first) = pts.first() else {
        return Vec::new();
    };
    let mut out = vec![first];
    for w in pts.windows(2) {
        let n = (dist(w[0], w[1]) / max).ceil().max(1.0) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            out.push([
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ]);
        }
    }
    out
}

/// Stitch length of an appliqué's placement line, and of its tack-down line.
const APPLIQUE_PLACEMENT_MM: f64 = 2.5;
const APPLIQUE_TACK_MM: f64 = 1.5;
/// Width of a zig-zag tack-down.
const APPLIQUE_ZIGZAG_MM: f64 = 2.0;

/// No more than `CROWD_MAX` needle drops of one satin object land within this of each other (mm).
pub(crate) const CROWD_RADIUS_MM: f64 = 0.3;
pub(crate) const CROWD_MAX: usize = 3;

/// Longest hidden link sewn between two strokes of a letter (mm).
const LINK_MAX_MM: f64 = 25.0;

/// The area of `rings` grown by `by` mm (shrunk if negative), as closed rings.
fn offset_rings(rings: &[Ring], by: f64) -> Vec<Ring> {
    let pts: Vec<Vec<Pt>> = rings.iter().map(|r| r.pts.clone()).collect();
    let region = crate::knockout::offset(&crate::knockout::region(&pts), by);
    crate::knockout::rings_of(&region)
        .into_iter()
        .map(|pts| Ring { pts, closed: true })
        .collect()
}

fn rotate_rings(rings: &[Ring], t: f64) -> Vec<Ring> {
    rings
        .iter()
        .map(|r| Ring {
            pts: r.pts.iter().map(|&p| rot(p, t)).collect(),
            closed: r.closed,
        })
        .collect()
}

/// Rows of a repeated pattern across the shape.
fn motif_fill(rings: &[Ring], angle_deg: f64, motif: Motif, size: f64) -> Vec<Vec<Pt>> {
    let t = angle_deg.to_radians();
    let turned = rotate_rings(rings, -t);
    let (lo, hi) = turned
        .iter()
        .flat_map(|r| &r.pts)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p[1]), hi.max(p[1]))
        });
    let mut out: Vec<Vec<Pt>> = Vec::new();
    if !(hi > lo) {
        return out;
    }
    let rows = ((hi - lo) / size).round().max(1.0) as usize;
    let step = (hi - lo) / rows as f64;
    for k in 0..rows {
        let y = lo + step * (k as f64 + 0.5);
        let mut row: Vec<Vec<Pt>> = crossings(&turned, y)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                crate::patterns::motif_row(c[0], c[1], y, motif, size, |p| inside_rings(&turned, p))
            })
            .filter(|r| r.len() >= 2)
            .collect();
        if k % 2 == 1 {
            row.reverse();
            row.iter_mut().for_each(|r| r.reverse());
        }
        out.extend(row);
    }
    for p in out.iter_mut().flatten() {
        *p = rot(*p, t);
    }
    out
}

/// Where the horizontal line at `y` crosses the rings, left to right.
fn crossings(rings: &[Ring], y: f64) -> Vec<f64> {
    let mut xs = Vec::new();
    for r in rings {
        for i in 0..r.pts.len() {
            let (p, q) = (r.pts[i], r.pts[(i + 1) % r.pts.len()]);
            // Half-open rule so a vertex exactly on the line is counted once.
            if (p[1] <= y && q[1] > y) || (q[1] <= y && p[1] > y) {
                xs.push(p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]));
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs
}

/// Stitch length of the lap that `outline` adds around a fill.
const OUTLINE_LENGTH_MM: f64 = 2.5;

/// A closed running-stitch lap around each ring. Each lap starts at the vertex nearest to where
/// the thread currently is, and the nearest remaining ring goes next, so travel stays short.
fn outline_laps(rings: &[Ring], from: Option<Pt>, length: f64) -> Vec<Vec<Pt>> {
    let mut left: Vec<&Ring> = rings.iter().collect();
    let mut at = from.unwrap_or([0.0, 0.0]);
    let mut out = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let nearest = |r: &Ring| {
            r.pts
                .iter()
                .enumerate()
                .map(|(k, p)| (k, dist(*p, at)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((0, f64::INFINITY))
        };
        let (pick, (start, _)) = left
            .iter()
            .enumerate()
            .map(|(n, r)| (n, nearest(r)))
            .min_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .unwrap();
        let ring = left.remove(pick);
        let mut pts = ring.pts.clone();
        pts.rotate_left(start);
        let lap = running(&Ring { pts, closed: true }, length);
        at = lap.last().copied().unwrap_or(at);
        out.push(lap);
    }
    out
}

fn running(r: &Ring, length: f64) -> Vec<Pt> {
    let mut pts = r.pts.clone();
    if r.closed {
        pts.push(pts[0]);
    }
    subdivide(&thin(&pts, length), length)
}

/// Turns sharper than this (degrees) are corners that a running stitch must land on.
const CORNER_DEG: f64 = 25.0;

/// Drop vertices that are closer than `length` to the last kept one, unless they are corners, so
/// a curve that was flattened into very short segments is not sewn with a stitch per vertex.
/// No kept span exceeds `length` unless a single input segment already does. The first and last
/// points are always kept.
fn thin(pts: &[Pt], length: f64) -> Vec<Pt> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let cos_corner = CORNER_DEG.to_radians().cos();
    let mut out = vec![pts[0]];
    let mut since = 0.0; // path length from the last kept point to vertex k-1
    for k in 1..pts.len() - 1 {
        let step = dist(pts[k - 1], pts[k]);
        if since + step > length && out.last() != Some(&pts[k - 1]) {
            // Adding this segment would overshoot: stop at the previous vertex.
            out.push(pts[k - 1]);
            since = 0.0;
        }
        since += step;
        let (a, b) = (
            [pts[k][0] - pts[k - 1][0], pts[k][1] - pts[k - 1][1]],
            [pts[k + 1][0] - pts[k][0], pts[k + 1][1] - pts[k][1]],
        );
        let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
        let corner = la > 1e-9 && lb > 1e-9 && (a[0] * b[0] + a[1] * b[1]) / (la * lb) < cos_corner;
        if corner {
            out.push(pts[k]);
            since = 0.0;
        }
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// Points along a path every `step` mm (plus the end), each with the unit
/// tangent of the segment it lies on.
fn sample(pts: &[Pt], step: f64) -> Vec<(Pt, Pt)> {
    let mut out: Vec<(Pt, Pt)> = Vec::new();
    let mut next = 0.0; // distance into the current segment of the next sample
    for w in pts.windows(2) {
        let len = dist(w[0], w[1]);
        if len < 1e-9 {
            continue;
        }
        let dir = [(w[1][0] - w[0][0]) / len, (w[1][1] - w[0][1]) / len];
        while next <= len + 1e-9 {
            out.push(([w[0][0] + dir[0] * next, w[0][1] + dir[1] * next], dir));
            next += step;
        }
        next -= len;
        // Make sure the very end of the path is sewn.
        if std::ptr::eq(w.as_ptr(), pts[pts.len() - 2..].as_ptr()) && step - next > 0.25 * step {
            out.push((w[1], dir));
        }
    }
    out
}

/// Center-run underlay for a satin column: one running stitch along the path.
fn satin_underlay(r: &Ring, length: f64) -> Vec<Pt> {
    let mut pts = r.pts.clone();
    if r.closed {
        pts.push(pts[0]);
    }
    running(&Ring { pts, closed: false }, length)
}

/// Replace each sample's tangent with the average over the samples within `half` indices, so the
/// direction turns gradually through a corner instead of jumping. Closed paths wrap around
/// (their last sample repeats the first). A tangent that averages to nothing (a hairpin turn)
/// keeps its own direction.
fn smooth_tangents(samples: &[(Pt, Pt)], half: usize, closed: bool) -> Vec<Pt> {
    let n = samples.len();
    let period = if closed {
        n.saturating_sub(1).max(1)
    } else {
        n
    };
    (0..n)
        .map(|i| {
            let (mut sx, mut sy) = (0.0, 0.0);
            for k in -(half as isize)..=(half as isize) {
                let j = i as isize + k;
                let j = if closed {
                    j.rem_euclid(period as isize) as usize
                } else if (0..n as isize).contains(&j) {
                    j as usize
                } else {
                    continue;
                };
                sx += samples[j].1[0];
                sy += samples[j].1[1];
            }
            let len = sx.hypot(sy);
            if len < 0.2 {
                samples[i].1
            } else {
                [sx / len, sy / len]
            }
        })
        .collect()
}

/// A zig-zag across the path: alternate sides at half the density spacing, so
/// needle holes on each side end up `density` apart. The column's direction is smoothed over
/// half its width, so corners fan out instead of kinking.
fn satin(r: &Ring, width: f64, density: f64) -> Vec<Pt> {
    satin_offset(r, width, 0.0, density)
}

/// Signed turn at each sample (positive toward the left normal `(-ty, tx)`), as the cross
/// product of the tangents just before and after it, over the distance between those samples.
/// It is the path's curvature (1/radius) at that point.
fn curvature(tangents: &[Pt], step: f64, closed: bool) -> Vec<f64> {
    let n = tangents.len();
    let period = if closed {
        n.saturating_sub(1).max(1)
    } else {
        n
    };
    (0..n)
        .map(|i| {
            let (prev, next) = if closed {
                ((i + period - 1) % period, (i + 1) % period)
            } else {
                (i.saturating_sub(1), (i + 1).min(n - 1))
            };
            if prev == next {
                return 0.0;
            }
            let (a, b) = (tangents[prev], tangents[next]);
            let cross = a[0] * b[1] - a[1] * b[0];
            let span = step * if closed { 2.0 } else { (next - prev) as f64 };
            cross.clamp(-1.0, 1.0).asin() / span
        })
        .collect()
}

/// [`satin`] for a column whose center lies `offset` mm to the left of the path (positive
/// toward the path's left normal), which is how a wide satin is split into several columns.
///
/// On the inside of a turn the needle holes of a column would crowd together (and cross when the
/// turn is tighter than the column is wide), so an inside end is pulled in to at most half the
/// local radius of the turn. That keeps the spacing there at no less than half the density.
///
/// Around a turn the outside edge is longer than the path, so stitches are placed by whichever
/// edge moves further: the outside of a corner gets holes `density` apart like a straight
/// column, instead of fanning out with gaps between them.
fn satin_offset(r: &Ring, width: f64, offset: f64, density: f64) -> Vec<Pt> {
    satin_sides(r, width, offset, density, true, None)
}

/// [`satin_offset`] that starts on the left edge (`start_left`) or the right one, and if `end_left`
/// is given, ends on that edge, with one more stitch across if needed.
fn satin_sides(
    r: &Ring,
    width: f64,
    offset: f64,
    density: f64,
    start_left: bool,
    end_left: Option<bool>,
) -> Vec<Pt> {
    let mut pts = r.pts.clone();
    if r.closed {
        pts.push(pts[0]);
    }
    let step = density / 2.0;
    const FINE: usize = 4;
    let fine = step / FINE as f64;
    let samples = sample(&pts, fine);
    if samples.is_empty() {
        return Vec::new();
    }
    let half = ((width / 2.0) / fine).round() as usize;
    let tangents = smooth_tangents(&samples, half, r.closed);
    let kappa = curvature(&tangents, fine, r.closed);
    let end = |p: Pt, t: Pt, k: f64, u: f64| {
        let mut u = u;
        // Inside of the turn: same sign as the curvature. Limit by the radius.
        if u * k > 0.0 && k.abs() > 1e-9 {
            u = u.signum() * u.abs().min(0.5 / k.abs());
        }
        [p[0] - t[1] * u, p[1] + t[0] * u]
    };
    let (ul, ur) = (offset + 0.5 * width, offset - 0.5 * width);
    let edges: Vec<(Pt, Pt)> = samples
        .iter()
        .zip(&tangents)
        .zip(&kappa)
        .map(|((&(p, _), &t), &k)| (end(p, t, k, ul), end(p, t, k, ur)))
        .collect();
    let mut out = Vec::with_capacity(edges.len() / FINE + 2);
    // The last hole on each edge (left, right).
    let mut last: [Option<Pt>; 2] = [None, None];
    let min_gap = 0.45 * density;
    let lerp = |a: Pt, b: Pt, t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    // Stitch places: where the edge that moves faster has gone another `step`.
    let mut places = vec![edges[0]];
    let mut moved = 0.0;
    for w in edges.windows(2) {
        let delta = dist(w[0].0, w[1].0).max(dist(w[0].1, w[1].1));
        let mut from = 0.0; // fraction of this piece already used
        while delta > 1e-12 && moved + delta * (1.0 - from) >= step {
            from += (step - moved) / delta;
            places.push((lerp(w[0].0, w[1].0, from), lerp(w[0].1, w[1].1, from)));
            moved = 0.0;
        }
        moved += delta * (1.0 - from);
    }
    // Always end on the path's last sample.
    if moved > 0.25 * step
        && let Some(&e) = edges.last()
    {
        places.push(e);
    }
    for e in &places {
        {
            let left = (out.len() % 2 == 0) == start_left;
            let (here, there) = if left { (e.0, e.1) } else { (e.1, e.0) };
            // A short stitch: where this edge has barely moved (the inside of a turn), stop
            // short of it rather than piercing next to the last hole.
            let side = usize::from(!left);
            let mut p = here;
            if let Some(q) = last[side] {
                for t in 1..=6 {
                    if dist(p, q) >= min_gap {
                        break;
                    }
                    let t = t as f64 * 0.1;
                    p = [
                        here[0] + (there[0] - here[0]) * t,
                        here[1] + (there[1] - here[1]) * t,
                    ];
                }
            }
            last[side] = Some(p);
            out.push(p);
        }
    }
    let on_left = (out.len() % 2 == 1) == start_left;
    if let (Some(want), Some(e)) = (end_left, places.last())
        && want != on_left
    {
        out.push(if want { e.0 } else { e.1 });
    }
    out
}

/// Satin wider than this gets edge runs and a zig-zag when underlay is chosen automatically.
const AUTO_EDGE_ZIGZAG_MM: f64 = 5.0;
/// How far inside the column's edge the edge-run underlay sits.
const UNDERLAY_INSET_MM: f64 = 0.4;

/// The path shifted `u` mm to the left of its direction (right for negative `u`), following
/// the column's smoothed direction so it turns corners the way the column does.
fn offset_path(r: &Ring, u: f64, window: f64) -> Vec<Pt> {
    let mut pts = r.pts.clone();
    if r.closed {
        pts.push(pts[0]);
    }
    let step = 0.5;
    let samples = sample(&pts, step);
    let half = (window / 2.0 / step).round() as usize;
    let tangents = smooth_tangents(&samples, half, r.closed);
    samples
        .iter()
        .zip(&tangents)
        .map(|(&(p, _), t)| [p[0] - t[1] * u, p[1] + t[0] * u])
        .collect()
}

/// A running line just inside each edge of the column: down the left edge and back up the right
/// (for a closed path, around the one loop and then around the other).
fn edge_run(r: &Ring, width: f64, length: f64) -> Vec<Pt> {
    let inset = UNDERLAY_INSET_MM.min(width / 4.0);
    let u = (width / 2.0 - inset).max(0.05);
    let side = |u: f64| {
        let pts = offset_path(r, u, width);
        running(&Ring { pts, closed: false }, length)
    };
    let mut out = side(u);
    let mut back = side(-u);
    if !r.closed {
        back.reverse();
    }
    out.extend(back);
    out
}

/// The underlay runs for one satin ring of `width`, sewn before the column.
fn satin_underlay_runs(
    r: &Ring,
    width: f64,
    kind: UnderlayKind,
    run_len: f64,
    zigzag_gap: f64,
) -> Vec<Vec<Pt>> {
    let inner = (width - 2.0 * UNDERLAY_INSET_MM.min(width / 4.0)).max(0.1);
    match kind {
        UnderlayKind::CenterRun => vec![satin_underlay(r, run_len)],
        UnderlayKind::EdgeRun => vec![edge_run(r, width, run_len)],
        UnderlayKind::Zigzag => vec![satin_offset(r, inner, 0.0, zigzag_gap)],
        UnderlayKind::EdgeAndZigzag => vec![
            edge_run(r, width, run_len),
            satin_offset(r, inner, 0.0, zigzag_gap),
        ],
    }
}

/// The same underlay kinds for a two-rail satin.
fn rails_underlay(
    left: &[Pt],
    right: &[Pt],
    kind: UnderlayKind,
    run_len: f64,
    zigzag_gap: f64,
) -> Vec<Vec<Pt>> {
    let run = |pts: Vec<Pt>| running(&Ring { pts, closed: false }, run_len);
    let edges = || {
        let mut out = run(left.to_vec());
        let mut back = run(right.to_vec());
        back.reverse();
        out.extend(back);
        out
    };
    match kind {
        UnderlayKind::CenterRun => vec![run(rail_middle(left, right))],
        UnderlayKind::EdgeRun => vec![edges()],
        UnderlayKind::Zigzag => vec![two_rail_satin(left, right, zigzag_gap, 0.0)],
        UnderlayKind::EdgeAndZigzag => {
            vec![edges(), two_rail_satin(left, right, zigzag_gap, 0.0)]
        }
    }
}

/// Keep the order of `runs` but reverse any that would start far from where the last one ended
/// and end near it, so underlay and column chain without long jumps.
/// Join consecutive runs whose gap is at most `max` (mm) with a straight stitch.
fn join_close(runs: Vec<Vec<Pt>>, max: f64) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = Vec::with_capacity(runs.len());
    for run in runs {
        if let Some(prev) = out.last_mut()
            && let (Some(&end), Some(&start)) = (prev.last(), run.first())
            && dist(end, start) <= max
        {
            prev.extend(run);
            continue;
        }
        out.push(run);
    }
    out
}

fn chain_reversing(runs: Vec<Vec<Pt>>) -> Vec<Vec<Pt>> {
    let mut out: Vec<Vec<Pt>> = Vec::with_capacity(runs.len());
    for mut r in runs {
        if r.is_empty() {
            continue;
        }
        if let Some(end) = out.last().and_then(|p| p.last()).copied()
            && dist(end, *r.last().unwrap()) < dist(end, r[0])
        {
            r.reverse();
        }
        out.push(r);
    }
    out
}

/// Point at fraction `t` (0..=1) of the way along a path, by length.
fn along(pts: &[Pt], cum: &[f64], t: f64) -> Pt {
    let total = *cum.last().unwrap();
    let d = t.clamp(0.0, 1.0) * total;
    let k = cum.partition_point(|&c| c < d).clamp(1, pts.len() - 1);
    let seg = cum[k] - cum[k - 1];
    let f = if seg < 1e-12 {
        0.0
    } else {
        (d - cum[k - 1]) / seg
    };
    [
        pts[k - 1][0] + (pts[k][0] - pts[k - 1][0]) * f,
        pts[k - 1][1] + (pts[k][1] - pts[k - 1][1]) * f,
    ]
}

fn cumulative(pts: &[Pt]) -> Vec<f64> {
    let mut cum = vec![0.0];
    for w in pts.windows(2) {
        cum.push(cum.last().unwrap() + dist(w[0], w[1]));
    }
    cum
}

/// Points halfway between the rails, as many as the longer rail would need at about 1 mm.
fn rail_middle(left: &[Pt], right: &[Pt]) -> Vec<Pt> {
    let (cl, cr) = (cumulative(left), cumulative(right));
    let len = cl.last().unwrap().max(*cr.last().unwrap());
    let n = (len / 1.0).ceil().max(1.0) as usize;
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (a, b) = (along(left, &cl, t), along(right, &cr, t));
            [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]
        })
        .collect()
}

/// Satin between two edges: the needle alternates between a point on the left rail and the point
/// the same fraction of the way along the right one, every `density / 2` of the longer rail, so
/// each rail gets holes about `density` apart. `pull` pushes the two ends of every stitch
/// apart (the satin widens by `2 * pull`).
fn two_rail_satin(left: &[Pt], right: &[Pt], density: f64, pull: f64) -> Vec<Pt> {
    let (cl, cr) = (cumulative(left), cumulative(right));
    let len = cl.last().unwrap().max(*cr.last().unwrap());
    let n = ((len / (density / 2.0)).ceil() as usize).max(1);
    (0..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let (a, b) = (along(left, &cl, t), along(right, &cr, t));
            let (p, q) = if i % 2 == 0 { (a, b) } else { (b, a) };
            // `p` is this stitch's end; push it away from the other end.
            let d = dist(p, q);
            if pull == 0.0 || d < 1e-9 {
                p
            } else {
                [
                    p[0] + (p[0] - q[0]) / d * pull,
                    p[1] + (p[1] - q[1]) / d * pull,
                ]
            }
        })
        .collect()
}

/// Columns for a satin of `width`: one, or, when `split` is positive and the width exceeds it,
/// the fewest equal side-by-side columns no wider than `split`.
fn satin_columns(r: &Ring, width: f64, density: f64, split: f64) -> Vec<Vec<Pt>> {
    if !(split > 0.0) || width <= split {
        return vec![satin(r, width, density)];
    }
    let n = (width / split).ceil() as usize;
    let w = width / n as f64;
    (0..n)
        .map(|j| {
            let offset = -width / 2.0 + w * (j as f64 + 0.5);
            // Each column ends next to the one sewn after it (every other one is sewn backwards).
            let even = j % 2 == 0;
            satin_sides(r, w, offset, density, !even, Some(even))
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Interval {
    a: f64,
    b: f64,
    used: bool,
}

struct Row {
    y: f64,
    /// Row number, used to stagger stitch positions between neighbouring rows.
    k: usize,
    ivs: Vec<Interval>,
}

fn rot(p: Pt, t: f64) -> Pt {
    let (s, c) = t.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c]
}

/// Tatami-style fill. Works in a frame rotated so rows are horizontal, finds
/// the inside of the shape on each row (even-odd, so holes work), then chains
/// overlapping intervals of neighbouring rows into serpentine runs. Rows that
/// cannot be chained (concave shapes) start a new run, which becomes a jump.
fn fill(rings: &[Ring], density: f64, angle_deg: f64, stitch_len: f64) -> Vec<Vec<Pt>> {
    fill_pulled(
        rings,
        (density, density),
        angle_deg,
        stitch_len,
        (0.0, 0.0),
        Stagger::Thirds,
    )
}

/// Widest strip (mm) that gets one angle when rows turn across a shape.
const BAND_MM: f64 = 2.5;

/// A fill whose row angle turns from `angles.0` to `angles.1` across the shape. The shape is cut
/// into strips across the middle direction of the rows, and each strip is filled at its own angle.
/// Equal angles are a plain fill.
fn fill_varying(
    rings: &[Ring],
    density: (f64, f64),
    angles: (f64, f64),
    stitch_len: f64,
    pull: (f64, f64),
    stagger: Stagger,
) -> Vec<Vec<Pt>> {
    if (angles.1 - angles.0).abs() < 1e-9 {
        return fill_pulled(rings, density, angles.0, stitch_len, pull, stagger);
    }
    let mid = ((angles.0 + angles.1) / 2.0).to_radians();
    // Strips are stacked along the direction at right angles to the middle row direction.
    let polys: Vec<Vec<Pt>> = rings
        .iter()
        .map(|r| r.pts.iter().map(|&p| rot(p, -mid)).collect())
        .collect();
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in polys.iter().flatten() {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    if !(hi[1] > lo[1]) {
        return Vec::new();
    }
    let bands = (((hi[1] - lo[1]) / BAND_MM).ceil() as usize).clamp(2, 40);
    let mut out = Vec::new();
    for b in 0..bands {
        let (y0, y1) = (
            lo[1] + (hi[1] - lo[1]) * b as f64 / bands as f64,
            lo[1] + (hi[1] - lo[1]) * (b + 1) as f64 / bands as f64,
        );
        // A hair of overlap between strips keeps the clipped pieces from leaving a gap.
        let pieces = crate::knockout::clip_box(
            &polys,
            [lo[0] - 1.0, y0 - if b == 0 { 1.0 } else { 0.0 }],
            [hi[0] + 1.0, y1 + if b + 1 == bands { 1.0 } else { 0.0 }],
        );
        if pieces.is_empty() {
            continue;
        }
        let spacing = |t: f64| density.0 + (density.1 - density.0) * t;
        let ends = (
            spacing(b as f64 / bands as f64),
            spacing((b + 1) as f64 / bands as f64),
        );
        let t = (b as f64 + 0.5) / bands as f64;
        let angle = angles.0 + (angles.1 - angles.0) * t;
        let strip: Vec<Ring> = pieces
            .into_iter()
            .map(|pts| Ring {
                pts: pts.into_iter().map(|p| rot(p, mid)).collect(),
                closed: true,
            })
            .collect();
        out.extend(order_runs(fill_pulled(
            &strip, ends, angle, stitch_len, pull, stagger,
        )));
    }
    out
}

/// Where two sorted lists of disjoint spans overlap.
fn intersect_spans(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if lo < hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// Concentric loops inward from the outline, `density` apart. Each loop starts where the previous
/// one ended (the nearest point of the nearest remaining loop), so the thread winds inward.
fn contour_runs(rings: &[Ring], density: f64, length: f64) -> Vec<Vec<Pt>> {
    let contours: Vec<Vec<Pt>> = rings.iter().map(|r| r.pts.clone()).collect();
    let mut left: Vec<Vec<Pt>> = crate::knockout::insets(&contours, density)
        .into_iter()
        .flatten()
        .filter(|r| r.len() >= 3)
        .collect();
    let mut out = Vec::new();
    let mut at: Option<Pt> = None;
    while !left.is_empty() {
        // Without a current position, begin with the first (outermost) loop.
        let target = at.unwrap_or(left[0][0]);
        let (pick, start) = left
            .iter()
            .enumerate()
            .flat_map(|(n, r)| {
                r.iter()
                    .enumerate()
                    .map(move |(k, p)| (n, k, dist(*p, target)))
            })
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(n, k, _)| (n, k))
            .unwrap();
        let mut pts = left.remove(pick);
        pts.rotate_left(start);
        let lap = running(&Ring { pts, closed: true }, length);
        at = lap.last().copied();
        out.push(lap);
    }
    out
}

/// [`fill`] with pull compensation: every row is lengthened by `pull` mm at each end (shortened
/// if negative; rows that would vanish are dropped).
/// `pull` is (along the rows, across them): rows are lengthened by `.0` at each end, and the
/// shape is eroded by `.1` across the rows (push compensation).
fn fill_pulled(
    rings: &[Ring],
    density: (f64, f64),
    angle_deg: f64,
    stitch_len: f64,
    pull: (f64, f64),
    stagger: Stagger,
) -> Vec<Vec<Pt>> {
    let (pull, push) = pull;
    let angle = angle_deg.to_radians();
    let polys: Vec<Vec<Pt>> = rings
        .iter()
        .map(|r| r.pts.iter().map(|&p| rot(p, -angle)).collect())
        .collect();
    let (mut ymin, mut ymax) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in polys.iter().flatten() {
        ymin = ymin.min(p[1]);
        ymax = ymax.max(p[1]);
    }

    let spacing = |y: f64| {
        let t = ((y - ymin) / (ymax - ymin).max(1e-9)).clamp(0.0, 1.0);
        density.0 + (density.1 - density.0) * t
    };
    let mut rows: Vec<Row> = Vec::new();
    let mut next = ymin + density.0 * 0.5;
    loop {
        let k = rows.len();
        let y = if density.0 == density.1 {
            ymin + density.0 * (k as f64 + 0.5)
        } else {
            next
        };
        if !(y < ymax) {
            break;
        }
        next = y + spacing(y);
        let spans = |y: f64| {
            let mut xs = Vec::new();
            for poly in &polys {
                for i in 0..poly.len() {
                    let (p, q) = (poly[i], poly[(i + 1) % poly.len()]);
                    // Half-open rule so a vertex exactly on the row is counted once.
                    if (p[1] <= y && q[1] > y) || (q[1] <= y && p[1] > y) {
                        xs.push(p[0] + (y - p[1]) * (q[0] - p[0]) / (q[1] - p[1]));
                    }
                }
            }
            xs.sort_by(f64::total_cmp);
            xs.as_chunks::<2>()
                .0
                .iter()
                .map(|c| (c[0], c[1]))
                .collect::<Vec<_>>()
        };
        // Pushed in across the rows: what is inside at every height within `push` of this row.
        let mut row = spans(y);
        if push > 0.0 {
            for k in [-1.0, -0.5, 0.5, 1.0] {
                row = intersect_spans(&row, &spans(y + k * push));
            }
        }
        let ivs = row
            .iter()
            .filter(|c| c.1 - c.0 + 2.0 * pull > 0.05)
            .map(|c| Interval {
                a: c.0 - pull,
                b: c.1 + pull,
                used: false,
            })
            .collect();
        rows.push(Row { y, k, ivs });
    }

    let mut runs: Vec<Vec<Pt>> = Vec::new();
    for r0 in 0..rows.len() {
        for i0 in 0..rows[r0].ivs.len() {
            if rows[r0].ivs[i0].used {
                continue;
            }
            rows[r0].ivs[i0].used = true;
            let Interval { a, b, .. } = rows[r0].ivs[i0];
            let mut run = Vec::new();
            push_interval(
                &mut run, rows[r0].y, rows[r0].k, a, b, true, stitch_len, stagger,
            );
            let (mut ca, mut cb, mut end_x, mut r) = (a, b, b, r0);
            while r + 1 < rows.len() {
                // Next row's unused interval that overlaps this one, nearest to where we are.
                let best = rows[r + 1]
                    .ivs
                    .iter()
                    .enumerate()
                    .filter(|(_, iv)| !iv.used && ca.max(iv.a) < cb.min(iv.b))
                    .map(|(j, iv)| (j, (iv.a - end_x).abs().min((iv.b - end_x).abs())))
                    .min_by(|x, y| x.1.total_cmp(&y.1));
                let Some((j, _)) = best else { break };
                rows[r + 1].ivs[j].used = true;
                let Interval { a, b, .. } = rows[r + 1].ivs[j];
                let ltr = (a - end_x).abs() <= (b - end_x).abs();
                push_interval(
                    &mut run,
                    rows[r + 1].y,
                    rows[r + 1].k,
                    a,
                    b,
                    ltr,
                    stitch_len,
                    stagger,
                );
                (ca, cb, end_x, r) = (a, b, if ltr { b } else { a }, r + 1);
            }
            runs.push(run);
        }
    }
    for p in runs.iter_mut().flatten() {
        *p = rot(*p, angle);
    }
    runs
}

/// Stitch points across one interval of a row, in the given direction. Interior
/// needle drops sit on a grid shifted by a third of the stitch length per row,
/// so holes in adjacent rows don't line up into visible ridges.
#[allow(clippy::too_many_arguments)]
fn push_interval(
    out: &mut Vec<Pt>,
    y: f64,
    k: usize,
    a: f64,
    b: f64,
    ltr: bool,
    len: f64,
    stagger: Stagger,
) {
    const MIN_GAP: f64 = 0.3; // don't drop a needle this close to an interval end
    let phase = match stagger {
        Stagger::Thirds => (k % 3) as f64 / 3.0 * len,
        Stagger::Halves => (k % 2) as f64 / 2.0 * len,
        Stagger::Aligned => 0.0,
        Stagger::Random => {
            // A fixed integer hash of the row number, so output is reproducible.
            let h = (k as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
            (h % 1000) as f64 / 1000.0 * len
        }
    };
    let first = ((a - phase) / len).ceil() as i64;
    let last = ((b - phase) / len).floor() as i64;
    let mut xs = vec![a];
    xs.extend(
        (first..=last)
            .map(|j| phase + j as f64 * len)
            .filter(|&x| x > a + MIN_GAP && x < b - MIN_GAP),
    );
    xs.push(b);
    if !ltr {
        xs.reverse();
    }
    out.extend(xs.into_iter().map(|x| [x, y]));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Ring {
        Ring {
            pts: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            closed: true,
        }
    }

    fn inside(p: Pt, r: &Ring) -> bool {
        let (xs, ys): (Vec<f64>, Vec<f64>) = r.pts.iter().map(|p| (p[0], p[1])).unzip();
        p[0] > xs.iter().cloned().fold(f64::INFINITY, f64::min)
            && p[0] < xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            && p[1] > ys.iter().cloned().fold(f64::INFINITY, f64::min)
            && p[1] < ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
    }

    #[test]
    fn rect_fill_is_one_serpentine_run_within_bounds() {
        let runs = fill(&[rect(0.0, 0.0, 20.0, 10.0)], 0.4, 0.0, 3.5);
        assert_eq!(runs.len(), 1, "a convex shape should be a single run");
        let rows = (10.0f64 / 0.4).floor() as usize;
        assert!(runs[0].len() >= rows * 2);
        for p in &runs[0] {
            assert!(
                p[0] >= -1e-9 && p[0] <= 20.0 + 1e-9 && p[1] > 0.0 && p[1] < 10.0,
                "{p:?}"
            );
        }
        // Rows alternate direction.
        assert_eq!(runs[0][0][0], 0.0);
        let first_row_end = runs[0].iter().position(|p| p[1] > runs[0][0][1]).unwrap();
        assert_eq!(runs[0][first_row_end - 1][0], 20.0);
        assert_eq!(runs[0][first_row_end][0], 20.0);
    }

    #[test]
    fn rotated_fill_stays_inside_the_shape() {
        let runs = fill(&[rect(0.0, 0.0, 20.0, 10.0)], 0.5, 30.0, 3.0);
        for p in runs.iter().flatten() {
            assert!(
                p[0] >= -1e-6 && p[0] <= 20.0 + 1e-6 && p[1] >= -1e-6 && p[1] <= 10.0 + 1e-6,
                "{p:?}"
            );
        }
    }

    #[test]
    fn thinning_keeps_corners_and_the_ends() {
        // A square outline with a vertex every 0.2 mm: the four corners must survive.
        let mut pts: Vec<Pt> = Vec::new();
        for k in 0..50 {
            pts.push([k as f64 * 0.2, 0.0]);
        }
        for k in 0..50 {
            pts.push([10.0, k as f64 * 0.2]);
        }
        pts.push([10.0, 10.0]);
        let t = thin(&pts, 2.5);
        assert!(t.len() < 20, "{} points", t.len());
        assert!(
            t.contains(&[9.8, 0.0]) || t.contains(&[10.0, 0.0]),
            "the corner at (10, 0) was lost"
        );
        assert_eq!(t.first(), pts.first());
        assert_eq!(t.last(), pts.last());
        for w in t.windows(2) {
            assert!(dist(w[0], w[1]) <= 2.5 + 1e-9, "span {}", dist(w[0], w[1]));
        }
    }

    #[test]
    fn holes_are_not_sewn_across() {
        let outer = rect(0.0, 0.0, 30.0, 30.0);
        let hole = rect(10.0, 10.0, 10.0, 10.0);
        let runs = fill(&[outer, rect(10.0, 10.0, 10.0, 10.0)], 0.5, 0.0, 3.0);
        assert!(
            runs.len() > 1,
            "rows split by the hole should not all chain"
        );
        for run in &runs {
            for w in run.windows(2) {
                let mid = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
                assert!(!inside(mid, &hole), "stitch {w:?} crosses the hole");
            }
        }
    }

    fn travel(runs: &[Vec<Pt>]) -> f64 {
        runs.windows(2)
            .map(|w| dist(*w[0].last().unwrap(), w[1][0]))
            .sum()
    }

    #[test]
    fn run_ordering_shortens_travel_and_keeps_every_point() {
        // Runs scattered so that visiting them in the given order zig-zags across the page.
        let runs: Vec<Vec<Pt>> = [0.0, 50.0, 10.0, 60.0, 20.0, 70.0, 30.0, 80.0]
            .iter()
            .map(|&x| vec![[x, 0.0], [x + 5.0, 0.0]])
            .collect();
        let ordered = order_runs(runs.clone());
        assert!(
            travel(&ordered) < travel(&runs) / 2.0,
            "{} vs {}",
            travel(&ordered),
            travel(&runs)
        );
        let key = |r: &Vec<Pt>| {
            let mut pts = r.clone();
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
            pts.iter().map(|p| (p[0] * 10.0) as i64).collect::<Vec<_>>()
        };
        let (mut a, mut b): (Vec<_>, Vec<_>) = (
            runs.iter().map(key).collect(),
            ordered.iter().map(key).collect(),
        );
        a.sort();
        b.sort();
        assert_eq!(a, b, "same runs, possibly reversed");
        assert_eq!(ordered[0], runs[0], "the first run stays first");
    }

    #[test]
    fn a_run_is_entered_from_its_nearer_end() {
        let runs = vec![
            vec![[0.0, 0.0], [10.0, 0.0]],
            vec![[100.0, 0.0], [20.0, 0.0]], // its far end (20) is closest to us
            vec![[30.0, 0.0], [40.0, 0.0]],
        ];
        let ordered = order_runs(runs);
        assert_eq!(
            ordered[1].first(),
            Some(&[20.0, 0.0]),
            "reversed to enter at x=20"
        );
        // That run now ends at x=100, so the last one is entered at its nearer end, 40.
        assert_eq!(ordered[2].first(), Some(&[40.0, 0.0]));
    }

    fn plan_of(json: &str) -> Vec<Block> {
        plan(&Project::from_json(json).unwrap()).unwrap()
    }

    fn pts_of(blocks: &[Block]) -> usize {
        blocks
            .iter()
            .flat_map(|b| &b.runs)
            .map(|r| r.pts.len())
            .sum()
    }

    #[test]
    fn fill_underlay_adds_a_sparse_crosswise_layer_inside_the_shape() {
        let mk = |u: bool| {
            plan_of(&format!(
                r##"{{"objects":[{{"geometry":{{"type":"rect","x":0,"y":0,"width":20,"height":20}},
                "stitch":{{"type":"fill","underlay":{u}}},"color":"#000000"}}]}}"##
            ))
        };
        let (plain, under) = (mk(false), mk(true));
        let (n0, n1) = (pts_of(&plain), pts_of(&under));
        assert!(n1 > n0 && n1 < n0 * 2, "{n0} -> {n1}: a sparse extra layer");
        assert!(under[0].runs.iter().flat_map(|r| &r.pts).all(|p| {
            (-1e-6..=20.0 + 1e-6).contains(&p[0]) && (-1e-6..=20.0 + 1e-6).contains(&p[1])
        }));
        // The underlay runs first: its rows are vertical (perpendicular to the 0 deg top rows).
        let first = &under[0].runs[0].pts;
        assert!(
            (first[0][0] - first[1][0]).abs() < 1e-6,
            "underlay rows run along y"
        );
    }

    #[test]
    fn underlay_settings_change_the_output_and_are_validated() {
        let json = |extra: &str| {
            format!(
                r##"{{"settings":{{{extra}}},"objects":[{{"geometry":{{"type":"rect","x":0,"y":0,"width":20,"height":20}},
                "stitch":{{"type":"fill","underlay":true}},"color":"#000000"}}]}}"##
            )
        };
        let n = |extra: &str| pts_of(&plan_of(&json(extra)));
        assert!(n(r#""underlay_spacing_mm":1.0"#) > n(r#""underlay_spacing_mm":4.0"#));
        let bad = Project::from_json(&json(r#""lock_length_mm":0"#)).unwrap();
        assert!(plan(&bad).is_err());
    }

    /// Largest angle (degrees) between consecutive zigzag stitch directions' normals, i.e. how
    /// abruptly the column turns.
    fn max_turn_deg(pts: &[Pt]) -> f64 {
        // Each pair of stitches (one left, one right) gives a cross-direction; compare successive
        // cross-directions two apart (same side).
        let dirs: Vec<Pt> = pts
            .windows(2)
            .map(|w| {
                let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
                let l = dx.hypot(dy);
                [dx / l, dy / l]
            })
            .collect();
        dirs.windows(3)
            .map(|d| {
                let dot = (d[0][0] * d[2][0] + d[0][1] * d[2][1]).clamp(-1.0, 1.0);
                dot.acos().to_degrees()
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn satin_turns_gradually_at_a_sharp_corner() {
        // An L with a 90 degree corner. Unsmoothed, the stitch direction flips 90 degrees between
        // neighbouring stitches; smoothed over the width it should take many small steps.
        let l = Ring {
            pts: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]],
            closed: false,
        };
        let pts = satin(&l, 4.0, 0.4);
        let turn = max_turn_deg(&pts);
        assert!(turn < 35.0, "max turn {turn} degrees");
        // And straight stretches are unchanged: stitches stay perpendicular to a straight line.
        let line = Ring {
            pts: vec![[0.0, 0.0], [30.0, 0.0]],
            closed: false,
        };
        assert!(
            satin(&line, 4.0, 0.4)
                .iter()
                .all(|p| (p[1].abs() - 2.0).abs() < 1e-9)
        );
    }

    #[test]
    fn closed_satin_wraps_smoothly_through_its_seam() {
        let sq = Ring {
            pts: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            closed: true,
        };
        let pts = satin(&sq, 3.0, 0.4);
        assert!(max_turn_deg(&pts) < 45.0);
        assert!(pts.iter().all(|p| p[0].is_finite() && p[1].is_finite()));
    }

    #[test]
    fn satin_underlay_runs_down_the_center_first() {
        let mk = |u: bool| {
            plan_of(&format!(
                r##"{{"objects":[{{"geometry":{{"type":"polyline","points":[[0,0],[30,0]]}},
                "stitch":{{"type":"satin","width_mm":4,"underlay":{u}}},"color":"#000000"}}]}}"##
            ))
        };
        let under = mk(true);
        assert_eq!(under[0].runs.len(), 2);
        assert!(
            under[0].runs[0].pts.iter().all(|p| p[1].abs() < 1e-9),
            "center line"
        );
        assert_eq!(mk(false)[0].runs.len(), 1);
    }

    fn square(x: f64, y: f64, size: f64) -> Ring {
        Ring {
            pts: vec![[x, y], [x + size, y], [x + size, y + size], [x, y + size]],
            closed: true,
        }
    }

    fn two_runs(a_end: Pt, b_start: Pt) -> Vec<Vec<Pt>> {
        vec![
            vec![[a_end[0] - 1.0, a_end[1]], a_end],
            vec![b_start, [b_start[0] + 1.0, b_start[1]]],
        ]
    }

    #[test]
    fn runs_are_joined_when_the_connection_stays_inside() {
        let rings = [square(0.0, 0.0, 30.0)];
        let joined = join_inside(two_runs([10.0, 10.0], [12.0, 11.0]), &rings);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].len(), 4, "every stitch is kept");
    }

    #[test]
    fn a_hole_in_the_way_keeps_the_jump() {
        // A 30 mm square with a 6 mm hole between the two runs.
        let rings = [square(0.0, 0.0, 30.0), square(11.0, 8.0, 6.0)];
        let runs = two_runs([9.0, 11.0], [19.0, 11.0]);
        assert_eq!(join_inside(runs, &rings).len(), 2);
    }

    #[test]
    fn separate_shapes_and_long_gaps_are_not_joined() {
        // Two squares with empty space between them: the connection leaves the shape.
        let rings = [square(0.0, 0.0, 10.0), square(14.0, 0.0, 10.0)];
        assert_eq!(
            join_inside(two_runs([9.0, 5.0], [15.0, 5.0]), &rings).len(),
            2
        );
        // Inside one big square but farther than the travel limit.
        let big = [square(0.0, 0.0, 60.0)];
        assert_eq!(
            join_inside(
                two_runs([5.0, 30.0], [5.0 + MAX_TRAVEL_MM + 5.0, 30.0]),
                &big
            )
            .len(),
            2
        );
    }

    #[test]
    fn joined_fill_stays_inside_the_shape_and_holes() {
        // A ring-shaped fill (outer square with a hole): joining must not tunnel across the hole.
        let rings = [square(0.0, 0.0, 30.0), square(10.0, 10.0, 10.0)];
        let runs = fill(&rings, 0.4, 0.0, 3.5);
        let joined = join_inside(order_runs(runs), &rings);
        for run in &joined {
            for w in run.windows(2) {
                let mid = [(w[0][0] + w[1][0]) / 2.0, (w[0][1] + w[1][1]) / 2.0];
                let in_hole = mid[0] > 10.4 && mid[0] < 19.6 && mid[1] > 10.4 && mid[1] < 19.6;
                assert!(!in_hole, "a stitch crosses the hole at {mid:?}");
            }
        }
    }

    #[test]
    fn the_text_example_needs_fewer_jumps_after_joining() {
        let p = Project::from_json(include_str!("../../../examples/text.json")).unwrap();
        let jumps = crate::compile::compile(&p).unwrap().stats.jumps;
        assert!(jumps <= 46, "{jumps} jumps (was 50 before joining)");
    }

    /// Stitches (not subdivision points) that fall outside the glyphs by more than `slack` mm.
    fn satin_text_strays(text: &str, font: &str, height: f64, slack: f64) -> Vec<(Pt, Pt)> {
        let json = format!(
            r##"{{"objects":[{{"geometry":{{"type":"text","text":"{text}","x":0,"y":0,"height_mm":{height},"font":"{font}"}},
            "stitch":{{"type":"satin"}},"color":"#000000"}}]}}"##
        );
        let project = Project::from_json(&json).unwrap();
        let rings: Vec<Ring> = project.objects[0]
            .geometry
            .rings()
            .into_iter()
            .map(|(pts, closed)| Ring { pts, closed })
            .collect();
        let near = |p: Pt| {
            let d = slack * std::f64::consts::FRAC_1_SQRT_2;
            [
                [0.0, 0.0],
                [slack, 0.0],
                [-slack, 0.0],
                [0.0, slack],
                [0.0, -slack],
                [d, d],
                [d, -d],
                [-d, d],
                [-d, -d],
            ]
            .iter()
            .any(|o| inside_rings(&rings, [p[0] + o[0], p[1] + o[1]]))
        };
        let blocks = plan(&project).unwrap();
        let mut bad = Vec::new();
        for run in blocks.iter().flat_map(|b| &b.runs) {
            for w in run.pts.windows(2) {
                if !near(w[0]) || !near(w[1]) {
                    bad.push((w[0], w[1]));
                }
            }
        }
        bad
    }

    #[test]
    fn satin_lettering_stays_inside_the_letters() {
        for (text, font) in [
            ("Satin", "sans_bold"),
            ("Hello World", "sans"),
            ("Serif Ag8", "serif_bold"),
        ] {
            let bad = satin_text_strays(text, font, 12.0, 0.3);
            assert!(
                bad.is_empty(),
                "{text}: {} stitches outside, first {:?}",
                bad.len(),
                bad.first()
            );
        }
    }

    #[test]
    fn no_stitch_exceeds_max_length() {
        let pts = subdivide(&[[0.0, 0.0], [10.0, 0.0], [10.0, 7.0]], 2.5);
        assert!(pts.windows(2).all(|w| dist(w[0], w[1]) <= 2.5 + 1e-9));
        assert_eq!(pts.first(), Some(&[0.0, 0.0]));
        assert_eq!(pts.last(), Some(&[10.0, 7.0]));
        assert!(pts.contains(&[10.0, 0.0]), "corners must be kept");
    }

    #[test]
    fn satin_zigzags_across_the_path() {
        let line = Ring {
            pts: vec![[0.0, 0.0], [10.0, 0.0]],
            closed: false,
        };
        let pts = satin(&line, 4.0, 0.4);
        assert!(pts.len() >= 50);
        for (i, p) in pts.iter().enumerate() {
            let expected = if i % 2 == 0 { 2.0 } else { -2.0 };
            assert!((p[1] - expected).abs() < 1e-9, "point {i} {p:?}");
        }
        assert!(
            (pts.last().unwrap()[0] - 10.0).abs() < 1e-9,
            "must reach the end"
        );
    }

    /// Plan one object from JSON pieces and return its runs as point lists.
    fn runs_of(geometry: &str, stitch: &str) -> Vec<Vec<Pt>> {
        let p = Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{geometry},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap();
        let blocks = plan(&p).unwrap();
        blocks
            .into_iter()
            .flat_map(|b| b.runs)
            .map(|r| r.pts)
            .collect()
    }

    const BOX30: &str = r#"{"type":"rect","x":0,"y":0,"width":30,"height":20}"#;

    #[test]
    fn short_stitches_merge_but_corners_ends_and_row_turns_stay() {
        // A row that ends 0.3 mm after its last full stitch, turns, and comes back.
        let row = [
            [0.0, 0.0],
            [3.5, 0.0],
            [7.0, 0.0],
            [7.3, 0.0],
            [7.3, 0.4],
            [3.8, 0.4],
        ];
        let merged = merge_short(&row, 12.0);
        assert_eq!(
            merged,
            vec![[0.0, 0.0], [3.5, 0.0], [7.3, 0.0], [7.3, 0.4], [3.8, 0.4]]
        );
        assert_eq!(
            short_stitches(&merged, true),
            0,
            "the 0.4 mm turn between rows is not counted"
        );
        assert_eq!(short_stitches(&merged, false), 1, "unless it isn't a fill");
        // Fine steps along a gentle curve become stitches of at least 0.5 mm.
        let arc: Vec<Pt> = (0..=100)
            .map(|k| {
                let a = k as f64 / 100.0;
                [20.0 * a.cos(), 20.0 * a.sin()]
            })
            .collect();
        let merged = merge_short(&arc, 12.0);
        assert_eq!(merged[0], arc[0]);
        assert_eq!(merged.last(), arc.last());
        assert_eq!(short_stitches(&merged, false), 0);
        assert!(merged.windows(2).all(|w| dist(w[0], w[1]) <= 1.0));
        // A sharp corner reached by a short step keeps its point.
        let corner = [[0.0, 0.0], [5.0, 0.0], [5.3, 0.0], [5.3, 5.0]];
        assert!(merge_short(&corner, 12.0).contains(&[5.3, 0.0]));
        // Never past the longest stitch allowed.
        let tight = [[0.0, 0.0], [3.0, 0.0], [3.2, 0.0], [6.2, 0.0]];
        assert_eq!(merge_short(&tight, 3.1), tight.to_vec());
    }

    #[test]
    fn a_fill_on_a_finely_curved_shape_has_almost_no_short_stitches() {
        // A circle flattened into many tiny segments: travel along its edge used to stop at each.
        let runs = runs_of(
            r#"{"type":"ellipse","cx":0,"cy":0,"rx":15,"ry":10}"#,
            r#"{"type":"fill","underlay":true,"underlay_edge":true}"#,
        );
        let all: usize = runs.iter().map(|r| r.len() - 1).sum();
        let short: usize = runs.iter().map(|r| short_stitches(r, true)).sum();
        assert!(short * 100 < all, "{short} of {all} stitches are short");
        // Rows still reach the edge: the extreme points are on the ellipse.
        let reach = runs
            .iter()
            .flatten()
            .map(|p| p[0].abs())
            .fold(0.0, f64::max);
        assert!(reach > 14.5, "{reach}");
    }
    const RING30: &str = r#"{"type":"compound","rings":[[[0,0],[30,0],[30,30],[0,30]],[[10,10],[20,10],[20,20],[10,20]]]}"#;

    #[test]
    fn contour_fill_winds_inward_in_one_path_and_avoids_holes() {
        let runs = runs_of(
            RING30,
            r#"{"type":"fill","style":"contour","density_mm":0.5}"#,
        );
        let pts: usize = runs.iter().map(|r| r.len()).sum();
        assert!(pts > 400, "{pts}");
        assert!(
            runs.len() <= 6,
            "loops are linked, not separate jumps: {}",
            runs.len()
        );
        for p in runs.iter().flatten() {
            let in_outer = p[0] > -0.01 && p[0] < 30.01 && p[1] > -0.01 && p[1] < 30.01;
            let in_hole = p[0] > 10.0 + 0.1 && p[0] < 20.0 - 0.1 && p[1] > 10.1 && p[1] < 19.9;
            assert!(in_outer && !in_hole, "{p:?}");
        }
        // The loops are concentric: stitches reach well inside the band between outline and hole.
        let near_outer_edge = runs.iter().flatten().filter(|p| p[0] < 0.5).count();
        let mid_band = runs
            .iter()
            .flatten()
            .filter(|p| (p[0] - 5.0).abs() < 0.3)
            .count();
        assert!(near_outer_edge > 0 && mid_band > 0);
    }

    #[test]
    fn contour_fill_of_a_thin_shape_is_empty_not_a_panic() {
        let runs = runs_of(
            r#"{"type":"rect","x":0,"y":0,"width":0.3,"height":10}"#,
            r#"{"type":"fill","style":"contour"}"#,
        );
        assert!(runs.is_empty() || runs.iter().all(|r| !r.is_empty()));
    }

    #[test]
    fn a_turning_fill_changes_row_direction_across_the_shape() {
        let plain = runs_of(BOX30, r#"{"type":"fill","angle_deg":0}"#);
        let turning = runs_of(BOX30, r#"{"type":"fill","angle_deg":0,"angle_end_deg":60}"#);
        // Every stitch stays in the box (with a hair of tolerance).
        for p in turning.iter().flatten() {
            assert!(
                p[0] > -0.05 && p[0] < 30.05 && p[1] > -0.05 && p[1] < 20.05,
                "{p:?}"
            );
        }
        let slope = |runs: &[Vec<Pt>], lo: f64, hi: f64| -> f64 {
            // Mean absolute direction (degrees from horizontal) of long stitches in a y-band.
            let (mut sum, mut n) = (0.0f64, 0.0f64);
            for w in runs.iter().flat_map(|r| r.windows(2)) {
                let (dx, dy) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
                let mid_y = (w[0][1] + w[1][1]) / 2.0;
                if dx.hypot(dy) > 1.5 && mid_y >= lo && mid_y < hi {
                    sum += dy.atan2(dx.abs()).to_degrees().abs();
                    n += 1.0;
                }
            }
            sum / n.max(1.0)
        };
        assert!(slope(&plain, 0.0, 20.0) < 1.0);
        let (a, b) = (slope(&turning, 0.0, 6.0), slope(&turning, 14.0, 20.0));
        assert!(
            (a - b).abs() > 8.0,
            "angles should differ across the shape: {a} vs {b}"
        );
        let (np, nt): (usize, usize) = (
            plain.iter().map(|r| r.len()).sum(),
            turning.iter().map(|r| r.len()).sum(),
        );
        assert!(nt > np / 2 && nt < np * 2, "{np} vs {nt}");
    }

    #[test]
    fn stagger_sets_how_needle_drops_line_up_between_rows() {
        let xs_of_row = |stitch: &str, k: usize| -> Vec<i64> {
            let runs = runs_of(BOX30, stitch);
            let mut rows: Vec<f64> = runs
                .iter()
                .flatten()
                .map(|p| (p[1] * 100.0).round() / 100.0)
                .collect();
            rows.sort_by(f64::total_cmp);
            rows.dedup();
            let y = rows[k];
            let mut xs: Vec<i64> = runs
                .iter()
                .flatten()
                .filter(|p| ((p[1] * 100.0).round() / 100.0 - y).abs() < 1e-9)
                .map(|p| (p[0] * 100.0).round() as i64)
                .collect();
            xs.sort();
            xs
        };
        let aligned = r#"{"type":"fill","stagger":"aligned"}"#;
        let (a, b) = (xs_of_row(aligned, 3), xs_of_row(aligned, 4));
        assert_eq!(
            a[1..a.len() - 1],
            b[1..b.len() - 1],
            "aligned drops share x positions"
        );
        let thirds = r#"{"type":"fill"}"#;
        let (a, b) = (xs_of_row(thirds, 3), xs_of_row(thirds, 4));
        assert_ne!(a[1..a.len() - 1], b[1..b.len() - 1]);
    }

    #[test]
    fn new_fill_fields_stay_out_of_the_json_unless_used() {
        let p = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":5,"height":5},"stitch":{"type":"fill"},"color":"#000000"}]}"##,
        )
        .unwrap();
        let json = p.to_json().unwrap();
        assert!(
            !json.contains("style") && !json.contains("stagger") && !json.contains("angle_end")
        );
    }

    fn min_same_side_gap(pts: &[Pt]) -> f64 {
        (0..pts.len().saturating_sub(2))
            .map(|i| dist(pts[i], pts[i + 2]))
            .fold(f64::INFINITY, f64::min)
    }

    fn fill_extent(stitch: &str, settings: &str) -> (f64, f64, f64, f64) {
        let p = Project::from_json(&format!(
            r##"{{"settings":{{{settings}}},"objects":[{{"geometry":{{"type":"rect","x":-10,"y":-10,"width":20,"height":20}},
            "stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap();
        let pts: Vec<Pt> = plan(&p)
            .unwrap()
            .iter()
            .flat_map(|b| &b.runs)
            .flat_map(|r| r.pts.clone())
            .collect();
        pts.iter().fold(
            (f64::MAX, f64::MIN, f64::MAX, f64::MIN),
            |(a, b, c, d), p| (a.min(p[0]), b.max(p[0]), c.min(p[1]), d.max(p[1])),
        )
    }

    #[test]
    fn push_compensation_pulls_in_the_first_and_last_rows_only() {
        let rows = r#"{"type":"fill","angle_deg":0}"#;
        let plain = fill_extent(rows, r#""lock_stitches":false"#);
        let pushed = fill_extent(rows, r#""lock_stitches":false,"push_compensation_mm":0.8"#);
        // Rows run along x: their ends stay put, the top and bottom rows move in.
        assert!(
            (pushed.0 - plain.0).abs() < 0.05 && (pushed.1 - plain.1).abs() < 0.05,
            "{plain:?} {pushed:?}"
        );
        assert!(
            pushed.2 > plain.2 + 0.5 && pushed.3 < plain.3 - 0.5,
            "{plain:?} {pushed:?}"
        );
        let bad =
            Project::from_json(r#"{"settings":{"push_compensation_mm":5},"objects":[]}"#).unwrap();
        assert!(plan(&bad).is_err());
    }

    #[test]
    fn pull_compensation_grows_contour_and_spiral_fills() {
        for style in ["contour", "spiral"] {
            let stitch = format!(r#"{{"type":"fill","style":"{style}"}}"#);
            let plain = fill_extent(&stitch, r#""lock_stitches":false"#);
            let pulled = fill_extent(
                &stitch,
                r#""lock_stitches":false,"pull_compensation_mm":0.5"#,
            );
            assert!(
                pulled.0 < plain.0 - 0.3 && pulled.1 > plain.1 + 0.3,
                "{style}: {plain:?} {pulled:?}"
            );
            assert!(
                pulled.2 < plain.2 - 0.3 && pulled.3 > plain.3 + 0.3,
                "{style}: {plain:?} {pulled:?}"
            );
        }
    }

    #[test]
    fn the_outside_of_a_corner_keeps_its_density() {
        let corner = Ring {
            pts: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]],
            closed: false,
        };
        let pts = satin(&corner, 6.0, 0.4);
        // The outside edge: holes about 6 mm from the inside corner (17, 3).
        let outside = |p: Pt| dist(p, [17.0, 3.0]) > 5.5;
        let widest = (0..pts.len() - 2)
            .filter(|&i| outside(pts[i]) && outside(pts[i + 2]))
            .map(|i| dist(pts[i], pts[i + 2]))
            .fold(0.0, f64::max);
        assert!(
            widest < 0.4 * 1.3,
            "holes on the outside spread to {widest} mm"
        );
        // Every stitch still crosses the column: no two holes in a row on one edge.
        assert!(pts.windows(2).all(|w| dist(w[0], w[1]) > 1.0));
    }

    #[test]
    fn inside_of_a_corner_does_not_bunch_up() {
        let corner = Ring {
            pts: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]],
            closed: false,
        };
        let pts = satin(&corner, 6.0, 0.4);
        let gap = min_same_side_gap(&pts);
        // Without limiting the inner end, the holes on the inside of the turn crowd to a
        // fraction of the density.
        assert!(gap >= 0.4 * 0.45, "needle holes crowd on the inside: {gap}");
        // The straight parts still reach the full width on both sides.
        let ys: Vec<f64> = pts.iter().filter(|p| p[0] < 10.0).map(|p| p[1]).collect();
        assert!(
            ys.iter().any(|y| (y - 3.0).abs() < 1e-6) && ys.iter().any(|y| (y + 3.0).abs() < 1e-6)
        );
    }

    #[test]
    fn wide_satin_splits_into_equal_columns_when_asked() {
        let line = Ring {
            pts: vec![[0.0, 0.0], [20.0, 0.0]],
            closed: false,
        };
        assert_eq!(satin_columns(&line, 12.0, 0.4, 0.0).len(), 1);
        assert_eq!(satin_columns(&line, 6.0, 0.4, 7.0).len(), 1);
        let cols = satin_columns(&line, 15.0, 0.4, 7.0);
        assert_eq!(cols.len(), 3, "15 mm / 7 mm needs three 5 mm columns");
        let mut spans: Vec<(f64, f64)> = cols
            .iter()
            .map(|c| {
                let lo = c.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
                let hi = c.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
                (lo, hi)
            })
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!((spans[0].0 + 7.5).abs() < 1e-6 && (spans[2].1 - 7.5).abs() < 1e-6);
        for w in spans.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 1e-6, "columns touch: {spans:?}");
        }
        assert!(spans.iter().all(|s| (s.1 - s.0 - 5.0).abs() < 1e-6));
    }

    const RAILS: &str =
        r#"{"type":"rails","left":[[0,0],[10,0],[20,5]],"right":[[0,8],[10,8],[20,16]]}"#;

    #[test]
    fn two_rail_satin_zigzags_from_one_rail_to_the_other() {
        let runs = runs_of(RAILS, r#"{"type":"satin","density_mm":0.4}"#);
        assert_eq!(runs.len(), 1);
        let pts = &runs[0];
        assert!(pts.len() > 80, "{}", pts.len());
        // Points alternate between the rails: on the first stretch, y = 0 then y = 8.
        let start: Vec<f64> = pts.iter().take(6).map(|p| p[1]).collect();
        assert!(
            start.iter().step_by(2).all(|y| y.abs() < 0.5)
                || start.iter().step_by(2).all(|y| (y - 8.0).abs() < 0.5),
            "{start:?}"
        );
        // Every stitch spans between the rails: at least the rail gap minus a little.
        let long = pts.windows(2).filter(|w| dist(w[0], w[1]) > 7.0).count();
        assert!(
            long as f64 > pts.len() as f64 * 0.9,
            "{long} of {}",
            pts.len()
        );
        // Both ends are reached.
        assert!(pts.iter().any(|p| p[0] > 19.9) && pts.iter().any(|p| p[0] < 0.1));
    }

    #[test]
    fn two_rail_pull_widens_each_stitch_and_underlay_runs_between_rails() {
        let plain = two_rail_satin(
            &[[0.0, 0.0], [10.0, 0.0]],
            &[[0.0, 4.0], [10.0, 4.0]],
            0.4,
            0.0,
        );
        let pulled = two_rail_satin(
            &[[0.0, 0.0], [10.0, 0.0]],
            &[[0.0, 4.0], [10.0, 4.0]],
            0.4,
            0.5,
        );
        assert!((dist(plain[0], plain[1]) - 4.0).abs() < 0.05);
        assert!((dist(pulled[0], pulled[1]) - 5.0).abs() < 0.05);
        let with = runs_of(RAILS, r#"{"type":"satin","underlay":true}"#);
        assert_eq!(with.len(), 2);
        assert!(
            with[0].iter().all(|p| p[1] > -0.1 && p[1] < 16.1),
            "underlay is between the rails"
        );
    }

    #[test]
    fn rails_fill_as_the_area_between_them_and_reject_short_rails() {
        let runs = runs_of(RAILS, r#"{"type":"fill"}"#);
        assert!(runs.iter().map(|r| r.len()).sum::<usize>() > 100);
        let bad = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"rails","left":[[0,0]],"right":[[0,1],[1,1]]},"stitch":{"type":"satin"},"color":"#000000"}]}"##,
        )
        .unwrap();
        assert!(plan(&bad).is_err());
    }

    const BAR: &str = r#"{"type":"polyline","points":[[0,0],[30,0]]}"#;

    #[test]
    fn edge_run_underlay_runs_just_inside_both_edges() {
        let runs = runs_of(
            BAR,
            r#"{"type":"satin","width_mm":6,"underlay":true,"underlay_kind":"edge_run"}"#,
        );
        // Underlay first (one run: out along one edge and back along the other), then the column.
        assert_eq!(runs.len(), 2);
        let ys: Vec<f64> = runs[0].iter().map(|p| p[1]).collect();
        assert!(
            ys.iter().all(|y| (y.abs() - 2.6).abs() < 1e-6),
            "inset 0.4 from the 3 mm edge"
        );
        assert!(ys.iter().any(|y| *y > 0.0) && ys.iter().any(|y| *y < 0.0));
        assert!(
            dist(*runs[0].last().unwrap(), runs[1][0]) < 6.5,
            "chained back at the start, not 30 mm away"
        );
    }

    #[test]
    fn zigzag_and_combined_underlay_and_per_object_spacing() {
        let zig = runs_of(
            BAR,
            r#"{"type":"satin","width_mm":6,"underlay":true,"underlay_kind":"zigzag","underlay_mm":3}"#,
        );
        assert_eq!(zig.len(), 2);
        let coarse = zig[0].len();
        let fine = runs_of(BAR, r#"{"type":"satin","width_mm":6,"underlay":true,"underlay_kind":"zigzag","underlay_mm":1}"#)[0].len();
        assert!(
            fine > coarse * 2,
            "{fine} vs {coarse}: spacing is per object"
        );
        assert!(
            zig[0].iter().all(|p| p[1].abs() <= 2.6 + 1e-6),
            "stays inside the column"
        );
        let both = runs_of(
            BAR,
            r#"{"type":"satin","width_mm":6,"underlay":true,"underlay_kind":"edge_and_zigzag"}"#,
        );
        assert_eq!(both.len(), 3);
    }

    #[test]
    fn wide_satin_gets_underlay_automatically_only_when_enabled() {
        let make = |auto: f64, stitch: &str| {
            let mut p = Project::from_json(&format!(
                r##"{{"objects":[{{"geometry":{BAR},"stitch":{stitch},"color":"#000000"}}]}}"##
            ))
            .unwrap();
            p.settings.auto_underlay_mm = auto;
            plan(&p).unwrap().into_iter().flat_map(|b| b.runs).count()
        };
        assert_eq!(
            make(0.0, r#"{"type":"satin","width_mm":6}"#),
            1,
            "off by default"
        );
        assert_eq!(
            make(3.5, r#"{"type":"satin","width_mm":6}"#),
            3,
            "wide: edge runs + zig-zag"
        );
        assert_eq!(
            make(3.5, r#"{"type":"satin","width_mm":4}"#),
            2,
            "medium: center run"
        );
        assert_eq!(
            make(3.5, r#"{"type":"satin","width_mm":2.5}"#),
            1,
            "narrow: none"
        );
    }

    #[test]
    fn fill_underlay_spacing_can_be_set_per_object() {
        let n = |extra: &str| -> usize {
            runs_of(
                BOX30,
                &format!(r#"{{"type":"fill","underlay":true{extra}}}"#),
            )
            .iter()
            .map(|r| r.len())
            .sum()
        };
        assert!(n(r#","underlay_mm":1"#) > n(r#","underlay_mm":4"#) + 50);
    }

    fn plan_with(knockout: bool, stitch: &str) -> Vec<Vec<Pt>> {
        let mut p = Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{BOX30},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap();
        p.settings.knockout = knockout;
        plan(&p)
            .unwrap()
            .into_iter()
            .flat_map(|b| b.runs)
            .map(|r| r.pts)
            .collect()
    }

    #[test]
    fn fill_stops_where_its_satin_border_starts_when_knockout_is_on() {
        let stitch = r#"{"type":"fill","border_mm":4}"#;
        let min_x = |runs: &[Vec<Pt>]| runs[0].iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        assert!(
            min_x(&plan_with(false, stitch)) < 0.1,
            "without knockout the fill reaches the edge"
        );
        let cut = plan_with(true, stitch);
        // Half the border (2 mm) less the 0.3 mm overlap.
        assert!((min_x(&cut) - 1.7).abs() < 0.1, "{}", min_x(&cut));
        let top_y = runs_y_range(&cut[0]);
        assert!(top_y.0 > 1.6 && top_y.1 < 18.4, "{top_y:?}");
        // The border itself still reaches the real edge.
        let all_min = cut
            .iter()
            .flatten()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        assert!(all_min < -1.5);
        // A border wider than the shape leaves nothing to fill but still sews the border.
        let thin = plan_with(true, r#"{"type":"fill","border_mm":40}"#);
        assert!(!thin.is_empty());
    }

    fn runs_y_range(run: &[Pt]) -> (f64, f64) {
        run.iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p[1]), hi.max(p[1]))
            })
    }

    #[test]
    fn satin_border_has_its_own_density_and_optional_underlay() {
        let count = |s: &str| plan_with(false, s).iter().map(|r| r.len()).sum::<usize>();
        let base = count(r#"{"type":"fill","border_mm":3,"density_mm":0.4}"#);
        let sparse =
            count(r#"{"type":"fill","border_mm":3,"density_mm":0.4,"border_density_mm":0.8}"#);
        assert!(sparse + 200 < base, "{sparse} vs {base}");
        // The fill itself is unchanged by the border's density.
        let no_border = count(r#"{"type":"fill","density_mm":0.4}"#);
        assert!(sparse > no_border);
        let with = count(r#"{"type":"fill","border_mm":3,"border_underlay":true}"#);
        assert!(with > base);
        let runs_with = plan_with(
            false,
            r#"{"type":"fill","border_mm":8,"border_underlay":true}"#,
        );
        let runs_without = plan_with(false, r#"{"type":"fill","border_mm":8}"#);
        assert!(
            runs_with.len() >= runs_without.len() + 2,
            "wide border: edge runs and zig-zag"
        );
    }

    const U_SHAPE: &str = r#"{"type":"polyline","closed":true,"points":[[0,0],[10,0],[10,10],[20,10],[20,0],[30,0],[30,16],[0,16]]}"#;

    fn u_runs(smart: bool, stitch: &str) -> Vec<Vec<Pt>> {
        let mut p = Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{U_SHAPE},"stitch":{stitch},"color":"#000000"}}]}}"##
        ))
        .unwrap();
        p.settings.smart_travel = smart;
        plan(&p)
            .unwrap()
            .into_iter()
            .flat_map(|b| b.runs)
            .map(|r| r.pts)
            .collect()
    }

    #[test]
    fn travelling_along_the_edge_replaces_jumps_in_a_concave_fill() {
        let stitch = r#"{"type":"fill","angle_deg":0}"#;
        let plain = u_runs(false, stitch);
        let smart = u_runs(true, stitch);
        assert!(
            plain.len() >= 2,
            "the U's arms need a jump without it: {}",
            plain.len()
        );
        assert!(
            smart.len() < plain.len(),
            "{} vs {}",
            smart.len(),
            plain.len()
        );
        // The travel keeps to the shape: nothing strays into the notch between the arms.
        for p in smart.iter().flatten() {
            let in_notch = p[0] > 10.0 + 0.3 && p[0] < 20.0 - 0.3 && p[1] < 10.0 - 0.3;
            assert!(!in_notch, "{p:?} is in the notch");
        }
        // Coverage is the same: the same rows are sewn, plus a little edge travel.
        let (a, b): (usize, usize) = (
            plain.iter().map(|r| r.len()).sum(),
            smart.iter().map(|r| r.len()).sum(),
        );
        assert!(b >= a && b < a + 40, "{a} vs {b}");
    }

    #[test]
    fn the_layers_of_a_bordered_fill_sew_as_one_run_with_smart_travel() {
        let runs = |smart: bool| {
            let mut p = Project::from_json(
                r##"{"objects":[{"geometry":{"type":"ellipse","cx":0,"cy":0,"rx":25,"ry":16},
                "stitch":{"type":"fill","underlay":true,"border_mm":2.5,"border_underlay":true},
                "color":"#000000"}]}"##,
            )
            .unwrap();
            p.settings.smart_travel = smart;
            plan(&p).unwrap()[0].runs.clone()
        };
        let (plain, smart) = (runs(false), runs(true));
        assert!(
            plain.len() >= 3,
            "underlay, fill and border are apart: {}",
            plain.len()
        );
        assert_eq!(smart.len(), 1, "joined: {} runs", smart.len());
        // Nothing is lost on the way: the same stitches, plus a little travel.
        let count = |r: &[Run]| r.iter().map(|r| r.pts.len()).sum::<usize>();
        let (a, b) = (count(&plain), count(&smart));
        assert!(b >= a && b < a + 60, "{a} vs {b}");
        // The travel stays on the shape or under its border: within 1.25 mm of the outline.
        for p in &smart[0].pts {
            let r = (p[0] / 25.0).hypot(p[1] / 16.0);
            assert!(r < 1.0 + 1.5 / 16.0, "{p:?} strays outside");
        }
    }

    #[test]
    fn an_edge_run_underlay_circles_just_inside_each_outline_first() {
        // A 20 mm square with a 6 mm hole.
        let runs_with = |smart: bool, edge: bool| {
            let mut p = Project::from_json(&format!(
                r##"{{"objects":[{{"geometry":{{"type":"compound","rings":[
                    [[0,0],[20,0],[20,20],[0,20]],[[7,7],[13,7],[13,13],[7,13]]]}},
                "stitch":{{"type":"fill","underlay_edge":{edge}}},"color":"#000000"}}]}}"##
            ))
            .unwrap();
            p.settings.smart_travel = smart;
            p.settings.lock_stitches = false;
            plan(&p).unwrap()[0].runs.clone()
        };
        let runs = |smart: bool| runs_with(smart, true);
        let plain = runs(false);
        // The first two runs are the laps: every point 0.6 mm in from the outer edge or out from
        // the hole's.
        let from_edge = |p: Pt| {
            let outer = p[0].min(p[1]).min(20.0 - p[0]).min(20.0 - p[1]);
            let hole = (p[0] - 10.0).abs().max((p[1] - 10.0).abs()) - 3.0;
            (outer - EDGE_UNDERLAY_INSET_MM)
                .abs()
                .min((hole - EDGE_UNDERLAY_INSET_MM).abs())
        };
        for lap in &plain[..2] {
            assert!(lap.pts.len() > 8);
            for &p in &lap.pts {
                assert!(from_edge(p) < 0.05, "{p:?} is not on the lap");
            }
        }
        assert!(plain.len() > 2, "the fill follows");
        // With smart travel the laps join each other and the fill: they add no runs (the rows
        // beside the hole still jump, laps or not), and the travel stays inside.
        let smart = runs(true);
        assert_eq!(
            smart.len(),
            runs_with(true, false).len(),
            "{} runs",
            smart.len()
        );
        for p in &smart[0].pts {
            let in_hole = (p[0] - 10.0).abs() < 2.9 && (p[1] - 10.0).abs() < 2.9;
            assert!(!in_hole && p[0] > -0.1 && p[0] < 20.1, "{p:?}");
        }
    }

    #[test]
    fn the_edge_run_inset_is_a_setting() {
        let lap = |settings: &str| {
            let p = Project::from_json(&format!(
                r##"{{"settings":{{"smart_travel":false,"lock_stitches":false{settings}}},"objects":[{{"geometry":{{"type":"rect","x":0,"y":0,"width":20,"height":20}},
                "stitch":{{"type":"fill","underlay_edge":true}},"color":"#000000"}}]}}"##
            ))
            .unwrap();
            plan(&p).unwrap()[0].runs[0].pts.clone()
        };
        let depth = |pts: &[Pt]| {
            pts.iter()
                .map(|p| p[0].min(p[1]).min(20.0 - p[0]).min(20.0 - p[1]))
                .fold(0.0, f64::max)
        };
        assert!((depth(&lap("")) - 0.6).abs() < 0.05);
        assert!((depth(&lap(r#","edge_underlay_inset_mm":1.5"#)) - 1.5).abs() < 0.05);
        let bad = Project::from_json(r#"{"settings":{"edge_underlay_inset_mm":9},"objects":[]}"#)
            .unwrap();
        assert!(plan(&bad).is_err());
    }

    #[test]
    fn satin_underlay_and_its_column_join_with_smart_travel() {
        let runs = |smart: bool| {
            let mut p = Project::from_json(
                r##"{"objects":[{"geometry":{"type":"polyline","points":[[0,0],[30,0]]},
                "stitch":{"type":"satin","width_mm":3,"underlay":true},"color":"#000000"}]}"##,
            )
            .unwrap();
            p.settings.smart_travel = smart;
            plan(&p).unwrap()[0].runs.len()
        };
        assert!(runs(false) >= 2);
        assert_eq!(runs(true), 1);
    }

    #[test]
    fn rows_beside_a_hole_travel_across_to_it_instead_of_jumping() {
        let runs = |smart: bool| {
            let mut p = Project::from_json(
                r##"{"objects":[{"geometry":{"type":"compound","rings":[
                [[0,0],[20,0],[20,20],[0,20]],[[5,12],[15,12],[15,16],[5,16]]]},
                "stitch":{"type":"fill","angle_deg":45},"color":"#000000"}]}"##,
            )
            .unwrap();
            p.settings.smart_travel = smart;
            plan(&p).unwrap()[0].runs.clone()
        };
        let (plain, smart) = (runs(false), runs(true));
        assert!(plain.len() >= 2, "{}", plain.len());
        assert_eq!(smart.len(), 1, "{} runs", smart.len());
        for p in &smart[0].pts {
            let in_hole = p[0] > 5.2 && p[0] < 14.8 && p[1] > 12.2 && p[1] < 15.8;
            assert!(!in_hole, "{p:?} crosses the hole");
        }
    }

    #[test]
    fn edge_path_goes_the_short_way_and_respects_its_limit() {
        let ring = Ring {
            pts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            closed: true,
        };
        let rings = [ring];
        // From the middle of the top edge to the right edge's middle: via the corner (10,0).
        let p = edge_path(&rings, [5.0, 0.0], [10.0, 5.0], 20.0).unwrap();
        assert_eq!(p.first(), Some(&[5.0, 0.0]));
        assert_eq!(p.last(), Some(&[10.0, 5.0]));
        assert!(p.contains(&[10.0, 0.0]) && !p.contains(&[0.0, 10.0]));
        assert!(
            edge_path(&rings, [5.0, 0.0], [10.0, 5.0], 5.0).is_none(),
            "too long"
        );
        // A point in the middle of the square isn't on the outline.
        assert!(edge_path(&rings, [5.0, 5.0], [10.0, 5.0], 20.0).is_none());
        // Both on the same edge: straight along it.
        assert_eq!(
            edge_path(&rings, [2.0, 0.0], [8.0, 0.0], 20.0)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn rings_start_nearest_the_needle() {
        let closed = Ring {
            pts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            closed: true,
        };
        assert_eq!(orient(&closed, [11.0, 11.0]).pts[0], [10.0, 10.0]);
        assert_eq!(orient(&closed, [11.0, 11.0]).pts.len(), 4);
        let open = Ring {
            pts: vec![[0.0, 0.0], [10.0, 0.0]],
            closed: false,
        };
        assert_eq!(
            orient(&open, [12.0, 0.0]).pts,
            vec![[10.0, 0.0], [0.0, 0.0]]
        );
        assert_eq!(orient(&open, [-1.0, 0.0]).pts, open.pts);
    }

    #[test]
    fn smart_start_picks_the_nearer_side_for_the_next_fill() {
        // Two stacked rects of one color: the second starts near where the first ended.
        let mk = |smart: bool| {
            let mut p = Project::from_json(
                r##"{"objects":[
                {"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":10},"stitch":{"type":"fill"},"color":"#000000"},
                {"geometry":{"type":"rect","x":0,"y":12,"width":20,"height":10},"stitch":{"type":"fill"},"color":"#000000"}]}"##,
            )
            .unwrap();
            p.settings.smart_travel = smart;
            let runs: Vec<Run> = plan(&p).unwrap().into_iter().flat_map(|b| b.runs).collect();
            // Distance from the end of the first object to the start of the second.
            let first_end = runs[0].pts.last().copied().unwrap();
            let second_start = runs
                .iter()
                .skip(1)
                .find(|r| r.pts[0][1] > 11.0)
                .unwrap()
                .pts[0];
            dist(first_end, second_start)
        };
        assert!(mk(true) < mk(false), "{} vs {}", mk(true), mk(false));
    }

    #[test]
    fn cross_stitch_sews_x_shapes_on_a_grid_inside_the_shape() {
        let runs = runs_of(BOX30, r#"{"type":"cross","size_mm":2}"#);
        // 15 x 10 cells: one point per cell edge each way, so two rows of 16 per row of cells.
        let points: usize = runs.iter().map(|r| r.len()).sum();
        assert_eq!(points, 10 * 2 * 16);
        for p in runs.iter().flatten() {
            assert!(p[0] > -0.01 && p[0] < 30.01 && p[1] > -0.01 && p[1] < 20.01);
        }
        // Every cell has both diagonals: look for a stitch of the right slope and length.
        let diagonals = runs
            .iter()
            .flat_map(|r| r.windows(2))
            .filter(|w| {
                ((w[1][0] - w[0][0]).abs() - 2.0).abs() < 1e-6
                    && ((w[1][1] - w[0][1]).abs() - 2.0).abs() < 1e-6
            })
            .count();
        assert_eq!(diagonals, 15 * 10 * 2);
        // Holes stay empty: the donut's middle has no crosses.
        let donut = runs_of(RING30, r#"{"type":"cross","size_mm":2}"#);
        assert!(
            donut
                .iter()
                .flatten()
                .all(|p| !(p[0] > 10.5 && p[0] < 19.5 && p[1] > 10.5 && p[1] < 19.5))
        );
    }

    #[test]
    fn sequins_land_on_a_staggered_grid_inside_the_shape() {
        let runs = runs_of(BOX30, r#"{"type":"sequins","diameter_mm":4}"#);
        let pts: Vec<Pt> = runs.iter().flatten().copied().collect();
        assert!(pts.len() > 30, "{}", pts.len());
        assert!(
            pts.iter()
                .all(|p| p[0] > 0.0 && p[0] < 30.0 && p[1] > 0.0 && p[1] < 20.0)
        );
        // No two placements are closer than a sequin is wide.
        for (i, a) in pts.iter().enumerate() {
            for b in &pts[i + 1..] {
                assert!(dist(*a, *b) >= 4.0 - 1e-9, "{a:?} {b:?}");
            }
        }
        let tiny = Project::from_json(&format!(
            r##"{{"objects":[{{"geometry":{BOX30},"stitch":{{"type":"sequins","diameter_mm":0.2}},"color":"#000000"}}]}}"##
        ))
        .unwrap();
        assert!(plan(&tiny).is_err(), "sequins under 1 mm are refused");
    }

    #[test]
    fn applique_sews_placement_tack_down_and_cover_as_separate_blocks() {
        let p = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":12},
                "stitch":{"type":"applique","width_mm":2.5},"color":{"jef":10}}]}"##,
        )
        .unwrap();
        let blocks = plan(&p).unwrap();
        assert_eq!(blocks.len(), 3, "each step is a stop");
        assert!(
            blocks.iter().all(|b| b.color == 10),
            "same thread unless guide_color is set"
        );
        // The cover is the dense satin; the first two are sparse single lines.
        let n = |b: &Block| b.runs.iter().map(|r| r.pts.len()).sum::<usize>();
        assert!(n(&blocks[2]) > n(&blocks[0]) * 5 && n(&blocks[1]) > n(&blocks[0]));
        // Placement and tack-down trace the outline.
        for b in &blocks[..2] {
            assert!(b.runs.iter().flat_map(|r| &r.pts).all(|p| {
                let on_x = p[0].abs() < 1e-6 || (p[0] - 20.0).abs() < 1e-6;
                let on_y = p[1].abs() < 1e-6 || (p[1] - 12.0).abs() < 1e-6;
                on_x || on_y
            }));
        }
        // The cover reaches half its width beyond the edge.
        let min_x = blocks[2]
            .runs
            .iter()
            .flat_map(|r| &r.pts)
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        assert!((min_x + 1.25).abs() < 0.05, "{min_x}");
        // A different guide thread colors the first two blocks only.
        let p2 = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":12},
                "stitch":{"type":"applique","guide_color":{"jef":3}},"color":{"jef":10}}]}"##,
        )
        .unwrap();
        let colors: Vec<u8> = plan(&p2).unwrap().iter().map(|b| b.color).collect();
        assert_eq!(colors, vec![3, 3, 10]);
    }

    #[test]
    fn single_line_text_sews_one_line_down_each_stroke() {
        let text = r#"{"type":"text","text":"HI","x":0,"y":0,"height_mm":12,"font":"sans"}"#;
        let outline = runs_of(text, r#"{"type":"running"}"#);
        let centers = runs_of(text, r#"{"type":"running","centerline":true}"#);
        let n = |r: &[Vec<Pt>]| r.iter().map(|x| x.len()).sum::<usize>();
        assert!(
            !centers.is_empty() && n(&centers) < n(&outline),
            "{} vs {}",
            n(&centers),
            n(&outline)
        );
        // Halfway up its lower half, the H's left stem (1.6 to 3.2 mm) has a line down its middle.
        let near = centers
            .iter()
            .flat_map(|r| r.windows(2))
            .filter(|w| (w[0][1] + 3.0) * (w[1][1] + 3.0) <= 0.0 && w[0][0] < 4.0)
            .map(|w| (w[0][0] + w[1][0]) / 2.0)
            .collect::<Vec<_>>();
        assert!(near.iter().any(|x| (x - 2.4).abs() < 0.4), "{near:?}");
    }

    fn project(objects: &str, settings: &str) -> Project {
        Project::from_json(&format!(
            r#"{{"settings":{{{settings}}},"objects":[{objects}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn partial_cross_stitches_fill_in_the_edges() {
        let circle = r#"{"type":"ellipse","cx":0,"cy":0,"rx":10,"ry":10}"#;
        let count = |s: &str| runs_of(circle, s).iter().map(|r| r.len()).sum::<usize>();
        assert!(
            count(r#"{"type":"cross","size_mm":2,"partial":true}"#)
                > count(r#"{"type":"cross","size_mm":2}"#)
        );
        // A turned grid still covers the shape and stays near it.
        let turned = runs_of(circle, r#"{"type":"cross","size_mm":2,"angle_deg":45}"#);
        assert!(turned.iter().flatten().all(|p| p[0].hypot(p[1]) < 12.0));
    }

    #[test]
    fn every_fill_style_stays_inside_and_out_of_holes() {
        for style in ["spiral", "motif", "contour", "tatami"] {
            let runs = runs_of(RING30, &format!(r#"{{"type":"fill","style":"{style}"}}"#));
            assert!(runs.iter().map(|r| r.len()).sum::<usize>() > 40, "{style}");
            for p in runs.iter().flatten() {
                assert!(
                    (-0.1..=30.1).contains(&p[0]) && (-0.1..=30.1).contains(&p[1]),
                    "{style} {p:?}"
                );
                assert!(
                    !(p[0] > 10.5 && p[0] < 19.5 && p[1] > 10.5 && p[1] < 19.5),
                    "{style} {p:?}"
                );
            }
        }
    }

    #[test]
    fn inset_and_density_gradient_shape_a_fill() {
        let xs = |s: &str| {
            let runs = runs_of(BOX30, s);
            runs.iter()
                .flatten()
                .map(|p| p[0])
                .fold(f64::INFINITY, f64::min)
        };
        assert!((xs(r#"{"type":"fill","inset_mm":1}"#) - 1.0).abs() < 0.05);
        assert!((xs(r#"{"type":"fill","inset_mm":-0.5}"#) + 0.5).abs() < 0.05);
        let runs = runs_of(
            BOX30,
            r#"{"type":"fill","density_mm":0.4,"density_end_mm":1.6}"#,
        );
        let mut ys: Vec<f64> = runs.iter().flatten().map(|p| p[1]).collect();
        ys.sort_by(f64::total_cmp);
        ys.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let (first, last) = (ys[1] - ys[0], ys[ys.len() - 1] - ys[ys.len() - 2]);
        assert!(first < 0.45 && last > 1.4, "{first} {last}");
    }

    #[test]
    fn an_object_can_override_pull_compensation() {
        let obj = |pull: &str| {
            format!(
                r##"{{{pull}"geometry":{BOX30},"stitch":{{"type":"fill"}},"color":"#000000"}}"##
            )
        };
        let left = |o: String| {
            plan(&project(&o, r#""pull_compensation_mm":0.2"#))
                .unwrap()
                .iter()
                .flat_map(|b| &b.runs)
                .flat_map(|r| &r.pts)
                .map(|p| p[0])
                .fold(f64::INFINITY, f64::min)
        };
        assert!((left(obj("")) + 0.2).abs() < 1e-6);
        assert!((left(obj(r#""pull_mm":0.6,"#)) + 0.6).abs() < 1e-6);
    }

    #[test]
    fn ordering_by_travel_shortens_the_way_and_keeps_overlaps() {
        let rect = |x: f64| {
            format!(
                r##"{{"geometry":{{"type":"rect","x":{x},"y":0,"width":5,"height":5}},"stitch":{{"type":"running"}},"color":"#000000"}}"##
            )
        };
        let objects = [rect(0.0), rect(40.0), rect(10.0), rect(30.0), rect(20.0)].join(",");
        let travel = |on: bool| {
            let p = project(&objects, &format!(r#""optimize_order":{on}"#));
            let runs: Vec<Run> = plan(&p).unwrap().into_iter().flat_map(|b| b.runs).collect();
            runs.windows(2)
                .map(|w| dist(*w[0].pts.last().unwrap(), w[1].pts[0]))
                .sum::<f64>()
        };
        assert!(travel(true) < travel(false) / 2.0);
        // Overlapping objects stay in order even when the second is nearer the needle.
        let p = project(
            &[rect(20.0), rect(17.0)].join(","),
            r#""optimize_order":true"#,
        );
        assert_eq!(plan(&p).unwrap()[0].runs[0].pts[0][0], 20.0);
    }

    #[test]
    fn satin_letters_link_their_strokes() {
        let text = r##"{"geometry":{"type":"text","text":"HEAR","x":-30,"y":0,"height_mm":14},"stitch":{"type":"satin"},"color":"#000000"}"##;
        let runs = |on: bool| {
            let p = project(text, &format!(r#""optimize_order":{on}"#));
            plan(&p)
                .unwrap()
                .iter()
                .map(|b| b.runs.len())
                .sum::<usize>()
        };
        let (on, off) = (runs(true), runs(false));
        assert!(on <= 6 && on < off, "{on} vs {off}");
    }

    #[test]
    fn applique_cover_can_be_offset_and_tacked_with_a_zigzag() {
        let p = project(
            r##"{"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":12},
                "stitch":{"type":"applique","width_mm":2,"offset_mm":1,"tack":"zigzag"},"color":{"jef":10}}"##,
            "",
        );
        let blocks = plan(&p).unwrap();
        let min = |b: &Block| {
            b.runs
                .iter()
                .flat_map(|r| &r.pts)
                .map(|p| p[0])
                .fold(f64::INFINITY, f64::min)
        };
        assert!((min(&blocks[1]) + 1.0).abs() < 0.05);
        assert!((min(&blocks[2]) + 2.0).abs() < 0.05, "{}", min(&blocks[2]));
    }

    #[test]
    fn a_bad_font_file_or_path_is_an_error() {
        let bad = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"text","text":"A","x":0,"y":0,"height_mm":10,"font_file":"/no/such/font.ttf"},"stitch":{"type":"fill"},"color":"#000000"}]}"##,
        )
        .unwrap();
        let err = plan(&bad).unwrap_err().to_string();
        assert!(err.contains("font"), "{err}");
        let short = Project::from_json(
            r##"{"objects":[{"geometry":{"type":"text","text":"A","x":0,"y":0,"height_mm":10,"path":[[0,0]]},"stitch":{"type":"fill"},"color":"#000000"}]}"##,
        )
        .unwrap();
        assert!(plan(&short).is_err());
    }
}
