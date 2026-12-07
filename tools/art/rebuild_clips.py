#!/usr/bin/env python3
"""Rebuild animation strips from the source videos WITHOUT clipping any part of the figure.

Why: the first pipeline pasted every frame onto a fixed 1024px working canvas anchored on the torso;
the figure (with its shadow, ~840px tall) hung past the bottom of that canvas, cutting toes, and tall
or wide props (spear tips, bows, shovels, banners) near the edges. Here the canvas is sized from the
sprites of the chosen frames, with a small margin, so nothing can be cut.

Also uses ONE fixed scale (SCALE x the 960px video frame) for every clip, so units keep their true
relative sizes (a horse is bigger than a peasant) instead of every clip being stretched to 160px.

For each existing clip JSON (assets/anim/<unit>_<walk|attack>_<front|back>.json) it
  1. finds the source video that matches the existing strip (the loop frames are in `source_frames`),
  2. cancels zoom (rigid upper-body feature tracking; not for groups with wheels/animals),
  3. anchors on the low-pass torso position (keeps the natural bob),
  4. writes the new strip + JSON (same fps, same frames), and prints how many pixels were being cut.

Run with the art venv:  art-src/.venv/bin/python tools/art/rebuild_clips.py [clip_name ...]
"""
import glob, json, os, sys
from concurrent.futures import ProcessPoolExecutor
import cv2
import numpy as np
from PIL import Image
sys.path.insert(0, "tools/art")
import build_props as bp  # noqa: E402

SCALE = 0.2          # output px per video px (960px video frame -> 192px); same for every clip
MARGIN = 3
GROUPS = {"merchant", "settlers", "refugees"}   # several rigid bodies: no zoom tracking
DIR = "client/android-game/assets/anim"


def read_frames(path):
    cap = cv2.VideoCapture(path)
    out = []
    while True:
        ok, bgr = cap.read()
        if not ok:
            break
        out.append(Image.fromarray(cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)))
    return out


def smooth(x, k):
    pad = k // 2
    xp = np.pad(x, ((pad, pad),) + ((0, 0),) * (x.ndim - 1), mode="edge")
    return np.stack([xp[i : i + k].mean(axis=0) for i in range(len(x))])


def analyse(frames, zoom_on):
    """Per-frame torso centre (full-frame coords) and zoom (scale of the rigid upper body vs frame 0)."""
    orb = cv2.ORB_create(1500)
    bf = cv2.BFMatcher(cv2.NORM_HAMMING, crossCheck=True)
    cents, zooms = [], []
    ref = None
    for img in frames:
        rgb = np.asarray(img)
        fg = ~bp.is_background(rgb)
        ys, xs = np.where(fg)
        top, bottom = ys.min(), ys.max()
        upper = fg.copy()
        upper[top + int((bottom - top) * 0.55):, :] = False
        uy, ux = np.where(upper)
        cents.append((float(np.median(ux)), float(np.median(uy))))
        z = 1.0
        if zoom_on:
            gray = cv2.cvtColor(rgb, cv2.COLOR_RGB2GRAY)
            kp, d = orb.detectAndCompute(gray, (upper * 255).astype(np.uint8))
            if ref is None:
                ref = (kp, d)
            elif d is not None and ref[1] is not None and len(kp) > 12:
                m = bf.match(d, ref[1])
                if len(m) > 12:
                    src = np.float32([kp[x.queryIdx].pt for x in m]); dst = np.float32([ref[0][x.trainIdx].pt for x in m])
                    M, _ = cv2.estimateAffinePartial2D(src, dst, method=cv2.RANSAC, ransacReprojThreshold=3.0)
                    if M is not None:
                        z = float(np.sqrt(abs(np.linalg.det(M[:, :2]))))
        zooms.append(z)
    cents = np.array(cents)
    zooms = np.array(zooms)
    # z is the factor that maps a frame onto frame 0, so multiply the scale by it to cancel zoom
    zooms = smooth(zooms[:, None], 9)[:, 0] if zoom_on else zooms
    anchor = smooth(cents, 39)
    return anchor, zooms


def build(frames, idx, anchor, zoom):
    """RGBA frames on one shared, unclipped canvas. Returns (list of PIL frames, feet_y)."""
    placed = []
    for t in idx:
        spr = bp.key(frames[t])
        k = SCALE * zoom[t]
        w, h = max(1, round(spr.width * k)), max(1, round(spr.height * k))
        small = spr.resize((w, h), Image.LANCZOS)
        ax, ay = anchor[t] * k            # anchor in scaled coords
        placed.append((small, -ax, -ay))  # sprite top-left relative to the anchor
    # union box over the chosen frames, from the VISIBLE pixels only
    x0 = y0 = 10 ** 9
    x1 = y1 = -10 ** 9
    for small, ox, oy in placed:
        b = small.getchannel("A").point(lambda v: 255 if v > 12 else 0).getbbox()
        if not b:
            continue
        x0, y0 = min(x0, ox + b[0]), min(y0, oy + b[1])
        x1, y1 = max(x1, ox + b[2]), max(y1, oy + b[3])
    x0, y0 = int(np.floor(x0)) - MARGIN, int(np.floor(y0)) - MARGIN
    x1, y1 = int(np.ceil(x1)) + MARGIN, int(np.ceil(y1)) + MARGIN
    W, H = x1 - x0, y1 - y0
    out, feet = [], 0
    for small, ox, oy in placed:
        canvas = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        canvas.alpha_composite(small, (round(ox - x0), round(oy - y0))) if False else canvas.paste(small, (round(ox - x0), round(oy - y0)), small)
        out.append(canvas)
        a = np.asarray(canvas.getchannel("A")) > 200
        rgb = np.asarray(canvas.convert("RGB")).sum(axis=2) > 30
        rows = np.where((a & rgb).any(axis=1))[0]
        if len(rows):
            feet = max(feet, int(rows[-1]))
    return out, feet


def sil(img, n=48):
    a = img.getchannel("A").point(lambda v: 255 if v > 40 else 0)
    b = a.getbbox()
    return np.asarray(a.crop(b).resize((n, n), Image.NEAREST)) > 0 if b else np.zeros((n, n), bool)


# Which source take each shipped clip uses (from the per-unit selection reports). Takes of one prompt
# look alike, so this cannot be inferred from the pictures.
KEPT = {
    "spearman_walk_back": "spear_back_1", "spearman_walk_front": "spear_front_f2",
    "archer_walk_back": "archer_back_1", "archer_walk_front": "archer_front_1",
    "cavalry_walk_back": "cavalry_back_1", "cavalry_walk_front": "cavalry_front_1",
    "scout_walk_back": "scout_back_1", "scout_walk_front": "scout_front_1",
    "worker_walk_back": "worker_back_1", "worker_walk_front": "worker_front_2",
    "commander_walk_back": "commander_back_2", "commander_walk_front": "commander_front_2",
    "merchant_walk_back": "merchant_back_1", "merchant_walk_front": "merchant_front_1",
    "refugees_walk_back": "refugees_back_3", "refugees_walk_front": "refugees_front_1",
    "settlers_walk_back": "settlers_back_2", "settlers_walk_front": "settlers_front_1",
    "spearman_attack_front": "spearman_atk_front_2", "spearman_attack_back": "spearman_atk_back_2",
    "archer_attack_front": "archer_atk_front_1", "archer_attack_back": "archer_atk_back_2",
    "commander_attack_front": "commander_atk_front_2", "commander_attack_back": "commander_atk_back_2",
    "cavalry_attack_front": "cavalry_atk_front_1", "cavalry_attack_back": "cavalry_atk_back_2",
    "scout_attack_front": "scout_atk_front_2", "scout_attack_back": "scout_atk_back_1",
}


def candidates(unit, kind, facing):
    return [f"art-src/anim/{KEPT[f'{unit}_{kind}_{facing}']}.mp4"]


def process(name):
    unit, kind, facing = name.split("_")
    meta = json.load(open(f"{DIR}/{name}.json"))
    old = Image.open(f"{DIR}/{name}.webp")
    ow, oh = meta["frame_w"], meta["frame_h"]
    idx = meta["source_frames"]
    old_frames = [old.crop((i * ow, 0, (i + 1) * ow, oh)) for i in range(meta["frames"])]
    best = None
    for mp4 in candidates(unit, kind, facing):
        frames = read_frames(mp4)
        if len(frames) <= max(idx):
            continue
        anchor, zoom = analyse(frames, unit not in GROUPS)
        new, feet = build(frames, idx, anchor, zoom)
        score = np.mean([(sil(a) & sil(b)).sum() / max((sil(a) | sil(b)).sum(), 1)
                         for a, b in zip(old_frames[::3], new[::3])])
        if best is None or score > best[0]:
            best = (score, mp4, new, feet)
    if best is None:
        return f"{name}: NO MATCHING VIDEO"
    score, mp4, new, feet = best
    W, H = new[0].size
    strip = Image.new("RGBA", (W * len(new), H), (0, 0, 0, 0))
    for i, f in enumerate(new):
        strip.paste(f, (i * W, 0))
    strip.save(f"{DIR}/{name}.webp", "WEBP", quality=84, method=6)
    meta.update({"frame_w": W, "frame_h": H, "anchor": [W // 2, feet], "scale": SCALE})
    json.dump(meta, open(f"{DIR}/{name}.json", "w"), indent=1)
    # how much was cut before? old frame (scaled to the old px) vs new: the old figure's visible height
    return (f"{name:24s} take {os.path.basename(mp4):26s} match {score:.2f}  old {ow}x{oh} -> new {W}x{H}  "
            f"({os.path.getsize(f'{DIR}/{name}.webp') / 1024:.0f} KB)")


if __name__ == "__main__":
    names = sys.argv[1:] or sorted(os.path.basename(p)[:-5] for p in glob.glob(f"{DIR}/*_walk_*.json") + glob.glob(f"{DIR}/*_attack_*.json"))
    with ProcessPoolExecutor(max_workers=4) as pool:
        for line in pool.map(process, names):
            print(line, flush=True)
