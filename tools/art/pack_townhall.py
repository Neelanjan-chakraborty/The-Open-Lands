#!/usr/bin/env python3
"""Pack the Townhall renders (art-src/blender/townhall/th_*.png) into the game's atlases.

The Townhall has a single state (it is always standing), so each atlas is one cell:
  client/android-game/assets/buildings/townhall_{base,team,logo,mask}.webp and townhall.json (cell, anchor, footprint).
It reuses pack_buildings' geometry helpers; the render uses its own scale (see art-src/blender/tol_townhall.py).

  art-src/.venv/bin/python tools/art/pack_townhall.py
"""
import json
import os
import sys

import numpy as np
from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pack_buildings as P  # noqa: E402

SRC = "art-src/blender/townhall"
OUT = P.OUT
RES, ORTHO = 1024, 13.0
RENDER_PX_PER_M = RES / ORTHO
SCALE = P.PX_PER_M / RENDER_PX_PER_M

with open(f"{SRC}/origin.txt") as f:
    ox, oy, *_ = [float(v) for v in f.read().strip().split(",")]

P.C.D = SRC
layers = {"base": P.C.load("th", "base"), "team": P.C.load("th", "team"), "logo": P.C.load("th", "logo"), "shadow": P.C.shadow_layer("th")}
def solid_box(im, pad=6):
    a = im.convert("RGBA").split()[3].point(lambda v: 255 if v > 8 else 0)
    box = a.getbbox()
    return (max(0, box[0] - pad), max(0, box[1] - pad), min(RES, box[2] + pad), min(RES, box[3] + pad))


boxes = [solid_box(im) for im in layers.values()]
x0, y0 = min(b[0] for b in boxes), min(b[1] for b in boxes)
x1, y1 = max(b[2] for b in boxes), max(b[3] for b in boxes)
print("crop", (x0, y0, x1, y1))
cw, ch = int(round((x1 - x0) * SCALE)), int(round((y1 - y0) * SCALE))

base = Image.new("RGBA", (RES, RES), (0, 0, 0, 0))
base.alpha_composite(layers["shadow"])
base.alpha_composite(layers["base"])
os.makedirs(OUT, exist_ok=True)
sizes = {}
for name, im in (("base", base), ("team", layers["team"]), ("logo", layers["logo"])):
    cell = P.premul_resize(im.crop((x0, y0, x1, y1)), (cw, ch))
    path = f"{OUT}/townhall_{name}.webp"
    cell.save(path, "WEBP", quality=P.QUALITY if name == "base" else 70, alpha_quality=80, method=6)
    sizes[name] = os.path.getsize(path)
# the silhouette mask for the selection outline: the building alone (no cast shadow), white where solid
solid = (np.asarray(layers["base"].convert("RGBA"))[..., 3] > 128).astype(np.uint8) * 255
mask = Image.fromarray(np.dstack([np.full_like(solid, 255)] * 3 + [solid]), "RGBA").crop((x0, y0, x1, y1)).resize((cw, ch), Image.BILINEAR)
mask.save(f"{OUT}/townhall_mask.webp", "WEBP", quality=60, alpha_quality=60, method=6)
sizes["mask"] = os.path.getsize(f"{OUT}/townhall_mask.webp")
meta = {
    "cell": [cw, ch],
    "anchor": [round((ox - x0) * SCALE, 1), round((oy - y0) * SCALE, 1)],
    "footprint_m": 8.0,
}
with open(f"{OUT}/townhall.json", "w") as f:
    json.dump(meta, f, indent=1)
print(meta, {k: v // 1024 for k, v in sizes.items()}, "KB")
