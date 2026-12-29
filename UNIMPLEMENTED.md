# Not yet implemented

Everything listed here is missing or only partly done. This file lists gaps only: when a
feature lands, **delete its entry** (see AGENTS.md). Git history is the record of what was done.

Entries are roughly ordered by importance within each section.

## Unverified

- **Real-machine sew-out.** One JEF has been sewn: a 50 x 33 mm filled oval with a
  0.3 mm satin border and running lap, and 6 mm serif filled lettering, with no underlay or
  trims, from an editor build that predated smart travel. The machine read the file, but the
  fill looked rough and the thread broke a few times. Likely causes (not yet confirmed by a
  second sew-out): no underlay, a border too narrow to cover that put about 1000 needle holes
  of 0.6 mm or less along the edge, and untrimmed jumps. The editor now warns about all three.
  Stitch quality (density, pull, trims, every stitch type) is otherwise unjudged.
- **DST and PES.** Written from the format descriptions and read back by pyembroidery, never by a
  machine. PES files hold only the PEC section (no outline data for editing software), their
  hoop is not recorded, and trims in DST are the usual three small jumps.
- **Hoop codes.** Header codes are known for 50x50, 110x110, 126x110, 140x200 and 200x200. Larger
  hoops are written with code 0 (110x110), as pyembroidery does for designs that fit no hoop it
  knows; whether a machine accepts that is untested. libembroidery's table disagrees on the codes.
- **Giga Hoop split.** The two-file layout (right side first, left side turned by 180 degrees, each
  centered on its own hoop B field, 50 mm shared) comes from Embird's tutorial and users' accounts,
  not from a Janome specification. It has not been sewn, so neither the side order nor the
  alignment is confirmed.
- **Fourth hoop-clearance slot in the JEF header.** We copy the 140x200 values, as other
  writers do. Its real meaning is unknown.
- **Lock stitch pattern.** Tie-in/tie-off stitches are a 0.8 mm forward-and-back stroke at the
  start and end of each object and around trims (`settings.lock_stitches`, on by default). The
  length and shape are a reasonable guess, and a machine that adds its own locks on trim may
  double up.
- **Trim encoding.** A JEF trim is written as three zero-length jumps (`80 02 00 00`). The count
  may be machine-dependent. The loose-thread warning assumes the machine leaves untrimmed jumps
  alone; a machine set to cut long jumps by itself would make it a false alarm.

## Stitch generation

- **Satin lettering.** Strokes are found by thinning a rasterized glyph, a heuristic tuned for
  strokes of roughly 1.5 to 7 mm (warnings below 4 mm and above 30 mm tall). Strokes are pulled
  back where they meet, but some overlap remains at junctions, and where several strokes meet at a
  point (the middle of W, the spine of S) the stitches fan from one spot. Serif fonts below
  about 8 mm come out ragged. Strokes inside a letter are joined
  by travel stitches with `settings.optimize_order`; separate letters are still joined by jumps
  unless `settings.join_gap_mm` covers the gap. Underlay is a center run only, and `width_mm` is
  ignored.
- **Text layout.** Kerning uses a font's `kern` table or GPOS pair adjustments, nothing else: no
  ligatures, contextual forms or complex-script shaping, left to right only. Text on a path takes
  only the first line's path, can't be flipped, opens gaps on tight bends, and the path can't be
  edited as a curve afterwards. The single-line style is the thinned skeleton of an outline font,
  not a true single-stroke font. No underline or outline effects.
- **Satin.** The column direction is smoothed over a fixed window, so corners fan out. Wide satin
  is split into side-by-side columns with a visible seam. Two-rail satin (`rails`) has no
  inside-corner handling or splitting, and can't be turned back into two lines.
- **Underlay.** Missing: edge-walk or other underlay for fills, underlay that follows a satin
  border, and an inset that depends on fabric or width.
- **Pull compensation.** Fills are lengthened along their rows only, not across them. Contour,
  spiral and motif fills ignore it. Nothing is tuned to any fabric.
- **Travel and order.** Breaks between rows that don't touch one outline still jump, as do detours
  over 30 mm. Object order is a greedy nearest-first pass that keeps the order of anything whose
  bounding boxes could overlap, so it is not the shortest possible. The layers of one object (fill
  underlay, fill, border underlay, border) are joined by jumps even with `smart_travel`, so a
  bordered fill trims, or leaves loose thread, two or more times on its own; travel could run
  under the layer that comes next instead.
- **Fill styles.** Rows that turn from one angle to another do so in strips about 2.5 mm wide.
  Spirals break into several where the shape pinches. Motifs are five fixed patterns, cut at the
  edge of the shape rather than fitted to it, and can't be drawn by the user.
- **Overlap knockout.** Only dense fills cover, and only fills are cut: not satin, borders or
  underlay edges. There is no per-object control.
- **Stitch-density safety.** Warnings use fixed guesses (satin under 1 mm, dense fills over
  900 mm² without underlay among them), and nothing checks stitch length, many short stitches, needle
  holes piled in one spot (satin lettering puts up to 8 in a 0.5 mm square where strokes meet)
  or several objects piled on each other. The warnings only describe the problem: there is no
  button to fix it.
- **Cross-stitch and sequins.** Cross-stitch can't be filled from a picture. Sequins are only
  placement points joined by ordinary thread: no known JEF command feeds a sequin attachment.
- **Appliqué.** The stops between its steps are color changes, since JEF writes no separate stop.
  The editor says what to do at each one, but the machine can't.

## Project model

- **Combining shapes.** The result is a polyline (or a shape with holes) in place of the originals,
  so curves lose their handles and only undo brings the parts back.
- **Two-color borders.** Color grouping ignores a border's own thread, so several such objects
  change thread more often than they need to.
- **Curves.** A curve's paths can't be joined, split or drawn closed by clicking the first node
  (tick "Closed" in the inspector), and there is no button to make a node smooth or a corner.
- **Transforms and structure.** Rotation and flipping are applied to the geometry, so there is no
  stored transform, and there are no reusable components.
- **Thread brands.** Objects always use a Janome color. A chart (Brother's, or one loaded from a
  file) only lists the closest match, and PES colors are matched from the Janome color, not from
  the original hex. No other brand's chart is bundled.
- **Project format migration.** `version` is checked, but only version 1 exists and there is
  no migration path.
- **Older projects keep older defaults.** A file saved before a setting existed loads with it off
  (no smart travel, shortest order, trimming or auto underlay), so it sews worse than the same
  design started today, and nothing offers to switch the new defaults on. New text is filled
  whatever its height, even where satin would suit small lettering better.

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
- **Reference layers.** A JEF reference can't become editable objects, and there is no
  pick-a-color eyedropper. Cropping is by percentages in the panel, not by dragging. Pictures over
  2048 px are shrunk for display only. No test drives a real OS file drop.
- **Other formats.** Nothing but JEF can be read, and only JEF, DST and PES are written.
- **Giga Hoop.** Only JEF exports are split into the two positions, and the place of the cut can't be
  chosen. No alignment marks are added. The stitch player shows the design before it is split.
- **Machine-specific hoops.** Every hoop is offered whatever the machine, and custom sizes can't be
  entered.

## Application

- **Canvas editing.** A rotated rectangle becomes a polyline, there is no distance read-out while
  dragging, guides are straight horizontal or vertical lines only, and
  measurements are not kept in the project.
- **Large designs.** Compiling moves to a worker thread when it is slow and the drawn stitches are
  cached, but neither has been measured on a design near 100,000 stitches. The whole stitch layer
  is sent to the GPU every frame, and a change still recompiles everything rather than the object that changed.
- **Other platforms.** Only built and run on Windows so far.
- **Releases.** There is no installer and no update check. A build is a zipped exe copied by hand,
  and the only way to tell builds apart is the commit hash in the menu bar.
- **Web build.** The core has no native dependencies and egui can target WASM, but neither has
  been tried (file dialogs and the screenshot tool would need web equivalents).

## Images

- **Auto-digitizing.** Outlines follow the cell grid loosely (about one 0.3 mm cell of error).
  Outlines of a drawing come out as several strokes, broken at junctions. Photos become plain
  areas of color with no shading or dithering. Every patch has the same fill angle. The background
  is skipped only when one color covers at least half of the picture's border.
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
