#!/usr/bin/env python3
"""Build Podrace's app icon: Anakin in player 1's bubble, as the game's health display shows him.

  Tools/podrace/make-app-icon.py "<the PC game's folder>"

The portrait comes from the PC game's Stuff/things.nup (128 px, the sharpest there is). The bubble is drawn
again in its colours, so that it's sharp at every size. Needs Pillow.
"""

import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "Launcher/podrace/assets"
# Anakin's place among the textures of things.nup, as in Launcher/podrace/src/game_art.rs.
PORTRAIT = 122
MAGIC = b"DDS \x7c\0\0\0"
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
BIG = 2048


def portrait(game: Path) -> Image.Image:
    data = (game / "lego_data/Stuff/things.nup").read_bytes()
    at = -1
    for _ in range(PORTRAIT + 1):
        at = data.index(MAGIC, at + 1)
    if struct.unpack_from("<II", data, at + 12) != (128, 128):
        sys.exit("make-app-icon: that isn't the portrait's size: is this the Japanese 1.0 release?")
    return Image.open(io.BytesIO(data[at : at + 128 + 128 * 128])).convert("RGBA")


def icon(face: Image.Image, size: int) -> Image.Image:
    # A small icon needs a wider ring and a larger face to be read.
    small = size <= 32
    black, blue = (0.05, 0.075) if small else (0.032, 0.062)
    canvas = Image.new("RGBA", (BIG, BIG))
    draw = ImageDraw.Draw(canvas)
    edge = 0.004
    for color, width in (((8, 10, 16, 255), black), ((0, 113, 255, 255), blue), ((8, 10, 16, 255), black * 0.8)):
        draw.ellipse([edge * BIG, edge * BIG, (1 - edge) * BIG - 1, (1 - edge) * BIG - 1], fill=color)
        edge += width
    # The glass: lighter in the middle, as the game's is.
    low, high = (92, 96, 168), (158, 164, 250)
    for step in range(64):
        t = step / 63
        at = (edge + (0.5 - edge) * 0.45 * t) * BIG
        draw.ellipse([at, at, BIG - 1 - at, BIG - 1 - at],
                     fill=tuple(round(a + (b - a) * t) for a, b in zip(low, high)) + (255,))
    # The bottom of the portrait is cut to the circle inside the ring.
    left, top, right, bottom = face.getchannel("A").getbbox()
    cut = face.crop((left, top, right, bottom)).convert("RGBa")
    scale = (1 - 2 * edge) * 0.93 * BIG / cut.height
    big = cut.resize((round(cut.width * scale), round(cut.height * scale)), Image.LANCZOS).convert("RGBA")
    layer = Image.new("RGBA", canvas.size)
    layer.paste(big, ((BIG - big.width) // 2, round((1 - edge) * BIG) - big.height))
    inside = Image.new("L", canvas.size)
    ImageDraw.Draw(inside).ellipse([edge * BIG, edge * BIG, (1 - edge) * BIG - 1, (1 - edge) * BIG - 1], fill=255)
    layer.putalpha(Image.composite(layer.getchannel("A"), Image.new("L", canvas.size), inside))
    canvas.alpha_composite(layer)
    return canvas.convert("RGBa").resize((size, size), Image.LANCZOS).convert("RGBA")


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    face = portrait(Path(sys.argv[1]))
    images = [icon(face, size) for size in SIZES]
    images[-1].save(OUT / "podrace.png", optimize=True)
    images[-1].save(OUT / "podrace.ico", sizes=[(s, s) for s in SIZES], append_images=images[:-1])


main()
