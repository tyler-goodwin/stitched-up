# AGENTS.md

Guidance for AI coding agents working in this repo.

## What this is

`stitched-up` is a design tool for Janome embroidery machines. The long-term goal is a
graphics editor (colors, stitch types, text). Today it is a Rust library and CLI that
compiles a JSON project file into a `.jef` file. No GUI exists yet; the platform for it
(web vs. native Rust GUI) is undecided. Tauri was ruled out by the owner.

## Layout

```
crates/jef/    JEF reader/writer + Janome palette. No stitch logic, no serde.
crates/core/   JSON model, stitch generation, compile to jef::Design, SVG preview.
crates/cli/    `stitched-up build|inspect`.
examples/      Sample projects (hello.json is also used by a core test).
tools/         Python script that cross-checks output with pyembroidery.
```

Pipeline: `project JSON -> model::Project -> generate::plan (mm, float) ->
compile (0.1 mm ints, jumps, color changes) -> jef::Design -> jef::write`.

## Commands

```
cargo test --workspace
cargo run -p stitched-up-cli -- build examples/hello.json -o out.jef --svg out.svg
cargo run -p stitched-up-cli -- inspect out.jef
```

To verify against an independent implementation (needs `pip install pyembroidery pillow`):

```
python tools/verify_with_pyembroidery.py out.jef out.png
```

Tests passing proves self-consistency only. Whether a file sews correctly on a real
machine has not been checked; do not claim it has.

## Conventions and invariants

- **Units**: project coordinates are millimetres, origin at hoop center, **+y down**.
  `jef::Design` is integer 0.1 mm, also +y down. The writer negates Y on disk.
  Do not flip axes anywhere else.
- **JSON is the source of truth.** JEF holds only stitches and cannot reconstruct a design.
  Never design a feature that assumes reading a JEF back into a project.
- Project structs use `deny_unknown_fields` so typos in hand-edited files fail loudly. Keep
  that when adding fields, and add a default (`#[serde(default ...)]`) so old files load.
  A breaking format change bumps `model::CURRENT_VERSION`.
- JEF stitch records are signed bytes: max 127 units (12.7 mm) per move and -128 is never
  written. The writer splits long moves; the generator also caps stitch length
  (`settings.max_stitch_mm`, default 12).
- Palette is 1-based (1..=78); index 0 means a machine stop and is only read, never written.
- A Jump to the current position would read back as a Trim, so the writer drops it.
- After every jump the compiler emits an anchor stitch at the landing point.

## Provenance and licensing

The palette and the byte layout were derived with reference to pyembroidery (MIT). Keep
`THIRD_PARTY_NOTICES.md` accurate if more is taken from it or from libembroidery. Write new
code from the format knowledge; do not transliterate their source. "Janome" and "JEF" are
trademarks of their owners: don't name anything so it implies endorsement.

## Known gaps (good next steps)

- No text support yet. Plan: single-line (Hershey-style) fonts as running stitch first, then
  glyph outlines as fill, then glyph strokes as satin.
- Satin is naive: normals jump at sharp corners (visible kink), no pull compensation, no
  underlay, no width limit handling.
- Fill has no underlay or pull compensation, and concave shapes may produce extra jumps.
- No lock stitches at starts/ends, and trims are only a guess (three zero-length jumps,
  opt-in via `settings.trim_jumps`). Needs testing on a real machine.
- Objects sew in file order; no color-change minimization.
- The header's fourth hoop-clearance slot copies the 140x200 values, as other writers do.
  Its real meaning is unverified.
- No GUI.

## Style

Plain Rust, edition 2024, no `unsafe`. Add a test with every behavior change; generator
tests assert geometric properties (stays in bounds, doesn't cross holes) rather than exact
point lists.
