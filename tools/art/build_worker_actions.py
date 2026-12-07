#!/usr/bin/env python3
"""Worker action clips (idle, building, ...) -> game strips with a recolourable costume.

Input  art-src/anim/worker_actions/<action>.mp4  image-to-video takes of the worker rooted to the spot on flat magenta.
       The costume was generated in two key colours: a flat CYAN tabard, sash and headband (the player-colour parts)
       and a blank WHITE round chest patch (the logo slot).
Output client/android-game/assets/anim/worker_<action>_<facing>.webp         base strip (cyan turned neutral grey)
                                                              _team.webp    player-colour layer (grey shading, alpha = cyan)
                                                              _logo.webp    logo slot (white, alpha = the blank patch)
       and worker_actions.json (frames, size, fps, anchor per clip). The game draws the base, tints the team layer
       with the player's colour and draws the logo layer on top (or a culture's emblem in its place).

Steps: key the magenta; find the action's period from whole-silhouette self-similarity; pick the loop start whose
pose best matches one period later; resample N frames; split the costume layers; crop to one box per clip; scale
every action by the same factor (set from the idle figure) so the worker never changes size between actions.

  art-src/.venv/bin/python tools/art/build_worker_actions.py [facing=front] [frames=12] [action ...]
"""
import json
import os
import sys

import cv2
import numpy as np
from PIL import Image

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from build_props import key  # noqa: E402

SRC = "art-src/anim/worker_actions"
OUT = "client/android-game/assets/anim"
BODY_PX = 170.0          # head-to-feet height of the worker in sprite pixels (the old walk strip is about 175)
ACTIONS = ["idle", "building", "food", "woodcutting", "mining", "fighting", "hunting", "walk"]


def read_frames(path):
    cap = cv2.VideoCapture(path)
    fps = cap.get(cv2.CAP_PROP_FPS)
    out = []
    while True:
        ok, bgr = cap.read()
        if not ok:
            break
        out.append(Image.fromarray(cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)))
    return out, fps


def body_box(sprite):
    """Head-top and feet-bottom of the figure (rows where it is wide, so a raised tool does not count)."""
    a = np.asarray(sprite.getchannel("A")) > 200
    widths = a.sum(axis=1)
    wide = np.where(widths > 0.3 * widths.max())[0]
    return int(wide.min()), int(wide.max())


def costume_masks(rgb, alpha):
    """(cyan team mask, blank white patch mask), both 0..1 floats, from an RGB uint8 frame."""
    hsv = cv2.cvtColor(rgb, cv2.COLOR_RGB2HSV).astype(np.float32)
    h, s, v = hsv[..., 0], hsv[..., 1], hsv[..., 2]
    team = ((h >= 78) & (h <= 108)).astype(np.float32) * np.clip((s - 70) / 60, 0, 1) * np.clip((v - 60) / 60, 0, 1)
    team *= alpha
    white = ((rgb.min(axis=2) > 222) & (alpha > 0.9)).astype(np.uint8)
    n, lab, stats, _ = cv2.connectedComponentsWithStats(white, connectivity=8)
    logo = np.zeros(white.shape, np.float32)
    solid_team = (team > 0.5).astype(np.uint8)
    for i in range(1, n):
        area = stats[i, cv2.CC_STAT_AREA]
        if not 60 <= area <= 9000:
            continue
        comp = (lab == i).astype(np.uint8)
        ring = cv2.dilate(comp, np.ones((9, 9), np.uint8)) - cv2.dilate(comp, np.ones((3, 3), np.uint8))
        if ring.sum() and (ring & solid_team).sum() / ring.sum() >= 0.5:
            logo = np.maximum(logo, cv2.GaussianBlur(comp.astype(np.float32), (3, 3), 0))
    return team, logo


def split_layers(frame_rgb: Image.Image, keyed: Image.Image):
    """base / team / logo RGBA images of one frame (same size)."""
    rgb = np.asarray(frame_rgb.convert("RGB"))
    a = np.asarray(keyed.getchannel("A")).astype(np.float32) / 255.0
    team, logo = costume_masks(rgb, a)
    lum = (rgb[..., 0] * 0.299 + rgb[..., 1] * 0.587 + rgb[..., 2] * 0.114) / 255.0
    base_rgb = np.asarray(keyed.convert("RGB")).astype(np.float32) / 255.0
    grey = np.clip(lum * 1.25, 0, 1)[..., None]
    t = team[..., None]
    base_rgb = base_rgb * (1 - t) + grey * t                      # the cyan becomes neutral grey
    base = np.dstack([base_rgb, a])
    team_img = np.dstack([np.repeat(grey, 3, axis=2), team])      # grey shading, opaque where it is cyan
    logo_img = np.dstack([np.ones_like(base_rgb), logo * a])
    to = lambda arr: Image.fromarray((np.clip(arr, 0, 1) * 255).astype(np.uint8), "RGBA")
    return to(base), to(team_img), to(logo_img)


def loop_indices(alphas, fps, n_out):
    """Period of the action from whole-silhouette self-similarity, the loop start with the cleanest wrap, and the
    n_out sample indices."""
    lo, hi = int(0.45 * fps), min(int(3.0 * fps), len(alphas) - 8)
    scored = []
    for p in range(lo, hi):
        err = np.mean([np.abs(alphas[i] - alphas[i + p]).mean() for i in range(0, len(alphas) - p, 2)])
        scored.append((err, p))
    err_p, period = min(scored)
    starts = range(0, len(alphas) - period)
    errs = [np.abs(alphas[s] - alphas[s + period]).mean() for s in starts]
    s0 = int(np.argmin(errs))
    return s0, period, [s0 + round(i * period / n_out) for i in range(n_out)], err_p, errs[s0]


def build(action, facing, n_out, scale):
    path = f"{SRC}/{action}{'' if facing == 'front' else '_' + facing}.mp4"
    if not os.path.exists(path):
        return None
    frames, fps = read_frames(path)
    keyed = [key(f) for f in frames]
    # a shrunken copy of each alpha is enough to measure the period
    small = [np.asarray(k.getchannel("A").resize((120, 120))).astype(np.float32) / 255 for k in keyed]
    s0, period, idx, err_p, wrap = loop_indices(small, fps, n_out)
    layers = [split_layers(frames[i], keyed[i]) for i in idx]
    box = None
    for base, _, _ in layers:
        b = base.getchannel("A").point(lambda v: 255 if v > 20 else 0).getbbox()
        box = b if box is None else (min(box[0], b[0]), min(box[1], b[1]), max(box[2], b[2]), max(box[3], b[3]))
    pad = 4
    box = (max(0, box[0] - pad), max(0, box[1] - pad), min(960, box[2] + pad), min(960, box[3] + pad))
    w, h = round((box[2] - box[0]) * scale), round((box[3] - box[1]) * scale)
    strips = []
    for k in range(3):
        strip = Image.new("RGBA", (w * n_out, h), (0, 0, 0, 0))
        for i, layer in enumerate(layers):
            strip.paste(layer[k].crop(box).resize((w, h), Image.LANCZOS), (i * w, 0))
        strips.append(strip)
    # anchor: the feet, from the lowest rows of the figure (median over the loop)
    ax, ay = [], []
    for base, _, _ in layers:
        a = np.asarray(base.getchannel("A")) > 200
        ys, xs = np.where(a)
        low = ys > ys.max() - 14
        ax.append(float(np.median(xs[low])))
        ay.append(float(ys.max()))
    anchor = [round((float(np.median(ax)) - box[0]) * scale), round((float(np.median(ay)) - box[1]) * scale)]
    fps_out = max(1, round(n_out / (period / fps)))
    stem = f"worker_{action}_{facing}"
    for suffix, strip in zip(("", "_team", "_logo"), strips):
        strip.save(f"{OUT}/{stem}{suffix}.webp", "WEBP", quality=84, alpha_quality=90, method=6)
    meta = {"frames": n_out, "frame_w": w, "frame_h": h, "fps": fps_out, "anchor": anchor, "loop": True,
            "source_frames": [int(i) for i in idx]}
    bg = Image.new("RGBA", (w, h), (110, 140, 90, 255))
    gif = []
    for base, team, logo in layers:
        f = Image.new("RGBA", base.size)
        f.alpha_composite(base)
        tint = Image.new("RGBA", base.size, (40, 120, 220, 255))   # preview in a sample player blue
        tl = team.copy()
        tl = Image.fromarray((np.asarray(tl).astype(np.float32) * np.array([40 / 255, 120 / 255, 220 / 255, 1]) * np.array([1.6, 1.6, 1.6, 1])).clip(0, 255).astype(np.uint8), "RGBA")
        f.alpha_composite(tl)
        f.alpha_composite(logo)
        f = f.crop(box).resize((w, h), Image.LANCZOS)
        g = bg.copy()
        g.alpha_composite(f)
        gif.append(g.convert("P", palette=Image.ADAPTIVE))
    gif[0].save(f"{SRC}/{stem}_preview.gif", save_all=True, append_images=gif[1:], duration=int(1000 / fps_out), loop=0)
    print(f"{stem}: {n_out} frames {w}x{h} @ {fps_out} fps, period {period / fps:.2f}s, wrap error {wrap:.4f}, "
          f"{sum(os.path.getsize(f'{OUT}/{stem}{s}.webp') for s in ('', '_team', '_logo')) // 1024} KB")
    return stem, meta


if __name__ == "__main__":
    args = sys.argv[1:]
    facing = args.pop(0) if args and args[0] in ("front", "back") else "front"
    n_out = int(args.pop(0)) if args and args[0].isdigit() else 12
    todo = args or ACTIONS
    # one scale for every action, from the idle figure (so the worker keeps its size across actions)
    idle_frames, _ = read_frames(f"{SRC}/idle{'' if facing == 'front' else '_' + facing}.mp4")
    top, bottom = body_box(key(idle_frames[0]))
    scale = BODY_PX / (bottom - top)
    print(f"scale {scale:.4f} (idle figure {bottom - top}px tall in the video)")
    meta_path = f"{OUT}/worker_actions.json"
    meta = json.load(open(meta_path)) if os.path.exists(meta_path) else {}
    for action in todo:
        r = build(action, facing, n_out, scale)
        if r:
            meta[r[0]] = r[1]
    json.dump(meta, open(meta_path, "w"), indent=1, sort_keys=True)
