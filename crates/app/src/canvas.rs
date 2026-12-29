//! The central canvas: drawing the hoop, grid, shapes and stitches, plus mouse tools.

use crate::app::{App, Drag, Tool, ViewMode};
use crate::edit;
use eframe::egui::{
    self, Align2, Color32, FontId, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    Vec2, pos2, vec2,
};
use stitched_up_core::model::{Geometry, Guide, GuideAxis, HoopSpec, StitchSpec};

const OUTSIDE: Color32 = Color32::from_rgb(0xcf, 0xcc, 0xc4);
const FABRIC: Color32 = Color32::from_rgb(0xf4, 0xf1, 0xea);
/// The center mark: a color few threads have, so it stands out on most designs.
const CENTER: Color32 = Color32::from_rgb(0xd0, 0x10, 0x90);
const ACCENT: Color32 = Color32::from_rgb(0x1e, 0x8c, 0xff);
/// Threads thinner than this on screen are drawn without shading across them.
const THIN_PX: f32 = 2.5;
/// How close (in screen pixels) a click must be to a thin shape to select it.
const PICK_PX: f64 = 6.0;
/// How close (in screen pixels) the pointer must be to grab a selection handle.
const HANDLE_PX: f32 = 8.0;
/// How far above the selection's box the rotate handle sits.
const ROTATE_PX: f32 = 32.0;
/// How far outside a polyline or curve its corner handles sit, each way.
const SCALE_PX: f32 = 11.0;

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

/// What a cached stitch drawing was made for.
#[derive(Clone, Copy, PartialEq)]
struct StitchKey {
    generation: u64,
    zoom: f64,
    origin: Pos2,
    rect: Rect,
    upto: Option<usize>,
    shaded: bool,
}

/// The stitch layer as drawn last, reused while nothing about it changes.
#[derive(Default)]
pub struct StitchCache {
    key: Option<StitchKey>,
    mesh: std::sync::Arc<egui::Mesh>,
}

/// `c` mixed toward black (`t` < 0) or white (`t` > 0).
fn shade(c: Color32, t: f32) -> Color32 {
    let to = if t < 0.0 { 0.0 } else { 255.0 };
    let mix = |v: u8| (v as f32 + (to - v as f32) * t.abs()) as u8;
    Color32::from_rgb(mix(c.r()), mix(c.g()), mix(c.b()))
}

/// One stitch as a strip from `a` to `b`: flat, or lit across its width like a round thread,
/// brighter or darker by the direction it runs (which is what gives fills their sheen).
/// `depth` (0 to 1) is how strong the shading is.
fn push_stitch(
    mesh: &mut egui::Mesh,
    a: Pos2,
    b: Pos2,
    half: f32,
    color: Color32,
    shaded: bool,
    depth: f32,
) {
    let d = b - a;
    let len = d.length();
    if len < 1e-3 {
        return;
    }
    let dir = d / len;
    let n = vec2(-dir.y, dir.x);
    // A little longer than the stitch, so corners don't show gaps.
    let (a, b) = (a - dir * half * 0.6, b + dir * half * 0.6);
    let mut strip = |u0: f32, c0: Color32, u1: f32, c1: Color32| {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(a + n * u0 * half, c0);
        mesh.colored_vertex(b + n * u0 * half, c0);
        mesh.colored_vertex(b + n * u1 * half, c1);
        mesh.colored_vertex(a + n * u1 * half, c1);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    };
    if !shaded {
        strip(-1.0, color, 1.0, color);
        return;
    }
    // Too thin to see light and shadow across it: one strip in the average of the two.
    if half < THIN_PX / 2.0 {
        let sheen = 0.16 * (dir.x * 0.8 - dir.y * 0.6).abs();
        let c = shade(color, (sheen - 0.32) / 2.0 * depth);
        strip(-1.0, c, 1.0, c);
        return;
    }
    // Light from the top left, whichever way the stitch was sewn.
    let toward = (n.x * -0.6 + n.y * -0.8).signum();
    let sheen = 0.16 * (dir.x * 0.8 - dir.y * 0.6).abs();
    let mid = 0.35 * toward;
    let (top, edge) = (
        shade(color, (0.10 + sheen) * depth),
        shade(color, -0.42 * depth),
    );
    strip(-1.0, edge, mid, top);
    strip(mid, top, 1.0, edge);
}

/// `pts` without those less than about a pixel from the one before, which can't be seen but cost
/// as much to draw as any other.
fn thin_out(pts: impl ExactSizeIterator<Item = Pos2>) -> Vec<Pos2> {
    let last = pts.len().saturating_sub(1);
    let mut out: Vec<Pos2> = Vec::new();
    for (k, p) in pts.enumerate() {
        if k == last || out.last().is_none_or(|q| q.distance_sq(p) >= 0.8) {
            out.push(p);
        }
    }
    out
}

fn world_at_view(view: crate::view::View, rect: Rect, p: Pos2) -> [f64; 2] {
    view.to_world(rect, p)
}

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

impl App {
    pub fn hoop_box(&self) -> ([f64; 2], [f64; 2]) {
        let (w, h) = self.project.hoop_size();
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
            // Polylines and curves are stretched by corners drawn a little outside them.
            let scale_grab = grabbed
                .is_none()
                .then(|| {
                    self.scale_handles(rect)
                        .into_iter()
                        .find(|(_, at, _)| at.distance(origin) <= HANDLE_PX)
                })
                .flatten();
            let grabbed = grabbed.or(scale_grab.map(|s| s.0));
            self.grab_offset = scale_grab.map_or([0.0; 2], |(_, _, corner)| {
                [corner[0] - w[0], corner[1] - w[1]]
            });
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
                    if let edit::Handle::Point(n) | edit::Handle::In(n) | edit::Handle::Out(n) =
                        handle
                        && matches!(self.selected_geometry(), Some(Geometry::Curve { .. }))
                    {
                        self.node = Some(n);
                    }
                    if self.extra.is_empty() && scale_grab.is_none() {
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
                Tool::Rect | Tool::Ellipse | Tool::Shape(_) => Drag::Create {
                    start: self.snapped(w, alt),
                },
                Tool::Polyline | Tool::Curve | Tool::Text => Drag::None,
            };
            let exclude = match self.drag {
                Drag::Move | Drag::Handle => self.all_selected(),
                _ => Vec::new(),
            };
            self.snap_targets = match self.drag {
                Drag::Move
                | Drag::Handle
                | Drag::Create { .. }
                | Drag::RefMove { .. }
                | Drag::Measure { .. } => edit::snap_targets(&self.project, &exclude),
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
                d @ (Drag::RefMove { .. }
                | Drag::RefScale { .. }
                | Drag::RefRotate { .. }
                | Drag::RefCrop { .. }) => {
                    if let Some(p) = response.interact_pointer_pos() {
                        let step = ui.input(|i| i.modifiers.shift).then_some(15.0);
                        let to = world_at_view(self.view, rect, p);
                        // Like any other drag, a moved reference snaps its middle.
                        self.drag_reference(d, to, step, &snap_to);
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
                        let w = world_at_view(self.view, rect, p);
                        let off = self.grab_offset;
                        let to = snap_to([w[0] + off[0], w[1] + off[1]]);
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
                        self.readout = obj.geometry.bounds().map(|(lo, hi)| {
                            (format!("{:.1} x {:.1} mm", hi[0] - lo[0], hi[1] - lo[1]), p)
                        });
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
                        let dist = d[0].hypot(d[1]);
                        self.readout = Some((
                            format!("moved {dist:.1} mm  (x {:+.1}, y {:+.1})", d[0], d[1]),
                            p,
                        ));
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
            self.readout = None;
        }

        if response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
            && !(self.show_rulers && ruler_hit(rect, p).is_some())
        {
            let w = world_at(self, p);
            if self.picking_color {
                self.pick_color_at(w);
                return;
            }
            // A click off the reference being adjusted ends adjusting it.
            if self.ref_adjust.is_some() && self.ref_grab(rect, p).is_none() {
                self.ref_adjust = None;
            }
            let ctrl = ui.input(|i| i.modifiers.command);
            // A click on a node of the selected curve picks that node.
            let mut picked = false;
            if self.tool == Tool::Select
                && !ctrl
                && matches!(self.selected_geometry(), Some(Geometry::Curve { .. }))
                && let Some(edit::Handle::Point(n) | edit::Handle::In(n) | edit::Handle::Out(n)) =
                    self.handle_at(rect, p)
            {
                self.node = Some(n);
                picked = true;
            }
            let removed =
                picked || self.tool == Tool::Select && ctrl && self.remove_point_at(rect, p);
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
                        (hit, false) => {
                            // A click outside the group being worked in leaves it.
                            if let Some(g) = self.entered_group
                                && !hit.is_some_and(|i| {
                                    edit::group_chain(&self.project, i).contains(&g)
                                })
                            {
                                self.entered_group = None;
                            }
                            self.select_only(hit)
                        }
                    },
                    Tool::Polyline | Tool::Curve => {
                        // Clicking the first point again closes the line.
                        let first = self.pending.first().map(|&f| self.view.to_screen(rect, f));
                        if self.pending.len() >= 3
                            && first.is_some_and(|f| f.distance(p) <= HANDLE_PX)
                        {
                            self.finish_line(true);
                        } else {
                            let p = self.snapped(w, alt_now);
                            self.pending.push(p)
                        }
                    }
                    Tool::Text => self.add_text_at(w),
                    _ => {}
                }
            }
        }
        if response.double_clicked_by(PointerButton::Primary) {
            match self.tool {
                Tool::Polyline | Tool::Curve => self.finish_polyline(),
                Tool::Select => {
                    if let Some(p) = response.interact_pointer_pos() {
                        let w = world_at(self, p);
                        let entered =
                            edit::hit(&self.project, w, tol).is_some_and(|i| self.enter_group(i));
                        if !entered {
                            self.insert_point_at(w, tol);
                        }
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
                !o.hidden
                    && o.geometry.bounds().is_some_and(|(l, h)| {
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

    /// Bounding box of everything selected.
    fn selection_bounds(&self) -> Option<edit::Bounds> {
        let all = self.all_selected();
        let geoms: Vec<&Geometry> = all
            .iter()
            .map(|&i| &self.project.objects[i].geometry)
            .collect();
        edit::group_box(&geoms)
    }

    /// Screen position of the selection's rotate handle (above its box).
    pub fn rotate_handle_screen(&self, rect: Rect) -> Option<Pos2> {
        if self.tool != Tool::Select {
            return None;
        }
        let (lo, hi) = self.selection_bounds()?;
        let top = self.view.to_screen(rect, [(lo[0] + hi[0]) / 2.0, lo[1]]);
        Some(Pos2::new(top.x, top.y - ROTATE_PX))
    }

    /// Corner handles that stretch a selected polyline or curve, whose own handles only move
    /// points: each with its screen position (outside the box, clear of the points) and the
    /// corner it stands for.
    pub fn scale_handles(&self, rect: Rect) -> Vec<(edit::Handle, Pos2, [f64; 2])> {
        if self.tool != Tool::Select
            || !self.extra.is_empty()
            || !matches!(
                self.selected_geometry(),
                Some(Geometry::Polyline { .. } | Geometry::Curve { .. })
            )
        {
            return Vec::new();
        }
        let Some((lo, hi)) = self.selection_bounds() else {
            return Vec::new();
        };
        [(-1i8, -1i8), (1, -1), (1, 1), (-1, 1)]
            .into_iter()
            .map(|(sx, sy)| {
                let corner = [
                    if sx < 0 { lo[0] } else { hi[0] },
                    if sy < 0 { lo[1] } else { hi[1] },
                ];
                let out = vec2(f32::from(sx), f32::from(sy)) * SCALE_PX;
                let at = self.view.to_screen(rect, corner) + out;
                (edit::Handle::Edge { sx, sy }, at, corner)
            })
            .collect()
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
        let handle = self.handle_at(rect, s);
        if let Some(Geometry::Curve { paths }) = self
            .selected
            .and_then(|k| self.project.objects.get_mut(k))
            .map(|o| &mut o.geometry)
        {
            match handle {
                Some(edit::Handle::Point(i)) => edit::remove_node(paths, i),
                // Ctrl-click on a handle takes it away, making that side straight.
                Some(edit::Handle::In(i)) => {
                    if let Some(n) = paths.iter_mut().flat_map(|p| &mut p.nodes).nth(i) {
                        n.handle_in = None;
                    }
                }
                Some(edit::Handle::Out(i)) => {
                    if let Some(n) = paths.iter_mut().flat_map(|p| &mut p.nodes).nth(i) {
                        n.handle_out = None;
                    }
                }
                _ => return false,
            }
            return true;
        }
        let Some(edit::Handle::Point(i)) = handle else {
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
        if let Some(Geometry::Curve { paths }) = self
            .selected
            .and_then(|k| self.project.objects.get_mut(k))
            .map(|o| &mut o.geometry)
        {
            edit::insert_node(paths, w, tol);
            return;
        }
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
        let tool = self.tool; // adding the object goes back to the select tool
        if let Some(g) = self.drawn_shape([x0, y0], [x1, y1]) {
            self.add_object(g);
            if let Tool::Shape(kind) = tool
                && let Some(o) = self.project.objects.last_mut()
            {
                o.id = Some(kind.name().into());
            }
        }
    }

    /// The shape the current tool makes of a drag from `a` to `b`.
    fn drawn_shape(&self, a: [f64; 2], b: [f64; 2]) -> Option<Geometry> {
        let lo = [a[0].min(b[0]), a[1].min(b[1])];
        let hi = [a[0].max(b[0]), a[1].max(b[1])];
        let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
        if w < 0.01 || h < 0.01 {
            return None;
        }
        Some(match self.tool {
            Tool::Rect => edit::box_geometry(lo, hi),
            Tool::Ellipse => Geometry::Ellipse {
                cx: lo[0] + w / 2.0,
                cy: lo[1] + h / 2.0,
                rx: w / 2.0,
                ry: h / 2.0,
            },
            Tool::Shape(kind) => edit::shape(kind, lo, hi),
            _ => return None,
        })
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
        if self.project.custom_hoop_mm.is_none() && self.project.hoop == HoopSpec::H230x200 {
            self.paint_giga_fields(painter, rect, hoop);
        }
        if self.show_center {
            let o = v.to_screen(rect, [0.0, 0.0]);
            let axis = Stroke::new(1.5, with_alpha(CENTER, 150));
            painter.line_segment([pos2(hoop.left(), o.y), pos2(hoop.right(), o.y)], axis);
            painter.line_segment([pos2(o.x, hoop.top()), pos2(o.x, hoop.bottom())], axis);
        }

        self.paint_references(painter, rect);
        if self.mode != ViewMode::Stitches {
            self.paint_shapes(painter, rect);
        }
        if self.mode != ViewMode::Design {
            self.paint_stitches(painter, rect);
        }
        if self.show_center {
            self.paint_center(painter, v.to_screen(rect, [0.0, 0.0]));
        }
        self.paint_guides(painter, rect);
        self.paint_selection(painter, rect);
        self.paint_ref_adjust(painter, rect);
        self.paint_creation(painter, rect);
        self.paint_snap_hits(painter, rect);
        self.paint_measure(painter, rect);
        self.paint_readout(painter);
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

    /// The Giga Hoop's two sewing fields: the strip they share, and which file sews which side.
    fn paint_giga_fields(&self, painter: &egui::Painter, rect: Rect, hoop: Rect) {
        let x = |mm: f64| self.view.to_screen(rect, [mm, 0.0]).x;
        let shared = stitched_up_core::giga::SHARED_MM;
        let (a, b) = (x(-shared), x(shared));
        painter.rect_filled(
            Rect::from_min_max(pos2(a, hoop.top()), pos2(b, hoop.bottom())),
            0.0,
            with_alpha(ACCENT, 18),
        );
        for x in [a, b] {
            painter.extend(Shape::dashed_line(
                &[pos2(x, hoop.top()), pos2(x, hoop.bottom())],
                Stroke::new(1.0, with_alpha(ACCENT, 150)),
                6.0,
                4.0,
            ));
        }
        // A cut the user has placed.
        if let Some(cut) = self.project.settings.giga_cut_mm {
            let c = x(cut);
            painter.line_segment(
                [pos2(c, hoop.top()), pos2(c, hoop.bottom())],
                Stroke::new(1.5, with_alpha(ACCENT, 200)),
            );
        }
        for (x, text) in [
            ((hoop.left() + a) / 2.0, "Part 2 (hoop turned)"),
            ((a + b) / 2.0, "Both reach"),
            ((hoop.right() + b) / 2.0, "Part 1"),
        ] {
            painter.text(
                pos2(x, hoop.bottom() - 6.0),
                Align2::CENTER_BOTTOM,
                text,
                FontId::proportional(12.0),
                Color32::from_gray(110),
            );
        }
    }

    /// The mark at the hoop's center, over the design so it can always be found.
    fn paint_center(&self, painter: &egui::Painter, o: Pos2) {
        for (width, color) in [(4.0, with_alpha(Color32::WHITE, 200)), (2.0, CENTER)] {
            let stroke = Stroke::new(width, color);
            painter.circle_stroke(o, 7.0, stroke);
            for d in [vec2(1.0, 0.0), vec2(0.0, 1.0)] {
                painter.line_segment([o - d * 14.0, o + d * 14.0], stroke);
            }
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
            if obj.hidden {
                continue;
            }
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
            let edge = match &obj.stitch {
                StitchSpec::Fill {
                    border_mm,
                    border_color,
                    outline,
                    ..
                } if *border_mm > 0.0 || *outline => {
                    let own = border_color.as_ref().and_then(|c| c.resolve().ok());
                    Stroke::new(
                        ((*border_mm * self.view.zoom) as f32).max(1.5),
                        own.map_or(color, |c| with_alpha(thread_color(c), alpha)),
                    )
                }
                _ => Stroke::new(1.5, color),
            };
            // Text has one ring per glyph contour; everything else has a single ring.
            for (pts, closed) in obj.geometry.rings() {
                let mut pts = thin_out(pts.iter().map(|&p| self.view.to_screen(rect, p)));
                if pts.len() < 2 {
                    continue;
                }
                match obj.stitch {
                    StitchSpec::Fill { .. } if convex => {
                        painter.add(Shape::convex_polygon(
                            pts,
                            with_alpha(color, alpha / 2),
                            edge,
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
                        painter.add(Shape::line(pts, edge));
                    }
                }
            }
        }
    }

    /// Draw the stitches (up to the player's position, if it is open). The triangles are kept
    /// between frames and only rebuilt when the stitches, the view or the player change.
    fn paint_stitches(&self, painter: &egui::Painter, rect: Rect) {
        let key = StitchKey {
            generation: self.preview.generation,
            zoom: self.view.zoom,
            origin: self.view.to_screen(rect, [0.0, 0.0]),
            rect,
            upto: self.player.as_ref().map(|p| p.at as usize),
            shaded: self.thread_look,
        };
        let mut cache = self.stitch_cache.borrow_mut();
        if cache.key != Some(key) {
            cache.mesh = std::sync::Arc::new(self.stitch_mesh(rect, key.upto, key.shaded));
            cache.key = Some(key);
        }
        painter.add(Shape::Mesh(cache.mesh.clone()));
        drop(cache);
        if let Some(n) = key.upto
            && let Some(p) = self.needle_at(n)
        {
            let p = self.view.to_screen(rect, p);
            painter.circle_stroke(p, 6.0, Stroke::new(2.0, Color32::WHITE));
            painter.circle_stroke(p, 5.0, Stroke::new(2.0, ACCENT));
        }
    }

    /// Where the needle is after `n` stitches (world mm).
    pub fn needle_at(&self, n: usize) -> Option<[f64; 2]> {
        let mut left = n.max(1);
        for path in &self.preview.paths {
            if left <= path.pts.len() {
                let p = path.pts[left - 1];
                return Some([p.x as f64, p.y as f64]);
            }
            left -= path.pts.len();
        }
        let p = self.preview.paths.last()?.pts.last()?;
        Some([p.x as f64, p.y as f64])
    }

    fn stitch_mesh(&self, rect: Rect, upto: Option<usize>, shaded: bool) -> egui::Mesh {
        let v = self.view;
        let (lo, hi) = v.visible(rect);
        let (lo, hi) = (
            pos2(lo[0] as f32, lo[1] as f32),
            pos2(hi[0] as f32, hi[1] as f32),
        );
        let px = v.zoom as f32;
        let origin = v.to_screen(rect, [0.0, 0.0]);
        // Thread is about 0.4 mm thick; flat lines are drawn thinner so spacing shows.
        let half = if shaded {
            (0.4 * px).max(1.0) / 2.0
        } else {
            (0.3 * px).clamp(0.8, 3.0) / 2.0
        };
        // Zoomed out, a thread is about a pixel wide and full shading would just darken it.
        let depth = (px / 14.0).clamp(0.2, 1.0);
        let mut mesh = egui::Mesh::default();
        let mut left = upto.unwrap_or(usize::MAX);
        for path in &self.preview.paths {
            if left == 0 {
                break;
            }
            let shown = path.pts.len().min(left);
            left -= shown;
            if path.hi.x < lo.x || path.lo.x > hi.x || path.hi.y < lo.y || path.lo.y > hi.y {
                continue;
            }
            for w in path.pts[..shown].windows(2) {
                if w[0].x.max(w[1].x) < lo.x
                    || w[0].x.min(w[1].x) > hi.x
                    || w[0].y.max(w[1].y) < lo.y
                    || w[0].y.min(w[1].y) > hi.y
                {
                    continue;
                }
                let (a, b) = (origin + w[0].to_vec2() * px, origin + w[1].to_vec2() * px);
                push_stitch(&mut mesh, a, b, half, path.color, shaded, depth);
            }
        }
        mesh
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
        }
        if let Some(h) = self.rotate_handle_screen(rect) {
            painter.line_segment(
                [Pos2::new(h.x, h.y + ROTATE_PX - 5.0), h],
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
        for (_, p, _) in self.scale_handles(rect) {
            let r = Rect::from_center_size(p, Vec2::splat(8.0));
            painter.rect_filled(r, 1.0, ACCENT);
            painter.rect_stroke(
                r,
                1.0,
                Stroke::new(1.0, Color32::WHITE),
                StrokeKind::Outside,
            );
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
        let line = Stroke::new(2.0, with_alpha(ACCENT, 200));
        if let Geometry::Curve { paths } = &obj.geometry {
            for p in paths {
                let mut pts: Vec<Pos2> = p
                    .flatten()
                    .iter()
                    .map(|&q| self.view.to_screen(rect, q))
                    .collect();
                if p.closed && !pts.is_empty() {
                    pts.push(pts[0]);
                }
                painter.add(Shape::line(pts, line));
                for n in p.nodes.iter().filter(|_| handles) {
                    for h in [n.handle_in, n.handle_out].into_iter().flatten() {
                        painter.line_segment(
                            [
                                self.view.to_screen(rect, n.at),
                                self.view.to_screen(rect, h),
                            ],
                            Stroke::new(1.0, ACCENT),
                        );
                    }
                }
            }
        } else {
            if closed {
                pts.push(pts[0]);
            }
            painter.add(Shape::line(pts, line));
        }
        painter.rect_stroke(bbox, 2.0, Stroke::new(1.0, ACCENT), StrokeKind::Outside);
        for (h, p) in edit::handles(&obj.geometry).into_iter().filter(|_| handles) {
            if matches!(h, edit::Handle::In(_) | edit::Handle::Out(_)) {
                let p = self.view.to_screen(rect, p);
                painter.circle_filled(p, 3.5, Color32::WHITE);
                painter.circle_stroke(p, 3.5, Stroke::new(1.5, ACCENT));
                continue;
            }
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

    /// The distance or size being dragged, beside the pointer.
    fn paint_readout(&self, painter: &egui::Painter) {
        let Some((text, at)) = &self.readout else {
            return;
        };
        let galley = painter.layout_no_wrap(
            text.clone(),
            egui::FontId::proportional(12.0),
            Color32::WHITE,
        );
        let bg = Rect::from_min_size(*at + vec2(16.0, 14.0), galley.size() + vec2(8.0, 4.0));
        painter.rect_filled(bg, 3.0, Color32::from_rgba_unmultiplied(20, 20, 20, 220));
        painter.galley(bg.min + vec2(4.0, 2.0), galley, Color32::WHITE);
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
            (Tool::Rect | Tool::Ellipse | Tool::Shape(_), Drag::Create { start }, Some(end)) => {
                let end = self.snapped(end, self.alt_held);
                let Some(g) = self.drawn_shape(start, end) else {
                    return;
                };
                for (pts, _) in g.rings() {
                    let mut pts: Vec<Pos2> =
                        pts.iter().map(|&p| self.view.to_screen(rect, p)).collect();
                    pts.push(pts[0]);
                    painter.add(Shape::line(pts, stroke));
                }
            }
            (Tool::Curve, _, cursor) if !self.pending.is_empty() => {
                for &p in &self.pending {
                    painter.circle_filled(self.view.to_screen(rect, p), 3.0, ACCENT);
                }
                let mut pts = self.pending.clone();
                pts.extend(cursor);
                let path = stitched_up_core::model::CurvePath::smooth(&pts, false);
                let pts = path
                    .flatten()
                    .iter()
                    .map(|&p| self.view.to_screen(rect, p))
                    .collect();
                painter.add(Shape::line(pts, stroke));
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
