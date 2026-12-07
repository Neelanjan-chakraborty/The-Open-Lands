"""Silhouette masks for the selection outline: <kind>_mask.webp, same cell layout as <kind>_base.webp but only the
building itself (no baked shadow), white where it is solid. Run after pack_buildings.py; it reuses its geometry so
the mask lines up pixel for pixel."""
import os

import numpy as np
from PIL import Image

import pack_buildings as P

for name in P.KINDS:
    d = f"{P.SRC}/{name}"
    P.C.D = d
    layers = {s: {"base": P.C.load(s, "base"), "team": P.C.load(s, "team"), "logo": P.C.load(s, "logo"), "shadow": P.C.shadow_layer(s)} for s in P.STATES}
    boxes = [P.bbox(im) for s in P.STATES for im in layers[s].values()]
    x0, y0, x1, y1 = P.union(boxes)
    cw, ch = int(round((x1 - x0) * P.SCALE)), int(round((y1 - y0) * P.SCALE))
    atlas = Image.new("RGBA", (cw, ch * len(P.STATES)), (0, 0, 0, 0))
    for i, s in enumerate(P.STATES):
        a = np.asarray(layers[s]["base"].convert("RGBA"))[..., 3]
        solid = (a > 128).astype(np.uint8) * 255
        mask = np.dstack([np.full_like(solid, 255)] * 3 + [solid])
        im = Image.fromarray(mask, "RGBA").crop((x0, y0, x1, y1)).resize((cw, ch), Image.BILINEAR)
        atlas.paste(im, (0, i * ch))
    out = f"{P.OUT}/{name}_mask.webp"
    atlas.save(out, "WEBP", quality=60, alpha_quality=60, method=6)
    print(name, os.path.getsize(out) // 1024, "K")
