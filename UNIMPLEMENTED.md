# Not yet implemented

Everything listed here is missing or only partly done. This file lists gaps only: when a
feature lands, **delete its entry** (see AGENTS.md). Git history is the record of what was done.

Entries are roughly ordered by importance within each section.

## Unverified

- **Real-machine sew-out.** No output has been sewn on a Janome machine. Format correctness
  is checked only against pyembroidery, and stitch quality (density, pull, trims) is
  unjudged. Findings from the first sew-out should become entries below.
- **Fourth hoop-clearance slot in the JEF header.** We copy the 140x200 values, as other
  writers do. Its real meaning is unknown.
- **Trim encoding.** A trim is written as three zero-length jumps (`80 02 00 00`). Unverified
  on hardware, and the count may be machine-dependent.

## Stitch generation

- **Text.** No text objects at all. Planned order: single-line (Hershey-style) fonts as
  running stitch; then TTF/OTF glyph outlines as fill; then glyph strokes converted to satin
  columns (the hard one). Needs a text object in the JSON model (content, font, size, spacing).
- **Satin quality.** Normals jump at sharp corners (visible kink), there is no handling of
  closed paths' seam, no width limit (wide satins should split or switch to a different
  stitch), and no support for two-rail satin (explicit left/right edges).
- **Underlay.** No underlay (center-run, edge-run, zig-zag) beneath fills or satin.
- **Pull compensation.** Shapes are not widened to offset fabric pull.
- **Lock stitches.** No tie-in/tie-off stitches at run starts and ends.
- **Fill travel.** In concave shapes, rows that can't be chained start a new run and become a
  jump. Better: travel along the shape's edge under the fill, or reorder rows to minimize jumps.
- **Other fill styles.** Only straight, uniform-angle tatami. No contour/spiral fill, no
  gradient or varying angle, no patterned fills, no fill-with-running-outline convenience.
- **Edge quality for fills.** Row ends sit exactly on the outline with no inset or overlap
  control.
- **Stitch-density safety.** No warning for absurdly dense or sparse settings or for huge
  stitch counts.
- **Appliqué**, **cross-stitch**, **sequins**, and other special stitch types.

## Project model

- **Curves.** Geometry is polylines, rects, and ellipses only. No Bezier/arc paths.
- **Transforms and structure.** No rotation, scale, groups, or reusable components.
- **Color and thread ordering.** Objects sew in file order; there is no color-change
  minimization or travel-distance optimization.
- **Thread brands.** Only the Janome palette; no mapping to other brands' thread charts.
- **Auto-centering.** Designs are sewn where they are placed relative to the hoop center;
  there is no "center this design" option.
- **Project format migration.** `version` is checked, but only version 1 exists and there is
  no migration path.

## Import and export

- **SVG import** for artwork.
- **JEF import into a project.** The reader exists, but there is no way to load a JEF as a
  locked reference layer in a project.
- **Other machine formats** (DST, PES, etc.). Only JEF is written.
- **Machine-specific hoop limits** beyond the five hoop codes.

## Application

- **No GUI.** Platform undecided (web with a Rust/WASM core, or a native Rust GUI); Tauri is
  ruled out. Needs: canvas editing, shape and stitch-setting panels, color picker restricted to
  the Janome palette, text tool, zoomable stitch preview and simulation.
- **WASM build** of the core for a web front end (the core has no native dependencies, so this
  should be straightforward but is untested).
- **Stitch-level (point) editing.** Only object-based design is supported.
- **Undo/redo and project persistence** (these belong to the GUI layer).
