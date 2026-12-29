//! Reference layers: a JEF file or a picture shown behind the design, locked (they can't be
//! picked or moved on the canvas; the panel edits them). Files come from the File menu or by
//! dropping them on the window, and are stored in the project's container.

use crate::app::{App, DrawPath};
use eframe::egui::{self, Color32, Pos2, Rect, Stroke, TextureHandle, TextureOptions, Ui, pos2};
use std::collections::HashMap;
use std::path::Path;
use stitched_up_core::model::{Reference, ReferenceKind};

/// Pictures wider or taller than this are shrunk for display (the original is kept in the file).
const MAX_TEXTURE_PX: u32 = 2048;

/// What a dropped or chosen file is, by its extension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    /// A project (JSON or container): opens, replacing the current one.
    Project,
    Svg,
    Jef,
    Image,
    Unknown,
}

pub fn file_kind(path: &Path) -> FileKind {
    match path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .as_deref()
    {
        Some("json" | "stitched") => FileKind::Project,
        Some("svg") => FileKind::Svg,
        Some("jef") => FileKind::Jef,
        Some("png" | "jpg" | "jpeg") => FileKind::Image,
        _ => FileKind::Unknown,
    }
}

pub struct ImageRef {
    pub texture: TextureHandle,
    /// The picture's size in pixels.
    pub size: [usize; 2],
}

/// A JEF reference decoded for drawing: its stitch paths in the file's own mm coordinates.
pub struct JefRef {
    pub paths: Vec<DrawPath>,
    /// Bounds of the stitches in the file's own mm.
    pub lo: [f64; 2],
    pub hi: [f64; 2],
}

/// Decoded forms of the reference assets, built on demand and kept by asset name.
#[derive(Default)]
pub struct RefCache {
    pub images: HashMap<String, ImageRef>,
    /// `None` marks a file that could not be decoded (so it isn't retried every frame).
    pub jefs: HashMap<String, Option<JefRef>>,
    pub broken_images: std::collections::HashSet<String>,
}

fn decode_jef(bytes: &[u8]) -> Option<JefRef> {
    let jef = jef::read(bytes).ok()?;
    let paths = stitched_up_core::preview::paths(&jef.design)
        .into_iter()
        .map(|p| crate::compiler::draw_path(&jef.design, p))
        .collect::<Vec<DrawPath>>();
    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in &paths {
        lo = [lo[0].min(f64::from(p.lo.x)), lo[1].min(f64::from(p.lo.y))];
        hi = [hi[0].max(f64::from(p.hi.x)), hi[1].max(f64::from(p.hi.y))];
    }
    if paths.is_empty() {
        (lo, hi) = ([0.0; 2], [0.0; 2]);
    }
    Some(JefRef { paths, lo, hi })
}

fn decode_image(bytes: &[u8]) -> Option<(egui::ColorImage, [usize; 2])> {
    let img = image::load_from_memory(bytes).ok()?;
    let size = [img.width() as usize, img.height() as usize];
    let shown = if img.width().max(img.height()) > MAX_TEXTURE_PX {
        img.resize(
            MAX_TEXTURE_PX,
            MAX_TEXTURE_PX,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgba = shown.to_rgba8();
    let shown_size = [rgba.width() as usize, rgba.height() as usize];
    Some((
        egui::ColorImage::from_rgba_unmultiplied(shown_size, rgba.as_raw()),
        size,
    ))
}

/// Where a point of the reference's own coordinates lands on the hoop (mm).
fn place(r: &Reference, p: [f64; 2]) -> [f64; 2] {
    let (s, c) = r.angle_deg.to_radians().sin_cos();
    let (x, y) = (p[0] * r.scale, p[1] * r.scale);
    [r.x_mm + x * c - y * s, r.y_mm + x * s + y * c]
}

/// Where a point on the hoop (mm) lies in the reference's own coordinates: the inverse of
/// [`place`].
fn unplace(r: &Reference, p: [f64; 2]) -> [f64; 2] {
    let (s, c) = r.angle_deg.to_radians().sin_cos();
    let (x, y) = (p[0] - r.x_mm, p[1] - r.y_mm);
    let k = if r.scale.abs() > 1e-12 { r.scale } else { 1.0 };
    [(x * c + y * s) / k, (-x * s + y * c) / k]
}

/// The middle of each edge of a reference's corners (top left, top right, bottom right, bottom
/// left), in crop order: left, top, right, bottom.
fn edge_middles(c: &[[f64; 2]; 4]) -> [[f64; 2]; 4] {
    let mid = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    [
        mid(c[3], c[0]),
        mid(c[0], c[1]),
        mid(c[1], c[2]),
        mid(c[2], c[3]),
    ]
}

/// The average color of the opaque pixels within `r` pixels of (`x`, `y`), so a pick on an
/// anti-aliased edge or a noisy photo isn't thrown off by one pixel. `None` if outside the
/// picture or transparent.
fn average_around(img: &image::RgbaImage, x: f64, y: f64, r: i64) -> Option<[u8; 3]> {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    let (cx, cy) = (x.floor() as i64, y.floor() as i64);
    if cx < 0 || cy < 0 || cx >= w || cy >= h {
        return None;
    }
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for py in (cy - r).max(0)..=(cy + r).min(h - 1) {
        for px in (cx - r).max(0)..=(cx + r).min(w - 1) {
            let p = img.get_pixel(px as u32, py as u32).0;
            if p[3] >= 128 {
                for k in 0..3 {
                    sum[k] += u64::from(p[k]);
                }
                n += 1;
            }
        }
    }
    (n > 0).then(|| sum.map(|v| (v / n) as u8))
}

/// The least of a picture that cropping leaves showing, as a fraction of each side.
const MIN_SHOWN: f64 = 0.05;

/// The crop fractions made safe: each within the picture, leaving something to show.
fn crop_of(r: &Reference) -> [f64; 4] {
    let c = r.crop.map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 0.95)
        } else {
            0.0
        }
    });
    let fit = |a: f64, b: f64| if a + b > 0.95 { 0.95 / (a + b) } else { 1.0 };
    let (kx, ky) = (fit(c[0], c[2]), fit(c[1], c[3]));
    [c[0] * kx, c[1] * ky, c[2] * kx, c[3] * ky]
}

/// How close (in screen pixels) to a corner a press must be to scale a reference.
pub const REF_HANDLE_PX: f32 = 9.0;

impl App {
    /// A reference layer's bounds before scaling, relative to its position (`x_mm`, `y_mm`):
    /// pixels around the center for a picture, the file's mm for a JEF. `None` until decoded.
    fn local_box(&self, r: &Reference) -> Option<([f64; 2], [f64; 2])> {
        match r.kind {
            ReferenceKind::Image => {
                let img = self.ref_cache.images.get(&r.asset)?;
                let (w, h) = (img.size[0] as f64, img.size[1] as f64);
                let [l, t, r, b] = crop_of(r);
                Some((
                    [(l - 0.5) * w, (t - 0.5) * h],
                    [(0.5 - r) * w, (0.5 - b) * h],
                ))
            }
            ReferenceKind::Jef => {
                let jef = self.ref_cache.jefs.get(&r.asset)?.as_ref()?;
                Some((jef.lo, jef.hi))
            }
        }
    }

    /// The corners of reference layer `i` on the hoop (mm), clockwise from its own top left.
    pub fn ref_corners(&self, i: usize) -> Option<[[f64; 2]; 4]> {
        let r = self.project.references.get(i)?;
        let (lo, hi) = self.local_box(r)?;
        Some([lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]].map(|p| place(r, p)))
    }

    /// The bounding box of reference layer `i` on the hoop, in mm.
    #[cfg(test)]
    pub fn ref_box(&self, i: usize) -> Option<([f64; 2], [f64; 2])> {
        let c = self.ref_corners(i)?;
        Some(
            c.iter()
                .fold(([f64::MAX; 2], [f64::MIN; 2]), |(lo, hi), p| {
                    (
                        [lo[0].min(p[0]), lo[1].min(p[1])],
                        [hi[0].max(p[0]), hi[1].max(p[1])],
                    )
                }),
        )
    }

    /// Change reference `i` with `f`, then shift it so its middle stays where it was.
    fn about_middle(&mut self, i: usize, f: impl FnOnce(&mut Reference)) {
        let Some(c) = self.ref_corners(i) else { return };
        let before = [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0];
        f(&mut self.project.references[i]);
        let Some(c) = self.ref_corners(i) else { return };
        let r = &mut self.project.references[i];
        r.x_mm += before[0] - (c[0][0] + c[2][0]) / 2.0;
        r.y_mm += before[1] - (c[0][1] + c[2][1]) / 2.0;
    }

    /// Set reference `i`'s scale, keeping the middle of its box where it is.
    pub fn scale_reference(&mut self, i: usize, scale: f64) {
        self.about_middle(i, |r| r.scale = scale);
    }

    /// Set reference `i`'s angle, keeping the middle of its box where it is.
    pub fn rotate_reference(&mut self, i: usize, deg: f64) {
        self.about_middle(i, |r| r.angle_deg = (deg + 180.0).rem_euclid(360.0) - 180.0);
    }

    /// Where the rotate handle of the reference being adjusted is on screen.
    fn ref_rotate_handle(&self, rect: Rect) -> Option<Pos2> {
        let c = self.ref_corners(self.ref_adjust?)?;
        let s = c.map(|p| self.view.to_screen(rect, p));
        let top = s[0] + (s[1] - s[0]) / 2.0;
        let up = (s[0] - s[3]).normalized();
        Some(top + up * 24.0)
    }

    /// What a press at screen point `s` does to the reference being adjusted: grab a corner to
    /// scale it, the handle above it to turn it, or its inside to move it. `None` if the press
    /// misses it.
    pub fn ref_grab(&self, rect: Rect, s: Pos2) -> Option<crate::app::Drag> {
        use crate::app::Drag;
        let idx = self.ref_adjust?;
        let c = self.ref_corners(idx)?;
        let r = &self.project.references[idx];
        let center = [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0];
        let w = self.view.to_world(rect, s);
        if r.kind == ReferenceKind::Image {
            for (side, m) in edge_middles(&c).into_iter().enumerate() {
                if self.view.to_screen(rect, m).distance(s) <= REF_HANDLE_PX {
                    return Some(Drag::RefCrop { idx, side });
                }
            }
        }
        for corner in c {
            if self.view.to_screen(rect, corner).distance(s) <= REF_HANDLE_PX {
                return Some(Drag::RefScale {
                    idx,
                    center,
                    grab_dist: (corner[0] - center[0])
                        .hypot(corner[1] - center[1])
                        .max(1e-6),
                    start_scale: r.scale,
                });
            }
        }
        if self.ref_rotate_handle(rect)?.distance(s) <= REF_HANDLE_PX {
            return Some(Drag::RefRotate {
                idx,
                center,
                grab: w,
                start: r.angle_deg,
            });
        }
        crate::edit::point_in_polygon(w, &c).then_some(Drag::RefMove {
            idx,
            grab: w,
            start: [r.x_mm, r.y_mm],
        })
    }

    /// Follow the pointer (world mm) while a reference is moved, scaled or turned. `step` rounds
    /// the angle; `snap` adjusts where the middle of a moved reference lands.
    pub fn drag_reference(
        &mut self,
        drag: crate::app::Drag,
        to: [f64; 2],
        step: Option<f64>,
        snap: &dyn Fn([f64; 2]) -> [f64; 2],
    ) {
        use crate::app::Drag;
        match drag {
            Drag::RefMove { idx, grab, start } => {
                if let Some(r) = self.project.references.get_mut(idx) {
                    r.x_mm = start[0] + to[0] - grab[0];
                    r.y_mm = start[1] + to[1] - grab[1];
                }
                if let Some(c) = self.ref_corners(idx) {
                    let mid = [(c[0][0] + c[2][0]) / 2.0, (c[0][1] + c[2][1]) / 2.0];
                    let s = snap(mid);
                    let r = &mut self.project.references[idx];
                    r.x_mm += s[0] - mid[0];
                    r.y_mm += s[1] - mid[1];
                }
            }
            Drag::RefScale {
                idx,
                center,
                grab_dist,
                start_scale,
            } => {
                let d = (to[0] - center[0]).hypot(to[1] - center[1]);
                let scale = (start_scale * d / grab_dist).max(start_scale * 0.01);
                self.scale_reference(idx, scale);
            }
            Drag::RefRotate {
                idx,
                center,
                grab,
                start,
            } => {
                let deg = start + crate::edit::rotation_angle(center, grab, to, None);
                let deg = step.map_or(deg, |s| (deg / s).round() * s);
                self.rotate_reference(idx, deg);
            }
            Drag::RefCrop { idx, side } => {
                let Some(size) = self
                    .project
                    .references
                    .get(idx)
                    .and_then(|r| self.ref_cache.images.get(&r.asset))
                    .map(|img| img.size)
                else {
                    return;
                };
                let r = &mut self.project.references[idx];
                let local = unplace(r, to);
                // The pointer as a fraction across the whole picture, 0 at its left or top.
                let f = [
                    local[0] / size[0] as f64 + 0.5,
                    local[1] / size[1] as f64 + 0.5,
                ];
                let mut crop = crop_of(r);
                let (axis, far) = (side % 2, (side + 2) % 4);
                let v = if side < 2 { f[axis] } else { 1.0 - f[axis] };
                crop[side] = v.clamp(0.0, (1.0 - MIN_SHOWN - crop[far]).max(0.0));
                r.crop = crop;
            }
            _ => {}
        }
    }

    /// The box and handles of the reference being adjusted.
    pub fn paint_ref_adjust(&self, painter: &egui::Painter, rect: Rect) {
        let Some(c) = self.ref_adjust.and_then(|i| self.ref_corners(i)) else {
            return;
        };
        let accent = Color32::from_rgb(230, 120, 30);
        let stroke = Stroke::new(1.5, accent);
        let c = c.map(|p| self.view.to_screen(rect, p));
        painter.add(egui::Shape::closed_line(c.to_vec(), stroke));
        if let Some(h) = self.ref_rotate_handle(rect) {
            painter.line_segment([c[0] + (c[1] - c[0]) / 2.0, h], stroke);
            painter.circle_filled(h, 5.0, accent);
        }
        for c in c {
            painter.rect_filled(Rect::from_center_size(c, egui::vec2(9.0, 9.0)), 1.0, accent);
        }
        let picture = self
            .ref_adjust
            .and_then(|i| self.project.references.get(i))
            .is_some_and(|r| r.kind == ReferenceKind::Image);
        if picture {
            // Crop handles: a short bar along the middle of each edge.
            for (k, m) in edge_middles(&c.map(|p| [f64::from(p.x), f64::from(p.y)]))
                .into_iter()
                .enumerate()
            {
                let (a, b) = [(c[3], c[0]), (c[0], c[1]), (c[1], c[2]), (c[2], c[3])][k];
                let along = (b - a).normalized() * 7.0;
                let m = pos2(m[0] as f32, m[1] as f32);
                painter.line_segment([m - along, m + along], Stroke::new(4.0, accent));
            }
        }
    }

    /// Pick the thread color of the picture under `w` (mm): for the selected objects, or for new
    /// shapes when nothing is selected.
    pub fn pick_color_at(&mut self, w: [f64; 2]) {
        self.picking_color = false;
        let hit = (0..self.project.references.len()).rev().find(|&i| {
            let r = &self.project.references[i];
            r.visible
                && r.kind == ReferenceKind::Image
                && self
                    .ref_corners(i)
                    .is_some_and(|c| crate::edit::point_in_polygon(w, &c))
        });
        let Some(i) = hit else {
            self.say("Click on a picture to pick its color", true);
            return;
        };
        let r = &self.project.references[i];
        let Some(img) = self
            .assets
            .get(&r.asset)
            .and_then(|b| image::load_from_memory(b).ok())
            .map(|img| img.to_rgba8())
        else {
            self.say("The picture's file is missing or unreadable", true);
            return;
        };
        let local = unplace(r, w);
        let (pw, ph) = (img.width() as f64, img.height() as f64);
        let (cx, cy) = (local[0] + pw / 2.0, local[1] + ph / 2.0);
        let Some(rgb) = average_around(&img, cx, cy, 2) else {
            self.say("That part of the picture is transparent", true);
            return;
        };
        let index = jef::palette::nearest(rgb);
        let name = jef::palette::color(index)
            .map_or(String::new(), |c| format!("{} ({})", c.name, c.code));
        let targets = self.all_selected();
        if targets.is_empty() {
            self.color = index;
            self.say(format!("New shapes will use {name}"), false);
        } else {
            for &t in &targets {
                self.project.objects[t].color =
                    stitched_up_core::model::ColorSpec::Jef { jef: index };
            }
            self.say(
                format!("Recolored {} objects to {name}", targets.len()),
                false,
            );
        }
    }

    /// Add a JEF or picture file as a reference layer (placed at the hoop center; a picture is
    /// scaled to fill most of the hoop).
    pub fn add_reference_file(&mut self, path: &Path) {
        let kind = match file_kind(path) {
            FileKind::Jef => ReferenceKind::Jef,
            FileKind::Image => ReferenceKind::Image,
            _ => {
                self.say(
                    format!("{} can't be used as a reference", path.display()),
                    true,
                );
                return;
            }
        };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.say(format!("Could not read {}: {e}", path.display()), true);
                return;
            }
        };
        let scale = match kind {
            ReferenceKind::Jef => {
                if decode_jef(&bytes).is_none() {
                    self.say(
                        format!("{} is not a readable JEF file", path.display()),
                        true,
                    );
                    return;
                }
                1.0
            }
            ReferenceKind::Image => {
                let Some((_, size)) = decode_image(&bytes) else {
                    self.say(
                        format!("{} is not a readable picture", path.display()),
                        true,
                    );
                    return;
                };
                let (hw, hh) = self.project.hoop_size();
                (0.8 * hw / size[0] as f64).min(0.8 * hh / size[1] as f64)
            }
        };
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let asset = stitched_up_core::store::asset_name(&bytes, &ext);
        self.assets.insert(asset.clone(), bytes);
        self.project.references.push(Reference {
            name: path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            kind,
            asset,
            x_mm: 0.0,
            y_mm: 0.0,
            scale,
            opacity: 0.5,
            visible: true,
            angle_deg: 0.0,
            crop: [0.0; 4],
        });
        self.say(
            "Added a reference layer behind the design (it is saved in a .stitched file)",
            false,
        );
    }

    /// Decode any reference asset that isn't ready yet (textures need the egui context).
    pub fn prepare_references(&mut self, ctx: &egui::Context) {
        for r in &self.project.references {
            let Some(bytes) = self.assets.get(&r.asset) else {
                continue;
            };
            match r.kind {
                ReferenceKind::Jef => {
                    self.ref_cache
                        .jefs
                        .entry(r.asset.clone())
                        .or_insert_with(|| decode_jef(bytes));
                }
                ReferenceKind::Image => {
                    if self.ref_cache.images.contains_key(&r.asset)
                        || self.ref_cache.broken_images.contains(&r.asset)
                    {
                        continue;
                    }
                    match decode_image(bytes) {
                        Some((color, size)) => {
                            let texture = ctx.load_texture(&r.asset, color, TextureOptions::LINEAR);
                            self.ref_cache
                                .images
                                .insert(r.asset.clone(), ImageRef { texture, size });
                        }
                        None => {
                            self.ref_cache.broken_images.insert(r.asset.clone());
                        }
                    }
                }
            }
        }
    }

    /// Draw the visible reference layers (called before the design so they sit behind it).
    pub fn paint_references(&self, painter: &egui::Painter, rect: Rect) {
        let v = self.view;
        let (vlo, vhi) = v.visible(rect);
        for (i, r) in self.project.references.iter().enumerate() {
            if !r.visible {
                continue;
            }
            let alpha = (r.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            match r.kind {
                ReferenceKind::Image => {
                    let Some(img) = self.ref_cache.images.get(&r.asset) else {
                        continue;
                    };
                    let Some(corners) = self.ref_corners(i) else {
                        continue;
                    };
                    let c = crop_of(r).map(|v| v as f32);
                    let uv = [
                        pos2(c[0], c[1]),
                        pos2(1.0 - c[2], c[1]),
                        pos2(1.0 - c[2], 1.0 - c[3]),
                        pos2(c[0], 1.0 - c[3]),
                    ];
                    let mut mesh = egui::Mesh::with_texture(img.texture.id());
                    for (p, uv) in corners.into_iter().zip(uv) {
                        mesh.vertices.push(egui::epaint::Vertex {
                            pos: v.to_screen(rect, p),
                            uv,
                            color: Color32::from_white_alpha(alpha),
                        });
                    }
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    painter.add(egui::Shape::mesh(mesh));
                }
                ReferenceKind::Jef => {
                    let Some(Some(jef)) = self.ref_cache.jefs.get(&r.asset) else {
                        continue;
                    };
                    let place = |p: Pos2| place(r, [f64::from(p.x), f64::from(p.y)]);
                    for path in &jef.paths {
                        let (lo, hi) = (place(path.lo), place(path.hi));
                        let off =
                            hi[0] < vlo[0] || lo[0] > vhi[0] || hi[1] < vlo[1] || lo[1] > vhi[1];
                        if off && r.angle_deg == 0.0 {
                            continue;
                        }
                        let pts: Vec<Pos2> = path
                            .pts
                            .iter()
                            .map(|&p| v.to_screen(rect, place(p)))
                            .collect();
                        let c = path.color;
                        painter.add(egui::Shape::line(
                            pts,
                            Stroke::new(
                                1.0,
                                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha),
                            ),
                        ));
                    }
                }
            }
        }
    }

    /// Open, import or add as a reference whatever was dropped on the window.
    pub fn handle_dropped(&mut self, paths: Vec<std::path::PathBuf>) {
        let mut opened = false;
        for path in paths {
            match file_kind(&path) {
                FileKind::Project if !opened => {
                    opened = true;
                    self.request_open_path(path);
                }
                FileKind::Project => {}
                FileKind::Svg => self.pending_svg = Some(path),
                FileKind::Jef | FileKind::Image => self.add_reference_file(&path),
                FileKind::Unknown => self.say(
                    format!(
                        "Don't know what to do with {} (try .json, .stitched, .svg, .jef, .png or .jpg)",
                        path.display()
                    ),
                    true,
                ),
            }
        }
    }

    /// Turn picture reference `i` into fill objects over it, and select them.
    pub fn digitize_reference(&mut self, i: usize) {
        let Some(r) = self.project.references.get(i) else {
            return;
        };
        let pixels = self
            .assets
            .get(&r.asset)
            .and_then(|b| image::load_from_memory(b).ok())
            .map(|img| img.to_rgba8());
        let Some(pixels) = pixels else {
            self.say("The picture's file is missing or unreadable", true);
            return;
        };
        // Work on the part left by the crop, upright; the result is turned afterwards.
        let [l, t, rr, b] = crop_of(r);
        let (w, h) = (pixels.width() as f64, pixels.height() as f64);
        let (x0, y0) = ((l * w).round() as u32, (t * h).round() as u32);
        let cw = (((1.0 - rr) * w).round() as u32).saturating_sub(x0).max(1);
        let ch = (((1.0 - b) * h).round() as u32).saturating_sub(y0).max(1);
        let pixels = image::imageops::crop_imm(&pixels, x0, y0, cw, ch).to_image();
        let middle = [
            r.x_mm + (x0 as f64 + cw as f64 / 2.0 - w / 2.0) * r.scale,
            r.y_mm + (y0 as f64 + ch as f64 / 2.0 - h / 2.0) * r.scale,
        ];
        let mut objects = stitched_up_core::digitize::digitize(
            &stitched_up_core::digitize::Picture {
                rgba: pixels.as_raw(),
                width: pixels.width() as usize,
                height: pixels.height() as usize,
            },
            r.scale,
            middle,
            &self.digitize,
        );
        if r.angle_deg != 0.0 {
            for o in &mut objects {
                if let Some(g) = o.geometry.rotated(r.angle_deg, [r.x_mm, r.y_mm]) {
                    o.geometry = g;
                }
            }
        }
        if objects.is_empty() {
            self.say("Nothing to stitch was found in the picture", true);
            return;
        }
        let colors: std::collections::HashSet<String> =
            objects.iter().map(|o| format!("{:?}", o.color)).collect();
        let first = self.project.objects.len();
        let n = objects.len();
        self.project.objects.extend(objects);
        self.select_set((first..first + n).collect());
        self.say(
            format!(
                "Made {n} fill objects in {} colors from the picture; check them before sewing",
                colors.len()
            ),
            false,
        );
    }

    /// The panel that lists and edits the reference layers.
    pub fn references_section(&mut self, ui: &mut Ui) {
        if self.project.references.is_empty() {
            return;
        }
        egui::CollapsingHeader::new(egui::RichText::new("Reference layers").heading())
            .default_open(true)
            .show(ui, |ui| {
                let mut remove = None;
                let mut digitize = None;
                let mut adjust = self.ref_adjust;
                let mut turn = None;
                for (n, r) in self.project.references.iter_mut().enumerate() {
                    ui.push_id(n, |ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut r.visible, "");
                            ui.label(&r.name);
                            if ui.small_button("Remove").clicked() {
                                remove = Some(n);
                            }
                            let on = adjust == Some(n);
                            if ui
                                .selectable_label(on, "Adjust")
                                .on_hover_text(
                                    "Drag it on the canvas to move it, a corner to size it, or the round handle to turn it (Esc ends)",
                                )
                                .clicked()
                            {
                                adjust = if on { None } else { Some(n) };
                            }
                        });
                        let present = self.assets.contains_key(&r.asset);
                        if !present {
                            ui.colored_label(
                                Color32::from_rgb(220, 120, 40),
                                "file missing (re-add it)",
                            );
                        }
                        egui::Grid::new("ref").num_columns(2).show(ui, |ui| {
                            ui.label("Opacity");
                            ui.add(egui::Slider::new(&mut r.opacity, 0.0..=1.0));
                            ui.end_row();
                            ui.label("Center X");
                            ui.add(
                                egui::DragValue::new(&mut r.x_mm).speed(0.2).suffix(" mm"),
                            );
                            ui.end_row();
                            ui.label("Center Y");
                            ui.add(
                                egui::DragValue::new(&mut r.y_mm).speed(0.2).suffix(" mm"),
                            );
                            ui.end_row();
                            ui.label("Angle");
                            let mut deg = r.angle_deg;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut deg)
                                        .speed(0.5)
                                        .range(-180.0..=180.0)
                                        .suffix(" deg"),
                                )
                                .changed()
                            {
                                turn = Some((n, deg));
                            }
                            ui.end_row();
                            if r.kind == ReferenceKind::Image {
                                for (label, a, b) in
                                    [("Crop left/right", 0, 2), ("Crop top/bottom", 1, 3)]
                                {
                                    ui.label(label);
                                    ui.horizontal(|ui| {
                                        for k in [a, b] {
                                            let mut pct = r.crop[k] * 100.0;
                                            if ui
                                                .add(
                                                    egui::DragValue::new(&mut pct)
                                                        .speed(0.5)
                                                        .range(0.0..=(1.0 - MIN_SHOWN) * 100.0)
                                                        .suffix("%"),
                                                )
                                                .changed()
                                            {
                                                r.crop[k] = pct / 100.0;
                                            }
                                        }
                                    });
                                    ui.end_row();
                                }
                            }
                            match (r.kind, self.ref_cache.images.get(&r.asset)) {
                                (ReferenceKind::Image, Some(img)) => {
                                    // Width in mm; the height follows the picture's shape.
                                    let mut width = img.size[0] as f64 * r.scale;
                                    ui.label("Width");
                                    if ui
                                        .add(
                                            egui::DragValue::new(&mut width)
                                                .speed(0.5)
                                                .range(1.0..=2000.0)
                                                .suffix(" mm"),
                                        )
                                        .changed()
                                    {
                                        r.scale = width / img.size[0] as f64;
                                    }
                                    ui.end_row();
                                }
                                (ReferenceKind::Jef, _) => {
                                    ui.label("Scale");
                                    ui.add(
                                        egui::DragValue::new(&mut r.scale)
                                            .speed(0.01)
                                            .range(0.05..=20.0),
                                    );
                                    ui.end_row();
                                }
                                _ => {}
                            }
                        });
                        if r.kind == ReferenceKind::Image && present {
                            let on = self.picking_color;
                            if ui
                                .selectable_label(on, "Pick color")
                                .on_hover_text("Click the picture to use its color for the selected objects, or for new shapes")
                                .clicked()
                            {
                                self.picking_color = !on;
                            }
                            ui.horizontal(|ui| {
                                if ui
                                    .button("Digitize")
                                    .on_hover_text(
                                        "Make fill objects from the picture's colors (best for flat artwork)",
                                    )
                                    .clicked()
                                {
                                    digitize = Some(n);
                                }
                                ui.label("up to");
                                ui.add(
                                    egui::DragValue::new(&mut self.digitize.max_colors)
                                        .range(1..=20),
                                );
                                ui.label("colors");
                            });
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.digitize.skip_background, "Skip background");
                                ui.add_enabled(
                                    self.digitize.skip_background,
                                    egui::Checkbox::new(&mut self.digitize.keep_enclosed, "but sew enclosed"),
                                )
                                .on_hover_text("Still sew areas of the background color that other colors surround, such as the white of an eye");
                                ui.checkbox(&mut self.digitize.lines, "Trace lines")
                                    .on_hover_text("Sew thin drawn lines as running or satin stitch instead of fills");
                                ui.label("min");
                                ui.add(
                                    egui::DragValue::new(&mut self.digitize.min_area_mm2)
                                        .range(0.5..=100.0)
                                        .speed(0.1)
                                        .suffix(" mm²"),
                                );
                            });
                        }
                        ui.separator();
                    });
                }
                self.ref_adjust = adjust;
                if let Some((n, deg)) = turn {
                    self.rotate_reference(n, deg);
                }
                if digitize.is_some() {
                    // Done at the start of the next frame, so it is one undo step.
                    self.pending_digitize = digitize;
                    ui.ctx().request_repaint();
                }
                if let Some(n) = remove {
                    self.project.references.remove(n);
                    self.ref_adjust = None;
                }
            });
    }
}
