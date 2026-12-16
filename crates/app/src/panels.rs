//! Menu bar, tool/object list, inspector and status bar.

use crate::app::{App, Pending, Tool, Transform, ViewMode};
use crate::canvas::thread_color;
use crate::edit;
use eframe::egui::{
    self, Color32, DragValue, Grid, Panel, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    vec2,
};
use stitched_up_core::model::{
    ColorSpec, FillStyle, Geometry, HoopSpec, Stagger, StitchSpec, UnderlayKind,
};
use stitched_up_core::text::{Align, Font};

fn mm(ui: &mut Ui, label: &str, value: &mut f64) {
    ui.label(label);
    ui.add(DragValue::new(value).speed(0.1).suffix(" mm"));
    ui.end_row();
}

fn mm_range(ui: &mut Ui, label: &str, value: &mut f64, min: f64, max: f64) {
    ui.label(label);
    ui.add(
        DragValue::new(value)
            .speed(0.05)
            .range(min..=max)
            .suffix(" mm"),
    );
    ui.end_row();
}

/// A value that is either the project-wide default (unchecked) or set for this object.
fn opt_mm(ui: &mut Ui, label: &str, value: &mut Option<f64>, default: f64, min: f64, max: f64) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut own = value.is_some();
        if ui
            .checkbox(&mut own, "")
            .on_hover_text("Unchecked: use the project setting")
            .changed()
        {
            *value = own.then_some(default);
        }
        match value {
            Some(v) => {
                ui.add(DragValue::new(v).speed(0.05).range(min..=max).suffix(" mm"));
            }
            None => {
                ui.weak(format!("{default:.2} mm"));
            }
        }
    });
    ui.end_row();
}

const TRANSFORMS: [(&str, Transform); 4] = [
    ("Rotate 90 degrees clockwise", Transform::Rotate(90.0)),
    (
        "Rotate 90 degrees counter-clockwise",
        Transform::Rotate(-90.0),
    ),
    ("Flip horizontal", Transform::FlipHorizontal),
    ("Flip vertical", Transform::FlipVertical),
];

const ARRANGE: [(&str, edit::Arrange); 8] = [
    ("Align left", edit::Arrange::AlignLeft),
    ("Align center", edit::Arrange::AlignCenter),
    ("Align right", edit::Arrange::AlignRight),
    ("Align top", edit::Arrange::AlignTop),
    ("Align middle", edit::Arrange::AlignMiddle),
    ("Align bottom", edit::Arrange::AlignBottom),
    ("Distribute horizontally", edit::Arrange::DistributeH),
    ("Distribute vertically", edit::Arrange::DistributeV),
];

/// Widget id of the hex color box (so tests can focus it).
pub const HEX_INPUT_ID: &str = "hex_input";

const HOOPS: [(HoopSpec, &str); 5] = [
    (HoopSpec::H110x110, "110 x 110 mm"),
    (HoopSpec::H50x50, "50 x 50 mm"),
    (HoopSpec::H140x200, "140 x 200 mm"),
    (HoopSpec::H126x110, "126 x 110 mm"),
    (HoopSpec::H200x200, "200 x 200 mm"),
];

impl App {
    pub fn menu_bar(&mut self, ui: &mut Ui) {
        Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New          Ctrl+N").clicked() {
                        self.request(Pending::New);
                        ui.close();
                    }
                    if ui.button("Open...      Ctrl+O").clicked() {
                        self.request(Pending::Open);
                        ui.close();
                    }
                    if ui.button("Import SVG...").clicked() {
                        self.import_svg_dialog();
                        ui.close();
                    }
                    if ui.button("Add reference (JEF or picture)...").clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("JEF or picture", &["jef", "png", "jpg", "jpeg"])
                            .pick_file()
                        {
                            self.add_reference_file(&path);
                        }
                        ui.close();
                    }
                    ui.add_enabled_ui(!self.recent.is_empty(), |ui| {
                        ui.menu_button("Open Recent", |ui| {
                            for path in self.recent.clone() {
                                let name = path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path.display().to_string());
                                if ui
                                    .button(name)
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    self.request_open_path(path);
                                    ui.close();
                                }
                            }
                        });
                    });
                    if ui.button("Save         Ctrl+S").clicked() {
                        self.save();
                        ui.close();
                    }
                    if ui.button("Save As...").clicked() {
                        self.save_as();
                        ui.close();
                    }
                    ui.separator();
                    let can_export = self.preview.compiled.is_some();
                    if ui
                        .add_enabled(can_export, egui::Button::new("Export JEF... Ctrl+E"))
                        .clicked()
                    {
                        self.export_jef();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        self.request(Pending::Quit);
                        ui.close();
                    }
                });
                ui.menu_button("Edit", |ui| {
                    if ui
                        .add_enabled(self.can_undo(), egui::Button::new("Undo   Ctrl+Z"))
                        .clicked()
                    {
                        self.undo();
                        ui.close();
                    }
                    if ui
                        .add_enabled(self.can_redo(), egui::Button::new("Redo   Ctrl+Y"))
                        .clicked()
                    {
                        self.redo();
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            !self.project.objects.is_empty(),
                            egui::Button::new("Center design in hoop"),
                        )
                        .clicked()
                    {
                        self.project.center();
                        ui.close();
                    }
                    ui.add_enabled_ui(self.selected.is_some(), |ui| {
                        for (label, t) in TRANSFORMS {
                            if ui.button(label).clicked() {
                                self.transform_selected(t);
                                ui.close();
                            }
                        }
                    });
                    let grouped = self
                        .all_selected()
                        .iter()
                        .any(|&i| self.project.objects[i].group.is_some());
                    if ui
                        .add_enabled(
                            self.all_selected().len() >= 2,
                            egui::Button::new("Group   Ctrl+G"),
                        )
                        .clicked()
                    {
                        self.group_selected();
                        ui.close();
                    }
                    if ui
                        .add_enabled(grouped, egui::Button::new("Ungroup   Ctrl+Shift+G"))
                        .clicked()
                    {
                        self.ungroup_selected();
                        ui.close();
                    }
                    ui.add_enabled_ui(!self.all_selected().is_empty(), |ui| {
                        ui.menu_button("Align to hoop", |ui| {
                            for (label, how) in &ARRANGE[..6] {
                                if ui.button(*label).clicked() {
                                    self.align_selected_to_hoop(*how);
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.add_enabled_ui(self.all_selected().len() >= 2, |ui| {
                        ui.menu_button("Align and distribute", |ui| {
                            for (label, how) in ARRANGE {
                                if ui.button(label).clicked() {
                                    self.arrange_selected(how);
                                    ui.close();
                                }
                            }
                        });
                    });
                    if ui
                        .add_enabled(
                            self.all_selected().len() == 2,
                            egui::Button::new("Text along an open line"),
                        )
                        .clicked()
                    {
                        self.text_along_line();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.all_selected().len() == 2,
                            egui::Button::new("Two open lines to two-rail satin"),
                        )
                        .clicked()
                    {
                        self.make_two_rail();
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .add_enabled(self.selected.is_some(), egui::Button::new("Delete   Del"))
                        .clicked()
                    {
                        self.delete_selected();
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    ui.radio_value(&mut self.mode, ViewMode::Both, "Shapes and stitches");
                    ui.radio_value(&mut self.mode, ViewMode::Stitches, "Stitches only");
                    ui.radio_value(&mut self.mode, ViewMode::Design, "Shapes only");
                    ui.separator();
                    ui.checkbox(&mut self.show_grid, "Grid");
                    ui.checkbox(&mut self.show_rulers, "Rulers");
                    ui.checkbox(
                        &mut self.snap,
                        "Snap to grid, guides and objects (hold Alt to bypass)",
                    );
                    ui.add_enabled_ui(!self.project.guides.is_empty(), |ui| {
                        if ui.button("Clear guides").clicked() {
                            self.project.guides.clear();
                            ui.close();
                        }
                    });
                    if ui.button("Fit hoop   Home").clicked() {
                        self.need_fit = true;
                        ui.close();
                    }
                });
            });
        });
    }

    /// What the active drawing tool expects next, shown in the status bar.
    pub fn tool_hint(&self) -> Option<String> {
        match self.tool {
            Tool::Select if !self.extra.is_empty() => {
                Some("Drag to move the group, or a handle to resize it. Shift+click to add or remove objects.".into())
            }
            Tool::Select => match self.selected.and_then(|i| self.project.objects.get(i)).map(|o| &o.geometry) {
                Some(Geometry::Polyline { .. }) => Some(
                    "Drag a point to reshape. Double-click a segment to add a point. Ctrl+click a point to delete it."
                        .into(),
                ),
                Some(Geometry::Text { .. }) => Some("Drag to move. Drag a corner to scale the text.".into()),
                Some(_) => Some("Drag to move. Drag a handle to resize.".into()),
                None => None,
            },
            Tool::Measure => Some(match self.measure {
                Some((a, b)) => format!(
                    "Measure: {:.2} mm  (dx {:.2}, dy {:.2}). Drag again to remeasure.",
                    (b[0] - a[0]).hypot(b[1] - a[1]),
                    b[0] - a[0],
                    b[1] - a[1]
                ),
                None => "Measure: drag between two points. Snaps like drawing does.".into(),
            }),
            Tool::Rect => Some("Rectangle: drag on the canvas to draw. Esc to cancel.".into()),
            Tool::Ellipse => Some("Ellipse: drag on the canvas to draw. Esc to cancel.".into()),
            Tool::Text => Some(
                "Text: click where the text should start (its baseline). Esc to cancel.".into(),
            ),
            Tool::Polyline => Some(match self.pending.len() {
                0 => "Polyline: click to place the first point. Esc to cancel.".into(),
                1 => {
                    "Polyline: 1 point placed. Click to add more (need at least 2). Esc to cancel."
                        .into()
                }
                n => format!(
                    "Polyline: {n} points placed. Click to add more, double-click or Enter to finish, Esc to cancel."
                ),
            }),
        }
    }

    /// The "save changes?" dialog shown when an action would discard unsaved edits.
    pub fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm else { return };
        let what = match action {
            Pending::New => "start a new design",
            Pending::Open => "open another design",
            Pending::Quit => "quit",
        };
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "this design".into());
        let response = egui::Modal::new(egui::Id::unique("confirm-unsaved")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Save changes?");
            ui.add_space(6.0);
            ui.label(format!(
                "{name} has unsaved changes. Save them before you {what}?"
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    self.confirm_save();
                }
                if ui.button("Don't save").clicked() {
                    self.confirm_discard();
                }
                if ui.button("Cancel").clicked() {
                    self.confirm_cancel();
                }
            });
        });
        if response.should_close() {
            self.confirm_cancel();
        }
    }

    /// Offered once at startup when the last session ended with unsaved work.
    pub fn recover_dialog(&mut self, ctx: &egui::Context) {
        let Some((_, origin)) = &self.recover else {
            return;
        };
        let what = match origin.as_ref().and_then(|p| p.file_name()) {
            Some(name) => format!("unsaved changes to {}", name.to_string_lossy()),
            None => "an unsaved design".to_string(),
        };
        egui::Modal::new(egui::Id::unique("recover-autosave")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Recover your work?");
            ui.add_space(6.0);
            ui.label(format!(
                "The last session ended with {what}. Restore it? Choosing Discard deletes the recovered copy."
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Restore").clicked() {
                    self.recover_accept();
                }
                if ui.button("Discard").clicked() {
                    self.recover_discard();
                }
            });
        });
    }

    pub fn status_bar(&mut self, ui: &mut Ui) {
        Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(hint) = self.tool_hint() {
                    ui.label(
                        RichText::new(hint)
                            .strong()
                            .color(Color32::from_rgb(30, 140, 255)),
                    );
                    ui.separator();
                }
                if let Some((msg, error)) = &self.message {
                    let color = if *error {
                        Color32::from_rgb(200, 40, 40)
                    } else {
                        Color32::from_rgb(40, 150, 60)
                    };
                    ui.label(RichText::new(msg).color(color));
                    ui.separator();
                }
                if let Some(s) = &self.preview.stats {
                    ui.label(format!(
                        "{} stitches  |  {} color changes  |  {} jumps  |  {:.1} x {:.1} mm",
                        s.stitches, s.color_changes, s.jumps, s.width_mm, s.height_mm
                    ));
                } else if let Some(e) = &self.preview.error {
                    ui.label(
                        RichText::new(format!("Error: {e}")).color(Color32::from_rgb(200, 40, 40)),
                    );
                }
                for w in &self.preview.warnings {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("Warning: {w}"))
                            .color(Color32::from_rgb(190, 120, 0)),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("{:.1} px/mm", self.view.zoom));
                    if let Some(c) = self.cursor {
                        ui.label(format!("x {:.1}  y {:.1} mm", c[0], c[1]));
                    }
                });
            });
        });
    }

    pub fn left_panel(&mut self, ui: &mut Ui) {
        Panel::left("left")
            .default_size(210.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.heading("Tools");
                let before = self.tool;
                ui.horizontal_wrapped(|ui| {
                    for (tool, label, key) in [
                        (Tool::Select, "Select", "V"),
                        (Tool::Rect, "Rectangle", "R"),
                        (Tool::Ellipse, "Ellipse", "E"),
                        (Tool::Polyline, "Polyline", "P"),
                        (Tool::Text, "Text", "T"),
                        (Tool::Measure, "Measure", "M"),
                    ] {
                        ui.selectable_value(&mut self.tool, tool, label)
                            .on_hover_text(format!("{label} tool ({key})"));
                    }
                });
                if self.tool != before {
                    self.pending.clear();
                    self.measure = None;
                }
                ui.label(
                    RichText::new(match self.tool {
                        Tool::Select => {
                            "Click to select, drag to move, drag empty space to box-select (Alt: only what the box fully contains)."
                        }
                        Tool::Rect | Tool::Ellipse => "Drag on the canvas.",
                        Tool::Text => "Click where the text should start.",
                        Tool::Measure => "Drag between two points to measure.",
                        Tool::Polyline => {
                            "Click points; double-click or Enter to finish, Esc to cancel."
                        }
                    })
                    .small()
                    .weak(),
                );
                ui.separator();
                ui.heading("Objects");
                ui.label(
                    RichText::new(if self.project.settings.group_colors {
                        "Design order (same colors are grouped when sewn)"
                    } else {
                        "Sewn top to bottom"
                    })
                    .small()
                    .weak(),
                );
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(ui.available_height() - 36.0)
                    .show(ui, |ui| {
                        let mut rows: Vec<egui::Rect> = Vec::new();
                        for i in 0..self.project.objects.len() {
                            let obj = &self.project.objects[i];
                            let swatch = thread_color(obj.color.resolve().unwrap_or(1));
                            let mut label = format!("{}. {}", i + 1, edit::label(obj));
                            if let Some(g) = obj.group {
                                label.push_str(&format!("  [group {g}]"));
                            }
                            ui.horizontal(|ui| {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                ui.painter().rect_filled(r, 2.0, swatch);
                                ui.painter().rect_stroke(
                                    r,
                                    2.0,
                                    Stroke::new(1.0, Color32::from_gray(90)),
                                    StrokeKind::Inside,
                                );
                                let row = ui
                                    .selectable_label(self.is_selected(i), label)
                                    .interact(Sense::click_and_drag());
                                if row.clicked() {
                                    if ui.input(|inp| inp.modifiers.shift || inp.modifiers.command)
                                    {
                                        self.toggle_selected(i);
                                    } else {
                                        self.select_only(Some(i));
                                    }
                                }
                                if row.drag_started() {
                                    self.list_drag = Some(i);
                                    if !self.is_selected(i) {
                                        self.select_only(Some(i));
                                    }
                                }
                                rows.push(row.rect);
                            });
                        }
                        self.list_drag_update(ui, &rows);
                        self.list_rows = rows;
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let has = self.selected.is_some();
                    let single = has && self.extra.is_empty();
                    if ui.add_enabled(single, egui::Button::new("Up")).clicked() {
                        self.move_selected(false);
                    }
                    if ui.add_enabled(single, egui::Button::new("Down")).clicked() {
                        self.move_selected(true);
                    }
                    if ui
                        .add_enabled(has, egui::Button::new("Duplicate"))
                        .clicked()
                    {
                        self.duplicate_selected();
                    }
                    if ui.add_enabled(has, egui::Button::new("Delete")).clicked() {
                        self.delete_selected();
                    }
                });
            });
    }

    /// While a row is being dragged: draw the insertion marker, and on release move the selected
    /// objects (just the grabbed one if it is not part of a selection) to that slot.
    fn list_drag_update(&mut self, ui: &mut Ui, rows: &[egui::Rect]) {
        if self.list_drag.is_none() {
            return;
        }
        let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
            self.list_drag = None;
            return;
        };
        // The gap before the first row whose middle is below the pointer.
        let slot = rows
            .iter()
            .position(|r| pos.y < r.center().y)
            .unwrap_or(rows.len());
        let y = match rows.get(slot) {
            Some(r) => r.top() - 1.0,
            None => rows.last().map_or(0.0, |r| r.bottom() + 1.0),
        };
        if let (Some(first), true) = (rows.first(), !rows.is_empty()) {
            ui.painter().hline(
                first.left()..=first.right().max(first.left() + 160.0),
                y,
                Stroke::new(2.0, Color32::from_rgb(90, 170, 255)),
            );
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if !ui.input(|i| i.pointer.any_down()) {
            self.list_drag = None;
            let moving = self.all_selected();
            let new = edit::move_objects(&mut self.project, &moving, slot);
            self.select_set(new);
        }
    }

    pub fn right_panel(&mut self, ui: &mut Ui) {
        Panel::right("right")
            .default_size(290.0)
            .resizable(true)
            .show(ui, |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.add_space(4.0);
                    self.project_section(ui);
                    ui.separator();
                    if !self.project.references.is_empty() {
                        self.references_section(ui);
                        ui.separator();
                    }
                    self.object_section(ui);
                    ui.separator();
                    self.palette_section(ui);
                });
            });
    }

    fn project_section(&mut self, ui: &mut Ui) {
        egui::CollapsingHeader::new(RichText::new("Project").heading())
            .default_open(true)
            .show(ui, |ui| {
                Grid::new("project").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.project.name);
                    ui.end_row();
                    ui.label("Hoop");
                    let current = HOOPS
                        .iter()
                        .find(|h| h.0 == self.project.hoop)
                        .map_or("", |h| h.1);
                    egui::ComboBox::from_id_salt("hoop")
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for (spec, name) in HOOPS {
                                if ui
                                    .selectable_value(&mut self.project.hoop, spec, name)
                                    .clicked()
                                {
                                    self.need_fit = true;
                                }
                            }
                        });
                    ui.end_row();
                    ui.label("Lock stitches");
                    ui.checkbox(&mut self.project.settings.lock_stitches, "");
                    ui.end_row();
                    mm_range(
                        ui,
                        "Lock length",
                        &mut self.project.settings.lock_length_mm,
                        0.3,
                        3.0,
                    );
                    mm_range(
                        ui,
                        "Fill underlay",
                        &mut self.project.settings.underlay_spacing_mm,
                        0.5,
                        6.0,
                    );
                    mm_range(
                        ui,
                        "Satin underlay",
                        &mut self.project.settings.satin_underlay_length_mm,
                        1.0,
                        6.0,
                    );
                    mm_range(
                        ui,
                        "Min text height",
                        &mut self.project.settings.min_text_height_mm,
                        0.0,
                        20.0,
                    );
                    ui.label("Save thread");
                    ui.checkbox(&mut self.project.settings.knockout, "Skip fill under fills")
                        .on_hover_text(
                            "Leave out the part of a fill that a later fill will cover.                              The lower fill still runs a little way under the top one.",
                        );
                    ui.end_row();
                    ui.add_enabled_ui(self.project.settings.knockout, |ui| {
                        ui.label("Overlap");
                    });
                    ui.add_enabled(
                        self.project.settings.knockout,
                        DragValue::new(&mut self.project.settings.knockout_overlap_mm)
                            .speed(0.05)
                            .range(0.0..=2.0)
                            .suffix(" mm"),
                    );
                    ui.end_row();
                    mm_range(
                        ui,
                        "Pull compensation",
                        &mut self.project.settings.pull_compensation_mm,
                        -1.0,
                        2.0,
                    );
                    ui.label("Auto underlay");
                    ui.add(
                        DragValue::new(&mut self.project.settings.auto_underlay_mm)
                            .speed(0.1)
                            .range(0.0..=30.0)
                            .suffix(" mm"),
                    )
                    .on_hover_text(
                        "Satin wider than this gets underlay even if the object doesn't ask for it. 0 = never.",
                    );
                    ui.end_row();
                    ui.label("Split satin over");
                    ui.add(
                        DragValue::new(&mut self.project.settings.satin_split_mm)
                            .speed(0.1)
                            .range(0.0..=30.0)
                            .suffix(" mm"),
                    )
                    .on_hover_text(
                        "Satin wider than this is sewn as several side-by-side columns. 0 = never.",
                    );
                    ui.end_row();
                    ui.label("Fewer jumps");
                    ui.checkbox(&mut self.project.settings.smart_travel, "Travel along edges")
                        .on_hover_text(
                            "Sew along a shape's outline instead of jumping, and start each \
                             object nearest to where the needle is.",
                        );
                    ui.end_row();
                    ui.label("Group colors");
                    ui.checkbox(&mut self.project.settings.group_colors, "Fewer color changes")
                        .on_hover_text(
                            "Sew objects of the same thread together when they can't overlap. \
                             Objects that could overlap keep their order.",
                        );
                    ui.end_row();
                    ui.label("Trim long jumps");
                    ui.checkbox(&mut self.project.settings.trim_jumps, "");
                    ui.end_row();
                    mm_range(
                        ui,
                        "Trim over",
                        &mut self.project.settings.trim_threshold_mm,
                        0.5,
                        100.0,
                    );
                    mm_range(
                        ui,
                        "Max stitch",
                        &mut self.project.settings.max_stitch_mm,
                        1.0,
                        12.0,
                    );
                });
            });
    }

    /// Rotate/flip controls for the selection.
    fn transform_row(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Rotate");
            ui.add(
                DragValue::new(&mut self.rotate_by)
                    .speed(1.0)
                    .range(-360.0..=360.0)
                    .suffix(" deg"),
            );
            if ui.button("Apply").clicked() {
                self.transform_selected(Transform::Rotate(self.rotate_by));
            }
            if ui.button("Flip H").clicked() {
                self.transform_selected(Transform::FlipHorizontal);
            }
            if ui.button("Flip V").clicked() {
                self.transform_selected(Transform::FlipVertical);
            }
        });
        let count = self.all_selected().len();
        if count >= 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label("Align to hoop");
                for (label, how) in &ARRANGE[..6] {
                    let short = label.trim_start_matches("Align ");
                    if ui
                        .button(short)
                        .on_hover_text(format!("{label} of the hoop"))
                        .clicked()
                    {
                        self.align_selected_to_hoop(*how);
                    }
                }
            });
        }
        if count >= 2 {
            ui.horizontal_wrapped(|ui| {
                ui.label("Align");
                for (label, how) in &ARRANGE[..6] {
                    let short = label.trim_start_matches("Align ");
                    if ui.button(short).on_hover_text(*label).clicked() {
                        self.arrange_selected(*how);
                    }
                }
            });
            ui.add_enabled_ui(count >= 3, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Space evenly");
                    if ui.button("Across").clicked() {
                        self.arrange_selected(edit::Arrange::DistributeH);
                    }
                    if ui.button("Down").clicked() {
                        self.arrange_selected(edit::Arrange::DistributeV);
                    }
                });
            });
        }
    }

    fn object_section(&mut self, ui: &mut Ui) {
        ui.heading("Selected object");
        if self.selected.is_some() {
            self.transform_row(ui);
        }
        if !self.extra.is_empty() {
            ui.label(format!("{} objects selected.", self.all_selected().len()));
            ui.label(
                RichText::new(
                    "Drag to move them together. Delete, Duplicate, Ctrl+C / X / V and the color swatches apply to all.",
                )
                .small()
                .weak(),
            );
            return;
        }
        let Some(i) = self.selected.filter(|&i| i < self.project.objects.len()) else {
            ui.label(RichText::new("Nothing selected.").weak());
            return;
        };
        let settings = self.project.settings.clone();
        let obj = &mut self.project.objects[i];
        let is_text = matches!(obj.geometry, Geometry::Text { .. });

        Grid::new("obj-id").num_columns(2).show(ui, |ui| {
            ui.label("Name");
            let mut id = obj.id.clone().unwrap_or_default();
            if ui.text_edit_singleline(&mut id).changed() {
                obj.id = (!id.is_empty()).then_some(id);
            }
            ui.end_row();
        });

        ui.add_space(4.0);
        ui.label(RichText::new("Geometry").strong());
        Grid::new("geometry")
            .num_columns(2)
            .show(ui, |ui| match &mut obj.geometry {
                Geometry::Rect {
                    x,
                    y,
                    width,
                    height,
                } => {
                    mm(ui, "X", x);
                    mm(ui, "Y", y);
                    mm_range(ui, "Width", width, 0.5, 1000.0);
                    mm_range(ui, "Height", height, 0.5, 1000.0);
                }
                Geometry::Ellipse { cx, cy, rx, ry } => {
                    mm(ui, "Center X", cx);
                    mm(ui, "Center Y", cy);
                    mm_range(ui, "Radius X", rx, 0.5, 500.0);
                    mm_range(ui, "Radius Y", ry, 0.5, 500.0);
                }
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
                    ui.label("Text");
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .desired_rows(2)
                            .desired_width(170.0),
                    );
                    ui.end_row();
                    ui.label("Font");
                    let font_name = Font::ALL.iter().find(|f| f.0 == *font).map_or("", |f| f.1);
                    egui::ComboBox::from_id_salt("font")
                        .selected_text(font_name)
                        .show_ui(ui, |ui| {
                            for (f, name) in Font::ALL {
                                ui.selectable_value(font, f, name);
                            }
                        });
                    ui.end_row();
                    ui.label("Font file");
                    ui.horizontal(|ui| {
                        match font_file.as_deref() {
                            Some(f) => {
                                let name = std::path::Path::new(f)
                                    .file_name()
                                    .map_or_else(|| f.to_string(), |n| n.to_string_lossy().into_owned());
                                ui.label(name).on_hover_text(f);
                                if ui.small_button("Clear").clicked() {
                                    *font_file = None;
                                }
                            }
                            None => {
                                ui.weak("(bundled font)");
                            }
                        }
                        if ui.small_button("Choose...").clicked()
                            && let Some(picked) = rfd::FileDialog::new()
                                .add_filter("Fonts", &["ttf", "otf"])
                                .pick_file()
                        {
                            let picked = picked.to_string_lossy().into_owned();
                            stitched_up_core::text::forget_font_file(&picked);
                            *font_file = Some(picked);
                        }
                    });
                    ui.end_row();
                    ui.label("Options");
                    ui.horizontal(|ui| {
                        ui.checkbox(kerning, "Kerning");
                        ui.checkbox(mirror, "Mirror");
                    });
                    ui.end_row();
                    ui.label("Align");
                    let align_name = Align::ALL
                        .iter()
                        .find(|a| a.0 == *align)
                        .map_or("", |a| a.1);
                    egui::ComboBox::from_id_salt("align")
                        .selected_text(align_name)
                        .show_ui(ui, |ui| {
                            for (a, name) in Align::ALL {
                                ui.selectable_value(align, a, name);
                            }
                        });
                    ui.end_row();
                    mm_range(ui, "Cap height", height_mm, 1.0, 300.0);
                    mm_range(ui, "Letter spacing", letter_spacing_mm, -5.0, 50.0);
                    ui.label("Angle");
                    ui.add(
                        DragValue::new(angle_deg)
                            .speed(1.0)
                            .range(-360.0..=360.0)
                            .suffix(" deg"),
                    );
                    ui.end_row();
                    if path.len() >= 2 {
                        ui.label("Path");
                        ui.horizontal(|ui| {
                            ui.label(format!("along a line of {} points", path.len()));
                            if ui.small_button("Straighten").clicked() {
                                path.clear();
                            }
                        });
                        ui.end_row();
                    } else {
                        mm(ui, "Baseline X", x);
                        mm(ui, "Baseline Y", y);
                    }
                }
                Geometry::Rails { left, right } => {
                    ui.label("Two-rail");
                    ui.label(format!("{} + {} points", left.len(), right.len()));
                    ui.end_row();
                }
                Geometry::Compound { rings } => {
                    ui.label("Shape");
                    ui.label(format!(
                        "{} outlines, {} points",
                        rings.len(),
                        rings.iter().map(Vec::len).sum::<usize>()
                    ));
                    ui.end_row();
                }
                Geometry::Polyline { points, closed } => {
                    ui.label("Closed");
                    ui.checkbox(closed, "");
                    ui.end_row();
                    for (n, p) in points.iter_mut().enumerate() {
                        ui.label(format!("Point {}", n + 1));
                        ui.horizontal(|ui| {
                            ui.add(DragValue::new(&mut p[0]).speed(0.1));
                            ui.add(DragValue::new(&mut p[1]).speed(0.1));
                        });
                        ui.end_row();
                    }
                }
            });

        ui.add_space(4.0);
        ui.label(RichText::new("Stitch").strong());
        let kind = |s: &StitchSpec| match s {
            StitchSpec::Running { .. } => 0,
            StitchSpec::Satin { .. } => 1,
            StitchSpec::Fill { .. } => 2,
            StitchSpec::Cross { .. } => 3,
            StitchSpec::Sequins { .. } => 4,
            StitchSpec::Applique { .. } => 5,
        };
        let names = ["Running", "Satin", "Fill", "Cross-stitch", "Sequins", "Appliqué"];
        let mut k = kind(&obj.stitch);
        egui::ComboBox::from_id_salt("stitch-type")
            .selected_text(names[k])
            .show_ui(ui, |ui| {
                for (n, name) in names.iter().enumerate() {
                    ui.selectable_value(&mut k, n, *name);
                }
            });
        if k != kind(&obj.stitch) {
            obj.stitch = match k {
                0 => edit::default_running(),
                1 => edit::default_satin(),
                3 => edit::default_cross(),
                4 => edit::default_sequins(),
                5 => edit::default_applique(),
                _ => edit::default_fill(),
            };
        }
        Grid::new("stitch")
            .num_columns(2)
            .show(ui, |ui| match &mut obj.stitch {
                StitchSpec::Running {
                    length_mm,
                    centerline,
                } => {
                    mm_range(ui, "Stitch length", length_mm, 0.5, 12.0);
                    if is_text {
                        ui.label("Text");
                        ui.checkbox(centerline, "Single line")
                            .on_hover_text("Sew down the middle of each stroke, not around the letters.");
                        ui.end_row();
                    }
                }
                StitchSpec::Cross { size_mm } => {
                    mm_range(ui, "Cell size", size_mm, 0.5, 8.0);
                    ui.label(
                        RichText::new("Rows of X stitches over the interior.")
                            .small()
                            .weak(),
                    );
                    ui.end_row();
                }
                StitchSpec::Sequins { diameter_mm } => {
                    mm_range(ui, "Sequin size", diameter_mm, 1.0, 12.0);
                    ui.label(
                        RichText::new(
                            "Writes placement points only: JEF has no sequin commands.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.end_row();
                }
                StitchSpec::Applique {
                    width_mm,
                    density_mm,
                    guide_color,
                } => {
                    mm_range(ui, "Cover width", width_mm, 0.5, 8.0);
                    mm_range(ui, "Density", density_mm, 0.15, 2.0);
                    ui.label("Guide thread");
                    let mut own = guide_color.is_some();
                    if ui.checkbox(&mut own, "Different color").changed() {
                        *guide_color = own.then_some(ColorSpec::Jef { jef: 1 });
                    }
                    if let Some(ColorSpec::Jef { jef }) = guide_color {
                        ui.add(DragValue::new(jef).range(1..=78).prefix("thread "));
                    }
                    ui.end_row();
                    ui.label(
                        RichText::new(
                            "Sews placement, tack-down, then a satin cover, stopping between each.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.end_row();
                }
                StitchSpec::Satin {
                    width_mm,
                    density_mm,
                    underlay,
                    underlay_kind,
                    underlay_mm,
                } => {
                    mm_range(ui, "Width", width_mm, 0.5, 12.0);
                    mm_range(ui, "Density", density_mm, 0.15, 2.0);
                    ui.label("Underlay");
                    ui.checkbox(underlay, "Sew underlay first");
                    ui.end_row();
                    if *underlay {
                        ui.label("Underlay type");
                        egui::ComboBox::from_id_salt("underlay_kind")
                            .selected_text(match underlay_kind {
                                UnderlayKind::CenterRun => "Center run",
                                UnderlayKind::EdgeRun => "Edge runs",
                                UnderlayKind::Zigzag => "Zig-zag",
                                UnderlayKind::EdgeAndZigzag => "Edge runs + zig-zag",
                            })
                            .show_ui(ui, |ui| {
                                for (k, name) in [
                                    (UnderlayKind::CenterRun, "Center run"),
                                    (UnderlayKind::EdgeRun, "Edge runs"),
                                    (UnderlayKind::Zigzag, "Zig-zag"),
                                    (UnderlayKind::EdgeAndZigzag, "Edge runs + zig-zag"),
                                ] {
                                    ui.selectable_value(underlay_kind, k, name);
                                }
                            });
                        ui.end_row();
                        let default = if matches!(
                            underlay_kind,
                            UnderlayKind::Zigzag | UnderlayKind::EdgeAndZigzag
                        ) {
                            settings.underlay_spacing_mm
                        } else {
                            settings.satin_underlay_length_mm
                        };
                        opt_mm(ui, "Underlay spacing", underlay_mm, default, 0.3, 8.0);
                    }
                }
                StitchSpec::Fill {
                    density_mm,
                    angle_deg,
                    stitch_length_mm,
                    underlay,
                    underlay_mm,
                    outline,
                    border_mm,
                    border_density_mm,
                    border_underlay,
                    style,
                    angle_end_deg,
                    stagger,
                } => {
                    ui.label("Style");
                    egui::ComboBox::from_id_salt("fill_style")
                        .selected_text(match style {
                            FillStyle::Tatami => "Rows (tatami)",
                            FillStyle::Contour => "Contour (inward loops)",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(style, FillStyle::Tatami, "Rows (tatami)");
                            ui.selectable_value(style, FillStyle::Contour, "Contour (inward loops)");
                        });
                    ui.end_row();
                    mm_range(ui, "Row spacing", density_mm, 0.15, 2.0);
                    if *style == FillStyle::Tatami {
                        ui.label("Angle");
                        ui.add(
                            DragValue::new(angle_deg)
                                .speed(1.0)
                                .range(-180.0..=180.0)
                                .suffix(" deg"),
                        );
                        ui.end_row();
                        ui.label("Turn to");
                        ui.horizontal(|ui| {
                            let mut on = angle_end_deg.is_some();
                            if ui.checkbox(&mut on, "").changed() {
                                *angle_end_deg = on.then_some(*angle_deg + 45.0);
                            }
                            if let Some(end) = angle_end_deg {
                                ui.add(
                                    DragValue::new(end)
                                        .speed(1.0)
                                        .range(-360.0..=360.0)
                                        .suffix(" deg"),
                                );
                            }
                        });
                        ui.end_row();
                        ui.label("Needle drops");
                        egui::ComboBox::from_id_salt("fill_stagger")
                            .selected_text(match stagger {
                                Stagger::Thirds => "Brick (thirds)",
                                Stagger::Halves => "Halves",
                                Stagger::Aligned => "Aligned (ridges)",
                                Stagger::Random => "Random",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(stagger, Stagger::Thirds, "Brick (thirds)");
                                ui.selectable_value(stagger, Stagger::Halves, "Halves");
                                ui.selectable_value(stagger, Stagger::Aligned, "Aligned (ridges)");
                                ui.selectable_value(stagger, Stagger::Random, "Random");
                            });
                        ui.end_row();
                    }
                    mm_range(ui, "Stitch length", stitch_length_mm, 1.0, 12.0);
                    ui.label("Underlay");
                    ui.checkbox(underlay, "Crosswise layer");
                    ui.end_row();
                    if *underlay {
                        opt_mm(
                            ui,
                            "Underlay spacing",
                            underlay_mm,
                            settings.underlay_spacing_mm,
                            0.3,
                            8.0,
                        );
                    }
                    ui.label("Border");
                    ui.checkbox(outline, "Running lap");
                    ui.end_row();
                    mm_range(ui, "Satin border", border_mm, 0.0, 6.0);
                    if *border_mm > 0.0 {
                        opt_mm(ui, "Border spacing", border_density_mm, *density_mm, 0.15, 2.0);
                        ui.label("Border underlay");
                        ui.checkbox(border_underlay, "Sew underlay");
                        ui.end_row();
                    }
                }
            });
        if matches!(obj.stitch, StitchSpec::Fill { .. })
            && matches!(obj.geometry, Geometry::Polyline { closed: false, .. })
        {
            ui.label(
                RichText::new("Open polylines are filled as if closed.")
                    .small()
                    .weak(),
            );
        }
    }

    fn palette_section(&mut self, ui: &mut Ui) {
        ui.heading("Thread color");
        let selected_color = self
            .selected
            .and_then(|i| self.project.objects.get(i))
            .map(|o| o.color.resolve().unwrap_or(1));
        let shown = selected_color.unwrap_or(self.color);
        if let Some(c) = jef::palette::color(shown) {
            ui.label(format!("{} ({})", c.name, c.code));
        }
        ui.label(
            RichText::new(if selected_color.is_some() {
                "Click a swatch to recolor the selected object."
            } else {
                "Color for new shapes."
            })
            .small()
            .weak(),
        );
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label("Hex");
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.hex_input)
                    .id(egui::Id::unique(HEX_INPUT_ID))
                    .hint_text("#rrggbb")
                    .desired_width(80.0),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                match edit::parse_hex(&self.hex_input) {
                    Some(rgb) => {
                        picked = Some(jef::palette::nearest(rgb));
                        self.hex_input.clear();
                    }
                    None => self.say("Enter a color like #1e77ac", true),
                }
            }
        });
        ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
        ui.horizontal_wrapped(|ui| {
            let (order, neutrals) = edit::palette_display_order();
            for (n, &index) in order.iter().enumerate() {
                if n == neutrals {
                    ui.end_row();
                }
                let Some(c) = jef::palette::color(index) else {
                    continue;
                };
                let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                ui.painter().rect_filled(r, 3.0, thread_color(index));
                let chosen = index == shown;
                let stroke = if chosen {
                    Stroke::new(2.5, Color32::from_rgb(30, 140, 255))
                } else {
                    Stroke::new(1.0, Color32::from_gray(100))
                };
                ui.painter().rect_stroke(r, 3.0, stroke, StrokeKind::Inside);
                if resp
                    .on_hover_text(format!("{} ({})", c.name, c.code))
                    .clicked()
                {
                    picked = Some(index);
                }
            }
        });
        if let Some(index) = picked {
            self.color = index;
            for i in self.all_selected() {
                self.project.objects[i].color = ColorSpec::Jef { jef: index };
            }
        }
    }
}
