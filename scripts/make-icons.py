#!/usr/bin/env python3
"""Generate the Bit-Fast desktop icons from `icons/source.png`.

Tauri needs PNG icons plus `.ico` (Windows) and `.icns` (macOS). Run this only
when the source artwork changes:

    python3 scripts/make-icons.py

Requires Pillow (`pip install pillow`).
"""

from __future__ import annotations

import struct
from pathlib import Path

from PIL import Image, ImageDraw

ICON_DIR = Path(__file__).resolve().parent.parent / "apps/desktop/src-tauri/icons"
SOURCE = ICON_DIR / "source.png"
SIZES = {
    "32x32.png": 32,
    "128x128.png": 128,
    "128x128@2x.png": 256,
    "256x256.png": 256,
    "512x512.png": 512,
    "icon.png": 1024,
}


def crop_to_content(image: Image.Image) -> Image.Image:
    """Trim the flat background around the rounded square."""
    rgba = image.convert("RGBA")
    width, height = rgba.size
    pixels = rgba.load()
    min_x, min_y, max_x, max_y = width, height, 0, 0
    for y in range(height):
        for x in range(width):
            r, g, b, a = pixels[x, y]
            if a > 8 and not (r > 245 and g > 245 and b > 245):
                min_x = min(min_x, x)
                min_y = min(min_y, y)
                max_x = max(max_x, x)
                max_y = max(max_y, y)
    if max_x <= min_x or max_y <= min_y:
        return rgba
    return rgba.crop((min_x, min_y, max_x + 1, max_y + 1))


def square(image: Image.Image) -> Image.Image:
    side = max(image.size)
    canvas = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    canvas.paste(image, ((side - image.width) // 2, (side - image.height) // 2))
    return canvas


def rounded(image: Image.Image, radius_ratio: float = 0.22) -> Image.Image:
    """Apply an anti-aliased rounded-rectangle alpha mask."""
    size = image.width
    scale = 4
    mask = Image.new("L", (size * scale, size * scale), 0)
    draw = ImageDraw.Draw(mask)
    radius = int(size * scale * radius_ratio)
    draw.rounded_rectangle(
        [(0, 0), (size * scale - 1, size * scale - 1)], radius=radius, fill=255
    )
    mask = mask.resize((size, size), Image.LANCZOS)
    out = image.copy()
    out.putalpha(mask)
    return out


def write_icns(base: Image.Image, target: Path) -> None:
    """Write a modern ICNS container (PNG entries for 128..512 px)."""
    entries = []
    for icon_type, size in (("ic07", 128), ("ic08", 256), ("ic09", 512), ("ic10", 1024)):
        buffer = base.resize((size, size), Image.LANCZOS)
        png = _png_bytes(buffer)
        entries.append((icon_type.encode("ascii"), png))

    body = b"".join(kind + struct.pack(">I", len(data) + 8) + data for kind, data in entries)
    target.write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


def _png_bytes(image: Image.Image) -> bytes:
    from io import BytesIO

    buffer = BytesIO()
    image.save(buffer, format="PNG")
    return buffer.getvalue()


def main() -> None:
    if not SOURCE.exists():
        raise SystemExit(f"missing source artwork: {SOURCE}")

    base = rounded(square(crop_to_content(Image.open(SOURCE)))).resize(
        (1024, 1024), Image.LANCZOS
    )

    for name, size in SIZES.items():
        base.resize((size, size), Image.LANCZOS).save(ICON_DIR / name, format="PNG")

    base.save(ICON_DIR / "icon.ico", format="ICO", sizes=[(16, 16), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    write_icns(base, ICON_DIR / "icon.icns")
    print(f"wrote icons to {ICON_DIR}")


if __name__ == "__main__":
    main()
