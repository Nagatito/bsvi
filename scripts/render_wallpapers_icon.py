"""Rasterize the approved CWVI Wallpapers icon to its review sizes.

Requires Pillow and NumPy. The SVG in assets/icons/wallpapers.svg is the
editable master; the primitives below mirror its simple vector geometry.
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "assets" / "icons"
MASTER_SIZE = 512
SUPERSAMPLE = 4
CANVAS = MASTER_SIZE * SUPERSAMPLE

PURPLE = (0x73, 0x54, 0xCF)
PINK = (0xDF, 0x65, 0x9E)
ORANGE = (0xFF, 0xC3, 0x8B)
WHITE = (0xFF, 0xFF, 0xFF)


def render_master() -> Image.Image:
    axis = (np.arange(CANVAS, dtype=np.float32) + 0.5) / SUPERSAMPLE
    x, y = np.meshgrid(axis, axis)
    t = np.clip(((x - 16.0) + (y - 16.0)) / 960.0, 0.0, 1.0)

    purple = np.asarray(PURPLE, dtype=np.float32)
    pink = np.asarray(PINK, dtype=np.float32)
    orange = np.asarray(ORANGE, dtype=np.float32)
    first = np.clip(t / 0.56, 0.0, 1.0)[..., None]
    second = np.clip((t - 0.56) / 0.44, 0.0, 1.0)[..., None]
    rgb = np.where(t[..., None] <= 0.56,
                   purple + (pink - purple) * first,
                   pink + (orange - pink) * second)
    rgb = np.clip(np.rint(rgb), 0, 255).astype(np.uint8)

    background = Image.fromarray(rgb, mode="RGB").convert("RGBA")
    mask = Image.new("L", (CANVAS, CANVAS), 0)
    mask_draw = ImageDraw.Draw(mask)
    s = SUPERSAMPLE
    mask_draw.ellipse((16 * s, 16 * s, 496 * s, 496 * s), fill=255)
    background.putalpha(mask)

    draw = ImageDraw.Draw(background)
    draw.rounded_rectangle(
        (112 * s, 128 * s, 400 * s, 384 * s),
        radius=28 * s,
        outline=WHITE,
        width=18 * s,
    )
    draw.ellipse((310 * s, 183 * s, 358 * s, 231 * s), fill=WHITE)
    draw.polygon(
        [(137 * s, 352 * s), (216 * s, 255 * s), (266 * s, 315 * s),
         (301 * s, 271 * s), (376 * s, 352 * s), (376 * s, 359 * s),
         (137 * s, 359 * s)],
        fill=WHITE,
    )
    return background


def main() -> None:
    OUTPUT.mkdir(parents=True, exist_ok=True)
    master = render_master()
    for size in (512, 256, 128, 64):
        image = master.resize((size, size), Image.Resampling.LANCZOS)
        path = OUTPUT / f"wallpapers_{size}.png"
        image.save(path, format="PNG", optimize=True)

        with Image.open(path) as check:
            if check.size != (size, size) or check.mode != "RGBA":
                raise RuntimeError(f"Unexpected PNG output: {path}")
            if check.getpixel((0, 0))[3] != 0:
                raise RuntimeError(f"Icon exterior is not transparent: {path}")
        print(f"Wrote {path.relative_to(ROOT)} ({size}x{size}, RGBA)")


if __name__ == "__main__":
    main()
