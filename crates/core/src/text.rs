//! Text layout: turns a string into glyph outlines (closed contours, in millimetres).
//!
//! Fonts are bundled TrueType files (see THIRD_PARTY_NOTICES.md), or a TrueType/OpenType
//! file named by path. Layout is deliberately simple: left-to-right, one advance per glyph, optional
//! pair kerning (the `kern` table and GPOS pair adjustments), no other shaping.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

type Pt = [f64; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    Sans,
    #[default]
    SansBold,
    SerifBold,
    Rounded,
    Slab,
    Condensed,
    Comic,
    Script,
    Brush,
    Calligraphy,
}

impl Font {
    pub const ALL: [(Font, &'static str); 10] = [
        (Font::Sans, "Sans"),
        (Font::SansBold, "Sans Bold"),
        (Font::SerifBold, "Serif Bold"),
        (Font::Rounded, "Rounded (Varela Round)"),
        (Font::Slab, "Slab (Alfa Slab One)"),
        (Font::Condensed, "Condensed (Anton)"),
        (Font::Comic, "Comic (Bangers)"),
        (Font::Script, "Script (Pacifico)"),
        (Font::Brush, "Brush (Lobster)"),
        (Font::Calligraphy, "Calligraphy (Great Vibes)"),
    ];

    /// Whether neighbouring letters overlap.
    fn joined(self) -> bool {
        matches!(self, Font::Script | Font::Brush | Font::Calligraphy)
    }

    fn data(self) -> &'static [u8] {
        match self {
            Font::Sans => include_bytes!("../assets/fonts/DejaVuSans.ttf"),
            Font::SansBold => include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf"),
            Font::SerifBold => include_bytes!("../assets/fonts/DejaVuSerif-Bold.ttf"),
            Font::Rounded => include_bytes!("../assets/fonts/VarelaRound-Regular.ttf"),
            Font::Slab => include_bytes!("../assets/fonts/AlfaSlabOne-Regular.ttf"),
            Font::Condensed => include_bytes!("../assets/fonts/Anton-Regular.ttf"),
            Font::Comic => include_bytes!("../assets/fonts/Bangers-Regular.ttf"),
            Font::Script => include_bytes!("../assets/fonts/Pacifico-Regular.ttf"),
            Font::Brush => include_bytes!("../assets/fonts/Lobster-Regular.ttf"),
            Font::Calligraphy => include_bytes!("../assets/fonts/GreatVibes-Regular.ttf"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub const ALL: [(Align, &'static str); 3] = [
        (Align::Left, "Left"),
        (Align::Center, "Center"),
        (Align::Right, "Right"),
    ];
}

/// Font bytes: bundled, or read from a file once and kept.
enum FontData {
    Bundled(&'static [u8]),
    File(Arc<Vec<u8>>),
}

impl FontData {
    fn bytes(&self) -> &[u8] {
        match self {
            FontData::Bundled(b) => b,
            FontData::File(v) => v,
        }
    }
}

type FontCache = Mutex<HashMap<String, Result<Arc<Vec<u8>>, String>>>;

fn font_cache() -> &'static FontCache {
    static CACHE: OnceLock<FontCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn load_file(path: &str) -> Result<Arc<Vec<u8>>, String> {
    let mut cache = font_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache
        .entry(path.to_string())
        .or_insert_with(|| {
            let bytes = std::fs::read(path).map_err(|e| format!("cannot read font {path}: {e}"))?;
            Face::parse(&bytes, 0).map_err(|e| format!("{path} is not a usable font: {e}"))?;
            Ok(Arc::new(bytes))
        })
        .clone()
}

/// Whether the font file at `path` can be used (readable and parseable), for validation.
pub fn check_font_file(path: &str) -> Result<(), String> {
    load_file(path).map(|_| ())
}

/// Make a font available under `name` (an asset name of a project file), so text can use it as
/// its `font_file` without the file being on this computer.
pub fn register_font(name: &str, bytes: &[u8]) {
    let mut cache = font_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.entry(name.to_string()).or_insert_with(|| {
        Face::parse(bytes, 0).map_err(|e| format!("{name} is not a usable font: {e}"))?;
        Ok(Arc::new(bytes.to_vec()))
    });
    drop(cache);
    forget_layouts();
}

/// The name a font gives itself ("Pacifico Regular"), if it can be used and its maker allows
/// embedding it in documents (a project carries the fonts its text uses).
pub fn font_name(bytes: &[u8]) -> Option<String> {
    use ttf_parser::{Permissions, name_id};
    let face = Face::parse(bytes, 0).ok()?;
    if face.permissions() == Some(Permissions::Restricted) {
        return None;
    }
    let get = |id: u16| {
        face.names()
            .into_iter()
            .filter(|n| n.name_id == id)
            .find_map(|n| n.to_string())
            .filter(|s| !s.trim().is_empty())
    };
    get(name_id::FULL_NAME).or_else(|| get(name_id::FAMILY))
}

/// Whether an asset of this name is a font.
pub fn is_font_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".ttf") || name.ends_with(".otf")
}

/// Forget a font file that was loaded or failed to, so a changed file is read again.
pub fn forget_font_file(path: &str) {
    font_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(path);
    forget_layouts();
}

/// Everything a layout depends on except where it is, so moved text is not laid out again.
#[derive(PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    font: Font,
    align: Align,
    font_file: Option<String>,
    kerning: bool,
    mirror: bool,
    /// Height, letter spacing, then the path's coordinates, as bits.
    numbers: Vec<u64>,
}

type LayoutCache = Mutex<HashMap<LayoutKey, Arc<Vec<Vec<Pt>>>>>;

/// Laying out text takes far longer than drawing it, and the same text is asked for many times
/// (stitching, selecting, every frame on screen), so the latest layouts are kept.
fn layout_cache() -> &'static LayoutCache {
    static CACHE: OnceLock<LayoutCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

const LAYOUTS_KEPT: usize = 512;

fn forget_layouts() {
    layout_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

fn font_data(spec: &TextSpec) -> FontData {
    match spec.font_file.map(load_file) {
        Some(Ok(bytes)) => FontData::File(bytes),
        // A missing file falls back to the bundled font (compile reports the problem).
        _ => FontData::Bundled(spec.font.data()),
    }
}

/// Kerning between two glyphs in font units (negative pulls them together): the `kern` table plus
/// the pair adjustments of GPOS's `kern` feature.
fn kerning(face: &Face, left: GlyphId, right: GlyphId) -> f64 {
    let mut total = 0.0;
    if let Some(kern) = face.tables().kern {
        for sub in kern.subtables.into_iter().filter(|s| s.horizontal && !s.variable) {
            total += sub.glyphs_kerning(left, right).map_or(0.0, f64::from);
        }
    }
    if total != 0.0 {
        return total;
    }
    use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
    let Some(gpos) = face.tables().gpos else {
        return 0.0;
    };
    let tag = ttf_parser::Tag::from_bytes(b"kern");
    for f in 0..gpos.features.len() {
        let Some(feature) = gpos.features.get(f).filter(|ft| ft.tag == tag) else {
            continue;
        };
        for li in feature.lookup_indices {
            let Some(lookup) = gpos.lookups.get(li) else {
                continue;
            };
            for s in 0..lookup.subtables.len() {
                let Some(PositioningSubtable::Pair(pair)) =
                    lookup.subtables.get::<PositioningSubtable>(s)
                else {
                    continue;
                };
                let adj = match pair {
                    PairAdjustment::Format1 { coverage, sets } => coverage
                        .get(left)
                        .and_then(|i| sets.get(i))
                        .and_then(|set| set.get(right))
                        .map(|(a, _)| a.x_advance),
                    PairAdjustment::Format2 {
                        coverage,
                        classes,
                        matrix,
                    } => coverage.get(left).and_then(|_| {
                        matrix
                            .get((classes.0.get(left), classes.1.get(right)))
                            .map(|(a, _)| a.x_advance)
                    }),
                };
                if let Some(v) = adj.filter(|v| *v != 0) {
                    // The first lookup that has an opinion about the pair wins.
                    return f64::from(v);
                }
            }
        }
    }
    0.0
}

/// What to lay out. `x`, `y` is the start of the first baseline (its left end, center or right
/// end depending on `align`). `height_mm` is the height of capital letters.
#[derive(Debug, Clone, Copy)]
pub struct TextSpec<'a> {
    pub text: &'a str,
    pub x: f64,
    pub y: f64,
    pub height_mm: f64,
    pub font: Font,
    pub align: Align,
    pub letter_spacing_mm: f64,
    /// Apply the font's pair kerning.
    pub kerning: bool,
    /// Reflect the lines left to right about the anchor's vertical line.
    pub mirror: bool,
    /// A font file to use instead of `font`.
    pub font_file: Option<&'a str>,
    /// Lay the first line along this path (its glyphs turn with it) instead of a straight
    /// baseline; further lines are offset to the side. Empty for straight text.
    pub path: &'a [Pt],
}

/// Collects a glyph outline as flattened closed contours, converting font units to mm and
/// flipping Y (fonts are y-up, the project is y-down).
struct Builder {
    scale: f64,
    ox: f64,
    oy: f64,
    contours: Vec<Vec<Pt>>,
    current: Vec<Pt>,
}

impl Builder {
    fn map(&self, x: f32, y: f32) -> Pt {
        [
            self.ox + x as f64 * self.scale,
            self.oy - y as f64 * self.scale,
        ]
    }

    fn last(&self) -> Pt {
        *self.current.last().unwrap_or(&[self.ox, self.oy])
    }

    /// Flatten a Bezier given by its control points, starting from the current point.
    fn curve(&mut self, ctrl: &[Pt]) {
        let p0 = self.last();
        let mut poly = vec![p0];
        poly.extend_from_slice(ctrl);
        let len: f64 = poly
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        let n = ((len / 0.35).ceil() as usize).clamp(2, 24);
        for k in 1..=n {
            let t = k as f64 / n as f64;
            // De Casteljau.
            let mut p = poly.clone();
            while p.len() > 1 {
                p = p
                    .windows(2)
                    .map(|w| {
                        [
                            w[0][0] + (w[1][0] - w[0][0]) * t,
                            w[0][1] + (w[1][1] - w[0][1]) * t,
                        ]
                    })
                    .collect();
            }
            self.current.push(p[0]);
        }
    }

    fn flush(&mut self) {
        let mut c = std::mem::take(&mut self.current);
        if c.len() > 1 && c.first() == c.last() {
            c.pop();
        }
        if c.len() >= 3 {
            self.contours.push(c);
        }
    }
}

impl OutlineBuilder for Builder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        let p = self.map(x, y);
        self.current.push(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.map(x, y);
        self.current.push(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b) = (self.map(x1, y1), self.map(x, y));
        self.curve(&[a, b]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c) = (self.map(x1, y1), self.map(x2, y2), self.map(x, y));
        self.curve(&[a, b, c]);
    }
    fn close(&mut self) {
        self.flush();
    }
}

/// Lay out `spec` and return every glyph contour (outer outlines and holes alike; use the
/// even-odd rule to fill). Empty if nothing drawable.
pub fn layout(spec: &TextSpec) -> Vec<Vec<Pt>> {
    let key = LayoutKey {
        text: spec.text.to_string(),
        font: spec.font,
        align: spec.align,
        font_file: spec.font_file.map(str::to_string),
        kerning: spec.kerning,
        mirror: spec.mirror,
        numbers: [spec.height_mm, spec.letter_spacing_mm]
            .iter()
            .chain(spec.path.iter().flatten())
            .map(|v| v.to_bits())
            .collect(),
    };
    let lock = || layout_cache().lock().unwrap_or_else(|e| e.into_inner());
    let kept = lock().get(&key).cloned();
    let at_origin = kept.unwrap_or_else(|| {
        let made = Arc::new(lay_out(&TextSpec {
            x: 0.0,
            y: 0.0,
            ..*spec
        }));
        let mut cache = lock();
        if cache.len() >= LAYOUTS_KEPT {
            cache.clear();
        }
        cache.insert(key, made.clone());
        made
    });
    // Text on a path is placed by the path alone.
    let (x, y) = if spec.path.len() >= 2 {
        (0.0, 0.0)
    } else {
        (spec.x, spec.y)
    };
    at_origin
        .iter()
        .map(|c| c.iter().map(|p| [p[0] + x, p[1] + y]).collect())
        .collect()
}

fn lay_out(spec: &TextSpec) -> Vec<Vec<Pt>> {
    let data = font_data(spec);
    let Ok(face) = Face::parse(data.bytes(), 0) else {
        return Vec::new();
    };
    // Cap height: measure a real capital (OS/2's sCapHeight is missing in some fonts, and
    // guessing from the ascender is ~10% off for DejaVu).
    let cap = face
        .glyph_index('H')
        .and_then(|g| face.glyph_bounding_box(g))
        .map(|b| b.y_max as f64)
        .or_else(|| face.capital_height().map(f64::from))
        .unwrap_or(face.ascender() as f64 * 0.72)
        .max(1.0);
    let scale = spec.height_mm / cap;
    let pitch = (face.ascender() as f64 - face.descender() as f64 + face.line_gap() as f64) * scale;
    let route = (spec.path.len() >= 2).then(|| Route::new(spec.path));

    let mut out = Vec::new();
    for (line_no, line) in spec.text.split('\n').enumerate() {
        let baseline = spec.y + line_no as f64 * pitch;
        let chars: Vec<char> = line.chars().filter(|c| !c.is_control()).collect();
        let ids: Vec<Option<GlyphId>> = chars.iter().map(|&c| face.glyph_index(c)).collect();
        let glyphs: Vec<(Option<GlyphId>, f64, f64)> = ids
            .iter()
            .enumerate()
            .map(|(k, &id)| {
                let adv = id
                    .and_then(|g| face.glyph_hor_advance(g))
                    .map_or(face.units_per_em() as f64 * 0.5, f64::from);
                let kern = match (spec.kerning, id, ids.get(k + 1).copied().flatten()) {
                    (true, Some(a), Some(b)) => kerning(&face, a, b),
                    _ => 0.0,
                };
                (id, (adv + kern) * scale + spec.letter_spacing_mm, adv * scale)
            })
            .collect();
        let width: f64 = glyphs.iter().map(|g| g.1).sum::<f64>() - spec.letter_spacing_mm;
        let start = match (spec.align, &route) {
            (Align::Left, None) => spec.x,
            (Align::Center, None) => spec.x - width / 2.0,
            (Align::Right, None) => spec.x - width,
            (Align::Left, Some(_)) => 0.0,
            (Align::Center, Some(r)) => r.length / 2.0 - width / 2.0,
            (Align::Right, Some(r)) => r.length - width,
        };
        let mut pen = start;
        for (id, advance, glyph_adv) in glyphs {
            if let Some(id) = id {
                let mut b = Builder {
                    scale,
                    ox: if route.is_some() { 0.0 } else { pen },
                    oy: if route.is_some() { 0.0 } else { baseline },
                    contours: Vec::new(),
                    current: Vec::new(),
                };
                face.outline_glyph(id, &mut b);
                b.flush();
                match &route {
                    None => out.extend(b.contours),
                    Some(r) => {
                        // Glyph centered on the path at the middle of its advance, standing on
                        // the path (later lines further to the side).
                        let (p, theta) = r.at(pen + glyph_adv / 2.0);
                        let (s, c) = theta.sin_cos();
                        let drop = line_no as f64 * pitch;
                        for contour in b.contours {
                            out.push(
                                contour
                                    .into_iter()
                                    .map(|q| {
                                        let (dx, dy) = (q[0] - glyph_adv / 2.0, q[1] + drop);
                                        [p[0] + dx * c - dy * s, p[1] + dx * s + dy * c]
                                    })
                                    .collect(),
                            );
                        }
                    }
                }
            }
            pen += advance;
        }
    }
    if spec.mirror && route.is_none() {
        for p in out.iter_mut().flatten() {
            p[0] = 2.0 * spec.x - p[0];
        }
    }
    // Joined-up letters overlap, as do the parts of some glyphs. Filled even-odd, the overlaps
    // would be holes.
    if spec.font_file.is_some() || spec.font.joined() {
        out = crate::knockout::union_nonzero(&out);
    }
    out
}

/// A polyline measured by length, for placing things along it.
struct Route<'a> {
    pts: &'a [Pt],
    cum: Vec<f64>,
    length: f64,
}

impl<'a> Route<'a> {
    fn new(pts: &'a [Pt]) -> Self {
        let mut cum = vec![0.0];
        for w in pts.windows(2) {
            cum.push(cum.last().unwrap() + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
        }
        let length = *cum.last().unwrap();
        Route { pts, cum, length }
    }

    /// The point `d` mm along the route (clamped to the ends, which continue straight on) and
    /// the direction of travel there, in radians.
    fn at(&self, d: f64) -> (Pt, f64) {
        let last = self.pts.len() - 1;
        let k = if d <= 0.0 {
            1
        } else {
            self.cum.partition_point(|&c| c < d).clamp(1, last)
        };
        let (a, b) = (self.pts[k - 1], self.pts[k]);
        let seg = (self.cum[k] - self.cum[k - 1]).max(1e-12);
        let t = (d - self.cum[k - 1]) / seg;
        (
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
            (b[1] - a[1]).atan2(b[0] - a[0]),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> TextSpec<'_> {
        TextSpec {
            text,
            x: 0.0,
            y: 0.0,
            height_mm: 10.0,
            font: Font::SansBold,
            align: Align::Left,
            letter_spacing_mm: 0.0,
            kerning: false,
            mirror: false,
            font_file: None,
            path: &[],
        }
    }

    fn bbox(contours: &[Vec<Pt>]) -> (Pt, Pt) {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for p in contours.iter().flatten() {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        (lo, hi)
    }

    #[test]
    fn capital_letters_are_as_tall_as_requested_and_sit_on_the_baseline() {
        let (lo, hi) = bbox(&layout(&spec("H")));
        assert!(
            (hi[1] - 0.0).abs() < 0.05,
            "baseline at y=0 (got bottom {})",
            hi[1]
        );
        assert!(
            ((hi[1] - lo[1]) - 10.0).abs() < 0.1,
            "cap height {}",
            hi[1] - lo[1]
        );
        assert!(
            lo[0] > 0.0 && hi[0] - lo[0] > 5.0,
            "left bearing then a real width"
        );
    }

    #[test]
    fn counters_are_separate_contours() {
        assert_eq!(layout(&spec("I")).len(), 1);
        assert_eq!(layout(&spec("O")).len(), 2, "outer outline plus the hole");
        assert_eq!(layout(&spec("B")).len(), 3, "outer outline plus two holes");
        assert!(layout(&spec(" ")).is_empty());
        assert!(layout(&spec("")).is_empty());
    }

    #[test]
    fn text_gets_wider_with_more_letters_and_spacing() {
        let width = |t: &TextSpec| {
            let (lo, hi) = bbox(&layout(t));
            hi[0] - lo[0]
        };
        assert!(width(&spec("HELLO")) > 3.0 * width(&spec("H")));
        let mut spaced = spec("HELLO");
        spaced.letter_spacing_mm = 2.0;
        assert!(
            (width(&spaced) - width(&spec("HELLO")) - 8.0).abs() < 0.1,
            "4 gaps of 2 mm"
        );
    }

    #[test]
    fn alignment_moves_the_text_around_its_anchor() {
        let center_of = |a: Align| {
            let mut s = spec("HELLO");
            s.align = a;
            let (lo, hi) = bbox(&layout(&s));
            (lo[0] + hi[0]) / 2.0
        };
        assert!(center_of(Align::Center).abs() < 1.0, "centered on x=0");
        assert!(center_of(Align::Left) > 10.0);
        assert!(center_of(Align::Right) < -10.0);
    }

    #[test]
    fn newlines_start_a_new_line_below() {
        let (_, one) = bbox(&layout(&spec("H")));
        let (lo, hi) = bbox(&layout(&spec("H\nH")));
        assert!(
            hi[1] > one[1] + 10.0,
            "second line is lower (y grows downward)"
        );
        assert!(lo[1] < 0.0);
    }

    #[test]
    fn curves_are_flattened_finely_enough() {
        // A large "O" should be smooth: many points on its outer contour.
        let mut s = spec("O");
        s.height_mm = 40.0;
        let c = layout(&s);
        assert!(c[0].len() > 60, "outer contour has {} points", c[0].len());
    }

    #[test]
    fn every_font_loads() {
        for (font, _) in Font::ALL {
            let mut s = spec("Aa");
            s.font = font;
            assert!(!layout(&s).is_empty(), "{font:?}");
        }
    }

    fn width(t: &TextSpec) -> f64 {
        let (lo, hi) = bbox(&layout(t));
        hi[0] - lo[0]
    }

    #[test]
    fn kerning_tightens_pairs_that_the_font_kerns() {
        let plain = width(&spec("AVAV"));
        let mut k = spec("AVAV");
        k.kerning = true;
        assert!(
            width(&k) < plain - 0.5,
            "A and V should pull together: {} vs {plain}",
            width(&k)
        );
        // A pair with no kerning in the font is unaffected.
        let (mut hh, ll) = (spec("HH"), spec("HH"));
        hh.kerning = true;
        assert!((width(&hh) - width(&ll)).abs() < 0.2);
    }

    #[test]
    fn mirror_reflects_the_text_about_its_anchor() {
        let mut m = spec("LF");
        m.x = 5.0;
        let mut plain = m;
        plain.mirror = false;
        m.mirror = true;
        let (a, b) = (layout(&plain), layout(&m));
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().flatten().zip(b.iter().flatten()) {
            assert!((q[0] - (10.0 - p[0])).abs() < 1e-9 && (q[1] - p[1]).abs() < 1e-9);
        }
    }

    #[test]
    fn text_follows_a_path_and_turns_with_it() {
        let line = [[0.0, 0.0], [100.0, 0.0]];
        let mut s = spec("HHH");
        s.path = &line;
        let straight = layout(&s);
        let (lo, hi) = bbox(&straight);
        assert!(lo[1] > -11.0 && hi[1] < 1.0, "glyphs stand on a straight path: {lo:?} {hi:?}");
        // A path going straight down turns the text a quarter turn clockwise.
        let down = [[0.0, 0.0], [0.0, 100.0]];
        s.path = &down;
        let (lo, hi) = bbox(&layout(&s));
        assert!(hi[1] - lo[1] > 20.0 && hi[0] - lo[0] < 12.0, "{lo:?} {hi:?}");
        // On a corner path the letters at either end point different ways.
        let bend = [[0.0, 0.0], [20.0, 0.0], [20.0, 40.0]];
        let mut s = spec("HHHHH");
        s.path = &bend;
        let contours = layout(&s);
        let first = contours.first().unwrap();
        let last = contours.last().unwrap();
        let spread = |c: &Vec<Pt>| {
            let (lo, hi) = bbox(std::slice::from_ref(c));
            (hi[0] - lo[0], hi[1] - lo[1])
        };
        let (fw, fh) = spread(first);
        let (lw, lh) = spread(last);
        assert!(fh > fw * 0.9 && lw > lh * 0.9, "first upright {fw}x{fh}, last turned {lw}x{lh}");
        // Center alignment puts the middle of the text at the middle of the path.
        let mut s = spec("HHH");
        s.path = &line;
        s.align = Align::Center;
        let (lo, hi) = bbox(&layout(&s));
        assert!(((lo[0] + hi[0]) / 2.0 - 50.0).abs() < 3.0);
    }

    #[test]
    fn a_font_file_replaces_the_bundled_font_and_bad_files_are_reported() {
        let dir = std::env::temp_dir().join(format!("stitched-up-font-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("copy.ttf");
        std::fs::copy(
            concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts/DejaVuSerif-Bold.ttf"),
            &good,
        )
        .unwrap();
        let path = good.to_string_lossy().into_owned();
        assert!(check_font_file(&path).is_ok());
        let mut s = spec("Hello");
        let bundled = layout(&s);
        s.font = Font::Sans;
        s.font_file = Some(&path);
        // Same outlines as the serif font it was copied from, whatever `font` says.
        let mut serif = spec("Hello");
        serif.font = Font::SerifBold;
        // (They may start at another point: a font file's overlapping outlines are merged.)
        let (a, b) = (bbox(&layout(&s)), bbox(&layout(&serif)));
        for k in 0..2 {
            assert!((a.0[k] - b.0[k]).abs() < 1e-3 && (a.1[k] - b.1[k]).abs() < 1e-3);
        }
        assert_eq!(layout(&s).len(), layout(&serif).len());
        assert_ne!(layout(&s), bundled);
        let bad = dir.join("nope.ttf");
        assert!(check_font_file(&bad.to_string_lossy()).is_err());
        let junk = dir.join("junk.ttf");
        std::fs::write(&junk, b"not a font").unwrap();
        assert!(check_font_file(&junk.to_string_lossy()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_bundled_font_draws_letters_at_the_asked_height() {
        for (font, name) in Font::ALL {
            let rings = layout(&TextSpec {
                font,
                height_mm: 10.0,
                ..spec("HAn3")
            });
            let (lo, _) = bbox(&rings);
            assert!((-14.0..=-9.9).contains(&lo[1]), "{name}: top at {}", lo[1]);
            assert!(font_name(font.data()).is_some(), "{name}");
        }
    }

    #[test]
    fn joined_letters_have_no_holes_where_they_overlap() {
        let inside = |rings: &[Vec<Pt>]| {
            rings
                .iter()
                .map(|r| {
                    let n = r.len();
                    (0..n)
                        .map(|i| {
                            let (a, b) = (r[i], r[(i + 1) % n]);
                            a[0] * b[1] - b[0] * a[1]
                        })
                        .sum::<f64>()
                        / 2.0
                })
                .sum::<f64>()
                .abs()
        };
        let word = layout(&TextSpec {
            font: Font::Script,
            ..spec("minimum")
        });
        // Letters that join become one outline, so there are fewer than letters and dots.
        let solid = word
            .iter()
            .filter(|r| inside(std::slice::from_ref(r)) > 0.5)
            .count();
        assert!(solid < 7, "{solid} separate pieces");
    }

    #[test]
    fn moved_text_is_the_same_layout_moved() {
        let a = layout(&spec("Move"));
        let b = layout(&TextSpec {
            x: 7.0,
            y: -3.0,
            ..spec("Move")
        });
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().flatten().zip(b.iter().flatten()) {
            assert!((q[0] - p[0] - 7.0).abs() < 1e-9 && (q[1] - p[1] + 3.0).abs() < 1e-9);
        }
    }
}
