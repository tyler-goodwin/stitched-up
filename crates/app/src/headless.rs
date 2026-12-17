//! Running and painting the UI without a window or a GPU.
//!
//! [`Runner`] drives real egui frames (so interactions and layout are the genuine article),
//! and [`Runner::paint`] turns a frame into pixels with a small software triangle rasterizer.
//! This is how the UI is checked by tests and by `--render`, without opening a window.
//!
//! The rasterizer follows egui's own conventions: vertex colors and textures are
//! premultiplied sRGB, and blending happens directly in that space (no gamma conversion),
//! so output matches the GL backend closely, apart from anti-aliasing details.

use crate::app::App;
use eframe::egui::{
    self, Color32, Event, FullOutput, Pos2, RawInput, Rect, TextureId, Vec2,
    epaint::{ImageData, Primitive, Vertex},
};
use image::RgbaImage;
use std::collections::HashMap;

struct Texture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

/// A dropped file for tests: only its path matters to the app.
#[derive(Debug)]
struct DroppedPath(std::path::PathBuf);

impl egui::DroppedFile for DroppedPath {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

pub struct Runner {
    pub ctx: egui::Context,
    /// Window size in physical pixels.
    size: [usize; 2],
    ppp: f32,
    time: f64,
    close_next: bool,
    dropped: Vec<std::path::PathBuf>,
    /// Modifier keys held during frames (e.g. Ctrl for ctrl-click).
    pub modifiers: egui::Modifiers,
    textures: HashMap<TextureId, Texture>,
}

impl Runner {
    pub fn new(width: usize, height: usize, pixels_per_point: f32) -> Runner {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(pixels_per_point);
        Runner {
            ctx,
            size: [width, height],
            ppp: pixels_per_point,
            time: 0.0,
            close_next: false,
            dropped: Vec::new(),
            modifiers: egui::Modifiers::NONE,
            textures: HashMap::new(),
        }
    }

    /// Make the next frame report these files as dropped on the window.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn drop_files(&mut self, paths: Vec<std::path::PathBuf>) {
        self.dropped = paths;
    }

    /// Make the next frame report that the user asked to close the window.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn request_close(&mut self) {
        self.close_next = true;
    }

    /// Run one UI frame with the given input events.
    pub fn frame(&mut self, app: &mut App, events: Vec<Event>) -> FullOutput {
        self.time += 0.05;
        let points = Vec2::new(self.size[0] as f32, self.size[1] as f32) / self.ppp;
        let mut events = events;
        events.insert(0, Event::ModifiersChanged(self.modifiers));
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, points)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        for path in std::mem::take(&mut self.dropped) {
            raw.dropped_files.push(std::sync::Arc::new(DroppedPath(path)));
        }
        if std::mem::take(&mut self.close_next) {
            raw.viewports.insert(
                egui::ViewportId::ROOT,
                egui::ViewportInfo {
                    events: vec![egui::ViewportEvent::Close],
                    ..Default::default()
                },
            );
        }
        let mut out = self.ctx.run_ui(raw, |ui| app.frame_ui(ui));
        self.apply_textures(&mut out);
        out
    }

    fn apply_textures(&mut self, out: &mut FullOutput) {
        for (id, deltas) in out.textures_delta.set.drain() {
            for delta in deltas {
                let ImageData::Color(image) = &delta.image;
                let [w, h] = image.resolution();
                match delta.pos {
                    None => {
                        self.textures.insert(
                            id,
                            Texture {
                                size: [w, h],
                                pixels: image.pixels().to_vec(),
                            },
                        );
                    }
                    Some([x0, y0]) => {
                        if let Some(tex) = self.textures.get_mut(&id) {
                            for row in 0..h {
                                let dst = (y0 + row) * tex.size[0] + x0;
                                tex.pixels[dst..dst + w]
                                    .copy_from_slice(&image.pixels()[row * w..(row + 1) * w]);
                            }
                        }
                    }
                }
            }
        }
        // Freed textures are simply left in the map; this runner is short-lived.
        out.textures_delta.clear();
    }

    /// Rasterize a frame to an RGBA image of the window size.
    pub fn paint(&self, out: FullOutput) -> RgbaImage {
        let [w, h] = self.size;
        // Premultiplied RGBA, 0..1, starting from egui's dark panel color.
        let mut fb = vec![[27.0 / 255.0, 27.0 / 255.0, 27.0 / 255.0, 1.0f32]; w * h];
        let primitives = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        for prim in &primitives {
            let clip =
                Rect::from_min_max(prim.clip_rect.min * self.ppp, prim.clip_rect.max * self.ppp);
            match &prim.primitive {
                Primitive::Mesh(mesh) => {
                    let Some(tex) = self.textures.get(&mesh.texture_id) else {
                        continue;
                    };
                    for tri in mesh.indices.as_chunks::<3>().0 {
                        let v = [
                            &mesh.vertices[tri[0] as usize],
                            &mesh.vertices[tri[1] as usize],
                            &mesh.vertices[tri[2] as usize],
                        ];
                        self.triangle(&mut fb, [w, h], clip, tex, v);
                    }
                }
                Primitive::Clear(_) => {}
                Primitive::Callback(_) => {} // custom GPU painting; this app has none
            }
        }
        let mut img = RgbaImage::new(w as u32, h as u32);
        for (px, c) in img.pixels_mut().zip(&fb) {
            // Opaque background, so premultiplied equals straight alpha here.
            *px = image::Rgba(
                [c[0], c[1], c[2], 1.0].map(|v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8),
            );
        }
        img
    }

    fn triangle(
        &self,
        fb: &mut [[f32; 4]],
        size: [usize; 2],
        clip: Rect,
        tex: &Texture,
        v: [&Vertex; 3],
    ) {
        let p = v.map(|v| (v.pos.x * self.ppp, v.pos.y * self.ppp));
        let edge = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
            (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
        };
        let area = edge(p[0], p[1], p[2]);
        if area.abs() < 1e-9 {
            return;
        }
        let min_x = p
            .iter()
            .map(|q| q.0)
            .fold(f32::INFINITY, f32::min)
            .max(clip.min.x)
            .max(0.0);
        let max_x = p
            .iter()
            .map(|q| q.0)
            .fold(f32::NEG_INFINITY, f32::max)
            .min(clip.max.x)
            .min(size[0] as f32);
        let min_y = p
            .iter()
            .map(|q| q.1)
            .fold(f32::INFINITY, f32::min)
            .max(clip.min.y)
            .max(0.0);
        let max_y = p
            .iter()
            .map(|q| q.1)
            .fold(f32::NEG_INFINITY, f32::max)
            .min(clip.max.y)
            .min(size[1] as f32);
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let col = v.map(|v| v.color.to_array().map(|c| c as f32 / 255.0));
        for y in min_y.floor() as usize..max_y.ceil() as usize {
            for x in min_x.floor() as usize..max_x.ceil() as usize {
                let pt = (x as f32 + 0.5, y as f32 + 0.5);
                // Only pixels whose centre is inside the clip rect.
                if pt.0 < clip.min.x
                    || pt.0 >= clip.max.x
                    || pt.1 < clip.min.y
                    || pt.1 >= clip.max.y
                {
                    continue;
                }
                let w0 = edge(p[1], p[2], pt) / area;
                let w1 = edge(p[2], p[0], pt) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                let t = sample(tex, u, vv);
                let mut src = [0.0f32; 4];
                for k in 0..4 {
                    src[k] = t[k] * (w0 * col[0][k] + w1 * col[1][k] + w2 * col[2][k]);
                }
                let dst = &mut fb[y * size[0] + x];
                for k in 0..4 {
                    dst[k] = src[k] + dst[k] * (1.0 - src[3]);
                }
            }
        }
    }
}

/// Bilinear texture lookup, clamped at the edges. Returns premultiplied RGBA in 0..1.
fn sample(tex: &Texture, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (tex.size[0], tex.size[1]);
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |x: usize, y: usize| tex.pixels[y * w + x].to_array().map(|c| c as f32 / 255.0);
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let mut out = [0.0; 4];
    for k in 0..4 {
        let top = a[k] * (1.0 - tx) + b[k] * tx;
        let bottom = c[k] * (1.0 - tx) + d[k] * tx;
        out[k] = top * (1.0 - ty) + bottom * ty;
    }
    out
}

/// Render the app's current state to a PNG without opening a window.
pub fn render_to_png(
    app: &mut App,
    width: usize,
    height: usize,
    path: &std::path::Path,
) -> Result<(), String> {
    let mut runner = Runner::new(width, height, 1.0);
    // A few frames let layout settle (the canvas fits the hoop, panels size themselves, and
    // glyphs are added to the font atlas as they are first used).
    let mut out = runner.frame(app, vec![]);
    for _ in 0..4 {
        out = runner.frame(app, vec![]);
    }
    runner.paint(out).save(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Args;

    fn app_with_example() -> App {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/hello.json");
        App::from_args(Args {
            file: Some(path),
            ..Default::default()
        })
    }

    fn count(img: &RgbaImage, f: impl Fn([u8; 3]) -> bool) -> usize {
        img.pixels().filter(|p| f([p[0], p[1], p[2]])).count()
    }

    fn render(app: &mut App, w: usize, h: usize) -> RgbaImage {
        let mut r = Runner::new(w, h, 1.0);
        let mut out = r.frame(app, vec![]);
        for _ in 0..4 {
            out = r.frame(app, vec![]);
        }
        r.paint(out)
    }

    #[test]
    fn renders_the_example_design() {
        let mut app = app_with_example();
        app.thread_look = false; // exact thread colors
        let img = render(&mut app, 1360, 860);
        assert_eq!(img.dimensions(), (1360, 860));
        // Fabric inside the hoop, and the thread colors of the design on top of it.
        assert!(
            count(&img, |c| c == [0xf4, 0xf1, 0xea]) > 50_000,
            "hoop fabric"
        );
        assert!(
            count(&img, |c| c[0] > 240 && c[1] < 20 && c[2] < 20) > 1_000,
            "red satin"
        );
        assert!(
            count(&img, |c| c[0] > 240 && c[1] > 240 && c[2] < 80) > 500,
            "yellow star"
        );
        assert!(count(&img, |c| c[2] > 150 && c[0] < 80) > 500, "blue fill");
    }

    #[test]
    fn renders_text_objects_as_stitches() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/text.json");
        let mut app = App::from_args(Args {
            file: Some(path),
            ..Default::default()
        });
        let img = render(&mut app, 1360, 860);
        assert!(
            count(&img, |c| c[2] > 100 && c[0] < 40 && c[1] < 70) > 1_500,
            "blue filled letters"
        );
        assert!(
            count(&img, |c| c[0] > 230 && c[1] < 40 && c[2] < 40) > 150,
            "red letters"
        );
        assert!(app.preview.error.is_none(), "{:?}", app.preview.error);
    }

    #[test]
    fn panels_contain_text() {
        let mut app = app_with_example();
        let img = render(&mut app, 1360, 860);
        // The left panel (object list, tools) is the first 250px or so; text there is
        // light-on-dark, so there must be bright pixels on the dark panel background.
        let bright = (0..860u32)
            .flat_map(|y| (8..240u32).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get_pixel(x, y)[0] > 180)
            .count();
        assert!(
            bright > 300,
            "text should be drawn in the left panel, found {bright} bright pixels"
        );
    }

    #[test]
    fn the_confirm_dialog_renders_over_the_ui() {
        let mut app = app_with_example();
        app.modified = true;
        app.request(crate::app::Pending::New);
        let with = render(&mut app, 1360, 860);
        app.confirm_cancel();
        let without = render(&mut app, 1360, 860);
        let diff = with
            .pixels()
            .zip(without.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff > 20_000,
            "the modal dims the canvas and draws a dialog, changed {diff} pixels"
        );
    }

    #[test]
    fn the_recovery_prompt_renders_over_the_ui() {
        let mut app = app_with_example();
        let project = app.project.clone();
        app.recover = Some((
            stitched_up_core::store::Container {
                project,
                assets: Default::default(),
            },
            None,
        ));
        let with = render(&mut app, 1360, 860);
        app.recover_accept();
        let without = render(&mut app, 1360, 860);
        let diff = with
            .pixels()
            .zip(without.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            diff > 20_000,
            "the prompt dims the canvas and draws a dialog, changed {diff} pixels"
        );
    }
}
