#!/usr/bin/env python3
"""Rasterize the 256x256 logo (assets/icon.rgba) into hicolor PNG sizes.

`make desktop` installs an SVG for the launcher, but not every desktop
environment looks in hicolor/scalable — GNOME's dash and some window lists only
look for a raster `svboard.png` at a standard size, and a missing one is what
puts a generic gear/wheel next to the app name. Python stdlib only: the logo is
already raw RGBA, so scaling and writing PNG need no image library.
"""
import struct
import sys
import zlib
from pathlib import Path

# (hicolor directory, edge length) — the names are the theme's, not arbitrary
SIZES = [
    ("16x16", 16),
    ("24x24", 24),
    ("32x32", 32),
    ("48x48", 48),
    ("64x64", 64),
    ("128x128", 128),
    ("256x256", 256),
]
SRC = Path(__file__).resolve().parent / "icon.rgba"
NAME = "svboard.png"


def load_rgba(path: Path):
    raw = path.read_bytes()
    n = len(raw) // 4
    side = round(n**0.5)
    if side * side * 4 != len(raw):
        raise SystemExit(f"{path} is not a square RGBA image ({len(raw)} bytes)")
    px = [tuple(raw[4 * i : 4 * i + 4]) for i in range(n)]
    return side, px


def scale(side, px, out):
    """Box filter. Straight (unmultiplied) alpha is averaged with the colours it
    belongs to, so an antialiased edge does not pick up the transparent black
    that surrounds it and turn the icon into a dark smear."""
    step = side / out
    rows = bytearray()
    for y in range(out):
        for x in range(out):
            x0, y0 = int(x * step), int(y * step)
            x1, y1 = max(x0 + 1, int((x + 1) * step)), max(y0 + 1, int((y + 1) * step))
            x1, y1 = min(x1, side), min(y1, side)
            rs = gs = bs = a_acc = w_acc = 0.0
            for yy in range(y0, y1):
                for xx in range(x0, x1):
                    r, g, b, a = px[yy * side + xx]
                    w = a / 255.0
                    rs += r * w
                    gs += g * w
                    bs += b * w
                    a_acc += a
                    w_acc += w
            n = (x1 - x0) * (y1 - y0)
            a = round(a_acc / n)
            if a == 0:
                rows += bytes(4)
                continue
            f = a / w_acc  # back to straight alpha for the PNG's unmultiplied pixels
            rows += bytes(
                (
                    max(0, min(255, round(rs * f))),
                    max(0, min(255, round(gs * f))),
                    max(0, min(255, round(bs * f))),
                    a,
                )
            )
    return bytes(rows)


def png(side, data: bytes) -> bytes:
    def chunk(kind: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + kind
            + payload
            + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
        )

    raw = b"".join(b"\x00" + data[y * side * 4 : (y + 1) * side * 4] for y in range(side))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def main():
    hicolor = Path(
        sys.argv[1]
        if len(sys.argv) > 1
        else Path.home() / ".local/share/icons/hicolor"
    )
    side, px = load_rgba(SRC)
    for name, edge in SIZES:
        out = hicolor / name / "apps" / NAME
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(png(edge, scale(side, px, edge)))
        print(f"wrote {out}")


if __name__ == "__main__":
    main()
