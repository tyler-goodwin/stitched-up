//! Import vector artwork from SVG into project objects.
//!
//! Supported: `<path>` (all commands, including arcs), `<rect>` (with rounded corners),
//! `<circle>`, `<ellipse>`, `<line>`, `<polyline>`, `<polygon>`, nested `<g>`, `transform`s,
//! the `viewBox` and physical units, `fill`/`stroke`/`stroke-width` (as attributes or in a
//! `style`, or a `<style>` sheet with simple selectors), hex/rgb()/named colors, `display:none`,
//! `fill-rule`, `stroke-dasharray`, and `<use>` of local ids. Curves are flattened to polylines.
//! A filled shape with several subpaths becomes one compound shape, so holes stay open (the
//! `nonzero` rule, the SVG default, merges overlapping subpaths first). Fills become fill stitches;
//! strokes become running stitches, or satin when the stroke is wide; dashed strokes become a
//! separate stitch line per dash.
//!
//! Not supported (reported as warnings): text, images, gradients (the first stop's color is used),
//! patterns, clipping, masks, filters, opacity, line joins and caps, and CSS beyond tag, `.class`
//! and `#id` selectors (comma lists and compounds like `path.a` work).

use crate::error::Error;
use crate::model::{ColorSpec, Geometry, Object, StitchSpec};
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
struct Sub {
    pts: Vec<Pt>,
    closed: bool,
}

fn cubic(p0: Pt, p1: Pt, p2: Pt, p3: Pt, t: f64) -> Pt {
    let u = 1.0 - t;
    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    [
        a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
        a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
    ]
}

fn dist(a: Pt, b: Pt) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Flatten path data. Control points are mapped through `ctm` first (Béziers are affine
/// invariant), so the output is in mm and the segment length is measured in mm.
fn flatten_path(d: &str, ctm: &Affine, warnings: &mut Vec<String>) -> Vec<Sub> {
    let mut subs: Vec<Sub> = Vec::new();
    let mut cur_pts: Vec<Pt> = Vec::new();
    let mut nums = Numbers::new(d);
    // Current point, subpath start, last cubic/quad control point (all in user space).
    let (mut cur, mut start) = ([0.0, 0.0], [0.0, 0.0]);
    let mut last_ctrl: Option<(Pt, bool)> = None; // (control point, was_cubic)
    let mut cmd = b' ';
    let to = |p: Pt| ctm.apply(p);

    macro_rules! finish {
        ($closed:expr) => {
            if !cur_pts.is_empty() {
                subs.push(Sub {
                    pts: std::mem::take(&mut cur_pts),
                    closed: $closed,
                });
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
                if !cur_pts.is_empty() {
                    finish!(true);
                }
                cur = start;
                last_ctrl = None;
                // Drawing may continue from the start point without a new moveto.
                cur_pts.clear();
            }
            b'M' => {
                let Some(p) = pair(&mut nums) else { break };
                finish!(false);
                (cur, start) = (p, p);
                cur_pts.push(to(p));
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
                if cur_pts.is_empty() {
                    cur_pts.push(to(cur));
                }
                cur_pts.push(to(p));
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
                let (p0, p1, p2, p3) = (to(cur), to(c1), to(c2), to(end));
                let length = dist(p0, p1) + dist(p1, p2) + dist(p2, p3);
                let n = ((length / FLATTEN_MM).ceil() as usize).clamp(2, 400);
                if cur_pts.is_empty() {
                    cur_pts.push(p0);
                }
                for k in 1..=n {
                    cur_pts.push(cubic(p0, p1, p2, p3, k as f64 / n as f64));
                }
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
                let arc = arc_points(cur, e, rx.abs(), ry.abs(), rot, large, sweep);
                if cur_pts.is_empty() {
                    cur_pts.push(to(cur));
                }
                let scale = ctm.scale().max(1e-9);
                for (k, p) in arc.iter().enumerate() {
                    let _ = (k, scale);
                    cur_pts.push(to(*p));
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

/// Points along an SVG elliptical arc from `p0` to `p1` (endpoint parameterization, SVG 1.1
/// appendix F.6.5), excluding `p0` and including `p1`. Samples are dense enough that the chord
/// is short in user units relative to the radii; callers' CTM scaling then keeps it fine.
fn arc_points(
    p0: Pt,
    p1: Pt,
    mut rx: f64,
    mut ry: f64,
    rot_deg: f64,
    large: bool,
    sweep: bool,
) -> Vec<Pt> {
    if p0 == p1 {
        return Vec::new();
    }
    if rx < 1e-9 || ry < 1e-9 {
        return vec![p1];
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
    // About one sample per FLATTEN_MM-ish of arc, assuming a user unit is near a millimetre; the
    // floor keeps small arcs smooth. (Callers with large scale changes still get >= 12 samples.)
    let radius = rx.max(ry);
    let n = ((dtheta.abs() * radius / 0.25).ceil() as usize).clamp(12, 720);
    let mut out = Vec::with_capacity(n);
    for k in 1..=n {
        let t = theta1 + dtheta * k as f64 / n as f64;
        let (ex, ey) = (rx * t.cos(), ry * t.sin());
        out.push([cos_r * ex - sin_r * ey + cx, sin_r * ex + cos_r * ey + cy]);
    }
    if let Some(last) = out.last_mut() {
        *last = p1; // land exactly on the endpoint
    }
    out
}

// ---- styles and colors -------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Style {
    fill: Option<String>,
    stroke: Option<String>,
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
            stroke: None,
            stroke_width: 1.0,
            nonzero: true,
            dash: Vec::new(),
            dash_offset: 0.0,
        }
    }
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
            return if s == "*" { Some(Selector::default()) } else { None };
        }
        let mut sel = Selector::default();
        let mut cur = String::new();
        let mut kind = 't';
        let mut flush = |kind: char, cur: &mut String, sel: &mut Selector| {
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
            && self.id.as_deref().is_none_or(|i| n.attribute("id") == Some(i))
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
            .map(|(k, v)| (k.trim().to_string(), v.replace("!important", "").trim().to_string()))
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
            6 if hex.chars().all(|c| c.is_ascii_hexdigit()) => Some(lower),
            3 if hex.chars().all(|c| c.is_ascii_hexdigit()) => {
                let c: Vec<char> = hex.chars().collect();
                Some(format!("#{0}{0}{1}{1}{2}{2}", c[0], c[1], c[2]))
            }
            _ => None,
        };
    }
    if let Some(args) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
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
    if let Some(rest) = lower.strip_prefix("url(") {
        // A gradient or pattern: use the first stop's color, and say so.
        let id = rest
            .trim_end_matches(')')
            .trim()
            .trim_matches(['"', '\''])
            .trim_start_matches('#');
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
    let (w, h) = jef::Hoop::from(project.hoop).size_mm();
    let fit = Some([w * 0.9, h * 0.9]);
    let imported = import(svg, &SvgOptions { fit_within: fit })?;
    let n = imported.objects.len();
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
    if let Some(v) = cx.prop(&node, "fill") {
        style.fill = parse_color(&v, cx.doc, &mut cx.warnings);
    }
    if let Some(v) = cx.prop(&node, "stroke") {
        style.stroke = parse_color(&v, cx.doc, &mut cx.warnings);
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
    for unsupported in ["clip-path", "mask", "filter"] {
        if cx.prop(&node, unsupported).is_some_and(|v| v != "none") {
            cx.warnings.push(format!("{unsupported} is ignored"));
        }
    }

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
        "text" | "image" | "foreignObject" | "tspan" => {
            *cx.skipped.entry(tag.to_string()).or_default() += 1;
        }
        _ => {}
    }
}

/// `stroke-dasharray` as an even number of non-negative lengths (an odd list is repeated), or
/// empty for a solid line (`none`, bad or all-zero values).
fn parse_dashes(v: &str) -> Vec<f64> {
    if v.trim() == "none" {
        return Vec::new();
    }
    let mut d: Vec<f64> = Numbers::new(&v.replace("px", "")).collect();
    if d.is_empty() || d.iter().any(|x| !x.is_finite() || *x < 0.0) || d.iter().sum::<f64>() <= 0.0 {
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
            let p = [w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t];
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
    if style.fill.is_some() && ctm.is_axis_aligned() && ctm.0[0] > 0.0 && ctm.0[3] > 0.0 {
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
            cx.objects.push(Object {
                id: first_id.take(),
                group: None,
                geometry,
                stitch: crate_default_fill(),
                color: ColorSpec::Hex(style.fill.clone().unwrap()),
            });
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
    if let Some(color) = &style.fill {
        // Fill closes every subpath; shapes under 3 points or with no area can't be filled.
        let mut rings: Vec<Vec<Pt>> = subs
            .iter()
            .filter(|s| s.pts.len() >= 3 && area(&s.pts).abs() > 0.01)
            .map(|s| s.pts.clone())
            .collect();
        if style.nonzero && rings.len() > 1 {
            // Overlapping subpaths with the same winding merge; opposite winding cuts holes.
            rings = crate::knockout::union_nonzero(&rings);
        }
        let geometry = match rings.len() {
            0 => None,
            1 => Some(Geometry::Polyline {
                points: rings[0].clone(),
                closed: true,
            }),
            _ => Some(Geometry::Compound { rings }),
        };
        if let Some(geometry) = geometry {
            cx.objects.push(Object {
                id: first_id.take(),
                group: None,
                geometry,
                stitch: crate_default_fill(),
                color: ColorSpec::Hex(color.clone()),
            });
        }
    }
    if let Some(color) = &style.stroke {
        let width_mm = style.stroke_width * ctm.scale();
        let (dash, offset) = dash_mm(style, ctm);
        for s in &subs {
            for (points, closed) in dashed(&s.pts, s.closed, &dash, offset) {
                cx.objects.push(Object {
                    id: None,
                    group: None,
                    geometry: Geometry::Polyline { points, closed },
                    stitch: stroke_stitch(width_mm),
                    color: ColorSpec::Hex(color.clone()),
                });
            }
        }
    }
}

/// The stroke of a rect/circle that was imported as a simple filled shape.
fn stroke_simple(cx: &mut Ctx, node: &Node, tag: &str, ctm: &Affine, style: &Style) {
    let Some(color) = &style.stroke else { return };
    let Some(d) = shape_path_data(node, tag) else {
        return;
    };
    let width_mm = style.stroke_width * ctm.scale();
    let (dash, offset) = dash_mm(style, ctm);
    for s in flatten_path(&d, ctm, &mut cx.warnings)
        .into_iter()
        .map(clean)
        .filter(|s| s.pts.len() >= 2)
    {
        for (points, closed) in dashed(&s.pts, s.closed, &dash, offset) {
            cx.objects.push(Object {
                id: None,
                group: None,
                geometry: Geometry::Polyline { points, closed },
                stitch: stroke_stitch(width_mm),
                color: ColorSpec::Hex(color.clone()),
            });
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
    }
    }
}

fn crate_default_fill() -> StitchSpec {
    StitchSpec::Fill {
        density_mm: 0.4,
        angle_deg: 0.0,
        stitch_length_mm: 3.5,
        underlay: false,
        underlay_mm: None,
        outline: false,
        border_mm: 0.0,
        border_density_mm: None,
        border_underlay: false,
        style: Default::default(),
        angle_end_deg: None,
        stagger: Default::default(),
    }
}

/// Drop repeated points, and a closing point equal to the first.
fn clean(mut s: Sub) -> Sub {
    s.pts.dedup_by(|a, b| dist(*a, *b) < 1e-6);
    if s.pts.len() > 2 && dist(s.pts[0], *s.pts.last().unwrap()) < 1e-6 {
        s.pts.pop();
        s.closed = true;
    }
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
        Geometry::Rails { left, right } => {
            left.iter_mut().chain(right.iter_mut()).for_each(|p| *p = f(*p))
        }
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
        Geometry::Text { .. } => {}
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
        let Geometry::Polyline { points, closed } = &r.objects[0].geometry else {
            panic!()
        };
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
        let Geometry::Polyline { points, .. } = &r.objects[0].geometry else {
            panic!()
        };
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
                near(dist(*p, center), 10.0, 0.02),
                "{p:?} is {} from the center",
                dist(*p, center)
            );
        }
    }

    #[test]
    fn packed_arc_flags_parse() {
        // "a1 1 0 00.5.5" packs the two flags against the coordinates.
        let r = import_ok(
            r##"<svg width="100mm" height="100mm" viewBox="0 0 100 100"><path d="M10 10a1 1 0 00.5.5L20 20" fill="none" stroke="black"/></svg>"##,
        );
        let Geometry::Polyline { points, .. } = &r.objects[0].geometry else {
            panic!()
        };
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
        // The rounded rect is a polygon with many more than 4 points.
        let Geometry::Polyline { points, .. } = &r.objects[0].geometry else {
            panic!("{:?}", r.objects[0].geometry)
        };
        assert!(points.len() > 20);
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
            <use xlink:href="#box" x="5" y="5" fill="red"/><use href="#box" x="30"/><text>hi</text><image width="5" height="5"/></svg>"##,
        );
        assert_eq!(r.objects.len(), 2);
        let (Geometry::Rect { x: a, y: ay, .. }, Geometry::Rect { x: b, .. }) =
            (&r.objects[0].geometry, &r.objects[1].geometry)
        else {
            panic!()
        };
        assert!(near(b - a, 25.0, 1e-9) && near(*ay, a - 0.0 + (*ay - *a), 1e-9));
        assert!(r.warnings.iter().any(|w| w.contains("text")));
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
            ..crate::model::Project::from_json(r#"{"objects":[]}"#).unwrap()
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
        assert!(r.warnings.iter().any(|w| w.contains("CSS rule")), "{:?}", r.warnings);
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
        assert!(matches!(sheet.objects[0].geometry, Geometry::Compound { .. }));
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
        assert!((dist(points[0], points[1]) - 2.0).abs() < 1e-6, "{points:?}");
        // none and zero patterns stay solid; an odd list repeats.
        assert!(parse_dashes("none").is_empty() && parse_dashes("0 0").is_empty());
        assert_eq!(parse_dashes("3 1 2"), vec![3.0, 1.0, 2.0, 3.0, 1.0, 2.0]);
        // A closed shape's dashes follow the loop.
        let sq = import_ok(&format!(
            r##"{HEAD}<rect x="10" y="10" width="20" height="20" fill="none" stroke="#000000" stroke-width="0.5" stroke-dasharray="10 10"/></svg>"##
        ));
        assert_eq!(sq.objects.len(), 4, "80 mm perimeter, 10 on / 10 off");
    }
}
