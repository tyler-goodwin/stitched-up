# Not yet implemented

Everything listed here is missing or only partly done. This file lists gaps only: when a
feature lands, **delete its entry** (see AGENTS.md). Git history is the record of what was done.

Entries are roughly ordered by importance within each section.

## Stitch generation

- **Satin lettering.** Strokes are found by thinning a rasterized glyph, a heuristic tuned for
  strokes of roughly 1.5 to 7 mm (warnings below 4 mm and above 30 mm tall). Strokes are pulled
  back where they meet and cut at sharp turns (mitred at the point), but some overlap remains at
  junctions, and where needle holes would still pile up some are simply left out. Serif fonts
  below about 8 mm come out ragged. Strokes inside a letter are joined
  by travel stitches with `settings.optimize_order`; separate letters are still joined by jumps
  unless `settings.join_gap_mm` covers the gap. Underlay is a center run only, and `width_mm` is
  ignored.
- **Text layout.** Kerning uses a font's `kern` table or GPOS pair adjustments, nothing else: no
  ligatures, contextual forms or complex-script shaping, left to right only. Text on a path takes
  only the first line's path, can't be flipped, opens gaps on tight bends, and the path can't be
  edited as a curve afterwards. The single-line style is the thinned skeleton of an outline font,
  not a true single-stroke font. No underline or outline effects.
- **Satin.** The column direction is smoothed over a window as wide as the column, so a sharp
  corner of a satin line comes out rounded on the outside (with short stitches inside) rather
  than mitred. Wide satin is split into side-by-side columns with a visible seam. Two-rail satin (`rails`) has no
  inside-corner handling or splitting, and can't be turned back into two lines.
- **Underlay.** A fill's edge-run inset is one project setting: it doesn't change with the width
  of the shape, and nothing chooses it from the fabric.
- **Pull compensation.** Push compensation (across rows) is one project setting with no
  per-object value, and contour, spiral and motif fills grow by the pull evenly all round rather
  than along any stitch direction. Nothing is tuned to any fabric.
- **Travel and order.** A fill's rows are chained in one fixed order, so a strip left beside a hole
  can need a detour of over 30 mm along the edge, which still jumps; travel under rows not yet
  sewn is never used. Object order is a greedy nearest-first pass that keeps the order of anything whose
  bounding boxes could overlap, so it is not the shortest possible. Without `smart_travel` the
  layers of one object (underlay, fill, border) are still joined by jumps.
- **Fill styles.** Rows that turn from one angle to another do so in strips about 2.5 mm wide.
  Spirals break into several where the shape pinches. Motifs are five fixed patterns, cut at the
  edge of the shape rather than fitted to it, and can't be drawn by the user.
- **Overlap knockout.** Dense fills and satin cover, but a fill's satin border doesn't count beyond
  the fill's own outline, and only fills are cut: not satin, borders or underlay edges. There is
  no per-object control.
- **Stitch-density safety.** Warnings use fixed guesses (satin under 1 mm, dense fills over
  900 mm² without underlay, more than 6 needle holes within 0.3 mm among them, more than 3 fills or
  satins over the same 4 mm², stitches under 0.5 mm or stitch lengths over 7 mm). Stitches under
  0.5 mm are merged away only on straight stretches; at corners and the narrow tips of satin
  columns they stay and are only reported. Pile-ups of needle holes, short stitches and small
  text have no one-click fix (the other warnings do).
- **Cross-stitch and sequins.** Cross-stitch can't be filled from a picture. Sequins are only
  placement points joined by ordinary thread: no known JEF command feeds a sequin attachment.
- **Appliqué.** The stops between its steps are color changes, since JEF writes no separate stop.
  The editor says what to do at each one, but the machine can't.

## Project model

- **Combining shapes.** The result is a polyline (or a shape with holes) in place of the originals,
  so curves lose their handles and only undo brings the parts back.
- **Two-color borders.** Color grouping ignores a border's own thread, so several such objects
  change thread more often than they need to.
- **Curves.** Joining always takes the two nearest open ends (you can't pick which paths), and
  only one node can be selected at a time.
- **Transforms and structure.** Rotation and flipping are applied to the geometry, so there is no
  stored transform, and there are no reusable components.
- **Thread brands.** Objects always use a Janome color. A chart (Brother's, or one loaded from a
  file) only lists the closest match, and PES colors are matched from the Janome color, not from
  the original hex. No other brand's chart is bundled.
- **Project format migration.** `version` is checked, but only version 1 exists and there is
  no migration path.
- **Older projects keep older defaults.** A file saved before a setting existed loads with it off;
  the Project panel offers to switch the recommended ones on, but per-object defaults (underlay,
  edge runs) of shapes already in the file are left as they were.

## Import and export

- **SVG import.** Not imported: images, patterns, filters, markers, line joins and caps, text on
  a path, per-letter text positions and `preserveAspectRatio` other than the default. Beyond that:
  - Text uses a bundled font. A span without its own position takes the style of the text before it.
  - Linear gradients are sewn as two threads whose rows thin out and close up, radial ones as up
    to 8 rings of plain color. Focal points and repeating gradients are ignored, and gradient
    strokes become their first color.
  - Opacity fades a color towards white, whatever is underneath. Groups fade shape by shape.
  - Masks are all or nothing: areas lighter than middle gray show.
  - CSS is only tag, `.class` and `#id` selectors, compounds and comma lists.
  - Colors snap to the nearest Janome thread without reducing their number.
- **Reference layers.** A JEF reference can't become editable objects. Picking a color takes the
  nearest Janome thread, and a picture can only be cropped to a rectangle. Pictures over 2048 px
  are shrunk for display only. No test drives a real OS file drop.
- **Other formats.** Nothing but JEF can be read, and only JEF, DST and PES are written.
- **Giga Hoop.** Only JEF exports are split into the two positions. A chosen cut is one straight
  line for everything. Alignment marks are sewn in the first object's thread and have to be
  unpicked. The stitch player shows the design before it is split.
- **Machine-specific hoops.** Every hoop is offered whatever the machine. A custom sewing area is
  marked in the file as the smallest listed hoop that holds it, so the machine shows that hoop.

## Application

- **Canvas editing.** A rotated rectangle becomes a polyline, guides are straight horizontal or vertical lines only, and
  measurements are not kept in the project.
- **Large designs.** Measured once (release build, `large_design_timings` in the app tests): a
  design of 140,000 stitches compiles in about 160 ms, on a worker thread, and a frame of the
  stitch view costs about 1 ms plus 6 ms to tessellate. Only on one Windows PC, not on a slow
  machine. The whole stitch layer is sent to the GPU every frame, and a change still recompiles
  everything rather than the object that changed.
- **Other platforms.** Only built and run on Windows so far.
- **Releases.** Updates come from GitHub Releases (`docs/releasing.md`), but releases are built
  and published by hand on Windows: there is no CI build, no installer, and only one update
  channel. No release has been published yet, so the download and in-place replacement have not
  been tried against a real release (signing and verification have been checked locally).
- **Web build.** The core has no native dependencies and egui can target WASM, but neither has
  been tried (file dialogs and the screenshot tool would need web equivalents).

## Images

- **Auto-digitizing.** Filled areas get curves fitted to their outlines, but drawn lines (sewn as
  running or satin lines) are still straight segments. Where three or
  more drawn lines meet, only those carrying on nearly straight are joined. Photos become plain areas of color with
  no shading or dithering. Fill angles follow each patch's long axis, without regard to its
  neighbours. The background is skipped only when one color covers at least half of the picture's
  border, and areas of that color the artwork encloses are either all sewn or all skipped (the
  white of an eye and the inside of a letter O can't be told apart).
- **Single-file project container.** The whole file is rewritten on every save and on every
  20-second autosave, embedded pictures and fonts included. No zip64 (4 GiB limit), and it reads
  only what it wrote: a project unzipped and re-zipped with compression won't open. **Revisit if
  saves get slow:** move to a custom single-file layout, either (a) two alternating checksummed
  headers with a generation counter pointing at a directory of named blobs, writing changed blobs
  into free space and flipping the inactive header (LMDB/bbolt style; the `redb` crate is a
  ready-made version), or (b) append-only blobs plus a trailing directory, compacted atomically
  when mostly garbage (PDF incremental update style). Either needs real flushes in the right
  order, checksums, fallback to the previous header on open, and tests that truncate the file at
  every byte offset and flip bits. Avoid in-place paged layouts without that header flip (OLE/HDF5
  style), which are the ones that corrupt after crashes.
