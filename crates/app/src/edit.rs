//! Editing helpers that don't depend on the UI: hit testing and object creation.

use stitched_up_core::model::{ColorSpec, Geometry, Guide, GuideAxis, Object, Project, StitchSpec};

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

/// The topmost (last-sewn) object under `p`. Filled shapes are hit anywhere inside;
/// everything is hit within `tol` mm of its outline (plus half the width of a satin).
pub fn hit(project: &Project, p: [f64; 2], tol: f64) -> Option<usize> {
    project
        .objects
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, obj)| {
            let reach = tol
                + match obj.stitch {
                    StitchSpec::Satin { width_mm, .. } => width_mm / 2.0,
                    _ => 0.0,
                };
            let filled = matches!(obj.stitch, StitchSpec::Fill { .. });
            if let Geometry::Compound { rings } = &obj.geometry {
                // Holes are not hit: even-odd over all the outlines.
                let on_outline = rings.iter().any(|r| dist_to_polyline(p, r, true) <= reach);
                let in_fill = filled && point_in_rings(p, rings);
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
    /// A polyline vertex.
    Point(usize),
    /// A side or corner of the bounding box. `sx`/`sy` say which sides move: -1 left/top,
    /// 1 right/bottom, 0 neither (so `(1, 0)` is the right edge and `(-1, -1)` the top-left corner).
    Edge { sx: i8, sy: i8 },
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
        Geometry::Text { .. } | Geometry::Compound { .. } => g.bounds(),
        Geometry::Polyline { .. } => None,
    }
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
                Geometry::Polyline { .. } => {}
            }
        }
    }
    g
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
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg: 0.0,
        stitch_length_mm: 3.5,
        underlay: false,
        outline: false,
    }
}

pub fn default_running() -> StitchSpec {
    StitchSpec::Running { length_mm: 2.5 }
}

pub fn default_satin() -> StitchSpec {
    StitchSpec::Satin {
        width_mm: 3.0,
        density_mm: 0.4,
        underlay: false,
    }
}

/// A new object with sensible stitch settings for its shape (open polylines can't be filled).
pub fn new_object(geometry: Geometry, jef_color: u8) -> Object {
    let stitch = match geometry {
        Geometry::Polyline { closed: false, .. } => default_running(),
        _ => default_fill(),
    };
    Object {
        id: None,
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
        Geometry::Text { .. } => unreachable!("handled above"),
    };
    let stitch = match obj.stitch {
        StitchSpec::Running { .. } => "running",
        StitchSpec::Satin { .. } => "satin",
        StitchSpec::Fill { .. } => "fill",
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
