# stitched-up

Design embroidery for Janome machines: draw it in a desktop editor or describe it in JSON, then
export a `.jef` file to copy to a USB stick. It also writes `.dst` and `.pes` for other machines.

![The editor showing a star badge as stitches, with tools on the left and stitch settings on the right](docs/editor.png)

> **Early days:** only one test patch made with stitched-up has been sewn so far, and it came out
> rough. The files are otherwise only checked against
> [pyembroidery](https://github.com/EmbroidePy/pyembroidery), so try scrap fabric first.

## Quick start

You need a recent stable [Rust](https://rustup.rs) toolchain. The editor has only been run on
Windows so far.

```
cargo run -p stitched-up-app -- examples/hello.json
```

Change something, then press Ctrl+E to export the stitches.

## What it does

- **Shapes and text:** rectangles, ellipses, hearts, stars, arches, polylines, Bezier curves, and
  text in bundled fonts or any font on your computer. Join shapes or cut one out of another.
- **Stitches:** running, bean, chain, satin, many kinds of fill, cross-stitch, appliqué and sequin
  placement.
- **Preview:** shaded thread that updates as you draw, and a player that sews the design stitch by
  stitch.
- **Threads:** Janome colors, with the closest match in Brother's chart or one you load.
- **Artwork:** import an SVG as editable shapes, or turn a PNG or JPEG into fills and lines.
- **Tracing:** put a picture or an existing `.jef` behind the design as a reference, crop it by
  its edges, and pick thread colors from it.
- **Layout:** snapping, guides, rulers, alignment, nested groups, and undo.
- **Updates:** the editor checks this repository's releases at startup (Help menu to turn it off
  or check now) and can replace itself with a newer signed build.

Projects save as `.stitched` files. Keep them: a `.jef` holds only stitches and can't be turned
back into an editable design.

## Editor controls

| Action | Input |
|---|---|
| Select, Rectangle, Ellipse, Polyline, Curve, Text, Measure | V, R, E, P, C, T, M |
| Zoom / pan | Scroll / middle-drag, right-drag or Space+drag |
| Fit the view | Home |
| Finish a polyline or curve | Enter |
| Add / delete a point | Double-click a segment / Ctrl+click a point |
| Close a line while drawing | Click its first point |
| Smooth, corner or split a curve node | Click the node, then use the buttons in the inspector |
| Add to the selection | Shift+click, or Shift+drag a box |
| Group / ungroup | Ctrl+G / Ctrl+Shift+G |
| Edit inside a group / leave it | Double-click it / Esc |
| Rotate | Drag the round handle above the selection (Shift: 15° steps), or Ctrl+R for 90° |
| Hide or show | Ctrl+H, or the eye in the object list (hidden objects aren't sewn) |
| Combine shapes | Select two or more, then Join, Cut out or Overlap |
| Bypass snapping | Hold Alt |
| Add a guide | Drag out of a ruler |
| Play or pause the stitch player | Space (open it from View) |
| Export stitches | Ctrl+E |

The usual shortcuts for new, open, save, undo, redo, copy, cut, paste and select all work too.
You can also drop projects, SVGs, pictures and `.jef` files onto the window. Unsaved work is
autosaved every 20 seconds and can be restored after a crash.

## Command line

```
# Compile a project to examples/hello.jef, with an SVG preview of the stitches
cargo run -p stitched-up-cli -- build examples/hello.json --svg hello.svg

# The same for another machine; the extension picks the format (.jef, .dst or .pes)
cargo run -p stitched-up-cli -- build examples/hello.json -o hello.pes

# List the threads to buy, matched to another brand ("brother" or a .csv/.gpl chart)
cargo run -p stitched-up-cli -- threads examples/hello.json --chart brother

# Show a JEF file's hoop, size, stitch count and threads
cargo run -p stitched-up-cli -- inspect examples/hello.jef

# Convert an SVG drawing to a project
cargo run -p stitched-up-cli -- import-svg examples/badge.svg -o badge.stitched

# Digitize a picture into fills and lines, 80 mm wide (--keep-enclosed also sews areas of the
# background color that the artwork surrounds, like the white of an eye)
cargo run -p stitched-up-cli -- digitize logo.png -o logo.stitched --width 80 --colors 6
```

## Writing designs by hand

A design is a list of objects, sewn in order. Each has a shape, a stitch and a color:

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

Units are millimetres from the hoop center, with +y pointing down. See the
[project format reference](docs/project-format.md) for every option, and [examples/](examples)
for complete designs.

## Development

```
cargo test --workspace
```

| Path | Contents |
|---|---|
| `crates/jef` | JEF reader/writer and the Janome thread palette |
| `crates/core` | Project model, stitch generation and compiling |
| `crates/cli` | The `stitched-up` command |
| `crates/app` | The desktop editor (egui) |
| `tools` | Cross-check of output against pyembroidery, and the release script |

[docs/releasing.md](docs/releasing.md) covers cutting a release and the signing key.
[AGENTS.md](AGENTS.md) covers the architecture and conventions, and
[UNIMPLEMENTED.md](UNIMPLEMENTED.md) lists what is missing.

## License

[MIT](LICENSE). The thread palettes come from pyembroidery (also MIT), and the bundled
fonts have their own licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

"Janome", "JEF", "Brother" and "Tajima" are trademarks of their respective owners. This project
is not affiliated with or endorsed by any of them.
