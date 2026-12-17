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

- **Text quality.** Text can be filled, outlined (running stitch), sewn as a single line down
  each stroke (`running` with `centerline`), or as satin lettering (strokes found by thinning a
  rasterized glyph, a column laid across each). The thinning is a heuristic and unverified on
  fabric: strokes are separate columns (so many jumps), where strokes cross their columns
  overlap, tiny shapes like dots get a single short column, it is tuned for strokes of roughly
  1.5 to 7 mm (warnings below 4 mm and above 30 mm tall), and `width_mm` is ignored for text. The
  single line is the thinned skeleton of a bundled outline font, not a true single-stroke
  (Hershey-style) font, so it may have small spurs and breaks at junctions. Kerning applies a
  font's `kern` table or GPOS pair adjustments (nothing else: no ligatures, contextual forms or
  complex-script shaping, left-to-right only). Fonts: three bundled DejaVu faces, or any
  TrueType/OpenType file by path (`font_file`; the project stores the path, not the font, so the
  file must be there on the other machine; the single-file container could now carry the font
  file, but doesn't yet). Text on a path (`path`) places each glyph at its middle on the line,
  rotated to the local direction, so tight bends open gaps on the outside and overlaps inside;
  it ignores `x`, `y` and `angle_deg`, takes only the first line's path (later lines offset to the
  side), can't be flipped, and the path is a polyline (no curve editing). Mirroring reflects the
  glyphs about the anchor (and flips by Flip H/V in the editor). Underline/outline effects are
  missing. Filled text also inherits the generic fill gaps (jumps between letters).
- **Satin quality.** The column direction is smoothed over half its width, so corners fan
  out, and the inside end of a column is pulled in to half the local turn radius so holes don't
  crowd (a heuristic, not tuned on fabric). Satin wider than `settings.satin_split_mm` (on, 7 mm,
  for new designs; off in files that don't say) is sewn as equal side-by-side columns, which
  leaves a visible seam and extra jumps. A two-rail satin (geometry `rails`: left and right edges,
  made in the editor from two selected open polylines under Edit) zig-zags straight between the
  rails, matching them by fraction of length; it has no inside-corner handling, no splitting and
  no editing of the rails as separate lines once combined (no way to split it back). The smoothing
  window is fixed.
- **Underlay.** Satin can be underlaid with a center run, edge runs (0.4 mm inside each edge),
  a coarse zig-zag, or edge runs plus zig-zag (`underlay_kind`); stitch length / zig-zag spacing
  can be set per object (`underlay_mm`, which also sets a fill's crosswise row spacing).
  `settings.auto_underlay_mm` (3.5 mm for new designs, off in files that don't say) adds
  underlay to wider satin without it: a center run up to 5 mm wide, edge runs plus zig-zag
  beyond. All of it is unverified on fabric. Missing: edge-walk or other underlay for fills,
  underlay for satin lettering beyond a center run, underlay that follows a satin border, and
  an underlay inset that depends on fabric or width.
- **Pull compensation limits.** `settings.pull_compensation_mm` (default 0) lengthens fill rows
  and widens satin columns/borders, one value for the whole design. Not done: per-object values,
  compensation across the rows' direction for fills (only along them), running stitch and satin
  lettering. Values are not tuned to any fabric.
- **Fill travel.** Runs within a fill are visited nearest-first, and a gap of up to 3 mm that
  stays inside the shape is sewn as a travel stitch instead of a jump. With
  `settings.smart_travel` (on for new designs, off in files that don't say), a break between
  two runs whose ends both sit on the same outline is sewn along that outline when the way is
  30 mm or less, and each running outline, satin column and fill starts at the vertex, end or
  side nearest the needle. Still jumps: breaks that don't touch one outline (separate letters
  and shapes, rows ending at a hole's edge from another ring), and detours over 30 mm. The edge
  stitches are visible on top of the fill unless a border covers them (unverified on fabric).
  Not done: ordering whole objects or letters to minimize travel (only start points and
  directions are optimized, not object order), and travel for satin lettering strokes.
- **Other fill styles.** Fills can be rows (tatami, optionally turning from one angle to another
  across the shape, in strips of about 2.5 mm each at its own angle, so the change is stepped and
  rows meet at an angle at strip edges) or contour (concentric loops inward from the outline,
  linked into one path), and needle drops can be staggered in thirds, halves, aligned or random.
  Not done: a true spiral (contour loops are separate rings joined by nearest point, with seams
  where they meet), contour ignores pull compensation and angle, no gradient density, no motif
  (stamped pattern) fills, and none of this is checked on fabric. The optional border lap
  (`outline`) is a plain 2.5 mm running stitch with fixed length, sewn after the fill; it has no
  inset, width or satin option, and it starts at the vertex nearest the end of the fill, not at a
  chosen point.
- **Edge quality for fills.** Row ends sit exactly on the outline with no inset or overlap
  control.
- **Overlap knockout limits.** With `settings.knockout` (on for new designs, off for files that
  don't say), each fill skips the area that later fills cover, keeping a `knockout_overlap_mm`
  (0.3) margin under the top shape. Not done: satin and running stitches never cover or get cut
  (only fills do), satin/outline borders and underlay edges are not cut under covers, there is no
  per-object control, no overlap correction for different pull directions, and cutting breaks
  fills into more pieces, so jumps go up a little. Unverified on fabric: the 0.3 mm margin is a
  guess.
- **Satin border refinements.** A fill can have a satin border (`border_mm`, centered on the
  edge, sewn after the fill) with its own spacing (`border_density_mm`) and an optional underlay
  (`border_underlay`: center run, or edge runs plus zig-zag past 5 mm). With `settings.knockout`
  the fill is cut back to half the border width less the overlap margin, so no thread is
  wasted under the column. Missing: corners are not specially handled beyond the normal satin
  smoothing, and the border's underlay is not cut or inset on its own.
- **Stitch-density safety.** Warns on spacing under 0.25 mm or over 0.8 mm, satin wider than
  7 mm, and designs over 100,000 stitches. The thresholds are fixed guesses (not settings, not
  checked on a machine), and nothing checks stitch length or overlapping objects.
- **Appliqué, cross-stitch and sequins.** All three exist but are basic and unverified on a
  machine. Appliqué (`applique`) sews a placement line, a tack-down line and a satin cover as
  three thread blocks of the same or a chosen thread, so the machine stops via a color change
  between them (JEF writes no separate "stop"); the tack-down is a single dense running line,
  not a zig-zag, there is no fabric-shape offset (the cover is centered on the outline), and no
  instructions are shown for what to do at each stop. Cross-stitch (`cross`) fills the interior's
  grid cells with X stitches joined along the cell edges, so those edges show as extra vertical
  stitches; no half or quarter stitches, no rotated grid, no fill from a color image. Sequins
  (`sequins`) writes only the placement points of a staggered grid (the needle drops joined by
  ordinary thread): JEF has no sequin-feed command that we know of, so a sequin attachment is not
  driven. Other special stitch types (chain, bean, motif, etc.) are not done.

## Project model

- **Curves.** Geometry is polylines, rects, ellipses, text and compound shapes. There are no
  Bezier/arc paths: SVG import flattens curves to polylines (about 0.35 mm segments), so imported
  curves are not editable as curves and many points result.
- **Transforms and structure.** Rotation and flipping are applied to the geometry, so there is
  no stored transform, no scale other than resizing, only flat groups, and no reusable
  components.
- **Color and thread ordering.** `settings.group_colors` (on for new designs, off for files that
  don't say) sews same-colored objects together when their bounding boxes (plus a margin) can't
  overlap; pairs that could overlap keep their order. It is a greedy pass, not an optimal
  schedule, uses bounding boxes (so two objects in each other's corners are treated as
  overlapping), and picks the nearest object by box center, so travel between objects is not
  minimized properly (start points are chosen, see Fill travel, but object order is not
  optimized by real stitch endpoints).
- **Thread brands.** Only the Janome palette; no mapping to other brands' thread charts.
- **Project format migration.** `version` is checked, but only version 1 exists and there is
  no migration path.

## Import and export

- **SVG import gaps.** Paths, basic shapes, groups, transforms, `use`, units, viewBox,
  `fill-rule` (nonzero by default, merging overlapping subpaths), `stroke-dasharray` and
  `stroke-dashoffset` (one stitch line per dash) and `<style>` sheets are imported (File >
  Import SVG, or `stitched-up import-svg`), with fills as fill stitch and strokes as running or
  satin. CSS support is only tag, `.class` and `#id` selectors (and compounds and comma lists of
  them); descendant/child selectors, attribute selectors, pseudo-classes and `@media` rules are
  ignored with a warning, and nothing inherits from CSS beyond what the attribute would.
  Not imported: text (convert to outlines first), images, clipping, masks, filters, opacity,
  markers, line joins/caps (so a dash is a plain butt-ended line), and `preserveAspectRatio`
  other than the default. Gradients become their first color. Overlapping shapes are not merged
  and stroke widths over 7 mm are clamped. Colors snap to the nearest Janome thread with no
  palette reduction, so a many-colored drawing gives many color changes.
- **Reference layers.** A JEF file or PNG/JPEG picture can be added (File > Add reference, or
  by dropping it on the window; dropping `.svg` imports and dropping `.json`/`.stitched` opens)
  and is drawn behind the design, locked, with opacity, position and size set in the panel.
  A JEF is shown as thread-colored stitch lines at its recorded positions; it is not turned
  into editable objects (JEF can't be). "Adjust" in the panel unlocks one so it
  can be dragged on the canvas and sized by its corners (about its middle; Esc or a click off
  it locks it again). Missing: rotation, snapping while adjusting, a pick-a-color
  eyedropper, and cropping. Pictures over 2048 px are
  shrunk for display only. Files dropped while unsaved changes exist ask before opening a
  project but add references or import SVGs straight away. No test drives a real OS drop; the
  tests inject dropped-file events.
- **Other machine formats** (DST, PES, etc.). Only JEF is written.
- **Machine-specific hoop limits** beyond the five hoop codes.

## Application

The desktop editor (`crates/app`, egui) covers drawing rectangles, ellipses and polylines,
selecting and moving, per-object stitch and color settings, undo/redo, project save/open, and
JEF export, and asks before discarding unsaved changes. Missing:

- **More canvas editing.** Shapes can be moved and resized by handles, and polyline points
  can be dragged, inserted (double-click a segment) and deleted (Ctrl+click). Shift/Ctrl-click or
  Ctrl+A selects several objects, which move, delete, duplicate, recolor, copy, cut and paste
  together. Rotation and flipping are applied in place (rects and ellipses at non-right angles
  become polylines; text keeps an `angle_deg` but can't be mirrored). A multi-selection has a
  rotate handle above its box (Shift steps 15 degrees); a single object has none (use the
  inspector). A drag box over empty space selects what it touches (Shift adds; Space+drag pans).
  Resizing works through the group box; text scales uniformly. View > Snap snaps drawing, moving,
  resizing and polyline points to the visible grid, ruler guides and other objects' edges and
  centers, and a move also snaps to gaps equal to ones already between other objects (Alt
  bypasses it all); there is no distance read-out while dragging. Groups (Ctrl+G) are flat: no
  nesting, and a member can't be edited alone until the group is dissolved. Guides are straight
  horizontal/vertical lines only (no angled guides, no numeric entry), and the measure tool is
  not kept in the project.
- **Stitch preview performance.** Stitches are drawn as immediate-mode lines with only
  bounding-box culling, and the project is recompiled synchronously on every change (including
  every frame of a drag). Large designs (tens of thousands of stitches and up) will get slow.
  Likely fixes: render to a cached texture or a GPU callback, and compile off the UI thread.
- **Stitch simulation/playback** and a more thread-like rendering (shading, thickness).
- **Other platforms.** Only built and run on Windows so far.
- **Web build.** The core has no native dependencies and egui can target WASM, but neither has
  been tried (file dialogs and the screenshot tool would need web equivalents).

## Images

- **Auto-digitizing limits.** "Digitize" on a picture reference makes fill objects: the picture
  is averaged into cells of at least 0.3 mm, snapped to Janome threads, cut to the N most used
  threads, small patches and slivers under ~0.9 mm wide are merged into neighbors, and each
  patch's outline is traced and simplified. Missing: thin lines become narrow fills or vanish
  (no satin or running-stitch detection, so outlined cartoon art loses thin outlines); no
  k-means or dithering, so photos and gradients come out as blotchy bands; no choice of fill
  angle per patch; outlines follow the cell staircase loosely (about one cell of error); and the
  background is skipped only when one color covers at least half of the picture's border.
  Unverified on a machine like everything else.
- **Single-file project container.** Built: `stitched_up_core::store` reads and writes one zip
  (`project.json` plus `assets/<content-hash>.<ext>`, stored uncompressed, entries CRC-checked),
  `.json` projects keep opening (it sniffs the `PK` signature), the editor and `stitched-up
  build` open either, and the editor saves by writing a temporary file, flushing it and renaming
  it over the target (`std::fs::rename`, not `ReplaceFileW`). Every project saves as a
  `.stitched` container (saving one opened from `.json` writes a `.stitched` beside it);
  `import-svg -o x.json` still writes plain JSON. The crash-recovery autosave uses the
  same format, so reference files come back too (it rewrites the whole file, pictures included,
  every 20 seconds while there are unsaved changes). Being a zip is a convenience (anyone can
  unzip a project to rescue its pictures), not a promise of compatibility: the reader only takes
  what it wrote, so a project unzipped and re-zipped with compression by hand won't open. No
  zip64 (4 GiB limit). **Revisit if saves get
  slow** (big embedded images, a rewrite on every save and autosave): move to a custom
  single-file layout, either (a) two alternating checksummed headers with a generation counter
  pointing at a directory of named blobs, writing changed blobs into free space and flipping the
  inactive header (LMDB/bbolt style; the `redb` crate is a ready-made version), or (b)
  append-only blobs plus a trailing directory, compacted atomically when mostly garbage (PDF
  incremental update style). Either needs real flushes in the right order, checksums, fallback
  to the previous header on open, and tests that truncate the file at every byte offset and flip
  bits. Avoid in-place paged layouts without that header flip (OLE/HDF5 style), which are the
  ones that corrupt after crashes.
