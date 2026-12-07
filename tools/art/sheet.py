#!/usr/bin/env python3
"""Contact sheet of a building's six states (base layer on green): art-src/.venv/bin/python tools/art/sheet.py <dir> [out.png] [size]"""
import sys
from PIL import Image
d = sys.argv[1]
out = sys.argv[2] if len(sys.argv) > 2 else f"{d}/sheet.png"
size = int(sys.argv[3]) if len(sys.argv) > 3 else 512
names = ["foundation", "building", "built", "fire", "broken", "burnt"]
sheet = Image.new("RGB", (size * 3, size * 2), (104, 150, 66))
for i, n in enumerate(names):
    try:
        im = Image.open(f"{d}/{n}_base.png").convert("RGBA").resize((size, size), Image.LANCZOS)
    except FileNotFoundError:
        continue
    sheet.paste(im, ((i % 3) * size, (i // 3) * size), im)
sheet.save(out)
