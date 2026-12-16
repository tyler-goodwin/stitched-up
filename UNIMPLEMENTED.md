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
- **Lock stitch pattern.** Tie-in/tie-off stitches are a 0.8 mm forward-and-back stroke at the
  start and end of each object and around trims (`settings.lock_stitches`, on by default). The
  length (`settings.lock_length_mm`) and shape are a reasonable guess, not checked against a
  real sew-out, and a machine that adds its own locks on trim may double up.
- **Trim encoding.** A trim is written as three zero-length jumps (`80 02 00 00`). Unverified
  on hardware, and the count may be machine-dependent.

## Stitch generation

- **Text quality.** Text can be filled, outlined (running stitch) or sewn as satin lettering
  (strokes found by thinning a rasterized glyph, a column laid across each). The satin lettering
  is a heuristic and unverified on fabric: strokes are separate columns (so many jumps), where
  strokes cross their columns overlap, tiny shapes like dots get a single short column, it is
  tuned for strokes of roughly 1.5 to 7 mm (warnings below 4 mm and above 30 mm tall), and
  `width_mm` is ignored for text. Missing: single-line/skeleton fonts for small text,
  kerning and complex-script shaping,
  more fonts or user-supplied fonts (only three bundled DejaVu faces; the project stores the font
  by name, not the font data), text on a path, and underline/outline effects. Filled text also
  inherits the generic fill gaps below (jumps between letters).
- **Satin quality.** The column direction is smoothed over half its width, so corners fan
  out, but stitches still bunch on the inside of tight corners. Wide satins only get a warning
  (they should split or switch to a different stitch). There is no two-rail satin (explicit
  left/right edges), and the smoothing window is fixed.
- **Underlay.** Satin has an optional center-run and fills an optional sparse crosswise layer
  (`underlay: true`), both unverified on fabric. Missing: edge-run and zig-zag underlay,
  per-object spacing (spacing and length are project-wide settings), and automatic underlay
  for wide satins.
- **Pull compensation.** Shapes are not widened to offset fabric pull.
- **Fill travel.** Runs within a fill are visited nearest-first, and a gap of up to 3 mm that
  stays inside the shape is sewn as a travel stitch instead of a jump (longer ones showed as
  diagonals across the fill, so they stay jumps). Every other break (concave shapes, separate
  letters) is still a jump. Better: travel along the shape's edge under the fill so no jump or
  trim is needed, and order whole objects/letters to minimize travel.
- **Other fill styles.** Only straight, uniform-angle tatami. No contour/spiral fill, no
  gradient or varying angle, no patterned fills. The optional border lap (`outline`) is a plain
  2.5 mm running stitch with fixed length, sewn after the fill; it has no inset, width or
  satin option, and it starts at the vertex nearest the end of the fill, not at a chosen point.
- **Edge quality for fills.** Row ends sit exactly on the outline with no inset or overlap
  control.
- **Overlap knockout (thread saving).** Objects sew in order and each is stitched in full, so
  where a shape sits on top of another the hidden part underneath is sewn anyway: wasted thread
  and time, extra bulk, and puckering. Wanted: subtract the area covered by later objects from
  earlier fills, at generation time, so the JSON keeps the original shapes. Needs a polygon
  boolean (union/difference) library or our own, per-object or project-wide control, and care:
  leave a small overlap under the top shape (about the pull compensation) so fabric does not show
  at the seam, only knock out under things that fully cover (fills, and satins including their
  width; not running stitch), keep underlay inside the remaining area, and handle compound
  shapes and text (the result is rings with holes, which fills already accept). Also needs
  warnings for near-total overlap.
- **Satin border on fills.** A fill can have a running-stitch lap (`outline`), but not a satin
  border, which is the usual way to finish a filled shape. Wanted: a fill plus satin edge combo
  for shapes (width, density, optional underlay), sewn after the fill and covering the row ends.
  It could share the knockout work: the fill is trimmed under the border.
- **Stitch-density safety.** Warns on spacing under 0.25 mm or over 0.8 mm, satin wider than
  7 mm, and designs over 100,000 stitches. The thresholds are fixed guesses (not settings, not
  checked on a machine), and nothing checks stitch length or overlapping objects.
- **Appliqué**, **cross-stitch**, **sequins**, and other special stitch types.

## Project model

- **Curves.** Geometry is polylines, rects, ellipses, text and compound shapes. There are no
  Bezier/arc paths: SVG import flattens curves to polylines (about 0.35 mm segments), so imported
  curves are not editable as curves and many points result.
- **Transforms and structure.** Rotation and flipping are applied to the geometry, so there is
  no stored transform, no scale other than resizing, no persistent groups, and no reusable
  components.
- **Color and thread ordering.** Objects sew in file order; there is no color-change
  minimization or travel-distance optimization.
- **Thread brands.** Only the Janome palette; no mapping to other brands' thread charts.
- **Project format migration.** `version` is checked, but only version 1 exists and there is
  no migration path.

## Import and export

- **SVG import gaps.** Paths, basic shapes, groups, transforms, `use`, units and viewBox are
  imported (File > Import SVG, or `stitched-up import-svg`), with fills as fill stitch (even-odd
  only; `fill-rule` is ignored) and strokes as running or satin. Not imported: text (convert to
  outlines first), images, clipping, masks, filters, opacity, markers, dashes, line joins/caps,
  CSS stylesheets (`<style>`; only attributes and `style=""`), and `preserveAspectRatio` other
  than the default. Gradients become their first color. Overlapping shapes are not merged and
  stroke widths over 7 mm are clamped. Colors snap to the nearest Janome thread with no palette
  reduction, so a many-colored drawing gives many color changes.
- **JEF import into a project.** The reader exists, but there is no way to load a JEF as a
  locked reference layer in a project.
- **Other machine formats** (DST, PES, etc.). Only JEF is written.
- **Machine-specific hoop limits** beyond the five hoop codes.

## Application

The desktop editor (`crates/app`, egui) covers drawing rectangles, ellipses and polylines,
selecting and moving, per-object stitch and color settings, undo/redo, project save/open, and
JEF export, and asks before discarding unsaved changes. Missing:

- **Reordering objects by dragging.** The object list has only Up and Down buttons. Wanted:
  drag an entry to a new position (with an insertion marker, one undo step, and moving a
  multi-selection together), since sewing order also decides what covers what.
- **Rulers and measuring.** The canvas has a grid but no rulers. Wanted: rulers along the top
  and left edges in mm (following zoom and pan, with the hoop origin marked), a cursor position
  readout, and ideally a measure tool (click two points for a distance) and drag-out guides
  that snapping can use. Object sizes are only visible in the inspector today.
- **More canvas editing.** Shapes can be moved and resized by handles, and polyline points
  can be dragged, inserted (double-click a segment) and deleted (Ctrl+click). Shift/Ctrl-click or
  Ctrl+A selects several objects, which move, delete, duplicate, recolor, copy, cut and paste
  together. Rotation and flipping are
  applied in place (rects and ellipses at non-right angles become polylines; text keeps an
  `angle_deg` but can't be mirrored, and there is no drag-to-rotate handle). A drag box over empty space selects
  what it touches (Shift adds; Space+drag pans). Missing: resizing a multi-selection, selecting
  only what the box fully contains,
  snapping to other objects or guides (View > Snap to grid snaps drawing, moving, resizing and
  polyline points to the visible grid; Alt bypasses it), persistent groups, aligning/distributing objects, and copying to or from the system
  clipboard (the clipboard is internal to the running app).
- **Concave shapes in the shapes view.** egui only fills convex polygons, so concave polylines
  (like the star in `hello.json`) show as outlines; rects and ellipses are filled.
- **Stitch preview performance.** Stitches are drawn as immediate-mode lines with only
  bounding-box culling, and the project is recompiled synchronously on every change (including
  every frame of a drag). Large designs (tens of thousands of stitches and up) will get slow.
  Likely fixes: render to a cached texture or a GPU callback, and compile off the UI thread.
- **Stitch simulation/playback** and a more thread-like rendering (shading, thickness).
- **Workflow niceties:** a
  full color picker (a hex box snaps to the nearest Janome thread; there is no eyedropper or
  other-brand thread chart).
- **Other platforms.** Only built and run on Windows so far.
- **Stitch-level (point) editing.** Only object-based design is supported.
- **Web build.** The core has no native dependencies and egui can target WASM, but neither has
  been tried (file dialogs and the screenshot tool would need web equivalents).

## Images

- **Image import.** Two distinct uses, neither built: (1) a reference/trace layer shown
  behind the design in the editor (scale, position, opacity), and (2) auto-digitizing a raster
  into stitch objects (color quantization to the Janome palette plus region fills; hard).
  Both need images stored with the project, which the plain-JSON format can't do. The
  container is decided: see "Single-file project container" below.
- **Single-file project container.** Decided: one file, a zip holding `project.json` plus
  `assets/<content-hash>.<ext>`, saved by atomic replace (write a temp file, flush it, rename
  over the original; on Windows `ReplaceFileW`), so a crash leaves the old or the new file, never
  a mix. Plain `.json` projects must keep loading (sniff the `PK` magic). Put it behind a small
  store interface (open, read blob, save) so the format can change without touching the rest.
  Not built yet. **Revisit if saves get slow** (big embedded images, a rewrite on every save and
  autosave): move to a custom single-file layout, either (a) two alternating checksummed headers
  with a generation counter pointing at a directory of named blobs, writing changed blobs into
  free space and flipping the inactive header (LMDB/bbolt style; the `redb` crate is a ready-made
  version), or (b) append-only blobs plus a trailing directory, compacted atomically when mostly
  garbage (PDF incremental update style). Either needs real flushes in the right order,
  checksums, fallback to the previous header on open, and tests that truncate the file at every
  byte offset and flip bits. Avoid in-place paged layouts without that header flip (OLE/HDF5
  style), which are the ones that corrupt after crashes.
