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

#[cfg(test)]
mod tests {
    use super::*;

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
