//! The project file format (JSON).

use crate::Error;
use crate::text::{Align, Font, TextSpec};
use serde::{Deserialize, Serialize};

pub const CURRENT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default = "current_version")]
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hoop: HoopSpec,
    #[serde(default)]
    pub settings: Settings,
    /// Alignment guides for the editor. They never affect the stitches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guides: Vec<Guide>,
    /// Locked background layers (a JEF file or a picture) shown behind the design in the editor
    /// to place and trace over. They never affect the stitches. The files themselves live in the
    /// single-file container (see [`crate::store`]), not in this JSON.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
    /// Sewn in this order.
    pub objects: Vec<Object>,
}

/// A background layer of the editor: a stitched design or a picture to trace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    #[serde(default)]
    pub name: String,
    pub kind: ReferenceKind,
    /// The asset's name in the container (`assets/<hash>.<ext>`).
    pub asset: String,
    /// Where it sits: the center of a picture, or the offset of a JEF from the hoop center.
    #[serde(default)]
    pub x_mm: f64,
    #[serde(default)]
    pub y_mm: f64,
    /// Millimetres per pixel for a picture; a size factor (1 = as sewn) for a JEF.
    #[serde(default = "one")]
    pub scale: f64,
    /// 0 (invisible) to 1 (solid).
    #[serde(default = "half")]
    pub opacity: f64,
    #[serde(default = "yes")]
    pub visible: bool,
}

fn one() -> f64 {
    1.0
}
fn half() -> f64 {
    0.5
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceKind {
    /// A Janome JEF file, drawn as its stitches.
    Jef,
    /// A PNG or JPEG picture.
    Image,
}

/// A ruler guide: a straight line across the whole canvas that snapping can use.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    pub axis: GuideAxis,
    /// Position in mm: `x` for a vertical guide, `y` for a horizontal one.
    pub mm: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideAxis {
    /// A vertical line at `x = mm`.
    Vertical,
    /// A horizontal line at `y = mm`.
    Horizontal,
}

fn current_version() -> u32 {
    CURRENT_VERSION
}

impl Project {
    pub fn from_json(json: &str) -> Result<Project, Error> {
        let project: Project = serde_json::from_str(json)?;
        if project.version != CURRENT_VERSION {
            return Err(Error::Version(project.version));
        }
        Ok(project)
    }

    /// Bounding box of every object's geometry as `(min, max)`, or `None` if there is none.
    pub fn bounds(&self) -> Option<([f64; 2], [f64; 2])> {
        self.objects
            .iter()
            .filter_map(|o| o.geometry.bounds())
            .reduce(|(lo, hi), (l, h)| {
                (
                    [lo[0].min(l[0]), lo[1].min(l[1])],
                    [hi[0].max(h[0]), hi[1].max(h[1])],
                )
            })
    }

    /// Move every object so the design's bounding box is centered on the hoop center.
    pub fn center(&mut self) {
        if let Some((lo, hi)) = self.bounds() {
            let (dx, dy) = (-(lo[0] + hi[0]) / 2.0, -(lo[1] + hi[1]) / 2.0);
            for obj in &mut self.objects {
                obj.geometry.translate(dx, dy);
            }
        }
    }

    pub fn to_json(&self) -> Result<String, Error> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum HoopSpec {
    #[default]
    #[serde(rename = "110x110")]
    H110x110,
    #[serde(rename = "50x50")]
    H50x50,
    #[serde(rename = "140x200")]
    H140x200,
    #[serde(rename = "126x110")]
    H126x110,
    #[serde(rename = "200x200")]
    H200x200,
}

impl From<HoopSpec> for jef::Hoop {
    fn from(h: HoopSpec) -> jef::Hoop {
        match h {
            HoopSpec::H110x110 => jef::Hoop::H110x110,
            HoopSpec::H50x50 => jef::Hoop::H50x50,
            HoopSpec::H140x200 => jef::Hoop::H140x200,
            HoopSpec::H126x110 => jef::Hoop::H126x110,
            HoopSpec::H200x200 => jef::Hoop::H200x200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Emit a thread trim before long jumps.
    pub trim_jumps: bool,
    /// Jumps longer than this get a trim when `trim_jumps` is on.
    pub trim_threshold_mm: f64,
    /// No stitch is allowed to be longer than this; longer ones are subdivided.
    pub max_stitch_mm: f64,
    /// Sew a few tiny back-and-forth stitches at the start and end of each object, and around
    /// trims, so the thread doesn't pull out.
    pub lock_stitches: bool,
    /// Length of the forward stroke of a lock stitch.
    pub lock_length_mm: f64,
    /// Row spacing of the crosswise underlay under fills with `underlay` on.
    pub underlay_spacing_mm: f64,
    /// Stitch length of the center-run underlay under satin with `underlay` on.
    pub satin_underlay_length_mm: f64,
    /// Filled text shorter than this (cap height) gets a warning.
    pub min_text_height_mm: f64,
    /// Leave out the part of each fill that a later fill will cover, to save thread.
    pub knockout: bool,
    /// How far (mm) a fill runs under the fill that covers it when `knockout` is on, so
    /// fabric can't show through at the seam when the thread pulls.
    pub knockout_overlap_mm: f64,
    /// Sew objects of the same thread together where their areas can't overlap, to save color
    /// changes. Pairs that could overlap keep their order, so the result looks the same.
    pub group_colors: bool,
    /// Pull compensation: fabric pulls stitches inward, so fills come out narrower and satin
    /// columns thinner than drawn. Positive values lengthen every fill row by this much at each
    /// end and widen satin columns (and satin borders) by this much on each side. Negative values
    /// inset fills instead. Does not apply to running stitch or satin lettering.
    pub pull_compensation_mm: f64,
    /// Satin (and satin borders) wider than this are sewn as several equal columns side by side,
    /// none wider than this. 0 means never split.
    pub satin_split_mm: f64,
    /// Satin columns wider than this get underlay even when their `underlay` is off: a center
    /// run up to 5 mm wide, edge runs plus zig-zag beyond. 0 means never.
    pub auto_underlay_mm: f64,
    /// Cut jumps: sew along a shape's outline (up to 30 mm) instead of jumping between the
    /// pieces of a fill, start each outline, satin column and fill nearest to the needle, and
    /// start fills from whichever side is nearer.
    pub smart_travel: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            trim_jumps: false,
            trim_threshold_mm: 3.0,
            max_stitch_mm: 12.0,
            lock_stitches: true,
            lock_length_mm: 0.8,
            underlay_spacing_mm: 2.0,
            satin_underlay_length_mm: 2.5,
            min_text_height_mm: 4.0,
            knockout: false,
            knockout_overlap_mm: 0.3,
            group_colors: false,
            pull_compensation_mm: 0.0,
            satin_split_mm: 0.0,
            auto_underlay_mm: 0.0,
            smart_travel: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Objects with the same group number select, move and copy together in the editor. It does
    /// not affect stitching or sewing order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    pub geometry: Geometry,
    pub stitch: StitchSpec,
    pub color: ColorSpec,
}

/// Shapes, in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Geometry {
    Polyline {
        points: Vec<[f64; 2]>,
        #[serde(default)]
        closed: bool,
    },
    /// `x`, `y` is the top-left corner.
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    },
    Ellipse {
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
    },
    /// Text drawn from glyph outlines. `x`, `y` is where the first baseline starts (its left
    /// end, center or right end depending on `align`); `height_mm` is the height of capitals.
    /// Lines are separated by newline characters.
    Text {
        text: String,
        x: f64,
        y: f64,
        height_mm: f64,
        #[serde(default)]
        font: Font,
        #[serde(default)]
        align: Align,
        #[serde(default)]
        letter_spacing_mm: f64,
        /// Rotation about the anchor (`x`, `y`) in degrees, clockwise on screen.
        #[serde(default)]
        angle_deg: f64,
        /// Apply the font's pair kerning (off in files that don't say, so old layouts keep).
        #[serde(default, skip_serializing_if = "is_default")]
        kerning: bool,
        /// Mirror the text left to right about the anchor's vertical line.
        #[serde(default, skip_serializing_if = "is_default")]
        mirror: bool,
        /// A TrueType/OpenType file to use instead of `font`. A path, relative to where the
        /// program runs or absolute; the project stores the path, not the font.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_file: Option<String>,
        /// Lay the text along this path instead of a straight line; `x`, `y` and `angle_deg`
        /// then don't place it (the path does), and the shape can't be mirrored by flipping.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<[f64; 2]>,
    },
    /// Several closed outlines filled together with the even-odd rule, so an outline inside
    /// another is a hole. This is what an imported drawing with holes (an "O", a ring) becomes.
    Compound {
        rings: Vec<Vec<[f64; 2]>>,
    },
    /// Two open edges. Satin zig-zags straight from one to the other (a two-rail satin, whose
    /// column can change width and bend freely). Fill and running stitch treat it as the closed
    /// outline `left` then `right` reversed.
    Rails {
        left: Vec<[f64; 2]>,
        right: Vec<[f64; 2]>,
    },
}

impl Geometry {
    /// Every outline of the shape: one for simple shapes, one per glyph contour for text
    /// (holes included, so fill them with the even-odd rule).
    pub fn rings(&self) -> Vec<(Vec<[f64; 2]>, bool)> {
        match self {
            Geometry::Text {
                text,
                x,
                y,
                height_mm,
                font,
                align,
                letter_spacing_mm,
                angle_deg,
                kerning,
                mirror,
                font_file,
                path,
            } => {
                let mut contours = crate::text::layout(&TextSpec {
                    text,
                    x: *x,
                    y: *y,
                    height_mm: *height_mm,
                    font: *font,
                    align: *align,
                    letter_spacing_mm: *letter_spacing_mm,
                    kerning: *kerning,
                    mirror: *mirror,
                    font_file: font_file.as_deref(),
                    path,
                });
                if *angle_deg != 0.0 && path.len() < 2 {
                    let (s, c) = angle_deg.to_radians().sin_cos();
                    for p in contours.iter_mut().flatten() {
                        let (dx, dy) = (p[0] - x, p[1] - y);
                        *p = [x + dx * c - dy * s, y + dx * s + dy * c];
                    }
                }
                contours.into_iter().map(|c| (c, true)).collect()
            }
            Geometry::Compound { rings } => rings.iter().map(|r| (r.clone(), true)).collect(),
            Geometry::Rails { left, right } => {
                let mut outline = left.clone();
                outline.extend(right.iter().rev());
                vec![(outline, true)]
            }
            _ => vec![self.to_points()],
        }
    }

    /// The shape as a polyline, plus whether it closes back on itself. Ellipses are
    /// flattened. Does not validate: callers that sew the shape should check sizes first.
    pub fn to_points(&self) -> (Vec<[f64; 2]>, bool) {
        match self {
            Geometry::Polyline { points, closed } => (points.clone(), *closed),
            &Geometry::Rect {
                x,
                y,
                width,
                height,
            } => (
                vec![
                    [x, y],
                    [x + width, y],
                    [x + width, y + height],
                    [x, y + height],
                ],
                true,
            ),
            &Geometry::Ellipse { cx, cy, rx, ry } => {
                // Roughly one vertex per millimetre of circumference, which keeps the
                // flattening error well under a tenth of a millimetre for typical sizes.
                let r = rx.max(ry).abs();
                let n = ((std::f64::consts::TAU * r).ceil() as usize).clamp(24, 720);
                let pts = (0..n)
                    .map(|k| {
                        let t = std::f64::consts::TAU * k as f64 / n as f64;
                        [cx + rx * t.cos(), cy + ry * t.sin()]
                    })
                    .collect();
                (pts, true)
            }
            // The outline of the area between the rails.
            Geometry::Rails { .. } => self.rings().remove(0),
            // The ink bounding box: enough for hit-testing and selection.
            Geometry::Text { .. } | Geometry::Compound { .. } => {
                let rings = self.rings();
                let mut pts = rings.iter().flat_map(|(r, _)| r.iter());
                let Some(first) = pts.next() else {
                    return (Vec::new(), true);
                };
                let (mut lo, mut hi) = (*first, *first);
                for p in pts {
                    lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                    hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                }
                (vec![lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]], true)
            }
        }
    }

    /// The shape rotated by `deg` about `pivot`. Positive is clockwise on screen (+y is down).
    /// Rectangles and ellipses stay themselves for multiples of 90 degrees and become closed
    /// polylines at other angles. Text keeps its glyphs and turns (its anchor moves and its
    /// `angle_deg` grows).
    pub fn rotated(&self, deg: f64, pivot: [f64; 2]) -> Option<Geometry> {
        let quarters = (deg / 90.0).round();
        let square = (deg - quarters * 90.0).abs() < 1e-9;
        // Exact values for quarter turns, so they don't pick up float noise.
        let (s, c) = match (square, (quarters as i64).rem_euclid(4)) {
            (true, 0) => (0.0, 1.0),
            (true, 1) => (1.0, 0.0),
            (true, 2) => (0.0, -1.0),
            (true, _) => (-1.0, 0.0),
            (false, _) => deg.to_radians().sin_cos(),
        };
        let rot = |p: [f64; 2]| {
            let (dx, dy) = (p[0] - pivot[0], p[1] - pivot[1]);
            [pivot[0] + dx * c - dy * s, pivot[1] + dx * s + dy * c]
        };
        let odd = square && (quarters as i64).rem_euclid(2) == 1;
        match self {
            Geometry::Compound { rings } => Some(Geometry::Compound {
                rings: rings
                    .iter()
                    .map(|r| r.iter().map(|&p| rot(p)).collect())
                    .collect(),
            }),
            Geometry::Rails { left, right } => Some(Geometry::Rails {
                left: left.iter().map(|&p| rot(p)).collect(),
                right: right.iter().map(|&p| rot(p)).collect(),
            }),
            Geometry::Text {
                x, y, angle_deg, ..
            } => {
                let mut g = self.clone();
                if let Geometry::Text {
                    x: nx,
                    y: ny,
                    angle_deg: na,
                    path,
                    ..
                } = &mut g
                {
                    [*nx, *ny] = rot([*x, *y]);
                    *na = (*angle_deg + deg) % 360.0;
                    path.iter_mut().for_each(|p| *p = rot(*p));
                }
                Some(g)
            }
            Geometry::Polyline { points, closed } => Some(Geometry::Polyline {
                points: points.iter().map(|&p| rot(p)).collect(),
                closed: *closed,
            }),
            &Geometry::Rect {
                x,
                y,
                width,
                height,
            } if square => {
                let [cx, cy] = rot([x + width / 2.0, y + height / 2.0]);
                let (w, h) = if odd {
                    (height, width)
                } else {
                    (width, height)
                };
                Some(Geometry::Rect {
                    x: cx - w / 2.0,
                    y: cy - h / 2.0,
                    width: w,
                    height: h,
                })
            }
            &Geometry::Ellipse { cx, cy, rx, ry } if square => {
                let [cx, cy] = rot([cx, cy]);
                let (rx, ry) = if odd { (ry, rx) } else { (rx, ry) };
                Some(Geometry::Ellipse { cx, cy, rx, ry })
            }
            Geometry::Rect { .. } | Geometry::Ellipse { .. } => {
                let (pts, closed) = self.to_points();
                Some(Geometry::Polyline {
                    points: pts.into_iter().map(rot).collect(),
                    closed,
                })
            }
        }
    }

    /// The shape mirrored left-right about the vertical line `x = axis` (or, with `horizontal`
    /// false, top-bottom about `y = axis`). Text is mirrored too (its glyphs come out reversed,
    /// as a flipped drawing would); text laid along a path can't be: `None`.
    pub fn flipped(&self, horizontal: bool, axis: f64) -> Option<Geometry> {
        let flip = |v: f64| 2.0 * axis - v;
        let pt = |p: [f64; 2]| {
            if horizontal {
                [flip(p[0]), p[1]]
            } else {
                [p[0], flip(p[1])]
            }
        };
        match self {
            Geometry::Text { path, .. } if path.len() >= 2 => None,
            Geometry::Text {
                x,
                y,
                angle_deg,
                mirror,
                ..
            } => {
                let mut g = self.clone();
                if let Geometry::Text {
                    x: nx,
                    y: ny,
                    angle_deg: na,
                    mirror: nm,
                    ..
                } = &mut g
                {
                    [*nx, *ny] = pt([*x, *y]);
                    *nm = !*mirror;
                    // A vertical axis reverses the turn; a horizontal one also adds a half turn.
                    *na = if horizontal {
                        0.0 - *angle_deg
                    } else {
                        180.0 - *angle_deg
                    } % 360.0;
                }
                Some(g)
            }
            Geometry::Compound { rings } => Some(Geometry::Compound {
                rings: rings
                    .iter()
                    .map(|r| r.iter().map(|&p| pt(p)).collect())
                    .collect(),
            }),
            Geometry::Rails { left, right } => Some(Geometry::Rails {
                left: left.iter().map(|&p| pt(p)).collect(),
                right: right.iter().map(|&p| pt(p)).collect(),
            }),
            Geometry::Polyline { points, closed } => Some(Geometry::Polyline {
                points: points.iter().map(|&p| pt(p)).collect(),
                closed: *closed,
            }),
            &Geometry::Rect {
                x,
                y,
                width,
                height,
            } => Some(if horizontal {
                Geometry::Rect {
                    x: flip(x + width),
                    y,
                    width,
                    height,
                }
            } else {
                Geometry::Rect {
                    x,
                    y: flip(y + height),
                    width,
                    height,
                }
            }),
            &Geometry::Ellipse { cx, cy, rx, ry } => {
                let [cx, cy] = pt([cx, cy]);
                Some(Geometry::Ellipse { cx, cy, rx, ry })
            }
        }
    }

    pub fn translate(&mut self, dx: f64, dy: f64) {
        match self {
            Geometry::Polyline { points, .. } => {
                for p in points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            Geometry::Rect { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Geometry::Ellipse { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            Geometry::Text { x, y, path, .. } => {
                *x += dx;
                *y += dy;
                for p in path {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            Geometry::Compound { rings } => {
                for p in rings.iter_mut().flatten() {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
            Geometry::Rails { left, right } => {
                for p in left.iter_mut().chain(right.iter_mut()) {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
        }
    }

    /// Bounding box as `(min, max)`, or `None` for an empty polyline.
    pub fn bounds(&self) -> Option<([f64; 2], [f64; 2])> {
        let (pts, _) = self.to_points();
        let first = *pts.first()?;
        Some(pts.iter().fold((first, first), |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StitchSpec {
    /// A line of evenly spaced stitches along the outline or path.
    Running {
        #[serde(default = "default_running_length")]
        length_mm: f64,
        /// For text: sew one line down the middle of each stroke (found by thinning the glyphs,
        /// like satin lettering) instead of around the glyph outlines, a single-line look that
        /// works for small text. Ignored for other shapes.
        #[serde(default, skip_serializing_if = "is_default")]
        centerline: bool,
    },
    /// A zig-zag column of `width_mm` centered on the path.
    Satin {
        /// Column width. Ignored for text, where each stroke's own width is used.
        #[serde(default = "default_satin_width")]
        width_mm: f64,
        #[serde(default = "default_density")]
        density_mm: f64,
        /// Sew underlay first so the column sits up and covers the fabric (`underlay_kind` says
        /// what kind). Wide satin may also get it automatically, see `settings.auto_underlay_mm`.
        #[serde(default)]
        underlay: bool,
        #[serde(default, skip_serializing_if = "is_default")]
        underlay_kind: UnderlayKind,
        /// Stitch length of the underlay's running lines, or the spacing of its zig-zag; `None`
        /// uses `settings.satin_underlay_length_mm` / `settings.underlay_spacing_mm`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        underlay_mm: Option<f64>,
    },
    /// Rows of stitches filling the shape's interior (even-odd rule).
    Fill {
        /// Distance between rows.
        #[serde(default = "default_density")]
        density_mm: f64,
        #[serde(default)]
        angle_deg: f64,
        #[serde(default = "default_fill_length")]
        stitch_length_mm: f64,
        /// Sew a sparse crosswise layer first to stabilize the fabric and lift the top stitches.
        #[serde(default)]
        underlay: bool,
        /// Row spacing of the crosswise underlay; `None` uses `settings.underlay_spacing_mm`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        underlay_mm: Option<f64>,
        /// Sew a running-stitch lap around every outline after the fill (a border that also
        /// hides ragged row ends). Open outlines are treated as closed, as the fill does.
        #[serde(default)]
        outline: bool,
        /// Sew a satin column of this width (mm) centered on every outline after the fill, the
        /// usual way to finish a filled shape. 0 means none. With `settings.knockout` on, the fill
        /// is cut back so it doesn't run under the column.
        #[serde(default)]
        border_mm: f64,
        /// Row spacing of the satin border; `None` uses the fill's `density_mm`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border_density_mm: Option<f64>,
        /// Sew underlay (a center run, or edge runs and a zig-zag for a wide border) under the
        /// satin border.
        #[serde(default, skip_serializing_if = "is_default")]
        border_underlay: bool,
        /// How the interior is laid out.
        #[serde(default, skip_serializing_if = "is_default")]
        style: FillStyle,
        /// With `style: tatami`, rows turn gradually from `angle_deg` to this angle across the
        /// shape (a fan or gradient). `None` keeps every row at `angle_deg`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_end_deg: Option<f64>,
        /// Where the needle drops land from row to row, which sets the texture of the fill.
        #[serde(default, skip_serializing_if = "is_default")]
        stagger: Stagger,
    },
    /// Rows of X-shaped cross stitches on a grid of `size_mm` cells, over the shape's interior
    /// (cells whose center is inside; even-odd, so holes stay empty).
    Cross {
        #[serde(default = "default_cross_size")]
        size_mm: f64,
    },
    /// Needle penetrations on a staggered grid inside the shape, one per sequin, for a sequin
    /// attachment. JEF has no sequin commands, so only the placement points are written; they
    /// are joined by ordinary thread.
    Sequins {
        #[serde(default = "default_sequin_diameter")]
        diameter_mm: f64,
    },
    /// Appliqué: a placement line, a tack-down line, then a satin cover stitch of `width_mm`
    /// around the edge. Each step is its own thread block, so the machine stops between them
    /// for the fabric to be placed and trimmed.
    Applique {
        #[serde(default = "default_satin_width")]
        width_mm: f64,
        #[serde(default = "default_density")]
        density_mm: f64,
        /// Thread for the placement and tack-down lines; `None` uses the object's color.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        guide_color: Option<ColorSpec>,
    },
}

fn default_cross_size() -> f64 {
    2.0
}
fn default_sequin_diameter() -> f64 {
    4.0
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// What a satin column is underlaid with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnderlayKind {
    /// One running line down the middle (fine for narrow columns).
    #[default]
    CenterRun,
    /// A running line just inside each edge.
    EdgeRun,
    /// A coarse zig-zag from edge to edge.
    Zigzag,
    /// Edge runs, then a zig-zag over them (the usual choice for wide columns).
    EdgeAndZigzag,
}

/// The layout of a fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillStyle {
    /// Parallel rows at `angle_deg` (the usual fill).
    #[default]
    Tatami,
    /// Concentric loops following the outline inward, linked into one spiral-like path.
    /// `angle_deg`, `angle_end_deg`, `stagger` and pull compensation don't apply.
    Contour,
}

/// How needle drops in neighbouring rows of a tatami fill are offset from each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stagger {
    /// Each row shifts by a third of the stitch length (the classic brick pattern).
    #[default]
    Thirds,
    /// Each row shifts by half a stitch, giving a regular herringbone-like texture.
    Halves,
    /// Needle drops line up in columns, which shows as ridges (a decorative look).
    Aligned,
    /// Each row gets its own pseudo-random offset (the same on every run).
    Random,
}

fn default_running_length() -> f64 {
    2.5
}
fn default_satin_width() -> f64 {
    3.0
}
fn default_density() -> f64 {
    0.4
}
fn default_fill_length() -> f64 {
    3.5
}

/// Either `"#rrggbb"` (snapped to the nearest Janome thread) or `{"jef": 10}`
/// to pick a palette index directly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ColorSpec {
    Hex(String),
    Jef { jef: u8 },
}

impl ColorSpec {
    /// The JEF palette index (1..=78) this color resolves to.
    pub fn resolve(&self) -> Result<u8, Error> {
        match self {
            ColorSpec::Jef { jef } => match jef::palette::color(*jef) {
                Some(_) => Ok(*jef),
                None => Err(Error::Invalid(format!("jef color {jef} is not in 1..=78"))),
            },
            ColorSpec::Hex(s) => {
                let h = s.strip_prefix('#').unwrap_or(s);
                let bad = || Error::Invalid(format!("bad color {s:?}, expected \"#rrggbb\""));
                if h.len() != 6 || !h.is_ascii() {
                    return Err(bad());
                }
                let v = u32::from_str_radix(h, 16).map_err(|_| bad())?;
                Ok(jef::palette::nearest([
                    (v >> 16) as u8,
                    (v >> 8) as u8,
                    v as u8,
                ]))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(ColorSpec::Hex("#ff0000".into()).resolve().unwrap(), 10);
        assert_eq!(ColorSpec::Jef { jef: 12 }.resolve().unwrap(), 12);
        assert!(ColorSpec::Jef { jef: 0 }.resolve().is_err());
        assert!(ColorSpec::Hex("red".into()).resolve().is_err());
    }

    #[test]
    fn geometry_helpers() {
        let mut g = Geometry::Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        assert_eq!(g.bounds(), Some(([1.0, 2.0], [4.0, 6.0])));
        g.translate(10.0, -2.0);
        assert_eq!(g.bounds(), Some(([11.0, 0.0], [14.0, 4.0])));
        let e = Geometry::Ellipse {
            cx: 0.0,
            cy: 0.0,
            rx: 5.0,
            ry: 2.0,
        };
        let (lo, hi) = e.bounds().unwrap();
        assert!((hi[0] - 5.0).abs() < 1e-9 && (lo[0] + 5.0).abs() < 0.1);
        assert!(e.to_points().1);
        let empty = Geometry::Polyline {
            points: vec![],
            closed: false,
        };
        assert_eq!(empty.bounds(), None);
    }

    #[test]
    fn text_objects_round_trip_with_defaults() {
        let json = r##"{"objects":[{"geometry":{"type":"text","text":"Hi\nthere","x":1,"y":2,"height_mm":8},
            "stitch":{"type":"fill"},"color":"#000000"}]}"##;
        let p = Project::from_json(json).unwrap();
        match &p.objects[0].geometry {
            Geometry::Text {
                text,
                font,
                align,
                letter_spacing_mm,
                ..
            } => {
                assert_eq!(
                    text,
                    "Hi
there"
                );
                assert_eq!(*font, Font::SansBold);
                assert_eq!(*align, Align::Left);
                assert_eq!(*letter_spacing_mm, 0.0);
            }
            g => panic!("{g:?}"),
        }
        let again = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(again.objects[0].geometry, p.objects[0].geometry);
        let (lo, hi) = p.objects[0].geometry.bounds().unwrap();
        assert!(hi[0] > lo[0] && hi[1] > lo[1]);
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn quarter_turns_keep_rects_and_ellipses_exact() {
        let r = Geometry::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 4.0,
        };
        // 90 degrees clockwise about (0,0): (x,y) -> (-y,x), so the box lands left of the pivot.
        let g = r.rotated(90.0, [0.0, 0.0]).unwrap();
        assert_eq!(
            g,
            Geometry::Rect {
                x: -4.0,
                y: 0.0,
                width: 4.0,
                height: 10.0
            }
        );
        assert_eq!(
            r.rotated(180.0, [5.0, 2.0]).unwrap(),
            r,
            "half turn about its own center"
        );
        assert_eq!(
            r.rotated(-90.0, [0.0, 0.0]).unwrap().bounds(),
            Some(([0.0, -10.0], [4.0, 0.0]))
        );
        let e = Geometry::Ellipse {
            cx: 3.0,
            cy: 0.0,
            rx: 5.0,
            ry: 2.0,
        };
        assert_eq!(
            e.rotated(90.0, [0.0, 0.0]).unwrap(),
            Geometry::Ellipse {
                cx: 0.0,
                cy: 3.0,
                rx: 2.0,
                ry: 5.0
            }
        );
    }

    #[test]
    fn other_angles_turn_shapes_into_polylines_that_keep_their_size() {
        let r = Geometry::Rect {
            x: -5.0,
            y: -2.0,
            width: 10.0,
            height: 4.0,
        };
        let Some(Geometry::Polyline { points, closed }) = r.rotated(30.0, [0.0, 0.0]) else {
            panic!("expected a polyline")
        };
        assert!(closed && points.len() == 4);
        let side =
            |a: usize, b: usize| (points[a][0] - points[b][0]).hypot(points[a][1] - points[b][1]);
        assert!((side(0, 1) - 10.0).abs() < 1e-9 && (side(1, 2) - 4.0).abs() < 1e-9);
        // Clockwise on screen: the top-left corner (-5,-2) swings up and to the left... check one.
        let (s, c) = 30f64.to_radians().sin_cos();
        assert!(close(points[0], [-5.0 * c + 2.0 * s, -5.0 * s - 2.0 * c]));
        // Rotating back restores the original corners.
        let Some(Geometry::Polyline { points: back, .. }) = Geometry::Polyline {
            points: points.clone(),
            closed: true,
        }
        .rotated(-30.0, [0.0, 0.0]) else {
            panic!()
        };
        assert!(close(back[0], [-5.0, -2.0]) && close(back[2], [5.0, 2.0]));
    }

    #[test]
    fn flips_mirror_about_an_axis_and_text_mirrors_its_glyphs() {
        let r = Geometry::Rect {
            x: 2.0,
            y: 0.0,
            width: 4.0,
            height: 3.0,
        };
        assert_eq!(
            r.flipped(true, 0.0).unwrap(),
            Geometry::Rect {
                x: -6.0,
                y: 0.0,
                width: 4.0,
                height: 3.0
            }
        );
        assert_eq!(
            r.flipped(false, 0.0).unwrap(),
            Geometry::Rect {
                x: 2.0,
                y: -3.0,
                width: 4.0,
                height: 3.0
            }
        );
        let l = Geometry::Polyline {
            points: vec![[1.0, 1.0], [3.0, 2.0]],
            closed: false,
        };
        assert_eq!(
            l.flipped(true, 2.0).unwrap(),
            Geometry::Polyline {
                points: vec![[3.0, 1.0], [1.0, 2.0]],
                closed: false
            }
        );
        let text = Geometry::Text {
            text: "A".into(),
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
        // Flipping mirrors the glyphs: the reflected outline matches the flipped one exactly.
        let flipped = text.flipped(true, 3.0).unwrap();
        let (a, b) = (text.rings(), flipped.rings());
        assert_eq!(a.len(), b.len());
        for (ra, rb) in a.iter().zip(&b) {
            for (p, q) in ra.0.iter().zip(&rb.0) {
                assert!((q[0] - (6.0 - p[0])).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6);
            }
        }
        // Flipping top to bottom reflects y.
        let upside = text.flipped(false, 1.0).unwrap();
        for (ra, rb) in text.rings().iter().zip(&upside.rings()) {
            for (p, q) in ra.0.iter().zip(&rb.0) {
                assert!((q[0] - p[0]).abs() < 1e-6 && (q[1] - (2.0 - p[1])).abs() < 1e-6);
            }
        }
        // Flipping twice gets the original back.
        let back = flipped.flipped(true, 3.0).unwrap();
        for (ra, rb) in text.rings().iter().zip(&back.rings()) {
            for (p, q) in ra.0.iter().zip(&rb.0) {
                assert!((q[0] - p[0]).abs() < 1e-6 && (q[1] - p[1]).abs() < 1e-6);
            }
        }
        // Text along a path can't be flipped.
        let mut on_path = text.clone();
        if let Geometry::Text { path, .. } = &mut on_path {
            *path = vec![[0.0, 0.0], [10.0, 0.0]];
        }
        assert!(on_path.flipped(true, 0.0).is_none());
    }

    fn sample_text(x: f64, y: f64, angle_deg: f64) -> Geometry {
        Geometry::Text {
            text: "HI".into(),
            x,
            y,
            height_mm: 10.0,
            font: Default::default(),
            align: Default::default(),
            letter_spacing_mm: 0.0,
            angle_deg,
            kerning: false,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        }
    }

    #[test]
    fn text_rotates_about_its_anchor() {
        let flat = sample_text(5.0, 7.0, 0.0);
        let turned = sample_text(5.0, 7.0, 90.0);
        let (lo, hi) = flat.bounds().unwrap();
        let (tlo, thi) = turned.bounds().unwrap();
        // A quarter turn swaps width and height of the ink box.
        assert!(((thi[0] - tlo[0]) - (hi[1] - lo[1])).abs() < 0.01);
        assert!(((thi[1] - tlo[1]) - (hi[0] - lo[0])).abs() < 0.01);
        // The anchor (baseline start) stays put: it was the origin of the rotation.
        let first = |g: &Geometry| g.rings()[0].0[0];
        let (a, b) = (first(&flat), first(&turned));
        let (dx, dy) = (a[0] - 5.0, a[1] - 7.0);
        assert!((b[0] - (5.0 - dy)).abs() < 1e-6 && (b[1] - (7.0 + dx)).abs() < 1e-6);
    }

    #[test]
    fn rotating_text_moves_its_anchor_and_accumulates_the_angle() {
        let t = sample_text(10.0, 0.0, 30.0);
        let Some(Geometry::Text {
            x, y, angle_deg, ..
        }) = t.rotated(90.0, [0.0, 0.0])
        else {
            panic!()
        };
        assert!(x.abs() < 1e-9 && (y - 10.0).abs() < 1e-9, "({x}, {y})");
        assert!((angle_deg - 120.0).abs() < 1e-9);
        // Rotating the same text in two steps equals one rotation.
        let two = t
            .rotated(40.0, [3.0, 4.0])
            .unwrap()
            .rotated(50.0, [3.0, 4.0])
            .unwrap();
        let one = t.rotated(90.0, [3.0, 4.0]).unwrap();
        let (a, b) = (two.bounds().unwrap(), one.bounds().unwrap());
        assert!((a.0[0] - b.0[0]).abs() < 1e-6 && (a.1[1] - b.1[1]).abs() < 1e-6);
    }

    #[test]
    fn angle_defaults_to_zero_for_old_files() {
        let g: Geometry =
            serde_json::from_str(r#"{"type":"text","text":"A","x":0,"y":0,"height_mm":8}"#)
                .unwrap();
        assert!(matches!(g, Geometry::Text { angle_deg, .. } if angle_deg == 0.0));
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
    fn compound_shapes_round_trip_and_report_every_ring() {
        let json = serde_json::to_string(&donut()).unwrap();
        assert!(json.contains("\"type\":\"compound\""));
        let back: Geometry = serde_json::from_str(&json).unwrap();
        assert_eq!(back, donut());
        assert_eq!(donut().rings().len(), 2);
        // The outline used for selection is the bounding box of all rings.
        assert_eq!(donut().bounds(), Some(([0.0, 0.0], [20.0, 20.0])));
        assert!(serde_json::from_str::<Geometry>(r#"{"type":"compound"}"#).is_err());
    }

    #[test]
    fn compound_shapes_move_rotate_and_flip_as_one() {
        let mut g = donut();
        g.translate(5.0, -3.0);
        assert_eq!(g.bounds(), Some(([5.0, -3.0], [25.0, 17.0])));
        let turned = donut().rotated(90.0, [10.0, 10.0]).unwrap();
        assert_eq!(
            turned.bounds(),
            donut().bounds(),
            "a square donut turned about its center"
        );
        assert_eq!(turned.rings().len(), 2, "the hole is kept");
        let flipped = donut().flipped(true, 0.0).unwrap();
        assert_eq!(flipped.bounds(), Some(([-20.0, 0.0], [0.0, 20.0])));
    }

    #[test]
    fn centering_puts_the_bounding_box_on_the_origin() {
        let mut p = Project::from_json(
            r##"{"objects":[
              {"geometry":{"type":"rect","x":10,"y":20,"width":10,"height":10},"stitch":{"type":"fill"},"color":"#000000"},
              {"geometry":{"type":"polyline","points":[[40,0],[50,5]]},"stitch":{"type":"running"},"color":"#000000"}]}"##,
        )
        .unwrap();
        assert_eq!(p.bounds(), Some(([10.0, 0.0], [50.0, 30.0])));
        p.center();
        assert_eq!(p.bounds(), Some(([-20.0, -15.0], [20.0, 15.0])));
        let mut empty = Project::from_json(r#"{"objects":[]}"#).unwrap();
        empty.center();
        assert_eq!(empty.bounds(), None);
    }

    #[test]
    fn typos_are_rejected() {
        let bad = r##"{"objects":[{"geometry":{"type":"rect","x":0,"y":0,"width":1,"height":1},
            "stitch":{"type":"fill","densty_mm":0.4},"color":"#000000"}]}"##;
        assert!(Project::from_json(bad).is_err());
        let bad = r#"{"objects":[],"hoopp":"50x50"}"#;
        assert!(Project::from_json(bad).is_err());
    }

    #[test]
    fn guides_round_trip_and_are_left_out_when_empty() {
        let none = Project::from_json(r#"{"objects":[]}"#).unwrap();
        assert!(none.guides.is_empty());
        assert!(
            !none.to_json().unwrap().contains("guides"),
            "old files stay unchanged"
        );
        let p = Project::from_json(
            r#"{"guides":[{"axis":"vertical","mm":12.5},{"axis":"horizontal","mm":-3}],"objects":[]}"#,
        )
        .unwrap();
        assert_eq!(
            p.guides[0],
            Guide {
                axis: GuideAxis::Vertical,
                mm: 12.5
            }
        );
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back, p);
        assert!(
            Project::from_json(r#"{"guides":[{"axis":"diagonal","mm":1}],"objects":[]}"#).is_err()
        );
    }

    #[test]
    fn defaults_and_round_trip() {
        let json = r#"{"objects":[{"geometry":{"type":"ellipse","cx":0,"cy":0,"rx":5,"ry":5},
            "stitch":{"type":"fill"},"color":{"jef":3}}]}"#;
        let p = Project::from_json(json).unwrap();
        assert_eq!(p.hoop, HoopSpec::H110x110);
        let again = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(again.objects.len(), 1);
        assert!(matches!(
            again.objects[0].stitch,
            StitchSpec::Fill { density_mm, .. } if density_mm == 0.4
        ));
    }
}
