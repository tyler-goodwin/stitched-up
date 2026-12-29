//! Thread saving: cut the part of a fill that a later fill will cover.
//!
//! Objects sew in order, so a fill that sits under another fill would be stitched in full and
//! then hidden. With `settings.knockout`, each fill is clipped by the union of the fills sewn
//! after it. The covering regions are first shrunk by `settings.knockout_overlap_mm`, so the lower
//! fill runs a little way under the top one and fabric cannot show through at the seam when the
//! thread pulls.
//!
//! Dense fills and satin columns cover (a running stitch is too thin to save anything), and only
//! fills are cut. Borders and outlines are not cut; they trace the full original edge.

use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{OutlineStyle, StrokeStyle};

type Pt = [f64; 2];
/// Shapes: each is an outer contour followed by its holes.
type Shapes = Vec<Vec<Vec<Pt>>>;

/// Rings smaller than this (mm squared) are numerical slivers and are dropped.
const MIN_AREA_MM2: f64 = 0.05;

/// The area enclosed by `rings` under the even-odd rule, as clean shapes.
pub fn region(rings: &[Vec<Pt>]) -> Shapes {
    let contours: Vec<Vec<Pt>> = rings.iter().filter(|r| r.len() >= 3).cloned().collect();
    if contours.is_empty() {
        return Vec::new();
    }
    contours.simplify_shape(FillRule::EvenOdd)
}

/// The union of `rings` under the nonzero winding rule, as rings to be filled even-odd: overlapping
/// rings of the same direction merge, rings of the opposite direction inside them are holes.
pub fn union_nonzero(rings: &[Vec<Pt>]) -> Vec<Vec<Pt>> {
    let contours: Vec<Vec<Pt>> = rings.iter().filter(|r| r.len() >= 3).cloned().collect();
    if contours.is_empty() {
        return Vec::new();
    }
    flatten(&contours.simplify_shape(FillRule::NonZero))
}

/// The area within `width / 2` mm of any of `paths` (each closed back to its start if its flag
/// is set).
pub fn bands(paths: &[(&[Pt], bool)], width: f64) -> Shapes {
    if !(width > 0.0) {
        return Vec::new();
    }
    let each: Vec<Shapes> = paths
        .iter()
        .filter(|(p, _)| p.len() >= 2)
        .map(|(p, closed)| p.to_vec().stroke(StrokeStyle::new(width), *closed))
        .collect();
    union_all(&each.iter().collect::<Vec<_>>())
}

/// `shapes` pulled in by `by` mm on every side (a no-op for `by <= 0`).
pub fn shrink(shapes: &Shapes, by: f64) -> Shapes {
    if by <= 0.0 || shapes.is_empty() {
        return shapes.clone();
    }
    shapes.outline(&OutlineStyle::new(-by))
}

/// `shapes` grown by `by` mm on every side, or pulled in if it is negative.
pub fn offset(shapes: &Shapes, by: f64) -> Shapes {
    if by == 0.0 || shapes.is_empty() {
        return shapes.clone();
    }
    shapes.outline(&OutlineStyle::new(by))
}

/// The part of `rings` (filled even-odd) inside the rectangle `[lo, hi]`.
pub fn clip_box(rings: &[Vec<Pt>], lo: Pt, hi: Pt) -> Vec<Vec<Pt>> {
    let region = region(rings);
    if region.is_empty() {
        return Vec::new();
    }
    let clip: Shapes = vec![vec![vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]]]];
    flatten(&region.overlay(&clip, OverlayRule::Intersect, FillRule::NonZero))
}

/// Concentric inward offsets of `rings`: the first `by / 2` inside the outline and each further
/// one `by` deeper, until nothing is left. Each level is a list of closed rings (outer
/// contours and holes).
pub fn insets(rings: &[Vec<Pt>], by: f64) -> Vec<Vec<Vec<Pt>>> {
    let base = region(rings);
    let mut levels = Vec::new();
    while levels.len() < 2000 {
        // Each level comes from the original outline: offsetting the previous level instead
        // would add vertices at every step.
        let mut flat = flatten(&shrink(&base, by * (levels.len() as f64 + 0.5)));
        for r in &mut flat {
            r.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.02);
        }
        flat.retain(|r| r.len() >= 3);
        if flat.is_empty() {
            break;
        }
        levels.push(flat);
    }
    levels
}

/// The area of `a` (even-odd) combined with that of `b`, as rings to be filled even-odd.
pub fn combine(a: &[Vec<Pt>], b: &[Vec<Pt>], how: Combine) -> Vec<Vec<Pt>> {
    let (a, b) = (region(a), region(b));
    let rule = match how {
        Combine::Both => OverlayRule::Intersect,
        Combine::Either => OverlayRule::Union,
        Combine::Without => OverlayRule::Difference,
    };
    flatten(&a.overlay(&b, rule, FillRule::NonZero))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combine {
    /// Where both are.
    Both,
    /// Where either is.
    Either,
    /// Where the first is and the second is not.
    Without,
}

fn union_all(regions: &[&Shapes]) -> Shapes {
    let mut acc: Shapes = Vec::new();
    for r in regions {
        acc = if acc.is_empty() {
            (*r).clone()
        } else {
            acc.overlay(*r, OverlayRule::Union, FillRule::NonZero)
        };
    }
    acc
}

fn signed_area(r: &[Pt]) -> f64 {
    let n = r.len();
    (0..n)
        .map(|i| r[i][0] * r[(i + 1) % n][1] - r[(i + 1) % n][0] * r[i][1])
        .sum::<f64>()
        / 2.0
}

/// What is left of `subject` once `covers` are removed, as rings to be filled even-odd (outer
/// contours and holes together). Empty when nothing is left.
pub fn visible(subject: &Shapes, covers: &[&Shapes]) -> Vec<Vec<Pt>> {
    if covers.is_empty() {
        return flatten(subject);
    }
    let cover = union_all(covers);
    if cover.is_empty() {
        return flatten(subject);
    }
    flatten(&subject.overlay(&cover, OverlayRule::Difference, FillRule::NonZero))
}

/// Every ring (outer contours and holes) of `shapes`, to be filled even-odd.
pub fn rings_of(shapes: &Shapes) -> Vec<Vec<Pt>> {
    flatten(shapes)
}

fn flatten(shapes: &Shapes) -> Vec<Vec<Pt>> {
    shapes
        .iter()
        .flatten()
        .filter(|r| r.len() >= 3 && signed_area(r).abs() >= MIN_AREA_MM2)
        .cloned()
        .collect()
}

pub fn bbox(rings: &[Vec<Pt>]) -> Option<(Pt, Pt)> {
    let mut it = rings.iter().flatten();
    let first = *it.next()?;
    Some(it.fold((first, first), |(lo, hi), p| {
        (
            [lo[0].min(p[0]), lo[1].min(p[1])],
            [hi[0].max(p[0]), hi[1].max(p[1])],
        )
    }))
}

pub fn boxes_overlap(a: (Pt, Pt), b: (Pt, Pt)) -> bool {
    a.0[0] <= b.1[0] && a.1[0] >= b.0[0] && a.0[1] <= b.1[1] && a.1[1] >= b.0[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Vec<Pt> {
        vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s]]
    }

    fn area(rings: &[Vec<Pt>]) -> f64 {
        // The overlay engine winds outer contours counterclockwise and holes clockwise, so the
        // signed areas add up to the filled area.
        rings.iter().map(|r| signed_area(r)).sum::<f64>().abs()
    }

    #[test]
    fn a_covered_corner_is_removed() {
        let subject = region(&[square(0.0, 0.0, 10.0)]);
        let cover = region(&[square(5.0, 5.0, 10.0)]);
        let left = visible(&subject, &[&cover]);
        assert!((area(&left) - 75.0).abs() < 1e-6, "{}", area(&left));
    }

    #[test]
    fn nothing_is_left_when_fully_covered_and_everything_when_disjoint() {
        let subject = region(&[square(0.0, 0.0, 10.0)]);
        let big = region(&[square(-1.0, -1.0, 12.0)]);
        assert!(visible(&subject, &[&big]).is_empty());
        let far = region(&[square(50.0, 50.0, 5.0)]);
        assert!((area(&visible(&subject, &[&far])) - 100.0).abs() < 1e-6);
        assert!((area(&visible(&subject, &[])) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn two_overlapping_covers_do_not_cancel_each_other() {
        // Even-odd would make a hole where the covers overlap; a union must not.
        let subject = region(&[square(0.0, 0.0, 20.0)]);
        let a = region(&[square(2.0, 2.0, 10.0)]);
        let b = region(&[square(6.0, 6.0, 10.0)]);
        let left = visible(&subject, &[&a, &b]);
        // Covered: 100 + 100 - 36 (overlap 6x6) = 164, so 400 - 164 = 236 is left.
        assert!((area(&left) - 236.0).abs() < 1e-6, "{}", area(&left));
    }

    #[test]
    fn a_covering_hole_leaves_the_part_under_the_hole_visible() {
        let subject = region(&[square(0.0, 0.0, 30.0)]);
        // A ring-shaped cover: the middle 10x10 is open.
        let cover = region(&[square(5.0, 5.0, 20.0), square(10.0, 10.0, 10.0)]);
        let left = visible(&subject, &[&cover]);
        // 900 - (400 - 100) = 600.
        assert!((area(&left) - 600.0).abs() < 1e-6, "{}", area(&left));
    }

    #[test]
    fn shrinking_a_cover_leaves_an_overlap_margin_visible() {
        let subject = region(&[square(0.0, 0.0, 10.0)]);
        let cover = region(&[square(0.0, 0.0, 10.0)]);
        // Shrunk by 0.5 on each side: a 9x9 cover, so a 0.5 mm frame of the subject remains.
        let left = visible(&subject, &[&shrink(&cover, 0.5)]);
        assert!(
            (area(&left) - (100.0 - 81.0)).abs() < 1e-3,
            "{}",
            area(&left)
        );
        assert!(!left.is_empty());
        // No shrink: everything is hidden.
        assert!(visible(&subject, &[&shrink(&cover, 0.0)]).is_empty());
    }

    #[test]
    fn boxes() {
        let a = bbox(&[square(0.0, 0.0, 5.0)]).unwrap();
        assert!(boxes_overlap(a, bbox(&[square(4.0, 4.0, 5.0)]).unwrap()));
        assert!(!boxes_overlap(a, bbox(&[square(6.0, 0.0, 5.0)]).unwrap()));
        assert!(bbox(&[]).is_none());
    }
}
