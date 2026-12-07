#!/usr/bin/env python3
"""Turn generated terrain textures into small, truly seamless game assets.

  art-src/terrain/<name>_<n>.png  (1024px, AI-generated, only *almost* tileable)
    -> make seamless (half-offset cross-fade, so the wrap edges become interior pixels)
    -> downscale to SIZE px, WebP
    -> client/android-game/assets/terrain/<name>_<n>.webp

Usage: python3 tools/art/build_terrain.py [size=256] [quality=80]
"""
import glob, os, sys
import numpy as np
from PIL import Image

SIZE = int(sys.argv[1]) if len(sys.argv) > 1 else 256
QUALITY = int(sys.argv[2]) if len(sys.argv) > 2 else 80
SRC, DST = "art-src/terrain", "client/android-game/assets/terrain"
# Terrains with a strong direction (rows, ripples) may only be flipped 180 degrees,
# otherwise neighbouring tiles would run in different directions.
DIRECTIONAL = {"farmland"}
# Variants whose direction clashes with their terrain's other variants.
EXCLUDE = {"farmland_2"}


def smoothstep(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3 - 2 * x)


def make_seamless(a: np.ndarray, blend: float = 0.35) -> np.ndarray:
    h, w, _ = a.shape
    shifted = np.roll(a, (h // 2, w // 2), axis=(0, 1))
    dx = np.minimum(np.arange(w), w - 1 - np.arange(w)) / (w / 2)  # 0 at the edge, 1 in the middle
    dy = np.minimum(np.arange(h), h - 1 - np.arange(h)) / (h / 2)
    weight = smoothstep(np.minimum(dy[:, None], dx[None, :]) / blend)[..., None]
    return a * weight + shifted * (1 - weight)


def seam_error(a: np.ndarray) -> float:
    """Mean colour jump across the wrap edge relative to a normal neighbouring step."""
    wrap = (np.abs(a[:, 0] - a[:, -1]).mean() + np.abs(a[0] - a[-1]).mean()) / 2
    step = (np.abs(a[:, 100] - a[:, 101]).mean() + np.abs(a[100] - a[101]).mean()) / 2
    return wrap / max(step, 1e-6)


def _emit(name: str, pixels: np.ndarray) -> None:
    fixed = make_seamless(pixels)
    before, after = seam_error(pixels), seam_error(fixed)
    small = Image.fromarray(np.clip(fixed, 0, 255).astype(np.uint8)).resize(
        (SIZE, SIZE), Image.LANCZOS
    )
    out = f"{DST}/{name}.webp"
    small.save(out, "WEBP", quality=QUALITY, method=6)
    print(f"{name:12s} seam {before:4.2f}x -> {after:4.2f}x   {os.path.getsize(out) / 1024:5.1f} KB")


def match_stats(a: np.ndarray, target_mean: np.ndarray, target_std: np.ndarray) -> np.ndarray:
    """Pull a variant's per-channel mean/std towards its terrain's average so
    variants of one terrain blend instead of forming patches."""
    mean, std = a.mean(axis=(0, 1)), a.std(axis=(0, 1)) + 1e-6
    return (a - mean) / std * target_std + target_mean


if __name__ == "__main__":
    import json
    from collections import defaultdict

    os.makedirs(DST, exist_ok=True)
    total = 0
    groups = defaultdict(list)
    for path in sorted(glob.glob(f"{SRC}/*.png")):
        if os.path.splitext(os.path.basename(path))[0] in EXCLUDE:
            continue
        groups[os.path.basename(path).rsplit("_", 1)[0]].append(path)
    manifest = {}
    for terrain, paths in groups.items():
        images = [np.asarray(Image.open(p).convert("RGB")).astype(np.float32) for p in paths]
        mean = np.mean([i.mean(axis=(0, 1)) for i in images], axis=0)
        std = np.mean([i.std(axis=(0, 1)) for i in images], axis=0)
        manifest[terrain] = {"variants": len(paths), "rotate": terrain not in DIRECTIONAL}
        for n, (path, raw) in enumerate(zip(paths, images), 1):
            _emit(f"{terrain}_{n}", match_stats(raw, mean, std))
    json.dump(manifest, open(f"{DST}/terrain.json", "w"), indent=2, sort_keys=True)
    print(f"total {sum(os.path.getsize(f) for f in glob.glob(DST + '/*')) / 1024:.0f} KB, {len(manifest)} terrains")

