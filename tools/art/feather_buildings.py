#!/usr/bin/env python3
"""Soften the hard edge of each building's ground plate so it blends into the terrain.

The building sprites sit on an opaque dirt/grass plate with a crisp outline, which looks pasted onto the
map. In the lower band of each sprite (where the plate is) the alpha is faded out smoothly toward the
plate's outer edge, using the distance to the nearest transparent pixel. The upper part (walls, roofs,
towers) keeps its crisp silhouette.

Run on the ORIGINAL atlases (backups live in art-src/props_backup/ the first time this runs):
  art-src/.venv/bin/python tools/art/feather_buildings.py [feather_px=26]
"""
import json, os, shutil, sys
import numpy as np
from PIL import Image
from scipy import ndimage

FEATHER = float(sys.argv[1]) if len(sys.argv) > 1 else 26.0
DIR, BACKUP = "client/android-game/assets/props", "art-src/props_backup"


def smoothstep(x):
    x = np.clip(x, 0, 1)
    return x * x * (3 - 2 * x)


def feather(sprite: Image.Image) -> Image.Image:
    a = np.asarray(sprite).astype(np.float32)
    h, w = a.shape[:2]
    solid = a[..., 3] > 200
    # distance (px) from each solid pixel to the nearest non-solid pixel
    dist = ndimage.distance_transform_edt(np.pad(solid, 1))[1:-1, 1:-1]
    # the plate is the lower band: fade fully in the bottom 40% of the width, nothing above 60% of the height
    y = np.arange(h)[:, None]
    band = smoothstep((y - (h - 0.62 * w)) / (0.12 * w))
    fade = 1.0 - band * (1.0 - smoothstep(dist / FEATHER))
    a[..., 3] *= fade
    return Image.fromarray(np.clip(a, 0, 255).astype(np.uint8), "RGBA")


if __name__ == "__main__":
    os.makedirs(BACKUP, exist_ok=True)
    for sheet in ("buildings", "buildings2"):
        src = f"{BACKUP}/{sheet}.webp"
        if not os.path.exists(src):
            shutil.copy(f"{DIR}/{sheet}.webp", src)
        atlas = Image.open(src).convert("RGBA")
        meta = json.load(open(f"{DIR}/{sheet}.json"))
        out = atlas.copy()
        for name, m in meta["sprites"].items():
            box = (m["x"], m["y"], m["x"] + m["w"], m["y"] + m["h"])
            out.paste(Image.new("RGBA", (m["w"], m["h"]), (0, 0, 0, 0)), box)
            out.paste(feather(atlas.crop(box)), box)
        out.save(f"{DIR}/{sheet}.webp", "WEBP", quality=84, method=6)
        print(sheet, os.path.getsize(f"{DIR}/{sheet}.webp") // 1024, "KB")
