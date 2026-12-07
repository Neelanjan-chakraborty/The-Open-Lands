"""Turn the Magnific HUD art in art-src/ui into game assets under client/android-game/assets/ui:

  home.webp, loading.webp  full-screen backgrounds (resized, the dark rim of the loading art trimmed)
  logo.webp                the title banner, magenta keyed out and trimmed
  button.webp, panel.webp  9-slice plates (the client slices them with `TextureSlicer`), keyed and trimmed

    art-src/.venv/bin/python tools/art/build_ui.py
"""
import os

import cv2
import numpy as np
from PIL import Image

ROOT = os.path.join(os.path.dirname(__file__), "..", "..")
SRC = os.path.join(ROOT, "art-src", "ui")
OUT = os.path.join(ROOT, "client", "android-game", "assets", "ui")


def key_magenta(path):
    """RGBA with the flat magenta background removed (soft edge, magenta spill taken out of the rim)."""
    rgb = np.asarray(Image.open(path).convert("RGB")).astype(np.float32)
    dist = np.linalg.norm(rgb - np.array([255.0, 0.0, 255.0]), axis=2)
    alpha = np.clip((dist - 70.0) / 70.0, 0.0, 1.0)
    # the biggest solid piece is the asset; stray specks of keyed colour inside are kept
    solid = (alpha > 0.5).astype(np.uint8)
    n, labels, stats, _ = cv2.connectedComponentsWithStats(solid, connectivity=8)
    if n > 1:
        keep = 1 + int(np.argmax(stats[1:, cv2.CC_STAT_AREA]))
        hull = (labels == keep).astype(np.uint8)
        hull = cv2.morphologyEx(hull, cv2.MORPH_CLOSE, np.ones((9, 9), np.uint8))
        # fill the holes of the plate so its inside never goes see-through
        filled = hull.copy()
        h, w = filled.shape
        flood = np.zeros((h + 2, w + 2), np.uint8)
        cv2.floodFill(filled, flood, (0, 0), 2)
        inside = (filled != 2).astype(np.float32)
        alpha = np.maximum(alpha * hull, inside * hull)
    # pull magenta out of the edge pixels
    spill = np.clip(1.0 - alpha, 0, 1)[..., None]
    rgb = np.where(spill > 0.0, rgb * (1 - 0.0 * spill), rgb)
    rgb[..., 0] = np.minimum(rgb[..., 0], rgb[..., 1] + 70)
    rgb[..., 2] = np.minimum(rgb[..., 2], rgb[..., 1] + 70)
    out = np.dstack([rgb, alpha * 255.0]).clip(0, 255).astype(np.uint8)
    im = Image.fromarray(out, "RGBA")
    return im.crop(im.getbbox())


def save(im, name, quality=82):
    path = os.path.join(OUT, name)
    im.save(path, quality=quality, method=6)
    print(name, im.size, os.path.getsize(path) // 1024, "KB")


def main():
    os.makedirs(OUT, exist_ok=True)
    home = Image.open(os.path.join(SRC, "home.png")).convert("RGB")
    save(home.resize((1280, 714), Image.LANCZOS), "home.webp", 80)
    loading = Image.open(os.path.join(SRC, "loading.png")).convert("RGB")
    w, h = loading.size
    loading = loading.crop((int(w * 0.02), int(h * 0.035), int(w * 0.98), int(h * 0.975)))
    save(loading.resize((1280, 714), Image.LANCZOS), "loading.webp", 80)
    logo = key_magenta(os.path.join(SRC, "logo.png"))
    save(logo.resize((880, round(880 * logo.height / logo.width)), Image.LANCZOS), "logo.webp", 90)
    button = key_magenta(os.path.join(SRC, "button.png"))
    save(button.resize((360, round(360 * button.height / button.width)), Image.LANCZOS), "button.webp", 90)
    panel = key_magenta(os.path.join(SRC, "panel.png"))
    save(panel.resize((480, round(480 * panel.height / panel.width)), Image.LANCZOS), "panel.webp", 90)


if __name__ == "__main__":
    main()
