#!/usr/bin/env python3
"""Compose the Blender house renders into game sprites and a preview sheet.

Input  art-src/blender/house/<state>_{base,team,logo}.png (768px RGBA, from art-src/blender/tol_house.py)
Output art-src/blender/house/preview_<name>.png

In the game the three layers stack: base, then team (a grey-shaded layer tinted by the player's colour via
Sprite.color), then the logo mask (the player's emblem is drawn where it is white).

  art-src/.venv/bin/python tools/art/compose_house.py
"""
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy import ndimage

D = sys.argv[1] if len(sys.argv) > 1 else "art-src/blender/house"
STATES = ["foundation", "building", "built", "fire", "broken", "burnt"]
TEAMS = {"crimson": (0.80, 0.14, 0.16), "azure": (0.16, 0.42, 0.85), "gold": (0.95, 0.74, 0.16), "violet": (0.55, 0.25, 0.78)}


def load(state, layer):
    return Image.open(f"{D}/{state}_{layer}.png").convert("RGBA")


def paint(img, seed=3):
    """Light painterly pass: soften flat-render edges, add canvas grain and a warm grade."""
    rgb = img.convert("RGB")
    soft = rgb.filter(ImageFilter.MedianFilter(3)).filter(ImageFilter.GaussianBlur(0.6))
    out = np.asarray(Image.blend(rgb, soft, 0.55)).astype(np.float32) / 255.0
    rng = np.random.default_rng(seed)
    grain = rng.normal(0, 1, out.shape[:2]).astype(np.float32)
    grain = np.asarray(Image.fromarray(((grain * 40 + 128).clip(0, 255)).astype(np.uint8)).filter(ImageFilter.GaussianBlur(1.1))).astype(np.float32) / 255.0 - 0.5
    out = out * (1 + grain[..., None] * 0.16)
    out = out * np.array([1.04, 1.0, 0.94]) + 0.012
    lum = out.mean(axis=2, keepdims=True)
    out = lum + (out - lum) * 1.12                                   # a little richer colour
    a = np.asarray(img)[..., 3:4].astype(np.float32) / 255.0
    return Image.fromarray(np.concatenate([out.clip(0, 1) * 255, a * 255], axis=2).astype(np.uint8), "RGBA")


def tint(team_img, colour):
    a = np.asarray(team_img).astype(np.float32) / 255.0
    rgb = a[..., :3] / 0.8 * np.array(colour, dtype=np.float32)       # mid-grey -> the player's colour
    return Image.fromarray(np.concatenate([rgb.clip(0, 1) * 255, a[..., 3:] * 255], axis=2).astype(np.uint8), "RGBA")


def emblem(mask_img, colour):
    """Preview only: a simple star where the logo mask is, in the team colour."""
    m = np.asarray(mask_img)[..., 3] > 8
    ys, xs = np.nonzero(m)
    out = Image.new("RGBA", mask_img.size, (0, 0, 0, 0))
    if not len(xs):
        return out
    cx, cy, r = xs.mean(), ys.mean(), max(xs.max() - xs.min(), ys.max() - ys.min()) / 2
    star = Image.new("L", mask_img.size, 0)
    ImageDraw.Draw(star).polygon([(cx + (r * 0.8 if i % 2 == 0 else r * 0.34) * np.sin(i * np.pi / 5), cy - (r * 0.8 if i % 2 == 0 else r * 0.34) * np.cos(i * np.pi / 5)) for i in range(10)], fill=255)
    body = Image.new("RGBA", mask_img.size, (24, 20, 18, 255))
    star_c = Image.new("RGBA", mask_img.size, tuple(int(c * 255) for c in colour) + (255,))
    body.paste(star_c, (0, 0), star)
    out.paste(body, (0, 0), Image.fromarray((m * 255).astype(np.uint8)))
    return out


def shadow_layer(state, strength=0.58):
    """The raw shadow render is a sun-lit ground plane with the (invisible) building casting onto it. Where the
    ground is darker than the lit ground the building shades it: that ratio is the shadow, saved as black + alpha."""
    raw = np.asarray(Image.open(f"{D}/{state}_shadowraw.png").convert("RGB")).astype(np.float32).mean(axis=2) / 255.0
    lit = np.percentile(raw, 97)
    a = np.clip(1.0 - raw / max(lit, 1e-4), 0, 1)
    a = np.clip((a - 0.04) / 0.6, 0, 1)
    a = ndimage.gaussian_filter(a, 3.2) * strength
    out = np.zeros(raw.shape + (4,), np.uint8)
    out[..., 3] = (a * 255).astype(np.uint8)
    return Image.fromarray(out, "RGBA")


def sprite(state, colour, shadow=True):
    base = paint(load(state, "base"))
    img = Image.new("RGBA", base.size, (0, 0, 0, 0))
    if shadow:
        sh = shadow_layer(state)
        img.alpha_composite(sh)
    img.alpha_composite(base)
    img.alpha_composite(tint(load(state, "team"), colour))
    img.alpha_composite(emblem(load(state, "logo"), colour))
    return img


def save_shadows():
    for s in STATES:
        shadow_layer(s).save(f"{D}/{s}_shadow.png")


if __name__ == "__main__":
    save_shadows()
    # all six states in one team colour
    sheet = Image.new("RGB", (768 * 3, 768 * 2), (96, 140, 60))
    for i, s in enumerate(STATES):
        im = sprite(s, TEAMS["crimson"])
        sheet.paste(im, ((i % 3) * 768, (i // 3) * 768), im)
    sheet.resize((1536, 1024), Image.LANCZOS).save(f"{D}/preview_states.png")
    # the built house in four team colours
    row = Image.new("RGB", (768 * 4, 768), (96, 140, 60))
    for i, c in enumerate(TEAMS.values()):
        im = sprite("built", c)
        row.paste(im, (i * 768, 0), im)
    row.resize((1536, 384), Image.LANCZOS).save(f"{D}/preview_teams.png")
    print("ok")
