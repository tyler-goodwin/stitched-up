//! Renderable views of a design: stitch paths for on-screen display and an SVG
//! rendering for eyeballing output without a machine.

use jef::{Design, Op, palette};
use std::fmt::Write;

/// A run of connected stitches in one thread, in millimetres (+y down).
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    /// Index into [`Design::threads`].
    pub thread: usize,
    pub points: Vec<[f64; 2]>,
}

/// Split a design into connected stitch paths. Jumps, trims and color changes end a
/// path; paths with a single point are dropped.
pub fn paths(design: &Design) -> Vec<Path> {
    let mm = |v: i32| v as f64 / 10.0;
    let mut out = Vec::new();
    let (mut thread, mut points) = (0usize, Vec::<[f64; 2]>::new());
    let mut flush = |points: &mut Vec<[f64; 2]>, thread: usize| {
        if points.len() > 1 {
            out.push(Path {
                thread,
                points: std::mem::take(points),
            });
        }
        points.clear();
    };
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } => points.push([mm(x), mm(y)]),
            Op::Jump { x, y } => {
                flush(&mut points, thread);
                // Start the next path at the jump target so the first stitch connects from there.
                points.push([mm(x), mm(y)]);
            }
            Op::Trim => flush(&mut points, thread),
            Op::ColorChange => {
                flush(&mut points, thread);
                thread += 1;
            }
        }
    }
    flush(&mut points, thread);
    out
}

/// Render stitches as colored polylines (1 unit = 1 mm). Jumps are not drawn.
pub fn svg(design: &Design) -> String {
    let Some((min_x, min_y, max_x, max_y)) = design.bounds() else {
        return String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
    };
    let mm = |v: i32| v as f64 / 10.0;
    let margin = 3.0;
    let (x0, y0) = (mm(min_x) - margin, mm(min_y) - margin);
    let (w, h) = (
        mm(max_x - min_x) + 2.0 * margin,
        mm(max_y - min_y) + 2.0 * margin,
    );

    let mut out = String::new();
    let _ = write!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x0} {y0} {w} {h}\" width=\"{}\" height=\"{}\">\n<rect x=\"{x0}\" y=\"{y0}\" width=\"{w}\" height=\"{h}\" fill=\"#f4f1ea\"/>\n",
        (w * 6.0).round(),
        (h * 6.0).round()
    );
    for path in paths(design) {
        let rgb = design
            .threads
            .get(path.thread)
            .and_then(|&t| palette::color(t))
            .map_or(0, |c| c.rgb);
        let mut d = String::new();
        for (i, p) in path.points.iter().enumerate() {
            let _ = write!(d, "{}{} {} ", if i == 0 { 'M' } else { 'L' }, p[0], p[1]);
        }
        let _ = writeln!(
            out,
            "<path d=\"{d}\" stroke=\"#{rgb:06x}\" stroke-width=\"0.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/>"
        );
    }
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_on_jumps_and_color_changes() {
        let d = Design {
            threads: vec![1, 2],
            ops: vec![
                Op::Jump { x: 0, y: 0 },
                Op::Stitch { x: 0, y: 0 },
                Op::Stitch { x: 10, y: 0 },
                Op::Jump { x: 50, y: 0 },
                Op::Stitch { x: 50, y: 0 },
                Op::Stitch { x: 60, y: 10 },
                Op::ColorChange,
                Op::Jump { x: 0, y: 20 },
                Op::Stitch { x: 0, y: 20 },
                Op::Stitch { x: 10, y: 20 },
            ],
        };
        let p = paths(&d);
        assert_eq!(p.len(), 3);
        assert_eq!(p.iter().map(|p| p.thread).collect::<Vec<_>>(), [0, 0, 1]);
        assert_eq!(p[1].points, vec![[5.0, 0.0], [5.0, 0.0], [6.0, 1.0]]);
    }
}
