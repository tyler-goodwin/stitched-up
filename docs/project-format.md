# Project format

A project is JSON. The editor saves it as a `.stitched` file: a zip holding `project.json` plus
`assets/` (reference pictures, JEF files and fonts). A bare `.json` project opens everywhere too, which
is the easy way to write one by hand.

- Units are millimetres. The origin is the hoop center and +y points down.
- Unknown fields are rejected, so a typo is an error instead of being silently ignored.
- Building prints a warning if the design doesn't fit the hoop.

## Top level

| Field | Default | Meaning |
|---|---|---|
| `version` | `1` | Format version; only 1 exists |
| `name` | empty | Design name |
| `hoop` | `"110x110"` | A size from the [hoop list](#hoops) |
| `custom_hoop_mm` | none | A sewing area not in the list, `[width, height]` in mm. Replaces the hoop's size for drawing and the fit check; the file is marked for the smallest listed hoop that holds it, and the Giga Hoop split doesn't apply |
| `settings` | see [Settings](#settings) | Design-wide stitch settings |
| `objects` | required | What to sew, in order |
| `group_parents` | empty | For nested groups: which group each inner one is in, e.g. `{"2": 1}` |
| `thread_chart` | none | Another brand's threads to match colors to: `name`, and `threads` with `code`, `name` and `rgb` (`[r, g, b]`) |

The editor also writes `guides` and `references`, which never affect the stitches. Neither does
`thread_chart`: it only changes the thread list.

### Hoops

| `hoop` | Janome name | | `hoop` | Janome name |
|---|---|---|---|---|
| `50x50` | Hoop C | | `230x200` | Giga Hoop D |
| `110x110` | Standard | | `200x280` | RE28 |
| `126x110` | Hoop A/F | | `230x300` | GR |
| `140x140` | SQ14 | | `200x360` | RE36 |
| `140x200` | Hoop B | | `280x280` | SQ28 |
| `200x200` | SQ20 | | `280x460` | RE46 |

Which hoops fit depends on the machine.

The Giga Hoop is sewn in two positions, so a JEF export writes two hoop B files. `rose.jef` becomes
`rose_1.jef`, the right-hand side, sewn first, and `rose_2.jef`, the left-hand side, turned by 180
degrees because the hoop is turned around before it. Both sides reach the middle 50 mm. An object
that fits one side is sewn whole there; wider ones are cut in the middle with a 1 mm overlap. DST and
PES exports are not split.

## Objects

| Field | Meaning |
|---|---|
| `geometry` | The shape; see [Geometry](#geometry) |
| `stitch` | How to sew it; see [Stitches](#stitches) |
| `color` | `"#rrggbb"`, snapped to the nearest Janome thread, or `{"jef": 10}` for a palette index (1-78) |
| `id` | Optional name |
| `group` | Optional number; objects sharing one are selected and moved together in the editor |
| `pull_mm` | Optional pull compensation for this object, instead of the one in settings |
| `hidden` | `true` leaves the object out: it is neither drawn nor sewn |

Consecutive objects of the same color share a thread.

## Geometry

Set `type` to one of these. Points are `[x, y]` pairs.

| `type` | Fields |
|---|---|
| `polyline` | `points`, `closed` (default `false`) |
| `rect` | `x`, `y` (top-left corner), `width`, `height` |
| `ellipse` | `cx`, `cy`, `rx`, `ry` |
| `text` | See below |
| `compound` | `rings`: closed outlines filled even-odd, so inner ones are holes |
| `curve` | `paths`: lines of Bezier curves; see below |
| `rails` | `left`, `right`: two open edges that satin zig-zags between |

### Curves

Each of a curve's `paths` has `nodes` and `closed` (default `false`). Several closed paths fill
even-odd, like `compound`. A node is:

| Field | Default | Meaning |
|---|---|---|
| `at` | required | Where the node is |
| `handle_in` | none | Control point of the segment arriving at the node (a position, not an offset) |
| `handle_out` | none | Control point of the segment leaving it |

A segment with no handle at either end is straight.

### Text

| Field | Default | Meaning |
|---|---|---|
| `text` | required | Use `\n` for a new line |
| `x`, `y` | required | Anchor on the first baseline |
| `height_mm` | required | Height of capital letters |
| `font` | `sans_bold` | `sans`, `sans_bold`, `serif_bold`, `rounded`, `slab`, `condensed`, `comic`, `script`, `brush` or `calligraphy` |
| `font_file` | none | TrueType/OpenType font to use instead: a path, or the name of a font in the project's `assets/` (the editor copies it there) |
| `align` | `left` | `left`, `center` or `right` of the anchor |
| `letter_spacing_mm` | `0` | Extra space between letters |
| `angle_deg` | `0` | Clockwise rotation about the anchor |
| `kerning` | `false` | Apply the font's pair kerning |
| `mirror` | `false` | Mirror left to right |
| `path` | none | Points to run the text along; `x`, `y` and `angle_deg` are then ignored |

Which stitch to use for text:

- **`fill`** for bold lettering, about 5 mm tall or more.
- **`satin`** for a column along each stroke, best from 5 to 30 mm tall.
- **`running`** for an outline, or with `centerline` for a single line down each stroke.

## Stitches

Set `type` to one of these.

### `running`

| Field | Default | Meaning |
|---|---|---|
| `length_mm` | `2.5` | Stitch length |
| `centerline` | `false` | Text only: sew one line down each stroke instead of the outline |
| `style` | `plain` | `plain`, `bean` (each stitch sewn three times), `chain` or `motif` |
| `motif` | `diamond` | For `motif`: `diamond`, `wave`, `zigzag`, `leaf` or `star` |
| `motif_mm` | `5` | Length of one motif |

### `satin`

| Field | Default | Meaning |
|---|---|---|
| `width_mm` | `3` | Column width; ignored for text |
| `density_mm` | `0.4` | Stitch spacing |
| `underlay` | `false` | Sew supporting stitches first |
| `underlay_kind` | `center_run` | `center_run`, `edge_run`, `zigzag` or `edge_and_zigzag` |
| `underlay_mm` | from settings | Underlay stitch length, or zig-zag spacing |

### `fill`

| Field | Default | Meaning |
|---|---|---|
| `density_mm` | `0.4` | Distance between rows |
| `density_end_mm` | none | Change the distance gradually to this across the shape |
| `angle_deg` | `0` | Row angle |
| `angle_end_deg` | none | Turn the rows gradually to this angle across the shape |
| `stitch_length_mm` | `3.5` | Stitch length |
| `style` | `tatami` | `tatami` (rows), `contour` (loops inward from the outline), `spiral` (one line winding inward) or `motif` (rows of a pattern) |
| `motif`, `motif_mm` | `diamond`, `5` | The pattern for `motif`, as for `running` |
| `inset_mm` | `0` | Stop this far inside the edge, or past it if negative |
| `stagger` | `thirds` | Needle-drop pattern: `thirds`, `halves`, `aligned` or `random` |
| `underlay` | `false` | Sew a sparse crosswise layer first (on for new shapes in the editor and SVG imports; dense fills over 900 mm² without it get a warning) |
| `underlay_mm` | from settings | Row spacing of the underlay |
| `underlay_edge` | `false` | Sew a running stitch 0.6 mm inside every outline first, for crisp edges (on for new shapes in the editor, SVG imports and digitized pictures) |
| `outline` | `false` | Sew a running lap around the edge afterwards |
| `border_mm` | `0` (none) | Sew a satin border this wide around the edge |
| `border_density_mm` | `density_mm` | Stitch spacing of the border |
| `border_underlay` | `false` | Sew underlay beneath the border |
| `border_color` | the object's color | Another thread for the border or the running lap |

### `cross`

| Field | Default | Meaning |
|---|---|---|
| `size_mm` | `2` | Size of each cross |
| `angle_deg` | `0` | Rotation of the grid |
| `partial` | `false` | Sew half and quarter stitches along the edge (on for new shapes in the editor) |

### `sequins`

| Field | Default | Meaning |
|---|---|---|
| `diameter_mm` | `4` | Sequin diameter |

Only the placement points are written, joined by ordinary thread. JEF has no known sequin command.

### `applique`

Sews a placement line, a tack-down line and a satin cover as separate thread blocks, so the
machine stops between them.

| Field | Default | Meaning |
|---|---|---|
| `width_mm` | `3` | Width of the satin cover |
| `density_mm` | `0.4` | Stitch spacing of the cover |
| `guide_color` | object's color | Thread for the placement and tack-down lines |
| `tack` | `run` | Tack-down stitch: `run` or `zigzag` |
| `offset_mm` | `0` | Move the cover outward from the outline by this much, or inward if negative |

## Settings

Designs created in the editor start with some settings on that are off in files that leave them
out, so older files keep sewing the same way. Where the two differ, both defaults are shown.

| Field | Default | In new designs | Meaning |
|---|---|---|---|
| `knockout` | `false` | `true` | Skip the part of a fill that later dense fills or satin cover |
| `knockout_overlap_mm` | `0.3` | | How far a fill still runs under the one covering it |
| `group_colors` | `false` | `true` | Sew same-colored objects together when they can't overlap |
| `smart_travel` | `false` | `true` | Sew along outlines instead of jumping, start objects near the needle, and join an object's underlay, fill and border with travel hidden under them |
| `optimize_order` | `false` | `true` | Sew objects that don't touch, and the strokes of satin letters, in the order with least travel |
| `join_gap_mm` | `0` | | Sew across gaps up to this long instead of jumping |
| `satin_split_mm` | `0` (off) | `7` | Split satin wider than this into side-by-side columns |
| `auto_underlay_mm` | `0` (off) | `3.5` | Add underlay to satin wider than this |
| `pull_compensation_mm` | `0` | | Lengthen fill rows and widen satin to offset fabric pull (contour, spiral and motif fills grow by it all round) |
| `giga_cut_mm` | none | | Giga Hoop only: where to cut what spans both positions, -20 to 20 mm right of the center. None picks the place that cuts least |
| `giga_marks` | `false` | | Giga Hoop only: start each part with two small crosses on the cut and stop, to check the second part lines up |
| `edge_underlay_inset_mm` | `0.6` | | How far inside a fill's outline its edge-run underlay is sewn, 0.2 to 3 mm; more for stretchy or thick fabric |
| `push_compensation_mm` | `0` | | Pull a row fill's first and last rows in by this much, 0 to 2 mm, since stitches push the fabric out across the rows |
| `lock_stitches` | `true` | | Secure the thread at the start and end of each object and around trims |
| `lock_length_mm` | `0.8` | | Lock stitch length |
| `underlay_spacing_mm` | `2` | | Row spacing of fill underlay and zig-zag underlay |
| `satin_underlay_length_mm` | `2.5` | | Stitch length of satin's running underlay |
| `trim_jumps` | `false` | `true` | Trim the thread before long jumps (otherwise a warning counts the jumps left to cut by hand) |
| `trim_threshold_mm` | `3` | | Jumps longer than this count as long |
| `max_stitch_mm` | `12` | | Split stitches longer than this |
| `min_text_height_mm` | `4` | | Warn about filled text shorter than this |
