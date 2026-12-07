#!/usr/bin/env python3
"""Edge strips -> transparent, cropped, horizontally seamless WebP.

  art-src/edges/<family>_<n>.png (2064x512, AI-generated, dark background)
    -> flood-fill the background from the top/bottom borders to transparent
    -> crop to the content rows
    -> make the left/right edges wrap (cross-fade with a half-width offset)
    -> resize to WIDTH px, WebP with alpha
    -> client/android-game/assets/edges/<family>_<n>.webp + edges.json

`shore` is a top-down blend strip with no background to remove.
"""
import glob, json, os, sys
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

WIDTH = int(sys.argv[1]) if len(sys.argv) > 1 else 512
SRC, DST = "art-src/edges", "client/android-game/assets/edges"
KEYED = {"earth", "sand", "snow", "rock"}  # side-view strips on a plain background
SENTINEL = (255, 0, 255)


def key_background(img: Image.Image) -> Image.Image:
    work = img.convert("RGB")
    w, h = work.size
    for seed in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]:
        if work.getpixel(seed) != SENTINEL:
            ImageDraw.floodfill(work, seed, SENTINEL, thresh=38)
    arr = np.asarray(work)
    mask = (arr == np.array(SENTINEL)).all(axis=2)
    alpha = Image.fromarray(np.where(mask, 0, 255).astype(np.uint8))
    alpha = alpha.filter(ImageFilter.MinFilter(3)).filter(ImageFilter.GaussianBlur(0.8))  # no dark fringe
    out = img.convert("RGBA")
    out.putalpha(alpha)
    return out


def crop_content(img: Image.Image) -> Image.Image:
    box = img.getchannel("A").point(lambda v: 255 if v > 24 else 0).getbbox()
    top, bottom = (box[1], box[3]) if box else (0, img.height)
    return img.crop((0, top, img.width, bottom))


def make_wrap(img: Image.Image, blend: float = 0.2) -> Image.Image:
    a = np.asarray(img).astype(np.float32)
    h, w, _ = a.shape
    shifted = np.roll(a, w // 2, axis=1)
    d = np.minimum(np.arange(w), w - 1 - np.arange(w)) / (w / 2)
    t = np.clip(d / blend, 0, 1)
    weight = (t * t * (3 - 2 * t))[None, :, None]
    # blend premultiplied colour so transparent pixels do not bleed
    alpha = a[..., 3:4] / 255
    sh_alpha = shifted[..., 3:4] / 255
    rgb = (a[..., :3] * alpha * weight + shifted[..., :3] * sh_alpha * (1 - weight))
    out_alpha = alpha * weight + sh_alpha * (1 - weight)
    rgb = np.where(out_alpha > 1e-4, rgb / np.maximum(out_alpha, 1e-4), 0)
    return Image.fromarray(np.clip(np.concatenate([rgb, out_alpha * 255], axis=2), 0, 255).astype(np.uint8), "RGBA")


if __name__ == "__main__":
    os.makedirs(DST, exist_ok=True)
    manifest = {}
    total = 0
    for path in sorted(glob.glob(f"{SRC}/*.png")):
        name = os.path.splitext(os.path.basename(path))[0]
        family = name.rsplit("_", 1)[0]
        img = Image.open(path)
        img = key_background(img) if family in KEYED else img.convert("RGBA")
        img = crop_content(img)
        img = make_wrap(img)
        h = max(1, round(img.height * WIDTH / img.width))
        img = img.resize((WIDTH, h), Image.LANCZOS)
        out = f"{DST}/{name}.webp"
        img.save(out, "WEBP", quality=82, method=6)
        total += os.path.getsize(out)
        entry = manifest.setdefault(family, {"variants": 0, "height": h})
        entry["variants"] += 1
        entry["height"] = max(entry["height"], h)
        print(f"{name:10s} {WIDTH}x{h}  {os.path.getsize(out) / 1024:5.1f} KB")
    json.dump(manifest, open(f"{DST}/edges.json", "w"), indent=2, sort_keys=True)
    print(f"total {total / 1024:.0f} KB")
