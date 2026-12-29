//! Menu bar, tool/object list, inspector and status bar.

use crate::app::{App, Pending, Tool, Transform, ViewMode};
use crate::canvas::thread_color;
use crate::edit;
use eframe::egui::{
    self, Color32, DragValue, Grid, Panel, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    vec2,
};
use stitched_up_core::Combine;
use stitched_up_core::model::{
    ColorSpec, FillStyle, Geometry, HoopSpec, Motif, RunStyle, Stagger, StitchSpec, TackStyle,
    UnderlayKind,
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

/// A labelled drop-down over a fixed list of choices.
fn choice<T: PartialEq + Copy>(
    ui: &mut Ui,
    label: &str,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) {
    ui.label(label);
    let shown = options.iter().find(|o| o.0 == *value).map_or("", |o| o.1);
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (v, name) in options {
                ui.selectable_value(value, *v, *name);
            }
        });
    ui.end_row();
}

fn degrees(ui: &mut Ui, label: &str, value: &mut f64) {
    ui.label(label);
    ui.add(
        DragValue::new(value)
            .speed(1.0)
            .range(-180.0..=180.0)
            .suffix(" deg"),
    );
    ui.end_row();
}

const MOTIFS: [(Motif, &str); 5] = [
    (Motif::Diamond, "Diamond"),
    (Motif::Wave, "Wave"),
    (Motif::Zigzag, "Zig-zag"),
    (Motif::Leaf, "Leaf"),
    (Motif::Star, "Star"),
];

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

/// Every thread as a grid of swatches; returns the one clicked. `shown` is marked as current.
fn swatches(ui: &mut Ui, shown: u8) -> Option<u8> {
    let mut picked = None;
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
            let stroke = if index == shown {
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
    picked
}

/// A second thread for part of an object: off (the object's own color) or picked from a menu.
fn own_color(ui: &mut Ui, label: &str, value: &mut Option<ColorSpec>) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut own = value.is_some();
        if ui.checkbox(&mut own, "Different color").changed() {
            *value = own.then_some(ColorSpec::Jef { jef: 1 });
        }
        let Some(spec) = value else { return };
        let now = spec.resolve().unwrap_or(1);
        let chip = RichText::new("        ").background_color(thread_color(now));
        ui.menu_button(chip, |ui| {
            ui.set_max_width(230.0);
            if let Some(index) = swatches(ui, now) {
                *spec = ColorSpec::Jef { jef: index };
                ui.close();
            }
        })
        .response
        .on_hover_text(jef::palette::color(now).map_or("", |c| c.name));
    });
    ui.end_row();
}

/// A small eye, open for a visible object and crossed out for a hidden one.
fn eye_button(ui: &mut Ui, open: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(18.0, 16.0), Sense::click());
    let c = r.center();
    let color = match (resp.hovered(), open) {
        (true, _) => Color32::WHITE,
        (_, true) => Color32::from_gray(190),
        (_, false) => Color32::from_gray(100),
    };
    let stroke = Stroke::new(1.3, color);
    let lid = |up: f32| {
        (0..=8)
            .map(|k| {
                let t = k as f32 / 4.0 - 1.0;
                c + vec2(7.0 * t, up * 4.5 * (1.0 - t * t))
            })
            .collect::<Vec<_>>()
    };
    ui.painter().line(lid(-1.0), stroke);
    ui.painter().line(lid(1.0), stroke);
    if open {
        ui.painter().circle_filled(c, 2.0, color);
    } else {
        ui.painter()
            .line_segment([c + vec2(-6.0, 5.5), c + vec2(6.0, -5.5)], stroke);
    }
    resp
}

/// Ways to combine shapes: label, how, and what it does.
const MERGES: [(&str, Combine, &str); 3] = [
    ("Join", Combine::Either, "One shape covering all of them"),
    (
        "Cut out",
        Combine::Without,
        "Cut the shapes on top out of the bottom one (the first in the list)",
    ),
    ("Overlap", Combine::Both, "Keep only where they all overlap"),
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
                        .add_enabled(can_export, egui::Button::new("Export stitches... Ctrl+E"))
                        .clicked()
                    {
                        self.export_design();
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
                    ui.add_enabled_ui(self.all_selected().len() >= 2, |ui| {
                        ui.menu_button("Combine shapes", |ui| {
                            for (label, how, tip) in MERGES {
                                if ui.button(label).on_hover_text(tip).clicked() {
                                    self.merge_selected(how);
                                    ui.close();
                                }
                            }
                        });
                    });
                    if ui
                        .add_enabled(
                            self.selected.is_some(),
                            egui::Button::new("Hide or show   Ctrl+H"),
                        )
                        .clicked()
                    {
                        self.toggle_hidden();
                        ui.close();
                    }
                    let any_hidden = self.project.objects.iter().any(|o| o.hidden);
                    if ui
                        .add_enabled(any_hidden, egui::Button::new("Show all objects"))
                        .clicked()
                    {
                        self.project
                            .objects
                            .iter_mut()
                            .for_each(|o| o.hidden = false);
                        ui.close();
                    }
                    ui.add_enabled_ui(!self.all_selected().is_empty(), |ui| {
                        if ui.button("Convert to curves").clicked() {
                            self.convert_selected(true);
                            ui.close();
                        }
                        if ui.button("Convert to polylines").clicked() {
                            self.convert_selected(false);
                            ui.close();
                        }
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
                    ui.checkbox(&mut self.thread_look, "Realistic thread");
                    let mut open = self.player.is_some();
                    if ui.checkbox(&mut open, "Stitch player").clicked() {
                        self.toggle_player();
                        ui.close();
                    }
                    ui.checkbox(&mut self.show_grid, "Grid");
                    ui.checkbox(&mut self.show_center, "Center mark");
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
                ui.menu_button("Help", |ui| {
                    if ui.button("Check for updates").clicked() {
                        self.updater.check(true);
                        ui.close();
                    }
                    if ui
                        .checkbox(
                            &mut self.check_updates_on_start,
                            "Check for updates at startup",
                        )
                        .changed()
                        && let Some(store) = &self.store
                    {
                        let _ = store.save_check_updates(self.check_updates_on_start);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(stitched_up_core::BUILD).weak())
                        .on_hover_text("Version and the git commit it was built from");
                });
            });
        });
    }

    /// What the active drawing tool expects next, shown in the status bar.
    pub fn tool_hint(&self) -> Option<String> {
        if self.picking_color {
            return Some("Click the picture to pick its thread color (Esc cancels).".into());
        }
        match self.tool {
            Tool::Select if !self.extra.is_empty() => {
                Some("Drag to move the group, or a handle to resize it. Shift+click to add or remove objects.".into())
            }
            Tool::Select => match self.selected.and_then(|i| self.project.objects.get(i)).map(|o| &o.geometry) {
                Some(Geometry::Polyline { .. }) => Some(
                    "Drag a point to reshape. Double-click a segment to add a point. Ctrl+click a point to delete it."
                        .into(),
                ),
                Some(Geometry::Curve { .. }) => Some(
                    "Drag nodes and handles. Click a node to make it smooth, a corner, or split there. Double-click the line to add a node. Ctrl+click a node or handle to delete it."
                        .into(),
                ),
                Some(Geometry::Text { .. }) => Some("Drag to move. Drag a corner to scale the text.".into()),
                Some(_) => Some(
                    "Drag to move. Drag a handle to resize, or the round one to rotate (Shift: 15 degree steps)."
                        .into(),
                ),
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
            Tool::Shape(kind) => Some(format!(
                "{}: drag on the canvas to draw. Esc to cancel.",
                kind.name()
            )),
            Tool::Ellipse => Some("Ellipse: drag on the canvas to draw. Esc to cancel.".into()),
            Tool::Text => Some(
                "Text: click where the text should start (its baseline). Esc to cancel.".into(),
            ),
            Tool::Curve if !self.pending.is_empty() => Some(format!(
                "Curve: {} points placed. Double-click or Enter to finish, click the first point to close it, Esc to cancel.",
                self.pending.len()
            )),
            Tool::Curve => Some("Curve: click points for a smooth line to run through. Esc to cancel.".into()),
            Tool::Polyline => Some(match self.pending.len() {
                0 => "Polyline: click to place the first point. Esc to cancel.".into(),
                1 => {
                    "Polyline: 1 point placed. Click to add more (need at least 2). Esc to cancel."
                        .into()
                }
                n => format!(
                    "Polyline: {n} points placed. Click to add more, double-click or Enter to finish, click the first point to close it, Esc to cancel."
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

    /// Progress and choices of an update: what was found, installing it, restarting into it.
    pub fn update_dialog(&mut self, ctx: &egui::Context) {
        use crate::update::Status;
        if !self.updater.wants_dialog() {
            return;
        }
        let status = self.updater.status();
        if matches!(status, Status::Checking | Status::Installing(_)) {
            // Look again soon: the worker thread doesn't wake the window.
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        let current = self.updater.current.clone();
        let mut close = false;
        let response = egui::Modal::new(egui::Id::unique("update")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("Updates");
            ui.add_space(6.0);
            match &status {
                Status::Idle | Status::Checking => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Looking for a newer version...");
                    });
                }
                Status::UpToDate => {
                    ui.label(format!("You have the latest version ({current})."));
                    close = ui.button("OK").clicked();
                }
                Status::CheckFailed(e) => {
                    ui.label(format!("Couldn't check for updates: {e}"));
                    close = ui.button("OK").clicked();
                }
                Status::Available(v) => {
                    ui.label(format!(
                        "Version {v} is available (you have {current}). Download it and replace this program?"
                    ));
                    ui.hyperlink_to("What's new", crate::update::release_page(v));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Download and install").clicked() {
                            self.updater.install();
                        }
                        close = ui.button("Not now").clicked();
                    });
                }
                Status::Installing(v) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Downloading and installing {v}..."));
                    });
                }
                Status::Installed(v) => {
                    ui.label(format!("Version {v} is installed. Restart to use it."));
                    if self.modified {
                        ui.label(RichText::new("Save your changes first: restarting closes this design.").weak());
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let label = if self.modified { "Save and restart" } else { "Restart now" };
                        if ui.button(label).clicked() {
                            if self.modified {
                                self.save();
                            }
                            if !self.modified {
                                if let Some(store) = &self.store {
                                    store.clear_autosave();
                                }
                                let e = crate::update::restart(self.path.as_deref());
                                self.say(e, true);
                            }
                        }
                        close = ui.button("Later").clicked();
                    });
                }
                Status::InstallFailed(e) => {
                    ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                    ui.hyperlink_to(
                        "Releases page",
                        format!(
                            "https://github.com/{}/{}/releases",
                            crate::update::REPO_OWNER,
                            crate::update::REPO_NAME
                        ),
                    );
                    close = ui.button("OK").clicked();
                }
            }
        });
        if close || response.should_close() {
            self.updater.dismissed = true;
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
                let fixes = self
                    .preview
                    .compiled
                    .as_ref()
                    .map(|c| c.fixes.clone())
                    .unwrap_or_default();
                let mut apply = None;
                for (n, w) in self.preview.warnings.iter().enumerate() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("Warning: {w}"))
                            .color(Color32::from_rgb(190, 120, 0)),
                    );
                    if let Some((_, fix)) = fixes.iter().find(|(k, _)| *k == n)
                        && ui.small_button(fix.label()).clicked()
                    {
                        apply = Some(fix.clone());
                    }
                }
                if let Some(fix) = apply {
                    fix.apply(&mut self.project);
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

    /// Controls of the stitch player, above the status bar while it is open.
    pub fn player_bar(&mut self, ui: &mut Ui) {
        let Some(mut p) = self.player.clone() else {
            return;
        };
        let total = self.preview.stitch_count();
        // First stitch of every thread block, for the color buttons.
        let mut blocks: Vec<(usize, usize, Color32)> = Vec::new();
        let mut n = 0;
        for path in &self.preview.paths {
            if blocks.last().is_none_or(|b| b.0 != path.block) {
                blocks.push((path.block, n, path.color));
            }
            n += path.pts.len();
        }
        let current = blocks.iter().rposition(|b| b.1 as f64 <= p.at);
        let mut close = false;
        let mut toggle = false;
        Panel::bottom("player").show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                if ui
                    .button(if p.playing { "Pause" } else { "Play" })
                    .clicked()
                {
                    toggle = true;
                }
                for (label, by) in [("-10", -10.0), ("-1", -1.0), ("+1", 1.0), ("+10", 10.0)] {
                    if ui.small_button(label).clicked() {
                        p.playing = false;
                        p.at = (p.at.floor() + by).clamp(0.0, total as f64);
                    }
                }
                ui.spacing_mut().slider_width = (ui.available_width() - 330.0).max(80.0);
                // Whole stitches, or the slider rounds it and reports that as a change.
                let mut at = p.at.floor();
                if ui
                    .add(
                        egui::Slider::new(&mut at, 0.0..=total.max(1) as f64)
                            .step_by(1.0)
                            .show_value(false),
                    )
                    .changed()
                {
                    p.playing = false;
                    p.at = at;
                }
                ui.label(format!("{} / {total}", p.at as usize));
                ui.add(
                    DragValue::new(&mut p.speed)
                        .range(10.0..=20_000.0)
                        .speed(10.0)
                        .suffix(" st/s"),
                )
                .on_hover_text("Playback speed");
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Threads");
                for (k, &(_, start, color)) in blocks.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(18.0, 14.0), Sense::click());
                    ui.painter().rect_filled(r, 2.0, color);
                    let stroke = if current == Some(k) {
                        Stroke::new(2.5, Color32::from_rgb(30, 140, 255))
                    } else {
                        Stroke::new(1.0, Color32::from_gray(100))
                    };
                    ui.painter()
                        .rect_stroke(r, 2.0, stroke, StrokeKind::Outside);
                    if resp
                        .on_hover_text(format!("Thread {}: go to its first stitch", k + 1))
                        .clicked()
                    {
                        p.playing = false;
                        p.at = start as f64 + 1.0;
                    }
                }
                let step = current
                    .and_then(|k| {
                        self.preview
                            .compiled
                            .as_ref()?
                            .steps
                            .get(blocks[k].0)
                            .copied()
                    })
                    .flatten();
                if let Some(step) = step {
                    ui.label(RichText::new(step).strong());
                }
            });
        });
        self.player = (!close).then_some(p);
        if toggle {
            self.toggle_playing();
        }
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
                        (Tool::Curve, "Curve", "C"),
                        (Tool::Text, "Text", "T"),
                        (Tool::Measure, "Measure", "M"),
                    ] {
                        ui.selectable_value(&mut self.tool, tool, label)
                            .on_hover_text(format!("{label} tool ({key})"));
                    }
                });
                ui.label("Shapes");
                ui.horizontal_wrapped(|ui| {
                    for (kind, name) in edit::ShapeKind::ALL {
                        ui.selectable_value(&mut self.tool, Tool::Shape(kind), name);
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
                        Tool::Rect | Tool::Ellipse | Tool::Shape(_) => "Drag on the canvas.",
                        Tool::Text => "Click where the text should start.",
                        Tool::Measure => "Drag between two points to measure.",
                        Tool::Polyline | Tool::Curve => {
                            "Click points; double-click or Enter to finish, Esc to cancel."
                        }
                    })
                    .small()
                    .weak(),
                );
                ui.separator();
                ui.heading("Objects");
                ui.label(
                    RichText::new(if self.project.settings.optimize_order {
                        "Design order (sewn in the shortest order that looks the same)"
                    } else if self.project.settings.group_colors {
                        "Design order (same colors are grouped when sewn)"
                    } else {
                        "Sewn top to bottom"
                    })
                    .small()
                    .weak(),
                );
                if let Some(g) = self.entered_group {
                    ui.horizontal(|ui| {
                        ui.label(format!("Inside group {g}"));
                        if ui.small_button("Leave (Esc)").clicked() {
                            self.leave_group();
                        }
                    });
                }
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .max_height(ui.available_height() - 36.0)
                    .show(ui, |ui| {
                        let mut rows: Vec<egui::Rect> = Vec::new();
                        let mut eyes: Vec<egui::Rect> = Vec::new();
                        for i in 0..self.project.objects.len() {
                            let obj = &self.project.objects[i];
                            let swatch = thread_color(obj.color.resolve().unwrap_or(1));
                            let mut label = format!("{}. {}", i + 1, edit::label(obj));
                            let chain = edit::group_chain(&self.project, i);
                            if !chain.is_empty() {
                                // Outermost first: "group 3 > 1".
                                let names: Vec<String> =
                                    chain.iter().rev().map(u32::to_string).collect();
                                label.push_str(&format!("  [group {}]", names.join(" > ")));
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
                                let hidden = self.project.objects[i].hidden;
                                let eye = eye_button(ui, !hidden).on_hover_text(if hidden {
                                    "Hidden: not drawn or sewn. Click to show."
                                } else {
                                    "Hide (it won't be sewn either)"
                                });
                                if eye.clicked() {
                                    // On one of several selected rows it applies to them all.
                                    let rows = if self.is_selected(i) {
                                        self.all_selected()
                                    } else {
                                        vec![i]
                                    };
                                    for k in rows {
                                        self.project.objects[k].hidden = !hidden;
                                    }
                                }
                                eyes.push(eye.rect);
                                let mut label = RichText::new(label);
                                if hidden {
                                    label = label.weak().italics();
                                }
                                // Shortened if need be: a long name must not widen the panel,
                                // which would move the canvas.
                                let row = ui
                                    .add(
                                        egui::Button::selectable(self.is_selected(i), label)
                                            .truncate(),
                                    )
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
                        self.list_eyes = eyes;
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
            .default_size(334.0)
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
                if !self.project.settings.has_recommended() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Some settings that sew cleaner are off in this design.")
                                .weak(),
                        );
                        if ui
                            .button("Use recommended settings")
                            .on_hover_text("Travel along edges, shortest order, trimming, auto underlay, splitting wide satin, skipping fill under fills and grouping colors")
                            .clicked()
                        {
                            self.project.settings.adopt_recommended();
                        }
                    });
                }
                Grid::new("project").num_columns(2).show(ui, |ui| {
                    ui.label("Name");
                    ui.text_edit_singleline(&mut self.project.name);
                    ui.end_row();
                    ui.label("Hoop");
                    egui::ComboBox::from_id_salt("hoop")
                        .selected_text(self.project.hoop_label())
                        .width(178.0)
                        .truncate()
                        .height(360.0)
                        .show_ui(ui, |ui| {
                            let custom = self.project.custom_hoop_mm.is_some();
                            for spec in HoopSpec::ALL {
                                if ui
                                    .selectable_label(!custom && self.project.hoop == spec, spec.label())
                                    .clicked()
                                {
                                    self.project.hoop = spec;
                                    self.project.custom_hoop_mm = None;
                                    self.need_fit = true;
                                }
                            }
                            if ui.selectable_label(custom, "Custom size").clicked() && !custom {
                                let (w, h) = self.project.hoop_size();
                                self.project.custom_hoop_mm = Some([w, h]);
                            }
                        });
                    ui.end_row();
                    if self.project.custom_hoop_mm.is_none() && self.project.hoop == HoopSpec::H230x200 {
                        let st = &mut self.project.settings;
                        ui.label("Giga cut");
                        ui.horizontal(|ui| {
                            let mut auto = st.giga_cut_mm.is_none();
                            if ui
                                .checkbox(&mut auto, "Auto")
                                .on_hover_text("Cut where the fewest stitches cross; untick to choose the place")
                                .changed()
                            {
                                st.giga_cut_mm = if auto { None } else { Some(0.0) };
                            }
                            if let Some(cut) = &mut st.giga_cut_mm {
                                ui.add(DragValue::new(cut).speed(0.5).range(-20.0..=20.0).suffix(" mm"))
                                    .on_hover_text("Right of the hoop's center");
                            }
                        });
                        ui.end_row();
                        ui.label("Giga marks");
                        ui.checkbox(&mut st.giga_marks, "Alignment crosses")
                            .on_hover_text("Each part starts with two small crosses on the cut and stops, so you can check part 2 lines up with part 1");
                        ui.end_row();
                    }
                    if let Some([w, h]) = &mut self.project.custom_hoop_mm {
                        ui.label("Custom size");
                        let mut changed = false;
                        ui.horizontal(|ui| {
                            for (k, v) in [w, h].into_iter().enumerate() {
                                if k == 1 {
                                    ui.label("x");
                                }
                                changed |= ui
                                    .add(DragValue::new(v).speed(1.0).range(10.0..=500.0).suffix(" mm"))
                                    .changed();
                            }
                        })
                        .response
                        .on_hover_text("Width x height of the sewing area. The file is marked for the smallest listed hoop that holds it.");
                        if changed {
                            self.need_fit = true;
                        }
                        ui.end_row();
                    }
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
                    ui.label("Fill underlay").on_hover_text(
                        "Row spacing of the crosswise underlay, and how far in from the edge the edge run is sewn",
                    );
                    ui.horizontal(|ui| {
                        let st = &mut self.project.settings;
                        ui.add(
                            DragValue::new(&mut st.underlay_spacing_mm)
                                .speed(0.05)
                                .range(0.5..=6.0)
                                .suffix(" mm"),
                        )
                        .on_hover_text("Row spacing");
                        ui.add(
                            DragValue::new(&mut st.edge_underlay_inset_mm)
                                .speed(0.05)
                                .range(0.2..=3.0)
                                .suffix(" mm in"),
                        )
                        .on_hover_text("Edge run inset: more for stretchy or thick fabric");
                    });
                    ui.end_row();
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
                    ui.label("Pull / push")
                        .on_hover_text("Pull: lengthen fill rows and widen satin. Push: pull a row fill's first and last rows in.");
                    ui.horizontal(|ui| {
                        let st = &mut self.project.settings;
                        ui.add(
                            DragValue::new(&mut st.pull_compensation_mm)
                                .speed(0.05)
                                .range(-1.0..=2.0)
                                .suffix(" mm"),
                        );
                        ui.add(
                            DragValue::new(&mut st.push_compensation_mm)
                                .speed(0.05)
                                .range(0.0..=2.0)
                                .suffix(" mm"),
                        );
                    });
                    ui.end_row();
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
                    ui.label("Sewing order");
                    ui.checkbox(&mut self.project.settings.optimize_order, "Shortest travel")
                        .on_hover_text(
                            "Sew the nearest object next, where that can't change the look, and \
                             connect the strokes of satin letters under the stitching.",
                        );
                    ui.end_row();
                    ui.label("Sew across gaps");
                    ui.add(
                        DragValue::new(&mut self.project.settings.join_gap_mm)
                            .speed(0.05)
                            .range(0.0..=10.0)
                            .suffix(" mm"),
                    )
                    .on_hover_text(
                        "Connect pieces of one thread this close with a visible stitch instead \
                         of a jump. 0 = never.",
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
                ui.label("Combine");
                for (label, how, tip) in MERGES {
                    if ui.button(label).on_hover_text(tip).clicked() {
                        self.merge_selected(how);
                    }
                }
            });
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
        let mut picked_font = None;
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
                    let font_name = match font_file.as_ref() {
                        Some(f) => self
                            .assets
                            .get(f)
                            .and_then(|b| stitched_up_core::text::font_name(b))
                            .unwrap_or_else(|| "Font file".into()),
                        None => Font::ALL
                            .iter()
                            .find(|f| f.0 == *font)
                            .map_or("", |f| f.1)
                            .into(),
                    };
                    egui::ComboBox::from_id_salt("font")
                        .selected_text(font_name)
                        .width(170.0)
                        .truncate()
                        .height(360.0)
                        .show_ui(ui, |ui| {
                            for (f, name) in Font::ALL {
                                let on = font_file.is_none() && *font == f;
                                if ui.selectable_label(on, name).clicked() {
                                    *font = f;
                                    *font_file = None;
                                }
                            }
                            ui.separator();
                            match self.fonts.list(ui.ctx()) {
                                Some(list) => {
                                    ui.weak("On this computer");
                                    for (name, path) in list.iter() {
                                        if ui.selectable_label(false, name).clicked() {
                                            picked_font = Some(path.clone());
                                        }
                                    }
                                }
                                None => {
                                    ui.weak("Looking for installed fonts...");
                                }
                            }
                        });
                    ui.end_row();
                    ui.label("Font file");
                    ui.horizontal(|ui| {
                        match font_file.as_deref() {
                            Some(f) => {
                                let name = if self.assets.contains_key(f) {
                                    "Saved in the project".to_string()
                                } else {
                                    std::path::Path::new(f).file_name().map_or_else(
                                        || f.to_string(),
                                        |n| n.to_string_lossy().into_owned(),
                                    )
                                };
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
                            picked_font = Some(picked);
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
                Geometry::Curve { paths } => {
                    ui.label("Curve");
                    ui.label(format!(
                        "{} nodes in {} path(s)",
                        paths.iter().map(|p| p.nodes.len()).sum::<usize>(),
                        paths.len()
                    ));
                    ui.end_row();
                    if let [path] = paths.as_mut_slice() {
                        ui.label("Closed");
                        ui.checkbox(&mut path.closed, "");
                        ui.end_row();
                    }
                    let total: usize = paths.iter().map(|p| p.nodes.len()).sum();
                    if let Some(n) = self.node.filter(|&n| n < total) {
                        ui.label(format!("Node {}", n + 1));
                        ui.horizontal(|ui| {
                            let smooth = edit::is_smooth(paths, n);
                            if ui.selectable_label(smooth, "Smooth").clicked() {
                                edit::make_smooth(paths, n);
                            }
                            if ui.selectable_label(!smooth, "Corner").clicked() {
                                edit::make_corner(paths, n);
                            }
                            if ui
                                .button("Split here")
                                .on_hover_text("Open a closed path at this node, or cut an open one in two")
                                .clicked()
                                && edit::split_at(paths, n)
                            {
                                self.node = None;
                            }
                        });
                        ui.end_row();
                    }
                    if paths.iter().any(|p| !p.closed) {
                        ui.label("");
                        let open = paths.iter().filter(|p| !p.closed).count();
                        let label = if open >= 2 { "Join nearest ends" } else { "Close path" };
                        if ui
                            .button(label)
                            .on_hover_text("Join the two open paths whose ends are nearest, or close the only open one")
                            .clicked()
                        {
                            edit::join_paths(paths);
                            self.node = None;
                        }
                        ui.end_row();
                    }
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
        let names = [
            "Running",
            "Satin",
            "Fill",
            "Cross-stitch",
            "Sequins",
            "Appliqué",
        ];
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
                    style,
                    motif,
                    motif_mm,
                } => {
                    choice(
                        ui,
                        "Line",
                        "run_style",
                        style,
                        &[
                            (RunStyle::Plain, "Plain"),
                            (RunStyle::Bean, "Bean (triple)"),
                            (RunStyle::Chain, "Chain"),
                            (RunStyle::Motif, "Motif"),
                        ],
                    );
                    if *style == RunStyle::Motif {
                        choice(ui, "Motif", "run_motif", motif, &MOTIFS);
                        mm_range(ui, "Motif size", motif_mm, 1.0, 50.0);
                    } else {
                        mm_range(ui, "Stitch length", length_mm, 0.5, 12.0);
                    }
                    if is_text {
                        ui.label("Text");
                        ui.checkbox(centerline, "Single line").on_hover_text(
                            "Sew down the middle of each stroke, not around the letters.",
                        );
                        ui.end_row();
                    }
                }
                StitchSpec::Cross {
                    size_mm,
                    angle_deg,
                    partial,
                } => {
                    mm_range(ui, "Cell size", size_mm, 0.5, 8.0);
                    degrees(ui, "Grid angle", angle_deg);
                    ui.label("Edges");
                    ui.checkbox(partial, "Half and quarter stitches");
                    ui.end_row();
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
                        RichText::new("Writes placement points only: JEF has no sequin commands.")
                            .small()
                            .weak(),
                    );
                    ui.end_row();
                }
                StitchSpec::Applique {
                    width_mm,
                    density_mm,
                    guide_color,
                    tack,
                    offset_mm,
                } => {
                    mm_range(ui, "Cover width", width_mm, 0.5, 8.0);
                    mm_range(ui, "Density", density_mm, 0.15, 2.0);
                    mm_range(ui, "Cover offset", offset_mm, -5.0, 5.0);
                    choice(
                        ui,
                        "Tack-down",
                        "tack",
                        tack,
                        &[
                            (TackStyle::Run, "Running line"),
                            (TackStyle::Zigzag, "Zig-zag"),
                        ],
                    );
                    own_color(ui, "Guide thread", guide_color);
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
                    underlay_edge,
                    outline,
                    border_mm,
                    border_density_mm,
                    border_underlay,
                    border_color,
                    style,
                    angle_end_deg,
                    stagger,
                    density_end_mm,
                    inset_mm,
                    motif,
                    motif_mm,
                } => {
                    choice(
                        ui,
                        "Style",
                        "fill_style",
                        style,
                        &[
                            (FillStyle::Tatami, "Rows (tatami)"),
                            (FillStyle::Contour, "Contour (inward loops)"),
                            (FillStyle::Spiral, "Spiral"),
                            (FillStyle::Motif, "Motif"),
                        ],
                    );
                    if *style == FillStyle::Motif {
                        choice(ui, "Motif", "fill_motif", motif, &MOTIFS);
                        mm_range(ui, "Motif size", motif_mm, 1.0, 50.0);
                        degrees(ui, "Angle", angle_deg);
                    } else {
                        mm_range(ui, "Row spacing", density_mm, 0.15, 5.0);
                    }
                    if *style == FillStyle::Tatami {
                        opt_mm(
                            ui,
                            "Spacing fades to",
                            density_end_mm,
                            *density_mm,
                            0.15,
                            5.0,
                        );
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
                    ui.horizontal(|ui| {
                        ui.checkbox(underlay, "Crosswise layer");
                        ui.checkbox(underlay_edge, "Edge run").on_hover_text(
                            "A running stitch just inside the outline, sewn first, for crisp edges",
                        );
                    });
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
                    mm_range(ui, "Edge inset", inset_mm, -2.0, 10.0);
                    mm_range(ui, "Satin border", border_mm, 0.0, 6.0);
                    if *border_mm > 0.0 {
                        opt_mm(
                            ui,
                            "Border spacing",
                            border_density_mm,
                            *density_mm,
                            0.15,
                            2.0,
                        );
                        ui.label("Border underlay");
                        ui.checkbox(border_underlay, "Sew underlay");
                        ui.end_row();
                    }
                    if *outline || *border_mm > 0.0 {
                        own_color(ui, "Border thread", border_color);
                    }
                }
            });
        Grid::new("object-pull").num_columns(2).show(ui, |ui| {
            opt_mm(
                ui,
                "Pull compensation",
                &mut obj.pull_mm,
                settings.pull_compensation_mm,
                -1.0,
                2.0,
            );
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
        if let Some(font) = picked_font {
            self.use_font_file(i, &font);
        }
    }

    fn palette_section(&mut self, ui: &mut Ui) {
        self.thread_list(ui);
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
        picked = swatches(ui, shown).or(picked);
        if let Some(index) = picked {
            self.color = index;
            for i in self.all_selected() {
                self.project.objects[i].color = ColorSpec::Jef { jef: index };
            }
        }
    }

    /// The threads the design needs, with their match in another brand's chart.
    fn thread_list(&mut self, ui: &mut Ui) {
        use stitched_up_core::threads::Chart;
        let threads: Vec<u8> = self
            .preview
            .compiled
            .as_ref()
            .map(|c| c.design.threads.clone())
            .unwrap_or_default();
        egui::CollapsingHeader::new("Threads needed").show(ui, |ui| {
            let now = self.project.thread_chart.as_ref().map(|c| c.name.clone());
            ui.horizontal(|ui| {
                ui.label("Match to");
                egui::ComboBox::from_id_salt("thread-chart")
                    .selected_text(now.as_deref().unwrap_or("Janome"))
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(now.is_none(), "Janome").clicked() {
                            self.project.thread_chart = None;
                        }
                        let is_brother = now.as_deref() == Some("Brother");
                        if ui.selectable_label(is_brother, "Brother").clicked() {
                            self.project.thread_chart = Some(Chart::brother());
                        }
                        if ui
                            .button("Load a chart...")
                            .on_hover_text(
                                "A .csv with a number, a name and a #rrggbb color per line, or a GIMP .gpl palette",
                            )
                            .clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter("Thread chart", &["csv", "txt", "tsv", "gpl"])
                                .pick_file()
                        {
                            self.load_chart(&path);
                        }
                    });
            });
            // Each thread once, in the order it is first needed.
            let mut seen = Vec::new();
            for t in threads {
                if seen.contains(&t) {
                    continue;
                }
                seen.push(t);
                let Some(c) = jef::palette::color(t) else {
                    continue;
                };
                let chart = self.project.thread_chart.as_ref();
                let near = chart.and_then(|k| k.nearest(c.rgb));
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, thread_color(t));
                    if let Some(n) = near {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        let [red, g, b] = n.rgb;
                        ui.painter()
                            .rect_filled(r, 2.0, Color32::from_rgb(red, g, b));
                    }
                    let name = format!("{} ({})", c.name, c.code);
                    match near {
                        Some(n) => ui.label(n.label()).on_hover_text(format!("Janome {name}")),
                        None => ui.label(name),
                    };
                });
            }
        });
    }

    /// Use the thread chart in a file.
    pub fn load_chart(&mut self, path: &std::path::Path) {
        let name = path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let chart = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| stitched_up_core::threads::Chart::parse(&name, &t));
        match chart {
            Ok(c) => {
                self.say(format!("{}: {} threads", c.name, c.threads.len()), false);
                self.project.thread_chart = Some(c);
            }
            Err(e) => self.say(format!("Could not use {}: {e}", path.display()), true),
        }
    }
}
