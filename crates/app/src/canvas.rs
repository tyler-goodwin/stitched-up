//! The central canvas: drawing the hoop, grid, shapes and stitches, plus mouse tools.

use crate::app::{App, Drag, Tool, ViewMode};
use crate::edit;
use eframe::egui::{
    self, Align2, Color32, FontId, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    Vec2, pos2,
};
use stitched_up_core::model::{Geometry, StitchSpec};

const OUTSIDE: Color32 = Color32::from_rgb(0xcf, 0xcc, 0xc4);
const FABRIC: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xea);
const ACCENT: Color32 = Color32::from_rgb(0x1e, 0x8c, 0xff);
/// How close (in screen pixels) a click must be to a thin shape to select it.
const PICK_PX: f64 = 6.0;
/// How close (in screen pixels) the pointer must be to grab a selection handle.
const HANDLE_PX: f32 = 8.0;

pub fn thread_color(index: u8) -> Color32 {
    let rgb = jef::palette::color(index).map_or(0, |c| c.rgb);
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The minor grid spacing in mm at this zoom: the smallest of 1, 5, 10, 50, 100 that is at
/// least 9 px apart. Snapping uses the same step, so it always snaps to visible grid lines.
pub fn grid_step(zoom: f64) -> f64 {
    [1.0, 5.0, 10.0, 50.0, 100.0]
        .into_iter()
        .find(|m| m * zoom >= 9.0)
        .unwrap_or(100.0)
}

fn world_at_view(view: crate::view::View, rect: Rect, p: Pos2) -> [f64; 2] {
    view.to_world(rect, p)
}

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

impl App {
    pub fn hoop_box(&self) -> ([f64; 2], [f64; 2]) {
        let (w, h) = jef::Hoop::from(self.project.hoop).size_mm();
        ([-w / 2.0, -h / 2.0], [w / 2.0, h / 2.0])
    }

    pub fn canvas(&mut self, ui: &mut egui::Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = response.rect;
        self.canvas_rect = rect;
        if self.need_fit {
            let (lo, hi) = self.hoop_box();
            self.view = crate::view::View::fit(rect, lo, hi, 30.0);
            self.need_fit = false;
        }
        self.canvas_input(ui, &response, rect);
        self.paint(&painter, rect);
    }

    fn canvas_input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect) {
        self.cursor = response.hover_pos().map(|p| self.view.to_world(rect, p));

        if response.hovered() {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let factor = (scroll as f64 * 0.002).exp() * pinch as f64;
            if (factor - 1.0).abs() > 1e-9
                && let Some(p) = response.hover_pos()
            {
                self.view.zoom_at(rect, p, factor);
            }
        }
        if response.dragged_by(PointerButton::Middle)
            || response.dragged_by(PointerButton::Secondary)
        {
            self.view.pan_px(response.drag_delta());
        }

        let world_at = |s: &Self, p: Pos2| s.view.to_world(rect, p);
        let tol = PICK_PX / self.view.zoom;

        if response.drag_started_by(PointerButton::Primary) {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .unwrap_or(rect.center());
            let w = world_at(self, origin);
            let shift = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            let alt = ui.input(|i| i.modifiers.alt);
            let space = ui.input(|i| i.key_down(egui::Key::Space));
            let grabbed = (self.tool == Tool::Select)
                .then(|| self.handle_at(rect, origin))
                .flatten();
            self.drag = match self.tool {
                Tool::Select if grabbed.is_some() => {
                    let handle = grabbed.unwrap();
                    let original = self.selected_geometry().cloned();
                    self.handle_drag = original.map(|g| (handle, g));
                    Drag::Handle
                }
                Tool::Select => match edit::hit(&self.project, w, tol) {
                    Some(i) => {
                        // Dragging a member of a group moves the whole group.
                        if !self.is_selected(i) && !shift {
                            self.select_only(Some(i));
                        } else if !self.is_selected(i) {
                            self.toggle_selected(i);
                        }
                        self.begin_move(w);
                        Drag::Move
                    }
                    None if space => Drag::Pan,
                    None => Drag::Marquee {
                        start: w,
                        additive: shift,
                    },
                },
                Tool::Rect | Tool::Ellipse => Drag::Create {
                    start: self.snapped(w, alt),
                },
                Tool::Polyline | Tool::Text => Drag::None,
            };
        }

        let alt_now = ui.input(|i| i.modifiers.alt);
        self.alt_held = alt_now;
        let (snap_on, step) = (self.snap && !alt_now, grid_step(self.view.zoom));
        let snap_to = move |p: [f64; 2]| {
            if snap_on {
                [(p[0] / step).round() * step, (p[1] / step).round() * step]
            } else {
                p
            }
        };
        if response.dragged_by(PointerButton::Primary) {
            match self.drag {
                Drag::Pan => self.view.pan_px(response.drag_delta()),
                Drag::Handle => {
                    if let (Some((handle, original)), Some(p), Some(i)) = (
                        self.handle_drag.clone(),
                        response.interact_pointer_pos(),
                        self.selected,
                    ) && let Some(obj) = self.project.objects.get_mut(i)
                    {
                        let to = world_at_view(self.view, rect, p);
                        obj.geometry = edit::apply_handle(&original, handle, snap_to(to));
                    }
                }
                Drag::Move => {
                    if let (Some(m), Some(p)) =
                        (self.move_drag.clone(), response.interact_pointer_pos())
                    {
                        let raw = world_at_view(self.view, rect, p);
                        let mut d = [raw[0] - m.origin[0], raw[1] - m.origin[1]];
                        if self.snap && !alt_now {
                            // Land the selection's top-left corner on the grid.
                            let target =
                                self.snapped([m.top_left[0] + d[0], m.top_left[1] + d[1]], false);
                            d = [target[0] - m.top_left[0], target[1] - m.top_left[1]];
                        }
                        for (i, g) in &m.originals {
                            let mut g = g.clone();
                            g.translate(d[0], d[1]);
                            self.project.objects[*i].geometry = g;
                        }
                    }
                }
                _ => {}
            }
        }

        if response.drag_stopped() {
            if let (Drag::Create { start }, Some(end)) =
                (self.drag, self.cursor_or_pointer(response, rect))
            {
                self.finish_drag_shape(start, self.snapped(end, alt_now));
            }
            if let (Drag::Marquee { start, additive }, Some(end)) =
                (self.drag, self.cursor_or_pointer(response, rect))
            {
                self.finish_marquee(start, end, additive);
            }
            self.drag = Drag::None;
            self.handle_drag = None;
            self.move_drag = None;
        }

        if response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            let w = world_at(self, p);
            let ctrl = ui.input(|i| i.modifiers.command);
            let removed = self.tool == Tool::Select && ctrl && self.remove_point_at(rect, p);
            if !removed {
                match self.tool {
                    Tool::Select => match (
                        edit::hit(&self.project, w, tol),
                        ui.input(|i| i.modifiers.shift),
                    ) {
                        (Some(i), true) => self.toggle_selected(i),
                        (hit, true) => {
                            let _ = hit;
                        }
                        (hit, false) => self.select_only(hit),
                    },
                    Tool::Polyline => {
                        let p = self.snapped(w, alt_now);
                        self.pending.push(p)
                    }
                    Tool::Text => self.add_text_at(w),
                    _ => {}
                }
            }
        }
        if response.double_clicked_by(PointerButton::Primary) {
            match self.tool {
                Tool::Polyline => self.finish_polyline(),
                Tool::Select => {
                    if let Some(p) = response.interact_pointer_pos() {
                        self.insert_point_at(world_at(self, p), tol);
                    }
                }
                _ => {}
            }
        }
    }

    /// Select every object whose bounding box touches the box from `a` to `b`; with `additive`,
    /// add them to the current selection instead of replacing it.
    fn finish_marquee(&mut self, a: [f64; 2], b: [f64; 2], additive: bool) {
        let (lo, hi) = (
            [a[0].min(b[0]), a[1].min(b[1])],
            [a[0].max(b[0]), a[1].max(b[1])],
        );
        let mut picked: Vec<usize> = self
            .project
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| {
                o.geometry.bounds().is_some_and(|(l, h)| {
                    l[0] <= hi[0] && h[0] >= lo[0] && l[1] <= hi[1] && h[1] >= lo[1]
                })
            })
            .map(|(i, _)| i)
            .collect();
        if additive {
            picked.extend(self.all_selected());
        }
        self.select_set(picked);
    }

    /// Remember the selection as it is now, so a drag can move it without drift.
    fn begin_move(&mut self, origin: [f64; 2]) {
        let originals: Vec<_> = self
            .all_selected()
            .into_iter()
            .map(|i| (i, self.project.objects[i].geometry.clone()))
            .collect();
        let top_left = originals
            .iter()
            .filter_map(|(_, g)| g.bounds())
            .fold([f64::INFINITY; 2], |a, (lo, _)| {
                [a[0].min(lo[0]), a[1].min(lo[1])]
            });
        self.move_drag = Some(crate::app::MoveDrag {
            originals,
            origin,
            top_left,
        });
    }

    /// `p` rounded to the grid step if snapping is on (and `bypass`, i.e. Alt, isn't held).
    pub fn snapped(&self, p: [f64; 2], bypass: bool) -> [f64; 2] {
        if !self.snap || bypass {
            return p;
        }
        let step = grid_step(self.view.zoom);
        [(p[0] / step).round() * step, (p[1] / step).round() * step]
    }

    fn selected_geometry(&self) -> Option<&Geometry> {
        self.selected
            .and_then(|i| self.project.objects.get(i))
            .map(|o| &o.geometry)
    }

    /// The handle of the selected object under screen position `s`, if any.
    fn handle_at(&self, rect: Rect, s: Pos2) -> Option<edit::Handle> {
        if !self.extra.is_empty() {
            return None; // a group has no handles
        }
        let g = self.selected_geometry()?;
        edit::handles(g)
            .into_iter()
            .map(|(h, p)| (h, self.view.to_screen(rect, p).distance(s)))
            .filter(|&(_, d)| d <= HANDLE_PX)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(h, _)| h)
    }

    /// Ctrl-click on a polyline vertex deletes it (a line keeps at least two points).
    fn remove_point_at(&mut self, rect: Rect, s: Pos2) -> bool {
        let Some(edit::Handle::Point(i)) = self.handle_at(rect, s) else {
            return false;
        };
        if let Some(Geometry::Polyline { points, .. }) = self
            .selected
            .and_then(|k| self.project.objects.get_mut(k))
            .map(|o| &mut o.geometry)
            && points.len() > 2
        {
            points.remove(i);
        }
        true
    }

    /// Double-clicking on the selected polyline adds a vertex there.
    fn insert_point_at(&mut self, w: [f64; 2], tol: f64) {
        if let Some(Geometry::Polyline { points, closed }) = self
            .selected
            .and_then(|k| self.project.objects.get_mut(k))
            .map(|o| &mut o.geometry)
            && let Some((at, q, d)) = edit::nearest_segment(points, *closed, w)
            && d <= tol
        {
            points.insert(at, q);
        }
    }

    fn cursor_or_pointer(&self, response: &egui::Response, rect: Rect) -> Option<[f64; 2]> {
        response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .map(|p| self.view.to_world(rect, p))
            .or(self.cursor)
    }

    fn finish_drag_shape(&mut self, a: [f64; 2], b: [f64; 2]) {
        let (x0, x1) = (a[0].min(b[0]), a[0].max(b[0]));
        let (y0, y1) = (a[1].min(b[1]), a[1].max(b[1]));
        let (w, h) = (x1 - x0, y1 - y0);
        if w < 1.0 || h < 1.0 {
            return; // a stray click, not a shape
        }
        match self.tool {
            Tool::Rect => self.add_object(Geometry::Rect {
                x: x0,
                y: y0,
                width: w,
                height: h,
            }),
            Tool::Ellipse => self.add_object(Geometry::Ellipse {
                cx: x0 + w / 2.0,
                cy: y0 + h / 2.0,
                rx: w / 2.0,
                ry: h / 2.0,
            }),
            _ => {}
        }
    }

    // ---- painting --------------------------------------------------------------------

    fn paint(&self, painter: &egui::Painter, rect: Rect) {
        let v = self.view;
        painter.rect_filled(rect, 0.0, OUTSIDE);

        let (lo, hi) = self.hoop_box();
        let hoop = Rect::from_two_pos(v.to_screen(rect, lo), v.to_screen(rect, hi));
        painter.rect_filled(hoop, 4.0, FABRIC);
        if self.show_grid {
            self.paint_grid(painter, rect, hoop);
        }
        painter.rect_stroke(
            hoop,
            4.0,
            Stroke::new(1.5, Color32::from_gray(110)),
            StrokeKind::Middle,
        );
        let o = v.to_screen(rect, [0.0, 0.0]);
        let axis = Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 0, 0, 70));
        painter.line_segment([o - Vec2::new(8.0, 0.0), o + Vec2::new(8.0, 0.0)], axis);
        painter.line_segment([o - Vec2::new(0.0, 8.0), o + Vec2::new(0.0, 8.0)], axis);

        if self.mode != ViewMode::Stitches {
            self.paint_shapes(painter, rect);
        }
        if self.mode != ViewMode::Design {
            self.paint_stitches(painter, rect);
        }
        self.paint_selection(painter, rect);
        self.paint_creation(painter, rect);

        if let Some(msg) = &self.preview.error {
            painter.text(
                rect.left_bottom() + Vec2::new(10.0, -10.0),
                Align2::LEFT_BOTTOM,
                format!("Cannot compile: {msg}"),
                FontId::proportional(13.0),
                Color32::from_rgb(200, 30, 30),
            );
        } else if self.project.objects.is_empty() && self.pending.is_empty() {
            painter.text(
                rect.center() + Vec2::new(0.0, 60.0),
                Align2::CENTER_CENTER,
                "Pick a tool on the left and draw a shape, or open a project (Ctrl+O)",
                FontId::proportional(14.0),
                Color32::from_gray(110),
            );
        }
    }

    fn paint_grid(&self, painter: &egui::Painter, rect: Rect, hoop: Rect) {
        let v = self.view;
        let minor = grid_step(v.zoom);
        let (lo, hi) = v.visible(rect);
        let clip = painter.with_clip_rect(hoop.intersect(rect));
        let line = |major: bool| {
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, if major { 34 } else { 16 }),
            )
        };
        let mut x = (lo[0] / minor).floor() * minor;
        while x <= hi[0] {
            let s = v.to_screen(rect, [x, 0.0]).x;
            clip.line_segment(
                [pos2(s, rect.top()), pos2(s, rect.bottom())],
                line((x / 10.0).fract().abs() < 1e-9),
            );
            x += minor;
        }
        let mut y = (lo[1] / minor).floor() * minor;
        while y <= hi[1] {
            let s = v.to_screen(rect, [0.0, y]).y;
            clip.line_segment(
                [pos2(rect.left(), s), pos2(rect.right(), s)],
                line((y / 10.0).fract().abs() < 1e-9),
            );
            y += minor;
        }
    }

    fn outline_screen(&self, rect: Rect, g: &Geometry) -> (Vec<Pos2>, bool) {
        let (pts, closed) = g.to_points();
        (
            pts.iter().map(|&p| self.view.to_screen(rect, p)).collect(),
            closed,
        )
    }

    fn paint_shapes(&self, painter: &egui::Painter, rect: Rect) {
        let alpha = if self.mode == ViewMode::Both { 90 } else { 255 };
        for obj in &self.project.objects {
            let color = with_alpha(thread_color(obj.color.resolve().unwrap_or(1)), alpha);
            let convex = matches!(
                obj.geometry,
                Geometry::Rect { .. } | Geometry::Ellipse { .. }
            );
            // Text has one ring per glyph contour; everything else has a single ring.
            for (pts, closed) in obj.geometry.rings() {
                let mut pts: Vec<Pos2> =
                    pts.iter().map(|&p| self.view.to_screen(rect, p)).collect();
                if pts.len() < 2 {
                    continue;
                }
                match obj.stitch {
                    StitchSpec::Fill { .. } if convex => {
                        painter.add(Shape::convex_polygon(
                            pts,
                            with_alpha(color, alpha / 2),
                            Stroke::new(1.5, color),
                        ));
                    }
                    StitchSpec::Satin { width_mm, .. } => {
                        if closed {
                            pts.push(pts[0]);
                        }
                        let w = (width_mm * self.view.zoom) as f32;
                        painter.add(Shape::line(pts, Stroke::new(w.max(1.5), color)));
                    }
                    _ => {
                        if closed {
                            pts.push(pts[0]);
                        }
                        painter.add(Shape::line(pts, Stroke::new(1.5, color)));
                    }
                }
            }
        }
    }

    fn paint_stitches(&self, painter: &egui::Painter, rect: Rect) {
        let v = self.view;
        let (lo, hi) = v.visible(rect);
        let width = (0.3 * v.zoom).clamp(0.8, 3.0) as f32;
        for path in &self.preview.paths {
            if path.hi.x < lo[0] as f32
                || path.lo.x > hi[0] as f32
                || path.hi.y < lo[1] as f32
                || path.lo.y > hi[1] as f32
            {
                continue;
            }
            let pts = path
                .pts
                .iter()
                .map(|p| v.to_screen(rect, [p.x as f64, p.y as f64]))
                .collect();
            painter.add(Shape::line(pts, Stroke::new(width, path.color)));
        }
    }

    fn paint_selection(&self, painter: &egui::Painter, rect: Rect) {
        let all = self.all_selected();
        for &i in &all {
            self.paint_selected_object(painter, rect, i, all.len() == 1);
        }
    }

    fn paint_selected_object(&self, painter: &egui::Painter, rect: Rect, i: usize, handles: bool) {
        let Some(obj) = self.project.objects.get(i) else {
            return;
        };
        let (mut pts, closed) = self.outline_screen(rect, &obj.geometry);
        if pts.is_empty() {
            return;
        }
        let bbox = Rect::from_points(&pts).expand(5.0);
        if closed {
            pts.push(pts[0]);
        }
        painter.add(Shape::line(pts, Stroke::new(2.0, with_alpha(ACCENT, 200))));
        painter.rect_stroke(bbox, 2.0, Stroke::new(1.0, ACCENT), StrokeKind::Outside);
        for (_, p) in edit::handles(&obj.geometry).into_iter().filter(|_| handles) {
            let r = Rect::from_center_size(self.view.to_screen(rect, p), Vec2::splat(8.0));
            painter.rect_filled(r, 1.0, Color32::WHITE);
            painter.rect_stroke(r, 1.0, Stroke::new(1.5, ACCENT), StrokeKind::Middle);
        }
    }

    fn paint_creation(&self, painter: &egui::Painter, rect: Rect) {
        let stroke = Stroke::new(1.5, ACCENT);
        match (self.tool, self.drag, self.cursor) {
            (Tool::Select, Drag::Marquee { start, .. }, Some(end)) => {
                let r = Rect::from_two_pos(
                    self.view.to_screen(rect, start),
                    self.view.to_screen(rect, end),
                );
                painter.rect_filled(r, 0.0, with_alpha(ACCENT, 28));
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, ACCENT), StrokeKind::Middle);
            }
            (Tool::Rect | Tool::Ellipse, Drag::Create { start }, Some(end)) => {
                let end = self.snapped(end, self.alt_held);
                let r = Rect::from_two_pos(
                    self.view.to_screen(rect, start),
                    self.view.to_screen(rect, end),
                );
                if self.tool == Tool::Rect {
                    painter.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
                } else {
                    let (rx, ry) = (r.width() / 2.0, r.height() / 2.0);
                    let pts = (0..=64)
                        .map(|k| {
                            let t = std::f32::consts::TAU * k as f32 / 64.0;
                            r.center() + Vec2::new(rx * t.cos(), ry * t.sin())
                        })
                        .collect();
                    painter.add(Shape::line(pts, stroke));
                }
            }
            (Tool::Polyline, _, cursor) if !self.pending.is_empty() => {
                let mut pts: Vec<Pos2> = self
                    .pending
                    .iter()
                    .map(|&p| self.view.to_screen(rect, p))
                    .collect();
                for &p in &pts {
                    painter.circle_filled(p, 3.0, ACCENT);
                }
                if let Some(c) = cursor {
                    pts.push(self.view.to_screen(rect, c));
                }
                painter.add(Shape::line(pts, stroke));
            }
            _ => {}
        }
    }
}
