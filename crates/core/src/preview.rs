//! A quick SVG rendering of a design, for eyeballing output without a machine.

use jef::{Design, Op, palette};
use std::fmt::Write;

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

    let color_of = |thread: usize| {
        let rgb = design
            .threads
            .get(thread)
            .and_then(|&t| palette::color(t))
            .map_or(0, |c| c.rgb);
        format!("#{rgb:06x}")
    };
    let flush = |out: &mut String, d: &mut String, thread: usize| {
        if !d.is_empty() {
            let _ = writeln!(
                out,
                "<path d=\"{d}\" stroke=\"{}\" stroke-width=\"0.25\" stroke-linecap=\"round\" stroke-linejoin=\"round\" fill=\"none\"/>",
                color_of(thread)
            );
            d.clear();
        }
    };

    let (mut thread, mut d) = (0usize, String::new());
    for op in &design.ops {
        match *op {
            Op::Stitch { x, y } => {
                let cmd = if d.is_empty() { 'M' } else { 'L' };
                let _ = write!(d, "{cmd}{} {} ", mm(x), mm(y));
            }
            Op::Jump { x, y } => {
                flush(&mut out, &mut d, thread);
                // Start the next path at the jump target so the first stitch connects from there.
                let _ = write!(d, "M{} {} ", mm(x), mm(y));
            }
            Op::Trim => flush(&mut out, &mut d, thread),
            Op::ColorChange => {
                flush(&mut out, &mut d, thread);
                thread += 1;
            }
        }
    }
    flush(&mut out, &mut d, thread);
    out.push_str("</svg>\n");
    out
}
