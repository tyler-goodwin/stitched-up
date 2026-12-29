//! Import vector artwork from SVG into project objects.
//!
//! Supported: `<path>` (all commands, including arcs), `<rect>` (with rounded corners),
//! `<circle>`, `<ellipse>`, `<line>`, `<polyline>`, `<polygon>`, `<text>`, nested `<g>`,
//! `transform`s, the `viewBox` and physical units, `fill`/`stroke`/`stroke-width` (as attributes or
//! in a `style`, or a `<style>` sheet with simple selectors), hex/rgb()/named colors,
//! `display:none`, `fill-rule`, `stroke-dasharray`, `clip-path`, `mask`, and `<use>` of local ids.
//!
//! Curved lines stay curves. A filled shape with several subpaths becomes one shape, so holes stay
//! open (the `nonzero` rule, the SVG default, merges overlapping subpaths first). Fills become fill
//! stitches; strokes become running stitches, or satin when the stroke is wide; dashed strokes
//! become a separate stitch line per dash. Text stays editable text in a bundled font.
//!
//! What thread can't do is approximated: see-through colors are faded towards white, a linear
//! gradient becomes two threads that thin out into each other, and a radial one rings of color.
//!
//! Not supported (most are reported as warnings): images, patterns, filters, line joins and caps,
//! and CSS beyond tag, `.class` and `#id` selectors (comma lists and compounds like `path.a` work).

use crate::error::Error;
use crate::knockout::{self, Combine};
use crate::model::{ColorSpec, CurvePath, Geometry, Node as CurveNode, Object, StitchSpec, cubic};
use crate::text::{Align, Font};
use roxmltree::{Document, Node};
use std::collections::HashMap;

type Pt = [f64; 2];

/// Millimetres per CSS pixel (96 per inch).
const MM_PER_PX: f64 = 25.4 / 96.0;
/// Curves are flattened into segments about this long.
const FLATTEN_MM: f64 = 0.35;
/// Strokes at least this wide (mm) become satin; thinner ones a running stitch.
const SATIN_MIN_MM: f64 = 1.0;
/// Satin columns are limited to this width.
const SATIN_MAX_MM: f64 = 7.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct SvgOptions {
    /// Scale the artwork down (never up) to fit inside a box this size, in mm.
    pub fit_within: Option<[f64; 2]>,
}

#[derive(Debug)]
pub struct SvgImport {
    pub objects: Vec<Object>,
    /// Things in the file that could not be imported faithfully.
    pub warnings: Vec<String>,
}

// ---- affine transforms -------------------------------------------------------------------

/// `[a b c d e f]`: x' = a x + c y + e, y' = b x + d y + f.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine([f64; 6]);

impl Affine {
    const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn apply(&self, p: Pt) -> Pt {
        let m = &self.0;
        [
            m[0] * p[0] + m[2] * p[1] + m[4],
            m[1] * p[0] + m[3] * p[1] + m[5],
        ]
    }

    /// `self` after `other` (apply `other` first).
    fn then_after(&self, other: &Affine) -> Affine {
        let (a, b) = (&self.0, &other.0);
        Affine([
            a[0] * b[0] + a[2] * b[1],
            a[1] * b[0] + a[3] * b[1],
            a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3],
            a[0] * b[4] + a[2] * b[5] + a[4],
            a[1] * b[4] + a[3] * b[5] + a[5],
        ])
    }

    /// Uniform-ish scale factor: the square root of the area scale.
    fn scale(&self) -> f64 {
        (self.0[0] * self.0[3] - self.0[1] * self.0[2]).abs().sqrt()
    }

    /// True if this maps axis-aligned boxes to axis-aligned boxes (no rotation or skew).
    fn is_axis_aligned(&self) -> bool {
        self.0[1].abs() < 1e-9 && self.0[2].abs() < 1e-9
    }
}

/// Parse a `transform` attribute value. Unknown or malformed pieces are skipped.
fn parse_transform(s: &str) -> Affine {
    let mut total = Affine::IDENTITY;
    let mut rest = s.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().trim_start_matches(',').trim();
        let Some(close) = rest[open..].find(')') else {
            break;
        };
        let args: Vec<f64> = Numbers::new(&rest[open + 1..open + close]).collect();
        rest = &rest[open + close + 1..];
        let m = match (name, args.as_slice()) {
            ("matrix", &[a, b, c, d, e, f]) => Affine([a, b, c, d, e, f]),
            ("translate", &[x]) => Affine([1.0, 0.0, 0.0, 1.0, x, 0.0]),
            ("translate", &[x, y]) => Affine([1.0, 0.0, 0.0, 1.0, x, y]),
            ("scale", &[s]) => Affine([s, 0.0, 0.0, s, 0.0, 0.0]),
            ("scale", &[sx, sy]) => Affine([sx, 0.0, 0.0, sy, 0.0, 0.0]),
            ("rotate", &[a]) => rotation(a, 0.0, 0.0),
            ("rotate", &[a, cx, cy]) => rotation(a, cx, cy),
            ("skewX", &[a]) => Affine([1.0, 0.0, a.to_radians().tan(), 1.0, 0.0, 0.0]),
            ("skewY", &[a]) => Affine([1.0, a.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => continue,
        };
        total = total.then_after(&m);
    }
    total
}

fn rotation(deg: f64, cx: f64, cy: f64) -> Affine {
    let (s, c) = deg.to_radians().sin_cos();
    Affine([c, s, -s, c, cx - c * cx + s * cy, cy - s * cx - c * cy])
}

// ---- number scanning ---------------------------------------------------------------------

/// Scans numbers from SVG list syntax ("1,2 3.5.5-4e2"): separators are whitespace and commas,
/// and a number ends where the next sign or second decimal point begins.
struct Numbers<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Numbers<'a> {
    fn new(s: &'a str) -> Self {
        Numbers {
            s: s.as_bytes(),
            i: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',')
        {
            self.i += 1;
        }
    }

    /// The next byte without consuming it (after separators).
    fn peek(&mut self) -> Option<u8> {
        self.skip_sep();
        self.s.get(self.i).copied()
    }

    fn number(&mut self) -> Option<f64> {
        self.skip_sep();
        let start = self.i;
        let mut j = self.i;
        if matches!(self.s.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let mut digits = 0;
        while matches!(self.s.get(j), Some(b'0'..=b'9')) {
            j += 1;
            digits += 1;
        }
        if self.s.get(j) == Some(&b'.') {
            j += 1;
            while matches!(self.s.get(j), Some(b'0'..=b'9')) {
                j += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return None;
        }
        if matches!(self.s.get(j), Some(b'e' | b'E')) {
            let mut k = j + 1;
            if matches!(self.s.get(k), Some(b'+' | b'-')) {
                k += 1;
            }
            if matches!(self.s.get(k), Some(b'0'..=b'9')) {
                while matches!(self.s.get(k), Some(b'0'..=b'9')) {
                    k += 1;
                }
                j = k;
            }
        }
        self.i = j;
        std::str::from_utf8(&self.s[start..j]).ok()?.parse().ok()
    }

    /// An arc flag: a single `0` or `1`, which may be packed against the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip_sep();
        match self.s.get(self.i) {
            Some(b'0') => {
                self.i += 1;
                Some(false)
            }
            Some(b'1') => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }
}

impl Iterator for Numbers<'_> {
    type Item = f64;
    fn next(&mut self) -> Option<f64> {
        self.number()
    }
}

// ---- path flattening ---------------------------------------------------------------------

/// One flattened subpath, in user space after `ctm`, i.e. in mm.
#[derive(Default)]
struct Sub {
    pts: Vec<Pt>,
    closed: bool,
    /// The same line as curve nodes.
    nodes: Vec<CurveNode>,
    /// Whether any part of it is curved.
    curved: bool,
}

impl Sub {
    fn line_to(&mut self, p: Pt) {
        self.pts.push(p);
        self.nodes.push(CurveNode::corner(p));
    }

    fn curve_to(&mut self, c1: Pt, c2: Pt, end: Pt) {
        let Some(last) = self.nodes.last_mut() else {
            return;
        };
        last.handle_out = Some(c1);
        let p = [last.at, c1, c2, end];
        self.nodes.push(CurveNode {
            at: end,
            handle_in: Some(c2),
            handle_out: None,
        });
        self.curved = true;
        let length = dist(p[0], c1) + dist(c1, c2) + dist(c2, end);
        let n = ((length / FLATTEN_MM).ceil() as usize).clamp(2, 400);
        for k in 1..=n {
            self.pts.push(cubic(p, k as f64 / n as f64));
        }
    }
}

fn dist(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Flatten path data. Control points are mapped through `ctm` first (Béziers are affine
/// invariant), so the output is in mm and the segment length is measured in mm.
fn flatten_path(d: &str, ctm: &Affine, warnings: &mut Vec<String>) -> Vec<Sub> {
    let mut subs: Vec<Sub> = Vec::new();
    let mut pen = Sub::default();
    let mut nums = Numbers::new(d);
    // Current point, subpath start, last cubic/quad control point (all in user space).
    let (mut cur, mut start) = ([0.0, 0.0], [0.0, 0.0]);
    let mut last_ctrl: Option<(Pt, bool)> = None; // (control point, was_cubic)
    let mut cmd = b' ';
    let to = |p: Pt| ctm.apply(p);

    macro_rules! finish {
        ($closed:expr) => {
            if !pen.pts.is_empty() {
                pen.closed = $closed;
                subs.push(std::mem::take(&mut pen));
            }
        };
    }

    loop {
        // Read the next command letter, or repeat the previous one with fresh arguments.
        match nums.peek() {
            None => break,
            Some(c) if c.is_ascii_alphabetic() => {
                cmd = c;
                nums.i += 1;
            }
            Some(_) => {
                if cmd == b' ' {
                    warnings.push("path data does not start with a command".into());
                    break;
                }
                // A moveto followed by more pairs continues as lineto.
                if cmd == b'M' {
                    cmd = b'L';
                } else if cmd == b'm' {
                    cmd = b'l';
                }
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { cur } else { [0.0, 0.0] };
        let pair = |nums: &mut Numbers| -> Option<Pt> {
            let x = nums.number()?;
            let y = nums.number()?;
            Some([base[0] + x, base[1] + y])
        };
        match cmd.to_ascii_uppercase() {
            b'Z' => {
                // Drawing may continue from the start point without a new moveto.
                finish!(true);
                cur = start;
                last_ctrl = None;
            }
            b'M' => {
                let Some(p) = pair(&mut nums) else { break };
                finish!(false);
                (cur, start) = (p, p);
                pen.line_to(to(p));
                last_ctrl = None;
            }
            b'L' | b'H' | b'V' => {
                let p = match cmd.to_ascii_uppercase() {
                    b'L' => pair(&mut nums),
                    b'H' => nums
                        .number()
                        .map(|x| [if rel { cur[0] + x } else { x }, cur[1]]),
                    _ => nums
                        .number()
                        .map(|y| [cur[0], if rel { cur[1] + y } else { y }]),
                };
                let Some(p) = p else { break };
                if pen.pts.is_empty() {
                    pen.line_to(to(cur));
                }
                pen.line_to(to(p));
                cur = p;
                last_ctrl = None;
            }
            b'C' | b'S' | b'Q' | b'T' => {
                let upper = cmd.to_ascii_uppercase();
                let is_cubic = upper == b'C' || upper == b'S';
                // Control points in user space.
                let (c1, c2, end);
                match upper {
                    b'C' => {
                        let (Some(a), Some(b), Some(e)) =
                            (pair(&mut nums), pair(&mut nums), pair(&mut nums))
                        else {
                            break;
                        };
                        (c1, c2, end) = (a, b, e);
                    }
                    b'S' => {
                        let (Some(b), Some(e)) = (pair(&mut nums), pair(&mut nums)) else {
                            break;
                        };
                        let a = match last_ctrl {
                            Some((c, true)) => [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]],
                            _ => cur,
                        };
                        (c1, c2, end) = (a, b, e);
                    }
                    b'Q' => {
                        let (Some(q), Some(e)) = (pair(&mut nums), pair(&mut nums)) else {
                            break;
                        };
                        // Elevate the quadratic to a cubic.
                        c1 = [
                            cur[0] + 2.0 / 3.0 * (q[0] - cur[0]),
                            cur[1] + 2.0 / 3.0 * (q[1] - cur[1]),
                        ];
                        c2 = [
                            e[0] + 2.0 / 3.0 * (q[0] - e[0]),
                            e[1] + 2.0 / 3.0 * (q[1] - e[1]),
                        ];
                        end = e;
                        last_ctrl = Some((q, false));
                    }
                    _ => {
                        let Some(e) = pair(&mut nums) else { break };
                        let q = match last_ctrl {
                            Some((c, false)) => [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]],
                            _ => cur,
                        };
                        c1 = [
                            cur[0] + 2.0 / 3.0 * (q[0] - cur[0]),
                            cur[1] + 2.0 / 3.0 * (q[1] - cur[1]),
                        ];
                        c2 = [
                            e[0] + 2.0 / 3.0 * (q[0] - e[0]),
                            e[1] + 2.0 / 3.0 * (q[1] - e[1]),
                        ];
                        end = e;
                        last_ctrl = Some((q, false));
                    }
                }
                if is_cubic {
                    last_ctrl = Some((c2, true));
                }
                if pen.pts.is_empty() {
                    pen.line_to(to(cur));
                }
                pen.curve_to(to(c1), to(c2), to(end));
                cur = end;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (nums.number(), nums.number(), nums.number())
                else {
                    break;
                };
                let (Some(large), Some(sweep)) = (nums.flag(), nums.flag()) else {
                    break;
                };
                let Some(e) = pair(&mut nums) else { break };
                if pen.pts.is_empty() {
                    pen.line_to(to(cur));
                }
                let arcs = arc_curves(cur, e, rx.abs(), ry.abs(), rot, large, sweep);
                if arcs.is_empty() && cur != e {
                    pen.line_to(to(e));
                }
                for [c1, c2, end] in arcs {
                    pen.curve_to(to(c1), to(c2), to(end));
                }
                cur = e;
                last_ctrl = None;
            }
            other => {
                warnings.push(format!("unknown path command '{}'", other as char));
                break;
            }
        }
    }
    finish!(false);
    subs
}

/// An SVG elliptical arc from `p0` to `p1` (endpoint parameterization, SVG 1.1 appendix F.6.5) as
/// cubic curves, each the two control points and the end. Empty if the arc is really a straight
/// line.
fn arc_curves(
    p0: Pt,
    p1: Pt,
    mut rx: f64,
    mut ry: f64,
    rot_deg: f64,
    large: bool,
    sweep: bool,
) -> Vec<[Pt; 3]> {
    if p0 == p1 || rx < 1e-9 || ry < 1e-9 {
        return Vec::new();
    }
    let (sin_r, cos_r) = rot_deg.to_radians().sin_cos();
    let (dx, dy) = ((p0[0] - p1[0]) / 2.0, (p0[1] - p1[1]) / 2.0);
    let (x1p, y1p) = (cos_r * dx + sin_r * dy, -sin_r * dx + cos_r * dy);
    // Scale the radii up if they can't span the endpoints.
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p;
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let mut coef = if den.abs() < 1e-18 {
        0.0
    } else {
        (num / den).max(0.0).sqrt()
    };
    if large == sweep {
        coef = -coef;
    }
    let (cxp, cyp) = (coef * rx * y1p / ry, -coef * ry * x1p / rx);
    let (cx, cy) = (
        cos_r * cxp - sin_r * cyp + (p0[0] + p1[0]) / 2.0,
        sin_r * cxp + cos_r * cyp + (p0[1] + p1[1]) / 2.0,
    );
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let dot = ux * vx + uy * vy;
        let len = (ux.hypot(uy) * vx.hypot(vy)).max(1e-18);
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f64::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f64::consts::TAU;
    }
    // A quarter turn or less per curve keeps the error under 0.03% of the radius.
    let n = (dtheta.abs() / std::f64::consts::FRAC_PI_2 - 1e-9)
        .ceil()
        .max(1.0);
    let step = dtheta / n;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let turn = |x: f64, y: f64| [cos_r * x - sin_r * y, sin_r * x + cos_r * y];
    // The point at an angle, and how fast it moves there.
    let at = |t: f64| {
        let (p, v) = (
            turn(rx * t.cos(), ry * t.sin()),
            turn(-rx * t.sin(), ry * t.cos()),
        );
        ([p[0] + cx, p[1] + cy], v)
    };
    let mut out: Vec<[Pt; 3]> = (0..n as usize)
        .map(|i| {
            let (a, va) = at(theta1 + step * i as f64);
            let (b, vb) = at(theta1 + step * (i + 1) as f64);
            [
                [a[0] + va[0] * k, a[1] + va[1] * k],
                [b[0] - vb[0] * k, b[1] - vb[1] * k],
                b,
            ]
        })
        .collect();
    if let Some(last) = out.last_mut() {
        last[2] = p1; // land exactly on the endpoint
    }
    out
}

// ---- styles and colors -------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Style {
    fill: Option<String>,
    /// The id of the gradient that fills, if it has several colors (`fill` is then its first).
    gradient: Option<String>,
    stroke: Option<String>,
    /// How much of the fill and stroke colors show, and how much of both (`opacity`).
    fill_alpha: f64,
    stroke_alpha: f64,
    opacity: f64,
    font_size: f64,
    bold: bool,
    serif: bool,
    anchor: Align,
    stroke_width: f64,
    /// `fill-rule`: nonzero (the default) or even-odd.
    nonzero: bool,
    /// `stroke-dasharray` in user units (already doubled up to an even count), empty for solid.
    dash: Vec<f64>,
    dash_offset: f64,
}

impl Default for Style {
    fn default() -> Self {
        // SVG defaults: black fill, no stroke, 1 unit wide, nonzero rule, solid.
        Style {
            fill: Some("#000000".into()),
            gradient: None,
            stroke: None,
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            opacity: 1.0,
            font_size: 16.0,
            bold: false,
            serif: false,
            anchor: Align::Left,
            stroke_width: 1.0,
            nonzero: true,
            dash: Vec::new(),
            dash_offset: 0.0,
        }
    }
}

/// Less of a color than this is as good as none.
const MIN_ALPHA: f64 = 0.05;

impl Style {
    /// The thread color of the fill, if there is one to sew. Thread can't be see-through, so a
    /// faint color becomes a paler one.
    fn fill_color(&self, backdrop: u8) -> Option<String> {
        faded(
            self.fill.as_ref()?,
            self.fill_alpha * self.opacity,
            backdrop,
        )
    }

    fn stroke_color(&self, backdrop: u8) -> Option<String> {
        faded(
            self.stroke.as_ref()?,
            self.stroke_alpha * self.opacity,
            backdrop,
        )
    }
}

/// `color` at `alpha` over a gray of level `backdrop`, or `None` if it would hardly show.
fn faded(color: &str, alpha: f64, backdrop: u8) -> Option<String> {
    if alpha < MIN_ALPHA {
        return None;
    }
    let mix = channels(color)
        .map(|v| (f64::from(v) * alpha + f64::from(backdrop) * (1.0 - alpha)).round() as u8);
    Some(hex(mix))
}

/// The channels of a `#rrggbb` string (black if it isn't one).
fn channels(color: &str) -> [u8; 3] {
    let v = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The alpha written into a color value: `#rgba`, `#rrggbbaa` or `rgba(...)`.
fn color_alpha(v: &str) -> f64 {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        let part = |r: std::ops::Range<usize>, max: f64| {
            h.get(r)
                .and_then(|d| u8::from_str_radix(d, 16).ok())
                .map_or(1.0, |a| f64::from(a) / max)
        };
        return match h.len() {
            4 => part(3..4, 15.0),
            8 => part(6..8, 255.0),
            _ => 1.0,
        };
    }
    let args = v
        .strip_prefix("rgba(")
        .or_else(|| v.strip_prefix("rgb("))
        .and_then(|s| s.strip_suffix(')'));
    args.and_then(|a| {
        a.split([',', ' ', '/'])
            .filter(|p| !p.is_empty())
            .nth(3)
            .map(ratio)
    })
    .unwrap_or(1.0)
}

/// A number from 0 to 1, or a percentage; 1 if it can't be read.
fn ratio(v: &str) -> f64 {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().map(|p| p / 100.0),
        None => v.parse(),
    };
    n.unwrap_or(1.0).clamp(0.0, 1.0)
}

/// The id in `url(#id)`.
fn url_id(v: &str) -> Option<&str> {
    let v = v.trim().strip_prefix("url(")?;
    let v = &v[..v.find(')').unwrap_or(v.len())];
    Some(v.trim().trim_matches(['"', '\'']).trim_start_matches('#'))
}

// ---- CSS ---------------------------------------------------------------------------------

/// One simple selector: `tag`, `.class`, `#id`, `*` or a compound of those (`path.a#b`).
#[derive(Debug, Clone, Default)]
struct Selector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl Selector {
    fn parse(s: &str) -> Option<Selector> {
        let s = s.trim();
        if s.is_empty() || s.contains(|c: char| c.is_whitespace() || ">+~:[()*".contains(c)) {
            return if s == "*" {
                Some(Selector::default())
            } else {
                None
            };
        }
        let mut sel = Selector::default();
        let mut cur = String::new();
        let mut kind = 't';
        let flush = |kind: char, cur: &mut String, sel: &mut Selector| {
            if cur.is_empty() {
                return;
            }
            let v = std::mem::take(cur);
            match kind {
                '.' => sel.classes.push(v),
                '#' => sel.id = Some(v),
                _ => sel.tag = Some(v),
            }
        };
        for c in s.chars() {
            if c == '.' || c == '#' {
                flush(kind, &mut cur, &mut sel);
                kind = c;
            } else {
                cur.push(c);
            }
        }
        flush(kind, &mut cur, &mut sel);
        Some(sel)
    }

    fn matches(&self, n: &Node) -> bool {
        self.tag.as_deref().is_none_or(|t| n.tag_name().name() == t)
            && self
                .id
                .as_deref()
                .is_none_or(|i| n.attribute("id") == Some(i))
            && self.classes.iter().all(|c| {
                n.attribute("class")
                    .is_some_and(|v| v.split_whitespace().any(|x| x == c))
            })
    }

    /// CSS specificity as one number: ids beat classes beat tags.
    fn specificity(&self) -> u32 {
        100 * u32::from(self.id.is_some())
            + 10 * self.classes.len() as u32
            + u32::from(self.tag.is_some())
    }
}

#[derive(Debug, Clone)]
struct Rule {
    selector: Selector,
    decls: Vec<(String, String)>,
}

/// Rules from the text of a `<style>` element. Rules with selectors we can't match are skipped
/// (and counted in the returned number).
fn parse_css(text: &str) -> (Vec<Rule>, usize) {
    // Drop comments.
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("/*") {
        clean.push_str(&rest[..i]);
        rest = match rest[i + 2..].find("*/") {
            Some(j) => &rest[i + 2 + j + 2..],
            None => "",
        };
    }
    clean.push_str(rest);
    let (mut rules, mut skipped) = (Vec::new(), 0);
    let mut s = clean.as_str();
    loop {
        s = s.trim_start();
        if s.is_empty() {
            break;
        }
        // An at-rule (@media, @font-face, @import...): skip its block or its line.
        if s.starts_with('@') {
            let semi = s.find(';');
            let brace = s.find('{');
            match (semi, brace) {
                (Some(a), Some(b)) if a < b => s = &s[a + 1..],
                (_, Some(b)) => {
                    let mut depth = 0;
                    let mut end = s.len();
                    for (k, c) in s[b..].char_indices() {
                        match c {
                            '{' => depth += 1,
                            '}' => {
                                depth -= 1;
                                if depth == 0 {
                                    end = b + k + 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    s = &s[end..];
                    skipped += 1;
                }
                (Some(a), None) => s = &s[a + 1..],
                (None, None) => break,
            }
            continue;
        }
        let Some(open) = s.find('{') else { break };
        let Some(close) = s[open..].find('}').map(|c| open + c) else {
            break;
        };
        let (selectors, body) = (&s[..open], &s[open + 1..close]);
        s = &s[close + 1..];
        let decls: Vec<(String, String)> = body
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .map(|(k, v)| {
                (
                    k.trim().to_string(),
                    v.replace("!important", "").trim().to_string(),
                )
            })
            .filter(|(k, _)| !k.is_empty())
            .collect();
        for sel in selectors.split(',') {
            match Selector::parse(sel) {
                Some(selector) => rules.push(Rule {
                    selector,
                    decls: decls.clone(),
                }),
                None => skipped += 1,
            }
        }
    }
    (rules, skipped)
}

/// A property from the `style` attribute, else the presentation attribute.
fn prop<'a>(n: &Node<'a, '_>, name: &str) -> Option<String> {
    inline_prop(n, name).or_else(|| n.attribute(name).map(|v| v.trim().to_string()))
}

fn inline_prop(n: &Node, name: &str) -> Option<String> {
    for decl in n.attribute("style")?.split(';') {
        if let Some((k, v)) = decl.split_once(':')
            && k.trim() == name
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

const NAMED: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("white", "#ffffff"),
    ("red", "#ff0000"),
    ("lime", "#00ff00"),
    ("green", "#008000"),
    ("blue", "#0000ff"),
    ("yellow", "#ffff00"),
    ("cyan", "#00ffff"),
    ("aqua", "#00ffff"),
    ("magenta", "#ff00ff"),
    ("fuchsia", "#ff00ff"),
    ("gray", "#808080"),
    ("grey", "#808080"),
    ("silver", "#c0c0c0"),
    ("maroon", "#800000"),
    ("olive", "#808000"),
    ("navy", "#000080"),
    ("purple", "#800080"),
    ("teal", "#008080"),
    ("orange", "#ffa500"),
    ("pink", "#ffc0cb"),
    ("brown", "#a52a2a"),
    ("gold", "#ffd700"),
    ("violet", "#ee82ee"),
    ("indigo", "#4b0082"),
    ("coral", "#ff7f50"),
    ("salmon", "#fa8072"),
    ("khaki", "#f0e68c"),
    ("crimson", "#dc143c"),
    ("turquoise", "#40e0d0"),
    ("tan", "#d2b48c"),
    ("beige", "#f5f5dc"),
    ("lightgray", "#d3d3d3"),
    ("lightgrey", "#d3d3d3"),
    ("darkgray", "#a9a9a9"),
    ("darkgrey", "#a9a9a9"),
    ("darkred", "#8b0000"),
    ("darkgreen", "#006400"),
    ("darkblue", "#00008b"),
    ("lightblue", "#add8e6"),
    ("lightgreen", "#90ee90"),
    ("skyblue", "#87ceeb"),
    ("hotpink", "#ff69b4"),
    ("chocolate", "#d2691e"),
    ("firebrick", "#b22222"),
    ("goldenrod", "#daa520"),
    ("royalblue", "#4169e1"),
    ("steelblue", "#4682b4"),
    ("slategray", "#708090"),
    ("tomato", "#ff6347"),
    ("orchid", "#da70d6"),
    ("plum", "#dda0dd"),
    ("lavender", "#e6e6fa"),
    ("ivory", "#fffff0"),
];

/// A paint value as a `#rrggbb` string, or `None` for none/transparent/unresolvable.
fn parse_color(v: &str, doc: &Document, warnings: &mut Vec<String>) -> Option<String> {
    let v = v.trim();
    let lower = v.to_ascii_lowercase();
    if lower == "none" || lower == "transparent" || lower.is_empty() {
        return None;
    }
    if lower == "currentcolor" {
        return Some("#000000".into());
    }
    if let Some(hex) = lower.strip_prefix('#') {
        return match hex.len() {
            6 | 8 if hex.chars().all(|c| c.is_ascii_hexdigit()) => Some(lower[..7].into()),
            3 | 4 if hex.chars().all(|c| c.is_ascii_hexdigit()) => {
                let c: Vec<char> = hex.chars().collect();
                Some(format!("#{0}{0}{1}{1}{2}{2}", c[0], c[1], c[2]))
            }
            _ => None,
        };
    }
    if let Some(args) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let parts: Vec<&str> = args
            .split([',', ' ', '/'])
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 3 {
            let channel = |p: &str| -> Option<u8> {
                let v = if let Some(pct) = p.strip_suffix('%') {
                    pct.parse::<f64>().ok()? * 2.55
                } else {
                    p.parse::<f64>().ok()?
                };
                Some(v.round().clamp(0.0, 255.0) as u8)
            };
            return Some(format!(
                "#{:02x}{:02x}{:02x}",
                channel(parts[0])?,
                channel(parts[1])?,
                channel(parts[2])?
            ));
        }
        return None;
    }
    if let Some(id) = url_id(v) {
        // A gradient or pattern: use the first stop's color, and say so.
        warnings.push(format!(
            "gradient or pattern '{id}' replaced by a flat color"
        ));
        let target = doc.descendants().find(|n| n.attribute("id") == Some(id))?;
        let stop = target
            .descendants()
            .find(|n| n.has_tag_name("stop"))
            .or_else(|| {
                // A gradient may inherit its stops through href.
                let href = target
                    .attribute(("http://www.w3.org/1999/xlink", "href"))
                    .or_else(|| target.attribute("href"))?;
                let hid = href.trim_start_matches('#');
                doc.descendants()
                    .find(|n| n.attribute("id") == Some(hid))?
                    .descendants()
                    .find(|n| n.has_tag_name("stop"))
            })?;
        let c = prop(&stop, "stop-color")?;
        return parse_color(&c, doc, &mut Vec::new());
    }
    NAMED
        .iter()
        .find(|(n, _)| *n == lower)
        .map(|(_, h)| h.to_string())
}

/// A length with optional unit, in user units for unitless/px and mm otherwise: returns mm.
fn parse_length_mm(s: &str) -> Option<f64> {
    let s = s.trim();
    let split = s
        .find(|c: char| c.is_ascii_alphabetic() || c == '%')
        .unwrap_or(s.len());
    let value: f64 = s[..split].trim().parse().ok()?;
    let mm = match s[split..].trim() {
        "" | "px" => value * MM_PER_PX,
        "mm" => value,
        "cm" => value * 10.0,
        "in" => value * 25.4,
        "pt" => value * 25.4 / 72.0,
        "pc" => value * 25.4 / 6.0,
        _ => return None,
    };
    Some(mm)
}

// ---- importer ----------------------------------------------------------------------------

struct Ctx<'a, 'b> {
    doc: &'a Document<'b>,
    /// Rules of the document's `<style>` elements.
    rules: Vec<Rule>,
    ids: HashMap<&'a str, Node<'a, 'b>>,
    objects: Vec<Object>,
    warnings: Vec<String>,
    used_ids: HashMap<String, usize>,
    skipped: HashMap<String, usize>,
    /// What the shapes being read are for.
    purpose: Purpose,
    /// The last group number given out.
    groups: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// To be sewn.
    Artwork,
    /// The outline of a clip path: only geometry counts.
    Clip,
    /// A mask: light areas let the artwork show.
    Mask,
}

impl Ctx<'_, '_> {
    /// The gray that faint colors fade to: white fabric, or a mask's black.
    fn backdrop(&self) -> u8 {
        if self.purpose == Purpose::Mask {
            0
        } else {
            255
        }
    }
}

fn object(geometry: Geometry, stitch: StitchSpec, color: String) -> Object {
    Object {
        id: None,
        group: None,
        pull_mm: None,
        hidden: false,
        geometry,
        stitch,
        color: ColorSpec::Hex(color),
    }
}

impl Ctx<'_, '_> {
    /// A property as CSS would resolve it: the `style` attribute, then the most specific (and
    /// latest) matching rule of a `<style>` sheet, then the presentation attribute.
    fn prop(&self, n: &Node, name: &str) -> Option<String> {
        if let Some(v) = inline_prop(n, name) {
            return Some(v);
        }
        let mut best: Option<((u32, usize), &str)> = None;
        for (i, rule) in self.rules.iter().enumerate() {
            if !rule.selector.matches(n) {
                continue;
            }
            if let Some((_, v)) = rule.decls.iter().rev().find(|(k, _)| k == name) {
                let key = (rule.selector.specificity(), i);
                if best.is_none_or(|(k, _)| key >= k) {
                    best = Some((key, v));
                }
            }
        }
        best.map(|(_, v)| v.to_string())
            .or_else(|| n.attribute(name).map(|v| v.trim().to_string()))
    }
}

/// Import SVG artwork into `project`: the objects are appended (centered on the hoop, shrunk to
/// fit it with a small margin) and the warnings are returned. Returns how many objects were added
/// alongside them.
pub fn import_into(
    project: &mut crate::model::Project,
    svg: &str,
) -> Result<(usize, Vec<String>), Error> {
    let (w, h) = project.hoop_size();
    let fit = Some([w * 0.9, h * 0.9]);
    let mut imported = import(svg, &SvgOptions { fit_within: fit })?;
    let n = imported.objects.len();
    // Keep the new groups apart from those already in the project.
    let taken = project
        .objects
        .iter()
        .filter_map(|o| o.group)
        .chain(project.group_parents.iter().flat_map(|(a, b)| [*a, *b]))
        .max()
        .unwrap_or(0);
    for g in imported.objects.iter_mut().filter_map(|o| o.group.as_mut()) {
        *g += taken;
    }
    project.objects.extend(imported.objects);
    Ok((n, imported.warnings))
}

/// Import an SVG document.
pub fn import(svg: &str, options: &SvgOptions) -> Result<SvgImport, Error> {
    let doc =
        Document::parse(svg).map_err(|e| Error::Invalid(format!("not valid SVG/XML: {e}")))?;
    let root = doc.root_element();
    if !root.has_tag_name("svg") {
        return Err(Error::Invalid(
            "the file is not an SVG (no <svg> root element)".into(),
        ));
    }
    let base = root_transform(&root);
    let mut ids = HashMap::new();
    for n in doc.descendants() {
        if let Some(id) = n.attribute("id") {
            ids.entry(id).or_insert(n);
        }
    }
    let (mut rules, mut unmatched) = (Vec::new(), 0);
    for n in doc.descendants().filter(|n| n.has_tag_name("style")) {
        let text: String = n.children().filter_map(|c| c.text()).collect();
        let (r, skipped) = parse_css(&text);
        rules.extend(r);
        unmatched += skipped;
    }
    let mut cx = Ctx {
        doc: &doc,
        rules,
        ids,
        objects: Vec::new(),
        warnings: Vec::new(),
        used_ids: HashMap::new(),
        skipped: HashMap::new(),
        purpose: Purpose::Artwork,
        groups: 0,
    };
    if unmatched > 0 {
        cx.warnings.push(format!(
            "{unmatched} CSS rule(s) were ignored (only tag, .class and #id selectors work)"
        ));
    }
    walk(&mut cx, root, &base, &Style::default(), 0);

    let mut warnings = cx.warnings;
    let mut skipped: Vec<_> = cx.skipped.into_iter().collect();
    skipped.sort();
    for (what, n) in skipped {
        warnings.push(format!("skipped {n} <{what}> element(s): not supported"));
    }
    warnings.dedup();
    let mut objects = cx.objects;
    if objects.is_empty() {
        return Err(Error::Invalid(
            "the SVG has no shapes that can be imported".into(),
        ));
    }
    center_and_fit(&mut objects, options.fit_within, &mut warnings);
    Ok(SvgImport { objects, warnings })
}

/// The transform from user units to mm for the root element: width/height with units, the
/// viewBox, and `preserveAspectRatio="xMidYMid meet"` (the default).
fn root_transform(root: &Node) -> Affine {
    let vb: Option<Vec<f64>> = root.attribute("viewBox").map(|s| Numbers::new(s).collect());
    let vb = vb.filter(|v| v.len() == 4 && v[2] > 0.0 && v[3] > 0.0);
    let w = root.attribute("width").and_then(parse_length_mm);
    let h = root.attribute("height").and_then(parse_length_mm);
    match vb {
        Some(v) => {
            let (vw, vh) = (v[2], v[3]);
            let (tw, th) = match (w, h) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w * vh / vw),
                (None, Some(h)) => (h * vw / vh, h),
                (None, None) => (vw * MM_PER_PX, vh * MM_PER_PX),
            };
            let s = (tw / vw).min(th / vh);
            let (ox, oy) = ((tw - vw * s) / 2.0, (th - vh * s) / 2.0);
            Affine([s, 0.0, 0.0, s, ox - v[0] * s, oy - v[1] * s])
        }
        None => Affine([MM_PER_PX, 0.0, 0.0, MM_PER_PX, 0.0, 0.0]),
    }
}

fn walk(cx: &mut Ctx, node: Node, parent_ctm: &Affine, parent_style: &Style, depth: usize) {
    if depth > 64 {
        cx.warnings
            .push("nesting too deep; the rest was ignored".into());
        return;
    }
    let tag = node.tag_name().name();
    if !node.is_element() {
        return;
    }
    if matches!(
        tag,
        "defs"
            | "clipPath"
            | "mask"
            | "symbol"
            | "pattern"
            | "marker"
            | "style"
            | "title"
            | "desc"
            | "metadata"
            | "linearGradient"
            | "radialGradient"
            | "filter"
    ) {
        if matches!(tag, "clipPath" | "mask" | "pattern" | "filter") {
            // Only note it if something refers to it; being defined is harmless.
        }
        return;
    }
    if cx.prop(&node, "display").as_deref() == Some("none")
        || cx.prop(&node, "visibility").as_deref() == Some("hidden")
    {
        return;
    }
    let ctm = match node.attribute("transform") {
        Some(t) => parent_ctm.then_after(&parse_transform(t)),
        None => *parent_ctm,
    };
    let mut style = parent_style.clone();
    if cx.purpose != Purpose::Clip {
        if let Some(v) = cx.prop(&node, "fill") {
            style.gradient = url_id(&v)
                .filter(|id| gradient_stops(cx, id).len() > 1)
                .map(str::to_string);
            style.fill = match &style.gradient {
                Some(id) => gradient_stops(cx, id).first().map(|s| hex(s.1)),
                None => parse_color(&v, cx.doc, &mut cx.warnings),
            };
            style.fill_alpha = color_alpha(&v);
        }
        if let Some(v) = cx.prop(&node, "stroke") {
            style.stroke = parse_color(&v, cx.doc, &mut cx.warnings);
            style.stroke_alpha = color_alpha(&v);
        }
        if let Some(v) = cx.prop(&node, "fill-opacity") {
            style.fill_alpha = ratio(&v);
        }
        if let Some(v) = cx.prop(&node, "stroke-opacity") {
            style.stroke_alpha = ratio(&v);
        }
        if let Some(v) = cx.prop(&node, "opacity") {
            style.opacity *= ratio(&v);
        }
    }
    if let Some(v) = cx
        .prop(&node, "font-size")
        .and_then(|v| parse_length_user(&v))
    {
        style.font_size = v;
    }
    if let Some(v) = cx.prop(&node, "font-weight") {
        style.bold = v.starts_with("bold") || v.parse::<f64>().is_ok_and(|w| w >= 600.0);
    }
    if let Some(v) = cx.prop(&node, "font-family") {
        let v = v.to_ascii_lowercase().replace("sans-serif", "");
        style.serif = ["serif", "times", "georgia", "garamond"]
            .iter()
            .any(|f| v.contains(f));
    }
    if let Some(v) = cx.prop(&node, "text-anchor") {
        style.anchor = match v.as_str() {
            "middle" => Align::Center,
            "end" => Align::Right,
            _ => Align::Left,
        };
    }
    if let Some(v) = cx.prop(&node, "stroke-width") {
        style.stroke_width = parse_length_user(&v).unwrap_or(style.stroke_width);
    }
    if let Some(v) = cx.prop(&node, "fill-rule") {
        style.nonzero = v.trim() != "evenodd";
    }
    if let Some(v) = cx.prop(&node, "stroke-dasharray") {
        style.dash = parse_dashes(&v);
    }
    if let Some(v) = cx.prop(&node, "stroke-dashoffset") {
        style.dash_offset = parse_length_user(&v).unwrap_or(0.0);
    }
    if cx.prop(&node, "filter").is_some_and(|v| v != "none") {
        cx.warnings.push("filter is ignored".into());
    }
    let first = cx.objects.len();

    match tag {
        "svg" | "g" | "a" | "switch" => {
            // A nested <svg> has its own viewBox; treat it as a group (rare in artwork).
            for child in node.children() {
                walk(cx, child, &ctm, &style, depth + 1);
            }
        }
        "use" => {
            let href = node
                .attribute(("http://www.w3.org/1999/xlink", "href"))
                .or_else(|| node.attribute("href"))
                .unwrap_or("");
            let target = cx.ids.get(href.trim_start_matches('#')).copied();
            let num = |n: &str| {
                node.attribute(n)
                    .and_then(|v| v.trim().parse::<f64>().ok())
                    .unwrap_or(0.0)
            };
            let shifted = ctm.then_after(&Affine([1.0, 0.0, 0.0, 1.0, num("x"), num("y")]));
            match target {
                Some(t) => walk(cx, t, &shifted, &style, depth + 1),
                None => cx
                    .warnings
                    .push(format!("<use> refers to missing '{href}'")),
            }
        }
        "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
            shape(cx, node, tag, &ctm, &style)
        }
        "text" => text(cx, node, &ctm, &style),
        "image" | "foreignObject" => {
            *cx.skipped.entry(tag.to_string()).or_default() += 1;
        }
        _ => {}
    }

    for (name, purpose) in [("clip-path", Purpose::Clip), ("mask", Purpose::Mask)] {
        let Some(v) = cx.prop(&node, name).filter(|v| v != "none") else {
            continue;
        };
        let Some(target) = url_id(&v).and_then(|id| cx.ids.get(id)).copied() else {
            cx.warnings.push(format!("{name} '{v}' is ignored"));
            continue;
        };
        if let Some(area) = clip_area(cx, target, &ctm, purpose, first, depth) {
            let objects = cx.objects.split_off(first);
            cx.objects
                .extend(objects.into_iter().flat_map(|o| clipped(o, &area)));
        }
    }
}

/// The area (rings, even-odd, mm) that a `<clipPath>` or `<mask>` lets through. `first` is the
/// index of the first object it applies to. `None` if it can't be worked out.
fn clip_area(
    cx: &mut Ctx,
    node: Node,
    ctm: &Affine,
    purpose: Purpose,
    first: usize,
    depth: usize,
) -> Option<Vec<Vec<Pt>>> {
    let units = match purpose {
        Purpose::Mask => "maskContentUnits",
        _ => "clipPathUnits",
    };
    let mut base = if node.attribute(units) == Some("objectBoundingBox") {
        let boxes: Vec<Vec<Pt>> = cx.objects[first..]
            .iter()
            .filter_map(|o| o.geometry.bounds())
            .map(|(lo, hi)| vec![lo, hi])
            .collect();
        let (lo, hi) = knockout::bbox(&boxes)?;
        Affine([hi[0] - lo[0], 0.0, 0.0, hi[1] - lo[1], lo[0], lo[1]])
    } else {
        *ctm
    };
    if let Some(t) = node.attribute("transform") {
        base = base.then_after(&parse_transform(t));
    }
    // Read its shapes as if they were artwork, then take them away again.
    let artwork = std::mem::take(&mut cx.objects);
    let before = std::mem::replace(&mut cx.purpose, purpose);
    for child in node.children() {
        walk(cx, child, &base, &Style::default(), depth + 1);
    }
    cx.purpose = before;
    let shapes = std::mem::replace(&mut cx.objects, artwork);
    let mut area: Vec<Vec<Pt>> = Vec::new();
    for o in shapes {
        if !matches!(o.stitch, StitchSpec::Fill { .. }) {
            continue;
        }
        let light = match (&o.color, purpose) {
            (ColorSpec::Hex(c), Purpose::Mask) => {
                let [r, g, b] = channels(c).map(f64::from);
                0.2126 * r + 0.7152 * g + 0.0722 * b > 127.0
            }
            _ => true,
        };
        let rings: Vec<Vec<Pt>> = o.geometry.rings().into_iter().map(|r| r.0).collect();
        area = match (light, area.is_empty()) {
            (true, true) => rings,
            (true, false) => knockout::combine(&area, &rings, Combine::Either),
            (false, true) => area,
            (false, false) => knockout::combine(&area, &rings, Combine::Without),
        };
    }
    Some(area)
}

/// What is left of an object inside `area` (rings, even-odd).
fn clipped(o: Object, area: &[Vec<Pt>]) -> Vec<Object> {
    let whole = o.geometry.rings();
    if matches!(o.stitch, StitchSpec::Fill { .. }) {
        let rings: Vec<Vec<Pt>> = whole.into_iter().map(|r| r.0).collect();
        // Untouched shapes stay as they are, so a rectangle remains a rectangle.
        let cut = knockout::combine(&rings, area, Combine::Without);
        if cut.is_empty() {
            return vec![o];
        }
        let left = knockout::combine(&rings, area, Combine::Both);
        return filled(left)
            .map(|geometry| Object { geometry, ..o })
            .into_iter()
            .collect();
    }
    let inside = |p: Pt| {
        let mut hit = false;
        for r in area {
            for (i, &b) in r.iter().enumerate() {
                let a = r[(i + r.len() - 1) % r.len()];
                if (a[1] > p[1]) != (b[1] > p[1])
                    && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                {
                    hit = !hit;
                }
            }
        }
        hit
    };
    let mut out = Vec::new();
    for (mut pts, closed) in whole {
        if closed && let Some(&p) = pts.first() {
            pts.push(p);
        }
        let pts = crate::generate::subdivide(&pts, 0.2);
        if pts.iter().all(|&p| inside(p)) {
            out.push(o.clone());
            continue;
        }
        for run in pts.split(|&p| !inside(p)).filter(|r| r.len() > 1) {
            out.push(Object {
                id: None,
                geometry: Geometry::Polyline {
                    points: straightened(run),
                    closed: false,
                },
                ..o.clone()
            });
        }
    }
    out
}

/// A line without the points that lie straight between their neighbours.
fn straightened(pts: &[Pt]) -> Vec<Pt> {
    let mut out: Vec<Pt> = Vec::new();
    for &p in pts {
        while let [.., a, b] = out[..] {
            let (u, v) = ([b[0] - a[0], b[1] - a[1]], [p[0] - b[0], p[1] - b[1]]);
            let cross = (u[0] * v[1] - u[1] * v[0]).abs();
            if cross > 1e-6 * (1.0 + dist(a, b) * dist(b, p)) {
                break;
            }
            out.pop();
        }
        out.push(p);
    }
    out
}

/// The shape that fills `rings` even-odd.
fn filled(mut rings: Vec<Vec<Pt>>) -> Option<Geometry> {
    match rings.len() {
        0 => None,
        1 => Some(Geometry::Polyline {
            points: rings.remove(0),
            closed: true,
        }),
        _ => Some(Geometry::Compound { rings }),
    }
}

// ---- text --------------------------------------------------------------------------------

/// A piece of text with its own position.
struct TextRun {
    at: Pt,
    text: String,
    style: Style,
}

/// Height of a capital letter as part of the font size, about the same in common fonts.
const CAP_HEIGHT: f64 = 0.72;

fn text(cx: &mut Ctx, node: Node, ctm: &Affine, style: &Style) {
    let mut runs = Vec::new();
    let start = [
        first_number(&node, "x").unwrap_or(0.0),
        first_number(&node, "y").unwrap_or(0.0),
    ];
    text_runs(cx, node, style, start, &mut runs);
    let mut name = node.attribute("id").map(str::to_string);
    for run in runs {
        let text = run.text.trim().to_string();
        let (color, stitch) = match (
            run.style.fill_color(cx.backdrop()),
            run.style.stroke_color(cx.backdrop()),
        ) {
            (Some(c), _) => (c, crate_default_fill()),
            (None, Some(c)) => (c, stroke_stitch(0.0)),
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        let m = ctm.0;
        let height = run.style.font_size * CAP_HEIGHT;
        let font = match (run.style.serif, run.style.bold) {
            (true, _) => Font::SerifBold,
            (false, true) => Font::SansBold,
            (false, false) => Font::Sans,
        };
        let make = |at: Pt, height_mm: f64, angle_deg: f64| Geometry::Text {
            text: text.clone(),
            x: at[0],
            y: at[1],
            height_mm,
            font,
            align: run.style.anchor,
            letter_spacing_mm: 0.0,
            angle_deg,
            kerning: true,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        };
        // Turned and scaled text stays text; stretched or mirrored text becomes a shape.
        let scale = ctm.scale();
        let similar = (m[0] - m[3]).abs() + (m[1] + m[2]).abs() < 1e-3 * scale;
        let geometry = if similar {
            make(
                ctm.apply(run.at),
                height * scale,
                m[1].atan2(m[0]).to_degrees(),
            )
        } else {
            let rings = make(run.at, height, 0.0)
                .rings()
                .into_iter()
                .map(|(r, _)| r.into_iter().map(|p| ctm.apply(p)).collect())
                .collect();
            match filled(rings) {
                Some(g) => g,
                None => continue,
            }
        };
        cx.warnings.push(
            "text is set in a built-in font; pick your own in the inspector, or convert it to outlines before importing"
                .into(),
        );
        let mut o = object(geometry, stitch, color);
        o.id = name.take();
        cx.objects.push(o);
    }
}

/// The text in a `<text>` or `<tspan>`. A span that says where it goes starts a new run; any
/// other continues the run before it (in that run's style).
fn text_runs(cx: &mut Ctx, node: Node, style: &Style, at: Pt, out: &mut Vec<TextRun>) {
    let mut new_run = true;
    let mut pos = at;
    for child in node.children() {
        if child.is_text() {
            let words: Vec<&str> = child.text().unwrap_or("").split_whitespace().collect();
            let raw = child.text().unwrap_or("");
            let mut t = words.join(" ");
            if raw.ends_with(char::is_whitespace) {
                t.push(' ');
            }
            if words.is_empty() && (new_run || out.is_empty()) {
                continue;
            }
            match out.last_mut().filter(|_| !new_run) {
                Some(run) => {
                    if raw.starts_with(char::is_whitespace) && !run.text.ends_with(' ') {
                        run.text.push(' ');
                    }
                    run.text.push_str(&t);
                }
                None => out.push(TextRun {
                    at: pos,
                    text: t,
                    style: style.clone(),
                }),
            }
            new_run = false;
        } else if child.has_tag_name("tspan") || child.has_tag_name("a") {
            let (x, y) = (first_number(&child, "x"), first_number(&child, "y"));
            let dy = child
                .attribute("dy")
                .and_then(|v| match v.trim().strip_suffix("em") {
                    Some(v) => v.parse::<f64>().ok().map(|v| v * style.font_size),
                    None => parse_length_user(v),
                });
            let mut inner = style.clone();
            if let Some(v) = cx.prop(&child, "fill") {
                inner.gradient = None;
                inner.fill = parse_color(&v, cx.doc, &mut cx.warnings);
            }
            if let Some(v) = cx
                .prop(&child, "font-size")
                .and_then(|v| parse_length_user(&v))
            {
                inner.font_size = v;
            }
            if let Some(v) = cx.prop(&child, "font-weight") {
                inner.bold = v.starts_with("bold") || v.parse::<f64>().is_ok_and(|w| w >= 600.0);
            }
            let placed = x.is_some() || y.is_some();
            if placed {
                pos = [x.unwrap_or(pos[0]), y.unwrap_or(pos[1])];
            }
            pos[1] += if placed { dy.unwrap_or(0.0) } else { 0.0 };
            if placed || new_run || out.is_empty() {
                text_runs(cx, child, &inner, pos, out);
            } else {
                let mut more = Vec::new();
                text_runs(cx, child, &inner, pos, &mut more);
                for m in more {
                    match out.last_mut() {
                        Some(run) if m.at == pos => run.text.push_str(&m.text),
                        _ => out.push(m),
                    }
                }
            }
            new_run = false;
        } else if child.is_element() {
            *cx.skipped
                .entry(child.tag_name().name().to_string())
                .or_default() += 1;
        }
    }
}

/// The first number of an attribute that may hold a list.
fn first_number(node: &Node, name: &str) -> Option<f64> {
    Numbers::new(node.attribute(name)?).next()
}

// ---- gradients ---------------------------------------------------------------------------

/// The gradient with this id and those it takes its settings from.
fn gradient_chain<'a, 'b>(cx: &Ctx<'a, 'b>, id: &str) -> Vec<Node<'a, 'b>> {
    let mut out: Vec<Node> = Vec::new();
    let mut next = cx.ids.get(id).copied();
    while let Some(n) = next {
        if !matches!(n.tag_name().name(), "linearGradient" | "radialGradient") || out.len() > 8 {
            break;
        }
        out.push(n);
        next = n
            .attribute(("http://www.w3.org/1999/xlink", "href"))
            .or_else(|| n.attribute("href"))
            .and_then(|h| cx.ids.get(h.trim_start_matches('#')).copied());
    }
    out
}

/// Where a gradient has which color, in order of position.
fn gradient_stops(cx: &Ctx, id: &str) -> Vec<(f64, [u8; 3])> {
    let mut out: Vec<(f64, [u8; 3])> = Vec::new();
    for g in gradient_chain(cx, id) {
        for s in g.children().filter(|n| n.has_tag_name("stop")) {
            let at = s.attribute("offset").map_or(0.0, ratio);
            let at = out.last().map_or(at, |l| at.max(l.0));
            let color = cx
                .prop(&s, "stop-color")
                .unwrap_or_else(|| "#000000".into());
            let alpha = cx.prop(&s, "stop-opacity").map_or(1.0, |v| ratio(&v));
            let Some(c) = parse_color(&color, cx.doc, &mut Vec::new()) else {
                continue;
            };
            let alpha = (alpha * color_alpha(&color)).max(MIN_ALPHA);
            out.push((
                at,
                faded(&c, alpha, cx.backdrop()).map_or([255; 3], |c| channels(&c)),
            ));
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// Row spacing of a solid fill, and the widest used where a color has faded out. Halfway the two
/// average 0.8 mm each, which together is solid again.
const SOLID_MM: f64 = 0.4;
const FAINT_MM: f64 = 1.2;
/// Blends narrower than this are sewn as one color.
const MIN_BLEND_MM: f64 = 3.0;

/// Fill `rings` (mm) with gradient `id`. Along a linear gradient each color's rows thin out while
/// the next one's close up; a radial one becomes rings of plain color. `user_box` is the shape's
/// box before `ctm`.
fn gradient_fill(
    cx: &Ctx,
    id: &str,
    rings: &[Vec<Pt>],
    user_box: (Pt, Pt),
    ctm: &Affine,
    alpha: f64,
) -> Vec<Object> {
    let chain = gradient_chain(cx, id);
    let attr = |name: &str| chain.iter().find_map(|g| g.attribute(name));
    let number = |name: &str, default: f64| {
        attr(name).map_or(default, |v| match v.trim().strip_suffix('%') {
            Some(p) => p.parse().map_or(default, |p: f64| p / 100.0),
            None => parse_length_user(v).unwrap_or(default),
        })
    };
    let backdrop = cx.backdrop();
    let stops: Vec<(f64, [u8; 3])> = gradient_stops(cx, id)
        .into_iter()
        .map(|(at, c)| {
            (
                at,
                faded(&hex(c), alpha, backdrop).map_or(c, |c| channels(&c)),
            )
        })
        .collect();
    let Some((&(_, first), &(_, last))) = stops.first().zip(stops.last()) else {
        return Vec::new();
    };
    // From the gradient's own coordinates to mm.
    let mut m = *ctm;
    if attr("gradientUnits") != Some("userSpaceOnUse") {
        let (lo, hi) = user_box;
        m = m.then_after(&Affine([
            hi[0] - lo[0],
            0.0,
            0.0,
            hi[1] - lo[1],
            lo[0],
            lo[1],
        ]));
    }
    if let Some(t) = attr("gradientTransform") {
        m = m.then_after(&parse_transform(t));
    }
    let Some((lo, hi)) = knockout::bbox(rings) else {
        return Vec::new();
    };
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let reach = dist(lo, hi) + 1.0;
    let mut out = Vec::new();
    let piece = |clip: &[Vec<Pt>]| knockout::combine(rings, clip, Combine::Both);

    if chain
        .first()
        .is_some_and(|g| g.has_tag_name("radialGradient"))
    {
        let (cx0, cy0, r) = (number("cx", 0.5), number("cy", 0.5), number("r", 0.5));
        let oval = |t: f64| -> Vec<Pt> {
            (0..72)
                .map(|k| {
                    let a = f64::from(k) / 72.0 * std::f64::consts::TAU;
                    m.apply([cx0 + r * t * a.cos(), cy0 + r * t * a.sin()])
                })
                .collect()
        };
        let color_at = |t: f64| {
            let k = stops.iter().position(|s| s.0 >= t);
            match k {
                None => last,
                Some(0) => first,
                Some(k) => {
                    let ((a, ca), (b, cb)) = (stops[k - 1], stops[k]);
                    blend(ca, cb, (t - a) / (b - a).max(1e-9))
                }
            }
        };
        let bands = ((r * m.scale() / MIN_BLEND_MM).round() as usize).clamp(2, 8);
        // Join neighbouring bands that would use the same thread.
        let mut plan: Vec<(f64, [u8; 3])> = Vec::new();
        for k in 0..bands {
            let t = |k: usize| k as f64 / bands as f64;
            let c = color_at((t(k) + t(k + 1)) / 2.0);
            match plan.last_mut() {
                Some(p) if jef::palette::nearest(p.1) == jef::palette::nearest(c) => p.0 = t(k + 1),
                _ => plan.push((t(k + 1), c)),
            }
        }
        let outermost = plan.len() - 1;
        for (k, &(to, c)) in plan.iter().enumerate() {
            let mut clip = Vec::new();
            if k == outermost {
                clip.push(quad(
                    mid,
                    [0.0, 1.0],
                    -2.0 * reach,
                    2.0 * reach,
                    2.0 * reach,
                ));
            } else {
                clip.push(oval(to));
            }
            if k > 0 {
                clip.push(oval(plan[k - 1].0));
            }
            if let Some(g) = filled(piece(&clip)) {
                out.push(object(g, crate_default_fill(), hex(c)));
            }
        }
        return out;
    }

    let (a, b) = (
        [number("x1", 0.0), number("y1", 0.0)],
        [number("x2", 1.0), number("y2", 0.0)],
    );
    let (p1, p2) = (m.apply(a), m.apply(b));
    // Lines of equal color run across the gradient, also after a lopsided scale.
    let across = m.apply([a[0] - (b[1] - a[1]), a[1] + (b[0] - a[0])]);
    let u = [across[0] - p1[0], across[1] - p1[1]];
    let len = u[0].hypot(u[1]).max(1e-12);
    let mut n = [u[1] / len, -u[0] / len];
    let mut span = (p2[0] - p1[0]) * n[0] + (p2[1] - p1[1]) * n[1];
    if span < 0.0 {
        n = [-n[0], -n[1]];
        span = -span;
    }
    if span < 1e-6 {
        return filled(rings.to_vec())
            .map(|g| object(g, crate_default_fill(), hex(last)))
            .into_iter()
            .collect();
    }
    let along = |p: Pt| ((p[0] - p1[0]) * n[0] + (p[1] - p1[1]) * n[1]) / span;
    // Plain color before the first stop and after the last, a blend between each two.
    let far = 2.0 * reach / span + along(mid).abs() + 1.0;
    let mut parts = vec![(-far, stops[0].0, first, first)];
    parts.extend(stops.windows(2).map(|w| (w[0].0, w[1].0, w[0].1, w[1].1)));
    parts.push((stops[stops.len() - 1].0, far, last, last));
    for (from, to, ca, cb) in parts {
        if (to - from) * span < 0.05 {
            continue;
        }
        let clip = quad(
            [
                mid[0] - (along(mid) * span) * n[0],
                mid[1] - (along(mid) * span) * n[1],
            ],
            n,
            from * span,
            to * span,
            2.0 * reach,
        );
        let left = piece(&[clip]);
        let ts = || left.iter().flatten().map(|&p| along(p));
        let (t0, t1) = (
            ts().fold(f64::INFINITY, f64::min),
            ts().fold(f64::NEG_INFINITY, f64::max),
        );
        let Some(g) = filled(left.clone()) else {
            continue;
        };
        let plain = jef::palette::nearest(ca) == jef::palette::nearest(cb);
        if plain || (t1 - t0) * span < MIN_BLEND_MM {
            let mid = ((t0 + t1) / 2.0 - from) / (to - from);
            let c = if plain { ca } else { blend(ca, cb, mid) };
            out.push(object(g, crate_default_fill(), hex(c)));
            continue;
        }
        // How much of the second color there is at the two ends of this piece.
        let share = |t: f64| ((t - from) / (to - from)).clamp(0.0, 1.0);
        let spacing = |part: f64| (SOLID_MM / part.max(1e-6)).min(FAINT_MM);
        for (c, at) in [
            (ca, [1.0 - share(t0), 1.0 - share(t1)]),
            (cb, [share(t0), share(t1)]),
        ] {
            let mut stitch = crate_default_fill();
            if let StitchSpec::Fill {
                density_mm,
                density_end_mm,
                angle_deg,
                ..
            } = &mut stitch
            {
                *density_mm = spacing(at[0]);
                *density_end_mm = Some(spacing(at[1]));
                // Rows lie across the gradient, the first at its start.
                *angle_deg = (-n[0]).atan2(n[1]).to_degrees();
            }
            out.push(object(g.clone(), stitch, hex(c)));
        }
    }
    out
}

fn blend(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let mix = |i: usize| (f64::from(a[i]) * (1.0 - t) + f64::from(b[i]) * t).round() as u8;
    [mix(0), mix(1), mix(2)]
}

/// A band across direction `n`: from `from` to `to` along it as measured at `o`, and `half` to
/// each side.
fn quad(o: Pt, n: Pt, from: f64, to: f64, half: f64) -> Vec<Pt> {
    let at = |d: f64, s: f64| [o[0] + n[0] * d - n[1] * s, o[1] + n[1] * d + n[0] * s];
    vec![at(from, -half), at(to, -half), at(to, half), at(from, half)]
}

/// `stroke-dasharray` as an even number of non-negative lengths (an odd list is repeated), or
/// empty for a solid line (`none`, bad or all-zero values).
fn parse_dashes(v: &str) -> Vec<f64> {
    if v.trim() == "none" {
        return Vec::new();
    }
    let mut d: Vec<f64> = Numbers::new(&v.replace("px", "")).collect();
    if d.is_empty() || d.iter().any(|x| !x.is_finite() || *x < 0.0) || d.iter().sum::<f64>() <= 0.0
    {
        return Vec::new();
    }
    if d.len() % 2 == 1 {
        d.extend_from_within(..);
    }
    d
}

/// Cut a polyline into dashes: `dash` alternates on and off lengths (mm), starting `offset` mm
/// into the pattern. A closed path is treated as a loop. An empty pattern gives the path whole.
fn dashed(pts: &[Pt], closed: bool, dash: &[f64], offset: f64) -> Vec<(Vec<Pt>, bool)> {
    if dash.is_empty() {
        return vec![(pts.to_vec(), closed)];
    }
    let mut path = pts.to_vec();
    if closed && path.first() != path.last() {
        path.push(path[0]);
    }
    let period: f64 = dash.iter().sum();
    let mut phase = offset.rem_euclid(period);
    let mut idx = 0;
    while phase >= dash[idx] {
        phase -= dash[idx];
        idx = (idx + 1) % dash.len();
    }
    let mut left = dash[idx] - phase;
    let mut on = idx % 2 == 0;
    let mut out: Vec<(Vec<Pt>, bool)> = Vec::new();
    let mut current: Vec<Pt> = if on { vec![path[0]] } else { Vec::new() };
    for w in path.windows(2) {
        let len = dist(w[0], w[1]);
        if len < 1e-12 {
            continue;
        }
        let mut at = 0.0;
        while len - at > left {
            at += left;
            let t = at / len;
            let p = [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
            if on {
                current.push(p);
                out.push((std::mem::take(&mut current), false));
            } else {
                current = vec![p];
            }
            on = !on;
            idx = (idx + 1) % dash.len();
            left = dash[idx];
            // A zero-length "on" would loop forever on a zero period; the sum check rules that out.
            if left <= 0.0 {
                left = 1e-9;
            }
        }
        left -= len - at;
        if on {
            current.push(w[1]);
        }
    }
    if on && current.len() >= 2 {
        out.push((current, false));
    }
    out.retain(|(p, _)| p.len() >= 2);
    out
}

/// A stroke-width in user units (a bare number or px; other units are rare here).
fn parse_length_user(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches("px");
    s.parse().ok()
}

fn attr_num(n: &Node, name: &str) -> f64 {
    n.attribute(name)
        .and_then(|v| v.trim().trim_end_matches("px").parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Path data equivalent to a basic shape, for the generic route (rounded rects, odd transforms).
fn shape_path_data(n: &Node, tag: &str) -> Option<String> {
    match tag {
        "path" => n.attribute("d").map(str::to_string),
        "line" => Some(format!(
            "M{} {} L{} {}",
            attr_num(n, "x1"),
            attr_num(n, "y1"),
            attr_num(n, "x2"),
            attr_num(n, "y2")
        )),
        "polyline" | "polygon" => {
            let pts: Vec<f64> = Numbers::new(n.attribute("points")?).collect();
            if pts.len() < 4 {
                return None;
            }
            let mut d = String::new();
            for (i, p) in pts.as_chunks::<2>().0.iter().enumerate() {
                d.push_str(&format!(
                    "{}{} {} ",
                    if i == 0 { "M" } else { "L" },
                    p[0],
                    p[1]
                ));
            }
            if tag == "polygon" {
                d.push('Z');
            }
            Some(d)
        }
        "rect" => {
            let (x, y, w, h) = (
                attr_num(n, "x"),
                attr_num(n, "y"),
                attr_num(n, "width"),
                attr_num(n, "height"),
            );
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let rx = n.attribute("rx").map(|_| attr_num(n, "rx"));
            let ry = n.attribute("ry").map(|_| attr_num(n, "ry"));
            let (rx, ry) = match (rx, ry) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) => (a, a),
                (None, Some(b)) => (b, b),
                (None, None) => (0.0, 0.0),
            };
            let (rx, ry) = (rx.clamp(0.0, w / 2.0), ry.clamp(0.0, h / 2.0));
            if rx <= 0.0 || ry <= 0.0 {
                Some(format!("M{x} {y} h{w} v{h} h{} Z", -w))
            } else {
                Some(format!(
                    "M{} {y} h{} a{rx} {ry} 0 0 1 {rx} {ry} v{} a{rx} {ry} 0 0 1 {} {ry} h{} a{rx} {ry} 0 0 1 {} {} v{} a{rx} {ry} 0 0 1 {rx} {} Z",
                    x + rx,
                    w - 2.0 * rx,
                    h - 2.0 * ry,
                    -rx,
                    -(w - 2.0 * rx),
                    -rx,
                    -ry,
                    -(h - 2.0 * ry),
                    -ry
                ))
            }
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (attr_num(n, "cx"), attr_num(n, "cy"));
            let (rx, ry) = if tag == "circle" {
                let r = attr_num(n, "r");
                (r, r)
            } else {
                (attr_num(n, "rx"), attr_num(n, "ry"))
            };
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            Some(format!(
                "M{} {cy} A{rx} {ry} 0 1 1 {} {cy} A{rx} {ry} 0 1 1 {} {cy} Z",
                cx - rx,
                cx + rx,
                cx - rx
            ))
        }
        _ => None,
    }
}

fn shape(cx: &mut Ctx, node: Node, tag: &str, ctm: &Affine, style: &Style) {
    let id = node.attribute("id").map(str::to_string);
    let mut first_id = id.map(|id| {
        let n = cx.used_ids.entry(id.clone()).or_default();
        *n += 1;
        if *n == 1 { id } else { format!("{id}_{n}") }
    });

    // Axis-aligned rectangles and circles stay as editable rects/ellipses.
    let fill = style.fill_color(cx.backdrop());
    if fill.is_some()
        && style.gradient.is_none()
        && ctm.is_axis_aligned()
        && ctm.0[0] > 0.0
        && ctm.0[3] > 0.0
    {
        let simple = match tag {
            "rect" if node.attribute("rx").is_none() && node.attribute("ry").is_none() => {
                let (x, y, w, h) = (
                    attr_num(&node, "x"),
                    attr_num(&node, "y"),
                    attr_num(&node, "width"),
                    attr_num(&node, "height"),
                );
                (w > 0.0 && h > 0.0).then(|| {
                    let (a, b) = (ctm.apply([x, y]), ctm.apply([x + w, y + h]));
                    Geometry::Rect {
                        x: a[0],
                        y: a[1],
                        width: b[0] - a[0],
                        height: b[1] - a[1],
                    }
                })
            }
            "circle" | "ellipse" => {
                let (rx, ry) = if tag == "circle" {
                    let r = attr_num(&node, "r");
                    (r, r)
                } else {
                    (attr_num(&node, "rx"), attr_num(&node, "ry"))
                };
                (rx > 0.0 && ry > 0.0).then(|| {
                    let c = ctm.apply([attr_num(&node, "cx"), attr_num(&node, "cy")]);
                    Geometry::Ellipse {
                        cx: c[0],
                        cy: c[1],
                        rx: rx * ctm.0[0],
                        ry: ry * ctm.0[3],
                    }
                })
            }
            _ => None,
        };
        if let Some(geometry) = simple {
            let mut o = object(geometry, crate_default_fill(), fill.unwrap_or_default());
            o.id = first_id.take();
            cx.objects.push(o);
            stroke_simple(cx, &node, tag, ctm, style);
            return;
        }
    }

    let Some(d) = shape_path_data(&node, tag) else {
        return;
    };
    let subs = flatten_path(&d, ctm, &mut cx.warnings);
    let subs: Vec<Sub> = subs
        .into_iter()
        .map(clean)
        .filter(|s| s.pts.len() >= 2)
        .collect();
    if subs.is_empty() {
        return;
    }
    if let Some(color) = fill {
        // Fill closes every subpath; shapes under 3 points or with no area can't be filled.
        let areas: Vec<&Sub> = subs
            .iter()
            .filter(|s| s.pts.len() >= 3 && area(&s.pts).abs() > 0.01)
            .collect();
        let mut rings: Vec<Vec<Pt>> = areas.iter().map(|s| s.pts.clone()).collect();
        let mut as_drawn = true;
        if style.nonzero && rings.len() > 1 {
            // Overlapping subpaths with the same winding merge; opposite winding cuts holes.
            let merged = knockout::union_nonzero(&rings);
            let sizes = |r: &[Vec<Pt>]| {
                let mut a: Vec<f64> = r.iter().map(|r| area(r).abs()).collect();
                a.sort_by(f64::total_cmp);
                a
            };
            let (a, b) = (sizes(&rings), sizes(&merged));
            as_drawn = a.len() == b.len()
                && a.iter()
                    .zip(&b)
                    .all(|(a, b)| (a - b).abs() < 0.01 * a + 0.01);
            rings = merged;
        }
        let gradient = style
            .gradient
            .as_ref()
            .filter(|_| cx.purpose == Purpose::Artwork);
        let mut made = Vec::new();
        if let Some(id) = gradient {
            let user: Vec<Vec<Pt>> = flatten_path(&d, &Affine::IDENTITY, &mut Vec::new())
                .into_iter()
                .map(|s| s.pts)
                .collect();
            if let Some(user_box) = knockout::bbox(&user) {
                let alpha = style.fill_alpha * style.opacity;
                made = gradient_fill(cx, id, &rings, user_box, ctm, alpha);
            }
            if made.len() > 1 {
                cx.groups += 1;
                for o in &mut made {
                    o.group = Some(cx.groups);
                }
            }
            cx.warnings
                .push("gradients are approximated with a few threads".into());
        } else {
            // Keep curves as curves, unless merging has changed the outlines.
            let geometry = if as_drawn && areas.iter().any(|s| s.curved) {
                Some(Geometry::Curve {
                    paths: areas
                        .iter()
                        .map(|s| CurvePath {
                            nodes: s.nodes.clone(),
                            closed: true,
                        })
                        .collect(),
                })
            } else {
                filled(rings)
            };
            made.extend(geometry.map(|g| object(g, crate_default_fill(), color)));
        }
        if let Some(o) = made.first_mut() {
            o.id = first_id.take();
        }
        cx.objects.extend(made);
    }
    push_strokes(cx, &subs, ctm, style);
}

/// The stroke of a rect/circle that was imported as a simple filled shape.
fn stroke_simple(cx: &mut Ctx, node: &Node, tag: &str, ctm: &Affine, style: &Style) {
    if style.stroke.is_none() {
        return;
    }
    let Some(d) = shape_path_data(node, tag) else {
        return;
    };
    let subs: Vec<Sub> = flatten_path(&d, ctm, &mut cx.warnings)
        .into_iter()
        .map(clean)
        .filter(|s| s.pts.len() >= 2)
        .collect();
    push_strokes(cx, &subs, ctm, style);
}

fn push_strokes(cx: &mut Ctx, subs: &[Sub], ctm: &Affine, style: &Style) {
    let Some(color) = style.stroke_color(cx.backdrop()) else {
        return;
    };
    let stitch = stroke_stitch(style.stroke_width * ctm.scale());
    let (dash, offset) = dash_mm(style, ctm);
    for s in subs {
        if s.curved && dash.is_empty() {
            let path = CurvePath {
                nodes: s.nodes.clone(),
                closed: s.closed,
            };
            let g = Geometry::Curve { paths: vec![path] };
            cx.objects.push(object(g, stitch.clone(), color.clone()));
            continue;
        }
        for (points, closed) in dashed(&s.pts, s.closed, &dash, offset) {
            let g = Geometry::Polyline { points, closed };
            cx.objects.push(object(g, stitch.clone(), color.clone()));
        }
    }
}

/// The dash pattern and offset of a style in millimetres.
fn dash_mm(style: &Style, ctm: &Affine) -> (Vec<f64>, f64) {
    let k = ctm.scale();
    (
        style.dash.iter().map(|d| d * k).collect(),
        style.dash_offset * k,
    )
}

fn stroke_stitch(width_mm: f64) -> StitchSpec {
    if width_mm >= SATIN_MIN_MM {
        StitchSpec::Satin {
            width_mm: width_mm.min(SATIN_MAX_MM),
            density_mm: 0.4,
            underlay: false,
            underlay_kind: Default::default(),
            underlay_mm: None,
        }
    } else {
        StitchSpec::Running {
            length_mm: 2.5,
            centerline: false,
            style: Default::default(),
            motif: Default::default(),
            motif_mm: 5.0,
        }
    }
}

fn crate_default_fill() -> StitchSpec {
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg: 0.0,
        stitch_length_mm: 3.5,
        underlay: true,
        underlay_mm: None,
        underlay_edge: true,
        outline: false,
        border_mm: 0.0,
        border_density_mm: None,
        border_underlay: false,
        border_color: None,
        style: Default::default(),
        angle_end_deg: None,
        stagger: Default::default(),
        density_end_mm: None,
        inset_mm: 0.0,
        motif: Default::default(),
        motif_mm: 5.0,
    }
}

/// Drop repeated points, and a closing point equal to the first.
fn clean(mut s: Sub) -> Sub {
    s.pts.dedup_by(|a, b| dist(*a, *b) < 1e-6);
    if s.pts.len() > 2 && dist(s.pts[0], *s.pts.last().unwrap()) < 1e-6 {
        s.pts.pop();
        s.closed = true;
    }
    // The same for the nodes, keeping the handles of both copies.
    let mut nodes: Vec<CurveNode> = Vec::with_capacity(s.nodes.len());
    for n in s.nodes {
        match nodes.last_mut() {
            Some(l) if dist(l.at, n.at) < 1e-6 && l.handle_out.is_none() => {
                l.handle_out = n.handle_out
            }
            _ => nodes.push(n),
        }
    }
    if s.closed && nodes.len() > 2 && dist(nodes[0].at, nodes[nodes.len() - 1].at) < 1e-6 {
        let last = nodes.pop();
        nodes[0].handle_in = last.and_then(|l| l.handle_in);
    }
    s.nodes = nodes;
    s
}

/// Signed polygon area (shoelace).
fn area(pts: &[Pt]) -> f64 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

// ---- placement ---------------------------------------------------------------------------

fn map_points(g: &mut Geometry, f: impl Fn(Pt) -> Pt + Copy) {
    match g {
        Geometry::Polyline { points, .. } => points.iter_mut().for_each(|p| *p = f(*p)),
        Geometry::Compound { rings } => rings.iter_mut().flatten().for_each(|p| *p = f(*p)),
        Geometry::Curve { .. } => g.map_curve_points(f),
        Geometry::Rails { left, right } => left
            .iter_mut()
            .chain(right.iter_mut())
            .for_each(|p| *p = f(*p)),
        Geometry::Rect {
            x,
            y,
            width,
            height,
        } => {
            let (a, b) = (f([*x, *y]), f([*x + *width, *y + *height]));
            (*x, *y, *width, *height) = (a[0], a[1], b[0] - a[0], b[1] - a[1]);
        }
        Geometry::Ellipse { cx, cy, rx, ry } => {
            let c = f([*cx, *cy]);
            let e = f([*cx + *rx, *cy + *ry]);
            (*cx, *cy, *rx, *ry) = (c[0], c[1], e[0] - c[0], e[1] - c[1]);
        }
        Geometry::Text {
            x,
            y,
            height_mm,
            letter_spacing_mm,
            path,
            ..
        } => {
            let (o, e) = (f([*x, *y]), f([*x + 1.0, *y]));
            let scale = dist(o, e);
            [*x, *y] = o;
            *height_mm *= scale;
            *letter_spacing_mm *= scale;
            path.iter_mut().for_each(|p| *p = f(*p));
        }
    }
}

/// Center the artwork on the hoop origin, shrinking it uniformly to fit `fit_within` if needed.
fn center_and_fit(
    objects: &mut [Object],
    fit_within: Option<[f64; 2]>,
    warnings: &mut Vec<String>,
) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for o in objects.iter() {
        if let Some((l, h)) = o.geometry.bounds() {
            lo = [lo[0].min(l[0]), lo[1].min(l[1])];
            hi = [hi[0].max(h[0]), hi[1].max(h[1])];
        }
    }
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let mut scale = 1.0;
    if let Some([fw, fh]) = fit_within
        && w > 0.0
        && h > 0.0
        && (w > fw || h > fh)
    {
        scale = (fw / w).min(fh / h);
        warnings.push(format!(
            "artwork was {w:.0} x {h:.0} mm; scaled to {:.0}% to fit the hoop",
            scale * 100.0
        ));
    }
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    for o in objects.iter_mut() {
        map_points(&mut o.geometry, |p| {
            [(p[0] - mid[0]) * scale, (p[1] - mid[1]) * scale]
        });
        if let StitchSpec::Satin { width_mm, .. } = &mut o.stitch {
            *width_mm = (*width_mm * scale).max(0.3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import_ok(svg: &str) -> SvgImport {
        import(svg, &SvgOptions::default()).unwrap_or_else(|e| panic!("{e}"))
    }

    fn near(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn numbers_split_the_awkward_ways_svg_allows() {
        let v: Vec<f64> = Numbers::new("10-5 1.5.5,-.25e1 +3").collect();
        assert_eq!(v, vec![10.0, -5.0, 1.5, 0.5, -2.5, 3.0]);
        assert!(Numbers::new("abc").next().is_none());
    }

    #[test]
    fn transforms_compose_in_order() {
        let t = parse_transform("translate(10 20) scale(2)");
        assert_eq!(
            t.apply([1.0, 1.0]),
            [12.0, 22.0],
            "scale first, then translate"
        );
        let r = parse_transform("rotate(90)");
        let p = r.apply([1.0, 0.0]);
        assert!(near(p[0], 0.0, 1e-9) && near(p[1], 1.0, 1e-9));
        let about = parse_transform("rotate(180 5 5)");
        assert!(dist(about.apply([0.0, 0.0]), [10.0, 10.0]) < 1e-9);
        assert_eq!(
            parse_transform("matrix(1 0 0 1 7 8)").apply([0.0, 0.0]),
            [7.0, 8.0]
        );
        assert_eq!(parse_transform("garbage"), Affine::IDENTITY);
    }

    #[test]
    fn a_rect_imports_as_a_rect_in_mm() {
        // 100x50 user units on a 100x50 mm canvas (viewBox scales 1:1).
        let r = import_ok(
            r##"<svg width="100mm" height="50mm" viewBox="0 0 100 50"><rect x="10" y="5" width="30" height="20" fill="#ff0000"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 1);
        let Geometry::Rect { width, height, .. } = r.objects[0].geometry else {
            panic!("{:?}", r.objects[0].geometry)
        };
        assert!(near(width, 30.0, 1e-9) && near(height, 20.0, 1e-9));
        assert_eq!(r.objects[0].color, ColorSpec::Hex("#ff0000".into()));
        assert!(matches!(r.objects[0].stitch, StitchSpec::Fill { .. }));
    }

    #[test]
    fn viewbox_and_units_set_the_scale_and_the_result_is_centered() {
        // 200 user units shown 50 mm wide: 0.25 mm per unit. A 100x100 square -> 25 mm.
        let r = import_ok(
            r##"<svg width="50mm" height="50mm" viewBox="0 0 200 200"><rect x="50" y="50" width="100" height="100"/></svg>"##,
        );
        let Geometry::Rect {
            x,
            y,
            width,
            height,
        } = r.objects[0].geometry
        else {
            panic!()
        };
        assert!(near(width, 25.0, 1e-9) && near(height, 25.0, 1e-9));
        assert!(
            near(x, -12.5, 1e-9) && near(y, -12.5, 1e-9),
            "centered on the origin: ({x}, {y})"
        );
    }

    #[test]
    fn plain_pixels_are_96_per_inch() {
        let r = import_ok(
            r##"<svg xmlns="http://www.w3.org/2000/svg"><rect width="96" height="96"/></svg>"##,
        );
        let Geometry::Rect { width, .. } = r.objects[0].geometry else {
            panic!()
        };
        assert!(near(width, 25.4, 1e-9));
    }

    #[test]
    fn circles_and_ellipses_stay_editable() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><circle cx="50" cy="50" r="20"/><ellipse cx="20" cy="20" rx="10" ry="5" fill="blue"/></svg>"##,
        );
        assert!(
            matches!(r.objects[0].geometry, Geometry::Ellipse { rx, ry, .. } if near(rx, 20.0, 1e-9) && near(ry, 20.0, 1e-9))
        );
        assert!(
            matches!(r.objects[1].geometry, Geometry::Ellipse { rx, ry, .. } if near(rx, 10.0, 1e-9) && near(ry, 5.0, 1e-9))
        );
    }

    #[test]
    fn path_commands_relative_absolute_and_implicit() {
        // A triangle drawn with M, relative l (with an implicit repeated pair), and z.
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10 l20 0 0 20 z" fill="black"/></svg>"##,
        );
        let Geometry::Polyline { points, closed } = &r.objects[0].geometry else {
            panic!()
        };
        assert!(*closed);
        assert_eq!(points.len(), 3);
        let w = points.iter().map(|p| p[0]).fold(f64::MIN, f64::max)
            - points.iter().map(|p| p[0]).fold(f64::MAX, f64::min);
        assert!(near(w, 20.0, 1e-9));
        // H/V shorthand and the same shape written absolutely give the same outline.
        let r2 = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10 H30 V30 Z"/></svg>"##,
        );
        assert_eq!(r2.objects[0].geometry, r.objects[0].geometry);
    }

    #[test]
    fn cubic_curves_are_flattened_and_stay_on_the_curve() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M0 50 C0 0 100 0 100 50" fill="none" stroke="black"/></svg>"##,
        );
        let Geometry::Curve { paths } = &r.objects[0].geometry else {
            panic!()
        };
        assert_eq!(paths[0].nodes.len(), 2, "kept as one editable curve");
        let (points, closed) = r.objects[0].geometry.to_points();
        assert!(!closed);
        assert!(points.len() > 20, "{} points", points.len());
        // The curve's apex is at t=0.5: y = 50 - 37.5 = 12.5 (before centering).
        let top = points.iter().map(|p| p[1]).fold(f64::MAX, f64::min);
        let bottom = points.iter().map(|p| p[1]).fold(f64::MIN, f64::max);
        assert!(near(bottom - top, 37.5, 0.1), "height {}", bottom - top);
        // No segment is longer than the flatten length (plus slack).
        for w in points.windows(2) {
            assert!(dist(w[0], w[1]) < 2.0);
        }
    }

    #[test]
    fn arcs_follow_the_circle() {
        // A half circle of radius 10 from (0,0) to (20,0), bulging toward -y (sweep flag 1).
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M0 0 A10 10 0 0 1 20 0" fill="none" stroke="black"/></svg>"##,
        );
        let (points, _) = r.objects[0].geometry.to_points();
        let (lo_x, hi_x) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        let (lo_y, hi_y) = points
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
        assert!(
            near(hi_x - lo_x, 20.0, 1e-6) && near(hi_y - lo_y, 10.0, 0.05),
            "{} x {}",
            hi_x - lo_x,
            hi_y - lo_y
        );
        // The chord sits at the larger y (the arc bulges up), so the center is on the chord.
        let center = [(lo_x + hi_x) / 2.0, hi_y];
        for p in points {
            assert!(
                near(dist(p, center), 10.0, 0.02),
                "{p:?} is {} from the center",
                dist(p, center)
            );
        }
    }

    #[test]
    fn packed_arc_flags_parse() {
        // "a1 1 0 00.5.5" packs the two flags against the coordinates.
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10a1 1 0 00.5.5L20 20" fill="none" stroke="black"/></svg>"##,
        );
        let (points, _) = r.objects[0].geometry.to_points();
        assert!(points.len() > 3);
    }

    #[test]
    fn holes_become_one_compound_shape() {
        // A square with a square hole, as one path with two subpaths.
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M0 0H40V40H0Z M10 10V30H30V10Z"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 1);
        let Geometry::Compound { rings } = &r.objects[0].geometry else {
            panic!("{:?}", r.objects[0].geometry)
        };
        assert_eq!(rings.len(), 2);
    }

    #[test]
    fn imported_holes_stay_open_when_stitched() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M0 0H40V40H0Z M10 10V30H30V10Z" fill="#000"/></svg>"##,
        );
        let project = crate::model::Project {
            objects: r.objects,
            ..crate::model::Project::from_json(r#"{"objects":[]}"#).unwrap()
        };
        let c = crate::compile::compile(&project).unwrap();
        // The hole spans the middle 20 mm of a 40 mm square centered on the origin.
        let mut prev: Option<(i32, i32)> = None;
        for op in &c.design.ops {
            if let jef::Op::Stitch { x, y } = *op {
                if let Some((px, py)) = prev {
                    let (mx, my) = ((x + px) as f64 / 20.0, (y + py) as f64 / 20.0);
                    assert!(
                        !(mx.abs() < 9.5 && my.abs() < 9.5),
                        "stitch inside the hole at ({mx}, {my})"
                    );
                }
                prev = Some((x, y));
            } else {
                prev = None;
            }
        }
    }

    #[test]
    fn groups_transform_and_inherit_style() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100">
            <g transform="translate(10 0)" fill="#00ff00"><rect width="10" height="10"/><rect x="20" width="10" height="10" fill="red"/></g></svg>"##,
        );
        assert_eq!(r.objects.len(), 2);
        assert_eq!(
            r.objects[0].color,
            ColorSpec::Hex("#00ff00".into()),
            "inherited from the group"
        );
        assert_eq!(
            r.objects[1].color,
            ColorSpec::Hex("#ff0000".into()),
            "overridden"
        );
        let (Geometry::Rect { x: a, .. }, Geometry::Rect { x: b, .. }) =
            (&r.objects[0].geometry, &r.objects[1].geometry)
        else {
            panic!()
        };
        assert!(near(b - a, 20.0, 1e-9));
    }

    #[test]
    fn style_attributes_and_colors_are_understood() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100">
            <rect width="10" height="10" style="fill:rgb(255, 128, 0);stroke:none"/>
            <rect width="10" height="10" fill="#0f0"/>
            <rect width="10" height="10" fill="steelblue"/>
            <rect width="10" height="10" fill="rgb(100%,0%,0%)"/></svg>"##,
        );
        let colors: Vec<_> = r.objects.iter().map(|o| o.color.clone()).collect();
        assert_eq!(colors[0], ColorSpec::Hex("#ff8000".into()));
        assert_eq!(colors[1], ColorSpec::Hex("#00ff00".into()));
        assert_eq!(colors[2], ColorSpec::Hex("#4682b4".into()));
        assert_eq!(colors[3], ColorSpec::Hex("#ff0000".into()));
    }

    #[test]
    fn strokes_become_running_or_satin_by_width() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100">
            <path d="M0 0 L50 0" fill="none" stroke="black" stroke-width="0.5"/>
            <path d="M0 10 L50 10" fill="none" stroke="black" stroke-width="3"/></svg>"##,
        );
        assert!(matches!(r.objects[0].stitch, StitchSpec::Running { .. }));
        let StitchSpec::Satin { width_mm, .. } = r.objects[1].stitch else {
            panic!("{:?}", r.objects[1].stitch)
        };
        assert!(near(width_mm, 3.0, 1e-9));
    }

    #[test]
    fn a_shape_with_fill_and_stroke_gives_both_objects_fill_first() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M0 0H20V20H0Z" fill="red" stroke="blue" stroke-width="2"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 2);
        assert!(matches!(r.objects[0].stitch, StitchSpec::Fill { .. }));
        assert!(matches!(r.objects[1].stitch, StitchSpec::Satin { .. }));
        assert!(matches!(
            &r.objects[1].geometry,
            Geometry::Polyline { closed: true, .. }
        ));
    }

    #[test]
    fn fill_none_and_hidden_elements_are_skipped() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100">
            <rect width="10" height="10" fill="none"/>
            <rect width="10" height="10" display="none"/>
            <rect width="20" height="20" fill="red"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 1);
    }

    #[test]
    fn rounded_rects_polygons_and_lines_import() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100">
            <rect width="40" height="20" rx="5" fill="black"/>
            <polygon points="0,0 10,0 5,10" fill="black"/>
            <polyline points="0,0 10,10 20,0" fill="none" stroke="black"/>
            <line x1="0" y1="0" x2="30" y2="0" stroke="black"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 4);
        // The rounded rect is a curve with a node at each end of its four corners.
        let Geometry::Curve { paths } = &r.objects[0].geometry else {
            panic!("{:?}", r.objects[0].geometry)
        };
        assert_eq!(paths[0].nodes.len(), 8);
        assert!(r.objects[0].geometry.to_points().0.len() > 20);
    }

    #[test]
    fn rotated_rects_become_polylines_with_the_right_size() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><rect width="20" height="10" transform="rotate(90)"/></svg>"##,
        );
        let (lo, hi) = r.objects[0].geometry.bounds().unwrap();
        assert!(near(hi[0] - lo[0], 10.0, 1e-6) && near(hi[1] - lo[1], 20.0, 1e-6));
    }

    #[test]
    fn gradients_use_the_first_stop_and_warn() {
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><defs><linearGradient id="g"><stop offset="0" stop-color="#123456"/><stop offset="1" stop-color="#ffffff"/></linearGradient></defs>
            <rect width="10" height="10" fill="url(#g)"/></svg>"##,
        );
        assert_eq!(r.objects[0].color, ColorSpec::Hex("#123456".into()));
        assert!(
            r.warnings.iter().any(|w| w.contains("gradient")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn use_references_are_followed_and_unsupported_content_is_reported() {
        let r = import_ok(
            r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink" width="100mm" height="100mm" viewBox="0 0 100 100">
            <defs><rect id="box" width="10" height="10"/></defs>
            <use xlink:href="#box" x="5" y="5" fill="red"/><use href="#box" x="30"/><image width="5" height="5"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 2);
        let (Geometry::Rect { x: a, y: ay, .. }, Geometry::Rect { x: b, .. }) =
            (&r.objects[0].geometry, &r.objects[1].geometry)
        else {
            panic!()
        };
        assert!(near(b - a, 25.0, 1e-9) && near(*ay, a - 0.0 + (*ay - *a), 1e-9));
        assert!(r.warnings.iter().any(|w| w.contains("image")));
    }

    #[test]
    fn large_artwork_is_scaled_to_fit_the_hoop() {
        let svg = r##"<svg width="300mm" height="150mm" viewBox="0 0 300 150"><rect width="300" height="150"/></svg>"##;
        let r = import(
            svg,
            &SvgOptions {
                fit_within: Some([100.0, 100.0]),
            },
        )
        .unwrap();
        let (lo, hi) = r.objects[0].geometry.bounds().unwrap();
        assert!(near(hi[0] - lo[0], 100.0, 1e-9) && near(hi[1] - lo[1], 50.0, 1e-9));
        assert!(r.warnings.iter().any(|w| w.contains("scaled")));
        // Small artwork is left alone.
        let small = import(r##"<svg width="20mm" height="20mm" viewBox="0 0 20 20"><rect width="20" height="20"/></svg>"##, &SvgOptions { fit_within: Some([100.0, 100.0]) }).unwrap();
        let (lo, hi) = small.objects[0].geometry.bounds().unwrap();
        assert!(near(hi[0] - lo[0], 20.0, 1e-9));
    }

    #[test]
    fn bad_input_is_a_clear_error() {
        assert!(import("not xml", &SvgOptions::default()).is_err());
        assert!(import("<html/>", &SvgOptions::default()).is_err());
        let e = import(
            r##"<svg><rect width="0" height="0"/></svg>"##,
            &SvgOptions::default(),
        )
        .unwrap_err();
        assert!(e.to_string().contains("no shapes"));
    }

    #[test]
    fn imported_objects_compile_to_stitches() {
        let r = import_ok(
            r##"<svg width="60mm" height="60mm" viewBox="0 0 60 60">
            <circle cx="30" cy="30" r="20" fill="#cc0000" stroke="#000" stroke-width="2"/>
            <path d="M10 50 C20 40 40 60 50 50" fill="none" stroke="#00c" stroke-width="0.6"/></svg>"##,
        );
        let project = crate::model::Project {
            objects: r.objects,
            ..crate::model::Project::from_json(r#"{"settings":{"trim_jumps":true},"objects":[]}"#)
                .unwrap()
        };
        let c = crate::compile::compile(&project).unwrap();
        assert!(c.stats.stitches > 1000, "{} stitches", c.stats.stitches);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    }

    const HEAD: &str = r#"<svg width="100mm" height="100mm" viewBox="0 0 100 100">"#;

    fn color_of(r: &SvgImport, i: usize) -> String {
        match &r.objects[i].color {
            ColorSpec::Hex(h) => h.clone(),
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn style_sheets_color_shapes_by_tag_class_and_id() {
        let svg = format!(
            r##"{HEAD}<style>
                /* all rects */
                rect {{ fill: #111111 }}
                .red {{ fill: #ff0000 }}
                #special, .also {{ fill: #00ff00; }}
                rect.blue.big {{ fill: #0000ff }}
                @media print {{ rect {{ fill: #abcdef }} }}
              </style>
              <rect x="0" y="0" width="10" height="10"/>
              <rect class="red" x="20" y="0" width="10" height="10"/>
              <rect id="special" class="red" x="40" y="0" width="10" height="10"/>
              <rect class="also" x="60" y="0" width="10" height="10"/>
              <rect class="blue big" x="80" y="0" width="10" height="10"/>
              <rect class="blue" x="0" y="20" width="10" height="10"/>
              <rect class="red" style="fill:#123456" x="20" y="20" width="10" height="10"/>
              <rect class="red" fill="#654321" x="40" y="20" width="10" height="10"/>
            </svg>"##
        );
        let r = import_ok(&svg);
        let colors: Vec<String> = (0..r.objects.len()).map(|i| color_of(&r, i)).collect();
        assert_eq!(
            colors,
            vec![
                "#111111", "#ff0000", "#00ff00", "#00ff00", "#0000ff", "#111111", "#123456",
                "#ff0000"
            ],
            "tag < class < id; inline style wins; a stylesheet beats a presentation attribute"
        );
    }

    #[test]
    fn unsupported_css_selectors_are_reported_not_applied() {
        let svg = format!(
            r##"{HEAD}<style>g > rect {{ fill: #ff0000 }} rect:hover {{ fill: #00ff00 }}</style>
               <g><rect x="0" y="0" width="10" height="10" fill="#000000"/></g></svg>"##
        );
        let r = import_ok(&svg);
        assert_eq!(color_of(&r, 0), "#000000");
        assert!(
            r.warnings.iter().any(|w| w.contains("CSS rule")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn nonzero_merges_overlapping_subpaths_and_evenodd_cuts_the_overlap_out() {
        // Two overlapping squares, both clockwise.
        let path = "M0 0H30V30H0Z M15 15H45V45H15Z";
        let one = |rule: &str| {
            let r = import_ok(&format!(
                r##"{HEAD}<path d="{path}" fill="#000000" fill-rule="{rule}"/></svg>"##
            ));
            assert_eq!(r.objects.len(), 1);
            r.objects.into_iter().next().unwrap().geometry
        };
        // Nonzero: one merged outline (an L-ish union of 8 corners), no hole.
        match one("nonzero") {
            Geometry::Polyline { points, closed } => {
                assert!(closed && points.len() == 8, "{points:?}")
            }
            g => panic!("{g:?}"),
        }
        // Even-odd keeps both squares as rings, so the overlap is a hole when filled.
        match one("evenodd") {
            Geometry::Compound { rings } => assert_eq!(rings.len(), 2),
            g => panic!("{g:?}"),
        }
        // Opposite winding makes a hole under nonzero too.
        let donut = import_ok(&format!(
            r##"{HEAD}<path d="M0 0H40V40H0Z M10 10V30H30V10Z" fill="#000000"/></svg>"##
        ));
        match &donut.objects[0].geometry {
            Geometry::Compound { rings } => assert_eq!(rings.len(), 2),
            g => panic!("{g:?}"),
        }
        // fill-rule from a style sheet works too.
        let sheet = import_ok(&format!(
            r##"{HEAD}<style>.eo {{ fill-rule: evenodd }}</style><path class="eo" d="{path}"/></svg>"##
        ));
        assert!(matches!(
            sheet.objects[0].geometry,
            Geometry::Compound { .. }
        ));
    }

    #[test]
    fn dashed_strokes_become_one_line_per_dash() {
        let r = import_ok(&format!(
            r##"{HEAD}<path d="M0 10H50" fill="none" stroke="#000000" stroke-width="0.5" stroke-dasharray="5 5"/></svg>"##
        ));
        // 50 mm of 5 on / 5 off: five dashes.
        assert_eq!(r.objects.len(), 5, "{:?}", r.objects.len());
        for o in &r.objects {
            let Geometry::Polyline { points, closed } = &o.geometry else {
                panic!()
            };
            assert!(!closed && points.len() == 2);
            assert!((dist(points[0], points[1]) - 5.0).abs() < 1e-6);
        }
        // An offset shifts the pattern: starting 3 mm in leaves a 2 mm first dash.
        let r = import_ok(&format!(
            r##"{HEAD}<path d="M0 10H50" fill="none" stroke="#000000" stroke-width="0.5" stroke-dasharray="5 5" stroke-dashoffset="3"/></svg>"##
        ));
        let Geometry::Polyline { points, .. } = &r.objects[0].geometry else {
            panic!()
        };
        assert!(
            (dist(points[0], points[1]) - 2.0).abs() < 1e-6,
            "{points:?}"
        );
        // none and zero patterns stay solid; an odd list repeats.
        assert!(parse_dashes("none").is_empty() && parse_dashes("0 0").is_empty());
        assert_eq!(parse_dashes("3 1 2"), vec![3.0, 1.0, 2.0, 3.0, 1.0, 2.0]);
        // A closed shape's dashes follow the loop.
        let sq = import_ok(&format!(
            r##"{HEAD}<rect x="10" y="10" width="20" height="20" fill="none" stroke="#000000" stroke-width="0.5" stroke-dasharray="10 10"/></svg>"##
        ));
        assert_eq!(sq.objects.len(), 4, "80 mm perimeter, 10 on / 10 off");
    }

    fn size(o: &Object) -> Pt {
        let (lo, hi) = o.geometry.bounds().unwrap();
        [hi[0] - lo[0], hi[1] - lo[1]]
    }

    fn doc(body: &str) -> SvgImport {
        import_ok(&format!(
            r#"<svg width="100mm" height="100mm" viewBox="0 0 100 100">{body}</svg>"#
        ))
    }

    #[test]
    fn text_stays_text_and_keeps_its_size_and_place() {
        let r = doc(
            r##"<rect width="100" height="100" fill="none" stroke="black"/>
            <text x="50" y="40" font-size="20" text-anchor="middle" font-weight="bold" fill="red">Hi
              <tspan>there</tspan><tspan x="20" y="80" font-size="10">Low</tspan></text>"##,
        );
        let texts: Vec<_> = r
            .objects
            .iter()
            .filter_map(|o| match &o.geometry {
                Geometry::Text {
                    text,
                    x,
                    y,
                    height_mm,
                    align,
                    font,
                    ..
                } => Some((text.as_str(), *x, *y, *height_mm, *align, *font)),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        let (t, x, y, h, align, font) = texts[0];
        assert_eq!(
            (t, align, font),
            ("Hi there", Align::Center, Font::SansBold)
        );
        assert!(near(x, 0.0, 1e-6) && near(y, -10.0, 1e-6), "{x} {y}");
        assert!(near(h, 14.4, 0.01), "{h}");
        let (t, x, y, h, ..) = texts[1];
        assert_eq!(t, "Low");
        assert!(near(x, -30.0, 1e-6) && near(y, 30.0, 1e-6) && near(h, 7.2, 0.01));
        assert!(r.warnings.iter().any(|w| w.contains("font")));
    }

    #[test]
    fn text_shrinks_with_the_artwork() {
        let svg = r##"<svg width="200mm" height="200mm" viewBox="0 0 200 200"><rect width="200" height="200"/><text x="0" y="100" font-size="20">A</text></svg>"##;
        let fit = SvgOptions {
            fit_within: Some([100.0, 100.0]),
        };
        let r = import(svg, &fit).unwrap();
        let Geometry::Text { height_mm, x, .. } = r.objects[1].geometry else {
            panic!()
        };
        assert!(near(height_mm, 7.2, 0.01) && near(x, -50.0, 0.01));
    }

    #[test]
    fn clip_paths_cut_fills_and_lines() {
        let r = doc(
            r##"<defs><clipPath id="c"><rect x="10" y="10" width="20" height="20"/></clipPath></defs>
            <g clip-path="url(#c)"><rect width="100" height="100" fill="red"/>
            <line x1="0" y1="20" x2="100" y2="20" stroke="blue"/>
            <rect x="12" y="12" width="5" height="5" fill="green"/>
            <rect x="50" y="50" width="5" height="5"/></g>"##,
        );
        assert_eq!(r.objects.len(), 3, "{:?}", r.objects);
        let s = size(&r.objects[0]);
        assert!(near(s[0], 20.0, 0.01) && near(s[1], 20.0, 0.01));
        assert!(near(size(&r.objects[1])[0], 20.0, 0.5));
        assert!(matches!(r.objects[2].geometry, Geometry::Rect { .. }));
    }

    #[test]
    fn masks_show_what_is_under_white() {
        let r = doc(
            r##"<mask id="m"><rect width="100" height="100" fill="white"/>
            <rect x="20" y="20" width="10" height="10" fill="black"/></mask>
            <rect width="50" height="50" mask="url(#m)"/>"##,
        );
        let rings = r.objects[0].geometry.rings();
        assert_eq!(rings.len(), 2, "the black square is a hole");
    }

    #[test]
    fn opacity_fades_colors_and_hides_the_invisible() {
        let r = doc(
            r##"<g opacity="0.5"><rect width="9" height="9" fill="#000000"/></g>
            <rect width="9" height="9" fill-opacity="0"/>
            <rect width="9" height="9" fill="rgba(255,0,0,0.5)"/>"##,
        );
        assert_eq!(r.objects.len(), 2);
        assert_eq!(color_of(&r, 0), "#808080");
        assert_eq!(color_of(&r, 1), "#ff8080");
    }

    #[test]
    fn a_linear_gradient_blends_two_threads_across_the_shape() {
        let r = doc(
            r##"<linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="100%" stop-color="#0000ff"/></linearGradient>
            <rect width="40" height="20" fill="url(#g)"/>"##,
        );
        assert_eq!(r.objects.len(), 2);
        assert!(r.objects[0].group.is_some() && r.objects[0].group == r.objects[1].group);
        let p = crate::Project {
            objects: r.objects,
            ..crate::Project::from_json(r#"{"version":1,"hoop":"110x110","objects":[]}"#).unwrap()
        };
        let blocks = crate::generate::plan(&p).unwrap();
        // Red is denser at the left, blue at the right.
        let left = |b: &crate::generate::Block| {
            let pts: Vec<Pt> = b.runs.iter().flat_map(|r| r.pts.clone()).collect();
            pts.iter().filter(|p| p[0] < -5.0).count() as f64
                / pts.iter().filter(|p| p[0] > 5.0).count() as f64
        };
        assert!(left(&blocks[0]) > 1.5, "{}", left(&blocks[0]));
        assert!(left(&blocks[1]) < 0.67, "{}", left(&blocks[1]));
    }

    #[test]
    fn a_radial_gradient_becomes_rings_that_cover_the_shape_once() {
        let r = doc(
            r##"<radialGradient id="g"><stop offset="0" stop-color="white"/><stop offset="1" stop-color="#0000ff"/></radialGradient>
            <circle cx="50" cy="50" r="20" fill="url(#g)"/>"##,
        );
        assert!(r.objects.len() >= 3, "{}", r.objects.len());
        let total: f64 = r
            .objects
            .iter()
            .map(|o| {
                let mut a: Vec<f64> = o
                    .geometry
                    .rings()
                    .iter()
                    .map(|r| area(&r.0).abs())
                    .collect();
                a.sort_by(f64::total_cmp);
                a.pop().unwrap() - a.iter().sum::<f64>()
            })
            .sum();
        assert!(near(total, std::f64::consts::PI * 400.0, 10.0), "{total}");
    }
}
