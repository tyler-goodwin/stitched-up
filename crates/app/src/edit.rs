//! Editing helpers that don't depend on the UI: hit testing and object creation.

use stitched_up_core::model::{
    ColorSpec, CurvePath, Geometry, Guide, GuideAxis, Node, Object, Project, StitchSpec,
};
use stitched_up_core::{Combine, combine_areas};

/// Even-odd point-in-polygon test.
pub fn point_in_polygon(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        {
            inside = !inside;
        }
    }
    inside
}

fn dist_to_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
    };
    (p[0] - (a[0] + t * dx)).hypot(p[1] - (a[1] + t * dy))
}

/// Distance from `p` to a polyline, optionally closed.
pub fn dist_to_polyline(p: [f64; 2], pts: &[[f64; 2]], closed: bool) -> f64 {
    let n = pts.len();
    match n {
        0 => f64::INFINITY,
        1 => (p[0] - pts[0][0]).hypot(p[1] - pts[0][1]),
        _ => {
            let segs = if closed { n } else { n - 1 };
            (0..segs)
                .map(|i| dist_to_segment(p, pts[i], pts[(i + 1) % n]))
                .fold(f64::INFINITY, f64::min)
        }
    }
}

/// Even-odd point-in-shape test over several closed outlines (inner outlines are holes).
pub fn point_in_rings(p: [f64; 2], rings: &[Vec<[f64; 2]>]) -> bool {
    rings.iter().filter(|r| point_in_polygon(p, r)).count() % 2 == 1
}

/// The groups object `i` is in, innermost first.
pub fn group_chain(project: &Project, i: usize) -> Vec<u32> {
    let mut out = Vec::new();
    let mut next = project.objects.get(i).and_then(|o| o.group);
    while let Some(g) = next {
        // A hand-edited file could contain a loop.
        if out.contains(&g) {
            break;
        }
        out.push(g);
        next = project.group_parents.get(&g).copied();
    }
    out
}

/// The group that a click on object `i` selects: the outermost one, or, while working inside
/// group `entered`, the outermost one within it. `None` means just the object.
pub fn group_unit(project: &Project, i: usize, entered: Option<u32>) -> Option<u32> {
    let chain = group_chain(project, i);
    match entered.and_then(|e| chain.iter().position(|&g| g == e)) {
        Some(at) => at.checked_sub(1).map(|k| chain[k]),
        None => chain.last().copied(),
    }
}

/// `indices` plus every object that belongs to the same group as one of them (sorted, no
/// duplicates); see [`group_unit`].
pub fn expand_groups(project: &Project, indices: &[usize], entered: Option<u32>) -> Vec<usize> {
    let units: Vec<u32> = indices
        .iter()
        .filter_map(|&i| group_unit(project, i, entered))
        .collect();
    (0..project.objects.len())
        .filter(|i| {
            indices.contains(i) || group_chain(project, *i).iter().any(|g| units.contains(g))
        })
        .collect()
}

/// Put the selected units (objects, and whole groups) into one new group.
pub fn group(project: &mut Project, indices: &[usize], entered: Option<u32>) {
    let id = fresh_group(project);
    for &i in indices {
        match group_unit(project, i, entered) {
            Some(g) if g != id => {
                project.group_parents.insert(g, id);
            }
            Some(_) => {}
            None => project.objects[i].group = Some(id),
        }
    }
    if let Some(e) = entered {
        project.group_parents.insert(id, e);
    }
}

/// Dissolve the outermost group of each selected unit; groups inside it stay.
pub fn ungroup(project: &mut Project, indices: &[usize], entered: Option<u32>) {
    let units: std::collections::BTreeSet<u32> = indices
        .iter()
        .filter_map(|&i| group_unit(project, i, entered))
        .collect();
    for g in units {
        let outer = project.group_parents.remove(&g);
        for o in project.objects.iter_mut().filter(|o| o.group == Some(g)) {
            o.group = outer;
        }
        project
            .group_parents
            .retain(|_, p| *p != g || outer.is_some());
        if let Some(outer) = outer {
            for p in project.group_parents.values_mut().filter(|p| **p == g) {
                *p = outer;
            }
        }
    }
}

/// The smallest group number not used by any object.
pub fn fresh_group(project: &Project) -> u32 {
    project
        .objects
        .iter()
        .filter_map(|o| o.group)
        .chain(project.group_parents.iter().flat_map(|(a, b)| [*a, *b]))
        .max()
        .map_or(1, |m| m + 1)
}

/// Everything a drag can snap to besides the grid: the project's guides, plus the left, center and
/// right (and top, middle, bottom) lines of every object not in `exclude`.
pub fn snap_targets(project: &Project, exclude: &[usize]) -> Vec<Guide> {
    let mut out = project.guides.clone();
    for (i, obj) in project.objects.iter().enumerate() {
        if obj.hidden || exclude.contains(&i) {
            continue;
        }
        let Some((lo, hi)) = obj.geometry.bounds() else {
            continue;
        };
        for x in [lo[0], (lo[0] + hi[0]) / 2.0, hi[0]] {
            out.push(Guide {
                axis: GuideAxis::Vertical,
                mm: x,
            });
        }
        for y in [lo[1], (lo[1] + hi[1]) / 2.0, hi[1]] {
            out.push(Guide {
                axis: GuideAxis::Horizontal,
                mm: y,
            });
        }
    }
    out
}

/// Snap a box being moved by `d` (it sits at `lo..hi` before the move). On each axis, if one of
/// the box's edges or its middle comes within `tol` of a target line, that line wins; otherwise
/// the box's top-left corner goes to the grid (if any). Returns the adjusted move and the target
/// lines that were hit (for drawing).
pub fn snap_move(
    lo: [f64; 2],
    hi: [f64; 2],
    d: [f64; 2],
    targets: &[Guide],
    others: &[Bounds],
    grid: Option<f64>,
    tol: f64,
) -> ([f64; 2], Vec<Guide>) {
    let mut out = d;
    let mut hits = Vec::new();
    for (axis_i, axis) in [GuideAxis::Vertical, GuideAxis::Horizontal]
        .into_iter()
        .enumerate()
    {
        let edges = [
            lo[axis_i] + d[axis_i],
            (lo[axis_i] + hi[axis_i]) / 2.0 + d[axis_i],
            hi[axis_i] + d[axis_i],
        ];
        let best = targets
            .iter()
            .filter(|t| t.axis == axis)
            .flat_map(|t| edges.iter().map(move |e| (t.mm, t.mm - e)))
            .filter(|(_, off)| off.abs() <= tol)
            .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()));
        let spaced = if best.is_none() {
            spacing_offset(lo, hi, d, axis_i, others, tol)
        } else {
            None
        };
        match (best, spaced, grid) {
            (Some((line, off)), _, _) => {
                out[axis_i] += off;
                hits.push(Guide { axis, mm: line });
            }
            (None, Some(off), _) => {
                out[axis_i] += off;
                // Show the box's new edges so the equal gaps are visible.
                for edge in [lo[axis_i] + out[axis_i], hi[axis_i] + out[axis_i]] {
                    hits.push(Guide { axis, mm: edge });
                }
            }
            (None, None, Some(step)) => {
                let corner = lo[axis_i] + d[axis_i];
                out[axis_i] = (corner / step).round() * step - lo[axis_i];
            }
            (None, None, None) => {}
        }
    }
    (out, hits)
}

/// A bounding box as `(min, max)`.
pub type Bounds = ([f64; 2], [f64; 2]);

/// The boxes of every object not in `exclude`, for equal-spacing snapping.
pub fn snap_boxes(project: &Project, exclude: &[usize]) -> Vec<Bounds> {
    project
        .objects
        .iter()
        .enumerate()
        .filter(|(i, o)| !o.hidden && !exclude.contains(i))
        .filter_map(|(_, o)| o.geometry.bounds())
        .collect()
}

/// Equal-spacing snap along `axis` (0 = x, 1 = y) for a box at `lo..hi` being moved by `d`.
/// Looks at the gaps already between `others` that overlap each other across the other axis, and
/// returns the extra shift (within `tol`) that would make the moving box's gap to a neighbor
/// match one of them, or that would center it between two neighbors.
fn spacing_offset(
    lo: [f64; 2],
    hi: [f64; 2],
    d: [f64; 2],
    axis: usize,
    others: &[Bounds],
    tol: f64,
) -> Option<f64> {
    let cross = 1 - axis;
    let overlaps = |a: &Bounds, l: f64, h: f64| a.0[cross] < h && a.1[cross] > l;
    let (mlo, mhi) = (lo[axis] + d[axis], hi[axis] + d[axis]);
    let (clo, chi) = (lo[cross] + d[cross], hi[cross] + d[cross]);
    // Only neighbors in the moving box's row (or column) take part.
    let mut row: Vec<&Bounds> = others.iter().filter(|b| overlaps(b, clo, chi)).collect();
    row.sort_by(|a, b| a.0[axis].total_cmp(&b.0[axis]));
    let width = mhi - mlo;
    let mut best: Option<f64> = None;
    let mut consider = |off: f64| {
        if off.abs() <= tol && best.is_none_or(|b| off.abs() < b.abs()) {
            best = Some(off);
        }
    };
    // Gaps that already exist between objects of the whole design that line up with each other.
    let mut gaps = Vec::new();
    for (i, a) in others.iter().enumerate() {
        for b in &others[i + 1..] {
            let (first, second) = if a.0[axis] <= b.0[axis] {
                (a, b)
            } else {
                (b, a)
            };
            let gap = second.0[axis] - first.1[axis];
            if gap > 0.1 && first.0[cross] < second.1[cross] && first.1[cross] > second.0[cross] {
                gaps.push(gap);
            }
        }
    }
    for n in &row {
        for &g in &gaps {
            consider(n.1[axis] + g - mlo); // to the right of / below the neighbor
            consider(n.0[axis] - g - mhi); // to the left of / above it
        }
    }
    // Centered between two neighbors (equal gaps on both sides).
    for pair in row.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.0[axis] - a.1[axis] > width {
            consider((a.1[axis] + b.0[axis] - width) / 2.0 - mlo);
        }
    }
    best
}

/// Bounding box of several geometries.
pub fn group_box(geoms: &[&Geometry]) -> Option<([f64; 2], [f64; 2])> {
    union_box(&geoms.iter().filter_map(|g| g.bounds()).collect::<Vec<_>>())
}

/// A rectangle standing in for a group's bounding box, so the group can use rect handles.
pub fn box_geometry(lo: [f64; 2], hi: [f64; 2]) -> Geometry {
    Geometry::Rect {
        x: lo[0],
        y: lo[1],
        width: hi[0] - lo[0],
        height: hi[1] - lo[1],
    }
}

/// Stretch `g` so that the box `lo..hi` becomes `nlo..nhi`. Text scales uniformly (by the mean of
/// the two factors) and keeps its angle; everything else stretches freely.
pub fn remap(g: &Geometry, lo: [f64; 2], hi: [f64; 2], nlo: [f64; 2], nhi: [f64; 2]) -> Geometry {
    let factor = |a: f64, b: f64, na: f64, nb: f64| {
        if b - a < 1e-6 {
            1.0
        } else {
            (nb - na) / (b - a)
        }
    };
    let (sx, sy) = (
        factor(lo[0], hi[0], nlo[0], nhi[0]),
        factor(lo[1], hi[1], nlo[1], nhi[1]),
    );
    let map = |p: [f64; 2]| [nlo[0] + (p[0] - lo[0]) * sx, nlo[1] + (p[1] - lo[1]) * sy];
    match g {
        Geometry::Polyline { points, closed } => Geometry::Polyline {
            points: points.iter().map(|&p| map(p)).collect(),
            closed: *closed,
        },
        Geometry::Curve { .. } => {
            let mut g = g.clone();
            g.map_curve_points(map);
            g
        }
        Geometry::Compound { rings } => Geometry::Compound {
            rings: rings
                .iter()
                .map(|r| r.iter().map(|&p| map(p)).collect())
                .collect(),
        },
        Geometry::Rails { left, right } => Geometry::Rails {
            left: left.iter().map(|&p| map(p)).collect(),
            right: right.iter().map(|&p| map(p)).collect(),
        },
        &Geometry::Rect {
            x,
            y,
            width,
            height,
        } => {
            let (a, b) = (map([x, y]), map([x + width, y + height]));
            Geometry::Rect {
                x: a[0].min(b[0]),
                y: a[1].min(b[1]),
                width: (b[0] - a[0]).abs(),
                height: (b[1] - a[1]).abs(),
            }
        }
        &Geometry::Ellipse { cx, cy, rx, ry } => {
            let c = map([cx, cy]);
            Geometry::Ellipse {
                cx: c[0],
                cy: c[1],
                rx: rx * sx.abs(),
                ry: ry * sy.abs(),
            }
        }
        Geometry::Text { .. } => {
            let mut t = g.clone();
            if let Geometry::Text {
                x,
                y,
                height_mm,
                letter_spacing_mm,
                path,
                ..
            } = &mut t
            {
                let s = ((sx + sy) / 2.0).abs();
                [*x, *y] = map([*x, *y]);
                path.iter_mut().for_each(|p| *p = map(*p));
                *height_mm *= s;
                *letter_spacing_mm *= s;
            }
            t
        }
    }
}

/// Resize a group by dragging a handle of its bounding box to `to`: every original geometry is
/// remapped from the old box to the new one. Returns the new geometry for each index.
pub fn resize_group(
    originals: &[(usize, Geometry)],
    handle: Handle,
    to: [f64; 2],
) -> Vec<(usize, Geometry)> {
    let geoms: Vec<&Geometry> = originals.iter().map(|(_, g)| g).collect();
    let Some((lo, hi)) = group_box(&geoms) else {
        return Vec::new();
    };
    let moved = apply_handle(&box_geometry(lo, hi), handle, to);
    let Some((nlo, nhi)) = moved.bounds() else {
        return Vec::new();
    };
    originals
        .iter()
        .map(|(i, g)| (*i, remap(g, lo, hi, nlo, nhi)))
        .collect()
}

/// Clockwise angle in degrees (+y down) that turns the direction `pivot -> from` into
/// `pivot -> to`, rounded to multiples of `step` when given.
pub fn rotation_angle(pivot: [f64; 2], from: [f64; 2], to: [f64; 2], step: Option<f64>) -> f64 {
    let a0 = (from[1] - pivot[1]).atan2(from[0] - pivot[0]);
    let a1 = (to[1] - pivot[1]).atan2(to[0] - pivot[0]);
    let mut deg = (a1 - a0).to_degrees();
    deg = (deg + 180.0).rem_euclid(360.0) - 180.0;
    match step {
        Some(s) if s > 0.0 => (deg / s).round() * s,
        _ => deg,
    }
}

/// Every original rotated by `deg` about `pivot`. A shape that can't be rotated stays as it was.
pub fn rotate_group(
    originals: &[(usize, Geometry)],
    deg: f64,
    pivot: [f64; 2],
) -> Vec<(usize, Geometry)> {
    originals
        .iter()
        .map(|(i, g)| (*i, g.rotated(deg, pivot).unwrap_or_else(|| g.clone())))
        .collect()
}

/// The points of a single open curve.
fn open_curve(g: &Geometry) -> Option<Vec<[f64; 2]>> {
    match g {
        Geometry::Curve { paths } if paths.len() == 1 && !paths[0].closed => {
            Some(paths[0].flatten())
        }
        _ => None,
    }
}

/// A two-rail shape from two open polylines. The second rail is reversed if that makes its
/// start the nearer one to the first rail's start, so the stitches don't cross.
pub fn two_rail_from(project: &Project, a: usize, b: usize) -> Option<Geometry> {
    let open = |i: usize| match &project.objects.get(i)?.geometry {
        Geometry::Polyline {
            points,
            closed: false,
        } if points.len() >= 2 => Some(points.clone()),
        g @ Geometry::Curve { .. } => open_curve(g),
        _ => None,
    };
    let (left, mut right) = (open(a)?, open(b)?);
    let d = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
    let straight = d(left[0], right[0]) + d(left[left.len() - 1], right[right.len() - 1]);
    let crossed = d(left[0], right[right.len() - 1]) + d(left[left.len() - 1], right[0]);
    if crossed < straight {
        right.reverse();
    }
    Some(Geometry::Rails { left, right })
}

/// Lay the text object `text` along the open polyline object `line`: the text object with its
/// path set, if the two are a text and an open polyline.
pub fn text_on_line(project: &Project, text: usize, line: usize) -> Option<Geometry> {
    let points = match &project.objects.get(line)?.geometry {
        Geometry::Polyline {
            points,
            closed: false,
        } => points.clone(),
        g => open_curve(g)?,
    };
    if points.len() < 2 {
        return None;
    }
    let mut g = project.objects.get(text)?.geometry.clone();
    let Geometry::Text { path, .. } = &mut g else {
        return None;
    };
    *path = points;
    Some(g)
}

/// How to line up a group of objects with each other.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arrange {
    AlignLeft,
    AlignCenter,
    AlignRight,
    AlignTop,
    AlignMiddle,
    AlignBottom,
    /// Equal gaps between objects, left to right.
    DistributeH,
    /// Equal gaps between objects, top to bottom.
    DistributeV,
}

fn union_box(boxes: &[([f64; 2], [f64; 2])]) -> Option<([f64; 2], [f64; 2])> {
    boxes.iter().copied().reduce(|(lo, hi), (l, h)| {
        (
            [lo[0].min(l[0]), lo[1].min(l[1])],
            [hi[0].max(h[0]), hi[1].max(h[1])],
        )
    })
}

/// Line up the objects at `indices` with each other (aligning to the group's overall box) or
/// space them evenly (the two outermost stay where they are). Needs two objects to align and
/// three to distribute; otherwise does nothing.
pub fn arrange(project: &mut Project, indices: &[usize], how: Arrange) {
    let mut items: Vec<(usize, [f64; 2], [f64; 2])> = indices
        .iter()
        .filter_map(|&i| {
            let (lo, hi) = project.objects.get(i)?.geometry.bounds()?;
            Some((i, lo, hi))
        })
        .collect();
    items.dedup_by_key(|t| t.0);
    let needed = if matches!(how, Arrange::DistributeH | Arrange::DistributeV) {
        3
    } else {
        2
    };
    if items.len() < needed {
        return;
    }
    let boxes: Vec<_> = items.iter().map(|&(_, lo, hi)| (lo, hi)).collect();
    let (glo, ghi) = union_box(&boxes).unwrap();
    let mut shifts: Vec<(usize, [f64; 2])> = Vec::new();
    match how {
        Arrange::DistributeH | Arrange::DistributeV => {
            let axis = usize::from(how == Arrange::DistributeV);
            items.sort_by(|a, b| a.1[axis].total_cmp(&b.1[axis]));
            let sizes: f64 = items.iter().map(|(_, lo, hi)| hi[axis] - lo[axis]).sum();
            let gap = ((ghi[axis] - glo[axis]) - sizes) / (items.len() - 1) as f64;
            let mut at = glo[axis];
            for (i, lo, hi) in &items {
                let mut d = [0.0, 0.0];
                d[axis] = at - lo[axis];
                shifts.push((*i, d));
                at += (hi[axis] - lo[axis]) + gap;
            }
        }
        _ => {
            for (i, lo, hi) in &items {
                let d = match how {
                    Arrange::AlignLeft => [glo[0] - lo[0], 0.0],
                    Arrange::AlignRight => [ghi[0] - hi[0], 0.0],
                    Arrange::AlignCenter => [(glo[0] + ghi[0]) / 2.0 - (lo[0] + hi[0]) / 2.0, 0.0],
                    Arrange::AlignTop => [0.0, glo[1] - lo[1]],
                    Arrange::AlignBottom => [0.0, ghi[1] - hi[1]],
                    _ => [0.0, (glo[1] + ghi[1]) / 2.0 - (lo[1] + hi[1]) / 2.0],
                };
                shifts.push((*i, d));
            }
        }
    }
    for (i, d) in shifts {
        project.objects[i].geometry.translate(d[0], d[1]);
    }
}

/// Move the objects at `indices`, as one unit, so their combined box lines up with the edge or
/// center of `area` (the hoop). One object is enough. Only the six align kinds apply.
pub fn align_to_area(
    project: &mut Project,
    indices: &[usize],
    how: Arrange,
    area: ([f64; 2], [f64; 2]),
) {
    let boxes: Vec<_> = indices
        .iter()
        .filter_map(|&i| project.objects.get(i)?.geometry.bounds())
        .collect();
    let Some((lo, hi)) = union_box(&boxes) else {
        return;
    };
    let (alo, ahi) = area;
    let d = match how {
        Arrange::AlignLeft => [alo[0] - lo[0], 0.0],
        Arrange::AlignRight => [ahi[0] - hi[0], 0.0],
        Arrange::AlignCenter => [(alo[0] + ahi[0]) / 2.0 - (lo[0] + hi[0]) / 2.0, 0.0],
        Arrange::AlignTop => [0.0, alo[1] - lo[1]],
        Arrange::AlignBottom => [0.0, ahi[1] - hi[1]],
        Arrange::AlignMiddle => [0.0, (alo[1] + ahi[1]) / 2.0 - (lo[1] + hi[1]) / 2.0],
        _ => return,
    };
    let mut seen = std::collections::HashSet::new();
    for &i in indices {
        if i < project.objects.len() && seen.insert(i) {
            project.objects[i].geometry.translate(d[0], d[1]);
        }
    }
}

/// `v` snapped to the nearest of `guides` within `tol`, else to the multiple of `grid` (if any).
fn snap_axis(v: f64, grid: Option<f64>, guides: impl Iterator<Item = f64>, tol: f64) -> f64 {
    let near = guides
        .filter(|g| (g - v).abs() <= tol)
        .min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()));
    match (near, grid) {
        (Some(g), _) => g,
        (None, Some(step)) => (v / step).round() * step,
        (None, None) => v,
    }
}

/// Snap a world point: a guide within `tol` mm wins on each axis, otherwise the grid `step`.
pub fn snap_point(p: [f64; 2], grid: Option<f64>, guides: &[Guide], tol: f64) -> [f64; 2] {
    let along = |axis| guides.iter().filter(move |g| g.axis == axis).map(|g| g.mm);
    [
        snap_axis(p[0], grid, along(GuideAxis::Vertical), tol),
        snap_axis(p[1], grid, along(GuideAxis::Horizontal), tol),
    ]
}

/// The guide within `tol` mm of `p`, preferring the closer one.
pub fn guide_near(guides: &[Guide], p: [f64; 2], tol: f64) -> Option<usize> {
    guides
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let d = match g.axis {
                GuideAxis::Vertical => (p[0] - g.mm).abs(),
                GuideAxis::Horizontal => (p[1] - g.mm).abs(),
            };
            (i, d)
        })
        .filter(|&(_, d)| d <= tol)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Move the objects at `moving` (indices, any order) so they sit together, in their current
/// relative order, at insertion `slot`: the gap before the object that is at index `slot` now
/// (`slot == len` means the end). Returns their new indices, which is also where the selection
/// should go. Does nothing (and returns the same indices) if they would not move.
pub fn move_objects(project: &mut Project, moving: &[usize], slot: usize) -> Vec<usize> {
    let n = project.objects.len();
    let mut moving: Vec<usize> = moving.iter().copied().filter(|&i| i < n).collect();
    moving.sort_unstable();
    moving.dedup();
    if moving.is_empty() {
        return moving;
    }
    let slot = slot.min(n);
    // Where the gap lands once the moving objects are taken out.
    let at = slot - moving.iter().filter(|&&i| i < slot).count();
    let mut taken = Vec::with_capacity(moving.len());
    let mut rest = Vec::with_capacity(n - moving.len());
    for (i, obj) in std::mem::take(&mut project.objects).into_iter().enumerate() {
        if moving.binary_search(&i).is_ok() {
            taken.push(obj);
        } else {
            rest.push(obj);
        }
    }
    let new: Vec<usize> = (at..at + taken.len()).collect();
    rest.splice(at..at, taken);
    project.objects = rest;
    new
}

/// Ready-made shapes that are drawn by dragging out their box.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShapeKind {
    Circle,
    RoundedRect,
    Heart,
    Star,
    Diamond,
    Arch,
}

impl ShapeKind {
    pub const ALL: [(ShapeKind, &'static str); 6] = [
        (ShapeKind::Circle, "Circle"),
        (ShapeKind::RoundedRect, "Rounded rectangle"),
        (ShapeKind::Heart, "Heart"),
        (ShapeKind::Star, "Star"),
        (ShapeKind::Diamond, "Diamond"),
        (ShapeKind::Arch, "Arch"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|s| s.0 == self).map_or("", |s| s.1)
    }
}

/// Handle length that makes a curve segment a quarter of an ellipse, per unit of radius.
const QUARTER: f64 = 0.552_284_749_8;

/// The shape `kind` filling the box `lo..hi` (a circle takes the largest that fits, centered).
pub fn shape(kind: ShapeKind, lo: [f64; 2], hi: [f64; 2]) -> Geometry {
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let node = |at: [f64; 2], a: Option<[f64; 2]>, b: Option<[f64; 2]>| Node {
        at,
        handle_in: a,
        handle_out: b,
    };
    let curve = |nodes| Geometry::Curve {
        paths: vec![CurvePath {
            nodes,
            closed: true,
        }],
    };
    let polygon = |points| Geometry::Polyline {
        points,
        closed: true,
    };
    // Stretch a shape drawn at any size to fill the box exactly.
    let fit = |g: Geometry| match g.bounds() {
        Some((a, b)) => remap(&g, a, b, lo, hi),
        None => g,
    };
    match kind {
        ShapeKind::Circle => {
            let r = w.min(h) / 2.0;
            Geometry::Ellipse {
                cx: mid[0],
                cy: mid[1],
                rx: r,
                ry: r,
            }
        }
        ShapeKind::Diamond => polygon(vec![
            [mid[0], lo[1]],
            [hi[0], mid[1]],
            [mid[0], hi[1]],
            [lo[0], mid[1]],
        ]),
        ShapeKind::Star => fit(polygon(
            (0..10)
                .map(|k| {
                    let r = if k % 2 == 0 { 1.0 } else { 0.382 };
                    let t = std::f64::consts::PI * f64::from(k) / 5.0;
                    [r * t.sin(), -r * t.cos()]
                })
                .collect(),
        )),
        ShapeKind::Heart => fit(curve(vec![
            node([0.5, 0.25], Some([0.5, 0.0]), Some([0.5, 0.0])),
            node([1.0, 0.33], Some([1.0, 0.0]), Some([1.0, 0.6])),
            node([0.5, 1.0], Some([0.66, 0.8]), Some([0.34, 0.8])),
            node([0.0, 0.33], Some([0.0, 0.6]), Some([0.0, 0.0])),
        ])),
        ShapeKind::RoundedRect => {
            let r = w.min(h) * 0.2;
            let k = r * (1.0 - QUARTER);
            let ([x0, y0], [x1, y1]) = (lo, hi);
            curve(vec![
                node([x0 + r, y0], Some([x0 + k, y0]), None),
                node([x1 - r, y0], None, Some([x1 - k, y0])),
                node([x1, y0 + r], Some([x1, y0 + k]), None),
                node([x1, y1 - r], None, Some([x1, y1 - k])),
                node([x1 - r, y1], Some([x1 - k, y1]), None),
                node([x0 + r, y1], None, Some([x0 + k, y1])),
                node([x0, y1 - r], Some([x0, y1 - k]), None),
                node([x0, y0 + r], None, Some([x0, y0 + k])),
            ])
        }
        ShapeKind::Arch => {
            // Straight sides under half an ellipse; a wide, low box gets a flatter top.
            let ry = (w / 2.0).min(h * 0.8);
            let (kx, ky) = (w / 2.0 * QUARTER, ry * QUARTER);
            let y = lo[1] + ry;
            curve(vec![
                node([lo[0], y], None, Some([lo[0], y - ky])),
                node(
                    [mid[0], lo[1]],
                    Some([mid[0] - kx, lo[1]]),
                    Some([mid[0] + kx, lo[1]]),
                ),
                node([hi[0], y], Some([hi[0], y - ky]), None),
                Node::corner(hi),
                Node::corner([lo[0], hi[1]]),
            ])
        }
    }
}

/// Combine the areas of the objects at `indices` into one shape. It takes the place, stitch and
/// color of the first (the lowest in the design); with `Combine::Without` the others are cut out
/// of it. Returns the index of the result, or why it can't be done (the project is then
/// unchanged).
pub fn merge(
    project: &mut Project,
    indices: &[usize],
    how: Combine,
) -> Result<usize, &'static str> {
    let mut all = indices.to_vec();
    all.sort_unstable();
    all.dedup();
    if all.len() < 2 {
        return Err("Select two or more shapes to combine");
    }
    let (first, rest) = (all[0], &all[1..]);
    let area = |i: usize| -> Result<Vec<Vec<[f64; 2]>>, &'static str> {
        let o = &project.objects[i];
        let filled = matches!(o.stitch, StitchSpec::Fill { .. });
        let rings = o.geometry.rings();
        if rings.is_empty()
            || rings
                .iter()
                .any(|(r, closed)| r.len() < 3 || !(*closed || filled))
        {
            return Err("Open lines have no area to combine: close them first");
        }
        Ok(rings.into_iter().map(|r| r.0).collect())
    };
    let mut rings = area(first)?;
    for &i in rest {
        rings = combine_areas(&rings, &area(i)?, how);
    }
    let geometry = match rings.len() {
        0 => return Err("Nothing would be left of these shapes"),
        1 => Geometry::Polyline {
            points: rings.remove(0),
            closed: true,
        },
        _ => Geometry::Compound { rings },
    };
    let o = &mut project.objects[first];
    o.geometry = geometry;
    o.id = None;
    for &i in rest.iter().rev() {
        project.objects.remove(i);
    }
    Ok(first)
}

/// The topmost (last-sewn) object under `p`. Filled shapes are hit anywhere inside;
/// everything is hit within `tol` mm of its outline (plus half the width of a satin).
pub fn hit(project: &Project, p: [f64; 2], tol: f64) -> Option<usize> {
    project
        .objects
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, obj)| !obj.hidden)
        .find_map(|(i, obj)| {
            let reach = tol
                + match obj.stitch {
                    // Satin lettering ignores its width.
                    _ if matches!(obj.geometry, Geometry::Text { .. }) => 0.0,
                    StitchSpec::Satin { width_mm, .. } | StitchSpec::Applique { width_mm, .. } => {
                        width_mm / 2.0
                    }
                    _ => 0.0,
                };
            // Text is picked anywhere in its box, however it is sewn.
            let filled = matches!(obj.stitch, StitchSpec::Fill { .. })
                || matches!(obj.geometry, Geometry::Rails { .. } | Geometry::Text { .. });
            if matches!(
                obj.geometry,
                Geometry::Compound { .. } | Geometry::Curve { .. }
            ) {
                // Holes are not hit: even-odd over all the outlines.
                let rings = obj.geometry.rings();
                let on_outline = rings
                    .iter()
                    .any(|(r, closed)| dist_to_polyline(p, r, *closed) <= reach);
                let rings: Vec<_> = rings.into_iter().map(|r| r.0).collect();
                let in_fill = filled && point_in_rings(p, &rings);
                return (on_outline || in_fill).then_some(i);
            }
            let (pts, closed) = obj.geometry.to_points();
            let on_outline = dist_to_polyline(p, &pts, closed) <= reach;
            let in_fill = filled && point_in_polygon(p, &pts);
            (on_outline || in_fill).then_some(i)
        })
}

/// Janome palette indices in an order that looks sensible on screen: greys and whites first
/// (dark to light), then colors grouped into hue bands, dark to light within each band. The
/// palette's own numbering is arbitrary, so this is for display only. Also returns how many
/// leading entries are neutrals, so a UI can start a new row after them.
pub fn palette_display_order() -> (&'static [u8], usize) {
    use std::sync::OnceLock;
    static ORDER: OnceLock<(Vec<u8>, usize)> = OnceLock::new();
    let (order, neutrals) = ORDER.get_or_init(|| {
        let mut keyed: Vec<(u8, (u8, u32, u32))> = jef::palette::entries()
            .map(|(index, c)| {
                let (r, g, b) = (
                    (c.rgb >> 16) as f64,
                    ((c.rgb >> 8) & 0xFF) as f64,
                    (c.rgb & 0xFF) as f64,
                );
                let (max, min) = (r.max(g).max(b), r.min(g).min(b));
                let chroma = max - min;
                let lightness = ((max + min) / 2.0 * 10.0) as u32;
                if chroma < 30.0 {
                    return (index, (0, 0, lightness));
                }
                let hue = if max == r {
                    ((g - b) / chroma).rem_euclid(6.0)
                } else if max == g {
                    (b - r) / chroma + 2.0
                } else {
                    (r - g) / chroma + 4.0
                } * 60.0;
                // Start the wheel a little before red so reds and pinks stay together.
                let band = (((hue + 15.0) % 360.0) / 24.0) as u32;
                (index, (1, band, lightness))
            })
            .collect();
        keyed.sort_by_key(|&(index, key)| (key, index));
        let neutrals = keyed.iter().take_while(|(_, key)| key.0 == 0).count();
        (
            keyed.into_iter().map(|(index, _)| index).collect(),
            neutrals,
        )
    });
    (order, *neutrals)
}

/// A draggable handle on the selected object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    /// A polyline vertex, or a curve node (numbered across all the curve's paths).
    Point(usize),
    /// The handle pulling the segment that arrives at / leaves a curve node.
    In(usize),
    Out(usize),
    /// A side or corner of the bounding box. `sx`/`sy` say which sides move: -1 left/top,
    /// 1 right/bottom, 0 neither (so `(1, 0)` is the right edge and `(-1, -1)` the top-left corner).
    Edge {
        sx: i8,
        sy: i8,
    },
}

/// Smallest size a handle drag may shrink a shape to.
const MIN_SIZE: f64 = 0.5;

fn box_of(g: &Geometry) -> Option<([f64; 2], [f64; 2])> {
    match g {
        &Geometry::Rect {
            x,
            y,
            width,
            height,
        } => Some(([x, y], [x + width, y + height])),
        &Geometry::Ellipse { cx, cy, rx, ry } => Some(([cx - rx, cy - ry], [cx + rx, cy + ry])),
        Geometry::Text { .. } | Geometry::Compound { .. } | Geometry::Rails { .. } => g.bounds(),
        Geometry::Polyline { .. } | Geometry::Curve { .. } => None,
    }
}

/// Node `i` of a curve, counting through its paths.
fn node_mut(paths: &mut [CurvePath], i: usize) -> Option<&mut Node> {
    paths.iter_mut().flat_map(|p| &mut p.nodes).nth(i)
}

/// Handles for an object and where they sit (world mm). Polylines get a handle per vertex;
/// rectangles and ellipses get eight around their box; text gets the four corners (it only
/// scales uniformly).
pub fn handles(g: &Geometry) -> Vec<(Handle, [f64; 2])> {
    if let Geometry::Polyline { points, .. } = g {
        return points
            .iter()
            .enumerate()
            .map(|(i, p)| (Handle::Point(i), *p))
            .collect();
    }
    if let Geometry::Curve { paths } = g {
        let nodes = || paths.iter().flat_map(|p| &p.nodes).enumerate();
        // Nodes first, so a handle lying on its node doesn't hide it.
        let mut out: Vec<_> = nodes().map(|(i, n)| (Handle::Point(i), n.at)).collect();
        out.extend(nodes().flat_map(|(i, n)| {
            [
                n.handle_in.map(|p| (Handle::In(i), p)),
                n.handle_out.map(|p| (Handle::Out(i), p)),
            ]
            .into_iter()
            .flatten()
        }));
        return out;
    }
    let Some((lo, hi)) = box_of(g) else {
        return Vec::new();
    };
    let corners_only = matches!(g, Geometry::Text { .. });
    let at = |s: i8, lo: f64, hi: f64| match s {
        -1 => lo,
        1 => hi,
        _ => (lo + hi) / 2.0,
    };
    let mut out = Vec::new();
    for sy in [-1i8, 0, 1] {
        for sx in [-1i8, 0, 1] {
            if (sx == 0 && sy == 0) || (corners_only && (sx == 0 || sy == 0)) {
                continue;
            }
            out.push((
                Handle::Edge { sx, sy },
                [at(sx, lo[0], hi[0]), at(sy, lo[1], hi[1])],
            ));
        }
    }
    out
}

/// The geometry that results from dragging `handle` of `original` to `to`. Always computed from
/// the geometry as it was when the drag began, so there is no drift.
pub fn apply_handle(original: &Geometry, handle: Handle, to: [f64; 2]) -> Geometry {
    let mut g = original.clone();
    match handle {
        Handle::Point(i) => {
            if let Geometry::Polyline { points, .. } = &mut g
                && let Some(p) = points.get_mut(i)
            {
                *p = to;
            }
            if let Geometry::Curve { paths } = &mut g
                && let Some(n) = node_mut(paths, i)
            {
                // The handles come along.
                let d = [to[0] - n.at[0], to[1] - n.at[1]];
                let shift = |p: [f64; 2]| [p[0] + d[0], p[1] + d[1]];
                *n = Node {
                    at: to,
                    handle_in: n.handle_in.map(shift),
                    handle_out: n.handle_out.map(shift),
                };
            }
        }
        Handle::In(i) | Handle::Out(i) => {
            if let Geometry::Curve { paths } = &mut g
                && let Some(n) = node_mut(paths, i)
            {
                let at = n.at;
                let (moved, other) = match handle {
                    Handle::In(_) => (&mut n.handle_in, &mut n.handle_out),
                    _ => (&mut n.handle_out, &mut n.handle_in),
                };
                // On a smooth node the other handle turns to stay in line.
                if let (Some(m), Some(o)) = (*moved, *other) {
                    let (a, b) = ([m[0] - at[0], m[1] - at[1]], [o[0] - at[0], o[1] - at[1]]);
                    let (la, lb) = (a[0].hypot(a[1]), b[0].hypot(b[1]));
                    let smooth =
                        la > 1e-6 && lb > 1e-6 && (a[0] * b[0] + a[1] * b[1]) / (la * lb) < -0.999;
                    let t = [to[0] - at[0], to[1] - at[1]];
                    let lt = t[0].hypot(t[1]);
                    if smooth && lt > 1e-6 {
                        *other = Some([at[0] - t[0] / lt * lb, at[1] - t[1] / lt * lb]);
                    }
                }
                *moved = Some(to);
            }
        }
        Handle::Edge { sx, sy } => {
            let Some((lo, hi)) = box_of(original) else {
                return g;
            };
            let (mut nlo, mut nhi) = (lo, hi);
            if sx < 0 {
                nlo[0] = to[0].min(hi[0] - MIN_SIZE);
            } else if sx > 0 {
                nhi[0] = to[0].max(lo[0] + MIN_SIZE);
            }
            if sy < 0 {
                nlo[1] = to[1].min(hi[1] - MIN_SIZE);
            } else if sy > 0 {
                nhi[1] = to[1].max(lo[1] + MIN_SIZE);
            }
            match &mut g {
                Geometry::Rect {
                    x,
                    y,
                    width,
                    height,
                } => {
                    (*x, *y, *width, *height) = (nlo[0], nlo[1], nhi[0] - nlo[0], nhi[1] - nlo[1]);
                }
                Geometry::Ellipse { cx, cy, rx, ry } => {
                    *cx = (nlo[0] + nhi[0]) / 2.0;
                    *cy = (nlo[1] + nhi[1]) / 2.0;
                    *rx = (nhi[0] - nlo[0]) / 2.0;
                    *ry = (nhi[1] - nlo[1]) / 2.0;
                }
                Geometry::Text {
                    x,
                    y,
                    height_mm,
                    letter_spacing_mm,
                    path,
                    ..
                } => {
                    // Scale uniformly about the opposite corner.
                    let (old_w, old_h) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
                    let s = ((nhi[0] - nlo[0]) / old_w + (nhi[1] - nlo[1]) / old_h) / 2.0;
                    let s = s.max(MIN_SIZE / *height_mm).max(0.01);
                    let ax = if sx < 0 { hi[0] } else { lo[0] };
                    let ay = if sy < 0 { hi[1] } else { lo[1] };
                    *x = ax + (*x - ax) * s;
                    *y = ay + (*y - ay) * s;
                    for p in path.iter_mut() {
                        *p = [ax + (p[0] - ax) * s, ay + (p[1] - ay) * s];
                    }
                    *height_mm *= s;
                    *letter_spacing_mm *= s;
                }
                Geometry::Compound { rings } => {
                    // Stretch every point from the old box to the new one.
                    let (w, h) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
                    for p in rings.iter_mut().flatten() {
                        p[0] = nlo[0] + (p[0] - lo[0]) / w * (nhi[0] - nlo[0]);
                        p[1] = nlo[1] + (p[1] - lo[1]) / h * (nhi[1] - nlo[1]);
                    }
                }
                Geometry::Rails { left, right } => {
                    let (w, h) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
                    for p in left.iter_mut().chain(right.iter_mut()) {
                        p[0] = nlo[0] + (p[0] - lo[0]) / w * (nhi[0] - nlo[0]);
                        p[1] = nlo[1] + (p[1] - lo[1]) / h * (nhi[1] - nlo[1]);
                    }
                }
                Geometry::Polyline { .. } | Geometry::Curve { .. } => {}
            }
        }
    }
    g
}

/// Add a node to the curve where it passes nearest `p`, if that is within `tol`. The curve keeps
/// its shape.
pub fn insert_node(paths: &mut [CurvePath], p: [f64; 2], tol: f64) -> bool {
    let best = paths
        .iter()
        .enumerate()
        .flat_map(|(k, path)| {
            path.flatten_with()
                .into_iter()
                .map(move |(q, seg, t)| (k, seg, t, (q[0] - p[0]).hypot(q[1] - p[1])))
        })
        .min_by(|a, b| a.3.total_cmp(&b.3));
    let straight = paths
        .iter()
        .enumerate()
        .flat_map(|(k, path)| (0..path.segments()).map(move |s| (k, s, path.segment(s))))
        .filter(|(.., (_, straight))| *straight)
        .filter_map(|(k, s, (c, _))| {
            let (_, q, d) = nearest_segment(&[c[0], c[3]], false, p)?;
            let len = (c[3][0] - c[0][0]).hypot(c[3][1] - c[0][1]).max(1e-9);
            Some((k, s, (q[0] - c[0][0]).hypot(q[1] - c[0][1]) / len, d))
        })
        .min_by(|a, b| a.3.total_cmp(&b.3));
    let Some((k, seg, t, _)) = [best, straight]
        .into_iter()
        .flatten()
        .min_by(|a, b| a.3.total_cmp(&b.3))
        .filter(|b| b.3 <= tol)
    else {
        return false;
    };
    let path = &mut paths[k];
    if !(0.001..=0.999).contains(&t) {
        return false; // on an existing node
    }
    let (c, straight) = path.segment(seg);
    let lerp = |a: [f64; 2], b: [f64; 2]| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let next = (seg + 1) % path.nodes.len();
    let node = if straight {
        Node::corner(lerp(c[0], c[3]))
    } else {
        // De Casteljau: the two halves together are exactly the old segment.
        let (a, b, d) = (lerp(c[0], c[1]), lerp(c[1], c[2]), lerp(c[2], c[3]));
        let (e, f) = (lerp(a, b), lerp(b, d));
        path.nodes[seg].handle_out = Some(a);
        path.nodes[next].handle_in = Some(d);
        Node {
            at: lerp(e, f),
            handle_in: Some(e),
            handle_out: Some(f),
        }
    };
    path.nodes.insert(seg + 1, node);
    true
}

/// Which path node `i` (counted through all paths) is in, and its place there.
pub fn node_place(paths: &[CurvePath], mut i: usize) -> Option<(usize, usize)> {
    for (k, p) in paths.iter().enumerate() {
        if i < p.nodes.len() {
            return Some((k, i));
        }
        i -= p.nodes.len();
    }
    None
}

/// Whether node `i` has both handles in one straight line through it.
pub fn is_smooth(paths: &[CurvePath], i: usize) -> bool {
    let Some((k, j)) = node_place(paths, i) else {
        return false;
    };
    let n = paths[k].nodes[j];
    match (n.handle_in, n.handle_out) {
        (Some(a), Some(b)) => {
            let (u, v) = (
                [a[0] - n.at[0], a[1] - n.at[1]],
                [b[0] - n.at[0], b[1] - n.at[1]],
            );
            let (lu, lv) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
            lu > 1e-6 && lv > 1e-6 && (u[0] * v[0] + u[1] * v[1]) / (lu * lv) < -0.999
        }
        _ => false,
    }
}

/// Make node `i` smooth: handles in line, along the direction from the node before it to the one
/// after, each a third of the way to its neighbour.
pub fn make_smooth(paths: &mut [CurvePath], i: usize) {
    let Some((k, j)) = node_place(paths, i) else {
        return;
    };
    let path = &mut paths[k];
    let n = path.nodes.len();
    let at = path.nodes[j].at;
    let neighbour = |d: isize| -> Option<[f64; 2]> {
        let m = j as isize + d;
        if path.closed {
            Some(path.nodes[m.rem_euclid(n as isize) as usize].at)
        } else {
            (0..n as isize)
                .contains(&m)
                .then(|| path.nodes[m as usize].at)
        }
    };
    let (prev, next) = (neighbour(-1), neighbour(1));
    let dir = match (prev, next) {
        (Some(a), Some(b)) => [b[0] - a[0], b[1] - a[1]],
        (Some(a), None) => [at[0] - a[0], at[1] - a[1]],
        (None, Some(b)) => [b[0] - at[0], b[1] - at[1]],
        (None, None) => return,
    };
    let len = dir[0].hypot(dir[1]);
    if len < 1e-9 {
        return;
    }
    let u = [dir[0] / len, dir[1] / len];
    let reach = |p: Option<[f64; 2]>| p.map(|p| (p[0] - at[0]).hypot(p[1] - at[1]) / 3.0);
    let node = &mut path.nodes[j];
    node.handle_in = reach(prev).map(|r| [at[0] - u[0] * r, at[1] - u[1] * r]);
    node.handle_out = reach(next).map(|r| [at[0] + u[0] * r, at[1] + u[1] * r]);
}

/// Make node `i` a sharp corner: no handles, so the segments on both sides of it run straight
/// into it.
pub fn make_corner(paths: &mut [CurvePath], i: usize) {
    if let Some(n) = node_mut(paths, i) {
        n.handle_in = None;
        n.handle_out = None;
    }
}

/// Cut the curve at node `i`: a closed path opens there, an open one becomes two (the node is
/// kept at the end of one and the start of the other). False if there is nothing to cut.
pub fn split_at(paths: &mut Vec<CurvePath>, i: usize) -> bool {
    let Some((k, j)) = node_place(paths, i) else {
        return false;
    };
    let path = &mut paths[k];
    if path.closed {
        path.nodes.rotate_left(j);
        let first = path.nodes[0];
        path.nodes.push(first);
        // The ends have no segment beyond them.
        path.nodes[0].handle_in = None;
        if let Some(last) = path.nodes.last_mut() {
            last.handle_out = None;
        }
        path.closed = false;
        return true;
    }
    if j == 0 || j + 1 >= path.nodes.len() {
        return false;
    }
    let mut rest: Vec<Node> = path.nodes.split_off(j);
    let mut end = rest[0];
    end.handle_out = None;
    path.nodes.push(end);
    rest[0].handle_in = None;
    paths.insert(
        k + 1,
        CurvePath {
            nodes: rest,
            closed: false,
        },
    );
    true
}

/// Join the two open paths whose ends are nearest each other into one, with a straight segment
/// between them (or merging the ends where they touch). With a single open path left, close it.
/// False if there are no open paths.
pub fn join_paths(paths: &mut Vec<CurvePath>) -> bool {
    let open: Vec<usize> = (0..paths.len())
        .filter(|&k| !paths[k].closed && paths[k].nodes.len() >= 2)
        .collect();
    if open.len() < 2 {
        return match open.first() {
            Some(&k) if paths[k].nodes.len() >= 3 => {
                paths[k].closed = true;
                true
            }
            _ => false,
        };
    }
    let ends = |k: usize| {
        let n = &paths[k].nodes;
        (n[0].at, n[n.len() - 1].at)
    };
    let d = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    // (distance, a, b, reverse a, reverse b): a's end meets b's start after the reversals.
    let mut best: Option<(f64, usize, usize, bool, bool)> = None;
    for &a in &open {
        for &b in &open {
            if a >= b {
                continue;
            }
            let ((a0, a1), (b0, b1)) = (ends(a), ends(b));
            for (dist, ra, rb) in [
                (d(a1, b0), false, false),
                (d(a1, b1), false, true),
                (d(a0, b0), true, false),
                (d(a0, b1), true, true),
            ] {
                if best.is_none_or(|bb| dist < bb.0) {
                    best = Some((dist, a, b, ra, rb));
                }
            }
        }
    }
    let Some((gap, a, b, ra, rb)) = best else {
        return false;
    };
    let reverse = |p: &mut CurvePath| {
        p.nodes.reverse();
        for n in &mut p.nodes {
            std::mem::swap(&mut n.handle_in, &mut n.handle_out);
        }
    };
    let mut second = paths.remove(b);
    let first = &mut paths[a];
    if ra {
        reverse(first);
    }
    if rb {
        reverse(&mut second);
    }
    if gap < 0.05 {
        // The ends touch: one node, with the handle from each side.
        let joint = second.nodes.remove(0);
        if let Some(last) = first.nodes.last_mut() {
            last.handle_out = joint.handle_out;
        }
    }
    first.nodes.extend(second.nodes);
    true
}

/// Remove node `i` (a path keeps at least two).
pub fn remove_node(paths: &mut [CurvePath], mut i: usize) {
    for p in paths {
        if i < p.nodes.len() {
            if p.nodes.len() > 2 {
                p.nodes.remove(i);
            }
            return;
        }
        i -= p.nodes.len();
    }
}

/// The segment of a polyline nearest to `p`: `(index to insert a new point at, the nearest point
/// on the segment, distance)`.
pub fn nearest_segment(
    points: &[[f64; 2]],
    closed: bool,
    p: [f64; 2],
) -> Option<(usize, [f64; 2], f64)> {
    let n = points.len();
    if n < 2 {
        return None;
    }
    let segments = if closed { n } else { n - 1 };
    (0..segments)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % n]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let t = if len2 == 0.0 {
                0.0
            } else {
                (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
            };
            let q = [a[0] + t * dx, a[1] + t * dy];
            (i + 1, q, (p[0] - q[0]).hypot(p[1] - q[1]))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
}

/// Parse `#rgb`, `#rrggbb` (the `#` is optional, case-insensitive) into RGB.
pub fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let t = text.trim().trim_start_matches('#');
    if !t.is_ascii() || !matches!(t.len(), 3 | 6) {
        return None;
    }
    let digit = |s: &str| u8::from_str_radix(s, 16).ok();
    if t.len() == 3 {
        let d = |i: usize| digit(&t[i..=i]).map(|v| v * 17);
        Some([d(0)?, d(1)?, d(2)?])
    } else {
        Some([digit(&t[0..2])?, digit(&t[2..4])?, digit(&t[4..6])?])
    }
}

pub fn default_fill() -> StitchSpec {
    StitchSpec::fill_default()
}

pub fn default_running() -> StitchSpec {
    StitchSpec::Running {
        length_mm: 2.5,
        centerline: false,
        style: Default::default(),
        motif: Default::default(),
        motif_mm: 5.0,
    }
}

pub fn default_cross() -> StitchSpec {
    StitchSpec::Cross {
        size_mm: 2.0,
        angle_deg: 0.0,
        partial: true,
    }
}

pub fn default_sequins() -> StitchSpec {
    StitchSpec::Sequins { diameter_mm: 4.0 }
}

pub fn default_applique() -> StitchSpec {
    StitchSpec::Applique {
        width_mm: 3.0,
        density_mm: 0.4,
        guide_color: None,
        tack: Default::default(),
        offset_mm: 0.0,
    }
}

pub fn default_satin() -> StitchSpec {
    StitchSpec::Satin {
        width_mm: 3.0,
        density_mm: 0.4,
        underlay: false,
        underlay_kind: Default::default(),
        underlay_mm: None,
    }
}

/// New text up to this tall (mm) is satin; taller text is filled.
pub const SATIN_TEXT_MAX_MM: f64 = 15.0;

/// A new object with sensible stitch settings for its shape (open polylines can't be filled).
pub fn new_object(geometry: Geometry, jef_color: u8) -> Object {
    let stitch = match geometry {
        Geometry::Polyline { closed: false, .. } => default_running(),
        Geometry::Curve { ref paths } if paths.iter().any(|p| !p.closed) => default_running(),
        // Small lettering sews cleaner as satin columns along its strokes than filled.
        Geometry::Text { height_mm, .. } if height_mm <= SATIN_TEXT_MAX_MM => StitchSpec::Satin {
            width_mm: 3.0,
            density_mm: 0.4,
            underlay: true,
            underlay_kind: Default::default(),
            underlay_mm: None,
        },
        _ => default_fill(),
    };
    Object {
        id: None,
        group: None,
        pull_mm: None,
        hidden: false,
        geometry,
        stitch,
        color: ColorSpec::Jef { jef: jef_color },
    }
}

/// Short label for the object list.
pub fn label(obj: &Object) -> String {
    if let Some(id) = &obj.id
        && !id.is_empty()
    {
        return id.clone();
    }
    if let Geometry::Text { text, .. } = &obj.geometry {
        let first = text.lines().next().unwrap_or("");
        let short: String = first.chars().take(16).collect();
        let dots = if first.chars().count() > 16 {
            "..."
        } else {
            ""
        };
        return format!("Text \"{short}{dots}\"");
    }
    let shape = match obj.geometry {
        Geometry::Polyline { .. } => "Polyline",
        Geometry::Rect { .. } => "Rectangle",
        Geometry::Ellipse { .. } => "Ellipse",
        Geometry::Compound { .. } => "Shape",
        Geometry::Curve { .. } => "Curve",
        Geometry::Rails { .. } => "Two-rail",
        Geometry::Text { .. } => unreachable!("handled above"),
    };
    let stitch = match obj.stitch {
        StitchSpec::Running { .. } => "running",
        StitchSpec::Satin { .. } => "satin",
        StitchSpec::Fill { .. } => "fill",
        StitchSpec::Cross { .. } => "cross-stitch",
        StitchSpec::Sequins { .. } => "sequins",
        StitchSpec::Applique { .. } => "appliqué",
    };
    format!("{shape} ({stitch})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(json: &str) -> Project {
        Project::from_json(json).unwrap()
    }

    #[test]
    fn polygon_containment() {
        let sq = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(point_in_polygon([5.0, 5.0], &sq));
        assert!(!point_in_polygon([15.0, 5.0], &sq));
        let l = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        assert!(point_in_polygon([2.0, 8.0], &l));
        assert!(
            !point_in_polygon([8.0, 8.0], &l),
            "the notch of an L is outside"
        );
    }

    #[test]
    fn distances() {
        let line = [[0.0, 0.0], [10.0, 0.0]];
        assert!((dist_to_polyline([5.0, 3.0], &line, false) - 3.0).abs() < 1e-9);
        assert!((dist_to_polyline([13.0, 4.0], &line, false) - 5.0).abs() < 1e-9);
        let tri = [[0.0, 0.0], [10.0, 0.0], [5.0, 10.0]];
        assert!(dist_to_polyline([5.0, 0.2], &tri, true) < 0.3);
    }

    #[test]
    fn topmost_object_wins_and_outlines_hit() {
        let p = project(
            r##"{"objects":[
              {"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":20},"stitch":{"type":"fill"},"color":"#000000"},
              {"geometry":{"type":"rect","x":5,"y":5,"width":10,"height":10},"stitch":{"type":"fill"},"color":"#000000"},
              {"geometry":{"type":"polyline","points":[[30,0],[50,0]]},"stitch":{"type":"running"},"color":"#000000"}
            ]}"##,
        );
        assert_eq!(hit(&p, [10.0, 10.0], 0.5), Some(1));
        assert_eq!(hit(&p, [2.0, 2.0], 0.5), Some(0));
        assert_eq!(hit(&p, [40.0, 0.3], 0.5), Some(2));
        assert_eq!(hit(&p, [40.0, 3.0], 0.5), None);
        assert_eq!(hit(&p, [100.0, 100.0], 0.5), None);
    }

    #[test]
    fn unfilled_shapes_are_only_hit_on_the_outline() {
        let p = project(
            r##"{"objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":20,"height":20},"stitch":{"type":"running"},"color":"#000000"}]}"##,
        );
        assert_eq!(hit(&p, [10.0, 10.0], 0.5), None);
        assert_eq!(hit(&p, [10.0, 0.2], 0.5), Some(0));
    }

    #[test]
    fn palette_order_covers_every_color_once_and_puts_neutrals_first() {
        let (order, neutrals) = palette_display_order();
        assert!((6..=20).contains(&neutrals), "{neutrals}");
        let mut sorted = order.to_vec();
        sorted.sort();
        assert_eq!(sorted, (1..=78).collect::<Vec<u8>>());
        let name = |i: u8| jef::palette::color(i).unwrap().name;
        assert_eq!(name(order[0]), "Black");
        assert!(order[..12].iter().any(|&i| name(i) == "White"));
        // Neutrals run dark to light before any chromatic color.
        let first_chromatic = order
            .iter()
            .position(|&i| name(i) == "Red" || name(i) == "Blue")
            .unwrap();
        assert!(
            first_chromatic >= 6,
            "neutrals should come first, got {first_chromatic}"
        );
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Geometry {
        Geometry::Rect {
            x,
            y,
            width: w,
            height: h,
        }
    }

    #[test]
    fn hex_colors_parse() {
        assert_eq!(parse_hex("#1e77ac"), Some([0x1e, 0x77, 0xac]));
        assert_eq!(parse_hex("FF0000"), Some([255, 0, 0]));
        assert_eq!(parse_hex("  #f80 "), Some([255, 0x88, 0]));
        for bad in ["", "#", "#12", "#12345", "#gggggg", "#1234567", "é12345"] {
            assert_eq!(parse_hex(bad), None, "{bad:?}");
        }
    }

    fn donut() -> Geometry {
        Geometry::Compound {
            rings: vec![
                vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
                vec![[6.0, 6.0], [14.0, 6.0], [14.0, 14.0], [6.0, 14.0]],
            ],
        }
    }

    #[test]
    fn compound_shapes_have_eight_handles_and_resize_by_stretching() {
        assert_eq!(handles(&donut()).len(), 8);
        // Drag the right edge out by 20 mm: the box doubles in width, the hole stretches with it.
        let g = apply_handle(&donut(), Handle::Edge { sx: 1, sy: 0 }, [40.0, 10.0]);
        assert_eq!(g.bounds(), Some(([0.0, 0.0], [40.0, 20.0])));
        let Geometry::Compound { rings } = &g else {
            panic!()
        };
        assert_eq!(rings[1][0], [12.0, 6.0]);
        assert_eq!(rings[1][1], [28.0, 6.0]);
    }

    #[test]
    fn a_compound_shape_is_not_hit_inside_its_hole_when_filled() {
        let project = Project {
            objects: vec![Object {
                id: None,
                group: None,
                pull_mm: None,
                hidden: false,
                geometry: donut(),
                stitch: default_fill(),
                color: ColorSpec::Jef { jef: 1 },
            }],
            ..Project::from_json(r#"{"objects":[]}"#).unwrap()
        };
        assert_eq!(hit(&project, [3.0, 10.0], 0.5), Some(0), "on the ring");
        assert_eq!(hit(&project, [10.0, 10.0], 0.5), None, "in the hole");
        assert_eq!(
            hit(&project, [6.2, 10.0], 0.5),
            Some(0),
            "near the hole's edge"
        );
        assert_eq!(hit(&project, [50.0, 50.0], 0.5), None);
    }

    fn numbered(n: usize) -> Project {
        let mut p = Project::from_json(r#"{"objects":[]}"#).unwrap();
        for i in 0..n {
            p.objects.push(Object {
                id: Some(format!("o{i}")),
                group: None,
                pull_mm: None,
                hidden: false,
                geometry: Geometry::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                stitch: default_fill(),
                color: ColorSpec::Jef { jef: 1 },
            });
        }
        p
    }

    fn order(p: &Project) -> Vec<String> {
        p.objects.iter().map(|o| o.id.clone().unwrap()).collect()
    }

    fn boxes_at(xs: &[(f64, f64, f64, f64)]) -> Project {
        let mut p = numbered(0);
        for (k, &(x, y, w, h)) in xs.iter().enumerate() {
            p.objects.push(Object {
                id: Some(format!("o{k}")),
                group: None,
                pull_mm: None,
                hidden: false,
                geometry: Geometry::Rect {
                    x,
                    y,
                    width: w,
                    height: h,
                },
                stitch: default_fill(),
                color: ColorSpec::Jef { jef: 1 },
            });
        }
        p
    }

    fn bounds_of(p: &Project, i: usize) -> ([f64; 2], [f64; 2]) {
        p.objects[i].geometry.bounds().unwrap()
    }

    #[test]
    fn groups_expand_a_selection_to_every_member() {
        let mut p = numbered(5);
        p.objects[1].group = Some(3);
        p.objects[3].group = Some(3);
        p.objects[4].group = Some(7);
        assert_eq!(
            expand_groups(&p, &[0], None),
            vec![0],
            "an ungrouped object stays alone"
        );
        assert_eq!(expand_groups(&p, &[1], None), vec![1, 3]);
        assert_eq!(expand_groups(&p, &[3, 0], None), vec![0, 1, 3]);
        assert_eq!(expand_groups(&p, &[1, 4], None), vec![1, 3, 4]);
        assert_eq!(fresh_group(&p), 8);
        assert_eq!(fresh_group(&numbered(2)), 1);
    }

    #[test]
    fn objects_offer_their_edges_and_centers_as_snap_lines() {
        let p = boxes_at(&[(0.0, 0.0, 10.0, 4.0), (30.0, 10.0, 20.0, 6.0)]);
        let all = snap_targets(&p, &[]);
        assert_eq!(all.len(), 12);
        let xs: Vec<f64> = all
            .iter()
            .filter(|g| g.axis == GuideAxis::Vertical)
            .map(|g| g.mm)
            .collect();
        assert_eq!(xs, vec![0.0, 5.0, 10.0, 30.0, 40.0, 50.0]);
        // A moving object does not attract itself.
        assert_eq!(snap_targets(&p, &[1]).len(), 6);
    }

    #[test]
    fn a_moved_box_snaps_an_edge_or_its_middle_to_a_target_line() {
        let targets = [Guide {
            axis: GuideAxis::Vertical,
            mm: 50.0,
        }];
        // A 10-wide box at x 0..10 dragged +39.8: its right edge (49.8) is 0.2 from the line.
        let (d, hits) = snap_move(
            [0.0, 0.0],
            [10.0, 4.0],
            [39.8, 0.0],
            &targets,
            &[],
            None,
            0.5,
        );
        assert!((d[0] - 40.0).abs() < 1e-9, "{d:?}");
        assert_eq!(hits, vec![targets[0]]);
        // Its middle can snap too: middle would be 44.8, line at 50 is 5.2 away -> no hit.
        let (d, hits) = snap_move(
            [0.0, 0.0],
            [10.0, 4.0],
            [39.0, 0.0],
            &targets,
            &[],
            None,
            0.5,
        );
        assert_eq!(d[0], 39.0);
        assert!(hits.is_empty());
        let (d, _) = snap_move(
            [0.0, 0.0],
            [10.0, 4.0],
            [44.7, 0.0],
            &targets,
            &[],
            None,
            0.5,
        );
        assert!((d[0] - 45.0).abs() < 1e-9, "middle on the line: {d:?}");
        // With nothing near, the top-left corner goes to the grid.
        let (d, _) = snap_move(
            [1.0, 1.0],
            [11.0, 5.0],
            [3.2, 6.9],
            &[],
            &[],
            Some(5.0),
            0.5,
        );
        // Corner (4.2, 7.9) goes to the grid at (5, 10), so the move is (4, 9).
        assert!(
            (d[0] - 4.0).abs() < 1e-9 && (d[1] - 9.0).abs() < 1e-9,
            "{d:?}"
        );
    }

    #[test]
    fn resizing_a_group_stretches_every_member_with_the_box() {
        let a = Geometry::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let b = Geometry::Ellipse {
            cx: 30.0,
            cy: 5.0,
            rx: 5.0,
            ry: 5.0,
        };
        let originals = vec![(0, a), (1, b)]; // the group box is x 0..35, y 0..10
        // Drag the right edge from 35 out to 70: x doubles, y is untouched.
        let out = resize_group(&originals, Handle::Edge { sx: 1, sy: 0 }, [70.0, 5.0]);
        let Geometry::Rect {
            x, width, height, ..
        } = out[0].1
        else {
            panic!()
        };
        assert!(
            (x - 0.0).abs() < 1e-9 && (width - 20.0).abs() < 1e-9 && (height - 10.0).abs() < 1e-9
        );
        let Geometry::Ellipse { cx, rx, ry, .. } = out[1].1 else {
            panic!()
        };
        assert!((cx - 60.0).abs() < 1e-9 && (rx - 10.0).abs() < 1e-9 && (ry - 5.0).abs() < 1e-9);
        // The whole group's box is exactly the dragged-to box.
        let geoms: Vec<&Geometry> = out.iter().map(|(_, g)| g).collect();
        assert_eq!(group_box(&geoms), Some(([0.0, 0.0], [70.0, 10.0])));
    }

    #[test]
    fn resizing_a_group_scales_text_uniformly_and_keeps_polyline_shape() {
        let text = Geometry::Text {
            text: "Hi".into(),
            x: 0.0,
            y: 10.0,
            height_mm: 10.0,
            font: Default::default(),
            align: Default::default(),
            letter_spacing_mm: 1.0,
            angle_deg: 0.0,
            kerning: false,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        };
        let line = Geometry::Polyline {
            points: vec![[0.0, 0.0], [20.0, 20.0]],
            closed: false,
        };
        let (lo, hi) = group_box(&[&text, &line]).unwrap();
        // Doubling both sides of the box doubles the text.
        let out = resize_group(
            &[(0, text.clone()), (1, line.clone())],
            Handle::Edge { sx: 1, sy: 1 },
            [lo[0] + (hi[0] - lo[0]) * 2.0, lo[1] + (hi[1] - lo[1]) * 2.0],
        );
        let Geometry::Text {
            height_mm,
            letter_spacing_mm,
            ..
        } = &out[0].1
        else {
            panic!()
        };
        assert!((height_mm - 20.0).abs() < 1e-6 && (letter_spacing_mm - 2.0).abs() < 1e-6);
        let Geometry::Polyline { points, .. } = &out[1].1 else {
            panic!()
        };
        assert!(
            (points[1][0] - points[0][0] - 40.0).abs() < 1e-6,
            "{points:?}"
        );
    }

    #[test]
    fn a_group_stacked_in_one_column_still_resizes_without_blowing_up() {
        let a = Geometry::Polyline {
            points: vec![[5.0, 0.0], [5.0, 10.0]],
            closed: false,
        };
        let out = resize_group(&[(0, a)], Handle::Edge { sx: 1, sy: 1 }, [9.0, 20.0]);
        let Geometry::Polyline { points, .. } = &out[0].1 else {
            panic!()
        };
        assert!(points.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn moving_snaps_to_equal_gaps() {
        // Two boxes 10 wide with a 6 mm gap between them: x 0..10 and 16..26.
        let others = [([0.0, 0.0], [10.0, 5.0]), ([16.0, 0.0], [26.0, 5.0])];
        // A 4 wide box dropped so its gap to the right box is about 6: left edge near 32.
        let (d, hits) = snap_move([0.0, 0.0], [4.0, 5.0], [32.3, 0.0], &[], &others, None, 0.5);
        assert!((d[0] - 32.0).abs() < 1e-9, "{d:?}");
        assert!(!hits.is_empty());
        // And to the left of the first box.
        let (d, _) = snap_move(
            [0.0, 0.0],
            [4.0, 5.0],
            [-10.2, 0.0],
            &[],
            &others,
            None,
            0.5,
        );
        assert!((d[0] + 10.0).abs() < 1e-9, "{d:?}");
        // Far from any matching gap nothing changes.
        let (d, hits) = snap_move([0.0, 0.0], [4.0, 5.0], [30.0, 0.0], &[], &others, None, 0.5);
        assert!((d[0] - 30.0).abs() < 1e-9 && hits.is_empty());
        // Centered between two boxes: gaps 10 -> box of width 4 sits at 16..20? Use a wider pair.
        let wide = [([0.0, 0.0], [10.0, 5.0]), ([30.0, 0.0], [40.0, 5.0])];
        let (d, _) = snap_move([0.0, 0.0], [4.0, 5.0], [18.3, 0.0], &[], &wide, None, 0.5);
        assert!((d[0] - 18.0).abs() < 1e-9, "{d:?}");
        // A box in another row isn't a neighbor.
        let (d, _) = snap_move(
            [0.0, 0.0],
            [4.0, 5.0],
            [35.8, 20.0],
            &[],
            &others,
            None,
            0.5,
        );
        assert!((d[0] - 35.8).abs() < 1e-9);
    }

    #[test]
    fn two_open_polylines_become_one_two_rail_shape() {
        let line = |pts: &[[f64; 2]]| Object {
            id: None,
            group: None,
            pull_mm: None,
            hidden: false,
            geometry: Geometry::Polyline {
                points: pts.to_vec(),
                closed: false,
            },
            stitch: StitchSpec::Running {
                length_mm: 2.5,
                centerline: false,
                style: Default::default(),
                motif: Default::default(),
                motif_mm: 5.0,
            },
            color: ColorSpec::Jef { jef: 1 },
        };
        let mut p = Project::from_json("{\"objects\":[]}").unwrap();
        p.objects.push(line(&[[0.0, 0.0], [10.0, 0.0]]));
        // Drawn in the opposite direction: it gets reversed so the rails run the same way.
        p.objects.push(line(&[[10.0, 5.0], [0.0, 5.0]]));
        let Some(Geometry::Rails { left, right }) = two_rail_from(&p, 0, 1) else {
            panic!("expected rails")
        };
        assert_eq!(left[0], [0.0, 0.0]);
        assert_eq!(right[0], [0.0, 5.0]);
        p.objects[1].geometry = Geometry::Polyline {
            points: vec![[0.0, 5.0], [10.0, 5.0]],
            closed: true,
        };
        assert!(
            two_rail_from(&p, 0, 1).is_none(),
            "closed shapes aren't rails"
        );
        assert!(two_rail_from(&p, 0, 7).is_none());
    }

    #[test]
    fn a_text_and_an_open_line_make_text_on_a_path() {
        let mut p = boxes_at(&[(0.0, 0.0, 10.0, 10.0)]);
        p.objects.push(Object {
            id: None,
            group: None,
            pull_mm: None,
            hidden: false,
            geometry: Geometry::Text {
                text: "ABC".into(),
                x: 0.0,
                y: 0.0,
                height_mm: 5.0,
                font: Default::default(),
                align: Default::default(),
                letter_spacing_mm: 0.0,
                angle_deg: 0.0,
                kerning: false,
                mirror: false,
                font_file: None,
                path: Vec::new(),
            },
            stitch: default_fill(),
            color: ColorSpec::Jef { jef: 1 },
        });
        p.objects.push(Object {
            id: None,
            group: None,
            pull_mm: None,
            hidden: false,
            geometry: Geometry::Polyline {
                points: vec![[0.0, 20.0], [30.0, 20.0]],
                closed: false,
            },
            stitch: default_running(),
            color: ColorSpec::Jef { jef: 1 },
        });
        let g = text_on_line(&p, 1, 2).unwrap();
        let Geometry::Text { path, .. } = &g else {
            panic!()
        };
        assert_eq!(path.len(), 2);
        let (lo, _) = g.bounds().unwrap();
        assert!(
            lo[1] > 10.0 && lo[1] < 25.0,
            "the text now sits on the line: {lo:?}"
        );
        assert!(text_on_line(&p, 0, 2).is_none(), "a rectangle isn't text");
        assert!(text_on_line(&p, 1, 0).is_none(), "a rectangle isn't a path");
    }

    #[test]
    fn rotation_angle_follows_the_pointer_and_snaps() {
        let c = [0.0, 0.0];
        // Straight up to straight right is a quarter turn clockwise on screen (+y down).
        assert!((rotation_angle(c, [0.0, -5.0], [5.0, 0.0], None) - 90.0).abs() < 1e-9);
        assert!((rotation_angle(c, [0.0, -5.0], [-5.0, 0.0], None) + 90.0).abs() < 1e-9);
        let a = rotation_angle(c, [0.0, -5.0], [5.0, -4.0], Some(15.0));
        assert!((a - 75.0).abs() < 1e-9 || (a - 90.0).abs() < 1e-9 || a % 15.0 == 0.0);
        // Crossing the +-180 seam doesn't jump.
        assert!(rotation_angle(c, [-5.0, 0.1], [-5.0, -0.1], None).abs() < 5.0);
    }

    #[test]
    fn rotating_a_group_turns_every_member_about_the_pivot() {
        let originals = vec![
            (0, rect(10.0, -1.0, 2.0, 2.0)),
            (3, rect(-12.0, -1.0, 2.0, 2.0)),
        ];
        let out = rotate_group(&originals, 90.0, [0.0, 0.0]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1].0, 3);
        let (lo, hi) = out[0].1.bounds().unwrap();
        assert!((lo[1] - 10.0).abs() < 1e-9 && (hi[1] - 12.0).abs() < 1e-9);
        let (lo, hi) = out[1].1.bounds().unwrap();
        assert!((lo[1] + 12.0).abs() < 1e-9 && (hi[1] + 10.0).abs() < 1e-9);
    }

    fn line(pts: &[[f64; 2]], closed: bool) -> CurvePath {
        CurvePath {
            nodes: pts.iter().map(|&p| Node::corner(p)).collect(),
            closed,
        }
    }

    #[test]
    fn a_node_turns_smooth_and_back_to_a_corner() {
        let mut paths = vec![line(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], false)];
        assert!(!is_smooth(&paths, 1));
        make_smooth(&mut paths, 1);
        assert!(is_smooth(&paths, 1));
        let n = paths[0].nodes[1];
        // In line with the neighbours' direction, (10, 10) - (0, 0).
        let (a, b) = (n.handle_in.unwrap(), n.handle_out.unwrap());
        assert!(((b[1] - a[1]) - (b[0] - a[0])).abs() < 1e-9, "{a:?} {b:?}");
        make_corner(&mut paths, 1);
        assert_eq!(paths[0].nodes[1].handle_in, None);
        assert!(!is_smooth(&paths, 1));
        // An end node gets one handle and is still not a "smooth" pair.
        make_smooth(&mut paths, 0);
        assert!(paths[0].nodes[0].handle_in.is_none() && paths[0].nodes[0].handle_out.is_some());
    }

    #[test]
    fn splitting_opens_a_closed_path_or_cuts_an_open_one() {
        let mut closed = vec![line(
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            true,
        )];
        assert!(split_at(&mut closed, 2));
        assert!(!closed[0].closed);
        let at: Vec<_> = closed[0].nodes.iter().map(|n| n.at).collect();
        assert_eq!(
            at,
            vec![
                [10.0, 10.0],
                [0.0, 10.0],
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 10.0]
            ]
        );
        let mut open = vec![line(&[[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]], false)];
        assert!(!split_at(&mut open, 0), "nothing to cut at an end");
        assert!(split_at(&mut open, 1));
        assert_eq!(open.len(), 2);
        assert_eq!(open[0].nodes.last().unwrap().at, [5.0, 0.0]);
        assert_eq!(open[1].nodes[0].at, [5.0, 0.0]);
    }

    #[test]
    fn joining_links_the_nearest_ends_and_then_closes() {
        let mut paths = vec![
            line(&[[0.0, 0.0], [10.0, 0.0]], false),
            // Drawn the other way: its far end is the near one.
            line(&[[10.0, 10.0], [10.0, 0.0]], false),
        ];
        assert!(join_paths(&mut paths));
        assert_eq!(paths.len(), 1);
        let at: Vec<_> = paths[0].nodes.iter().map(|n| n.at).collect();
        assert_eq!(
            at,
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]],
            "touching ends merge"
        );
        assert!(join_paths(&mut paths));
        assert!(paths[0].closed);
        assert!(!join_paths(&mut paths), "nothing left to join");
        // Two ends apart are joined by a straight segment, keeping every node.
        let mut apart = vec![
            line(&[[0.0, 0.0], [5.0, 0.0]], false),
            line(&[[8.0, 0.0], [12.0, 0.0]], false),
        ];
        assert!(join_paths(&mut apart));
        assert_eq!(apart[0].nodes.len(), 4);
    }

    #[test]
    fn aligning_to_the_hoop_moves_the_selection_as_one_unit() {
        let mut p = boxes_at(&[(0.0, 0.0, 10.0, 10.0), (30.0, 20.0, 20.0, 4.0)]);
        let before: Vec<_> = (0..p.objects.len())
            .map(|i| p.objects[i].geometry.bounds().unwrap())
            .collect();
        let hoop = ([-55.0, -55.0], [55.0, 55.0]);
        align_to_area(&mut p, &[0, 1], Arrange::AlignLeft, hoop);
        let b: Vec<_> = (0..2)
            .map(|i| p.objects[i].geometry.bounds().unwrap())
            .collect();
        assert!(
            (b[0].0[0].min(b[1].0[0]) + 55.0).abs() < 1e-9,
            "left edge on the hoop"
        );
        // Relative positions are kept.
        assert!(((b[1].0[0] - b[0].0[0]) - (before[1].0[0] - before[0].0[0])).abs() < 1e-9);
        align_to_area(&mut p, &[0], Arrange::AlignMiddle, hoop);
        let (lo, hi) = p.objects[0].geometry.bounds().unwrap();
        assert!(
            ((lo[1] + hi[1]) / 2.0).abs() < 1e-9,
            "a single object centers on the hoop"
        );
    }

    #[test]
    fn aligning_lines_objects_up_with_the_groups_box() {
        let rects = [
            (0.0, 0.0, 10.0, 10.0),
            (30.0, 20.0, 20.0, 4.0),
            (12.0, -6.0, 6.0, 6.0),
        ];
        for (how, check) in [
            (Arrange::AlignLeft, (0usize, 0.0)),
            (Arrange::AlignRight, (0, 50.0)),
            (Arrange::AlignTop, (1, -6.0)),
            (Arrange::AlignBottom, (1, 24.0)),
        ] {
            let mut p = boxes_at(&rects);
            arrange(&mut p, &[0, 1, 2], how);
            for i in 0..3 {
                let (lo, hi) = bounds_of(&p, i);
                let edge = match how {
                    Arrange::AlignLeft => lo[0],
                    Arrange::AlignRight => hi[0],
                    Arrange::AlignTop => lo[1],
                    _ => hi[1],
                };
                assert!((edge - check.1).abs() < 1e-9, "{how:?} object {i}: {edge}");
            }
        }
        // Centers: all share the group's center line, and sizes are unchanged.
        let mut p = boxes_at(&rects);
        arrange(&mut p, &[0, 1, 2], Arrange::AlignCenter);
        for i in 0..3 {
            let (lo, hi) = bounds_of(&p, i);
            assert!(((lo[0] + hi[0]) / 2.0 - 25.0).abs() < 1e-9);
        }
        assert_eq!(bounds_of(&p, 1).1[1] - bounds_of(&p, 1).0[1], 4.0);
        let mut p = boxes_at(&rects);
        arrange(&mut p, &[0, 1, 2], Arrange::AlignMiddle);
        for i in 0..3 {
            let (lo, hi) = bounds_of(&p, i);
            assert!(((lo[1] + hi[1]) / 2.0 - 9.0).abs() < 1e-9);
        }
    }

    #[test]
    fn distributing_makes_equal_gaps_and_keeps_the_ends() {
        // Widths 10, 4, 6 between x=0 and x=60: gaps (60-20)/2 = 20.
        let mut p = boxes_at(&[
            (0.0, 0.0, 10.0, 5.0),
            (50.0, 0.0, 6.0, 5.0),
            (12.0, 0.0, 4.0, 5.0),
        ]);
        arrange(&mut p, &[0, 1, 2], Arrange::DistributeH);
        let mut spans: Vec<_> = (0..3)
            .map(|i| bounds_of(&p, i))
            .map(|(l, h)| (l[0], h[0]))
            .collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(spans[0].0, 0.0, "the left end stays");
        assert!((spans[2].1 - 56.0).abs() < 1e-9, "the right end stays");
        let (g1, g2) = (spans[1].0 - spans[0].1, spans[2].0 - spans[1].1);
        assert!((g1 - g2).abs() < 1e-9 && g1 > 0.0, "gaps {g1} {g2}");
        // Vertical works the same way.
        let mut p = boxes_at(&[
            (0.0, 0.0, 5.0, 10.0),
            (0.0, 7.0, 5.0, 4.0),
            (0.0, 40.0, 5.0, 10.0),
        ]);
        arrange(&mut p, &[0, 1, 2], Arrange::DistributeV);
        let (a, b, c) = (bounds_of(&p, 0), bounds_of(&p, 1), bounds_of(&p, 2));
        assert!((b.0[1] - a.1[1] - (c.0[1] - b.1[1])).abs() < 1e-9);
    }

    #[test]
    fn arranging_needs_enough_objects() {
        let before = boxes_at(&[(0.0, 0.0, 5.0, 5.0), (20.0, 9.0, 5.0, 5.0)]);
        let mut p = before.clone();
        arrange(&mut p, &[0, 1], Arrange::DistributeH);
        assert_eq!(p, before, "two objects can't be distributed");
        arrange(&mut p, &[1], Arrange::AlignLeft);
        assert_eq!(p, before, "one object has nothing to align with");
        arrange(&mut p, &[0, 1, 9], Arrange::AlignLeft);
        assert_eq!(bounds_of(&p, 1).0[0], 0.0, "unknown indices are ignored");
    }

    #[test]
    fn points_snap_to_guides_before_the_grid() {
        let guides = [
            Guide {
                axis: GuideAxis::Vertical,
                mm: 12.3,
            },
            Guide {
                axis: GuideAxis::Horizontal,
                mm: -4.4,
            },
        ];
        // Within tolerance of the guides: they win over the 5 mm grid.
        assert_eq!(
            snap_point([12.0, -4.0], Some(5.0), &guides, 0.5),
            [12.3, -4.4]
        );
        // x is near its guide, y is not (so it rounds to the grid).
        assert_eq!(
            snap_point([12.0, 7.0], Some(5.0), &guides, 0.5),
            [12.3, 5.0]
        );
        // A vertical guide never affects y, nor a horizontal one x.
        assert_eq!(snap_point([-4.4, 12.3], None, &guides, 0.5), [-4.4, 12.3]);
        // No guides, no grid: unchanged.
        assert_eq!(snap_point([1.234, 5.678], None, &[], 1.0), [1.234, 5.678]);
    }

    #[test]
    fn finding_the_guide_under_a_point() {
        let guides = [
            Guide {
                axis: GuideAxis::Vertical,
                mm: 10.0,
            },
            Guide {
                axis: GuideAxis::Horizontal,
                mm: 10.2,
            },
        ];
        assert_eq!(guide_near(&guides, [10.1, 50.0], 0.3), Some(0));
        assert_eq!(guide_near(&guides, [50.0, 10.1], 0.3), Some(1));
        assert_eq!(
            guide_near(&guides, [10.1, 10.15], 0.3),
            Some(1),
            "the closer one"
        );
        assert_eq!(guide_near(&guides, [20.0, 20.0], 0.3), None);
    }

    #[test]
    fn moving_objects_to_a_slot() {
        // Move o1 down to the end.
        let mut p = numbered(4);
        assert_eq!(move_objects(&mut p, &[1], 4), vec![3]);
        assert_eq!(order(&p), ["o0", "o2", "o3", "o1"]);
        // Move o3 to the front.
        let mut p = numbered(4);
        assert_eq!(move_objects(&mut p, &[3], 0), vec![0]);
        assert_eq!(order(&p), ["o3", "o0", "o1", "o2"]);
        // Dropping into the gap just after itself or just before itself changes nothing.
        for slot in [1, 2] {
            let mut p = numbered(4);
            move_objects(&mut p, &[1], slot);
            assert_eq!(order(&p), ["o0", "o1", "o2", "o3"], "slot {slot}");
        }
    }

    #[test]
    fn moving_a_group_keeps_its_order_and_lands_together() {
        let mut p = numbered(6);
        // o0 and o4 (not adjacent) go before o3.
        assert_eq!(move_objects(&mut p, &[4, 0], 3), vec![2, 3]);
        assert_eq!(order(&p), ["o1", "o2", "o0", "o4", "o3", "o5"]);
        // Out-of-range indices and an empty set are ignored.
        let mut p = numbered(3);
        assert!(move_objects(&mut p, &[], 1).is_empty());
        assert_eq!(move_objects(&mut p, &[9], 1), Vec::<usize>::new());
        assert_eq!(order(&p), ["o0", "o1", "o2"]);
    }

    #[test]
    fn handles_per_shape() {
        assert_eq!(handles(&rect(0.0, 0.0, 10.0, 6.0)).len(), 8);
        let line = Geometry::Polyline {
            points: vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]],
            closed: false,
        };
        assert_eq!(handles(&line).len(), 3);
        let text = Geometry::Text {
            text: "Hi".into(),
            x: 0.0,
            y: 0.0,
            height_mm: 10.0,
            font: Default::default(),
            align: Default::default(),
            letter_spacing_mm: 0.0,
            angle_deg: 0.0,
            kerning: false,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        };
        let h = handles(&text);
        assert_eq!(h.len(), 4, "corners only");
        assert!(
            h.iter().all(
                |(handle, _)| matches!(handle, Handle::Edge { sx, sy } if *sx != 0 && *sy != 0)
            )
        );
        // The handle positions are the box corners.
        let pos = handles(&rect(2.0, 3.0, 10.0, 6.0));
        let find = |sx, sy| {
            pos.iter()
                .find(|(h, _)| *h == Handle::Edge { sx, sy })
                .unwrap()
                .1
        };
        assert_eq!(find(-1, -1), [2.0, 3.0]);
        assert_eq!(find(1, 1), [12.0, 9.0]);
        assert_eq!(find(1, 0), [12.0, 6.0]);
    }

    #[test]
    fn dragging_edges_resizes_a_rect() {
        let r = rect(0.0, 0.0, 10.0, 10.0);
        // Right edge only changes width.
        assert_eq!(
            apply_handle(&r, Handle::Edge { sx: 1, sy: 0 }, [15.0, 99.0]),
            rect(0.0, 0.0, 15.0, 10.0)
        );
        // Top-left corner moves the origin and shrinks the box, keeping the far corner fixed.
        assert_eq!(
            apply_handle(&r, Handle::Edge { sx: -1, sy: -1 }, [4.0, 6.0]),
            rect(4.0, 6.0, 6.0, 4.0)
        );
        // Can't be dragged past the opposite side: it stops at the minimum size.
        let squashed = apply_handle(&r, Handle::Edge { sx: 1, sy: 0 }, [-5.0, 0.0]);
        assert_eq!(squashed, rect(0.0, 0.0, MIN_SIZE, 10.0));
    }

    #[test]
    fn dragging_edges_resizes_an_ellipse() {
        let e = Geometry::Ellipse {
            cx: 0.0,
            cy: 0.0,
            rx: 5.0,
            ry: 3.0,
        };
        let g = apply_handle(&e, Handle::Edge { sx: 1, sy: 0 }, [15.0, 0.0]);
        assert_eq!(
            g,
            Geometry::Ellipse {
                cx: 5.0,
                cy: 0.0,
                rx: 10.0,
                ry: 3.0
            }
        );
    }

    #[test]
    fn dragging_a_text_corner_scales_it_about_the_opposite_corner() {
        let text = Geometry::Text {
            text: "Hi".into(),
            x: 0.0,
            y: 0.0,
            height_mm: 10.0,
            font: Default::default(),
            align: Default::default(),
            letter_spacing_mm: 1.0,
            angle_deg: 0.0,
            kerning: false,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        };
        let (lo, hi) = text.bounds().unwrap();
        // Drag the bottom-right corner so the box doubles in both directions.
        let to = [lo[0] + 2.0 * (hi[0] - lo[0]), lo[1] + 2.0 * (hi[1] - lo[1])];
        let g = apply_handle(&text, Handle::Edge { sx: 1, sy: 1 }, to);
        let Geometry::Text {
            height_mm,
            letter_spacing_mm,
            ..
        } = &g
        else {
            panic!()
        };
        assert!((height_mm - 20.0).abs() < 1e-6 && (letter_spacing_mm - 2.0).abs() < 1e-6);
        let (nlo, nhi) = g.bounds().unwrap();
        assert!(
            (nlo[0] - lo[0]).abs() < 1e-6 && (nlo[1] - lo[1]).abs() < 1e-6,
            "top-left stays put"
        );
        assert!(((nhi[0] - nlo[0]) - 2.0 * (hi[0] - lo[0])).abs() < 0.01);
    }

    #[test]
    fn dragging_a_polyline_point_moves_only_that_point() {
        let line = Geometry::Polyline {
            points: vec![[0.0, 0.0], [5.0, 5.0], [10.0, 0.0]],
            closed: false,
        };
        let g = apply_handle(&line, Handle::Point(1), [5.0, 9.0]);
        assert_eq!(
            g,
            Geometry::Polyline {
                points: vec![[0.0, 0.0], [5.0, 9.0], [10.0, 0.0]],
                closed: false
            }
        );
    }

    #[test]
    fn nearest_segment_finds_where_to_insert() {
        let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let (at, q, d) = nearest_segment(&pts, false, [4.0, 1.0]).unwrap();
        assert_eq!((at, q), (1, [4.0, 0.0]));
        assert!((d - 1.0).abs() < 1e-9);
        let (at, ..) = nearest_segment(&pts, false, [11.0, 6.0]).unwrap();
        assert_eq!(at, 2);
        // Closed: the segment back to the start can be chosen.
        let (at, ..) = nearest_segment(&pts, true, [4.0, 5.5]).unwrap();
        assert_eq!(at, 3);
        assert_eq!(nearest_segment(&pts[..1], false, [0.0, 0.0]), None);
    }

    #[test]
    fn new_objects_get_a_sensible_stitch() {
        let open = Geometry::Polyline {
            points: vec![[0.0, 0.0], [1.0, 1.0]],
            closed: false,
        };
        assert!(matches!(
            new_object(open, 1).stitch,
            StitchSpec::Running { .. }
        ));
        let rect = Geometry::Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        assert!(matches!(
            new_object(rect, 1).stitch,
            StitchSpec::Fill { .. }
        ));
    }
}
