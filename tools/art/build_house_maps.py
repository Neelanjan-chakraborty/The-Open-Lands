#!/usr/bin/env python3
"""Turn the Magnific sheets in art-src/blender/magnific into maps the Blender house uses.

  materials.png  2x2 swatches -> seamless tiles + bump + normal + cavity   (tex/<name>_{color,bump,normal,cavity}.png)
  ornaments.png  magenta key  -> one alpha sprite per ornament              (orn/<name>.png)
  foliage.png    magenta key  -> one alpha sprite per plant                  (fol/<name>.png)
  masks.png      3x3 grunge   -> nine tileable greyscale weathering masks    (mask/<name>.png)

Only the Magnific generation costs credits; everything here is local. Bump, normal and cavity are derived from
the painted colour so they always match it (cavity = where the surface dips below its neighbourhood, used to
darken crevices for a stylised look).

  art-src/.venv/bin/python tools/art/build_house_maps.py
"""
import os

import numpy as np
from PIL import Image, ImageFilter
from scipy import ndimage

SRC = "art-src/blender/magnific"
OUT = "art-src/blender/maps"
TILE = 512


def ensure(*p):
    d = os.path.join(OUT, *p)
    os.makedirs(d, exist_ok=True)
    return d


def inner(im, frac=0.06):
    w, h = im.size
    return im.crop((int(w * frac), int(h * frac), int(w * (1 - frac)), int(h * (1 - frac))))


def make_tileable(arr, flat=0.55):
    """Seamless tile: blend the image with a copy rolled by half a tile. The rolled copy is continuous across the
    tile edges (they were its middle), the original is continuous in the middle, so a window that is 0 at the edges
    and 1 in the middle hides both seams."""
    a = arr.astype(np.float32)
    h, w = a.shape[:2]
    rolled = np.roll(a, (h // 2, w // 2), axis=(0, 1))

    def window(n):
        t = np.abs(np.linspace(-1, 1, n))                        # 1 at the edges, 0 in the middle
        x = np.clip((1 - t) / (1 - flat), 0, 1)                  # 0 at the edges, 1 over the middle `flat` of the tile
        return x * x * (3 - 2 * x)
    m = (window(h)[:, None] * window(w)[None, :])
    m = m[..., None] if a.ndim == 3 else m
    return a * m + rolled * (1 - m)


def height_from(color):
    g = np.asarray(color.convert("L")).astype(np.float32) / 255.0
    low = ndimage.gaussian_filter(g, 18)
    h = g - low * 0.8                                     # drop the broad lighting, keep the relief
    h = (h - h.min()) / (h.max() - h.min() + 1e-6)
    return ndimage.gaussian_filter(h, 0.7)


def normal_from(h, strength=3.2):
    gx = ndimage.sobel(h, axis=1) * strength
    gy = ndimage.sobel(h, axis=0) * strength
    n = np.dstack([-gx, gy, np.ones_like(h)])
    n /= np.linalg.norm(n, axis=2, keepdims=True)
    return ((n * 0.5 + 0.5) * 255).astype(np.uint8)


def cavity_from(h):
    c = ndimage.gaussian_filter(h, 5) - h                 # positive where it dips below its surroundings
    c = np.clip(c * 7 + 0.5, 0, 1)
    return (1 - ndimage.gaussian_filter(c, 0.8)) * 0 + c


def materials():
    im = Image.open(f"{SRC}/materials.png").convert("RGB")
    w, h = im.size
    cells = {"plaster": (0, 0), "shingle": (1, 0), "stone": (0, 1), "wood": (1, 1)}
    d = ensure("tex")
    report = {}
    for name, (cx, cy) in cells.items():
        tile = inner(im.crop((cx * w // 2, cy * h // 2, (cx + 1) * w // 2, (cy + 1) * h // 2)), 0.07).resize((TILE, TILE), Image.LANCZOS)
        col = make_tileable(np.asarray(tile))
        color = Image.fromarray(col.clip(0, 255).astype(np.uint8))
        color.save(f"{d}/{name}_color.png")
        ht = height_from(color)
        Image.fromarray((ht * 255).astype(np.uint8)).save(f"{d}/{name}_bump.png")
        Image.fromarray(normal_from(ht)).save(f"{d}/{name}_normal.png")
        Image.fromarray((cavity_from(ht) * 255).astype(np.uint8)).save(f"{d}/{name}_cavity.png")
        report[name] = TILE
    return report


def key_sprites(sheet, outdir, names, rows_at, min_area=2500, pad=6):
    """Cut each item off a flat magenta/plum background: key by distance from the background colour."""
    im = Image.open(f"{SRC}/{sheet}.png").convert("RGB")
    a = np.asarray(im).astype(np.float32)
    bg = np.median(np.concatenate([a[:12].reshape(-1, 3), a[-12:].reshape(-1, 3), a[:, :12].reshape(-1, 3), a[:, -12:].reshape(-1, 3)]), axis=0)
    dist = np.linalg.norm(a - bg, axis=2)
    mask = dist > 46
    mask = ndimage.binary_closing(mask, iterations=3)
    mask = ndimage.binary_opening(mask, iterations=1)
    lab, n = ndimage.label(ndimage.binary_dilation(mask, iterations=10))
    boxes = []
    for i, sl in enumerate(ndimage.find_objects(lab), 1):
        if sl is None or (lab[sl] == i).sum() < min_area:
            continue
        boxes.append((sl[0].start, sl[0].stop, sl[1].start, sl[1].stop))
    cy = [(b[0] + b[1]) / 2 for b in boxes]
    rows = np.digitize(cy, [a.shape[0] * f for f in rows_at])
    boxes = [b for _, b in sorted(zip(zip(rows, [b[2] for b in boxes]), boxes), key=lambda t: t[0])]     # rows, then left to right
    d = ensure(outdir)
    soft = np.clip((dist - 30) / 40, 0, 1)
    spill = np.clip((np.minimum(a[..., 0], a[..., 2]) - a[..., 1] - 35) / 50, 0, 1)    # any magenta-ish pixel, even shaded
    soft = ndimage.gaussian_filter(soft * (1 - spill), 0.8)                              # soft alpha, no magenta halo
    done = []
    for b, name in zip(boxes, names):
        y0, y1, x0, x1 = max(0, b[0] - pad), min(a.shape[0], b[1] + pad), max(0, b[2] - pad), min(a.shape[1], b[3] + pad)
        rgb = a[y0:y1, x0:x1].copy()
        al = soft[y0:y1, x0:x1]
        # pull the key colour out of semi-transparent edge pixels
        k = np.clip(al, 0.05, 1)[..., None]
        rgb = np.clip((rgb - bg * (1 - k)) / k, 0, 255)
        out = np.dstack([rgb, al * 255]).astype(np.uint8)
        Image.fromarray(out, "RGBA").save(f"{d}/{name}.png")
        done.append(name)
    return done, len(boxes)


def masks():
    """Nine grunge swatches (3x3, white gutters). Dark marks become white = 'stain here' in the output."""
    im = Image.open(f"{SRC}/masks.png").convert("L")
    xs = [(0, 390), (420, 805), (835, 1216)]
    ys = [(0, 268), (296, 552), (580, 832)]
    names = ["soot", "damp", "wear", "light", "scorch", "spots", "mold", "peel", "grime"]
    d = ensure("mask")
    for i, name in enumerate(names):
        (x0, x1), (y0, y1) = xs[i % 3], ys[i // 3]
        cell = im.crop((x0 + 6, y0 + 6, x1 - 6, y1 - 6))
        side = min(cell.size)
        cx, cy = cell.size[0] // 2, cell.size[1] // 2
        cell = cell.crop((cx - side // 2, cy - side // 2, cx + side // 2, cy + side // 2)).resize((TILE, TILE), Image.LANCZOS)
        arr = np.asarray(cell).astype(np.float32)
        lo, hi = np.percentile(arr, 2), np.percentile(arr, 98)
        arr = 1.0 - np.clip((arr - lo) / (hi - lo + 1e-6), 0, 1)
        out = make_tileable(np.dstack([arr] * 3))[..., 0]
        Image.fromarray((out * 255).astype(np.uint8)).save(f"{d}/{name}.png")
    return names


ORNAMENTS = ["finial", "corbel", "rosette", "crest_wood", "crest_iron", "crest_stone", "hinge", "trim_border", "bargeboard", "lantern"]
FOLIAGE = ["ivy", "rose_vine", "moss", "flower_box", "marigold_a", "marigold_b", "daisy", "lavender", "shrub", "hanging_vine", "grass_and_fern"]

if __name__ == "__main__":
    print("materials", materials())
    print("ornaments", key_sprites("ornaments", "orn", ORNAMENTS, [0.27, 0.5, 0.78]))
    print("foliage", key_sprites("foliage", "fol", FOLIAGE, [0.34, 0.68]))
    if os.path.exists(f"{SRC}/masks.png"):
        print("masks", masks())
