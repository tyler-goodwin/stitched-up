# stitched-up

Design embroidery for Janome machines. Describe a design in JSON, get a `.jef` file you can
copy to a USB stick.

Status: early. The core library, CLI and a basic desktop editor work. Text can be filled,
outlined or sewn as satin lettering (a heuristic), and output has not been sewn on a real machine.

## Desktop editor

```
cargo run -p stitched-up-app -- examples/hello.json
```

Draw rectangles, ellipses, polylines and text (tool keys: V select, R rectangle, E ellipse, P polyline, T text, M measure), pick a stitch type (running, satin, fill, cross-stitch, sequins, appliqué) and a
Janome thread color for each, and see the stitches rendered live. Save projects (as `.stitched`
files), import SVG artwork (File > Import SVG;
curves are flattened, holes kept), add a JEF or PNG/JPEG picture as a locked reference layer behind the design (File > Add reference; Adjust in its panel lets you drag it and size it by a corner, and Digitize turns a picture of flat artwork into fill objects), drop `.svg`, `.jef`, pictures or projects onto the window, and export a `.jef` from the File menu. Scroll to zoom, middle- or right-drag (or hold Space and
drag) to pan, drag a box over empty space to select what it touches (Shift adds; Alt: only what it fully contains), Ctrl+Z / Ctrl+Y to undo and redo. Select a shape to get handles: drag
a corner or edge to resize, drag a polyline point to reshape it, double-click a segment to add a
point, Ctrl+click a point to delete it. Shift+click (or Ctrl+A) selects several objects to move, resize (drag the handles on the group's box), delete, duplicate or recolor together;
Ctrl+C / X / V copy, cut and paste, and Ctrl+R rotates 90 degrees (more under Edit and in the inspector). View > Snap (Alt bypasses it) snaps to the visible grid, guides, other objects' edges and centers, and equal gaps. Rulers run along the top and left edges; drag out of a ruler to make a guide (drop it back on a ruler to delete it) and the Measure tool reads distances. Ctrl+G groups the selection so it selects, moves and copies as one (Ctrl+Shift+G ungroups). Select several objects to align them, space them evenly or rotate them by the handle above the group box (Shift steps 15 degrees); selections also align to the hoop (inspector or Edit > Align to hoop). Edit > Center design in hoop recenters everything. File > Open Recent lists your last 8 projects, and unsaved work is autosaved every 20 seconds so it can be restored after a crash (both live in the per-user config folder, e.g. `%APPDATA%\stitched-up`).

## Command line

```
cargo run -p stitched-up-cli -- build examples/hello.json --svg hello.svg
cargo run -p stitched-up-cli -- inspect examples/hello.jef
```

`build` takes a `.json` or `.stitched` project and writes `hello.jef` next to the input (or wherever `-o` says) and prints a summary.
`--svg` also writes a preview of the stitches, which is handy for checking a design without
sewing it. `inspect` prints a JEF file's hoop, size, stitch count and threads.

`stitched-up import-svg art.svg` converts a drawing to a project (`art.stitched`) the same way;
give `-o art.json` to get plain JSON for hand-editing instead.

## Project format

Projects are saved as `.stitched` files: a zip holding `project.json` (the design, described below) plus `assets/` (reference pictures and JEF files). A bare `.json` project, like the examples, opens everywhere too, which is handy for writing one by hand. Units are millimetres, origin at the hoop center, +y pointing down.

```json
{
  "version": 1,
  "hoop": "110x110",
  "objects": [
    {
      "geometry": { "type": "ellipse", "cx": 0, "cy": 0, "rx": 30, "ry": 22 },
      "stitch": { "type": "fill", "density_mm": 0.4, "angle_deg": 45 },
      "color": "#1e77ac"
    }
  ]
}
```

Text is laid out from bundled fonts (`sans`, `sans_bold`, `serif_bold`); `height_mm` is the height of
capital letters and `x`, `y` is the start of the first baseline (`angle_deg` turns it clockwise about that point). Fill it for bold lettering (about
5 mm tall or more), use `satin` for satin lettering (a column along each stroke; best for letters
5 to 30 mm tall; `width_mm` is ignored), or use a running stitch for an outline. See `examples/text.json`.

Objects are sewn in order. Consecutive objects of the same color share a thread.

| | Options |
|---|---|
| `hoop` | `110x110` (default), `50x50`, `140x200`, `126x110`, `200x200` |
| `geometry` | `polyline` (`points`, `closed`), `rect` (`x`, `y`, `width`, `height`), `ellipse` (`cx`, `cy`, `rx`, `ry`), `text` (`text`, `x`, `y`, `height_mm`, `font`, `align`, `letter_spacing_mm`, `angle_deg`, `kerning`, `mirror`, `font_file`: a TrueType/OpenType path, `path`: points to run the text along), `compound` (`rings`: closed outlines filled even-odd, so inner ones are holes), `rails` (`left`, `right`: two open edges; satin zig-zags between them, see Edit > Two open lines to two-rail satin) |
| `stitch` | `running` (`length_mm`, `centerline`: for text, one line down each stroke), `cross` (`size_mm`), `sequins` (`diameter_mm`; placement points only), `applique` (`width_mm`, `density_mm`, `guide_color`; placement, tack-down and cover as separate thread blocks), `satin` (`width_mm`, `density_mm`, `underlay`, `underlay_kind`: `center_run`, `edge_run`, `zigzag` or `edge_and_zigzag`, `underlay_mm`), `fill` (`density_mm`, `angle_deg`, `stitch_length_mm`, `underlay`, `underlay_mm`: its row spacing, `outline`: sew a running lap around the edge after the fill, `border_mm`: a satin column of that width around the edge (`border_density_mm`, `border_underlay`; the fill is cut back under it when `knockout` is on), `style`: `tatami` or `contour`, `angle_end_deg`: turn the rows to this angle across the shape, `stagger`: `thirds`, `halves`, `aligned` or `random`) |
| `color` | `"#rrggbb"`, snapped to the nearest Janome thread, or `{"jef": 10}` for a palette index (1-78) |
| `settings` | `knockout` (skip the fill that later fills cover, default off in files, on for new designs), `knockout_overlap_mm`, `smart_travel` (sew along outlines instead of jumping and start objects near the needle, default off in files, on for new designs), `auto_underlay_mm` (underlay for satin wider than this, default 0 = off, 3.5 for new designs), `satin_split_mm` (sew satin wider than this as side-by-side columns, default 0 = off, 7 for new designs), `pull_compensation_mm` (lengthen fill rows / widen satin to offset fabric pull, default 0), `group_colors` (sew same-colored objects together when they can't overlap; default off in files, on for new designs), `lock_stitches` (default on), `lock_length_mm`, `underlay_spacing_mm`, `satin_underlay_length_mm`, `min_text_height_mm`, `trim_jumps`, `trim_threshold_mm`, `max_stitch_mm` |

Unknown fields are rejected, so typos produce an error instead of being silently ignored.
A warning is printed if the design doesn't fit the chosen hoop.

The JSON file is the real source of truth: a JEF contains only stitches and can't be turned
back into shapes, fonts, or fill settings.

## Layout

- `crates/jef`: JEF reader/writer and the Janome thread palette.
- `crates/core`: project model, stitch generation, and the compile step.
- `crates/cli`: the `stitched-up` command.
- `crates/app`: the egui desktop editor.
- `tools/`: a script that cross-checks output with [pyembroidery](https://github.com/EmbroidePy/pyembroidery).

## Development

```
cargo test --workspace
```

See [AGENTS.md](AGENTS.md) for conventions and [UNIMPLEMENTED.md](UNIMPLEMENTED.md) for what
is missing (better satin, more underlay types, more editing tools, and more).

## Licensing and trademarks

The thread palette comes from pyembroidery (MIT); see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
"Janome" and "JEF" are trademarks of their respective owners; this project is not affiliated
with or endorsed by Janome.
