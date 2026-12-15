"""Renders assets/rustshell.ico — the RustShell application icon.

The artwork is a rounded Rust-orange tile with a dark terminal panel and a
`>_` prompt. It is drawn at a high resolution and downscaled per icon size so
the 16 px taskbar variant stays crisp.

Run from the repository root:

    python tools/make-icon.py
"""

from __future__ import annotations

import os
import sys

from PIL import Image, ImageDraw

SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
MASTER = 1024

ORANGE_TOP = (255, 124, 48)
ORANGE_BOTTOM = (222, 62, 4)
PANEL_TOP = (44, 49, 58)
PANEL_BOTTOM = (15, 17, 21)
PROMPT = (246, 247, 249)
CURSOR = (255, 138, 61)


def vertical_gradient(size: int, top: tuple[int, int, int], bottom: tuple[int, int, int]) -> Image.Image:
    image = Image.new("RGBA", (size, size))
    draw = ImageDraw.Draw(image)
    for y in range(size):
        t = y / max(1, size - 1)
        color = (
            round(top[0] + (bottom[0] - top[0]) * t),
            round(top[1] + (bottom[1] - top[1]) * t),
            round(top[2] + (bottom[2] - top[2]) * t),
            255,
        )
        draw.line([(0, y), (size, y)], fill=color)
    return image


def paste_rounded(canvas: Image.Image, fill: Image.Image, box: tuple[int, int, int, int], radius: int) -> None:
    mask = Image.new("L", canvas.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius, fill=255)
    canvas.paste(fill, (0, 0), mask)


def render_master(size: int) -> Image.Image:
    scale = size / MASTER
    extent = size

    canvas = Image.new("RGBA", (extent, extent), (0, 0, 0, 0))

    def p(value: float) -> int:
        return round(value * scale)

    # Rounded tile with a vertical orange gradient.
    tile_box = (p(24), p(24), p(1000), p(1000))
    paste_rounded(canvas, vertical_gradient(extent, ORANGE_TOP, ORANGE_BOTTOM), tile_box, p(232))

    # Soft inner rim so the tile reads as a button rather than a flat blob.
    rim = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    ImageDraw.Draw(rim).rounded_rectangle(
        (p(42), p(42), p(982), p(982)), radius=p(216), outline=(255, 255, 255, 42), width=max(1, p(10))
    )
    canvas = Image.alpha_composite(canvas, rim)

    # Dark terminal panel.
    panel_box = (p(166), p(226), p(858), p(798))
    paste_rounded(canvas, vertical_gradient(extent, PANEL_TOP, PANEL_BOTTOM), panel_box, p(104))
    panel_rim = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    ImageDraw.Draw(panel_rim).rounded_rectangle(
        panel_box, radius=p(104), outline=(255, 255, 255, 26), width=max(1, p(8))
    )
    canvas = Image.alpha_composite(canvas, panel_rim)

    # `>` prompt chevron with rounded caps.
    draw = ImageDraw.Draw(canvas)
    stroke = p(88)
    points = [(p(312), p(396)), (p(452), p(512)), (p(312), p(628))]
    draw.line(points, fill=PROMPT, width=stroke, joint="curve")
    for x, y in (points[0], points[-1]):
        radius = stroke // 2
        draw.ellipse((x - radius, y - radius, x + radius, y + radius), fill=PROMPT)

    # Cursor bar.
    draw.rounded_rectangle(
        (p(488), p(604), p(720), p(684)),
        radius=p(40),
        fill=CURSOR,
    )
    return canvas


def main() -> int:
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    target = os.path.join(root, "assets", "rustshell.ico")
    os.makedirs(os.path.dirname(target), exist_ok=True)

    master = render_master(MASTER)
    frames: dict[int, Image.Image] = {}
    for size in SIZES:
        frames[size] = master.resize((size, size), Image.Resampling.LANCZOS)

    # Largest frame leads; Pillow packs every requested size into one ICO.
    largest = frames[256]
    largest.save(
        target,
        format="ICO",
        sizes=[(size, size) for size in SIZES],
    )

    if "--preview" in sys.argv:
        preview = os.path.join(os.environ.get("TEMP", "."), "rustshell-icon-256.png")
        largest.save(preview)
        print(preview)
    print(f"wrote {target}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
