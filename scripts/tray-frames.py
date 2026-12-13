"""Tray animation frames: the logo swallow flapping its wings.

Draws the shapes of app-icon.svg (same 1024 grid) with the wings turned
around the shoulders, then shrinks each frame to the tray size.
Writes src-tauri/icons/tray/<palette>-N.png (to look at) and .rgba (raw RGBA
the app embeds, so no image decoder is needed at run time).

    python scripts/tray-frames.py [preview.png]
"""

import math
import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw

SIZE = 32
BIG = 1024
OUT = Path(__file__).resolve().parent.parent / "src-tauri" / "icons" / "tray"

LEFT_WING = "M500 470 C420 395 280 325 120 318 C245 392 360 478 468 575 Z"
RIGHT_WING = "M524 470 C604 395 744 325 904 318 C779 392 664 478 556 575 Z"
BODY = "M512 372 C562 372 588 424 583 500 C578 582 550 642 512 664 C474 642 446 582 441 500 C436 424 462 372 512 372 Z"
TAIL = "M468 618 L418 884 L512 728 L606 884 L556 618 Z"

# Wing angle through one beat, in degrees down from the logo pose (wings up).
BEAT = [0, 14, 30, 46, 56, 46, 30, 14]
LEFT_SHOULDER = (490, 505)
RIGHT_SHOULDER = (534, 505)


def path_points(d, turn=0.0, pivot=(0, 0), steps=24):
    """Flatten an absolute M/L/C/Z path into one polygon, turned around pivot
    (degrees; positive is clockwise on screen)."""
    tok = re.findall(r"[MLCZ]|-?[0-9.]+", d)
    pts, i, cur = [], 0, (0.0, 0.0)
    a = math.radians(turn)
    ca, sa = math.cos(a), math.sin(a)

    def put(x, y):
        dx, dy = x - pivot[0], y - pivot[1]
        pts.append((pivot[0] + dx * ca - dy * sa, pivot[1] + dx * sa + dy * ca))

    while i < len(tok):
        cmd = tok[i]
        i += 1
        if cmd in ("M", "L"):
            cur = (float(tok[i]), float(tok[i + 1]))
            i += 2
            put(*cur)
        elif cmd == "C":
            c = [float(v) for v in tok[i : i + 6]]
            i += 6
            p0, p1, p2, p3 = cur, (c[0], c[1]), (c[2], c[3]), (c[4], c[5])
            for k in range(1, steps + 1):
                t = k / steps
                a, b, e, f = (1 - t) ** 3, 3 * (1 - t) ** 2 * t, 3 * (1 - t) * t**2, t**3
                x = a * p0[0] + b * p1[0] + e * p2[0] + f * p3[0]
                y = a * p0[1] + b * p1[1] + e * p2[1] + f * p3[1]
                put(x, y)
            cur = p3
        elif cmd == "Z":
            pass
    return pts


def gradient(size, c0, c1, diagonal):
    g = Image.new("RGBA", (size, size))
    px = g.load()
    for y in range(size):
        for x in range(size):
            t = (x + y) / (2 * (size - 1)) if diagonal else y / (size - 1)
            px[x, y] = tuple(round(c0[k] + (c1[k] - c0[k]) * t) for k in range(3)) + (255,)
    return g


def frame(angle, bg_img, bird_img, head):
    img = Image.new("RGBA", (BIG, BIG), (0, 0, 0, 0))
    mask = Image.new("L", (BIG, BIG), 0)
    ImageDraw.Draw(mask).rounded_rectangle((32, 32, 992, 992), radius=220, fill=255)
    img.paste(bg_img, (0, 0), mask)
    bird = Image.new("L", (BIG, BIG), 0)
    d = ImageDraw.Draw(bird)
    # The left wing goes down turning anticlockwise, the right one clockwise.
    d.polygon(path_points(LEFT_WING, -angle, LEFT_SHOULDER), fill=255)
    d.polygon(path_points(RIGHT_WING, angle, RIGHT_SHOULDER), fill=255)
    for p in (BODY, TAIL):
        d.polygon(path_points(p), fill=255)
    img.paste(bird_img, (0, 0), bird)
    ImageDraw.Draw(img).ellipse((512 - 34, 452 - 26, 512 + 34, 452 + 26), fill=head)
    return img.resize((SIZE, SIZE), Image.LANCZOS)


# name: (background from, background to, head spot). The app uses "unread",
# the brand orange, so waiting mail stands out in the tray; "logo" has the
# icon's own colours, for comparison in the preview only.
PALETTES = {
    "unread": ((0xEA, 0x58, 0x0C), (0xFB, 0x92, 0x3C), (0x1D, 0x4E, 0xD8, 255)),
    "logo": ((0x1D, 0x4E, 0xD8), (0x0E, 0xA5, 0xE9), (0xF9, 0x73, 0x16, 255)),
}
WRITE = {"unread"}


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    bird_img = gradient(BIG, (255, 255, 255), (0xDB, 0xEA, 0xFE), False)
    rows = []
    for name, (c0, c1, head) in PALETTES.items():
        bg_img = gradient(BIG, c0, c1, True)
        frames = [frame(s, bg_img, bird_img, head) for s in BEAT]
        if name in WRITE:
            for n, f in enumerate(frames):
                f.save(OUT / f"{name}-{n}.png")
                (OUT / f"{name}-{n}.rgba").write_bytes(f.tobytes())
        rows.append(frames)
    if len(sys.argv) > 1:
        scale = 4
        cell = SIZE * scale
        strip = Image.new("RGBA", (cell * len(BEAT), cell * len(rows)), (40, 40, 40, 255))
        for r, frames in enumerate(rows):
            for n, f in enumerate(frames):
                strip.paste(f.resize((cell, cell), Image.NEAREST), (n * cell, r * cell))
        strip.save(sys.argv[1])
    print(f"{len(rows)} x {len(BEAT)} frames, {SIZE}x{SIZE}, in {OUT}")


if __name__ == "__main__":
    main()
