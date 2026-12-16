"""Cross-check a .jef written by stitched-up using pyembroidery as an independent reader.

    pip install pyembroidery pillow
    python tools/verify_with_pyembroidery.py design.jef [preview.png]

Prints what pyembroidery sees (stitch/jump/color-change counts, threads, size),
and optionally renders a PNG. Compare against `stitched-up inspect design.jef`.
"""
import sys
from collections import Counter

import pyembroidery

COMMANDS = {
    pyembroidery.STITCH: "stitch",
    pyembroidery.JUMP: "jump",
    pyembroidery.TRIM: "trim",
    pyembroidery.COLOR_CHANGE: "color_change",
    pyembroidery.STOP: "stop",
    pyembroidery.END: "end",
}


def main(argv):
    if len(argv) < 2:
        sys.exit(__doc__)
    pattern = pyembroidery.read(argv[1])
    if pattern is None:
        sys.exit("pyembroidery could not read the file")
    counts = Counter(COMMANDS.get(s[2] & pyembroidery.COMMAND_MASK, "other") for s in pattern.stitches)
    x0, y0, x1, y1 = pattern.bounds()
    print("commands:", dict(counts))
    print(f"size: {(x1 - x0) / 10:.1f} x {(y1 - y0) / 10:.1f} mm")
    for i, t in enumerate(pattern.threadlist, 1):
        print(f"thread {i}: {t.description if t else 'stop'} #{t.color:06x}" if t else f"thread {i}: stop")
    if len(argv) > 2:
        pyembroidery.write_png(pattern, argv[2])
        print("wrote", argv[2])


main(sys.argv)
