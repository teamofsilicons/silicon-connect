"""Draws public/hero.webp and the link preview public/og.png: the mark as a halftone print. A square of blue cells and a globe of coral dots, joined by
the stream of both that crosses between them. Run: python3 scripts/hero_art.py (needs Pillow, numpy, fonttools and
brotli)."""
from io import BytesIO
from pathlib import Path

import numpy as np
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

COLS, ROWS, CELL, SCALE = 240, 96, 10, 3
rng = np.random.default_rng(11)
BLUES = ["#0B2CC4", "#1549EF", "#3460F0", "#5B8BFF", "#45B9FF", "#A9D8FF"]
CORALS = ["#C92F0C", "#FF5021", "#FF7A4F", "#FF9A6B", "#FFBA26", "#FFD98A"]

image = Image.new("RGBA", (COLS * CELL * SCALE, ROWS * CELL * SCALE), (255, 255, 255, 0))
pen = ImageDraw.Draw(image)


def mark(x, y, size, colour, square):
    r = size * CELL * SCALE / 2
    cx, cy = (x + 0.5) * CELL * SCALE, (y + 0.5) * CELL * SCALE
    (pen.rectangle if square else pen.ellipse)([cx - r, cy - r, cx + r, cy + r], fill=colour)


def tone(light, palette):
    """A lighter cell is a paler, smaller mark; a little noise keeps the print alive."""
    light = np.clip(light + rng.normal(0, 0.09), 0, 1)
    return palette[min(int(light * len(palette)), len(palette) - 1)], 0.98 - 0.5 * light


left, right, middle = 66, 172, 50
half, radius = 33, 37
for y in range(ROWS):
    for x in range(COLS):
        # The square: lit from its top left, with a soft fold along the diagonal.
        dx, dy = (x - left) / half, (y - middle) / half
        if max(abs(dx), abs(dy)) <= 1 and (abs(dx) ** 9 + abs(dy) ** 9) <= 1.05:
            fold = 0.22 * np.exp(-((dx - dy * 0.55 - 0.15) ** 2) / 0.05)
            light = 0.42 - 0.3 * dx - 0.28 * dy + fold
            colour, size = tone(np.clip(light, 0.02, 1), BLUES)
            mark(x, y, size, colour, True)
            continue
        # The globe: a sphere under the same light, with two rings of longitude left open.
        gx, gy = (x - right) / radius, (y - middle) / radius
        d = gx * gx + gy * gy
        if d <= 1:
            gz = np.sqrt(1 - d)
            light = np.clip(-0.52 * gx - 0.6 * gy + 0.6 * gz, 0, 1)
            longitude = np.arctan2(gx, gz)
            if abs((longitude * 2.2) % 1 - 0.5) < 0.05:
                continue
            colour, size = tone(light ** 1.15, CORALS)
            mark(x, y, size, colour, False)

# The stream: both kinds of mark crossing, thickest in the middle of the gap.
for _ in range(1500):
    t = rng.random()
    x = left + half - 4 + t * (right - radius - left - half + 14)
    wave = 5 * np.sin(t * np.pi * 2 + 0.4)
    y = middle + wave + rng.normal(0, 4.2 + 2.2 * np.sin(t * np.pi))
    blue = rng.random() > t
    mark(np.floor(x), np.floor(y), rng.uniform(0.45, 0.95), (BLUES if blue else CORALS)[rng.integers(1, 5)], blue)

# Loose cells around both shapes.
for _ in range(420):
    side = rng.random() < 0.5
    angle, reach = rng.uniform(0, 2 * np.pi), 1 + abs(rng.normal(0, 0.22))
    cx, r = (left, half * 1.28) if side else (right, radius * 1.06)
    x, y = cx + np.cos(angle) * r * reach, middle + np.sin(angle) * r * reach
    if 0 <= x < COLS and 0 <= y < ROWS:
        mark(np.floor(x), np.floor(y), rng.uniform(0.25, 0.7), (BLUES if side else CORALS)[rng.integers(2, 6)], side)

web = Path(__file__).parents[1]
print_ = image.resize((COLS * CELL, ROWS * CELL), Image.LANCZOS)
print_.save(web / "public/hero.webp", quality=86, method=6)

allo = TTFont(web / "assets/fonts/allo/AlloVariable.woff2")
allo.flavor = None
face = BytesIO()
allo.save(face)


def font(size, weight):
    face.seek(0)
    found = ImageFont.truetype(face, size)
    axes = [weight if axis["name"] in (b"Weight", "Weight") else axis["default"] for axis in found.get_variation_axes()]
    found.set_variation_by_axes(axes)
    return found


card = Image.new("RGB", (1200, 630), "white")
art = print_.resize((1000, 400), Image.LANCZOS)
card.paste(art, (100, 262), art)
pen = ImageDraw.Draw(card)
pen.text((600, 70), "Silicon Connect", font=font(30, 500), fill="#505050", anchor="mt")
pen.text((600, 128), "Connect your tools once.", font=font(76, 500), fill="#1B1B1B", anchor="mt")
pen.text((600, 212), "Decide who uses them.", font=font(76, 500), fill="#1549EF", anchor="mt")
card.save(web / "public/og.png", optimize=True)
