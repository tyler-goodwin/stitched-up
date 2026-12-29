//! Drives the real UI with synthetic pointer and key events, without opening a window.

use crate::app::{App, Args, Pending, Tool};
use crate::headless::Runner;
use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, vec2};
use stitched_up_core::model::{Geometry, StitchSpec};

struct Harness {
    runner: Runner,
    app: App,
}

impl Harness {
    fn new() -> Harness {
        let mut h = Harness {
            runner: Runner::new(1360, 860, 1.0),
            app: App::from_args(Args::default()),
        };
        h.frame(vec![]); // first frame lays out the canvas and fits the hoop
        h
    }

    fn frame(&mut self, events: Vec<Event>) {
        let _ = self.runner.frame(&mut self.app, events);
    }

    fn at(&self, world: [f64; 2]) -> Pos2 {
        self.app.view.to_screen(self.app.canvas_rect, world)
    }

    fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
        self.frame(vec![Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, PointerButton::Primary, true);
        for k in 1..=5 {
            let t = k as f32 / 5.0;
            self.frame(vec![Event::PointerMoved(from + (to - from) * t)]);
        }
        self.button(to, PointerButton::Primary, false);
        self.frame(vec![]);
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.button(at, PointerButton::Primary, true);
        self.button(at, PointerButton::Primary, false);
        self.frame(vec![]);
    }

    fn key(&mut self, key: Key) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        self.frame(vec![]);
    }
}

fn rect_of(app: &App, i: usize) -> (f64, f64, f64, f64) {
    match app.project.objects[i].geometry {
        Geometry::Rect {
            x,
            y,
            width,
            height,
        } => (x, y, width, height),
        ref g => panic!("expected a rect, got {g:?}"),
    }
}

#[test]
fn drawing_a_rectangle_creates_a_selected_fill_object_and_compiles_it() {
    let mut h = Harness::new();
    h.app.tool = Tool::Rect;
    h.drag(h.at([-20.0, -10.0]), h.at([20.0, 10.0]));

    assert_eq!(h.app.project.objects.len(), 1);
    let (x, y, w, hgt) = rect_of(&h.app, 0);
    assert!((x + 20.0).abs() < 0.5 && (y + 10.0).abs() < 0.5, "{x} {y}");
    assert!(
        (w - 40.0).abs() < 1.0 && (hgt - 20.0).abs() < 1.0,
        "{w} {hgt}"
    );
    assert!(matches!(
        h.app.project.objects[0].stitch,
        StitchSpec::Fill { .. }
    ));
    assert_eq!(h.app.selected, Some(0));
    assert_eq!(h.app.tool, Tool::Select, "tool resets after drawing");
    assert!(h.app.modified);
    assert!(
        h.app
            .preview
            .stats
            .as_ref()
            .is_some_and(|s| s.stitches > 100),
        "should have compiled"
    );
}

#[test]
fn a_stray_click_with_the_rect_tool_makes_nothing() {
    let mut h = Harness::new();
    h.app.tool = Tool::Rect;
    h.click(h.at([0.0, 0.0]));
    assert!(h.app.project.objects.is_empty());
}

#[test]
fn dragging_moves_an_object_and_is_one_undo_step() {
    let mut h = Harness::new();
    h.app.tool = Tool::Rect;
    h.drag(h.at([-20.0, -10.0]), h.at([20.0, 10.0]));
    let (x0, y0, ..) = rect_of(&h.app, 0);

    h.drag(h.at([0.0, 0.0]), h.at([10.0, 5.0]));
    let (x1, y1, ..) = rect_of(&h.app, 0);
    assert!(
        (x1 - x0 - 10.0).abs() < 1.0 && (y1 - y0 - 5.0).abs() < 1.0,
        "moved by ({}, {})",
        x1 - x0,
        y1 - y0
    );

    h.app.undo();
    h.frame(vec![]);
    let (x2, y2, ..) = rect_of(&h.app, 0);
    assert!(
        (x2 - x0).abs() < 1e-9 && (y2 - y0).abs() < 1e-9,
        "one undo restores the pre-drag position"
    );
    h.app.redo();
    h.frame(vec![]);
    assert!((rect_of(&h.app, 0).0 - x1).abs() < 1e-9);
}

#[test]
fn clicking_selects_and_delete_removes() {
    let mut h = Harness::new();
    h.app.tool = Tool::Ellipse;
    h.drag(h.at([-10.0, -10.0]), h.at([10.0, 10.0]));
    assert!(matches!(
        h.app.project.objects[0].geometry,
        Geometry::Ellipse { .. }
    ));

    h.click(h.at([40.0, 40.0]));
    assert_eq!(h.app.selected, None, "clicking empty space deselects");
    h.click(h.at([0.0, 0.0]));
    assert_eq!(
        h.app.selected,
        Some(0),
        "clicking inside a filled shape selects it"
    );
    h.key(Key::Delete);
    assert!(h.app.project.objects.is_empty());
    assert!(
        h.app.preview.stats.is_none(),
        "an empty design has nothing to show"
    );
    h.app.undo();
    assert_eq!(h.app.project.objects.len(), 1);
}

#[test]
fn polyline_tool_collects_clicks_and_enter_finishes() {
    let mut h = Harness::new();
    h.app.tool = Tool::Polyline;
    for p in [[-20.0, 0.0], [0.0, 15.0], [20.0, 0.0]] {
        h.click(h.at(p));
    }
    assert_eq!(h.app.pending.len(), 3);
    h.key(Key::Enter);
    assert_eq!(h.app.project.objects.len(), 1);
    match &h.app.project.objects[0].geometry {
        Geometry::Polyline { points, closed } => {
            assert_eq!(points.len(), 3);
            assert!(!closed);
        }
        g => panic!("{g:?}"),
    }
    assert!(matches!(
        h.app.project.objects[0].stitch,
        StitchSpec::Running { .. }
    ));
    assert!(h.app.pending.is_empty());
}

#[test]
fn zooming_keeps_the_point_under_the_cursor_fixed() {
    let mut h = Harness::new();
    let cursor = h.at([30.0, -20.0]);
    let before = h.app.view.zoom;
    h.frame(vec![Event::PointerMoved(cursor)]);
    h.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        source: egui::MouseWheelSource::Wheel,
        delta: vec2(0.0, 120.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    }]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(
        h.app.view.zoom > before,
        "scrolling up zooms in ({} -> {})",
        before,
        h.app.view.zoom
    );
    let now = h.at([30.0, -20.0]);
    assert!(
        (now - cursor).length() < 2.0,
        "world point stayed under the cursor: {now:?} vs {cursor:?}"
    );
}

#[test]
fn status_bar_hint_follows_the_polyline_tool() {
    let mut h = Harness::new();
    assert_eq!(h.app.tool_hint(), None, "no hint for the select tool");
    h.app.tool = Tool::Polyline;
    assert!(h.app.tool_hint().unwrap().contains("first point"));
    h.click(h.at([-10.0, 0.0]));
    assert!(h.app.tool_hint().unwrap().contains("1 point placed"));
    h.click(h.at([10.0, 0.0]));
    let hint = h.app.tool_hint().unwrap();
    assert!(
        hint.contains("2 points") && hint.contains("double-click or Enter"),
        "{hint}"
    );
    h.key(Key::Enter);
    // Once finished the line is selected, so the hint switches to how to edit it.
    assert!(
        h.app
            .tool_hint()
            .unwrap()
            .contains("Double-click a segment")
    );
}

#[test]
fn window_title_is_plain_text() {
    let mut h = Harness::new();
    assert_eq!(h.app.window_title(), "Untitled design \u{2014} Stitched Up");
    h.app.tool = Tool::Rect;
    h.drag(h.at([-10.0, -10.0]), h.at([10.0, 10.0]));
    let title = h.app.window_title();
    assert_eq!(
        title,
        "Untitled design (unsaved changes) \u{2014} Stitched Up"
    );
    assert!(!title.contains("stitched-up"), "{title}");
    h.app.project.name = "Badge".into();
    assert!(h.app.window_title().starts_with("Badge (unsaved changes)"));
}

fn draw_one(h: &mut Harness) {
    h.app.tool = Tool::Rect;
    h.drag(h.at([-10.0, -10.0]), h.at([10.0, 10.0]));
}

#[test]
fn new_asks_before_discarding_unsaved_changes() {
    let mut h = Harness::new();
    draw_one(&mut h);
    assert!(h.app.modified);

    h.app.request(Pending::New);
    h.frame(vec![]);
    assert_eq!(h.app.confirm, Some(Pending::New));
    assert_eq!(
        h.app.project.objects.len(),
        1,
        "nothing is lost while the question is open"
    );

    h.app.confirm_cancel();
    h.frame(vec![]);
    assert_eq!(h.app.confirm, None);
    assert_eq!(h.app.project.objects.len(), 1);

    h.app.request(Pending::New);
    h.app.confirm_discard();
    h.frame(vec![]);
    assert!(h.app.project.objects.is_empty());
    assert!(!h.app.modified);
}

#[test]
fn no_question_when_there_is_nothing_to_lose() {
    let mut h = Harness::new();
    draw_one(&mut h);
    h.app.modified = false; // as if just saved
    h.app.request(Pending::New);
    assert_eq!(h.app.confirm, None);
    assert!(h.app.project.objects.is_empty());
}

#[test]
fn closing_the_window_with_unsaved_changes_asks_first() {
    let mut h = Harness::new();
    draw_one(&mut h);
    h.runner.request_close();
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.app.confirm, Some(Pending::Quit));
}

#[test]
fn text_tool_places_editable_text_that_compiles() {
    let mut h = Harness::new();
    h.app.tool = Tool::Text;
    assert!(h.app.tool_hint().unwrap().contains("Text"));
    h.click(h.at([-20.0, 10.0]));

    assert_eq!(h.app.project.objects.len(), 1);
    match &h.app.project.objects[0].geometry {
        Geometry::Text {
            text,
            x,
            y,
            height_mm,
            ..
        } => {
            assert_eq!(text, "Text");
            assert!((x + 20.0).abs() < 0.5 && (y - 10.0).abs() < 0.5, "{x} {y}");
            assert_eq!(*height_mm, 10.0);
        }
        g => panic!("{g:?}"),
    }
    assert_eq!(h.app.selected, Some(0));
    assert_eq!(h.app.tool, Tool::Select);
    assert!(
        h.app
            .preview
            .stats
            .as_ref()
            .is_some_and(|s| s.stitches > 100)
    );

    // Changing the text changes the stitches. (Real edits happen inside a frame, where change
    // detection recompiles; here we mutate between frames, so recompile explicitly.)
    let before = h.app.preview.stats.as_ref().unwrap().stitches;
    if let Geometry::Text { text, .. } = &mut h.app.project.objects[0].geometry {
        *text = "Text Longer".into();
    }
    h.app.recompile();
    assert!(h.app.preview.stats.as_ref().unwrap().stitches > before + 100);
}

#[test]
fn clicking_inside_text_selects_it_and_dragging_moves_it() {
    let mut h = Harness::new();
    h.app.tool = Tool::Text;
    h.click(h.at([-20.0, 10.0]));
    h.click(h.at([55.0, -40.0])); // empty space
    assert_eq!(h.app.selected, None);
    // 10 mm caps sit above the baseline; (-15, 5) is inside the "T" box.
    h.click(h.at([-14.0, 5.0]));
    assert_eq!(h.app.selected, Some(0));
    let (x0, y0) = match h.app.project.objects[0].geometry {
        Geometry::Text { x, y, .. } => (x, y),
        _ => unreachable!(),
    };
    h.drag(h.at([-14.0, 5.0]), h.at([-4.0, 10.0]));
    match h.app.project.objects[0].geometry {
        Geometry::Text { x, y, .. } => {
            assert!(
                (x - x0 - 10.0).abs() < 1.0 && (y - y0 - 5.0).abs() < 1.0,
                "{x} {y}"
            );
        }
        _ => unreachable!(),
    }
}

fn make_rect(h: &mut Harness, a: [f64; 2], b: [f64; 2]) {
    h.app.tool = Tool::Rect;
    h.drag(h.at(a), h.at(b));
}

#[test]
fn dragging_a_corner_handle_resizes_and_is_one_undo_step() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let (x0, y0, w0, h0) = rect_of(&h.app, 0);

    // The bottom-right corner handle sits at (20, 10); drag it out by (10, 5).
    h.drag(h.at([20.0, 10.0]), h.at([30.0, 15.0]));
    let (x1, y1, w1, h1) = rect_of(&h.app, 0);
    assert!(
        (x1 - x0).abs() < 1e-9 && (y1 - y0).abs() < 1e-9,
        "the opposite corner stays put"
    );
    assert!(
        (w1 - w0 - 10.0).abs() < 1.0 && (h1 - h0 - 5.0).abs() < 1.0,
        "{w1} x {h1}"
    );

    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        rect_of(&h.app, 0),
        (x0, y0, w0, h0),
        "the whole drag is a single undo step"
    );
}

#[test]
fn an_edge_handle_changes_one_dimension_only() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let (x0, y0, w0, h0) = rect_of(&h.app, 0);
    h.drag(h.at([20.0, 0.0]), h.at([35.0, 7.0])); // right-edge handle; the y movement is ignored
    let (x1, y1, w1, h1) = rect_of(&h.app, 0);
    assert_eq!((x1, y1), (x0, y0));
    assert!((w1 - w0 - 15.0).abs() < 1.0, "{w1}");
    assert!((h1 - h0).abs() < 1e-9, "height unchanged");
}

#[test]
fn dragging_inside_a_selected_shape_still_moves_it() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let (x0, _, w0, _) = rect_of(&h.app, 0);
    h.drag(h.at([0.0, 0.0]), h.at([6.0, 0.0]));
    let (x1, _, w1, _) = rect_of(&h.app, 0);
    assert!((x1 - x0 - 6.0).abs() < 1.0);
    assert_eq!(w0, w1, "moving doesn't resize");
}

fn polyline_points(app: &App) -> Vec<[f64; 2]> {
    match &app.project.objects[0].geometry {
        Geometry::Polyline { points, .. } => points.clone(),
        g => panic!("{g:?}"),
    }
}

fn make_polyline(h: &mut Harness) {
    h.app.tool = Tool::Polyline;
    for p in [[-20.0, 0.0], [0.0, 15.0], [20.0, 0.0]] {
        h.click(h.at(p));
    }
    h.key(Key::Enter);
}

#[test]
fn dragging_a_polyline_point_moves_just_that_point() {
    let mut h = Harness::new();
    make_polyline(&mut h);
    let before = polyline_points(&h.app);
    h.drag(h.at([0.0, 15.0]), h.at([0.0, 30.0]));
    let after = polyline_points(&h.app);
    assert_eq!(after.len(), 3);
    assert_eq!(after[0], before[0]);
    assert_eq!(after[2], before[2]);
    assert!(
        (after[1][1] - 30.0).abs() < 0.5 && (after[1][0] - before[1][0]).abs() < 0.5,
        "{:?}",
        after[1]
    );
}

#[test]
fn ctrl_click_deletes_a_polyline_point_but_keeps_two() {
    let mut h = Harness::new();
    make_polyline(&mut h);
    h.runner.modifiers = egui::Modifiers::COMMAND;
    h.click(h.at([0.0, 15.0]));
    assert_eq!(polyline_points(&h.app).len(), 2, "middle point removed");
    h.click(h.at([-20.0, 0.0]));
    assert_eq!(
        polyline_points(&h.app).len(),
        2,
        "a line keeps at least two points"
    );
    h.runner.modifiers = egui::Modifiers::NONE;
}

#[test]
fn double_clicking_a_segment_inserts_a_point() {
    let mut h = Harness::new();
    make_polyline(&mut h);
    // Halfway along the first segment, (-20,0) to (0,15).
    let mid = h.at([-10.0, 7.5]);
    h.click(mid);
    h.click(mid);
    let pts = polyline_points(&h.app);
    assert_eq!(pts.len(), 4, "{pts:?}");
    assert!(
        (pts[1][0] + 10.0).abs() < 1.0 && (pts[1][1] - 7.5).abs() < 1.0,
        "{:?}",
        pts[1]
    );
}

#[test]
fn dragging_a_text_corner_scales_the_text() {
    let mut h = Harness::new();
    h.app.tool = Tool::Text;
    h.click(h.at([-30.0, 10.0]));
    let (lo, hi) = h.app.project.objects[0].geometry.bounds().unwrap();
    let h0 = match h.app.project.objects[0].geometry {
        Geometry::Text { height_mm, .. } => height_mm,
        _ => unreachable!(),
    };
    // Drag the bottom-right corner outward so the box grows by 50% each way.
    let to = [lo[0] + 1.5 * (hi[0] - lo[0]), lo[1] + 1.5 * (hi[1] - lo[1])];
    h.drag(h.at(hi), h.at(to));
    match h.app.project.objects[0].geometry {
        Geometry::Text { height_mm, .. } => {
            assert!(
                (height_mm / h0 - 1.5).abs() < 0.1,
                "scaled to {height_mm} from {h0}"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn an_unselected_shapes_corner_moves_it_instead_of_resizing() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.click(h.at([55.0, 40.0])); // deselect
    assert_eq!(h.app.selected, None);
    let (x0, y0, w0, h0) = rect_of(&h.app, 0);
    // Without a selection there are no handles, so this grabs the shape itself.
    h.drag(h.at([20.0, 10.0]), h.at([30.0, 15.0]));
    let (x1, y1, w1, h1) = rect_of(&h.app, 0);
    assert_eq!((w1, h1), (w0, h0), "size unchanged");
    assert!(
        (x1 - x0 - 10.0).abs() < 1.0 && (y1 - y0 - 5.0).abs() < 1.0,
        "moved by the drag"
    );
}

#[test]
fn selecting_an_object_shows_how_to_edit_it() {
    let mut h = Harness::new();
    make_polyline(&mut h);
    assert!(
        h.app
            .tool_hint()
            .unwrap()
            .contains("Double-click a segment")
    );
    h.click(h.at([55.0, 40.0]));
    assert_eq!(h.app.tool_hint(), None, "no hint with nothing selected");
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    assert!(h.app.tool_hint().unwrap().contains("handle to resize"));
}

impl Harness {
    fn chord(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.frame(vec![]);
    }

    fn shift_click(&mut self, at: Pos2) {
        self.runner.modifiers = Modifiers::SHIFT;
        self.click(at);
        self.runner.modifiers = Modifiers::NONE;
    }
}

/// Two rects well apart: object 0 at the left, object 1 at the right.
fn two_rects(h: &mut Harness) {
    make_rect(h, [-40.0, -10.0], [-20.0, 10.0]);
    make_rect(h, [20.0, -10.0], [40.0, 10.0]);
}

#[test]
fn shift_click_builds_a_group_and_toggles_members() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.click(h.at([-30.0, 0.0]));
    assert_eq!(h.app.all_selected(), vec![0]);
    h.shift_click(h.at([30.0, 0.0]));
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    h.shift_click(h.at([-30.0, 0.0]));
    assert_eq!(
        h.app.all_selected(),
        vec![1],
        "shift-click again removes it"
    );
    h.click(h.at([-30.0, 0.0]));
    assert_eq!(
        h.app.all_selected(),
        vec![0],
        "a plain click replaces the selection"
    );
}

#[test]
fn dragging_a_group_moves_every_member_as_one_undo_step() {
    let mut h = Harness::new();
    two_rects(&mut h);
    let (a0, b0) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    h.app.select_all();
    h.frame(vec![]);
    h.drag(h.at([-30.0, 0.0]), h.at([-20.0, 6.0]));
    let (a1, b1) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    for (before, after) in [(a0, a1), (b0, b1)] {
        assert!((after.0 - before.0 - 10.0).abs() < 1.0 && (after.1 - before.1 - 6.0).abs() < 1.0);
    }
    assert_eq!(h.app.all_selected(), vec![0, 1], "the group stays selected");
    h.app.undo();
    h.frame(vec![]);
    assert_eq!((rect_of(&h.app, 0), rect_of(&h.app, 1)), (a0, b0));
}

#[test]
fn group_delete_and_duplicate_apply_to_all() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.app.select_all();
    h.app.duplicate_selected();
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 4);
    assert_eq!(h.app.all_selected(), vec![2, 3], "the copies are selected");
    h.chord(Key::Delete, Modifiers::NONE);
    assert_eq!(h.app.project.objects.len(), 2);
    assert!(h.app.all_selected().is_empty());
}

#[test]
fn ctrl_a_selects_everything_and_the_group_has_its_own_handles() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.chord(Key::A, Modifiers::COMMAND);
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    assert_eq!(
        h.app.tool_hint().as_deref(),
        Some(
            "Drag to move the group, or a handle to resize it. Shift+click to add or remove objects."
        )
    );
    // Pressing where one member's own corner would be moves the group: only the group box has handles.
    let before = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    h.drag(h.at([-20.0, 10.0]), h.at([-15.0, 10.0]));
    let after = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    assert_eq!(
        (after.0.2, after.0.3),
        (before.0.2, before.0.3),
        "size unchanged"
    );
}

#[test]
fn copy_paste_and_cut() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.app.select_all();
    h.chord(Key::C, Modifiers::COMMAND);
    assert_eq!(h.app.clipboard.len(), 2);
    h.chord(Key::V, Modifiers::COMMAND);
    assert_eq!(h.app.project.objects.len(), 4);
    let (orig, pasted) = (rect_of(&h.app, 0), rect_of(&h.app, 2));
    assert!(
        (pasted.0 - orig.0 - 5.0).abs() < 1e-6,
        "first paste is offset 5 mm"
    );
    assert_eq!(h.app.all_selected(), vec![2, 3]);
    h.chord(Key::V, Modifiers::COMMAND);
    assert_eq!(h.app.project.objects.len(), 6);
    assert!(
        (rect_of(&h.app, 4).0 - orig.0 - 10.0).abs() < 1e-6,
        "second paste goes further"
    );

    // Cut removes the selection and puts it on the clipboard.
    h.app.select_only(Some(0));
    h.chord(Key::X, Modifiers::COMMAND);
    assert_eq!(h.app.project.objects.len(), 5);
    assert_eq!(h.app.clipboard.len(), 1);
    h.chord(Key::V, Modifiers::COMMAND);
    assert_eq!(h.app.project.objects.len(), 6);
}

#[test]
fn pasting_with_an_empty_clipboard_does_nothing() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.chord(Key::V, Modifiers::COMMAND);
    assert_eq!(h.app.project.objects.len(), 2);
}

fn type_hex(h: &mut Harness, text: &str) {
    let id = egui::Id::unique(crate::panels::HEX_INPUT_ID);
    h.runner.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    h.frame(vec![Event::Text(text.to_string())]);
    h.key(Key::Enter);
}

#[test]
fn typing_a_hex_color_recolors_the_selection_to_the_nearest_thread() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let before = h.app.project.objects[0].color.resolve().unwrap();
    type_hex(&mut h, "#0000ff");
    let after = h.app.project.objects[0].color.resolve().unwrap();
    assert_eq!(after, jef::palette::nearest([0, 0, 255]));
    assert_ne!(after, before);
    assert!(h.app.hex_input.is_empty(), "the box clears after applying");
}

#[test]
fn a_bad_hex_color_is_rejected_with_a_message() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let before = h.app.project.objects[0].color.clone();
    type_hex(&mut h, "#12");
    assert_eq!(h.app.project.objects[0].color, before);
    assert!(
        matches!(&h.app.message, Some((_, true))),
        "an error is shown"
    );
}

#[test]
fn rotating_a_rect_by_90_swaps_its_size_about_its_center() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    let (x0, y0, w0, h0) = rect_of(&h.app, 0);
    h.chord(Key::R, Modifiers::COMMAND);
    let (x1, y1, w1, h1) = rect_of(&h.app, 0);
    assert!((w1 - h0).abs() < 1e-3 && (h1 - w0).abs() < 1e-3);
    // Same center.
    assert!(((x1 + w1 / 2.0) - (x0 + w0 / 2.0)).abs() < 1e-3);
    assert!(((y1 + h1 / 2.0) - (y0 + h0 / 2.0)).abs() < 1e-3);
    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        rect_of(&h.app, 0),
        (x0, y0, w0, h0),
        "rotation is one undo step"
    );
}

#[test]
fn a_group_rotates_about_its_shared_center() {
    let mut h = Harness::new();
    two_rects(&mut h); // left at x -40..-20, right at 20..40, both y -10..10
    h.app.select_all();
    h.app
        .transform_selected(crate::app::Transform::Rotate(90.0));
    h.frame(vec![]);
    // The pair swaps from left/right to above/below, about the group's center (0, 0).
    let (a, b) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    let cy = |r: (f64, f64, f64, f64)| r.1 + r.3 / 2.0;
    assert!(
        (cy(a) + 30.0).abs() < 1e-3 && (cy(b) - 30.0).abs() < 1e-3,
        "{a:?} {b:?}"
    );
}

#[test]
fn flipping_mirrors_the_group_and_text() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.app.select_all();
    h.app
        .transform_selected(crate::app::Transform::FlipHorizontal);
    h.frame(vec![]);
    let (a, b) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    assert!(
        (a.0 - 20.0).abs() < 1e-3 && (b.0 + 40.0).abs() < 1e-3,
        "{a:?} {b:?}"
    );

    h.app.tool = Tool::Text;
    h.click(h.at([0.0, 40.0]));
    let before = h.app.project.objects[2].geometry.clone();
    let (lo0, hi0) = before.bounds().unwrap();
    h.app
        .transform_selected(crate::app::Transform::FlipHorizontal);
    h.frame(vec![]);
    let flipped = &h.app.project.objects[2].geometry;
    assert!(
        matches!(flipped, Geometry::Text { mirror: true, .. }),
        "text is mirrored: {flipped:?}"
    );
    // It stays in the same box (it was flipped about its own middle).
    let (lo1, hi1) = flipped.bounds().unwrap();
    assert!((lo1[0] - lo0[0]).abs() < 0.05 && (hi1[0] - hi0[0]).abs() < 0.05);
    h.app
        .transform_selected(crate::app::Transform::FlipHorizontal);
    assert!(matches!(
        h.app.project.objects[2].geometry,
        Geometry::Text { mirror: false, .. }
    ));

    // Rotation does work on text: the angle grows.
    h.app
        .transform_selected(crate::app::Transform::Rotate(45.0));
    match &h.app.project.objects[2].geometry {
        Geometry::Text { angle_deg, .. } => assert!((angle_deg - 45.0).abs() < 1e-9),
        g => panic!("{g:?}"),
    }
}

fn on_grid(v: f64, step: f64) -> bool {
    let k = v / step;
    (k - k.round()).abs() < 1e-6
}

fn snapping_harness() -> (Harness, f64) {
    let mut h = Harness::new();
    h.app.snap = true;
    let step = crate::canvas::grid_step(h.app.view.zoom);
    (h, step)
}

#[test]
fn snapping_puts_a_new_rect_on_the_grid() {
    let (mut h, step) = snapping_harness();
    h.app.tool = Tool::Rect;
    h.drag(h.at([-19.3, -9.1]), h.at([21.2, 10.4]));
    let (x, y, w, hh) = rect_of(&h.app, 0);
    assert!(
        [x, y, x + w, y + hh].iter().all(|&v| on_grid(v, step)),
        "{x} {y} {w} {hh} step {step}"
    );
    assert!(w > 0.0 && hh > 0.0);
}

#[test]
fn holding_alt_bypasses_snapping() {
    let (mut h, step) = snapping_harness();
    h.runner.modifiers = Modifiers::ALT;
    h.app.tool = Tool::Rect;
    h.drag(h.at([-19.3, -9.1]), h.at([21.2, 10.4]));
    h.runner.modifiers = Modifiers::NONE;
    let (x, ..) = rect_of(&h.app, 0);
    assert!(!on_grid(x, step), "x = {x} should be the raw -19.3");
    assert!((x + 19.3).abs() < 0.2);
}

#[test]
fn snapping_off_leaves_coordinates_raw() {
    let mut h = Harness::new();
    assert!(!h.app.snap, "off by default");
    h.app.tool = Tool::Rect;
    h.drag(h.at([-19.3, -9.1]), h.at([21.2, 10.4]));
    let (x, ..) = rect_of(&h.app, 0);
    assert!((x + 19.3).abs() < 0.2);
}

#[test]
fn moving_snaps_the_top_left_corner_without_drift() {
    let (mut h, step) = snapping_harness();
    h.app.snap = false;
    h.app.tool = Tool::Rect;
    h.drag(h.at([-19.3, -9.1]), h.at([21.2, 10.4])); // off-grid original
    h.app.snap = true;
    let (x0, y0, w0, h0) = rect_of(&h.app, 0);
    h.drag(h.at([0.0, 0.0]), h.at([13.7, 8.2]));
    let (x1, y1, w1, h1) = rect_of(&h.app, 0);
    assert!(
        on_grid(x1, step) && on_grid(y1, step),
        "({x1}, {y1}) step {step}"
    );
    assert!(
        (w1 - w0).abs() < 1e-6 && (h1 - h0).abs() < 1e-6,
        "size unchanged"
    );
    assert!(
        (x1 - (x0 + 13.7)).abs() <= step && (y1 - (y0 + 8.2)).abs() <= step,
        "moved about as far as dragged"
    );
    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        rect_of(&h.app, 0),
        (x0, y0, w0, h0),
        "one undo step back to the original"
    );
}

#[test]
fn resizing_by_a_handle_snaps_the_dragged_edge() {
    let (mut h, step) = snapping_harness();
    h.app.tool = Tool::Rect;
    h.drag(h.at([-20.0, -10.0]), h.at([20.0, 10.0]));
    let before = rect_of(&h.app, 0);
    let right = before.0 + before.2;
    h.drag(h.at([right, 0.0]), h.at([right + 13.4, 0.0]));
    let (x, _, w, _) = rect_of(&h.app, 0);
    assert!(on_grid(x + w, step), "right edge {} step {step}", x + w);
    assert!(w > before.2);
}

#[test]
fn polyline_points_snap() {
    let (mut h, step) = snapping_harness();
    h.app.tool = Tool::Polyline;
    for p in [[-17.3, 2.2], [3.1, -8.4], [18.9, 6.6]] {
        h.click(h.at(p));
    }
    h.key(Key::Enter);
    let Geometry::Polyline { points, .. } = &h.app.project.objects[0].geometry else {
        panic!()
    };
    assert_eq!(points.len(), 3);
    assert!(
        points
            .iter()
            .all(|p| on_grid(p[0], step) && on_grid(p[1], step)),
        "{points:?} step {step}"
    );
}

#[test]
fn dragging_a_box_over_empty_space_selects_what_it_touches() {
    let mut h = Harness::new();
    two_rects(&mut h); // left at x -40..-20, right at 20..40
    h.click(h.at([0.0, 50.0])); // deselect
    // A box that only reaches into the left rectangle.
    h.drag(h.at([-50.0, -30.0]), h.at([-30.0, 0.0]));
    assert_eq!(h.app.all_selected(), vec![0]);
    // A box over both.
    h.drag(h.at([-50.0, -30.0]), h.at([50.0, 30.0]));
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    // A box over nothing clears the selection.
    h.drag(h.at([-10.0, 20.0]), h.at([10.0, 40.0]));
    assert!(h.app.all_selected().is_empty());
}

#[test]
fn shift_drag_adds_to_the_selection_and_the_box_never_moves_anything() {
    let mut h = Harness::new();
    two_rects(&mut h);
    let before = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    h.click(h.at([-30.0, 0.0])); // select the left one
    h.runner.modifiers = Modifiers::SHIFT;
    h.drag(h.at([10.0, -30.0]), h.at([50.0, -20.0])); // grazes nothing... above the right rect
    assert_eq!(
        h.app.all_selected(),
        vec![0],
        "empty additive box keeps the selection"
    );
    h.drag(h.at([10.0, -30.0]), h.at([50.0, 0.0])); // reaches into the right rect
    h.runner.modifiers = Modifiers::NONE;
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    assert_eq!(
        (rect_of(&h.app, 0), rect_of(&h.app, 1)),
        before,
        "nothing moved"
    );
}

#[test]
fn space_drag_pans_instead_of_selecting() {
    let mut h = Harness::new();
    two_rects(&mut h);
    h.click(h.at([0.0, 50.0]));
    let center = h.app.view.center;
    h.frame(vec![Event::Key {
        key: Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    h.drag(h.at([-50.0, -30.0]), h.at([-30.0, 0.0]));
    assert!(
        h.app.all_selected().is_empty(),
        "no box selection while panning"
    );
    assert_ne!(h.app.view.center, center, "the view moved");
}

#[test]
fn single_keys_switch_tools_but_not_while_a_modifier_is_held() {
    let mut h = Harness::new();
    for (key, tool) in [
        (Key::R, Tool::Rect),
        (Key::E, Tool::Ellipse),
        (Key::P, Tool::Polyline),
        (Key::T, Tool::Text),
        (Key::V, Tool::Select),
    ] {
        h.key(key);
        assert_eq!(h.app.tool, tool, "{key:?}");
    }
    // Ctrl+R is rotate, Ctrl+V is paste: neither may change the tool.
    h.chord(Key::R, Modifiers::COMMAND);
    h.chord(Key::V, Modifiers::COMMAND);
    assert_eq!(h.app.tool, Tool::Select);
}

#[test]
fn switching_tools_by_key_cancels_a_polyline_in_progress() {
    let mut h = Harness::new();
    h.key(Key::P);
    h.click(h.at([-10.0, 0.0]));
    h.click(h.at([10.0, 0.0]));
    assert_eq!(h.app.pending.len(), 2);
    h.key(Key::R);
    assert!(h.app.pending.is_empty());
    assert!(
        h.app.project.objects.is_empty(),
        "the unfinished line is discarded, not committed"
    );
}

#[test]
fn tool_keys_are_ignored_while_typing_in_a_text_field() {
    let mut h = Harness::new();
    h.app.tool = Tool::Text;
    h.click(h.at([0.0, 0.0]));
    // Focus the hex box and type letters that are also tool keys.
    let id = egui::Id::unique(crate::panels::HEX_INPUT_ID);
    h.runner.ctx.memory_mut(|m| m.request_focus(id));
    h.frame(vec![]);
    h.frame(vec![Event::Key {
        key: Key::P,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert_eq!(
        h.app.tool,
        Tool::Select,
        "adding the text object switched to Select; P was typed, not a shortcut"
    );
}

// ---- persistence ----------------------------------------------------------------------

/// A harness whose app remembers things in its own scratch directory (never the user's).
fn persistent_harness(name: &str) -> (Harness, std::path::PathBuf) {
    let dir = crate::persist::scratch(name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = Harness::new();
    h.app.autosave_interval = 0.0;
    h.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    (h, dir)
}

fn autosave_exists(dir: &std::path::Path) -> bool {
    dir.join("autosave.stitched").exists()
}

#[test]
fn a_modified_project_is_autosaved_and_saving_clears_it() {
    let (mut h, dir) = persistent_harness("autosave-flow");
    h.frame(vec![]);
    assert!(!autosave_exists(&dir), "nothing to save yet");
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    assert!(autosave_exists(&dir), "the edit was autosaved");
    let saved = std::fs::read(dir.join("autosave.stitched")).unwrap();
    let saved = stitched_up_core::store::open(&saved).unwrap();
    assert_eq!(saved.project.objects.len(), 1);

    let file = dir.join("design.stitched");
    h.app.save_to(&file);
    assert!(
        !autosave_exists(&dir),
        "a real save makes the autosave obsolete"
    );
    assert!(h.app.recent.contains(&file));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn autosave_waits_for_its_interval() {
    let (mut h, dir) = persistent_harness("autosave-interval");
    h.app.autosave_interval = 1.0e9;
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    // The first autosave is also throttled, since the clock hasn't advanced a billion seconds.
    assert!(!autosave_exists(&dir));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nothing_is_written_without_a_store() {
    let mut h = Harness::new();
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    assert!(h.app.store.is_none() && h.app.recent.is_empty());
}

#[test]
fn a_crashed_session_is_offered_for_recovery() {
    let (mut h, dir) = persistent_harness("recover");
    let file = dir.join("work.stitched");
    h.app.save_to(&file);
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    assert!(autosave_exists(&dir));
    // "Crash": drop the first app without cleaning up, then start a second one on the same dir.
    drop(h);
    let mut h2 = Harness::new();
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    assert!(h2.app.recover.is_some(), "the leftover autosave is found");
    assert!(
        h2.app.project.objects.is_empty(),
        "not restored until the user says so"
    );
    h2.frame(vec![]); // the prompt draws without trouble

    h2.app.recover_accept();
    h2.frame(vec![]);
    assert_eq!(h2.app.project.objects.len(), 1);
    assert_eq!(
        h2.app.path.as_deref(),
        Some(file.as_path()),
        "remembers which file it was"
    );
    assert!(h2.app.modified, "still unsaved");
    assert!(h2.app.recover.is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_recovered_project_keeps_its_reference_files() {
    let (mut h, dir) = persistent_harness("recover-refs");
    add_picture_reference(&mut h, &tiny_png([0, 0, 255]));
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    assert!(autosave_exists(&dir));
    drop(h);
    let mut h2 = Harness::new();
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    h2.app.recover_accept();
    h2.frame(vec![]);
    assert_eq!(h2.app.project.references.len(), 1);
    let asset = h2.app.project.references[0].asset.clone();
    assert!(
        h2.app.assets.contains_key(&asset),
        "the picture came back too"
    );
    assert!(
        h2.app.ref_cache.images.contains_key(&asset),
        "and it is drawn"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn saving_after_removing_a_reference_keeps_its_file_for_undo() {
    let dir = crate::persist::scratch("ref-undo");
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = Harness::new();
    add_picture_reference(&mut h, b"pic");
    h.frame(vec![]);
    let removed = h.app.project.references.pop().unwrap();
    h.app.save_to(&dir.join("x.stitched"));
    // Undo could bring the reference back, so its file must still be at hand...
    assert!(h.app.assets.contains_key(&removed.asset));
    // ...while the saved file carries nothing of it.
    let saved = stitched_up_core::store::open(&std::fs::read(dir.join("x.stitched")).unwrap());
    assert!(saved.unwrap().assets.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discarding_the_recovery_deletes_it() {
    let (mut h, dir) = persistent_harness("recover-discard");
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    drop(h);
    let mut h2 = Harness::new();
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    assert!(h2.app.recover.is_some());
    h2.app.recover_discard();
    assert!(!autosave_exists(&dir));
    assert!(h2.app.project.objects.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn autosave_is_not_overwritten_while_the_recovery_prompt_is_open() {
    let (mut h, dir) = persistent_harness("recover-guard");
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.frame(vec![]);
    drop(h);
    let before = std::fs::read(dir.join("autosave.stitched")).unwrap();
    let mut h2 = Harness::new();
    h2.app.autosave_interval = 0.0;
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    h2.frame(vec![]);
    assert_eq!(
        std::fs::read(dir.join("autosave.stitched")).unwrap(),
        before
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn opening_from_the_recent_list_asks_about_unsaved_changes_first() {
    let (mut h, dir) = persistent_harness("recent-open");
    let (a, b) = (dir.join("a.stitched"), dir.join("b.stitched"));
    make_rect(&mut h, [-20.0, -10.0], [20.0, 10.0]);
    h.app.save_to(&a);
    h.app.new_project();
    h.app.save_to(&b); // an empty design in b
    assert_eq!(h.app.recent, vec![b.clone(), a.clone()]);

    // Unmodified: opens straight away.
    h.app.request_open_path(a.clone());
    assert_eq!(h.app.path.as_deref(), Some(a.as_path()));
    assert_eq!(h.app.project.objects.len(), 1);

    // Modified: asks first, and Cancel leaves everything alone.
    h.app.project.objects.clear();
    h.app.recompile();
    h.app.modified = true;
    h.app.request_open_path(b.clone());
    assert!(h.app.confirm.is_some());
    h.app.confirm_cancel();
    assert_eq!(h.app.path.as_deref(), Some(a.as_path()));
    // Don't save: now it opens b.
    h.app.request_open_path(b.clone());
    h.app.confirm_discard();
    assert_eq!(h.app.path.as_deref(), Some(b.as_path()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_recent_list_survives_a_restart() {
    let (mut h, dir) = persistent_harness("recent-restart");
    let file = dir.join("keep.stitched");
    h.app.save_to(&file);
    let mut h2 = Harness::new();
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    assert_eq!(h2.app.recent, vec![file]);
    let _ = std::fs::remove_dir_all(dir);
}

// ---- SVG import -----------------------------------------------------------------------

#[test]
fn importing_an_svg_adds_selected_objects_that_undo_as_one_step() {
    let dir = crate::persist::scratch("svg-import");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("art.svg");
    std::fs::write(
        &file,
        r##"<svg width="40mm" height="40mm" viewBox="0 0 40 40">
            <circle cx="20" cy="20" r="15" fill="#cc0000"/>
            <path d="M5 5 L35 35" stroke="#000" stroke-width="0.5" fill="none"/></svg>"##,
    )
    .unwrap();
    let mut h = Harness::new();
    h.frame(vec![]);
    let before = h.app.project.objects.len();
    h.app.pending_svg = Some(file.clone());
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), before + 2);
    assert_eq!(
        h.app.all_selected().len(),
        2,
        "the imported shapes are selected"
    );
    assert!(h.app.modified);
    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        h.app.project.objects.len(),
        before,
        "one undo removes the whole import"
    );

    // A bad file reports an error and changes nothing.
    std::fs::write(&file, "not svg").unwrap();
    h.app.pending_svg = Some(file.clone());
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), before);
    assert!(matches!(h.app.message, Some((_, true))));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- reordering the object list --------------------------------------------------------

fn three_rects(h: &mut Harness) {
    make_rect(h, [-40.0, -10.0], [-30.0, 0.0]);
    make_rect(h, [-10.0, -10.0], [0.0, 0.0]);
    make_rect(h, [20.0, -10.0], [30.0, 0.0]);
    h.frame(vec![]);
}

fn left_edges(app: &App) -> Vec<i32> {
    app.project
        .objects
        .iter()
        .map(|o| match o.geometry {
            Geometry::Rect { x, .. } => x.round() as i32,
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn dragging_a_list_row_reorders_objects_as_one_undo_step() {
    let mut h = Harness::new();
    three_rects(&mut h);
    assert_eq!(left_edges(&h.app), vec![-40, -10, 20]);
    assert_eq!(h.app.list_rows.len(), 3);
    let (first, last) = (h.app.list_rows[0], h.app.list_rows[2]);
    // Grab the first row and drop it below the last one.
    h.drag(
        first.center(),
        Pos2::new(last.center().x, last.bottom() + 4.0),
    );
    assert_eq!(
        left_edges(&h.app),
        vec![-10, 20, -40],
        "the first object is now sewn last"
    );
    assert_eq!(
        h.app.all_selected(),
        vec![2],
        "it stays selected at its new place"
    );
    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        left_edges(&h.app),
        vec![-40, -10, 20],
        "one undo restores the order"
    );
}

#[test]
fn a_plain_click_on_a_list_row_still_selects_and_dropping_in_place_changes_nothing() {
    let mut h = Harness::new();
    three_rects(&mut h);
    let mid = h.app.list_rows[1];
    h.click(mid.center());
    assert_eq!(h.app.all_selected(), vec![1]);
    let before = h.app.project.clone();
    h.drag(mid.center(), mid.center() + vec2(0.0, 2.0));
    assert_eq!(h.app.project, before);
    assert!(h.app.list_drag.is_none(), "the drag ended");
}

#[test]
fn dragging_a_selected_group_moves_all_of_it() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.click(h.app.list_rows[0].center());
    h.shift_click(h.app.list_rows[1].center());
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    let (grab, last) = (h.app.list_rows[0], h.app.list_rows[2]);
    h.drag(
        grab.center(),
        Pos2::new(last.center().x, last.bottom() + 4.0),
    );
    assert_eq!(left_edges(&h.app), vec![20, -40, -10]);
    assert_eq!(h.app.all_selected(), vec![1, 2]);
}

// ---- rulers, guides and the measure tool ----------------------------------------------

use stitched_up_core::model::GuideAxis;

/// A point on the top ruler, `dx` px from the canvas's left edge.
fn on_top_ruler(h: &Harness, dx: f32) -> Pos2 {
    h.app.canvas_rect.left_top() + vec2(dx, 8.0)
}

fn on_left_ruler(h: &Harness, dy: f32) -> Pos2 {
    h.app.canvas_rect.left_top() + vec2(8.0, dy)
}

#[test]
fn dragging_out_of_the_top_ruler_makes_a_horizontal_guide_in_one_undo_step() {
    let mut h = Harness::new();
    let target = h.at([0.0, 12.0]);
    h.drag(on_top_ruler(&h, 200.0), target);
    assert_eq!(h.app.project.guides.len(), 1);
    let g = h.app.project.guides[0];
    assert_eq!(g.axis, GuideAxis::Horizontal);
    assert!((g.mm - 12.0).abs() < 0.3, "guide at {} mm", g.mm);
    assert!(h.app.modified, "guides are part of the project");
    h.app.undo();
    h.frame(vec![]);
    assert!(h.app.project.guides.is_empty());
}

#[test]
fn the_left_ruler_makes_a_vertical_guide_and_guides_save_with_the_project() {
    let mut h = Harness::new();
    let target = h.at([-15.0, 0.0]);
    h.drag(on_left_ruler(&h, 200.0), target);
    let g = h.app.project.guides[0];
    assert_eq!(g.axis, GuideAxis::Vertical);
    assert!((g.mm + 15.0).abs() < 0.3);
    let json = h.app.project.to_json().unwrap();
    assert!(json.contains("\"vertical\""), "{json}");
}

#[test]
fn a_guide_can_be_moved_and_is_deleted_by_dropping_it_back_on_a_ruler() {
    let mut h = Harness::new();
    let target = h.at([0.0, 10.0]);
    h.drag(on_top_ruler(&h, 200.0), target);
    // Grab it on the canvas and move it down 10 mm.
    let (from, to) = (h.at([20.0, 10.0]), h.at([20.0, 20.0]));
    h.drag(from, to);
    assert_eq!(h.app.project.guides.len(), 1, "still one guide");
    assert!(
        (h.app.project.guides[0].mm - 20.0).abs() < 0.3,
        "{}",
        h.app.project.guides[0].mm
    );
    // Drag it back up onto the top ruler: it disappears.
    let (from, to) = (h.at([20.0, 20.0]), on_top_ruler(&h, 300.0));
    h.drag(from, to);
    assert!(h.app.project.guides.is_empty());
}

#[test]
fn a_stray_click_on_a_ruler_does_nothing() {
    let mut h = Harness::new();
    let before = h.app.project.clone();
    h.click(on_top_ruler(&h, 120.0));
    h.click(on_left_ruler(&h, 120.0));
    assert_eq!(h.app.project, before);
    assert!(h.app.project.guides.is_empty());
}

#[test]
fn snapping_pulls_drawn_shapes_to_a_guide() {
    let mut h = Harness::new();
    h.app.snap = true;
    let target = h.at([3.3, 0.0]);
    h.drag(on_left_ruler(&h, 200.0), target); // vertical guide at x ~ 3 (grid-rounded)
    let gx = h.app.project.guides[0].mm;
    // Draw a rect whose left edge starts a little to the side of the guide.
    let (a, b) = (h.at([gx + 0.4, -10.0]), h.at([gx + 20.0, 10.0]));
    h.key(Key::R);
    h.drag(a, b);
    let (x, ..) = rect_of(&h.app, 0);
    assert!(
        (x - gx).abs() < 1e-6,
        "left edge {x} should sit on the guide at {gx}"
    );
}

#[test]
fn rulers_can_be_hidden_and_then_the_edge_is_ordinary_canvas() {
    let mut h = Harness::new();
    h.app.show_rulers = false;
    h.frame(vec![]);
    let target = h.at([0.0, 12.0]);
    h.drag(on_top_ruler(&h, 200.0), target);
    assert!(h.app.project.guides.is_empty(), "no ruler, no guide");
}

#[test]
fn the_measure_tool_reports_distance_and_does_not_edit_the_project() {
    let mut h = Harness::new();
    let before = h.app.project.clone();
    h.key(Key::M);
    assert_eq!(h.app.tool, Tool::Measure);
    let (a, b) = (h.at([0.0, 0.0]), h.at([30.0, 40.0]));
    h.drag(a, b);
    let (p, q) = h.app.measure.expect("a measurement was made");
    let d = (q[0] - p[0]).hypot(q[1] - p[1]);
    assert!((d - 50.0).abs() < 0.2, "{d}");
    assert!(
        h.app.tool_hint().unwrap().contains("50."),
        "{:?}",
        h.app.tool_hint()
    );
    assert_eq!(h.app.project, before);
    assert!(!h.app.modified);
    // Leaving the tool clears the reading.
    h.key(Key::V);
    assert!(h.app.measure.is_none());
}

#[test]
fn a_click_with_the_measure_tool_leaves_nothing_behind() {
    let mut h = Harness::new();
    h.key(Key::M);
    h.click(h.at([5.0, 5.0]));
    assert!(h.app.measure.is_none());
}

// ---- align and distribute ---------------------------------------------------------------

#[test]
fn aligning_the_selection_uses_every_selected_object_and_nothing_else() {
    let mut h = Harness::new();
    three_rects(&mut h); // left edges -40, -10, 20; all 10 wide, y -10..0
    // Move the third one down so top-alignment has something to do.
    h.app.project.objects[2].geometry.translate(0.0, 30.0);
    h.app.select_set(vec![1, 2]);
    h.app.arrange_selected(crate::edit::Arrange::AlignTop);
    h.frame(vec![]);
    let tops: Vec<f64> = h
        .app
        .project
        .objects
        .iter()
        .map(|o| o.geometry.bounds().unwrap().0[1])
        .collect();
    assert!(
        (tops[1] - tops[2]).abs() < 1e-6,
        "the two selected objects line up"
    );
    assert!(
        (tops[0] + 10.0).abs() < 1e-3,
        "the unselected one is untouched"
    );
    // With a single object selected there is nothing to align to.
    h.app.select_set(vec![0]);
    let before = h.app.project.clone();
    h.app.arrange_selected(crate::edit::Arrange::AlignLeft);
    assert_eq!(h.app.project, before);
}

#[test]
fn aligning_to_the_hoop_works_for_a_single_object() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![1]);
    h.app
        .align_selected_to_hoop(crate::edit::Arrange::AlignRight);
    h.frame(vec![]);
    let (_, hi) = h.app.project.objects[1].geometry.bounds().unwrap();
    let (_, hoop_hi) = h.app.hoop_box();
    assert!((hi[0] - hoop_hi[0]).abs() < 1e-6);
}

#[test]
fn dragging_the_rotate_handle_turns_a_multi_selection_as_one_undo_step() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![0, 1, 2]);
    h.frame(vec![]);
    // The group box is x -40..30, y -10..0, so its pivot is (-5, -5) and the handle hangs
    // 26 px above the top edge's middle.
    let grab = h.at([-5.0, -10.0]) - vec2(0.0, 26.0);
    let to = h.at([25.0, -5.0]); // straight right of the pivot: a quarter turn clockwise
    h.drag(grab, to);
    let center_y = |app: &App, i: usize| {
        let (lo, hi) = app.project.objects[i].geometry.bounds().unwrap();
        (lo[1] + hi[1]) / 2.0
    };
    assert!(
        center_y(&h.app, 0) < -30.0 && center_y(&h.app, 2) > 15.0,
        "{} {}",
        center_y(&h.app, 0),
        center_y(&h.app, 2)
    );
    assert_eq!(h.app.project.objects.len(), 3);
    h.app.undo();
    h.frame(vec![]);
    assert_eq!(
        left_edges(&h.app),
        vec![-40, -10, 20],
        "one undo restores all"
    );
}

#[test]
fn two_open_lines_combine_into_a_two_rail_satin() {
    use stitched_up_core::model::Object;
    let mut h = Harness::new();
    let line = |pts: Vec<[f64; 2]>| Object {
        id: None,
        group: None,
        pull_mm: None,
        hidden: false,
        geometry: Geometry::Polyline {
            points: pts,
            closed: false,
        },
        stitch: stitched_up_core::model::StitchSpec::Running {
            length_mm: 2.5,
            centerline: false,
            style: Default::default(),
            motif: Default::default(),
            motif_mm: 5.0,
        },
        color: stitched_up_core::model::ColorSpec::Jef { jef: 1 },
    };
    h.app
        .project
        .objects
        .push(line(vec![[-20.0, -10.0], [20.0, -10.0]]));
    h.app
        .project
        .objects
        .push(line(vec![[-20.0, 10.0], [20.0, 10.0]]));
    h.frame(vec![]);
    h.app.select_set(vec![0, 1]);
    h.app.make_two_rail();
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 1);
    assert!(matches!(
        h.app.project.objects[0].geometry,
        Geometry::Rails { .. }
    ));
    assert!(matches!(
        h.app.project.objects[0].stitch,
        stitched_up_core::model::StitchSpec::Satin { .. }
    ));
    h.app.recompile(); // (this test edits between frames, which the frame's change check misses)
    assert!(h.app.preview.error.is_none() && h.app.preview.stats.is_some());
    // A single selection is refused and changes nothing.
    let before = h.app.project.clone();
    h.app.select_set(vec![0]);
    h.app.make_two_rail();
    assert_eq!(h.app.project, before);
}

// ---- the single-file container ------------------------------------------------------------

fn add_picture_reference(h: &mut Harness, bytes: &[u8]) {
    use stitched_up_core::model::{Reference, ReferenceKind};
    let asset = stitched_up_core::store::asset_name(bytes, "png");
    h.app.assets.insert(asset.clone(), bytes.to_vec());
    h.app.project.references.push(Reference {
        name: "photo".into(),
        kind: ReferenceKind::Image,
        asset,
        x_mm: 3.0,
        y_mm: -2.0,
        scale: 0.5,
        opacity: 0.4,
        visible: true,
        angle_deg: 0.0,
        crop: [0.0; 4],
    });
}

#[test]
fn every_project_saves_as_stitched_and_reopens_with_its_files() {
    let dir = crate::persist::scratch("container");
    std::fs::create_dir_all(&dir).unwrap();
    let mut h = Harness::new();
    make_rect(&mut h, [-10.0, -10.0], [10.0, 10.0]);
    // A hand-written .json project still opens...
    let plain = dir.join("plain.json");
    std::fs::write(&plain, h.app.project.to_json().unwrap()).unwrap();
    // ...and even a project with no files saves as a .stitched container.
    let simple = dir.join("simple.stitched");
    h.app.save_to(&simple);
    assert!(std::fs::read(&simple).unwrap().starts_with(b"PK"));

    add_picture_reference(&mut h, b"fake picture bytes");
    add_picture_reference(&mut h, b"unused later");
    let asked = dir.join("design.json");
    h.app.save_to(&asked);
    // Saving to a .json name (say, a project opened from one) writes .stitched beside it.
    let saved = dir.join("design.stitched");
    assert!(!asked.exists() && saved.exists());
    h.app.open_path(&plain);
    h.app.save(); // Ctrl+S on a project opened from .json
    assert_eq!(
        h.app.path.as_deref(),
        Some(dir.join("plain.stitched").as_path())
    );
    assert!(
        std::fs::read(&plain).unwrap().starts_with(b"{"),
        "the .json is left alone"
    );
    h.app.open_path(&saved);
    assert_eq!(h.app.path.as_deref(), Some(saved.as_path()));
    assert!(std::fs::read(&saved).unwrap().starts_with(b"PK"));

    let mut g = Harness::new();
    g.app.open_path(&saved);
    assert_eq!(g.app.project.references.len(), 2);
    assert_eq!(g.app.assets.len(), 2);
    assert_eq!(g.app.project.references[0].scale, 0.5);
    assert_eq!(g.app.project.objects.len(), 1);
    assert!(g.app.message.is_none() || !g.app.message.as_ref().unwrap().1);
    // Dropping a reference and saving again leaves its file out of the container.
    g.app.project.references.pop();
    g.app.save_to(&saved);
    let again = stitched_up_core::store::open(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(again.assets.len(), 1);
    // A plain .json project opens through the same path.
    let mut p = Harness::new();
    p.app.open_path(&plain);
    assert_eq!(p.app.project.objects.len(), 1);
    assert!(p.app.assets.is_empty());
    // And a damaged container is refused with a message, leaving the open project alone.
    let mut bytes = std::fs::read(&saved).unwrap();
    let cut = bytes.len() / 2;
    bytes.truncate(cut);
    let broken = dir.join("broken.stitched");
    std::fs::write(&broken, bytes).unwrap();
    p.app.open_path(&broken);
    assert!(matches!(&p.app.message, Some((_, true))));
    assert_eq!(p.app.project.objects.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- filled shapes on the canvas ---------------------------------------------------------

#[test]
fn concave_and_compound_fills_get_canvas_triangles_but_plain_rects_do_not() {
    use stitched_up_core::model::{ColorSpec, Object};
    let mut h = Harness::new();
    let obj = |geometry| Object {
        id: None,
        group: None,
        pull_mm: None,
        hidden: false,
        geometry,
        stitch: crate::edit::default_fill(),
        color: ColorSpec::Jef { jef: 1 },
    };
    h.app.project.objects = vec![
        obj(Geometry::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        }),
        obj(Geometry::Polyline {
            points: vec![
                [0.0, 0.0],
                [20.0, 0.0],
                [20.0, 5.0],
                [5.0, 5.0],
                [5.0, 20.0],
                [0.0, 20.0],
            ],
            closed: true,
        }),
        obj(Geometry::Compound {
            rings: vec![
                vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
                vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            ],
        }),
    ];
    h.app.recompile();
    let fills = &h.app.preview.fills;
    assert_eq!(fills.len(), 3);
    assert!(fills[0].is_none(), "rects use egui's own convex fill");
    assert!(fills[1].as_ref().is_some_and(|t| !t.is_empty()));
    assert!(fills[2].as_ref().is_some_and(|t| !t.is_empty()));
    // And the frame draws without trouble.
    h.frame(vec![]);
}

// ---- box selection ------------------------------------------------------------------------

impl Harness {
    fn drag_with(&mut self, modifiers: Modifiers, from: Pos2, to: Pos2) {
        self.runner.modifiers = modifiers;
        self.drag(from, to);
        self.runner.modifiers = Modifiers::NONE;
    }
}

#[test]
fn a_box_selects_what_it_touches_and_alt_only_what_it_fully_contains() {
    let mut h = Harness::new();
    two_rects(&mut h); // object 0 spans x -40..-20, object 1 spans x 20..40
    h.app.select_set(vec![]);
    // The box covers all of object 0 and just the edge of object 1.
    let (a, b) = (h.at([-50.0, -20.0]), h.at([25.0, 20.0]));
    h.drag(a, b);
    assert_eq!(
        h.app.all_selected(),
        vec![0, 1],
        "touching counts by default"
    );
    h.app.select_set(vec![]);
    h.drag_with(Modifiers::ALT, a, b);
    assert_eq!(
        h.app.all_selected(),
        vec![0],
        "Alt: only the one fully inside"
    );
    // A box that overlaps object 0 without containing it selects nothing under Alt.
    h.app.select_set(vec![]);
    h.drag_with(Modifiers::ALT, h.at([-50.0, 25.0]), h.at([-30.0, 5.0]));
    assert!(h.app.all_selected().is_empty());
    h.drag(h.at([-50.0, 25.0]), h.at([-30.0, 5.0]));
    assert_eq!(
        h.app.all_selected(),
        vec![0],
        "the same box selects it without Alt"
    );
}

#[test]
fn dragging_a_group_handle_resizes_every_member_as_one_undo_step() {
    let mut h = Harness::new();
    two_rects(&mut h); // x -40..-20 and 20..40, y -10..10: the group box is x -40..40
    h.chord(Key::A, Modifiers::COMMAND);
    // Drag the right edge handle from x=40 to x=80: the box grows from 80 to 120 wide (x1.5).
    h.drag(h.at([40.0, 0.0]), h.at([80.0, 0.0]));
    let (a, b) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    assert!(
        (a.0 + 40.0).abs() < 0.2 && (a.2 - 30.0).abs() < 0.3,
        "left rect {a:?}"
    );
    assert!(
        (b.0 - 50.0).abs() < 0.3 && (b.2 - 30.0).abs() < 0.3,
        "right rect {b:?}"
    );
    assert!(
        (a.3 - 20.0).abs() < 1e-3 && (b.3 - 20.0).abs() < 1e-3,
        "heights untouched: {a:?} {b:?}"
    );
    assert_eq!(h.app.all_selected(), vec![0, 1], "still a group");
    h.app.undo();
    h.frame(vec![]);
    let (a, b) = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    assert!(
        (a.2 - 20.0).abs() < 1e-3 && (b.0 - 20.0).abs() < 1e-3,
        "one undo restores both"
    );
}

// ---- snapping to other objects --------------------------------------------------------

#[test]
fn moving_an_object_snaps_its_edge_to_another_objects_edge() {
    let mut h = Harness::new();
    two_rects(&mut h); // A: x -40..-20, B: x 20..40, both y -10..10
    h.app.snap = true;
    h.click(h.at([30.0, 0.0])); // select B
    // Drag B left so its left edge lands 0.5 mm short of A's right edge (-20).
    h.drag(h.at([30.0, 0.0]), h.at([30.0 - 39.5, 0.0]));
    let (x, ..) = rect_of(&h.app, 1);
    assert!(
        (x + 20.0).abs() < 1e-3,
        "B's left edge {x} should sit on A's right edge at -20"
    );
    // With Alt held the same drag is free.
    h.runner.modifiers = Modifiers::ALT;
    h.drag(h.at([-10.0, 0.0]), h.at([-10.0 + 10.3, 0.0]));
    h.runner.modifiers = Modifiers::NONE;
    let (x, ..) = rect_of(&h.app, 1);
    assert!((x + 20.0 - 10.3).abs() < 0.05, "Alt bypasses snapping: {x}");
}

#[test]
fn centers_snap_too_and_a_finished_drag_leaves_no_snap_lines() {
    let mut h = Harness::new();
    make_rect(&mut h, [-30.0, -10.0], [-10.0, 10.0]); // center x = -20
    make_rect(&mut h, [20.0, 30.0], [30.0, 40.0]); // 10 wide, below and to the right
    h.app.snap = true;
    h.click(h.at([25.0, 35.0]));
    // Move the small one so its center is about 0.4 mm left of the big one's center line.
    // It is at center x 25: moving by -45.4 puts it at -20.4.
    h.drag(h.at([25.0, 35.0]), h.at([25.0 - 45.4, 35.0]));
    let (x, _, w, _) = rect_of(&h.app, 1);
    assert!((x + w / 2.0 + 20.0).abs() < 1e-3, "center {}", x + w / 2.0);
    assert!(h.app.snap_hits.is_empty() && h.app.snap_targets.is_empty());
}

#[test]
fn drawing_snaps_new_corners_to_existing_objects() {
    let mut h = Harness::new();
    make_rect(&mut h, [0.0, 0.0], [20.0, 20.0]);
    h.app.snap = true;
    h.key(Key::R);
    // Start 0.4 mm off the first rect's right edge (x = 20).
    h.drag(h.at([20.4, 30.0]), h.at([40.0, 50.0]));
    let (x, ..) = rect_of(&h.app, 1);
    assert!((x - 20.0).abs() < 1e-3, "new rect starts at {x}");
}

// ---- groups --------------------------------------------------------------------------------

fn groups_of(app: &App) -> Vec<Option<u32>> {
    app.project.objects.iter().map(|o| o.group).collect()
}

#[test]
fn ctrl_g_groups_the_selection_and_clicking_a_member_selects_them_all() {
    let mut h = Harness::new();
    three_rects(&mut h); // left edges -40, -10, 20
    h.app.select_set(vec![0, 2]);
    h.chord(Key::G, Modifiers::COMMAND);
    assert_eq!(groups_of(&h.app), vec![Some(1), None, Some(1)]);
    assert!(h.app.modified);
    // Clicking one member (or its list row) selects both; the middle one is not involved.
    h.click(h.at([-35.0, -5.0]));
    assert_eq!(h.app.all_selected(), vec![0, 2]);
    h.click(h.at([-5.0, -5.0]));
    assert_eq!(h.app.all_selected(), vec![1]);
    h.click(h.app.list_rows[2].center());
    assert_eq!(h.app.all_selected(), vec![0, 2]);
    // A box that touches one member picks up the whole group.
    h.app.select_set(vec![]);
    h.drag(h.at([-50.0, -20.0]), h.at([-35.0, -2.0]));
    assert_eq!(h.app.all_selected(), vec![0, 2]);
    // Grouping fewer than two objects does nothing.
    h.app.select_set(vec![1]);
    h.chord(Key::G, Modifiers::COMMAND);
    assert_eq!(groups_of(&h.app), vec![Some(1), None, Some(1)]);
}

#[test]
fn a_group_moves_together_and_shift_click_toggles_it_whole() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![0, 1]);
    h.chord(Key::G, Modifiers::COMMAND);
    h.click(h.at([25.0, -5.0])); // the loose third object
    assert_eq!(h.app.all_selected(), vec![2]);
    h.shift_click(h.at([-35.0, -5.0])); // adds the whole group
    assert_eq!(h.app.all_selected(), vec![0, 1, 2]);
    h.shift_click(h.at([-5.0, -5.0])); // removes the whole group again
    assert_eq!(h.app.all_selected(), vec![2]);
    // Dragging one member moves the other.
    let before = (rect_of(&h.app, 0).0, rect_of(&h.app, 1).0);
    h.drag(h.at([-35.0, -5.0]), h.at([-35.0, 15.0]));
    let after = (rect_of(&h.app, 0), rect_of(&h.app, 1));
    assert!(after.0.1 > 0.0, "the dragged member moved down");
    assert_eq!((after.0.0, after.1.0), before, "x unchanged, only y moved");
    assert!(after.1.1 > 0.0, "the other member moved too");
}

#[test]
fn ungrouping_frees_the_objects_and_survives_a_save() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![0, 1, 2]);
    h.chord(Key::G, Modifiers::COMMAND);
    let json = h.app.project.to_json().unwrap();
    assert!(
        json.contains("\"group\": 1") || json.contains("\"group\":1"),
        "{json}"
    );
    let back = stitched_up_core::Project::from_json(&json).unwrap();
    assert_eq!(
        back.objects.iter().filter(|o| o.group == Some(1)).count(),
        3
    );
    h.chord(Key::G, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(groups_of(&h.app), vec![None, None, None]);
    assert!(
        !h.app.project.to_json().unwrap().contains("\"group\":"),
        "no leftovers in the file"
    );
    h.click(h.at([-35.0, -5.0]));
    assert_eq!(
        h.app.all_selected(),
        vec![0],
        "now a lone click selects one object"
    );
}

#[test]
fn copies_of_a_group_form_a_new_group() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![0, 1]);
    h.chord(Key::G, Modifiers::COMMAND);
    h.chord(Key::C, Modifiers::COMMAND);
    h.chord(Key::V, Modifiers::COMMAND);
    // Original group 1 on objects 0 and 1; the pasted pair is a different group.
    let g = groups_of(&h.app);
    assert_eq!(g[0], Some(1));
    assert_eq!(g[1], Some(1));
    assert_eq!(g[2], None);
    assert!(g[3].is_some() && g[3] == g[4] && g[3] != Some(1), "{g:?}");
    assert_eq!(h.app.all_selected(), vec![3, 4]);
    // Duplicate works the same way.
    h.app.duplicate_selected();
    let g = groups_of(&h.app);
    assert!(g[5].is_some() && g[5] == g[6] && g[5] != g[3], "{g:?}");
}

#[test]
fn deleting_a_group_deletes_every_member() {
    let mut h = Harness::new();
    three_rects(&mut h);
    h.app.select_set(vec![0, 2]);
    h.chord(Key::G, Modifiers::COMMAND);
    h.click(h.at([-35.0, -5.0]));
    h.key(Key::Delete);
    assert_eq!(h.app.project.objects.len(), 1);
    assert_eq!(left_edges(&h.app), vec![-10]);
}

// ---- saving thread -----------------------------------------------------------------------

#[test]
fn new_projects_save_thread_by_default_but_old_files_keep_their_setting() {
    let h = Harness::new();
    assert!(
        h.app.project.settings.knockout,
        "a new design skips hidden fill"
    );
    assert!(h.app.project.settings.trim_jumps, "and trims long jumps");
    let old = stitched_up_core::Project::from_json(r#"{"objects":[]}"#).unwrap();
    assert!(
        !old.settings.knockout && !old.settings.trim_jumps,
        "a file that never mentioned them is unchanged"
    );
}

#[test]
fn a_new_shape_sews_cleanly_without_warnings() {
    let mut h = Harness::new();
    make_rect(&mut h, [-30.0, -20.0], [30.0, 20.0]);
    let obj = h.app.project.objects.last().unwrap();
    assert!(matches!(
        obj.stitch,
        StitchSpec::Fill { underlay: true, .. }
    ));
    assert!(
        h.app.preview.warnings.is_empty(),
        "{:?}",
        h.app.preview.warnings
    );
}

#[test]
fn drawing_a_shape_over_another_makes_the_lower_one_sew_less() {
    let mut h = Harness::new();
    make_rect(&mut h, [-30.0, -30.0], [30.0, 30.0]);
    let alone = h.app.preview.stats.as_ref().unwrap().stitches;
    make_rect(&mut h, [-10.0, -10.0], [10.0, 10.0]);
    let both = h.app.preview.stats.as_ref().unwrap().stitches;
    // The top square alone is about 1/9 of the area; with knockout the total is less than
    // simply adding it to the bottom one.
    let top_alone = {
        let mut g = Harness::new();
        make_rect(&mut g, [-10.0, -10.0], [10.0, 10.0]);
        g.app.preview.stats.as_ref().unwrap().stitches
    };
    assert!(
        both < alone + top_alone,
        "{both} should be under {alone} + {top_alone}"
    );
    h.app.project.settings.knockout = false;
    h.app.recompile();
    assert!(
        h.app.preview.stats.as_ref().unwrap().stitches > both,
        "off sews more"
    );
}

// ---- drag and drop, reference layers --------------------------------------------------------

fn tiny_png(color: [u8; 3]) -> Vec<u8> {
    let img = image::RgbImage::from_pixel(40, 20, image::Rgb(color));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn tiny_jef() -> Vec<u8> {
    use jef::Op;
    let design = jef::Design {
        threads: vec![5],
        ops: vec![
            Op::Stitch { x: 0, y: 0 },
            Op::Stitch { x: 200, y: 0 },
            Op::Stitch { x: 200, y: 200 },
        ],
    };
    jef::write(&design, &Default::default()).unwrap()
}

#[test]
fn dropped_files_open_import_or_become_reference_layers() {
    let dir = crate::persist::scratch("drop");
    std::fs::create_dir_all(&dir).unwrap();
    let svg = dir.join("a.svg");
    std::fs::write(&svg, r##"<svg width="20mm" height="20mm" viewBox="0 0 20 20"><rect width="10" height="10" fill="#ff0000"/></svg>"##).unwrap();
    let png = dir.join("p.png");
    std::fs::write(&png, tiny_png([200, 30, 30])).unwrap();
    let jef_file = dir.join("d.jef");
    std::fs::write(&jef_file, tiny_jef()).unwrap();
    let odd = dir.join("notes.txt");
    std::fs::write(&odd, "hi").unwrap();

    let mut h = Harness::new();
    h.runner.drop_files(vec![svg]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 1, "an SVG is imported");

    h.runner.drop_files(vec![png, jef_file]);
    h.frame(vec![]);
    assert_eq!(h.app.project.references.len(), 2);
    assert_eq!(h.app.assets.len(), 2);
    assert!(h.app.ref_cache.images.len() == 1 && h.app.ref_cache.jefs.len() == 1);
    // The picture was fitted inside the hoop.
    let r = &h.app.project.references[0];
    let (hw, _) = jef::Hoop::from(h.app.project.hoop).size_mm();
    assert!(40.0 * r.scale <= hw, "{}", r.scale);
    assert_eq!(
        h.app.project.objects.len(),
        1,
        "references are not design objects"
    );

    // They are drawn, behind the design, and a click on one doesn't select anything.
    let out = h.runner.frame(&mut h.app, vec![]);
    let _ = h.runner.paint(out);
    h.frame(vec![Event::PointerMoved(egui::pos2(600.0, 400.0))]);

    h.runner.drop_files(vec![odd]);
    h.frame(vec![]);
    assert!(matches!(&h.app.message, Some((_, true))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dropped_project_file_opens_it() {
    let dir = crate::persist::scratch("drop-open");
    std::fs::create_dir_all(&dir).unwrap();
    let mut src = Harness::new();
    make_rect(&mut src, [-5.0, -5.0], [5.0, 5.0]);
    let path = dir.join("one.stitched");
    src.app.save_to(&path);
    let mut h = Harness::new();
    h.runner.drop_files(vec![path]);
    h.frame(vec![]);
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reference_picture_pixels_show_on_the_canvas_and_hide_with_visibility() {
    let mut h = Harness::new();
    let bytes = tiny_png([0, 0, 255]);
    let asset = stitched_up_core::store::asset_name(&bytes, "png");
    h.app.assets.insert(asset.clone(), bytes);
    h.app
        .project
        .references
        .push(stitched_up_core::model::Reference {
            name: "blue".into(),
            kind: stitched_up_core::model::ReferenceKind::Image,
            asset,
            x_mm: 0.0,
            y_mm: 0.0,
            scale: 2.0,
            opacity: 1.0,
            visible: true,
            angle_deg: 0.0,
            crop: [0.0; 4],
        });
    h.app.show_center = false; // it would cover the pixel looked at
    h.frame(vec![]);
    let centre = |h: &mut Harness| {
        let out = h.runner.frame(&mut h.app, vec![]);
        let img = h.runner.paint(out);
        let c = h.app.canvas_rect.center();
        *img.get_pixel(c.x as u32, c.y as u32)
    };
    let p = centre(&mut h);
    assert!(p[2] > 200 && p[0] < 60, "{p:?}");
    h.app.project.references[0].visible = false;
    let p = centre(&mut h);
    assert!(!(p[2] > 200 && p[0] < 60), "{p:?}");
}

#[test]
fn an_adjusted_reference_moves_by_dragging_and_scales_by_a_corner() {
    let mut h = Harness::new();
    let bytes = tiny_png([0, 0, 255]); // 40 x 20 px
    let asset = stitched_up_core::store::asset_name(&bytes, "png");
    h.app.assets.insert(asset.clone(), bytes);
    h.app
        .project
        .references
        .push(stitched_up_core::model::Reference {
            name: "blue".into(),
            kind: stitched_up_core::model::ReferenceKind::Image,
            asset,
            x_mm: 0.0,
            y_mm: 0.0,
            scale: 1.0, // 40 x 20 mm
            opacity: 1.0,
            visible: true,
            angle_deg: 0.0,
            crop: [0.0; 4],
        });
    h.frame(vec![]);
    // Locked: a drag over it is an ordinary marquee and leaves it alone.
    h.drag(h.at([0.0, 0.0]), h.at([10.0, 5.0]));
    assert_eq!(h.app.project.references[0].x_mm, 0.0);

    h.app.ref_adjust = Some(0);
    h.frame(vec![]);
    h.drag(h.at([0.0, 0.0]), h.at([10.0, 5.0]));
    let r = &h.app.project.references[0];
    assert!(
        (r.x_mm - 10.0).abs() < 0.3 && (r.y_mm - 5.0).abs() < 0.3,
        "{r:?}"
    );
    assert!(h.app.ref_adjust.is_some(), "a drag doesn't end adjusting");

    // Its bottom-right corner is now at (30, 15); pulling it out to twice the distance from
    // the center doubles the size and keeps the center.
    let (lo, hi) = h.app.ref_box(0).unwrap();
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    h.drag(
        h.at(hi),
        h.at([c[0] + 2.0 * (hi[0] - c[0]), c[1] + 2.0 * (hi[1] - c[1])]),
    );
    let r = &h.app.project.references[0];
    assert!((r.scale - 2.0).abs() < 0.05, "{r:?}");
    let (lo2, hi2) = h.app.ref_box(0).unwrap();
    assert!(((lo2[0] + hi2[0]) / 2.0 - c[0]).abs() < 0.01);
    // One undo step per drag.
    h.app.undo();
    h.frame(vec![]);
    assert!((h.app.project.references[0].scale - 1.0).abs() < 1e-9);

    // A click elsewhere (or Esc) ends adjusting.
    let outside = h.at([0.0, -30.0]);
    assert!(h.app.canvas_rect.contains(outside));
    h.click(outside);
    assert!(h.app.ref_adjust.is_none());
    h.app.ref_adjust = Some(0);
    h.key(Key::Escape);
    assert!(h.app.ref_adjust.is_none());
}

#[test]
fn a_jef_reference_scales_about_its_middle() {
    let mut h = Harness::new();
    let bytes = tiny_jef(); // stitches from (0,0) to (20,20) mm
    let asset = stitched_up_core::store::asset_name(&bytes, "jef");
    h.app.assets.insert(asset.clone(), bytes);
    h.app
        .project
        .references
        .push(stitched_up_core::model::Reference {
            name: "d".into(),
            kind: stitched_up_core::model::ReferenceKind::Jef,
            asset,
            x_mm: 0.0,
            y_mm: 0.0,
            scale: 1.0,
            opacity: 1.0,
            visible: true,
            angle_deg: 0.0,
            crop: [0.0; 4],
        });
    h.frame(vec![]);
    let (lo, hi) = h.app.ref_box(0).unwrap();
    assert_eq!((lo, hi), ([0.0, 0.0], [20.0, 20.0]));
    h.app.scale_reference(0, 0.5);
    assert_eq!(h.app.ref_box(0).unwrap(), ([5.0, 5.0], [15.0, 15.0]));
}

#[test]
fn a_picture_reference_digitizes_into_selected_fill_objects() {
    let mut h = Harness::new();
    // A red block on a white 40 x 20 px picture, shown at 1 mm per pixel.
    let mut img = image::RgbImage::from_pixel(40, 20, image::Rgb([255, 255, 255]));
    for y in 5..15 {
        for x in 10..30 {
            img.put_pixel(x, y, image::Rgb([220, 30, 30]));
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let bytes = bytes.into_inner();
    let asset = stitched_up_core::store::asset_name(&bytes, "png");
    h.app.assets.insert(asset.clone(), bytes);
    h.app
        .project
        .references
        .push(stitched_up_core::model::Reference {
            name: "logo".into(),
            kind: stitched_up_core::model::ReferenceKind::Image,
            asset,
            x_mm: 5.0,
            y_mm: 0.0,
            scale: 1.0,
            opacity: 0.5,
            visible: true,
            angle_deg: 0.0,
            crop: [0.0; 4],
        });
    h.frame(vec![]);
    h.app.pending_digitize = Some(0);
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 1, "white was skipped");
    assert_eq!(h.app.all_selected(), vec![0]);
    // It sits where the red block is drawn: x 5-20+10 .. 5-20+30, y -10+5 .. -10+15.
    let (pts, _) = h.app.project.objects[0].geometry.to_points();
    let (minx, maxx) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (miny, maxy) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    assert!(
        (minx + 5.0).abs() < 0.6 && (maxx - 15.0).abs() < 0.6,
        "{minx} {maxx}"
    );
    assert!(
        (miny + 5.0).abs() < 0.6 && (maxy - 5.0).abs() < 0.6,
        "{miny} {maxy}"
    );
    assert!(
        h.app.preview.compiled.is_some(),
        "and it compiles to stitches"
    );
    // One undo removes them all.
    h.app.undo();
    h.frame(vec![]);
    assert!(h.app.project.objects.is_empty());
}

/// A new empty folder for a test's files.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("stitched-up-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn object_from(geometry: &str, stitch: &str) -> stitched_up_core::model::Object {
    let json = format!(
        r#"{{"version":1,"hoop":"110x110","objects":[{{"geometry":{geometry},"stitch":{stitch},"color":{{"jef":1}}}}]}}"#
    );
    let mut p = stitched_up_core::Project::from_json(&json).unwrap();
    p.objects.remove(0)
}

fn add_rect(h: &mut Harness, x: f64, y: f64) {
    let g = Geometry::Rect {
        x,
        y,
        width: 10.0,
        height: 10.0,
    };
    h.app.project.objects.push(crate::edit::new_object(g, 10));
}

#[test]
fn the_stitch_player_runs_pauses_and_stops_at_the_end() {
    let mut h = Harness::new();
    add_rect(&mut h, -5.0, -5.0);
    h.app.recompile();
    h.frame(vec![]);
    h.app.toggle_player();
    h.app.player.as_mut().unwrap().speed = 1.0;
    h.frame(vec![]);
    assert!(h.app.player.is_some(), "opens");
    let total = h.app.preview.stitch_count();
    assert!(total > 50);
    let p = h.app.player.as_mut().unwrap();
    assert!(p.playing, "and starts by itself");
    (p.at, p.playing) = (0.0, false);
    h.key(Key::Space);
    assert!(h.app.player.as_ref().unwrap().playing, "Space plays");
    for _ in 0..3 {
        h.frame(vec![]);
    }
    assert!(h.app.player.as_ref().unwrap().at > 0.0, "it moves on");
    h.key(Key::Space);
    assert!(!h.app.player.as_ref().unwrap().playing, "Space pauses");
    let p = h.app.player.as_mut().unwrap();
    (p.at, p.playing, p.speed) = (total as f64 - 1.0, true, 1e9);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    let p = h.app.player.as_ref().unwrap();
    assert!(!p.playing && p.at <= total as f64, "stops at the end");
    h.app.toggle_player();
    h.frame(vec![]);
    assert!(h.app.player.is_none());
}

#[test]
fn a_slow_design_compiles_in_the_background_and_catches_up() {
    let mut h = Harness::new();
    let mut c = crate::compiler::Compiler::default();
    let ctx = egui::Context::default();
    add_rect(&mut h, 0.0, 0.0);
    let mut last = h.app.project.clone();
    for k in 0..5 {
        last.objects[0].geometry = Geometry::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0 + f64::from(k),
            height: 10.0,
        };
        c.request(&last, &ctx);
    }
    assert!(c.busy());
    let start = std::time::Instant::now();
    let mut got = None;
    while c.busy() && start.elapsed().as_secs() < 20 {
        if let Some(o) = c.poll() {
            got = Some(o);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let stats = got
        .expect("a result")
        .result
        .expect("it compiles")
        .unwrap()
        .0
        .stats;
    assert!(
        (stats.width_mm - 14.0).abs() < 0.3,
        "the newest version wins: {}",
        stats.width_mm
    );
}

#[test]
fn the_curve_tool_draws_a_curve_whose_nodes_and_handles_drag() {
    let mut h = Harness::new();
    h.app.snap = false;
    h.key(Key::C);
    assert_eq!(h.app.tool, Tool::Curve);
    for p in [[-30.0, 0.0], [0.0, 15.0], [30.0, 0.0]] {
        h.click(h.at(p));
    }
    h.key(Key::Enter);
    let curve = |h: &Harness| match &h.app.project.objects[0].geometry {
        Geometry::Curve { paths } => paths[0].clone(),
        g => panic!("{g:?}"),
    };
    let before = curve(&h);
    assert_eq!(before.nodes.len(), 3);
    assert!(matches!(
        h.app.project.objects[0].stitch,
        StitchSpec::Running { .. }
    ));

    // Moving the middle node takes its handles along.
    h.drag(h.at(before.nodes[1].at), h.at([5.0, 25.0]));
    let moved = curve(&h);
    let d = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    assert!((moved.nodes[1].at[1] - 25.0).abs() < 0.5);
    let (a, b) = (
        d(before.nodes[1].handle_out.unwrap(), before.nodes[1].at),
        d(moved.nodes[1].handle_out.unwrap(), moved.nodes[1].at),
    );
    assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);

    // Turning one handle turns the other, so the line stays smooth.
    let out = moved.nodes[1].handle_out.unwrap();
    h.drag(h.at(out), h.at([out[0], out[1] + 10.0]));
    let n = curve(&h).nodes[1];
    let (u, v) = (
        d(n.handle_out.unwrap(), n.at),
        d(n.handle_in.unwrap(), n.at),
    );
    assert!(u[1] > 5.0, "{n:?}");
    let cross = (u[0] * v[1] - u[1] * v[0]) / (u[0].hypot(u[1]) * v[0].hypot(v[1]));
    assert!(cross.abs() < 1e-6 && v[1] < 0.0);
    assert!(h.app.preview.compiled.is_some());
}

#[test]
fn adding_a_node_keeps_a_curves_shape() {
    let mut g = Geometry::Ellipse {
        cx: 0.0,
        cy: 0.0,
        rx: 20.0,
        ry: 10.0,
    }
    .to_curve()
    .unwrap();
    let Geometry::Curve { paths } = &mut g else {
        unreachable!()
    };
    let on = stitched_up_core::model::cubic(paths[0].segment(0).0, 0.5);
    assert!(crate::edit::insert_node(paths, on, 0.5));
    assert_eq!(paths[0].nodes.len(), 5);
    assert!(
        paths[0].flatten().iter().all(|p| {
            let r = (p[0] / 20.0).hypot(p[1] / 10.0);
            (r - 1.0).abs() < 0.002
        }),
        "still the ellipse"
    );
    assert!(!crate::edit::insert_node(paths, [100.0, 100.0], 0.5));
    crate::edit::remove_node(paths, 1);
    assert_eq!(paths[0].nodes.len(), 4);
}

#[test]
fn shapes_convert_to_curves_and_back() {
    let mut h = Harness::new();
    add_rect(&mut h, 0.0, 0.0);
    h.frame(vec![]);
    h.app.select_only(Some(0));
    h.app.convert_selected(true);
    h.frame(vec![]);
    assert!(matches!(
        h.app.project.objects[0].geometry,
        Geometry::Curve { .. }
    ));
    h.app.convert_selected(false);
    h.frame(vec![]);
    match &h.app.project.objects[0].geometry {
        Geometry::Polyline { points, closed } => assert!(*closed && points.len() == 4),
        g => panic!("{g:?}"),
    }
}

#[test]
fn groups_nest_and_a_member_can_be_edited_inside_one() {
    let mut h = Harness::new();
    for x in [-40.0, -20.0, 0.0, 20.0] {
        add_rect(&mut h, x, 0.0);
    }
    h.frame(vec![]);
    let select = |h: &mut Harness, which: &[usize]| {
        h.app.select_only(Some(which[0]));
        for &i in &which[1..] {
            if !h.app.all_selected().contains(&i) {
                h.app.toggle_selected(i);
            }
        }
    };
    select(&mut h, &[0, 1]);
    h.app.group_selected();
    h.frame(vec![]);
    select(&mut h, &[0, 2]);
    h.app.group_selected();
    h.frame(vec![]);
    let middle = |x: f64| [x + 5.0, 5.0];

    // A click takes the outermost group; a double-click goes in one level at a time.
    h.click(h.at([45.0, 45.0]));
    h.click(h.at(middle(-40.0)));
    assert_eq!(h.app.all_selected(), vec![0, 1, 2]);
    assert!(h.app.enter_group(0));
    assert_eq!(h.app.all_selected(), vec![0, 1], "the inner group");
    assert!(h.app.enter_group(0));
    assert_eq!(h.app.all_selected(), vec![0], "one member");
    assert!(!h.app.enter_group(0), "nothing further in");

    // Moving it leaves the others alone.
    let others = h.app.project.objects[1].clone();
    h.drag(h.at(middle(-40.0)), h.at([-35.0, 20.0]));
    assert!(rect_of(&h.app, 0).1 > 10.0);
    assert_eq!(h.app.project.objects[1], others);

    // Esc steps back out, level by level.
    h.key(Key::Escape);
    assert_eq!(h.app.all_selected(), vec![0, 1]);
    h.key(Key::Escape);
    assert_eq!(h.app.all_selected(), vec![0, 1, 2]);
    assert_eq!(h.app.entered_group, None);

    // The nesting is saved, and ungrouping takes off only the outer layer.
    let json = h.app.project.to_json().unwrap();
    let back = stitched_up_core::Project::from_json(&json).unwrap();
    assert_eq!(back.group_parents, h.app.project.group_parents);
    h.app.ungroup_selected();
    h.frame(vec![]);
    let p = &h.app.project;
    assert_eq!(p.objects[2].group, None);
    assert!(p.objects[0].group.is_some() && p.objects[0].group == p.objects[1].group);
    assert!(p.group_parents.is_empty());
}

#[test]
fn copies_of_nested_groups_are_separate() {
    let mut h = Harness::new();
    for x in [-40.0, -20.0, 0.0] {
        add_rect(&mut h, x, 0.0);
    }
    crate::edit::group(&mut h.app.project, &[0, 1], None);
    crate::edit::group(&mut h.app.project, &[0, 1, 2], None);
    h.frame(vec![]);
    h.app.select_only(Some(0));
    h.app.duplicate_selected();
    h.frame(vec![]);
    let p = &h.app.project;
    assert_eq!(p.objects.len(), 6);
    let chains: Vec<Vec<u32>> = (0..6).map(|i| crate::edit::group_chain(p, i)).collect();
    let depth: Vec<usize> = chains.iter().map(Vec::len).collect();
    let mut sorted = depth.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![1, 1, 2, 2, 2, 2]);
    let mut outer: Vec<u32> = chains.iter().map(|c| c[c.len() - 1]).collect();
    outer.sort_unstable();
    outer.dedup();
    assert_eq!(outer.len(), 2, "the original and the copy");
}

#[test]
fn a_font_file_travels_inside_the_project() {
    let dir = scratch("font");
    let font = dir.join("My Font.ttf");
    std::fs::write(
        &font,
        include_bytes!("../../core/assets/fonts/DejaVuSans.ttf"),
    )
    .unwrap();
    let mut h = Harness::new();
    let text = r#"{"type":"text","text":"Hi","x":0,"y":0,"height_mm":12}"#;
    h.app
        .project
        .objects
        .push(object_from(text, r#"{"type":"fill"}"#));
    h.app.use_font_file(0, &font);
    h.frame(vec![]);
    let Geometry::Text {
        font_file: Some(name),
        ..
    } = h.app.project.objects[0].geometry.clone()
    else {
        panic!()
    };
    assert!(h.app.assets.contains_key(&name), "{name}");
    let file = dir.join("p.stitched");
    h.app.save_to(&file);
    std::fs::remove_file(&font).unwrap();
    let c = stitched_up_core::store::open(&std::fs::read(&file).unwrap()).unwrap();
    assert!(c.assets.contains_key(&name));
    assert!(
        stitched_up_core::compile(&c.project)
            .unwrap()
            .stats
            .stitches
            > 20
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_reference_turns_by_its_handle_and_crops() {
    let mut h = Harness::new();
    h.app.snap = false;
    add_picture_reference(&mut h, &tiny_png([0, 0, 255]));
    {
        let r = &mut h.app.project.references[0];
        (r.x_mm, r.y_mm, r.scale) = (0.0, 0.0, 1.0); // 40 x 20 mm
    }
    h.app.ref_adjust = Some(0);
    h.frame(vec![]);
    // The round handle is above the middle of the top edge; take it a quarter turn clockwise.
    let top = h.at([0.0, -10.0]);
    h.drag(egui::pos2(top.x, top.y - 24.0), h.at([30.0, 0.0]));
    let r = &h.app.project.references[0];
    assert!((r.angle_deg - 90.0).abs() < 1.5, "{r:?}");
    let (lo, hi) = h.app.ref_box(0).unwrap();
    assert!((hi[0] - lo[0] - 20.0).abs() < 1.5 && (hi[1] - lo[1] - 40.0).abs() < 1.5);
    assert!((lo[0] + hi[0]).abs() < 1e-6, "still centered");

    let r = &mut h.app.project.references[0];
    r.angle_deg = 0.0;
    r.crop = [0.5, 0.0, 0.0, 0.25];
    h.frame(vec![]);
    let (lo, hi) = h.app.ref_box(0).unwrap();
    assert!((lo[0] - 0.0).abs() < 1e-6 && (hi[0] - 20.0).abs() < 1e-6);
    assert!((lo[1] + 10.0).abs() < 1e-6 && (hi[1] - 5.0).abs() < 1e-6);
    // The cropped half isn't drawn.
    let out = h.runner.frame(&mut h.app, vec![]);
    let img = h.runner.paint(out);
    let blue = |p: Pos2| {
        let c = img.get_pixel(p.x as u32, p.y as u32);
        c[2] > c[0].saturating_add(30)
    };
    assert!(blue(h.at([11.0, -3.0])) && !blue(h.at([-11.0, -3.0])));
}

/// A 40 x 20 px picture, red on the left half and blue on the right, as a reference 40 x 20 mm
/// centered on the origin.
fn add_two_color_reference(h: &mut Harness) {
    let img = image::RgbImage::from_fn(40, 20, |x, _| {
        image::Rgb(if x < 20 { [220, 20, 20] } else { [20, 40, 210] })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    add_picture_reference(h, &out.into_inner());
    let r = &mut h.app.project.references[0];
    (r.x_mm, r.y_mm, r.scale) = (0.0, 0.0, 1.0);
}

#[test]
fn a_picture_reference_crops_by_dragging_its_edges() {
    let mut h = Harness::new();
    h.app.snap = false;
    add_two_color_reference(&mut h);
    h.app.ref_adjust = Some(0);
    h.frame(vec![]);
    // The left edge's handle is at its middle; pull it a quarter of the way in.
    h.drag(h.at([-20.0, 0.0]), h.at([-10.0, 0.0]));
    let r = &h.app.project.references[0];
    assert!((r.crop[0] - 0.25).abs() < 0.02, "{:?}", r.crop);
    assert_eq!(
        (r.x_mm, r.scale),
        (0.0, 1.0),
        "cropping doesn't move or size it"
    );
    let (lo, _) = h.app.ref_box(0).unwrap();
    assert!((lo[0] + 10.0).abs() < 0.5, "{lo:?}");
    // The bottom edge can't pass the top: something always shows.
    h.drag(h.at([5.0, 10.0]), h.at([5.0, -30.0]));
    let c = h.app.project.references[0].crop;
    assert!(c[3] > 0.9 && c[1] + c[3] <= 0.95 + 1e-9, "{c:?}");
    h.app.undo();
    h.frame(vec![]);
    assert!(
        h.app.project.references[0].crop[3] < 1e-9,
        "one undo step per drag"
    );

    // Turned a quarter clockwise, the picture's left edge is at the top.
    let r = &mut h.app.project.references[0];
    (r.angle_deg, r.crop) = (90.0, [0.0; 4]);
    h.frame(vec![]);
    h.drag(h.at([0.0, -20.0]), h.at([0.0, -10.0]));
    let c = h.app.project.references[0].crop;
    assert!((c[0] - 0.25).abs() < 0.02, "{c:?}");
}

#[test]
fn a_color_is_picked_from_a_picture_reference() {
    let mut h = Harness::new();
    add_two_color_reference(&mut h);
    h.frame(vec![]);
    let (red, blue) = (
        jef::palette::nearest([220, 20, 20]),
        jef::palette::nearest([20, 40, 210]),
    );
    // With nothing selected it sets the color for new shapes, and the mode ends.
    h.app.picking_color = true;
    h.frame(vec![]);
    assert!(h.app.tool_hint().unwrap().contains("pick"));
    h.click(h.at([10.0, 0.0]));
    assert_eq!(h.app.color, blue);
    assert!(!h.app.picking_color);
    // With an object selected it recolors that, and the click doesn't change the selection.
    make_rect(&mut h, [30.0, 30.0], [40.0, 40.0]);
    let i = h.app.project.objects.len() - 1;
    h.app.select_set(vec![i]);
    h.app.picking_color = true;
    h.frame(vec![]);
    h.click(h.at([-10.0, 0.0]));
    assert_eq!(h.app.project.objects[i].color.resolve().ok(), Some(red));
    assert_eq!(h.app.selected, Some(i));
    // A click off the picture picks nothing; Esc leaves the mode.
    h.app.picking_color = true;
    h.frame(vec![]);
    h.click(h.at([0.0, -40.0]));
    assert_eq!(h.app.project.objects[i].color.resolve().ok(), Some(red));
    h.app.picking_color = true;
    h.key(Key::Escape);
    assert!(!h.app.picking_color);
}

#[test]
fn a_giga_hoop_design_exports_as_two_numbered_files() {
    let dir = scratch("giga");
    let mut h = Harness::new();
    h.app.project.hoop = stitched_up_core::model::HoopSpec::H230x200;
    add_rect(&mut h, -80.0, 0.0);
    add_rect(&mut h, 80.0, 0.0);
    h.app.recompile();
    h.frame(vec![]);
    h.app.export_to(&dir.join("big.jef"));
    for name in ["big_1.jef", "big_2.jef"] {
        let file = jef::read(&std::fs::read(dir.join(name)).unwrap()).unwrap();
        assert_eq!(file.hoop(), Some(jef::Hoop::H140x200));
    }
    assert!(!dir.join("big.jef").exists());
}

#[test]
fn designs_export_by_file_extension() {
    let dir = scratch("export");
    let mut h = Harness::new();
    add_rect(&mut h, 0.0, 0.0);
    h.app.recompile();
    h.frame(vec![]);
    for (name, start) in [("a.dst", "LA:"), ("a.pes", "#PES0001")] {
        let path = dir.join(name);
        h.app.export_to(&path);
        assert!(std::fs::read(&path).unwrap().starts_with(start.as_bytes()));
    }
    h.app.export_to(&dir.join("a.jef"));
    assert!(jef::read(&std::fs::read(dir.join("a.jef")).unwrap()).is_ok());
    h.app.export_to(&dir.join("a.txt"));
    assert!(!dir.join("a.txt").exists());

    let chart = dir.join("Mine.csv");
    std::fs::write(&chart, "1147,Poppy,#ff0000\n").unwrap();
    h.app.load_chart(&chart);
    h.frame(vec![]);
    assert_eq!(h.app.project.thread_chart.as_ref().unwrap().name, "Mine");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_stitch_style_shows_in_the_inspector_and_compiles() {
    let mut h = Harness::new();
    for (k, stitch) in [
        r#"{"type":"running","style":"bean"}"#,
        r#"{"type":"running","style":"chain"}"#,
        r#"{"type":"running","style":"motif","motif":"leaf"}"#,
        r#"{"type":"fill","style":"spiral"}"#,
        r#"{"type":"fill","style":"motif","motif":"star"}"#,
        r#"{"type":"fill","density_end_mm":1.2,"inset_mm":0.5}"#,
        r#"{"type":"cross","angle_deg":45,"partial":true}"#,
        r#"{"type":"applique","tack":"zigzag","offset_mm":0.5}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let shape = format!(r#"{{"type":"rect","x":-5,"y":{k},"width":10,"height":10}}"#);
        h.app.project.objects = vec![object_from(&shape, stitch)];
        h.app.recompile();
        h.app.select_only(Some(0));
        h.frame(vec![]);
        h.frame(vec![]);
        let stats = h.app.preview.stats.as_ref();
        assert!(stats.is_some_and(|s| s.stitches > 10), "{stitch}");
        assert!(h.app.preview.error.is_none(), "{stitch}");
    }
}

// ---- ready-made shapes, combining, rotating, hiding ----------------------------------

fn add_box(h: &mut Harness, x: f64, y: f64, w: f64, ht: f64) {
    h.app.add_object(Geometry::Rect {
        x,
        y,
        width: w,
        height: ht,
    });
    h.app.recompile(); // edits made outside a frame aren't noticed
    h.frame(vec![]);
}

#[test]
fn every_ready_made_shape_is_drawn_by_dragging_and_fills_its_box() {
    for (kind, name) in crate::edit::ShapeKind::ALL {
        let mut h = Harness::new();
        h.app.tool = Tool::Shape(kind);
        let (a, b) = (h.at([-20.0, -15.0]), h.at([20.0, 25.0]));
        h.drag(a, b);
        assert_eq!(h.app.project.objects.len(), 1, "{name}");
        let o = &h.app.project.objects[0];
        assert_eq!(o.id.as_deref(), Some(name));
        let (lo, hi) = o.geometry.bounds().unwrap();
        for (got, want) in [(lo[0], -20.0), (lo[1], -15.0), (hi[0], 20.0), (hi[1], 25.0)] {
            assert!((got - want).abs() < 0.4, "{name}: {lo:?} {hi:?}");
        }
        assert_eq!(h.app.tool, Tool::Select);
        assert!(h.app.preview.stitch_count() > 100, "{name} sews");
        assert!(h.app.preview.error.is_none());
    }
}

#[test]
fn joining_a_circle_and_a_rectangle_makes_an_arch() {
    let mut h = Harness::new();
    h.app.add_object(Geometry::Ellipse {
        cx: 0.0,
        cy: 0.0,
        rx: 10.0,
        ry: 10.0,
    });
    add_box(&mut h, -10.0, 0.0, 20.0, 20.0);
    h.app.select_all();
    h.app.merge_selected(stitched_up_core::Combine::Either);
    h.frame(vec![]);
    assert_eq!(h.app.project.objects.len(), 1);
    let g = &h.app.project.objects[0].geometry;
    let (lo, hi) = g.bounds().unwrap();
    assert!((lo[1] + 10.0).abs() < 0.1 && (hi[1] - 20.0).abs() < 0.1);
    let (pts, closed) = g.to_points();
    assert!(closed);
    assert!(crate::edit::point_in_polygon([0.0, -9.0], &pts));
    assert!(crate::edit::point_in_polygon([9.0, 19.0], &pts));
    assert!(!crate::edit::point_in_polygon([9.0, -9.0], &pts));
}

#[test]
fn cutting_out_and_overlapping_use_the_bottom_shape_and_lines_are_refused() {
    use stitched_up_core::Combine;
    let setup = || {
        let mut h = Harness::new();
        h.app.color = 5;
        add_box(&mut h, -10.0, -10.0, 20.0, 20.0);
        h.app.color = 9;
        add_box(&mut h, -4.0, -4.0, 8.0, 8.0);
        h.app.select_all();
        h
    };
    let mut h = setup();
    h.app.merge_selected(Combine::Without);
    let o = &h.app.project.objects[0];
    assert_eq!(o.geometry.rings().len(), 2, "a hole");
    assert_eq!(o.color.resolve().unwrap(), 5);

    let mut h = setup();
    h.app.merge_selected(Combine::Both);
    let (lo, hi) = h.app.project.objects[0].geometry.bounds().unwrap();
    assert!((hi[0] - lo[0] - 8.0).abs() < 0.01);

    let mut h = setup();
    h.app.add_object(Geometry::Polyline {
        points: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 5.0]],
        closed: false,
    });
    h.app.select_all();
    let before = h.app.project.clone();
    h.app.merge_selected(Combine::Either);
    assert_eq!(h.app.project, before);
    assert!(h.app.message.as_ref().unwrap().1, "says why");
}

#[test]
fn one_object_has_a_rotate_handle() {
    let mut h = Harness::new();
    add_box(&mut h, -20.0, -5.0, 40.0, 10.0);
    let from = h.app.rotate_handle_screen(h.app.canvas_rect).unwrap();
    let to = h.at([30.0, 0.0]);
    h.drag(from, to);
    let (lo, hi) = h.app.project.objects[0].geometry.bounds().unwrap();
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    assert!(
        (size[0] - 10.0).abs() < 1.5 && (size[1] - 40.0).abs() < 1.0,
        "a quarter turn: {size:?}"
    );
}

#[test]
fn a_star_is_stretched_by_the_corners_outside_it() {
    let mut h = Harness::new();
    let star = crate::edit::shape(crate::edit::ShapeKind::Star, [-10.0, -10.0], [10.0, 10.0]);
    h.app.add_object(star);
    h.frame(vec![]);
    let handles = h.app.scale_handles(h.app.canvas_rect);
    let (_, from, _) = handles[2]; // bottom right
    let zoom = h.app.view.zoom as f32;
    h.drag(from, from + eframe::egui::vec2(10.0 * zoom, 20.0 * zoom));
    let (lo, hi) = h.app.project.objects[0].geometry.bounds().unwrap();
    for (got, want) in [(lo[0], -10.0), (lo[1], -10.0), (hi[0], 20.0), (hi[1], 30.0)] {
        assert!((got - want).abs() < 0.3, "{lo:?} {hi:?}");
    }
}

#[test]
fn the_eye_in_the_list_hides_an_object_from_the_canvas_and_the_stitches() {
    let mut h = Harness::new();
    add_box(&mut h, -20.0, -20.0, 15.0, 15.0);
    add_box(&mut h, 5.0, 5.0, 15.0, 15.0);
    h.frame(vec![]);
    let all = h.app.preview.stitch_count();
    let eye = h.app.list_eyes[0].center();
    h.click(eye);
    assert!(h.app.project.objects[0].hidden && !h.app.project.objects[1].hidden);
    assert!(h.app.preview.stitch_count() < all);
    assert!(
        h.app.preview.warnings.iter().any(|w| w.contains("hidden")),
        "{:?}",
        h.app.preview.warnings
    );
    // It can't be clicked on the canvas or selected with everything else.
    let inside = h.at([-12.0, -12.0]);
    h.click(inside);
    assert!(h.app.all_selected().is_empty());
    h.app.select_all();
    assert_eq!(h.app.all_selected(), vec![1]);
    let eye = h.app.list_eyes[0].center();
    h.click(eye);
    assert!(!h.app.project.objects[0].hidden);
    assert_eq!(h.app.preview.stitch_count(), all);
}

#[test]
fn the_center_mark_shows_over_a_design() {
    let mut h = Harness::new();
    add_box(&mut h, -20.0, -20.0, 40.0, 40.0);
    h.app.select_only(None);
    let o = h.at([0.0, 0.0]);
    let mut look = |on: bool| {
        h.app.show_center = on;
        let out = h.runner.frame(&mut h.app, vec![]);
        let img = h.runner.paint(out);
        let p = img.get_pixel(o.x as u32 + 11, o.y as u32);
        [p[0], p[1], p[2]]
    };
    let (with, without) = (look(true), look(false));
    assert_ne!(with, without);
    assert!(with[2] > 100 && with[1] < 60, "{with:?}");
}

#[test]
fn installed_fonts_are_listed_by_their_own_names() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/assets");
    let found = crate::fonts::scan(&[dir]);
    let names: Vec<&str> = found.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(found.len(), 10, "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("Pacifico")), "{names:?}");
}

/// Releases for the updater tests: no network.
struct FakeReleases {
    versions: Vec<&'static str>,
    install: Result<(), &'static str>,
    installed: std::sync::Mutex<Vec<String>>,
}

impl crate::update::Source for FakeReleases {
    fn versions(&self) -> Result<Vec<String>, String> {
        Ok(self.versions.iter().map(|s| s.to_string()).collect())
    }
    fn install(&self, version: &semver::Version) -> Result<(), String> {
        self.installed.lock().unwrap().push(version.to_string());
        self.install.map_err(String::from)
    }
}

fn fake_updater(
    versions: Vec<&'static str>,
    install: Result<(), &'static str>,
) -> (crate::update::Updater, std::sync::Arc<FakeReleases>) {
    let source = std::sync::Arc::new(FakeReleases {
        versions,
        install,
        installed: Default::default(),
    });
    (crate::update::Updater::new(source.clone(), false), source)
}

#[test]
fn a_newer_release_is_offered_installed_and_ready_to_restart() {
    use crate::update::Status;
    let mut h = Harness::new();
    let (updater, source) = fake_updater(vec!["0.0.1", "99.0.0-beta", "98.1.0"], Ok(()));
    h.app.updater = updater;
    h.app.updater.check(false);
    assert_eq!(
        h.app.updater.status(),
        Status::Available(semver::Version::new(98, 1, 0))
    );
    assert!(
        h.app.updater.wants_dialog(),
        "even an automatic check offers a new version"
    );
    h.frame(vec![]);
    h.app.updater.install();
    assert_eq!(
        *source.installed.lock().unwrap(),
        vec!["98.1.0".to_string()]
    );
    assert_eq!(
        h.app.updater.status(),
        Status::Installed(semver::Version::new(98, 1, 0))
    );
    h.frame(vec![]);
    // Closing the dialog keeps it closed, and the program is left as it is.
    h.app.updater.dismissed = true;
    assert!(!h.app.updater.wants_dialog());
}

#[test]
fn an_automatic_check_says_nothing_when_up_to_date_but_a_manual_one_does() {
    use crate::update::Status;
    let mut h = Harness::new();
    let (updater, _) = fake_updater(vec!["0.0.1"], Ok(()));
    h.app.updater = updater;
    h.app.updater.check(false);
    assert_eq!(h.app.updater.status(), Status::UpToDate);
    assert!(!h.app.updater.wants_dialog());
    h.app.updater.check(true);
    assert!(h.app.updater.wants_dialog());
    h.frame(vec![]);
}

#[test]
fn a_failed_install_is_reported_not_swallowed() {
    use crate::update::Status;
    let mut h = Harness::new();
    let (updater, _) = fake_updater(
        vec!["98.0.0"],
        Err("The update was not installed: no access"),
    );
    h.app.updater = updater;
    h.app.updater.check(true);
    h.app.updater.install();
    assert!(
        matches!(h.app.updater.status(), Status::InstallFailed(ref e) if e.contains("no access"))
    );
    assert!(h.app.updater.wants_dialog());
    h.frame(vec![]);
}

#[test]
fn the_startup_update_check_can_be_turned_off() {
    let (h, dir) = persistent_harness("update-pref");
    assert!(h.app.check_updates_on_start, "on by default");
    h.app
        .store
        .as_ref()
        .unwrap()
        .save_check_updates(false)
        .unwrap();
    let mut h2 = Harness::new();
    h2.app
        .enable_persistence(crate::persist::Store::new(dir.clone()));
    assert!(!h2.app.check_updates_on_start);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn small_text_starts_as_satin_and_large_text_as_a_fill() {
    let text = |h: f64| Geometry::Text {
        text: "Hi".into(),
        x: 0.0,
        y: 0.0,
        height_mm: h,
        font: Default::default(),
        align: Default::default(),
        letter_spacing_mm: 0.0,
        angle_deg: 0.0,
        kerning: true,
        mirror: false,
        font_file: None,
        path: Vec::new(),
    };
    assert!(matches!(
        crate::edit::new_object(text(10.0), 1).stitch,
        StitchSpec::Satin { .. }
    ));
    assert!(matches!(
        crate::edit::new_object(text(25.0), 1).stitch,
        StitchSpec::Fill { .. }
    ));
    // The text tool makes 10 mm text, which compiles as satin without warnings.
    let mut h = Harness::new();
    h.app.tool = Tool::Text;
    h.click(h.at([-20.0, 10.0]));
    assert!(matches!(
        h.app.project.objects[0].stitch,
        StitchSpec::Satin { .. }
    ));
    assert!(
        h.app.preview.warnings.is_empty(),
        "{:?}",
        h.app.preview.warnings
    );
}

#[test]
fn the_preview_offers_fixes_for_its_warnings() {
    let mut h = Harness::new();
    h.app.project = stitched_up_core::Project::from_json(
        r##"{"objects":[{"geometry":{"type":"rect","x":-20,"y":-20,"width":40,"height":40},
        "stitch":{"type":"fill"},"color":"#000000"}]}"##,
    )
    .unwrap();
    h.app.recompile();
    h.frame(vec![]);
    let fixes = h.app.preview.compiled.as_ref().unwrap().fixes.clone();
    assert!(!fixes.is_empty(), "{:?}", h.app.preview.warnings);
    fixes[0].1.apply(&mut h.app.project);
    h.app.recompile();
    assert!(
        h.app.preview.warnings.is_empty(),
        "{:?}",
        h.app.preview.warnings
    );
}

#[test]
fn a_custom_hoop_sets_the_sewing_area_and_the_file_hoop() {
    let mut h = Harness::new();
    h.app.project.custom_hoop_mm = Some([100.0, 60.0]);
    h.frame(vec![]);
    let (lo, hi) = h.app.hoop_box();
    assert_eq!((lo, hi), ([-50.0, -30.0], [50.0, 30.0]));
    assert_eq!(
        h.app.project.file_hoop(),
        stitched_up_core::model::HoopSpec::H110x110
    );
    // A design that fits the 110 mm hoop but not the custom area is reported as not fitting.
    h.app.project = stitched_up_core::Project::from_json(
        r##"{"custom_hoop_mm":[100,60],"objects":[{"geometry":{"type":"rect","x":-20,"y":-40,"width":40,"height":80},
        "stitch":{"type":"running"},"color":"#000000"}]}"##,
    )
    .unwrap();
    h.app.recompile();
    assert!(
        h.app
            .preview
            .warnings
            .iter()
            .any(|w| w.contains("Custom (100x60 mm)")),
        "{:?}",
        h.app.preview.warnings
    );
}

#[test]
fn clicking_the_first_point_closes_a_line_being_drawn() {
    for tool in [Tool::Polyline, Tool::Curve] {
        let mut h = Harness::new();
        h.app.tool = tool;
        for p in [[-20.0, -20.0], [20.0, -20.0], [20.0, 20.0], [-20.0, 20.0]] {
            h.click(h.at(p));
        }
        h.click(h.at([-20.0, -20.0]));
        assert_eq!(h.app.project.objects.len(), 1, "{tool:?}");
        match &h.app.project.objects[0].geometry {
            Geometry::Polyline { points, closed } => assert!(*closed && points.len() == 4),
            Geometry::Curve { paths } => assert!(paths[0].closed && paths[0].nodes.len() == 4),
            g => panic!("{g:?}"),
        }
        assert!(h.app.pending.is_empty());
    }
}

#[test]
fn a_clicked_curve_node_can_be_made_a_corner() {
    let mut h = Harness::new();
    h.app.tool = Tool::Curve;
    for p in [[-20.0, 0.0], [0.0, -15.0], [20.0, 0.0]] {
        h.click(h.at(p));
    }
    h.app.finish_polyline();
    h.frame(vec![]);
    assert_eq!(h.app.selected, Some(0));
    h.click(h.at([0.0, -15.0]));
    assert_eq!(h.app.node, Some(1), "the middle node is picked");
    assert_eq!(h.app.selected, Some(0), "and the curve stays selected");
    if let Geometry::Curve { paths } = &mut h.app.project.objects[0].geometry {
        assert!(crate::edit::is_smooth(paths, 1));
        crate::edit::make_corner(paths, 1);
        assert!(!crate::edit::is_smooth(paths, 1));
    }
    // Selecting something else forgets the node.
    h.click(h.at([55.0, 50.0]));
    assert_eq!(h.app.node, None);
}

#[test]
fn dragging_shows_how_far_the_selection_has_moved() {
    let mut h = Harness::new();
    h.app.tool = Tool::Rect;
    h.drag(h.at([-10.0, -10.0]), h.at([10.0, 10.0]));
    let (from, to) = (h.at([0.0, 0.0]), h.at([10.0, 0.0]));
    h.frame(vec![Event::PointerMoved(from)]);
    h.button(from, PointerButton::Primary, true);
    for k in 1..=5 {
        h.frame(vec![Event::PointerMoved(
            from + (to - from) * (k as f32 / 5.0),
        )]);
    }
    let text = h
        .app
        .readout
        .as_ref()
        .map(|r| r.0.clone())
        .unwrap_or_default();
    assert!(text.contains("moved 10.0 mm"), "{text}");
    h.button(to, PointerButton::Primary, false);
    h.frame(vec![]);
    assert!(h.app.readout.is_none(), "gone when the drag ends");
}

/// Timings for a design of about 140,000 stitches. Not run by default; run it in release mode:
/// `cargo test --release -p stitched-up-app -- --ignored --nocapture large_design_timings`.
#[test]
#[ignore]
fn large_design_timings() {
    use std::time::Instant;
    let mut objects = Vec::new();
    for a in 0..6 {
        objects.push(format!(
            r#"{{"geometry":{{"type":"rect","x":-65,"y":-95,"width":130,"height":190}},"stitch":{{"type":"fill","density_mm":0.4,"angle_deg":{}}},"color":{{"jef":{}}}}}"#,
            a * 30,
            3 + a
        ));
    }
    for i in 0..6 {
        for j in 0..8 {
            let (x, y) = (-65.0 + i as f64 * 22.0, -95.0 + j as f64 * 24.0);
            objects.push(format!(
                r#"{{"geometry":{{"type":"ellipse","cx":{},"cy":{},"rx":10,"ry":10}},"stitch":{{"type":"fill","underlay":true}},"color":{{"jef":{}}}}}"#,
                x + 10.0,
                y + 10.0,
                1 + (i * 8 + j) % 20
            ));
            objects.push(format!(
                r#"{{"geometry":{{"type":"text","text":"Ab","x":{},"y":{},"height_mm":9}},"stitch":{{"type":"satin","width_mm":2}},"color":{{"jef":{}}}}}"#,
                x + 2.0,
                y + 16.0,
                2 + (i * 8 + j) % 15
            ));
        }
    }
    let project = stitched_up_core::Project::from_json(&format!(
        r#"{{"hoop":"140x200","settings":{{"knockout":false}},"objects":[{}]}}"#,
        objects.join(",")
    ))
    .unwrap();
    let mut h = Harness::new();
    h.app.project = project;
    let t = Instant::now();
    h.app.recompile();
    let compile = t.elapsed();
    let stitches = h.app.preview.stats.as_ref().unwrap().stitches;
    for mode in [crate::app::ViewMode::Design, crate::app::ViewMode::Stitches] {
        h.app.mode = mode;
        h.frame(vec![]);
        let (mut ui, mut tess) = (Vec::new(), Vec::new());
        for _ in 0..10 {
            let t = Instant::now();
            let out = h.runner.frame(&mut h.app, vec![]);
            ui.push(t.elapsed());
            let t = Instant::now();
            let _ = h.runner.ctx.tessellate(out.shapes, out.pixels_per_point);
            tess.push(t.elapsed());
        }
        ui.sort();
        tess.sort();
        eprintln!(
            "{stitches} stitches, {mode:?}: compile {compile:?}, frame {:?}, tessellate {:?} (medians)",
            ui[5], tess[5]
        );
    }
}
