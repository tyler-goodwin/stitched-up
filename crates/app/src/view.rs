//! Mapping between world coordinates (mm, +y down) and canvas pixels.

use eframe::egui::{Pos2, Rect, Vec2, pos2};

pub const MIN_ZOOM: f64 = 0.5;
pub const MAX_ZOOM: f64 = 400.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// World point shown at the center of the canvas.
    pub center: [f64; 2],
    /// Pixels per millimetre.
    pub zoom: f64,
}

impl Default for View {
    fn default() -> Self {
        View {
            center: [0.0, 0.0],
            zoom: 4.0,
        }
    }
}

impl View {
    pub fn to_screen(self, rect: Rect, p: [f64; 2]) -> Pos2 {
        let c = rect.center();
        pos2(
            c.x + ((p[0] - self.center[0]) * self.zoom) as f32,
            c.y + ((p[1] - self.center[1]) * self.zoom) as f32,
        )
    }

    pub fn to_world(self, rect: Rect, s: Pos2) -> [f64; 2] {
        let c = rect.center();
        [
            self.center[0] + (s.x - c.x) as f64 / self.zoom,
            self.center[1] + (s.y - c.y) as f64 / self.zoom,
        ]
    }

    /// Drag the world by a screen-space delta.
    pub fn pan_px(&mut self, delta: Vec2) {
        self.center[0] -= delta.x as f64 / self.zoom;
        self.center[1] -= delta.y as f64 / self.zoom;
    }

    /// Zoom by `factor`, keeping the world point under `cursor` fixed on screen.
    pub fn zoom_at(&mut self, rect: Rect, cursor: Pos2, factor: f64) {
        let before = self.to_world(rect, cursor);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let after = self.to_world(rect, cursor);
        self.center[0] += before[0] - after[0];
        self.center[1] += before[1] - after[1];
    }

    /// A view that fits the world box `lo..hi` inside `rect` with `margin` pixels to spare.
    pub fn fit(rect: Rect, lo: [f64; 2], hi: [f64; 2], margin: f32) -> View {
        let w = (hi[0] - lo[0]).max(1e-6);
        let h = (hi[1] - lo[1]).max(1e-6);
        let avail_w = (rect.width() - 2.0 * margin).max(1.0) as f64;
        let avail_h = (rect.height() - 2.0 * margin).max(1.0) as f64;
        View {
            center: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0],
            zoom: (avail_w / w).min(avail_h / h).clamp(MIN_ZOOM, MAX_ZOOM),
        }
    }

    /// World-space box currently visible in `rect`, as `(min, max)`.
    pub fn visible(&self, rect: Rect) -> ([f64; 2], [f64; 2]) {
        (self.to_world(rect, rect.min), self.to_world(rect, rect.max))
    }
}

/// A mark on a ruler: where it is (mm) and whether it carries a number.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tick {
    pub mm: f64,
    pub labeled: bool,
}

/// Ticks for a ruler covering `lo..=hi` mm at `zoom` px/mm. Numbered ticks are spaced at least
/// 60 px apart at a 1/2/5 step, with minor ticks in between.
pub fn ruler_ticks(lo: f64, hi: f64, zoom: f64) -> Vec<Tick> {
    // (label step, minor ticks per label step)
    let mut scale = 0.01;
    let (step, per) = loop {
        let found = [(1.0, 5), (2.0, 4), (5.0, 5)]
            .into_iter()
            .map(|(s, d)| (s * scale, d))
            .find(|(s, _)| s * zoom >= 60.0);
        if let Some(f) = found {
            break f;
        }
        scale *= 10.0;
    };
    let minor = step / per as f64;
    let first = (lo / minor).floor() as i64;
    let last = (hi / minor).ceil() as i64;
    (first..=last)
        .map(|n| Tick {
            mm: n as f64 * minor,
            labeled: n.rem_euclid(per as i64) == 0,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_ticks_are_numbered_at_least_60_px_apart_and_include_zero() {
        for zoom in [0.5, 1.0, 4.0, 12.0, 60.0, 400.0] {
            let ticks = ruler_ticks(-50.0, 50.0, zoom);
            let labeled: Vec<f64> = ticks.iter().filter(|t| t.labeled).map(|t| t.mm).collect();
            assert!(
                labeled.windows(2).all(|w| (w[1] - w[0]) * zoom >= 59.9),
                "zoom {zoom}: {labeled:?}"
            );
            assert!(
                labeled.iter().any(|m| m.abs() < 1e-9),
                "zoom {zoom}: zero is numbered"
            );
            assert!(
                ticks.len() > labeled.len(),
                "zoom {zoom}: there are minor ticks"
            );
            assert!(ticks.windows(2).all(|w| w[1].mm > w[0].mm));
        }
        // At 4 px/mm the numbers are every 20 mm (the first of 1/2/5 steps that is >= 60 px).
        let t: Vec<f64> = ruler_ticks(0.0, 100.0, 4.0)
            .iter()
            .filter(|t| t.labeled)
            .map(|t| t.mm)
            .collect();
        assert_eq!(t, vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
    }

    #[test]
    fn ruler_ticks_cover_the_visible_range() {
        let ticks = ruler_ticks(13.0, 37.0, 10.0);
        assert!(ticks.first().unwrap().mm <= 13.0 && ticks.last().unwrap().mm >= 37.0);
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), Vec2::new(800.0, 600.0))
    }

    #[test]
    fn round_trip() {
        let v = View {
            center: [3.0, -7.0],
            zoom: 6.5,
        };
        let p = [12.25, 4.5];
        let back = v.to_world(rect(), v.to_screen(rect(), p));
        assert!((back[0] - p[0]).abs() < 1e-4 && (back[1] - p[1]).abs() < 1e-4);
        assert_eq!(v.to_screen(rect(), v.center), rect().center());
    }

    #[test]
    fn zoom_keeps_the_cursor_point_fixed() {
        let mut v = View::default();
        let cursor = pos2(250.0, 180.0);
        let world = v.to_world(rect(), cursor);
        v.zoom_at(rect(), cursor, 2.5);
        let now = v.to_world(rect(), cursor);
        assert!((now[0] - world[0]).abs() < 1e-6 && (now[1] - world[1]).abs() < 1e-6);
        assert!((v.zoom - 10.0).abs() < 1e-9);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut v = View::default();
        v.zoom_at(rect(), rect().center(), 1e9);
        assert_eq!(v.zoom, MAX_ZOOM);
        v.zoom_at(rect(), rect().center(), 1e-12);
        assert_eq!(v.zoom, MIN_ZOOM);
    }

    #[test]
    fn pan_moves_the_world_with_the_pointer() {
        let mut v = View::default();
        let p = [5.0, 5.0];
        let before = v.to_screen(rect(), p);
        v.pan_px(Vec2::new(30.0, -12.0));
        let after = v.to_screen(rect(), p);
        assert!((after.x - before.x - 30.0).abs() < 1e-3);
        assert!((after.y - before.y + 12.0).abs() < 1e-3);
    }

    #[test]
    fn fit_contains_the_box() {
        let v = View::fit(rect(), [-55.0, -55.0], [55.0, 55.0], 20.0);
        let a = v.to_screen(rect(), [-55.0, -55.0]);
        let b = v.to_screen(rect(), [55.0, 55.0]);
        assert!(rect().contains(a) && rect().contains(b));
        assert!(
            (a.y - rect().top() - 20.0).abs() < 1.0,
            "height-limited: margin should be 20px"
        );
    }
}
