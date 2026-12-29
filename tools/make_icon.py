"""Generate assets/sidewheel.ico without external dependencies.

The icon is a dark disk with an amber four-segment ring and a light center dot.
It is rasterised with 4x4 supersampling and stored as 32-bit BGRA BMP entries.
"""

from __future__ import annotations

import math
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "sidewheel.ico"

SIZES = (16, 24, 32, 48, 64)
SS = 4
DISK = (28, 31, 36)
AMBER = (242, 184, 75)
DOT = (245, 245, 245)


def sample(x: float, y: float) -> tuple[int, int, int, int]:
    """Return straight RGBA for a normalised point in [-0.5, 0.5]."""
    dx = x
    dy = y
    dist = math.hypot(dx, dy)

    if dist > 0.46:
        return (0, 0, 0, 0)
    if dist < 0.07:
        return (*DOT, 255)

    angle = math.atan2(dy, dx)
    # Four arcs with gaps centred on the diagonals.
    ring = 0.24 <= dist <= 0.35
    gap = 0.0
    if ring:
        for centre in (math.pi / 4, 3 * math.pi / 4, -math.pi / 4, -3 * math.pi / 4):
            delta = abs((angle - centre + math.pi) % (2 * math.pi) - math.pi)
            gap = max(gap, 0.16 - delta)
        if gap > 0:
            ring = False

    return (*AMBER, 255) if ring else (*DISK, 255)


def render(size: int) -> bytes:
    """Return bottom-up BGRA pixels with straight alpha."""
    rows: list[bytes] = []
    for py in range(size - 1, -1, -1):
        row = bytearray()
        for px in range(size):
            r = g = b = a = 0
            for sy in range(SS):
                for sx in range(SS):
                    x = (px + (sx + 0.5) / SS) / size - 0.5
                    y = (py + (sy + 0.5) / SS) / size - 0.5
                    sr, sg, sb, sa = sample(x, y)
                    if sa:
                        r += sr * sa
                        g += sg * sa
                        b += sb * sa
                        a += sa
            if a == 0:
                row += bytes((0, 0, 0, 0))
            else:
                alpha = round(a / (SS * SS))
                row += bytes((round(b / a), round(g / a), round(r / a), alpha))
        rows.append(bytes(row))
    return b"".join(rows)


def bmp_entry(size: int) -> bytes:
    pixels = render(size)
    and_stride = ((size + 31) // 32) * 4
    mask = bytes(and_stride * size)
    header = struct.pack(
        "<IiiHHIIiiII",
        40,          # biSize
        size,        # biWidth
        size * 2,    # biHeight (XOR + AND)
        1,           # biPlanes
        32,          # biBitCount
        0,           # BI_RGB
        len(pixels) + len(mask),
        0,
        0,
        0,
        0,
    )
    return header + pixels + mask


def main() -> None:
    images = [(size, bmp_entry(size)) for size in SIZES]
    offset = 6 + 16 * len(images)
    directory = bytearray(struct.pack("<HHH", 0, 1, len(images)))
    payload = bytearray()
    for size, data in images:
        directory += struct.pack(
            "<BBBBHHII",
            0 if size == 256 else size,
            0 if size == 256 else size,
            0,
            0,
            1,
            32,
            len(data),
            offset,
        )
        payload += data
        offset += len(data)
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_bytes(directory + payload)
    print(f"wrote {OUT} ({OUT.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
