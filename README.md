# stitched-up

Design embroidery for Janome machines: draw it in a desktop editor or describe it in JSON, then
export a `.jef` file to copy to a USB stick.

![The editor showing a star badge as stitches, with tools on the left and stitch settings on the right](docs/editor.png)

> **Early days:** nothing made with stitched-up has been sewn on a real machine yet. The files
> are only checked against [pyembroidery](https://github.com/EmbroidePy/pyembroidery), so try
> scrap fabric first.

## Quick start

You need a recent stable [Rust](https://rustup.rs) toolchain. The editor has only been run on
Windows so far.

```
cargo run -p stitched-up-app -- examples/hello.json
```

Change something, then press Ctrl+E to export a `.jef`.

## What it does

- **Shapes and text:** rectangles, ellipses, polylines, and text in bundled or your own fonts.
- **Stitches:** running, satin, fill, cross-stitch, appliqué and sequin placement, in Janome
  thread colors, with a live stitch preview.
- **Artwork:** import an SVG as editable shapes, or turn a flat-colored PNG or JPEG into fills.
- **Tracing:** put a picture or an existing `.jef` behind the design as a reference.
- **Layout:** snapping, guides, rulers, alignment, groups, and undo.

Projects save as `.stitched` files. Keep them: a `.jef` holds only stitches and can't be turned
back into an editable design.

## Editor controls

| Action | Input |
|---|---|
| Select, Rectangle, Ellipse, Polyline, Text, Measure | V, R, E, P, T, M |
| Zoom / pan | Scroll / middle-drag, right-drag or Space+drag |
| Fit the view | Home |
| Finish a polyline | Enter |
| Add / delete a polyline point | Double-click a segment / Ctrl+click a point |
| Add to the selection | Shift+click, or Shift+drag a box |
| Group / ungroup | Ctrl+G / Ctrl+Shift+G |
| Rotate 90° | Ctrl+R |
| Bypass snapping | Hold Alt |
| Add a guide | Drag out of a ruler |
| Export `.jef` | Ctrl+E |

The usual shortcuts for new, open, save, undo, redo, copy, cut, paste and select all work too.
You can also drop projects, SVGs, pictures and `.jef` files onto the window. Unsaved work is
autosaved every 20 seconds and can be restored after a crash.

## Command line

```
# Compile a project to examples/hello.jef, with an SVG preview of the stitches
cargo run -p stitched-up-cli -- build examples/hello.json --svg hello.svg

# Show a JEF file's hoop, size, stitch count and threads
cargo run -p stitched-up-cli -- inspect examples/hello.jef

# Convert an SVG drawing to a project
cargo run -p stitched-up-cli -- import-svg examples/badge.svg -o badge.stitched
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
| `tools` | Cross-check of output against pyembroidery |

[AGENTS.md](AGENTS.md) covers the architecture and conventions, and
[UNIMPLEMENTED.md](UNIMPLEMENTED.md) lists what is missing or unverified.

## License

[MIT](LICENSE). The thread palette comes from pyembroidery (also MIT), and the bundled DejaVu
fonts have their own license; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

"Janome" and "JEF" are trademarks of their respective owners. This project is not affiliated with
or endorsed by Janome.
