# AGENTS.md

Guidance for AI coding agents working in this repo.

## What this is

`stitched-up` is a design tool for Janome embroidery machines: a graphics editor (colors,
stitch types, text, SVG import, reference pictures) that compiles a JSON project file into a
`.jef` file. It is a
Rust library, a CLI, and a native desktop editor built with egui/eframe. Tauri was ruled out
by the owner.

## Layout

```
crates/jef/    JEF reader/writer + Janome palette. No stitch logic, no serde.
crates/core/   JSON model, single-file zip container (`store.rs`), picture-to-fills digitizing (`digitize.rs`), stitch generation, compile to jef::Design, SVG preview, text layout
               (`text.rs`, bundled DejaVu fonts in `assets/fonts/`), satin lettering
               (`skeleton.rs`: rasterize, thin, trace strokes, columns across them), thread-saving cuts of
               fills under later fills (`knockout.rs`, uses the `i_overlay` crate).
crates/cli/    `stitched-up build|inspect`.
crates/app/    egui desktop editor (`stitched-up-app`). Modules: app (state, files, undo, frame
               loop), canvas (drawing + mouse tools), panels (menus, inspector), edit (hit
               testing, object defaults; pure), view (world<->screen math; pure), persist
               (recent files + autosave in the config dir; tests must point it at a scratch
               dir, never the real one), refs (locked JEF/picture reference layers, drag-and-drop), tests.
docs/          project-format.md (every JSON field and default; update it with model.rs) and the README screenshot.
examples/      Sample projects (hello.json is also used by a core test).
tools/         Python script that cross-checks output with pyembroidery.
```

Pipeline: `project JSON -> model::Project -> generate::plan (mm, float) ->
compile (0.1 mm ints, jumps, color changes) -> jef::Design -> jef::write`.

## Commands

```
cargo test --workspace
cargo run -p stitched-up-cli -- build examples/hello.json -o out.jef --svg out.svg
cargo run -p stitched-up-cli -- inspect out.jef
```

Desktop editor (for the user to run; see the rule below):

```
cargo run -p stitched-up-app -- examples/hello.json
```

**Never open the GUI window yourself.** Do not run `stitched-up-app` without `--render`: it opens a
real window on the user's desktop and interrupts them.

To *look* at the UI, render it headlessly. This paints the real UI with a software rasterizer
(`crates/app/src/headless.rs`) and never opens a window or touches the GPU:

```
cargo run -p stitched-up-app -- examples/hello.json --select 1 --view stitches --render out.png --size 1360x860
```

Then open the PNG with the Read tool. `--select N` and `--view design|stitches|both` set state
first. Write PNGs to the scratchpad, not the repo. If the user has the app running, Windows will
refuse to overwrite its exe: build into another directory with `CARGO_TARGET_DIR=...`.

To check *behavior*, use the headless tests in `crates/app/src/tests.rs` (they drive real frames
with synthetic pointer and key events through `headless::Runner`). Together with `cargo test` and
`cargo clippy` that is how UI work is verified.

To verify against an independent implementation (needs `pip install pyembroidery pillow`):

```
python tools/verify_with_pyembroidery.py out.jef out.png
```

Tests passing proves self-consistency only. Whether a file sews correctly on a real
machine has not been checked; do not claim it has.

## Conventions and invariants

- **Units**: project coordinates are millimetres, origin at hoop center, **+y down**.
  `jef::Design` is integer 0.1 mm, also +y down. The writer negates Y on disk.
  Do not flip axes anywhere else.
- **JSON is the source of truth.** JEF holds only stitches and cannot reconstruct a design.
  Every project is saved as a `.stitched` container (`store.rs`: an uncompressed zip of
  `project.json` plus `assets/`), written atomically; the JSON inside is still the design, and
  plain `.json` projects (the examples, hand-edited files) still open everywhere. Asset bytes live in `App::assets`, outside `Project`, so undo snapshots
  don't copy them.
  Never design a feature that assumes reading a JEF back into a project.
- Project structs use `deny_unknown_fields` so typos in hand-edited files fail loudly. Keep
  that when adding fields, and add a default (`#[serde(default ...)]`) so old files load.
  A breaking format change bumps `model::CURRENT_VERSION`.
- JEF stitch records are signed bytes: max 127 units (12.7 mm) per move and -128 is never
  written. The writer splits long moves; the generator also caps stitch length
  (`settings.max_stitch_mm`, default 12).
- Palette is 1-based (1..=78); index 0 means a machine stop and is only read, never written.
- Geometry has `to_points()` (one outline; for text, its bounding box, used for selection and
  hit-testing) and `rings()` (every contour; for text, one per glyph contour, filled even-odd).
  Stitch generation uses `rings()`.
- A Jump to the current position would read back as a Trim, so the writer drops it.
- After every jump the compiler emits an anchor stitch at the landing point.

## The desktop editor

- **Rendering.** World coordinates are mm, +y down, the same as the project, so the canvas does
  no axis flips (`view::View` maps world to pixels). Two layers: shapes are drawn straight from
  the project; stitches come from `Compiled` via `preview::paths`, cached in `App::preview` and
  recomputed only when the project changes. Per frame the stitch layer is culled by bounding box
  and mapped to screen space. egui is immediate-mode, so keep per-frame work proportional to what
  is visible.
- **Change detection and undo.** `App::frame_ui` clones the project at the start of a frame and
  compares at the end; any difference recompiles and pushes an undo snapshot. A pointer gesture
  (drag) is one undo step (`in_gesture`). Code that replaces the project wholesale (undo, open,
  new) sets `suppress_history`. So UI code just mutates `self.project`; it doesn't manage history.
- **Testing the UI.** `tests.rs` runs real frames through `headless::Runner` (egui's `run_ui`) with synthetic
  pointer/key events, and `Runner::paint` can rasterize a frame to pixels for assertions. Add a test there for any new interaction. Keep logic that
  doesn't need egui in `edit.rs`/`view.rs` where it is plain unit-testable.
- **egui version.** eframe 0.38: the root hook is `App::ui(&mut Ui, ..)` (not `update`),
  panels are `egui::Panel::{left,right,top,bottom}(..).show(ui, ..)`, menus use
  `egui::MenuBar`. Much online egui sample code targets older versions; check the vendored
  source in `~/.cargo/registry` when an API is unfamiliar.
- The `glow` renderer is used (not wgpu) to keep builds light.

## Provenance and licensing

The palette and the byte layout were derived with reference to pyembroidery (MIT). Keep
`THIRD_PARTY_NOTICES.md` accurate if more is taken from it or from libembroidery. Write new
code from the format knowledge; do not transliterate their source. "Janome" and "JEF" are
trademarks of their owners: don't name anything so it implies endorsement.

## Unimplemented features

`UNIMPLEMENTED.md` is the single list of what is missing, partly done, or unverified.

- When you implement a feature (or fully fix a gap), **delete its entry** from
  `UNIMPLEMENTED.md` in the same commit. Do not leave it checked off or struck through; git
  history is the record of what was done.
- If you implement part of an entry, edit it so it describes only what is still missing.
- If you discover a new gap, limitation, or unverified assumption while working, add it.
- Keep `README.md` and this file consistent with the list (for example the README states the
  project's status and the supported geometry/stitch types).
- Don't claim something works on a real machine unless it has been sewn; keep such items under
  "Unverified" until then.

## Style

Plain Rust, edition 2024, no `unsafe`. Add a test with every behavior change; generator
tests assert geometric properties (stays in bounds, doesn't cross holes) rather than exact
point lists.
