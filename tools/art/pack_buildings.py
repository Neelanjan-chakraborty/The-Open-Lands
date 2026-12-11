#!/usr/bin/env python3
"""Pack the Blender building renders into small compressed game atlases.

Input  art-src/blender/<building>/<state>_{base,team,logo,shadowraw}.png and fire_fx_<k>.png (768px, one fixed camera)
Output client/android-game/assets/buildings/<building>_{base,team,logo}.webp  (6 states stacked, shared cell)
                                            <building>_fire.webp                (8-frame flame/smoke/spark strip)
                                            buildings.json                       (cells, anchors, footprints, fire meta)

  base  = the building with its cast shadow baked underneath (shadow drawn first)
  team  = grey-shaded tint layer (the game multiplies it by the player's colour)
  logo  = white mask of the blank emblem slots
  fire  = the flames, smoke and sparks of the burning state, looped over the burning building

Everything is downsized to PX_PER_M pixels per metre (the render is 72.45 px/m), cropped to one cell per building.

  art-src/.venv/bin/python tools/art/pack_buildings.py
"""
import json
import os
import sys

import numpy as np
from PIL import Image
from scipy import ndimage

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import compose_house as C  # noqa: E402

SRC = "art-src/blender"
OUT = "client/android-game/assets/buildings"
STATES = ["foundation", "building", "built", "fire", "broken", "burnt"]
# index = the server's building kind
KINDS = ["farm", "lumberyard", "quarry", "market", "house", "storehouse", "outpost", "barracks", "archery_range", "stable"]
FOOTPRINT_M = {"farm": 7.0, "lumberyard": 6.4, "quarry": 6.4, "market": 6.8, "house": 4.8, "storehouse": 5.6, "outpost": 7.0,
               "barracks": 7.0, "archery_range": 7.0, "stable": 7.0}
RENDER = 768
RENDER_PX_PER_M = RENDER / 10.6
PX_PER_M = 30.0
SCALE = PX_PER_M / RENDER_PX_PER_M
ORIGIN = (396.467, 577.328)             # where the building's centre lands in the render
FPS = 10
QUALITY = 74


def premul_resize(img, size):
    a = np.asarray(img).astype(np.float32) / 255.0
    rgb = a[..., :3] * a[..., 3:]
    chans = [np.asarray(Image.fromarray((np.dstack([rgb, a[..., 3:]])[..., i] * 255).astype(np.uint8)).resize(size, Image.LANCZOS)).astype(np.float32) / 255.0 for i in range(4)]
    out = np.dstack(chans)
    alpha = out[..., 3:]
    col = np.where(alpha > 1e-4, out[..., :3] / np.maximum(alpha, 1e-4), 0)
    return Image.fromarray((np.dstack([col.clip(0, 1), alpha]) * 255).astype(np.uint8), "RGBA")


def bbox(img, thresh=6):
    a = np.asarray(img)[..., 3] > thresh
    ys, xs = np.nonzero(a)
    if not len(xs):
        return None
    return xs.min(), ys.min(), xs.max() + 1, ys.max() + 1


def union(boxes, pad=3):
    boxes = [b for b in boxes if b]
    return (max(0, min(b[0] for b in boxes) - pad), max(0, min(b[1] for b in boxes) - pad), min(RENDER, max(b[2] for b in boxes) + pad), min(RENDER, max(b[3] for b in boxes) + pad))


def grade_fire(frames):
    """Emissive cones render as flat yellow shards. Grade them into flames: an orange-to-yellow gradient by brightness,
    soft edges, and a faint orange halo. Smoke (grey) keeps its colour."""
    out = []
    for im in frames:
        a = np.asarray(im).astype(np.float32) / 255.0
        rgb, alpha = a[..., :3], a[..., 3]
        mx, mn = rgb.max(axis=2), rgb.min(axis=2)
        sat = (mx - mn) / np.maximum(mx, 1e-4)
        fire = np.clip((sat - 0.35) / 0.3, 0, 1) * (alpha > 0.02)
        lum = rgb.mean(axis=2)
        t = np.clip((lum - 0.35) / 0.5, 0, 1)[..., None]
        grad = np.array([0.88, 0.2, 0.03]) * (1 - t) + np.array([1.0, 0.86, 0.38]) * t
        col = rgb * (1 - fire[..., None]) + grad * fire[..., None]
        fire_soft = ndimage.gaussian_filter(fire * alpha, 1.1)
        alpha2 = np.where(fire > 0.5, np.maximum(alpha, fire_soft), alpha)
        halo = ndimage.gaussian_filter(fire * alpha, 7.0) * 0.55
        # halo: orange glow wherever there is no solid pixel yet
        add = np.clip(halo - alpha2, 0, 1)
        col = (col * alpha2[..., None] + np.array([1.0, 0.45, 0.08]) * add[..., None]) / np.maximum(alpha2 + add, 1e-4)[..., None]
        alpha3 = np.clip(alpha2 + add, 0, 1)
        out.append(Image.fromarray((np.dstack([col.clip(0, 1), alpha3]) * 255).astype(np.uint8), "RGBA"))
    return out


def pack(name):
    d = f"{SRC}/{name}"
    C.D = d
    layers = {s: {"base": C.load(s, "base"), "team": C.load(s, "team"), "logo": C.load(s, "logo"), "shadow": C.shadow_layer(s)} for s in STATES}
    boxes = [bbox(im) for s in STATES for im in layers[s].values()]
    x0, y0, x1, y1 = union(boxes)
    # the cell is the same for every state, so the building never shifts between states
    cw, ch = int(round((x1 - x0) * SCALE)), int(round((y1 - y0) * SCALE))
    os.makedirs(OUT, exist_ok=True)
    atlases = {k: Image.new("RGBA", (cw, ch * len(STATES)), (0, 0, 0, 0)) for k in ("base", "team", "logo")}
    for i, s in enumerate(STATES):
        L = layers[s]
        base = Image.new("RGBA", (RENDER, RENDER), (0, 0, 0, 0))
        base.alpha_composite(L["shadow"])
        base.alpha_composite(L["base"])
        for k, im in (("base", base), ("team", L["team"]), ("logo", L["logo"])):
            atlases[k].paste(premul_resize(im.crop((x0, y0, x1, y1)), (cw, ch)), (0, i * ch))
    sizes = {}
    for k, im in atlases.items():
        p = f"{OUT}/{name}_{k}.webp"
        im.save(p, "WEBP", quality=QUALITY if k == "base" else 70, alpha_quality=80, method=6)
        sizes[k] = os.path.getsize(p)
    # flame loop
    frames = grade_fire([Image.open(f"{d}/fire_fx_{k}.png").convert("RGBA") for k in range(8)])
    fb = union([bbox(f, 3) for f in frames], 4)
    fw, fh = int(round((fb[2] - fb[0]) * SCALE)), int(round((fb[3] - fb[1]) * SCALE))
    strip = Image.new("RGBA", (fw * len(frames), fh), (0, 0, 0, 0))
    for k, f in enumerate(frames):
        strip.paste(premul_resize(f.crop(fb), (fw, fh)), (k * fw, 0))
    p = f"{OUT}/{name}_fire.webp"
    strip.save(p, "WEBP", quality=72, alpha_quality=85, method=6)
    sizes["fire"] = os.path.getsize(p)
    meta = {
        "cell": [cw, ch],
        "anchor": [round((ORIGIN[0] - x0) * SCALE, 1), round((ORIGIN[1] - y0) * SCALE, 1)],
        "footprint_m": FOOTPRINT_M[name],
        "fire": {"frames": len(frames), "frame_w": fw, "frame_h": fh, "offset": [round((fb[0] - x0) * SCALE), round((fb[1] - y0) * SCALE)], "fps": FPS},
    }
    return meta, sizes


if __name__ == "__main__":
    manifest = {"px_per_m": PX_PER_M, "states": STATES, "kinds": KINDS, "buildings": {}}
    total = 0
    for name in KINDS:
        meta, sizes = pack(name)
        manifest["buildings"][name] = meta
        total += sum(sizes.values())
        print(f"{name:11s} cell {meta['cell'][0]}x{meta['cell'][1]}  base {sizes['base']//1024}K team {sizes['team']//1024}K logo {sizes['logo']//1024}K fire {sizes['fire']//1024}K")
    with open(f"{OUT}/buildings.json", "w") as f:
        json.dump(manifest, f, indent=1)
    print("total", total // 1024, "KB")
