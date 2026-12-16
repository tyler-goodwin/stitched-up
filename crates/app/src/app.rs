//! Application state, file handling and the per-frame update loop.

use crate::edit;
use crate::view::View;
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, Pos2};
use std::path::{Path, PathBuf};
use stitched_up_core::model::{CURRENT_VERSION, HoopSpec, Project, Settings};
use stitched_up_core::{Compiled, Error, Stats, compile, preview};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Rect,
    Ellipse,
    Polyline,
    Text,
}

/// An action that would discard unsaved changes, held until the user confirms.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pending {
    New,
    Open,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ViewMode {
    /// Vector shapes only.
    Design,
    /// Compiled stitches only.
    Stitches,
    /// Stitches over faint shapes.
    Both,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drag {
    None,
    Pan,
    Move,
    Create { start: [f64; 2] },
}

/// One connected run of stitches, pre-converted for drawing. Points are in world mm.
pub struct DrawPath {
    pub color: Color32,
    pub pts: Vec<Pos2>,
    pub lo: Pos2,
    pub hi: Pos2,
}

/// The compiled result of the current project, cached until the project changes.
#[derive(Default)]
pub struct Preview {
    pub paths: Vec<DrawPath>,
    pub stats: Option<Stats>,
    pub warnings: Vec<String>,
    /// Why the project can't currently be compiled; `paths` then shows the last good result.
    pub error: Option<String>,
    pub compiled: Option<Compiled>,
}

#[derive(Default)]
pub struct Args {
    pub file: Option<PathBuf>,
    /// Render to this PNG without opening a window, then exit.
    pub render: Option<PathBuf>,
    /// Size for `render`, in pixels.
    pub size: Option<(usize, usize)>,
    pub select: Option<usize>,
    pub mode: Option<ViewMode>,
}

pub struct App {
    pub project: Project,
    pub path: Option<PathBuf>,
    pub modified: bool,
    undo: Vec<Project>,
    redo: Vec<Project>,
    /// True from the first change of a pointer gesture until the button is released, so a
    /// whole drag becomes one undo step.
    in_gesture: bool,
    /// Set when the project was replaced wholesale (undo, open, new), which must not be
    /// recorded as an edit.
    suppress_history: bool,
    pub selected: Option<usize>,
    pub tool: Tool,
    pub mode: ViewMode,
    pub show_grid: bool,
    pub view: View,
    pub need_fit: bool,
    pub drag: Drag,
    /// Points of the polyline being drawn.
    pub pending: Vec<[f64; 2]>,
    /// World position of the pointer over the canvas, if any.
    pub cursor: Option<[f64; 2]>,
    /// Screen rect of the canvas as of the last frame.
    pub canvas_rect: egui::Rect,
    /// Palette index used for newly created shapes.
    pub color: u8,
    pub preview: Preview,
    pub message: Option<(String, bool)>,
    /// Set while the "save changes?" dialog is open.
    pub confirm: Option<Pending>,
    /// The window may close without asking (set once the user has decided).
    allow_close: bool,
    quit: bool,
    last_title: String,
}

pub fn blank_project() -> Project {
    Project {
        version: CURRENT_VERSION,
        name: String::new(),
        hoop: HoopSpec::default(),
        settings: Settings::default(),
        objects: Vec::new(),
    }
}

impl App {
    pub fn new(_cc: &eframe::CreationContext<'_>, args: Args) -> App {
        App::from_args(args)
    }

    pub fn from_args(args: Args) -> App {
        let mut app = App {
            project: blank_project(),
            path: None,
            modified: false,
            undo: Vec::new(),
            redo: Vec::new(),
            in_gesture: false,
            suppress_history: false,
            selected: None,
            tool: Tool::Select,
            mode: args.mode.unwrap_or(ViewMode::Both),
            show_grid: true,
            view: View::default(),
            need_fit: true,
            drag: Drag::None,
            pending: Vec::new(),
            cursor: None,
            canvas_rect: egui::Rect::NOTHING,
            color: 10, // Red
            preview: Preview::default(),
            message: None,
            confirm: None,
            allow_close: false,
            quit: false,
            last_title: String::new(),
        };
        if let Some(file) = &args.file {
            app.open_path(file);
        }
        app.selected = args.select.filter(|&i| i < app.project.objects.len());
        app
    }

    // ---- history ---------------------------------------------------------------------

    fn replace_project(&mut self, project: Project) {
        self.project = project;
        self.selected = None;
        self.pending.clear();
        self.suppress_history = true;
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(self.project.clone());
            self.project = prev;
            self.suppress_history = true;
            self.modified = true;
            self.clamp_selection();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(self.project.clone());
            self.project = next;
            self.suppress_history = true;
            self.modified = true;
            self.clamp_selection();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn clamp_selection(&mut self) {
        if self
            .selected
            .is_some_and(|i| i >= self.project.objects.len())
        {
            self.selected = None;
        }
    }

    /// Called when the project differs from the start of the frame.
    fn on_changed(&mut self, before: Project) {
        if self.suppress_history {
            self.suppress_history = false;
        } else {
            if !self.in_gesture {
                self.undo.push(before);
                if self.undo.len() > 200 {
                    self.undo.remove(0);
                }
                self.redo.clear();
                self.in_gesture = true;
            }
            self.modified = true;
        }
        self.clamp_selection();
        self.recompile();
    }

    // ---- compile ---------------------------------------------------------------------

    pub fn recompile(&mut self) {
        match compile(&self.project) {
            Ok(c) => {
                let paths = preview::paths(&c.design)
                    .into_iter()
                    .map(|p| {
                        let rgb = c
                            .design
                            .threads
                            .get(p.thread)
                            .and_then(|&t| jef::palette::color(t))
                            .map_or(0, |c| c.rgb);
                        let pts: Vec<Pos2> = p
                            .points
                            .iter()
                            .map(|q| Pos2::new(q[0] as f32, q[1] as f32))
                            .collect();
                        let (mut lo, mut hi) = (pts[0], pts[0]);
                        for q in &pts {
                            lo = lo.min(*q);
                            hi = hi.max(*q);
                        }
                        DrawPath {
                            color: Color32::from_rgb(
                                (rgb >> 16) as u8,
                                (rgb >> 8) as u8,
                                rgb as u8,
                            ),
                            pts,
                            lo,
                            hi,
                        }
                    })
                    .collect();
                self.preview = Preview {
                    paths,
                    stats: Some(c.stats.clone()),
                    warnings: c.warnings.clone(),
                    error: None,
                    compiled: Some(c),
                };
            }
            Err(Error::Empty) => self.preview = Preview::default(),
            Err(e) => {
                // Keep showing the last good stitches while the user fixes the problem.
                self.preview.error = Some(e.to_string());
                self.preview.stats = None;
                self.preview.warnings.clear();
                self.preview.compiled = None;
            }
        }
    }

    // ---- files -----------------------------------------------------------------------

    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.message = Some((text.into(), error));
    }

    /// Do `action`, asking first if that would lose unsaved changes.
    pub fn request(&mut self, action: Pending) {
        if self.modified {
            self.confirm = Some(action);
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: Pending) {
        match action {
            Pending::New => self.new_project(),
            Pending::Open => self.open_dialog(),
            Pending::Quit => {
                self.allow_close = true;
                self.quit = true;
            }
        }
    }

    /// "Save" in the dialog: save, then carry on if that worked (a cancelled save dialog or a
    /// write error leaves the question open).
    pub fn confirm_save(&mut self) {
        if let Some(action) = self.confirm.take() {
            self.save();
            if self.modified {
                self.confirm = Some(action);
            } else {
                self.perform(action);
            }
        }
    }

    pub fn confirm_discard(&mut self) {
        if let Some(action) = self.confirm.take() {
            self.modified = false;
            self.perform(action);
        }
    }

    pub fn confirm_cancel(&mut self) {
        self.confirm = None;
    }

    pub fn new_project(&mut self) {
        self.replace_project(blank_project());
        self.path = None;
        self.modified = false;
        self.undo.clear();
        self.redo.clear();
        self.need_fit = true;
        self.message = None;
    }

    pub fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("stitched-up project", &["json"])
            .pick_file()
        {
            self.open_path(&path);
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        let result = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|s| Project::from_json(&s).map_err(|e| e.to_string()));
        match result {
            Ok(project) => {
                self.replace_project(project);
                self.path = Some(path.to_owned());
                self.modified = false;
                self.undo.clear();
                self.redo.clear();
                self.need_fit = true;
                self.message = None;
                self.recompile();
            }
            Err(e) => self.say(format!("Could not open {}: {e}", path.display()), true),
        }
    }

    pub fn save(&mut self) {
        match self.path.clone() {
            Some(path) => self.save_to(&path),
            None => self.save_as(),
        }
    }

    pub fn save_as(&mut self) {
        let name = if self.project.name.is_empty() {
            "design"
        } else {
            &self.project.name
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("stitched-up project", &["json"])
            .set_file_name(format!("{name}.json"))
            .save_file()
        {
            self.save_to(&path);
        }
    }

    fn save_to(&mut self, path: &Path) {
        let result = self
            .project
            .to_json()
            .map_err(|e| e.to_string())
            .and_then(|json| std::fs::write(path, json).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                self.path = Some(path.to_owned());
                self.modified = false;
                self.say(format!("Saved {}", path.display()), false);
            }
            Err(e) => self.say(format!("Could not save: {e}"), true),
        }
    }

    pub fn export_jef(&mut self) {
        let Some(compiled) = &self.preview.compiled else {
            self.say(
                "Nothing to export: the design is empty or has errors.",
                true,
            );
            return;
        };
        let stem = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| (!self.project.name.is_empty()).then(|| self.project.name.clone()))
            .unwrap_or_else(|| "design".into());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Janome JEF", &["jef"])
            .set_file_name(format!("{stem}.jef"))
            .save_file()
        else {
            return;
        };
        let result = compiled
            .to_jef(None)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.say(format!("Exported {}", path.display()), false),
            Err(e) => self.say(format!("Export failed: {e}"), true),
        }
    }

    // ---- shortcuts -------------------------------------------------------------------

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let cmd = |k| KeyboardShortcut::new(Modifiers::COMMAND, k);
        let cmd_shift = |k| KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, k);
        let (save, open, export, undo, redo, redo_alt, new) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&cmd(Key::S)),
                i.consume_shortcut(&cmd(Key::O)),
                i.consume_shortcut(&cmd(Key::E)),
                i.consume_shortcut(&cmd(Key::Z)),
                i.consume_shortcut(&cmd_shift(Key::Z)),
                i.consume_shortcut(&cmd(Key::Y)),
                i.consume_shortcut(&cmd(Key::N)),
            )
        });
        if save {
            self.save();
        }
        if open {
            self.request(Pending::Open);
        }
        if export {
            self.export_jef();
        }
        if new {
            self.request(Pending::New);
        }
        if redo || redo_alt {
            self.redo();
        } else if undo {
            self.undo();
        }

        // Plain keys must not fire while typing in a text field.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let (delete, escape, enter, home) = ctx.input(|i| {
            (
                i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Home),
            )
        });
        if delete {
            self.delete_selected();
        }
        if escape {
            self.pending.clear();
            self.tool = Tool::Select;
        }
        if enter {
            self.finish_polyline();
        }
        if home {
            self.need_fit = true;
        }
    }

    // ---- object operations -----------------------------------------------------------

    pub fn delete_selected(&mut self) {
        if let Some(i) = self.selected.take()
            && i < self.project.objects.len()
        {
            self.project.objects.remove(i);
        }
    }

    pub fn duplicate_selected(&mut self) {
        if let Some(i) = self.selected {
            let mut copy = self.project.objects[i].clone();
            copy.geometry.translate(5.0, 5.0);
            copy.id = None;
            self.project.objects.insert(i + 1, copy);
            self.selected = Some(i + 1);
        }
    }

    pub fn move_selected(&mut self, down: bool) {
        let Some(i) = self.selected else { return };
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if j < self.project.objects.len() {
            self.project.objects.swap(i, j);
            self.selected = Some(j);
        }
    }

    pub fn add_object(&mut self, geometry: stitched_up_core::model::Geometry) {
        self.project
            .objects
            .push(edit::new_object(geometry, self.color));
        self.selected = Some(self.project.objects.len() - 1);
        self.tool = Tool::Select;
    }

    /// Place a new text object whose first baseline starts at `at`.
    pub fn add_text_at(&mut self, at: [f64; 2]) {
        self.add_object(stitched_up_core::model::Geometry::Text {
            text: "Text".into(),
            x: at[0],
            y: at[1],
            height_mm: 10.0,
            font: Default::default(),
            align: Default::default(),
            letter_spacing_mm: 0.0,
        });
    }

    pub fn finish_polyline(&mut self) {
        let mut pts = std::mem::take(&mut self.pending);
        pts.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.05);
        if self.tool == Tool::Polyline && pts.len() >= 2 {
            self.add_object(stitched_up_core::model::Geometry::Polyline {
                points: pts,
                closed: false,
            });
        }
    }

    // ---- frame -----------------------------------------------------------------------

    /// Window title as plain text: the file (or project) name, a note if there are unsaved
    /// changes, then the app name.
    pub fn window_title(&self) -> String {
        let name = self
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .or_else(|| (!self.project.name.is_empty()).then(|| self.project.name.clone()))
            .unwrap_or_else(|| "Untitled design".into());
        let unsaved = if self.modified {
            " (unsaved changes)"
        } else {
            ""
        };
        format!("{name}{unsaved} \u{2014} Stitched Up")
    }
}

impl App {
    /// One frame of the whole UI. Separate from the `eframe::App` impl so tests can drive it.
    pub fn frame_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if !ctx.input(|i| i.pointer.any_down()) {
            self.in_gesture = false;
        }
        let before = self.project.clone();

        if ctx.input(|i| i.viewport().close_requested()) && self.modified && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        self.shortcuts(&ctx);
        self.menu_bar(ui);
        self.status_bar(ui);
        self.left_panel(ui);
        self.right_panel(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.canvas(ui));
        self.confirm_dialog(&ctx);
        if self.quit {
            self.quit = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if self.project != before {
            self.on_changed(before);
        }
        let title = self.window_title();
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame_ui(ui);
    }
}
