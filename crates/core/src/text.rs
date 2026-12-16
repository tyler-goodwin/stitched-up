//! Text layout: turns a string into glyph outlines (closed contours, in millimetres).
//!
//! Fonts are bundled TrueType files (DejaVu; see THIRD_PARTY_NOTICES.md). Layout is deliberately
//! simple: left-to-right, one advance per glyph, no kerning or shaping.

use serde::{Deserialize, Serialize};
use ttf_parser::{Face, OutlineBuilder};

type Pt = [f64; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    Sans,
    #[default]
    SansBold,
    SerifBold,
}

impl Font {
    pub const ALL: [(Font, &'static str); 3] = [
        (Font::Sans, "Sans"),
        (Font::SansBold, "Sans Bold"),
        (Font::SerifBold, "Serif Bold"),
    ];

    fn data(self) -> &'static [u8] {
        match self {
            Font::Sans => include_bytes!("../assets/fonts/DejaVuSans.ttf"),
            Font::SansBold => include_bytes!("../assets/fonts/DejaVuSans-Bold.ttf"),
            Font::SerifBold => include_bytes!("../assets/fonts/DejaVuSerif-Bold.ttf"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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
    let Ok(face) = Face::parse(spec.font.data(), 0) else {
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

    let mut out = Vec::new();
    for (line_no, line) in spec.text.split('\n').enumerate() {
        let baseline = spec.y + line_no as f64 * pitch;
        let glyphs: Vec<(Option<ttf_parser::GlyphId>, f64)> = line
            .chars()
            .filter(|c| !c.is_control())
            .map(|ch| {
                let id = face.glyph_index(ch);
                let adv = id
                    .and_then(|g| face.glyph_hor_advance(g))
                    .map_or(face.units_per_em() as f64 * 0.5, f64::from);
                (id, adv * scale + spec.letter_spacing_mm)
            })
            .collect();
        let width: f64 = glyphs.iter().map(|g| g.1).sum::<f64>() - spec.letter_spacing_mm;
        let mut pen = match spec.align {
            Align::Left => spec.x,
            Align::Center => spec.x - width / 2.0,
            Align::Right => spec.x - width,
        };
        for (id, advance) in glyphs {
            if let Some(id) = id {
                let mut b = Builder {
                    scale,
                    ox: pen,
                    oy: baseline,
                    contours: Vec::new(),
                    current: Vec::new(),
                };
                face.outline_glyph(id, &mut b);
                b.flush();
                out.extend(b.contours);
            }
            pen += advance;
        }
    }
    out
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
}
