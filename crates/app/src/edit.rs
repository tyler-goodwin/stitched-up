//! Editing helpers that don't depend on the UI: hit testing and object creation.

use stitched_up_core::model::{ColorSpec, Geometry, Object, Project, StitchSpec};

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

/// The topmost (last-sewn) object under `p`. Filled shapes are hit anywhere inside;
/// everything is hit within `tol` mm of its outline (plus half the width of a satin).
pub fn hit(project: &Project, p: [f64; 2], tol: f64) -> Option<usize> {
    project
        .objects
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, obj)| {
            let (pts, closed) = obj.geometry.to_points();
            let reach = tol
                + match obj.stitch {
                    StitchSpec::Satin { width_mm, .. } => width_mm / 2.0,
                    _ => 0.0,
                };
            let on_outline = dist_to_polyline(p, &pts, closed) <= reach;
            let in_fill =
                matches!(obj.stitch, StitchSpec::Fill { .. }) && point_in_polygon(p, &pts);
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

pub fn default_fill() -> StitchSpec {
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg: 0.0,
        stitch_length_mm: 3.5,
    }
}

pub fn default_running() -> StitchSpec {
    StitchSpec::Running { length_mm: 2.5 }
}

pub fn default_satin() -> StitchSpec {
    StitchSpec::Satin {
        width_mm: 3.0,
        density_mm: 0.4,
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
