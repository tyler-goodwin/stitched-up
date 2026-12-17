//! Reference layers: a JEF file or a picture shown behind the design, locked (they can't be
//! picked or moved on the canvas; the panel edits them). Files come from the File menu or by
//! dropping them on the window, and are stored in the project's container.

use crate::app::{App, DrawPath};
use crate::canvas::thread_color;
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
        .map(|p| {
            let pts: Vec<Pos2> = p.points.iter().map(|q| pos2(q[0] as f32, q[1] as f32)).collect();
            let (mut lo, mut hi) = (pts[0], pts[0]);
            for q in &pts {
                lo = lo.min(*q);
                hi = hi.max(*q);
            }
            let index = jef.design.threads.get(p.thread).copied().unwrap_or(1);
            DrawPath {
                color: thread_color(index),
                pts,
                lo,
                hi,
            }
        })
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

/// How close (in screen pixels) to a corner a press must be to scale a reference.
pub const REF_HANDLE_PX: f32 = 9.0;

impl App {
    /// A reference layer's bounds before scaling, relative to its position (`x_mm`, `y_mm`):
    /// pixels around the center for a picture, the file's mm for a JEF. `None` until decoded.
    fn local_box(&self, r: &Reference) -> Option<([f64; 2], [f64; 2])> {
        match r.kind {
            ReferenceKind::Image => {
                let img = self.ref_cache.images.get(&r.asset)?;
                let (w, h) = (img.size[0] as f64 / 2.0, img.size[1] as f64 / 2.0);
                Some(([-w, -h], [w, h]))
            }
            ReferenceKind::Jef => {
                let jef = self.ref_cache.jefs.get(&r.asset)?.as_ref()?;
                Some((jef.lo, jef.hi))
            }
        }
    }

    /// Where reference layer `i` sits on the hoop, in mm.
    pub fn ref_box(&self, i: usize) -> Option<([f64; 2], [f64; 2])> {
        let r = self.project.references.get(i)?;
        let (lo, hi) = self.local_box(r)?;
        let at = |p: [f64; 2]| [r.x_mm + p[0] * r.scale, r.y_mm + p[1] * r.scale];
        Some((at(lo), at(hi)))
    }

    /// Set reference `i`'s scale, keeping the middle of its box where it is.
    pub fn scale_reference(&mut self, i: usize, scale: f64) {
        let Some((lo, hi)) = self.ref_box(i) else {
            return;
        };
        let local = self.local_box(&self.project.references[i]);
        let (Some((llo, lhi)), Some(r)) = (local, self.project.references.get_mut(i)) else {
            return;
        };
        let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let lc = [(llo[0] + lhi[0]) / 2.0, (llo[1] + lhi[1]) / 2.0];
        r.scale = scale;
        r.x_mm = center[0] - lc[0] * scale;
        r.y_mm = center[1] - lc[1] * scale;
    }

    /// What a press at screen point `s` does to the reference being adjusted: grab a corner to
    /// scale it or its inside to move it. `None` if the press misses it.
    pub fn ref_grab(&self, rect: Rect, s: Pos2) -> Option<crate::app::Drag> {
        use crate::app::Drag;
        let idx = self.ref_adjust?;
        let (lo, hi) = self.ref_box(idx)?;
        let r = &self.project.references[idx];
        let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        for corner in [[lo[0], lo[1]], [hi[0], lo[1]], [hi[0], hi[1]], [lo[0], hi[1]]] {
            if self.view.to_screen(rect, corner).distance(s) <= REF_HANDLE_PX {
                return Some(Drag::RefScale {
                    idx,
                    center,
                    grab_dist: ((corner[0] - center[0]).powi(2) + (corner[1] - center[1]).powi(2))
                        .sqrt()
                        .max(1e-6),
                    start_scale: r.scale,
                });
            }
        }
        let w = self.view.to_world(rect, s);
        (w[0] >= lo[0] && w[0] <= hi[0] && w[1] >= lo[1] && w[1] <= hi[1]).then_some(
            Drag::RefMove {
                idx,
                grab: w,
                start: [r.x_mm, r.y_mm],
            },
        )
    }

    /// Follow the pointer (world mm) during a reference move or scale.
    pub fn drag_reference(&mut self, drag: crate::app::Drag, to: [f64; 2]) {
        use crate::app::Drag;
        match drag {
            Drag::RefMove { idx, grab, start } => {
                if let Some(r) = self.project.references.get_mut(idx) {
                    r.x_mm = start[0] + to[0] - grab[0];
                    r.y_mm = start[1] + to[1] - grab[1];
                }
            }
            Drag::RefScale {
                idx,
                center,
                grab_dist,
                start_scale,
            } => {
                let d = ((to[0] - center[0]).powi(2) + (to[1] - center[1]).powi(2)).sqrt();
                let scale = (start_scale * d / grab_dist).max(start_scale * 0.01);
                self.scale_reference(idx, scale);
            }
            _ => {}
        }
    }

    /// The box and corner handles of the reference being adjusted.
    pub fn paint_ref_adjust(&self, painter: &egui::Painter, rect: Rect) {
        let Some((lo, hi)) = self.ref_adjust.and_then(|i| self.ref_box(i)) else {
            return;
        };
        let v = self.view;
        let b = Rect::from_two_pos(v.to_screen(rect, lo), v.to_screen(rect, hi));
        let accent = Color32::from_rgb(230, 120, 30);
        painter.rect_stroke(b, 0.0, Stroke::new(1.5, accent), egui::StrokeKind::Middle);
        for c in [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom()] {
            painter.rect_filled(Rect::from_center_size(c, egui::vec2(9.0, 9.0)), 1.0, accent);
        }
    }

    /// Add a JEF or picture file as a reference layer (placed at the hoop center; a picture is
    /// scaled to fill most of the hoop).
    pub fn add_reference_file(&mut self, path: &Path) {
        let kind = match file_kind(path) {
            FileKind::Jef => ReferenceKind::Jef,
            FileKind::Image => ReferenceKind::Image,
            _ => {
                self.say(format!("{} can't be used as a reference", path.display()), true);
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
                    self.say(format!("{} is not a readable JEF file", path.display()), true);
                    return;
                }
                1.0
            }
            ReferenceKind::Image => {
                let Some((_, size)) = decode_image(&bytes) else {
                    self.say(format!("{} is not a readable picture", path.display()), true);
                    return;
                };
                let (hw, hh) = jef::Hoop::from(self.project.hoop).size_mm();
                (0.8 * hw / size[0] as f64).min(0.8 * hh / size[1] as f64)
            }
        };
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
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
        for r in self.project.references.iter().filter(|r| r.visible) {
            let alpha = (r.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            match r.kind {
                ReferenceKind::Image => {
                    let Some(img) = self.ref_cache.images.get(&r.asset) else {
                        continue;
                    };
                    let (w, h) = (
                        img.size[0] as f64 * r.scale,
                        img.size[1] as f64 * r.scale,
                    );
                    let screen = Rect::from_two_pos(
                        v.to_screen(rect, [r.x_mm - w / 2.0, r.y_mm - h / 2.0]),
                        v.to_screen(rect, [r.x_mm + w / 2.0, r.y_mm + h / 2.0]),
                    );
                    painter.image(
                        img.texture.id(),
                        screen,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::from_white_alpha(alpha),
                    );
                }
                ReferenceKind::Jef => {
                    let Some(Some(jef)) = self.ref_cache.jefs.get(&r.asset) else {
                        continue;
                    };
                    let place = |p: Pos2| {
                        [
                            r.x_mm + f64::from(p.x) * r.scale,
                            r.y_mm + f64::from(p.y) * r.scale,
                        ]
                    };
                    for path in &jef.paths {
                        let (lo, hi) = (place(path.lo), place(path.hi));
                        if hi[0] < vlo[0] || lo[0] > vhi[0] || hi[1] < vlo[1] || lo[1] > vhi[1] {
                            continue;
                        }
                        let pts: Vec<Pos2> =
                            path.pts.iter().map(|&p| v.to_screen(rect, place(p))).collect();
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
        let objects = stitched_up_core::digitize::digitize(
            &stitched_up_core::digitize::Picture {
                rgba: pixels.as_raw(),
                width: pixels.width() as usize,
                height: pixels.height() as usize,
            },
            r.scale,
            [r.x_mm, r.y_mm],
            &self.digitize,
        );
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
                                    "Drag it on the canvas to move it, or a corner to size it (Esc ends)",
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
