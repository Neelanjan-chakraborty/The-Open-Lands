#!/usr/bin/env python3
"""Organic terrain-transition masks (procedural, no AI credits).

Each mask is a horizontal strip, 8-bit alpha: opaque at the bottom (inside the
tile) fading to transparent at the top with an irregular, wrap-around noisy
edge. The renderer draws a neighbouring terrain's texture through this mask
along each shared hex edge (rotated to the edge), so any two terrains blend
without hand-made pairs.

Output: client/android-game/assets/transitions/mask_<n>.webp (alpha in the A channel,
white RGB) + transitions.json. Deterministic (seeded).
"""
import json, os
import numpy as np
from PIL import Image

W, H, VARIANTS = 256, 48, 4
DST = "client/android-game/assets/transitions"


def periodic_noise(rng: np.random.Generator, length: int, octaves=(4, 9, 21)) -> np.ndarray:
    """Smooth 1-D noise that wraps horizontally (sum of random-phase sines with integer cycles)."""
    x = np.arange(length) / length * 2 * np.pi
    out = np.zeros(length)
    for k, amp in zip(octaves, (1.0, 0.55, 0.25)):
        out += amp * np.sin(k * x + rng.uniform(0, 2 * np.pi))
    return out / sum((1.0, 0.55, 0.25))


def build(seed: int) -> np.ndarray:
    rng = np.random.default_rng(seed)
    edge = periodic_noise(rng, W)                      # where the border runs, per column
    grain = rng.normal(0, 1, (H, W))
    y = np.arange(H)[:, None] / (H - 1)                # 0 top ... 1 bottom
    border = 0.5 + 0.22 * edge[None, :]                # wobbling boundary position
    soft = 0.16
    alpha = np.clip((y - border) / soft + 0.5, 0, 1)   # soft ramp across the border
    alpha = np.clip(alpha + 0.12 * grain * alpha * (1 - alpha) * 4, 0, 1)  # ragged fringe
    return alpha


if __name__ == "__main__":
    os.makedirs(DST, exist_ok=True)
    total = 0
    for n in range(VARIANTS):
        a = build(1000 + n)
        rgba = np.dstack([np.full((H, W, 3), 255, np.uint8), (a * 255).astype(np.uint8)])
        out = f"{DST}/mask_{n + 1}.webp"
        Image.fromarray(rgba, "RGBA").save(out, "WEBP", lossless=True, method=6)
        total += os.path.getsize(out)
    json.dump({"variants": VARIANTS, "width": W, "height": H}, open(f"{DST}/transitions.json", "w"))
    print(f"{VARIANTS} masks, {total / 1024:.1f} KB total")
