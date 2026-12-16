# Third-party notices

## pyembroidery

The Janome thread palette in `crates/jef/src/palette.rs` (indices, approximate
RGB values, names and catalog numbers) was taken from pyembroidery's
`EmbThreadJef.py`. The JEF byte layout was cross-checked against pyembroidery's
JEF reader and writer; the Rust implementation here is independently written.
pyembroidery is also used, outside this repository's build, to verify generated
files (see `tools/`).

pyembroidery is distributed under the MIT License:

    MIT License

    Copyright (c) 2018

    Permission is hereby granted, free of charge, to any person obtaining a copy
    of this software and associated documentation files (the "Software"), to deal
    in the Software without restriction, including without limitation the rights
    to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
    copies of the Software, and to permit persons to whom the Software is
    furnished to do so, subject to the following conditions:

    The above copyright notice and this permission notice shall be included in all
    copies or substantial portions of the Software.

    THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
    IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
    FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
    AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
    LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
    OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
    SOFTWARE.

## DejaVu fonts

`crates/core/assets/fonts/` contains DejaVu Sans, DejaVu Sans Bold and DejaVu Serif Bold
(release 2.37), used for text objects. They are derived from Bitstream Vera and are free to
redistribute under the license in `crates/core/assets/fonts/LICENSE-DejaVu.txt`, which must
accompany them. The fonts are not renamed or modified.

## ttf-parser

Glyph outlines are read with the `ttf-parser` crate (MIT or Apache-2.0).

"Janome" and "JEF" are trademarks of their respective owners. This project is
not affiliated with or endorsed by Janome.
