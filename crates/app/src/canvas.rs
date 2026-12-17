//! The central canvas: drawing the hoop, grid, shapes and stitches, plus mouse tools.

use crate::app::{App, Drag, Tool, ViewMode};
use crate::edit;
use eframe::egui::{
    self, Align2, Color32, FontId, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    Vec2, pos2, vec2,
};
use stitched_up_core::model::{Geometry, Guide, GuideAxis, StitchSpec};

const OUTSIDE: Color32 = Color32::from_rgb(0xcf, 0xcc, 0xc4);
const FABRIC: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xea);
const ACCENT: Color32 = Color32::from_rgb(0x1e, 0x8c, 0xff);
/// How close (in screen pixels) a click must be to a thin shape to select it.
const PICK_PX: f64 = 6.0;
/// How close (in screen pixels) the pointer must be to grab a selection handle.
const HANDLE_PX: f32 = 8.0;
/// How far above a multi-selection's box the rotate handle sits.
const ROTATE_PX: f32 = 26.0;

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

/// Thickness of the rulers along the top and left edges of the canvas.
const RULER_PX: f32 = 20.0;
/// How close (screen px) the pointer must be to a guide to grab it or snap to it.
const GUIDE_PX: f64 = 5.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RulerHit {
    Top,
    Left,
    Corner,
}

/// Which ruler (if any) screen position `p` is on.
pub fn ruler_hit(rect: Rect, p: Pos2) -> Option<RulerHit> {
    if !rect.contains(p) {
        return None;
    }
    match (p.y < rect.top() + RULER_PX, p.x < rect.left() + RULER_PX) {
        (true, true) => Some(RulerHit::Corner),
        (true, false) => Some(RulerHit::Top),
        (false, true) => Some(RulerHit::Left),
        _ => None,
    }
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
            let rotate_grab = (self.tool == Tool::Select && grabbed.is_none())
                .then(|| self.rotate_handle_screen(rect))
                .flatten()
                .filter(|h| h.distance(origin) <= HANDLE_PX);
            let ruler = self.show_rulers.then(|| ruler_hit(rect, origin)).flatten();
            let guide = (self.tool == Tool::Select && ruler.is_none())
                .then(|| edit::guide_near(&self.project.guides, w, GUIDE_PX / self.view.zoom))
                .flatten();
            let ref_drag = (self.tool == Tool::Select && ruler.is_none() && grabbed.is_none())
                .then(|| self.ref_grab(rect, origin))
                .flatten();
            self.drag = match self.tool {
                _ if ref_drag.is_some() => ref_drag.unwrap(),
                // Dragging out of a ruler makes a guide, whatever the tool.
                _ if ruler.is_some() => self.begin_guide(ruler.unwrap(), w),
                Tool::Select if grabbed.is_none() && guide.is_some() => Drag::Guide {
                    idx: guide.unwrap(),
                },
                Tool::Measure => {
                    let start = self.snapped(w, alt);
                    self.measure = Some((start, start));
                    Drag::Measure { start }
                }
                Tool::Select if rotate_grab.is_some() => {
                    let originals: Vec<_> = self
                        .all_selected()
                        .into_iter()
                        .map(|i| (i, self.project.objects[i].geometry.clone()))
                        .collect();
                    let geoms: Vec<_> = originals.iter().map(|(_, g)| g).collect();
                    match edit::group_box(&geoms) {
                        Some((lo, hi)) => {
                            self.group_rotate = Some(crate::app::GroupRotate {
                                pivot: [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0],
                                grab: w,
                                originals,
                            });
                            self.rotate_deg = 0.0;
                            Drag::Rotate
                        }
                        None => Drag::None,
                    }
                }
                Tool::Select if grabbed.is_some() => {
                    let handle = grabbed.unwrap();
                    if self.extra.is_empty() {
                        let original = self.selected_geometry().cloned();
                        self.handle_drag = original.map(|g| (handle, g));
                    } else {
                        let originals = self
                            .all_selected()
                            .into_iter()
                            .map(|i| (i, self.project.objects[i].geometry.clone()))
                            .collect();
                        self.group_resize = Some((handle, originals));
                    }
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
            let exclude = match self.drag {
                Drag::Move | Drag::Handle => self.all_selected(),
                _ => Vec::new(),
            };
            self.snap_targets = match self.drag {
                Drag::Move | Drag::Handle | Drag::Create { .. } | Drag::Measure { .. } => {
                    edit::snap_targets(&self.project, &exclude)
                }
                _ => Vec::new(),
            };
            self.snap_boxes = match self.drag {
                Drag::Move => edit::snap_boxes(&self.project, &exclude),
                _ => Vec::new(),
            };
            self.snap_hits.clear();
        }

        let alt_now = ui.input(|i| i.modifiers.alt);
        self.alt_held = alt_now;
        let (snap_on, step) = (self.snap && !alt_now, grid_step(self.view.zoom));
        let guides = self.snap_targets.clone();
        let guide_tol = GUIDE_PX / self.view.zoom;
        let snap_to = move |p: [f64; 2]| {
            if snap_on {
                edit::snap_point(p, Some(step), &guides, guide_tol)
            } else {
                p
            }
        };
        if response.dragged_by(PointerButton::Primary) {
            match self.drag {
                Drag::Pan => self.view.pan_px(response.drag_delta()),
                d @ (Drag::RefMove { .. } | Drag::RefScale { .. }) => {
                    if let Some(p) = response.interact_pointer_pos() {
                        self.drag_reference(d, world_at_view(self.view, rect, p));
                    }
                }
                Drag::Guide { idx } => {
                    if let Some(p) = response.interact_pointer_pos() {
                        let w = world_at_view(self.view, rect, p);
                        if let Some(g) = self.project.guides.get_mut(idx) {
                            let v = match g.axis {
                                GuideAxis::Vertical => w[0],
                                GuideAxis::Horizontal => w[1],
                            };
                            g.mm = if snap_on {
                                (v / step).round() * step
                            } else {
                                v
                            };
                        }
                    }
                }
                Drag::Measure { start } => {
                    if let Some(p) = response.interact_pointer_pos() {
                        let end = snap_to(world_at_view(self.view, rect, p));
                        self.measure = Some((start, end));
                    }
                }
                Drag::Rotate => {
                    if let (Some(r), Some(p)) =
                        (self.group_rotate.clone(), response.interact_pointer_pos())
                    {
                        let to = world_at_view(self.view, rect, p);
                        // Shift steps by 15 degrees.
                        let step = ui.input(|i| i.modifiers.shift).then_some(15.0);
                        let deg = edit::rotation_angle(r.pivot, r.grab, to, step);
                        self.rotate_deg = deg;
                        for (i, g) in edit::rotate_group(&r.originals, deg, r.pivot) {
                            self.project.objects[i].geometry = g;
                        }
                    }
                }
                Drag::Handle if self.group_resize.is_some() => {
                    if let (Some((handle, originals)), Some(p)) =
                        (self.group_resize.clone(), response.interact_pointer_pos())
                    {
                        let to = snap_to(world_at_view(self.view, rect, p));
                        for (i, g) in edit::resize_group(&originals, handle, to) {
                            self.project.objects[i].geometry = g;
                        }
                    }
                }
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
                        self.snap_hits.clear();
                        if snap_on {
                            // Other objects' and guides' lines win; otherwise the grid.
                            let (nd, hits) = edit::snap_move(
                                m.top_left,
                                m.bottom_right,
                                d,
                                &self.snap_targets,
                                &self.snap_boxes,
                                Some(step),
                                guide_tol,
                            );
                            d = nd;
                            self.snap_hits = hits;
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
            if let Drag::Guide { idx } = self.drag {
                // Let go over a ruler (or off the canvas) to throw the guide away.
                let off = response.interact_pointer_pos().is_none_or(|p| {
                    !rect.contains(p) || (self.show_rulers && ruler_hit(rect, p).is_some())
                });
                if off && idx < self.project.guides.len() {
                    self.project.guides.remove(idx);
                }
            }
            if let (Drag::Measure { start }, Some((_, end))) = (self.drag, self.measure)
                && start == end
            {
                self.measure = None;
            }
            if let (Drag::Create { start }, Some(end)) =
                (self.drag, self.cursor_or_pointer(response, rect))
            {
                self.finish_drag_shape(start, self.snapped(end, alt_now));
            }
            if let (Drag::Marquee { start, additive }, Some(end)) =
                (self.drag, self.cursor_or_pointer(response, rect))
            {
                self.finish_marquee(start, end, additive, alt_now);
            }
            self.drag = Drag::None;
            self.snap_targets.clear();
            self.snap_boxes.clear();
            self.snap_hits.clear();
            self.handle_drag = None;
            self.group_resize = None;
            self.group_rotate = None;
            self.move_drag = None;
        }

        if response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
            && !(self.show_rulers && ruler_hit(rect, p).is_some())
        {
            let w = world_at(self, p);
            // A click off the reference being adjusted ends adjusting it.
            if self.ref_adjust.is_some() && self.ref_grab(rect, p).is_none() {
                self.ref_adjust = None;
            }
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

    /// Select every object whose bounding box touches the box from `a` to `b` (or, with
    /// `contain`, lies entirely inside it); with `additive`, add them to the current selection
    /// instead of replacing it.
    fn finish_marquee(&mut self, a: [f64; 2], b: [f64; 2], additive: bool, contain: bool) {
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
                    if contain {
                        l[0] >= lo[0] && h[0] <= hi[0] && l[1] >= lo[1] && h[1] <= hi[1]
                    } else {
                        l[0] <= hi[0] && h[0] >= lo[0] && l[1] <= hi[1] && h[1] >= lo[1]
                    }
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
        let bounds: Vec<_> = originals.iter().filter_map(|(_, g)| g.bounds()).collect();
        let top_left = bounds.iter().fold([f64::INFINITY; 2], |a, (lo, _)| {
            [a[0].min(lo[0]), a[1].min(lo[1])]
        });
        let bottom_right = bounds.iter().fold([f64::NEG_INFINITY; 2], |a, (_, hi)| {
            [a[0].max(hi[0]), a[1].max(hi[1])]
        });
        self.move_drag = Some(crate::app::MoveDrag {
            originals,
            origin,
            top_left,
            bottom_right,
        });
    }

    /// `p` rounded to the grid step if snapping is on (and `bypass`, i.e. Alt, isn't held).
    pub fn snapped(&self, p: [f64; 2], bypass: bool) -> [f64; 2] {
        if !self.snap || bypass {
            return p;
        }
        let step = grid_step(self.view.zoom);
        edit::snap_point(
            p,
            Some(step),
            &edit::snap_targets(&self.project, &[]),
            GUIDE_PX / self.view.zoom,
        )
    }

    /// Start a guide at world point `w` from the given ruler: the top ruler makes a horizontal
    /// guide, the left one a vertical guide. It follows the pointer until the drag ends.
    fn begin_guide(&mut self, hit: RulerHit, w: [f64; 2]) -> Drag {
        let guide = match hit {
            RulerHit::Top => Guide {
                axis: GuideAxis::Horizontal,
                mm: w[1],
            },
            RulerHit::Left => Guide {
                axis: GuideAxis::Vertical,
                mm: w[0],
            },
            RulerHit::Corner => return Drag::None,
        };
        self.project.guides.push(guide);
        Drag::Guide {
            idx: self.project.guides.len() - 1,
        }
    }

    /// The bounding box of a multi-selection as a rect geometry (None for one or no object).
    fn group_box_geometry(&self) -> Option<Geometry> {
        if self.extra.is_empty() {
            return None;
        }
        let all = self.all_selected();
        let geoms: Vec<&Geometry> = all
            .iter()
            .map(|&i| &self.project.objects[i].geometry)
            .collect();
        let (lo, hi) = edit::group_box(&geoms)?;
        Some(edit::box_geometry(lo, hi))
    }

    /// Screen position of the rotate handle of a multi-selection (above its box).
    fn rotate_handle_screen(&self, rect: Rect) -> Option<Pos2> {
        let (lo, hi) = self.group_box_geometry()?.bounds()?;
        let top = self.view.to_screen(rect, [(lo[0] + hi[0]) / 2.0, lo[1]]);
        Some(Pos2::new(top.x, top.y - ROTATE_PX))
    }

    fn selected_geometry(&self) -> Option<&Geometry> {
        self.selected
            .and_then(|i| self.project.objects.get(i))
            .map(|o| &o.geometry)
    }

    /// The handle of the selected object under screen position `s`, if any.
    fn handle_at(&self, rect: Rect, s: Pos2) -> Option<edit::Handle> {
        let group_box = self.group_box_geometry();
        let g = match &group_box {
            Some(b) => b,
            None => self.selected_geometry()?,
        };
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

        self.paint_references(painter, rect);
        if self.mode != ViewMode::Stitches {
            self.paint_shapes(painter, rect);
        }
        if self.mode != ViewMode::Design {
            self.paint_stitches(painter, rect);
        }
        self.paint_guides(painter, rect);
        self.paint_selection(painter, rect);
        self.paint_ref_adjust(painter, rect);
        self.paint_creation(painter, rect);
        self.paint_snap_hits(painter, rect);
        self.paint_measure(painter, rect);
        self.paint_rulers(painter, rect);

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
        for (oi, obj) in self.project.objects.iter().enumerate() {
            let color = with_alpha(thread_color(obj.color.resolve().unwrap_or(1)), alpha);
            if let Some(Some(tris)) = self.preview.fills.get(oi) {
                let fill = with_alpha(color, alpha / 2);
                let mut mesh = egui::Mesh::default();
                for t in tris {
                    let base = mesh.vertices.len() as u32;
                    for p in t {
                        mesh.colored_vertex(self.view.to_screen(rect, *p), fill);
                    }
                    mesh.add_triangle(base, base + 1, base + 2);
                }
                painter.add(Shape::mesh(mesh));
            }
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
        if let Some(b) = self.group_box_geometry() {
            if let Some((lo, hi)) = b.bounds() {
                let r = Rect::from_two_pos(
                    self.view.to_screen(rect, lo),
                    self.view.to_screen(rect, hi),
                );
                painter.rect_stroke(
                    r.expand(5.0),
                    2.0,
                    Stroke::new(1.0, ACCENT),
                    StrokeKind::Outside,
                );
            }
            for (_, p) in edit::handles(&b) {
                let r = Rect::from_center_size(self.view.to_screen(rect, p), Vec2::splat(8.0));
                painter.rect_filled(r, 1.0, Color32::WHITE);
                painter.rect_stroke(r, 1.0, Stroke::new(1.5, ACCENT), StrokeKind::Middle);
            }
            if let (Some(h), Some((lo, hi))) = (self.rotate_handle_screen(rect), b.bounds()) {
                let top = self.view.to_screen(rect, [(lo[0] + hi[0]) / 2.0, lo[1]]);
                painter.line_segment(
                    [Pos2::new(top.x, top.y - 5.0), h],
                    Stroke::new(1.0, ACCENT),
                );
                painter.circle_filled(h, 5.0, Color32::WHITE);
                painter.circle_stroke(h, 5.0, Stroke::new(1.5, ACCENT));
                if self.group_rotate.is_some() {
                    painter.text(
                        h + Vec2::new(10.0, -4.0),
                        egui::Align2::LEFT_BOTTOM,
                        format!("{:.0}\u{b0}", self.rotate_deg),
                        egui::FontId::proportional(13.0),
                        ACCENT,
                    );
                }
            }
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

    fn paint_guides(&self, painter: &egui::Painter, rect: Rect) {
        let stroke = Stroke::new(1.0, Color32::from_rgb(0, 190, 200));
        for g in &self.project.guides {
            let seg = match g.axis {
                GuideAxis::Vertical => {
                    let x = self.view.to_screen(rect, [g.mm, 0.0]).x;
                    [pos2(x, rect.top()), pos2(x, rect.bottom())]
                }
                GuideAxis::Horizontal => {
                    let y = self.view.to_screen(rect, [0.0, g.mm]).y;
                    [pos2(rect.left(), y), pos2(rect.right(), y)]
                }
            };
            painter.line_segment(seg, stroke);
        }
    }

    /// The lines a drag is currently snapped to.
    fn paint_snap_hits(&self, painter: &egui::Painter, rect: Rect) {
        let stroke = Stroke::new(1.0, Color32::from_rgb(230, 60, 200));
        for g in &self.snap_hits {
            let seg = match g.axis {
                GuideAxis::Vertical => {
                    let x = self.view.to_screen(rect, [g.mm, 0.0]).x;
                    [pos2(x, rect.top()), pos2(x, rect.bottom())]
                }
                GuideAxis::Horizontal => {
                    let y = self.view.to_screen(rect, [0.0, g.mm]).y;
                    [pos2(rect.left(), y), pos2(rect.right(), y)]
                }
            };
            painter.line_segment(seg, stroke);
        }
    }

    fn paint_measure(&self, painter: &egui::Painter, rect: Rect) {
        let Some((a, b)) = self.measure else { return };
        let (pa, pb) = (self.view.to_screen(rect, a), self.view.to_screen(rect, b));
        let stroke = Stroke::new(1.5, Color32::from_rgb(255, 140, 0));
        painter.line_segment([pa, pb], stroke);
        painter.circle_filled(pa, 3.0, stroke.color);
        painter.circle_filled(pb, 3.0, stroke.color);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let text = format!("{:.2} mm  (dx {:.2}, dy {:.2})", dx.hypot(dy), dx, dy);
        let mid = pos2((pa.x + pb.x) / 2.0, (pa.y + pb.y) / 2.0 - 10.0);
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(12.0), Color32::WHITE);
        let bg = Rect::from_center_size(mid, galley.size() + vec2(8.0, 4.0));
        painter.rect_filled(bg, 3.0, Color32::from_rgba_unmultiplied(20, 20, 20, 220));
        painter.galley(bg.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }

    fn paint_rulers(&self, painter: &egui::Painter, rect: Rect) {
        if !self.show_rulers {
            return;
        }
        let v = self.view;
        let (bg, fg) = (Color32::from_gray(34), Color32::from_gray(185));
        let top = Rect::from_min_size(rect.min, vec2(rect.width(), RULER_PX));
        let left = Rect::from_min_size(rect.min, vec2(RULER_PX, rect.height()));
        painter.rect_filled(top, 0.0, bg);
        painter.rect_filled(left, 0.0, bg);
        let font = egui::FontId::proportional(9.0);
        let tick = Stroke::new(1.0, fg);
        let origin = Stroke::new(1.5, ACCENT);
        let text = |mm: f64| {
            if (mm - mm.round()).abs() < 1e-9 {
                format!("{mm:.0}")
            } else {
                format!("{mm:.2}").trim_end_matches('0').to_string()
            }
        };
        let (lo, hi) = v.visible(rect);
        for t in crate::view::ruler_ticks(lo[0], hi[0], v.zoom) {
            let x = v.to_screen(rect, [t.mm, 0.0]).x;
            if x < rect.left() + RULER_PX || x > rect.right() {
                continue;
            }
            let len = if t.labeled {
                RULER_PX * 0.55
            } else {
                RULER_PX * 0.28
            };
            let stroke = if t.mm.abs() < 1e-9 { origin } else { tick };
            let base = rect.top() + RULER_PX;
            painter.line_segment([pos2(x, base), pos2(x, base - len)], stroke);
            if t.labeled {
                painter.text(
                    pos2(x + 2.0, rect.top() + 1.0),
                    egui::Align2::LEFT_TOP,
                    text(t.mm),
                    font.clone(),
                    fg,
                );
            }
        }
        for t in crate::view::ruler_ticks(lo[1], hi[1], v.zoom) {
            let y = v.to_screen(rect, [0.0, t.mm]).y;
            if y < rect.top() + RULER_PX || y > rect.bottom() {
                continue;
            }
            let len = if t.labeled {
                RULER_PX * 0.55
            } else {
                RULER_PX * 0.28
            };
            let stroke = if t.mm.abs() < 1e-9 { origin } else { tick };
            let base = rect.left() + RULER_PX;
            painter.line_segment([pos2(base, y), pos2(base - len, y)], stroke);
            if t.labeled {
                painter.text(
                    pos2(rect.left() + 1.0, y - 1.0),
                    egui::Align2::LEFT_BOTTOM,
                    text(t.mm),
                    font.clone(),
                    fg,
                );
            }
        }
        // Where the pointer is.
        if let Some(c) = self.cursor {
            let p = v.to_screen(rect, c);
            let mark = Stroke::new(1.0, Color32::from_rgb(255, 90, 60));
            if p.x > rect.left() + RULER_PX {
                painter.line_segment([pos2(p.x, top.top()), pos2(p.x, top.bottom())], mark);
            }
            if p.y > rect.top() + RULER_PX {
                painter.line_segment([pos2(left.left(), p.y), pos2(left.right(), p.y)], mark);
            }
        }
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(RULER_PX, RULER_PX)),
            0.0,
            Color32::from_gray(24),
        );
        let edge = Stroke::new(1.0, Color32::from_gray(80));
        painter.line_segment([top.left_bottom(), top.right_bottom()], edge);
        painter.line_segment([left.right_top(), left.right_bottom()], edge);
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
