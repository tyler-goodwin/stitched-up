//! Application state, file handling and the per-frame update loop.

use crate::edit;
use crate::view::View;
use eframe::egui::{self, Color32, Key, KeyboardShortcut, Modifiers, Pos2};
use std::path::{Path, PathBuf};
use stitched_up_core::formats::Format;
use stitched_up_core::model::{CURRENT_VERSION, Geometry, HoopSpec, Project, Settings, StitchSpec};
use stitched_up_core::{Compiled, Stats};

/// State of an in-progress move of the selection; see `App::move_drag`.
#[derive(Clone, Debug)]
pub struct MoveDrag {
    pub originals: Vec<(usize, stitched_up_core::model::Geometry)>,
    pub origin: [f64; 2],
    pub top_left: [f64; 2],
    pub bottom_right: [f64; 2],
}

/// An in-place change to the selection's shape.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Transform {
    /// Degrees, clockwise on screen.
    Rotate(f64),
    FlipHorizontal,
    FlipVertical,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Select,
    Rect,
    Ellipse,
    /// Drag out the box of a ready-made shape.
    Shape(edit::ShapeKind),
    Polyline,
    /// Like `Polyline`, but a smooth curve is drawn through the points.
    Curve,
    Text,
    /// Drag between two points to read their distance.
    Measure,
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
    /// Dragging a handle of the selected object; see `App::handle_drag`.
    Handle,
    /// Dragging the rotate handle of the selection; see `App::group_rotate`.
    Rotate,
    Create {
        start: [f64; 2],
    },
    /// Dragging guide `idx` of the project (a new one starts at the ruler).
    Guide {
        idx: usize,
    },
    /// Dragging out a measurement from `start`; see `App::measure`.
    Measure {
        start: [f64; 2],
    },
    /// Dragging a selection box over empty canvas. `additive` (Shift) keeps the current selection.
    Marquee {
        start: [f64; 2],
        additive: bool,
    },
    /// Moving reference layer `idx`: the pointer started at `grab` with the layer at `start`.
    RefMove {
        idx: usize,
        grab: [f64; 2],
        start: [f64; 2],
    },
    /// Turning reference layer `idx` about `center`, grabbed at `grab` with its angle at `start`.
    RefRotate {
        idx: usize,
        center: [f64; 2],
        grab: [f64; 2],
        start: f64,
    },
    /// Scaling reference layer `idx` about `center` by a corner: `grab_dist` is the corner's
    /// starting distance from the center and `start_scale` the scale then.
    RefScale {
        idx: usize,
        center: [f64; 2],
        grab_dist: f64,
        start_scale: f64,
    },
}

/// State of a drag on the rotate handle.
#[derive(Clone)]
pub struct GroupRotate {
    pub pivot: [f64; 2],
    pub grab: [f64; 2],
    pub originals: Vec<(usize, stitched_up_core::model::Geometry)>,
}

/// One connected run of stitches, pre-converted for drawing. Points are in world mm.
pub struct DrawPath {
    pub color: Color32,
    pub pts: Vec<Pos2>,
    pub lo: Pos2,
    pub hi: Pos2,
    /// Index of the path's thread block.
    pub block: usize,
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
    /// Triangles (world mm) for each filled object that egui can't fill itself (concave shapes,
    /// holes, text); `None` for other objects. Indexed like `project.objects`.
    pub fills: Vec<Option<Vec<[[f64; 2]; 3]>>>,
    /// Goes up every time `paths` is replaced, so cached drawings know they are stale.
    pub generation: u64,
}

impl Preview {
    /// Needle drops in the drawn paths, which is what the stitch player counts.
    pub fn stitch_count(&self) -> usize {
        self.paths.iter().map(|p| p.pts.len()).sum()
    }
}

/// The stitch player: shows the design as it is sewn, up to stitch `at`.
#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    pub at: f64,
    pub playing: bool,
    /// Stitches per second.
    pub speed: f64,
}

#[derive(Default)]
pub struct Args {
    pub file: Option<PathBuf>,
    /// Render to this PNG without opening a window, then exit.
    pub render: Option<PathBuf>,
    /// Size for `render`, in pixels.
    pub size: Option<(usize, usize)>,
    /// Objects to select at startup (`--select 0,2`); the last is the primary one.
    pub select: Vec<usize>,
    pub mode: Option<ViewMode>,
    /// Open the stitch player paused at this stitch.
    pub stitch: Option<usize>,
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
    /// The primary selected object (shown in the inspector and given handles).
    pub selected: Option<usize>,
    /// The group being worked inside (double-click a group to enter it): clicks then select its
    /// members rather than the whole group.
    pub entered_group: Option<u32>,
    /// Text in the hex color box.
    pub hex_input: String,
    /// Degrees in the inspector's Rotate box.
    pub rotate_by: f64,
    /// Further selected objects beyond `selected` (Shift/Ctrl-click). Empty for a single
    /// selection; anything else treats the selection as a group.
    pub extra: std::collections::BTreeSet<usize>,
    /// Objects copied with Ctrl+C / Ctrl+X, pasted with Ctrl+V.
    pub clipboard: Vec<stitched_up_core::model::Object>,
    /// How many times the current clipboard has been pasted (each paste is offset further).
    paste_count: u32,
    pub tool: Tool,
    pub mode: ViewMode,
    pub show_grid: bool,
    /// The mark at the hoop's center, and lines through it.
    pub show_center: bool,
    /// Fonts found on this computer.
    pub fonts: crate::fonts::Installed,
    /// Rulers along the top and left of the canvas (guides are dragged out of them).
    pub show_rulers: bool,
    /// The last measurement made with the measure tool: its two end points, in mm.
    pub measure: Option<([f64; 2], [f64; 2])>,
    /// Lines the current drag can snap to (guides and other objects' edges), fixed at drag start.
    pub snap_targets: Vec<stitched_up_core::model::Guide>,
    /// Boxes of the objects a move can snap equal gaps to.
    pub snap_boxes: Vec<crate::edit::Bounds>,
    /// The snap lines the drag is currently locked to, drawn while dragging.
    pub snap_hits: Vec<stitched_up_core::model::Guide>,
    pub view: View,
    pub need_fit: bool,
    pub drag: Drag,
    /// The handle being dragged and the geometry as it was when the drag began.
    pub handle_drag: Option<(crate::edit::Handle, stitched_up_core::model::Geometry)>,
    /// A group-box handle being dragged: the handle and each selected object's original shape.
    pub group_resize: Option<(
        crate::edit::Handle,
        Vec<(usize, stitched_up_core::model::Geometry)>,
    )>,
    /// How far the corner being dragged is from the pointer (the corner handles of polylines and
    /// curves sit a little outside the shape).
    pub grab_offset: [f64; 2],
    /// A selection being rotated: the pivot (center of its box), the world point where
    /// the drag grabbed the handle, and each object's original shape.
    pub group_rotate: Option<GroupRotate>,
    /// The angle of the rotation in progress, for the on-canvas readout.
    pub rotate_deg: f64,
    /// Files the project refers to (reference layers), by asset name. They are kept outside
    /// `project` so cloning the project for undo doesn't copy them, and are written into the
    /// single-file container on save.
    pub assets: std::collections::BTreeMap<String, Vec<u8>>,
    pub ref_cache: crate::refs::RefCache,
    /// The reference layer being moved and sized on the canvas, if any.
    pub ref_adjust: Option<usize>,
    /// Settings for turning a picture into stitches.
    pub digitize: stitched_up_core::digitize::Options,
    /// A picture reference to digitize at the start of the next frame.
    pub pending_digitize: Option<usize>,
    /// While moving a selection: the geometry of each moved object as it was when the drag began,
    /// where the pointer started (world mm), and the top-left of the selection's bounding box.
    /// Moves are computed from this, so snapping doesn't accumulate error.
    pub move_drag: Option<MoveDrag>,
    /// Snap points to the visible grid (hold Alt to bypass).
    pub snap: bool,
    /// Where recent files and the autosave live; `None` means nothing is remembered.
    pub store: Option<crate::persist::Store>,
    /// Recently opened or saved projects, newest first.
    pub recent: Vec<PathBuf>,
    /// A file chosen from the recent list, waiting for the unsaved-changes question.
    pending_open: Option<PathBuf>,
    /// An SVG to import at the start of the next frame, so change detection sees the edit.
    pub pending_svg: Option<PathBuf>,
    /// The list row being dragged to a new position in the object list.
    pub list_drag: Option<usize>,
    /// Where each row of the object list was drawn last frame (for drag targets and tests).
    pub list_rows: Vec<eframe::egui::Rect>,
    /// Where each row's hide button was drawn last frame (for tests).
    pub list_eyes: Vec<eframe::egui::Rect>,
    /// An autosave left behind by a session that didn't exit cleanly, awaiting a decision.
    pub recover: Option<(stitched_up_core::store::Container, Option<PathBuf>)>,
    /// Seconds between autosaves of a modified project.
    pub autosave_interval: f64,
    last_autosave: f64,
    autosave_due: bool,
    /// Whether Alt was held on the last canvas frame (it bypasses snapping).
    pub alt_held: bool,
    /// Points of the polyline being drawn.
    pub pending: Vec<[f64; 2]>,
    /// World position of the pointer over the canvas, if any.
    pub cursor: Option<[f64; 2]>,
    /// Screen rect of the canvas as of the last frame.
    pub canvas_rect: egui::Rect,
    /// Palette index used for newly created shapes.
    pub color: u8,
    pub preview: Preview,
    pub compiler: crate::compiler::Compiler,
    /// Compile slow designs on a worker thread. Off when rendering headlessly, which needs the
    /// result within the frame.
    pub background_compile: bool,
    /// The stitch player, while it is open.
    pub player: Option<Player>,
    /// Draw stitches as shaded thread instead of flat lines.
    pub thread_look: bool,
    pub stitch_cache: std::cell::RefCell<crate::canvas::StitchCache>,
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
        settings: Settings {
            // New designs save thread by default; files without the field keep the old behavior.
            knockout: true,
            group_colors: true,
            satin_split_mm: 7.0,
            auto_underlay_mm: 3.5,
            smart_travel: true,
            optimize_order: true,
            trim_jumps: true,
            ..Settings::default()
        },
        guides: Vec::new(),
        references: Vec::new(),
        group_parents: Default::default(),
        thread_chart: None,
        objects: Vec::new(),
    }
}

impl App {
    pub fn new(_cc: &eframe::CreationContext<'_>, args: Args) -> App {
        let mut app = App::from_args(args);
        app.background_compile = true;
        if let Some(dir) = crate::persist::config_dir() {
            app.enable_persistence(crate::persist::Store::new(dir));
        }
        app
    }

    /// Start remembering recent files and autosaving to `store`, and pick up any autosave that a
    /// previous session left behind (offered to the user as a recovery prompt).
    pub fn enable_persistence(&mut self, store: crate::persist::Store) {
        self.recent = store.load_recent();
        self.recover = store
            .read_autosave()
            .and_then(|(bytes, origin)| {
                stitched_up_core::store::open(&bytes)
                    .ok()
                    .map(|c| (c, origin))
            });
        self.store = Some(store);
    }

    fn remember(&mut self, path: &Path) {
        crate::persist::push_recent(&mut self.recent, path.to_owned());
        if let Some(store) = &self.store {
            let _ = store.save_recent(&self.recent);
        }
    }

    /// The project matches what's on disk (or is brand new): nothing left to recover.
    fn mark_clean(&mut self) {
        self.modified = false;
        self.autosave_due = false;
        if let Some(store) = &self.store {
            store.clear_autosave();
        }
    }

    /// Open a file from the recent list (asking about unsaved changes first).
    pub fn request_open_path(&mut self, path: PathBuf) {
        self.pending_open = Some(path);
        self.request(Pending::Open);
    }

    /// Accept the recovered project.
    pub fn recover_accept(&mut self) {
        if let Some((container, origin)) = self.recover.take() {
            self.assets = container.assets;
            self.ref_cache = Default::default();
            self.replace_project(container.project);
            self.path = origin;
            self.modified = true;
            self.undo.clear();
            self.redo.clear();
            self.need_fit = true;
            self.recompile();
        }
    }

    pub fn recover_discard(&mut self) {
        self.recover = None;
        if let Some(store) = &self.store {
            store.clear_autosave();
        }
    }

    /// Write the modified project to the autosave file, at most every `autosave_interval` seconds.
    fn autosave(&mut self, now: f64) {
        if !self.modified || !self.autosave_due || self.recover.is_some() {
            return;
        }
        if now - self.last_autosave < self.autosave_interval {
            return;
        }
        if let (Some(store), Ok(bytes)) = (&self.store, self.project_bytes())
            && store.write_autosave(&bytes, self.path.as_deref()).is_ok()
        {
            self.autosave_due = false;
            self.last_autosave = now;
        }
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
            entered_group: None,
            hex_input: String::new(),
            rotate_by: 15.0,
            extra: Default::default(),
            clipboard: Vec::new(),
            paste_count: 0,
            tool: Tool::Select,
            mode: args.mode.unwrap_or(ViewMode::Both),
            show_grid: true,
            show_center: true,
            fonts: Default::default(),
            show_rulers: true,
            measure: None,
            snap_targets: Vec::new(),
            snap_boxes: Vec::new(),
            snap_hits: Vec::new(),
            view: View::default(),
            need_fit: true,
            drag: Drag::None,
            handle_drag: None,
            group_resize: None,
            assets: Default::default(),
            ref_cache: Default::default(),
            ref_adjust: None,
            digitize: Default::default(),
            pending_digitize: None,
            grab_offset: [0.0; 2],
            group_rotate: None,
            rotate_deg: 0.0,
            move_drag: None,
            snap: false,
            store: None,
            recent: Vec::new(),
            pending_open: None,
            pending_svg: None,
            list_drag: None,
            list_rows: Vec::new(),
            list_eyes: Vec::new(),
            recover: None,
            autosave_interval: 20.0,
            last_autosave: 0.0,
            autosave_due: false,
            alt_held: false,
            pending: Vec::new(),
            cursor: None,
            canvas_rect: egui::Rect::NOTHING,
            color: 10, // Red
            preview: Preview::default(),
            compiler: Default::default(),
            background_compile: false,
            player: None,
            thread_look: true,
            stitch_cache: Default::default(),
            message: None,
            confirm: None,
            allow_close: false,
            quit: false,
            last_title: String::new(),
        };
        if let Some(file) = &args.file {
            app.open_path(file);
        }
        app.player = args.stitch.map(|at| Player {
            at: at as f64,
            playing: false,
            speed: 400.0,
        });
        let n = app.project.objects.len();
        let mut picks: Vec<usize> = args.select.iter().copied().filter(|&i| i < n).collect();
        app.selected = picks.pop();
        app.extra = picks.into_iter().collect();
        app
    }

    // ---- history ---------------------------------------------------------------------

    fn replace_project(&mut self, project: Project) {
        self.project = project;
        self.entered_group = None;
        self.select_only(None);
        self.pending.clear();
        self.suppress_history = true;
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(self.project.clone());
            self.project = prev;
            self.suppress_history = true;
            self.modified = true;
            self.autosave_due = true;
            self.clamp_selection();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(self.project.clone());
            self.project = next;
            self.suppress_history = true;
            self.modified = true;
            self.autosave_due = true;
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
        let len = self.project.objects.len();
        self.extra.retain(|&i| i < len);
        if self.selected.is_none()
            && let Some(i) = self.extra.pop_last()
        {
            self.selected = Some(i);
        }
    }

    /// Called when the project differs from the start of the frame.
    fn on_changed(&mut self, before: Project, ctx: &egui::Context) {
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
            self.autosave_due = true;
        }
        self.clamp_selection();
        self.compile_changed(ctx);
    }

    // ---- compile ---------------------------------------------------------------------

    /// Compile now and wait for the result.
    pub fn recompile(&mut self) {
        self.compiler.forget();
        let out = crate::compiler::build(&self.project);
        self.compiler.finished();
        self.take_compiled(out);
    }

    fn take_compiled(&mut self, out: crate::compiler::Output) {
        match out.result {
            Ok(Some((c, paths))) => {
                self.preview = Preview {
                    paths,
                    stats: Some(c.stats.clone()),
                    warnings: c.warnings.clone(),
                    error: None,
                    compiled: Some(c),
                    fills: out.fills,
                    generation: self.preview.generation + 1,
                }
            }
            Ok(None) => {
                self.preview = Preview {
                    fills: out.fills,
                    generation: self.preview.generation + 1,
                    ..Preview::default()
                }
            }
            Err(e) => {
                // Keep showing the last good stitches while the user fixes the problem.
                self.preview.error = Some(e);
                self.preview.stats = None;
                self.preview.warnings.clear();
                self.preview.compiled = None;
                self.preview.fills = out.fills;
            }
        }
        let total = self.preview.stitch_count();
        if let Some(p) = &mut self.player {
            p.at = p.at.min(total as f64);
        }
    }

    /// Compile a change: at once for a design that compiles quickly, otherwise on the worker
    /// thread, keeping the old stitches on screen until the new ones arrive.
    fn compile_changed(&mut self, ctx: &egui::Context) {
        if self.background_compile && self.compiler.last_ms() > crate::compiler::SLOW_MS {
            self.compiler.request(&self.project, ctx);
        } else {
            self.recompile();
        }
    }

    /// Pick up stitches finished by the worker since the last frame.
    fn poll_compiler(&mut self) {
        if let Some(out) = self.compiler.poll() {
            self.take_compiled(out);
        }
    }

    // ---- files -----------------------------------------------------------------------

    pub fn say(&mut self, text: impl Into<String>, error: bool) {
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
            Pending::Open => match self.pending_open.take() {
                Some(path) => self.open_path(&path),
                None => self.open_dialog(),
            },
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
            self.mark_clean();
            self.perform(action);
        }
    }

    pub fn confirm_cancel(&mut self) {
        self.confirm = None;
        self.pending_open = None;
    }

    pub fn new_project(&mut self) {
        self.replace_project(blank_project());
        self.path = None;
        self.mark_clean();
        self.undo.clear();
        self.redo.clear();
        self.need_fit = true;
        self.message = None;
    }

    pub fn open_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("stitched-up project", &["json", "stitched"])
            .pick_file()
        {
            self.open_path(&path);
        }
    }

    pub fn import_svg_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("SVG drawing", &["svg"])
            .pick_file()
        {
            self.pending_svg = Some(path);
        }
    }

    /// Add the shapes of an SVG file to the design, centered and fitted to the hoop.
    pub fn import_svg_path(&mut self, path: &Path) {
        let result = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|svg| {
                stitched_up_core::svg::import_into(&mut self.project, &svg)
                    .map_err(|e| e.to_string())
            });
        match result {
            Ok((n, warnings)) => {
                let total = self.project.objects.len();
                self.select_set((total - n..total).collect());
                let note = match warnings.first() {
                    Some(w) => format!("Imported {n} objects. Note: {w}"),
                    None => format!("Imported {n} objects"),
                };
                self.say(note, false);
            }
            Err(e) => self.say(format!("Could not import {}: {e}", path.display()), true),
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        let result = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| stitched_up_core::store::open(&bytes).map_err(|e| e.to_string()));
        match result {
            Ok(container) => {
                self.assets = container.assets;
                self.replace_project(container.project);
                self.path = Some(path.to_owned());
                self.mark_clean();
                self.remember(path);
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
            .add_filter("stitched-up project", &["stitched"])
            .set_file_name(format!("{name}.stitched"))
            .save_file()
        {
            self.save_to(&path);
        }
    }

    /// The project as it is saved: always a `.stitched` container. Only files something still
    /// refers to go in (`self.assets` keeps the rest, so undoing the removal of a reference
    /// still finds its file).
    pub fn project_bytes(&self) -> Result<Vec<u8>, String> {
        let used: std::collections::HashSet<&str> = self
            .project
            .references
            .iter()
            .map(|r| r.asset.as_str())
            .chain(self.project.objects.iter().filter_map(|o| match &o.geometry {
                Geometry::Text { font_file, .. } => font_file.as_deref(),
                _ => None,
            }))
            .collect();
        stitched_up_core::store::write(&stitched_up_core::store::Container {
            project: self.project.clone(),
            assets: self
                .assets
                .iter()
                .filter(|(name, _)| used.contains(name.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        })
        .map_err(|e| e.to_string())
    }

    pub fn save_to(&mut self, path: &Path) {
        // Projects are always saved as .stitched. A project opened from a .json file is saved
        // beside it under the new name, leaving the .json as it was.
        let mut path = path.to_owned();
        let renamed = !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("stitched"));
        if renamed {
            path.set_extension("stitched");
        }
        self.embed_fonts();
        let result = self.project_bytes().and_then(|bytes| {
            stitched_up_core::store::save_atomic(&path, &bytes).map_err(|e| e.to_string())
        });
        let path = path.as_path();
        match result {
            Ok(()) => {
                self.path = Some(path.to_owned());
                self.mark_clean();
                self.remember(path);
                let note = if renamed {
                    " (projects are saved as .stitched; any .json file is left as it was)"
                } else {
                    ""
                };
                self.say(format!("Saved {}{note}", path.display()), false);
            }
            Err(e) => self.say(format!("Could not save: {e}"), true),
        }
    }

    pub fn export_design(&mut self) {
        // The stitches on screen may still be catching up with the last edit.
        if self.compiler.busy() {
            self.recompile();
        }
        if self.preview.compiled.is_none() {
            self.say(
                "Nothing to export: the design is empty or has errors.",
                true,
            );
            return;
        }
        let stem = self
            .path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| (!self.project.name.is_empty()).then(|| self.project.name.clone()))
            .unwrap_or_else(|| "design".into());
        let mut dialog = rfd::FileDialog::new().set_file_name(format!("{stem}.jef"));
        for f in Format::ALL {
            dialog = dialog.add_filter(f.label(), &[f.extension()]);
        }
        if let Some(path) = dialog.save_file() {
            self.export_to(&path);
        }
    }

    /// Write the stitches to `path`, in the format its extension names.
    pub fn export_to(&mut self, path: &Path) {
        let Some(compiled) = &self.preview.compiled else {
            return;
        };
        let Some(format) = Format::of(path) else {
            self.say("Export to a .jef, .dst or .pes file name", true);
            return;
        };
        if format == Format::Jef && self.project.hoop == HoopSpec::H230x200 {
            self.export_giga(path);
            return;
        }
        let result = compiled
            .to_bytes(format, &self.project.name)
            .map_err(|e| e.to_string())
            .and_then(|bytes| std::fs::write(path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                let note = match format {
                    Format::Dst => " (DST has no colors: set them at the machine)",
                    _ => "",
                };
                self.say(format!("Exported {}{note}", path.display()), false)
            }
            Err(e) => self.say(format!("Export failed: {e}"), true),
        }
    }

    /// Write a Giga Hoop design as the two files the machine sews one after the other.
    fn export_giga(&mut self, path: &Path) {
        use stitched_up_core::giga;
        type Written = (Vec<String>, Vec<u8>, Vec<String>);
        let write = |project: &Project| -> Result<Written, String> {
            let (parts, notes) = giga::split(project).map_err(|e| e.to_string())?;
            let (mut names, mut numbers) = (Vec::new(), Vec::new());
            for part in &parts {
                let to = giga::part_path(path, part.number);
                let bytes = part.compiled.to_jef(None).map_err(|e| e.to_string())?;
                std::fs::write(&to, bytes).map_err(|e| format!("{}: {e}", to.display()))?;
                names.push(to.file_name().unwrap_or_default().to_string_lossy().into());
                numbers.push(part.number);
            }
            Ok((names, numbers, notes))
        };
        match write(&self.project) {
            Ok((names, numbers, notes)) => {
                let mut text = match (names.as_slice(), numbers.as_slice()) {
                    ([one, two], _) => format!(
                        "Exported {one} and {two}. Sew {one} first, turn the hoop around, then sew {two}"
                    ),
                    ([one], [2]) => format!(
                        "Exported only {one}: everything is in the left half, so turn the hoop around before sewing"
                    ),
                    _ => format!(
                        "Exported only {}: everything is in the right half",
                        names.join(", ")
                    ),
                };
                for n in &notes {
                    text.push_str(&format!(". Note: {n}"));
                }
                self.say(text, false);
            }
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
            self.export_design();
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
        let (ungroup, group) = ctx.input_mut(|i| {
            // The more specific chord first, since Ctrl+G also matches a held Shift.
            (
                i.consume_shortcut(&cmd_shift(Key::G)),
                i.consume_shortcut(&cmd(Key::G)),
            )
        });
        if ungroup {
            self.ungroup_selected();
        } else if group {
            self.group_selected();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&cmd(Key::H))) {
            self.toggle_hidden();
        }
        let (copy, cut, paste, select_all, rotate) = ctx.input_mut(|i| {
            let has = |i: &egui::InputState, f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            let (ec, ex, ep) = (
                has(i, |e| matches!(e, egui::Event::Copy)),
                has(i, |e| matches!(e, egui::Event::Cut)),
                has(i, |e| matches!(e, egui::Event::Paste(_))),
            );
            (
                ec | i.consume_shortcut(&cmd(Key::C)),
                ex | i.consume_shortcut(&cmd(Key::X)),
                ep | i.consume_shortcut(&cmd(Key::V)),
                i.consume_shortcut(&cmd(Key::A)),
                i.consume_shortcut(&cmd(Key::R)),
            )
        });
        if cut {
            self.copy_selected();
            self.delete_selected();
        } else if copy {
            self.copy_selected();
        }
        if paste {
            self.paste();
        }
        if select_all {
            self.select_all();
        }
        if rotate {
            self.transform_selected(Transform::Rotate(90.0));
        }
        // Single-key tool switches (only with no modifiers held, so Ctrl+V / Ctrl+R still work).
        let tool_key = ctx.input(|i| {
            if i.modifiers.any() {
                return None;
            }
            [
                (Key::V, Tool::Select),
                (Key::R, Tool::Rect),
                (Key::E, Tool::Ellipse),
                (Key::P, Tool::Polyline),
                (Key::C, Tool::Curve),
                (Key::T, Tool::Text),
                (Key::M, Tool::Measure),
            ]
            .into_iter()
            .find(|(k, _)| i.key_pressed(*k))
            .map(|(_, t)| t)
        });
        if let Some(tool) = tool_key
            && tool != self.tool
        {
            self.tool = tool;
            self.pending.clear();
            self.measure = None;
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
            if self.tool == Tool::Select && self.ref_adjust.is_none() {
                self.leave_group();
            }
            self.ref_adjust = None;
            self.pending.clear();
            self.tool = Tool::Select;
        }
        if enter {
            self.finish_polyline();
        }
        if ctx.input(|i| i.key_pressed(Key::Space)) && self.player.is_some() {
            self.toggle_playing();
        }
        if home {
            self.need_fit = true;
        }
    }

    // ---- object operations -----------------------------------------------------------

    /// Every selected object index, ascending.
    pub fn all_selected(&self) -> Vec<usize> {
        let n = self.project.objects.len();
        let mut v: Vec<usize> = self
            .selected
            .into_iter()
            .chain(self.extra.iter().copied())
            .collect();
        v.retain(|&i| i < n);
        v.sort_unstable();
        v.dedup();
        v
    }

    pub fn is_selected(&self, i: usize) -> bool {
        self.selected == Some(i) || self.extra.contains(&i)
    }

    /// Select just `i` (or nothing).
    pub fn select_only(&mut self, i: Option<usize>) {
        match i {
            Some(i) => self.select_set(vec![i]),
            None => {
                self.selected = None;
                self.extra.clear();
            }
        }
    }

    /// Shift/Ctrl-click: add `i` to the selection, or remove it if already there.
    pub fn toggle_selected(&mut self, i: usize) {
        // A grouped object brings its whole group in or out.
        let members = edit::expand_groups(&self.project, &[i], self.entered_group);
        let mut all = self.all_selected();
        if all.contains(&i) {
            all.retain(|k| !members.contains(k));
        } else {
            all.extend(members);
        }
        self.select_set(all);
    }

    /// Select exactly these objects (the last becomes the primary one).
    pub fn select_set(&mut self, mut indices: Vec<usize>) {
        let n = self.project.objects.len();
        indices.retain(|&i| i < n);
        let mut indices = edit::expand_groups(&self.project, &indices, self.entered_group);
        self.selected = indices.pop();
        self.extra = indices.into_iter().collect();
    }

    pub fn select_all(&mut self) {
        let mut shown: Vec<usize> = (0..self.project.objects.len())
            .filter(|&i| !self.project.objects[i].hidden)
            .collect();
        self.selected = shown.pop();
        self.extra = shown.into_iter().collect();
    }

    /// Hide the selected objects, or show them if they are all hidden. Hidden objects are not
    /// drawn and not sewn.
    pub fn toggle_hidden(&mut self) {
        let all = self.all_selected();
        let hide = all.iter().any(|&i| !self.project.objects[i].hidden);
        for i in all {
            self.project.objects[i].hidden = hide;
        }
    }

    /// Combine the selected shapes into one (see `edit::merge`).
    pub fn merge_selected(&mut self, how: stitched_up_core::Combine) {
        let all = self.all_selected();
        match edit::merge(&mut self.project, &all, how) {
            Ok(i) => self.select_only(Some(i)),
            Err(e) => self.say(e, true),
        }
    }

    pub fn delete_selected(&mut self) {
        let all = self.all_selected();
        for &i in all.iter().rev() {
            self.project.objects.remove(i);
        }
        self.select_only(None);
    }

    /// Make the selected objects (two or more) one group, which then selects and moves together.
    pub fn group_selected(&mut self) {
        let all = self.all_selected();
        if all.len() < 2 {
            return;
        }
        edit::group(&mut self.project, &all, self.entered_group);
    }

    /// Turn two selected open polylines into one two-rail satin shape (the first is the left
    /// rail). The result takes the first object's color and stitch if that is satin.
    pub fn make_two_rail(&mut self) {
        let all = self.all_selected();
        let &[a, b] = all.as_slice() else {
            self.say("Select exactly two open polylines first", true);
            return;
        };
        let Some(geometry) = edit::two_rail_from(&self.project, a, b) else {
            self.say("Both objects must be open polylines", true);
            return;
        };
        let first = &mut self.project.objects[a];
        first.geometry = geometry;
        if !matches!(first.stitch, StitchSpec::Satin { .. }) {
            first.stitch = StitchSpec::Satin {
                width_mm: 3.0,
                density_mm: 0.4,
                underlay: false,
                underlay_kind: Default::default(),
                underlay_mm: None,
            };
        }
        self.project.objects.remove(b);
        let keep = if b < a { a - 1 } else { a };
        self.select_only(Some(keep));
    }

    /// With a text and an open polyline selected, set the text to run along the line and remove
    /// the line.
    pub fn text_along_line(&mut self) {
        let all = self.all_selected();
        let &[a, b] = all.as_slice() else {
            self.say("Select one text and one open polyline", true);
            return;
        };
        let is_text = |i: usize| matches!(self.project.objects[i].geometry, Geometry::Text { .. });
        let (text, line) = if is_text(a) { (a, b) } else { (b, a) };
        let Some(geometry) = edit::text_on_line(&self.project, text, line) else {
            self.say("Select one text and one open polyline", true);
            return;
        };
        self.project.objects[text].geometry = geometry;
        self.project.objects.remove(line);
        self.select_only(Some(if line < text { text - 1 } else { text }));
    }

    /// Dissolve the groups of the selected objects (the objects stay as they are).
    pub fn ungroup_selected(&mut self) {
        let all = self.all_selected();
        edit::ungroup(&mut self.project, &all, self.entered_group);
    }

    pub fn duplicate_selected(&mut self) {
        let all = self.all_selected();
        match all.as_slice() {
            [] => {}
            &[i] => {
                let mut copy = self.project.objects[i].clone();
                copy.geometry.translate(5.0, 5.0);
                copy.id = None;
                copy.group = self.entered_group;
                self.project.objects.insert(i + 1, copy);
                self.select_only(Some(i + 1));
            }
            _ => {
                let copies: Vec<_> = all
                    .iter()
                    .map(|&i| self.project.objects[i].clone())
                    .collect();
                self.add_objects(copies, 5.0);
            }
        }
    }

    /// Rotate or mirror the selected objects about the center of their combined bounding box.
    /// Text rotates but can't be mirrored; mirroring leaves it alone (with a message).
    /// Align or distribute the selected objects (see `edit::arrange`).
    pub fn arrange_selected(&mut self, how: edit::Arrange) {
        let all = self.all_selected();
        edit::arrange(&mut self.project, &all, how);
    }

    /// Align the selection, as one unit, to an edge or the center of the hoop.
    pub fn align_selected_to_hoop(&mut self, how: edit::Arrange) {
        let all = self.all_selected();
        let area = self.hoop_box();
        edit::align_to_area(&mut self.project, &all, how, area);
    }

    pub fn transform_selected(&mut self, t: Transform) {
        let all = self.all_selected();
        let boxes = all
            .iter()
            .filter_map(|&i| self.project.objects[i].geometry.bounds());
        let Some((lo, hi)) = boxes.reduce(|(lo, hi), (l, h)| {
            (
                [lo[0].min(l[0]), lo[1].min(l[1])],
                [hi[0].max(h[0]), hi[1].max(h[1])],
            )
        }) else {
            return;
        };
        let pivot = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        let mut skipped = 0;
        for &i in &all {
            let g = &self.project.objects[i].geometry;
            let new = match t {
                Transform::Rotate(deg) => g.rotated(deg, pivot),
                Transform::FlipHorizontal => g.flipped(true, pivot[0]),
                Transform::FlipVertical => g.flipped(false, pivot[1]),
            };
            match new {
                Some(g) => self.project.objects[i].geometry = g,
                None => skipped += 1,
            }
        }
        if skipped > 0 {
            self.say("Text can't be flipped (mirrored) yet", true);
        }
    }

    /// Copy the selection to the app clipboard.
    pub fn copy_selected(&mut self) {
        let all = self.all_selected();
        if all.is_empty() {
            return;
        }
        self.clipboard = all
            .iter()
            .map(|&i| self.project.objects[i].clone())
            .collect();
        self.paste_count = 0;
        self.say(format!("Copied {} object(s)", all.len()), false);
    }

    /// Paste the clipboard, offset a little further each time so copies don't hide each other.
    pub fn paste(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        self.paste_count += 1;
        let objects = self.clipboard.clone();
        self.add_objects(objects, 5.0 * self.paste_count as f64);
    }

    /// Append `objects` (shifted by `offset` mm each way, ids cleared) and select them all.
    fn add_objects(&mut self, objects: Vec<stitched_up_core::model::Object>, offset: f64) {
        let first = self.project.objects.len();
        // Copies of a group form a new group of their own, not part of the original.
        let mut renamed: Vec<(u32, u32)> = Vec::new();
        let parents = self.project.group_parents.clone();
        for mut o in objects {
            o.geometry.translate(offset, offset);
            o.id = None;
            // Walk out through the nested groups, copying each one once.
            let mut old = o.group;
            let mut child: Option<u32> = None;
            while let Some(g) = old {
                if self.entered_group == Some(g) {
                    // Pasting while inside a group adds to that group.
                    match child {
                        Some(c) => {
                            self.project.group_parents.insert(c, g);
                        }
                        None => o.group = Some(g),
                    }
                    break;
                }
                let seen = renamed.iter().find(|(old, _)| *old == g).map(|r| r.1);
                let new = seen.unwrap_or_else(|| {
                    let taken = renamed.iter().map(|r| r.1).max().unwrap_or(0);
                    edit::fresh_group(&self.project).max(taken + 1)
                });
                match child {
                    Some(c) => {
                        self.project.group_parents.insert(c, new);
                    }
                    None => o.group = Some(new),
                }
                if seen.is_some() {
                    break;
                }
                renamed.push((g, new));
                child = Some(new);
                old = parents.get(&g).copied();
            }
            self.project.objects.push(o);
        }
        let n = self.project.objects.len();
        self.selected = n.checked_sub(1);
        self.extra = (first..n.saturating_sub(1)).collect();
        self.tool = Tool::Select;
    }

    pub fn move_selected(&mut self, down: bool) {
        let Some(i) = self.selected.filter(|_| self.extra.is_empty()) else {
            return;
        };
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if j < self.project.objects.len() {
            self.project.objects.swap(i, j);
            self.select_only(Some(j));
        }
    }

    pub fn add_object(&mut self, geometry: stitched_up_core::model::Geometry) {
        self.project
            .objects
            .push(edit::new_object(geometry, self.color));
        self.select_only(Some(self.project.objects.len() - 1));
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
            angle_deg: 0.0,
            kerning: true,
            mirror: false,
            font_file: None,
            path: Vec::new(),
        });
    }

    /// Work inside the group of object `i`, one level in from where we are. Returns whether there
    /// was a group to enter.
    pub fn enter_group(&mut self, i: usize) -> bool {
        let Some(g) = edit::group_unit(&self.project, i, self.entered_group) else {
            return false;
        };
        self.entered_group = Some(g);
        self.select_only(Some(i));
        true
    }

    /// Step back out of the group being worked in, selecting it.
    pub fn leave_group(&mut self) {
        let Some(g) = self.entered_group else { return };
        self.entered_group = self.project.group_parents.get(&g).copied();
        let member = (0..self.project.objects.len())
            .find(|&i| edit::group_chain(&self.project, i).contains(&g));
        self.select_only(member);
    }

    /// Turn the selected shapes into curves with draggable handles, or curves into polylines.
    pub fn convert_selected(&mut self, to_curve: bool) {
        let mut skipped = 0;
        for i in self.all_selected() {
            let g = &self.project.objects[i].geometry;
            let new = if to_curve {
                g.to_curve()
            } else {
                let mut rings = g.rings();
                match rings.len() {
                    0 => None,
                    1 => {
                        let (points, closed) = rings.remove(0);
                        Some(Geometry::Polyline { points, closed })
                    }
                    _ => Some(Geometry::Compound {
                        rings: rings.into_iter().map(|r| r.0).collect(),
                    }),
                }
            };
            match new {
                Some(g) => self.project.objects[i].geometry = g,
                None => skipped += 1,
            }
        }
        if skipped > 0 {
            self.say("Text and two-rail shapes can't become curves", true);
        }
    }

    /// Use a font file for the selected text. The font is copied into the project.
    pub fn use_font_file(&mut self, i: usize, path: &Path) {
        match self.embed_font(path) {
            Ok(name) => {
                if let Some(Geometry::Text { font_file, .. }) =
                    self.project.objects.get_mut(i).map(|o| &mut o.geometry)
                {
                    *font_file = Some(name);
                }
            }
            Err(e) => self.say(e, true),
        }
    }

    fn embed_font(&mut self, path: &Path) -> Result<String, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let ext = path
            .extension()
            .map_or_else(|| "ttf".into(), |e| e.to_string_lossy().into_owned());
        let name = stitched_up_core::store::asset_name(&bytes, &ext);
        stitched_up_core::text::register_font(&name, &bytes);
        stitched_up_core::text::check_font_file(&name)?;
        self.assets.insert(name.clone(), bytes);
        Ok(name)
    }

    /// Copy fonts that text still refers to by path into the project, so it opens elsewhere.
    fn embed_fonts(&mut self) {
        for i in 0..self.project.objects.len() {
            let Geometry::Text {
                font_file: Some(f), ..
            } = &self.project.objects[i].geometry
            else {
                continue;
            };
            let path = PathBuf::from(f);
            if self.assets.contains_key(f) {
                continue;
            }
            // A font that can't be read stays a path; compiling reports it.
            if let Ok(name) = self.embed_font(&path)
                && let Geometry::Text { font_file, .. } = &mut self.project.objects[i].geometry
            {
                *font_file = Some(name);
                self.suppress_history = true;
            }
        }
    }

    /// Open the stitch player at the start, or close it.
    pub fn toggle_player(&mut self) {
        self.player = match self.player {
            Some(_) => None,
            None => Some(Player {
                at: 0.0,
                playing: true,
                speed: 400.0,
            }),
        };
    }

    /// Play or pause, starting over from the end.
    pub fn toggle_playing(&mut self) {
        let total = self.preview.stitch_count() as f64;
        if let Some(p) = &mut self.player {
            p.playing = !p.playing;
            if p.playing && p.at >= total {
                p.at = 0.0;
            }
        }
    }

    fn advance_player(&mut self, ctx: &egui::Context) {
        let total = self.preview.stitch_count() as f64;
        if let Some(p) = &mut self.player
            && p.playing
        {
            let dt = ctx.input(|i| i.stable_dt).min(0.1) as f64;
            p.at = (p.at + p.speed * dt).min(total);
            if p.at >= total {
                p.playing = false;
            } else {
                ctx.request_repaint();
            }
        }
    }

    pub fn finish_polyline(&mut self) {
        let mut pts = std::mem::take(&mut self.pending);
        pts.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 0.05);
        if self.tool == Tool::Curve && pts.len() >= 2 {
            let path = stitched_up_core::model::CurvePath::smooth(&pts, false);
            self.add_object(Geometry::Curve { paths: vec![path] });
        } else if self.tool == Tool::Polyline && pts.len() >= 2 {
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
        self.poll_compiler();
        self.advance_player(&ctx);
        let before = self.project.clone();
        if let Some(path) = self.pending_svg.take() {
            self.import_svg_path(&path);
        }
        if let Some(i) = self.pending_digitize.take() {
            self.digitize_reference(i);
        }
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect()
        });
        if !dropped.is_empty() {
            self.handle_dropped(dropped);
        }
        self.prepare_references(&ctx);

        if ctx.input(|i| i.viewport().close_requested()) && self.modified && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        self.shortcuts(&ctx);
        self.menu_bar(ui);
        self.status_bar(ui);
        self.player_bar(ui);
        self.left_panel(ui);
        self.right_panel(ui);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.canvas(ui));
        self.confirm_dialog(&ctx);
        self.recover_dialog(&ctx);
        if self.quit {
            self.quit = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        if self.project != before {
            self.on_changed(before, &ctx);
        }
        let now = ctx.input(|i| i.time);
        self.autosave(now);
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
