# Project format

A project is JSON. The editor saves it as a `.stitched` file: a zip holding `project.json` plus
`assets/` (reference pictures and JEF files). A bare `.json` project opens everywhere too, which
is the easy way to write one by hand.

- Units are millimetres. The origin is the hoop center and +y points down.
- Unknown fields are rejected, so a typo is an error instead of being silently ignored.
- Building prints a warning if the design doesn't fit the hoop.

## Top level

| Field | Default | Meaning |
|---|---|---|
| `version` | `1` | Format version; only 1 exists |
| `name` | empty | Design name |
| `hoop` | `"110x110"` | `50x50`, `110x110`, `126x110`, `140x200` or `200x200` |
| `settings` | see [Settings](#settings) | Design-wide stitch settings |
| `objects` | required | What to sew, in order |

The editor also writes `guides` and `references`, which never affect the stitches.

## Objects

| Field | Meaning |
|---|---|
| `geometry` | The shape; see [Geometry](#geometry) |
| `stitch` | How to sew it; see [Stitches](#stitches) |
| `color` | `"#rrggbb"`, snapped to the nearest Janome thread, or `{"jef": 10}` for a palette index (1-78) |
| `id` | Optional name |
| `group` | Optional number; objects sharing one are selected and moved together in the editor |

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
| `rails` | `left`, `right`: two open edges that satin zig-zags between |

### Text

| Field | Default | Meaning |
|---|---|---|
| `text` | required | Use `\n` for a new line |
| `x`, `y` | required | Anchor on the first baseline |
| `height_mm` | required | Height of capital letters |
| `font` | `sans_bold` | `sans`, `sans_bold` or `serif_bold` |
| `font_file` | none | Path to a TrueType/OpenType font to use instead; the font is not stored in the project |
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
| `angle_deg` | `0` | Row angle |
| `angle_end_deg` | none | Turn the rows gradually to this angle across the shape |
| `stitch_length_mm` | `3.5` | Stitch length |
| `style` | `tatami` | `tatami` (rows) or `contour` (loops inward from the outline) |
| `stagger` | `thirds` | Needle-drop pattern: `thirds`, `halves`, `aligned` or `random` |
| `underlay` | `false` | Sew a sparse crosswise layer first |
| `underlay_mm` | from settings | Row spacing of the underlay |
| `outline` | `false` | Sew a running lap around the edge afterwards |
| `border_mm` | `0` (none) | Sew a satin border this wide around the edge |
| `border_density_mm` | `density_mm` | Stitch spacing of the border |
| `border_underlay` | `false` | Sew underlay beneath the border |

### `cross`

| Field | Default | Meaning |
|---|---|---|
| `size_mm` | `2` | Size of each cross |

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

## Settings

Designs created in the editor start with some settings on that are off in files that leave them
out, so older files keep sewing the same way. Where the two differ, both defaults are shown.

| Field | Default | In new designs | Meaning |
|---|---|---|---|
| `knockout` | `false` | `true` | Skip the part of a fill that later fills cover |
| `knockout_overlap_mm` | `0.3` | | How far a fill still runs under the one covering it |
| `group_colors` | `false` | `true` | Sew same-colored objects together when they can't overlap |
| `smart_travel` | `false` | `true` | Sew along outlines instead of jumping, and start objects near the needle |
| `satin_split_mm` | `0` (off) | `7` | Split satin wider than this into side-by-side columns |
| `auto_underlay_mm` | `0` (off) | `3.5` | Add underlay to satin wider than this |
| `pull_compensation_mm` | `0` | | Lengthen fill rows and widen satin to offset fabric pull |
| `lock_stitches` | `true` | | Secure the thread at the start and end of each object and around trims |
| `lock_length_mm` | `0.8` | | Lock stitch length |
| `underlay_spacing_mm` | `2` | | Row spacing of fill underlay and zig-zag underlay |
| `satin_underlay_length_mm` | `2.5` | | Stitch length of satin's running underlay |
| `trim_jumps` | `false` | | Trim the thread before long jumps |
| `trim_threshold_mm` | `3` | | Jumps longer than this count as long |
| `max_stitch_mm` | `12` | | Split stitches longer than this |
| `min_text_height_mm` | `4` | | Warn about filled text shorter than this |
