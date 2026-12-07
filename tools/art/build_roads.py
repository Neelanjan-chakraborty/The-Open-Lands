#!/usr/bin/env python3
"""Road pieces for the tile-based road network.

Input  art-src/roads/raw/<biome>.png       seamless surface textures (Magnific): dirt, desert, swamp, snow, ford
Output client/android-game/assets/roads/<biome>_hub.webp  the junction disc at a tile's centre
                                         <biome>_arm.webp  a half-tile strip from the centre towards a tile edge

A road tile is a hub plus one arm for every neighbour it connects to (arms are rotated in 60 degree steps), so any
junction is built from two small images per biome. Edges are noisy and feathered so the road melts into the terrain
under it; the ford (roads over water) is wider and fades into the water around it.

  python3 tools/art/build_roads.py
"""
import os

import numpy as np
from PIL import Image

RAW = "art-src/roads/raw"
OUT = "client/android-game/assets/roads"
PX = 4.0                      # output texels per world unit
ARM_LEN = 27.0                # world units from the tile centre to a bit past the tile edge (apothem is 24.2)
MARGIN = 5.0                  # feather room around the road
# name: (road width in world units, edge softness, edge rim shade, texture rotation in quarter turns)
BIOMES = {
    "dirt": (11.0, 2.4, 0.80, 1),
    "desert": (12.0, 2.8, 0.88, 0),
    "swamp": (12.0, 2.4, 0.75, 0),
    "snow": (11.0, 2.8, 0.90, 0),
    "ford": (15.0, 4.0, 1.0, 0),
}


def smooth_noise(shape, scale, seed):
    """Value noise in [0, 1): random grid, bicubic-ish upsample."""
    rng = np.random.default_rng(seed)
    gh, gw = max(2, int(shape[0] / scale) + 2), max(2, int(shape[1] / scale) + 2)
    grid = rng.random((gh, gw)).astype(np.float32)
    img = Image.fromarray((grid * 255).astype(np.uint8)).resize((shape[1], shape[0]), Image.BICUBIC)
    return np.asarray(img, dtype=np.float32) / 255.0


def surface(name, size, offset):
    """A patch of the texture, downscaled so detail suits the road width."""
    tex = Image.open(f"{RAW}/{name}.png").convert("RGB").resize((512, 512), Image.LANCZOS)
    tex = tex.rotate(90 * BIOMES[name][3])
    arr = np.asarray(tex, dtype=np.float32) / 255.0
    h, w = size
    ys = (np.arange(h) + offset[1]) % arr.shape[0]
    xs = (np.arange(w) + offset[0]) % arr.shape[1]
    return arr[np.ix_(ys.astype(int), xs.astype(int))]


def finish(rgb, alpha, rim_shade, soft_px, dist_edge):
    """Darken a thin rim (a worn edge), then pack RGBA."""
    rim = np.clip(1.0 - dist_edge / (soft_px * 1.6), 0.0, 1.0)
    shade = 1.0 - (1.0 - rim_shade) * rim
    out = np.dstack([np.clip(rgb * shade[..., None], 0, 1), alpha])
    return Image.fromarray((out * 255).astype(np.uint8), "RGBA")


def arm(name):
    width, soft, rim_shade, _ = BIOMES[name]
    h, w = int((width + 2 * MARGIN) * PX), int(ARM_LEN * PX)
    rgb = surface(name, (h, w), (37, 91))
    yy = (np.arange(h)[:, None] - h / 2.0) / PX
    xx = np.arange(w)[None, :] / PX
    # the edge wobbles along the arm (two scales), but not at the hub end so it meets the hub cleanly
    wob = (smooth_noise((h, w), 7.0 * PX, 11) - 0.5) * 2.0 * 1.5 + (smooth_noise((h, w), 2.2 * PX, 5) - 0.5) * 2.0 * 0.6
    dist = (width / 2.0 + wob * np.clip(xx / 6.0, 0, 1)) - np.abs(yy)   # > 0 inside the road
    alpha = np.clip(dist / soft + 0.5, 0.0, 1.0)
    return finish(rgb, alpha.astype(np.float32), rim_shade, soft, dist)


def hub(name):
    width, soft, rim_shade, _ = BIOMES[name]
    n = int((width + 2 * MARGIN) * PX)
    rgb = surface(name, (n, n), (211, 140))
    yy = (np.arange(n)[:, None] - n / 2.0) / PX
    xx = (np.arange(n)[None, :] - n / 2.0) / PX
    ang = np.arctan2(yy, xx)
    wobble = (smooth_noise((n, n), 5.0 * PX, 23) - 0.5) * 2.0 * 0.8
    radius = width / 2.0 * 1.12
    dist = radius + wobble - np.hypot(xx, yy)
    alpha = np.clip(dist / soft + 0.5, 0.0, 1.0)
    del ang
    return finish(rgb, alpha.astype(np.float32), rim_shade, soft, dist)


if __name__ == "__main__":
    os.makedirs(OUT, exist_ok=True)
    total = 0
    for name in BIOMES:
        for kind, im in (("arm", arm(name)), ("hub", hub(name))):
            path = f"{OUT}/{name}_{kind}.webp"
            im.save(path, "WEBP", quality=85, alpha_quality=90, method=6)
            total += os.path.getsize(path)
            print(path, im.size, os.path.getsize(path) // 1024, "K")
    print("total", total // 1024, "KB")
