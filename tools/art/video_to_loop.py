#!/usr/bin/env python3
"""Walk video (character walking in place on flat magenta) -> a seamless sprite loop.

NOTE: use this tool to ANALYSE a take (stride, zoom, loop closure, picking the loop start). Its own strip
output pastes onto a fixed working canvas and CLIPS toes/heads/props. Build the shipped strip with
tools/art/rebuild_clips.py (unclipped, one shared scale), which reads the `source_frames` from the JSON.


  1. read every frame, key the magenta (same keyer as the sprite sheets)
  2. measure scale / position drift per frame
  3. find the gait period (the loop length) by self-similarity of the legs
  4. normalise every frame to one size and one foot point
  5. pick the loop start where the pose best matches one period later (clean wrap)
  6. resample the loop to N frames, write the strip + a diagnostics report

Run with the art venv:
  art-src/.venv/bin/python tools/art/video_to_loop.py <video.mp4> <out_name> [frames=8] [height=160] [--min-stride N] [--no-zoom] [--period legs|whole-body]

  --min-stride N   shortest gait period (frames) to consider. Wheeled units (carts, wagons) otherwise
                   lock onto the wheel rotation (~12-24 frames) instead of the walking stride; use ~30.
  --no-zoom        skip the rigid-body zoom tracking. Use for groups (donkey + cart + people), where the
                   "one rigid character" assumption fails and reports a false zoom.
  --period whole-body
                   find the loop length from the whole silhouette instead of the legs. Use for attacks and
                   other actions done standing still (legs stay planted; the strike is arms + weapon). Also
                   reports the strike amplitude so a take with no clear strike is easy to spot.
"""
import json, os, sys
import cv2
import numpy as np
from PIL import Image
sys.path.insert(0, "tools/art")
from build_props import cut  # noqa: E402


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


def solid(sprite):
    a = np.asarray(sprite.getchannel("A")) > 200
    return a & (np.asarray(sprite.convert("RGB")).sum(axis=2) > 30)


def body_metrics(sprite):
    m = solid(sprite)
    ys, xs = np.where(m)
    # exclude the thin spear: use rows where the object is wide, for head-top
    widths = m.sum(axis=1)
    wide = np.where(widths > 0.35 * widths.max())[0]
    return {"top": wide.min(), "bottom": ys.max(), "area": int(m.sum()), "cx": float(np.median(xs))}


def upper_body_similarity(frames_rgb, sprites):
    """Per-frame (scale, dx, dy) of the rigid upper body relative to frame 0, from ORB feature
    matches inside the torso/head/shield region (above the knees), so leg motion cannot fake a zoom."""
    orb = cv2.ORB_create(1500)
    bf = cv2.BFMatcher(cv2.NORM_HAMMING, crossCheck=True)

    def feats(img, spr):
        m = solid(spr)
        ys, xs = np.where(m)
        top, bottom = ys.min(), ys.max()
        region = np.zeros(m.shape, np.uint8)
        region[top : top + int((bottom - top) * 0.55), :] = 255   # head + torso + shield
        region &= (m * 255).astype(np.uint8)
        gray = cv2.cvtColor(np.asarray(img.convert("RGB")), cv2.COLOR_RGB2GRAY)
        return orb.detectAndCompute(gray, region)

    ref_k, ref_d = feats(frames_rgb[0], sprites[0])
    out = []
    for img, spr in zip(frames_rgb, sprites):
        k, d = feats(img, spr)
        s_, dx, dy = 1.0, 0.0, 0.0
        if d is not None and ref_d is not None and len(k) > 12:
            matches = bf.match(d, ref_d)
            if len(matches) > 12:
                src = np.float32([k[m.queryIdx].pt for m in matches])
                dst = np.float32([ref_k[m.trainIdx].pt for m in matches])
                M, _ = cv2.estimateAffinePartial2D(src, dst, method=cv2.RANSAC, ransacReprojThreshold=3.0)
                if M is not None:
                    s_ = float(np.sqrt(abs(np.linalg.det(M[:, :2]))))
        out.append(s_)
    return np.array(out)


def smooth(x, k=9):
    """Moving-median then moving-average: removes single-frame spikes, keeps slow drift."""
    pad = k // 2
    xp = np.pad(x, pad, mode="edge")
    med = np.array([np.median(xp[i : i + k]) for i in range(len(x))])
    mp = np.pad(med, pad, mode="edge")
    return np.array([mp[i : i + k].mean() for i in range(len(x))])


def _flag(name, default=None):
    if name in sys.argv:
        i = sys.argv.index(name)
        val = sys.argv[i + 1] if default is not None else True
        del sys.argv[i : i + (2 if default is not None else 1)]
        return type(default)(val) if default is not None else True
    return default if default is not None else False


if __name__ == "__main__":
    MIN_STRIDE = _flag("--min-stride", 0)
    NO_ZOOM = _flag("--no-zoom")
    PERIOD = _flag("--period", "legs")
    if PERIOD not in ("legs", "whole-body"):
        sys.exit("--period must be legs or whole-body")
    video, name = sys.argv[1], sys.argv[2]
    n_out = int(sys.argv[3]) if len(sys.argv) > 3 else 8
    height = int(sys.argv[4]) if len(sys.argv) > 4 else 160
    frames, fps = read_frames(video)
    sprites = [cut(f) for f in frames]
    met = [body_metrics(s) for s in sprites]
    body_h = np.array([m["bottom"] - m["top"] for m in met], float)
    area = np.array([m["area"] for m in met], float)
    print(f"frames {len(frames)} @ {fps:.0f}fps")
    print(f"(raw) body height   first {body_h[:6].mean():.0f}px  last {body_h[-6:].mean():.0f}px  drift {100 * (body_h[-6:].mean() / body_h[:6].mean() - 1):+.1f}%  (max-min {100 * (body_h.max() - body_h.min()) / body_h.mean():.1f}%)")
    print(f"mask area     first {area[:6].mean():.0f}  last {area[-6:].mean():.0f}  drift {100 * (area[-6:].mean() / area[:6].mean() - 1):+.1f}%")

    # 4. normalise: undo the video's zoom (tracked on the rigid upper body), then align feet
    zoom_raw = upper_body_similarity(frames, sprites)          # >1 means the character grew vs frame 0
    zoom = np.ones_like(zoom_raw) if NO_ZOOM else smooth(zoom_raw)
    print(f"zoom (rigid upper body)  raw: min {zoom_raw.min():.3f} max {zoom_raw.max():.3f}   "
          f"drift first->last {100 * (zoom[-6:].mean() / zoom[:6].mean() - 1):+.1f}%   spread {100 * (zoom.max() - zoom.min()):.1f}%")
    S = 512  # canvas is 2S x 2S, larger than any 960px video frame
    # 4a. cancel the zoom
    scaled = []
    for s, z in zip(sprites, zoom):
        k = 1.0 / z
        scaled.append(s.resize((max(1, round(s.width * k)), max(1, round(s.height * k))), Image.LANCZOS))
    # 4b. anchor on the torso, low-pass filtered: removes slow drift of the figure in the frame
    # but keeps the natural up/down body bob (aligning on the lowest foot would bob the whole
    # body every time the feet swap).
    cent = []
    for s in scaled:
        m = solid(s)
        ys, xs = np.where(m)
        top, bottom = ys.min(), ys.max()
        upper = m.copy()
        upper[top + int((bottom - top) * 0.55):, :] = False
        uy, ux = np.where(upper)
        cent.append((float(np.median(ux)), float(np.median(uy))))
    cent = np.array(cent)
    win = 38  # about one stride at 24 fps
    anchor = np.stack([smooth(cent[:, 0], win | 1), smooth(cent[:, 1], win | 1)], axis=1)
    norm = []
    for s, (ax, ay) in zip(scaled, anchor):
        canvas = Image.new("RGBA", (S * 2, S * 2), (0, 0, 0, 0))
        canvas.paste(s, (round(S - ax), round(S - ay)), s)
        norm.append(canvas)
    jit = np.hypot(*(cent - anchor).T)
    print(f"torso wobble about its smoothed path (bob + sway): mean {jit.mean():.1f}px, max {jit.max():.1f}px (character is ~{np.median(body_h):.0f}px tall)")
    arr = np.stack([np.asarray(f.getchannel("A")).astype(np.float32) / 255 for f in norm])
    if PERIOD == "whole-body":
        legs = arr  # the whole silhouette: an attack is arms + weapon, the legs stay planted
    else:
        legs = arr[:, int(arr.shape[1] * 0.70):, :]  # lower body only

    # 3. gait period: smallest-error shift in a plausible range (0.5s .. 2.5s)
    lo, hi = max(int(0.5 * fps), MIN_STRIDE), int(2.5 * fps)
    best = []
    for p in range(lo, min(hi, len(norm) - 8)):
        err = np.mean([np.abs(legs[i] - legs[i + p]).mean() for i in range(0, len(norm) - p)])
        best.append((err, p))
    err_p, period = min(best)
    base = np.mean([np.abs(legs[i] - legs[i + 1]).mean() for i in range(len(norm) - 1)])
    print(f"gait period {period} frames = {period / fps:.2f}s  (self-similarity error {err_p:.4f}; adjacent-frame error {base:.4f})")

    # 5. loop start where frame s best matches s+period
    starts = range(0, len(norm) - period)
    errs = [np.abs(arr[s] - arr[s + period]).mean() for s in starts]
    s0 = int(np.argmin(errs))
    print(f"loop start frame {s0}, wrap error {errs[s0]:.4f} (median over starts {np.median(errs):.4f})")

    # 6. resample the loop
    if PERIOD == "whole-body":
        ref = arr[s0]
        amp = [float(np.abs(arr[s0 + k] - ref).mean()) for k in range(period)]
        print(f"strike amplitude (silhouette change vs loop start): peak {max(amp):.4f} at {int(np.argmax(amp))}/{period} frames; "
              f"typical adjacent-frame step {base:.4f}")
    idx = [s0 + round(i * period / n_out) for i in range(n_out)]
    loop = [norm[i] for i in idx]
    box = None
    for f in loop:
        b = f.getchannel("A").point(lambda v: 255 if v > 20 else 0).getbbox()
        box = b if box is None else (min(box[0], b[0]), min(box[1], b[1]), max(box[2], b[2]), max(box[3], b[3]))
    loop = [f.crop(box) for f in loop]
    scale = height / loop[0].height
    w, h = round(loop[0].width * scale), height
    loop = [f.resize((w, h), Image.LANCZOS) for f in loop]
    strip = Image.new("RGBA", (w * n_out, h), (0, 0, 0, 0))
    for i, f in enumerate(loop):
        strip.paste(f, (i * w, 0))
    os.makedirs("client/android-game/assets/anim", exist_ok=True)
    out = f"client/android-game/assets/anim/{name}.webp"
    strip.save(out, "WEBP", quality=84, method=6)
    fps_out = round(n_out / (period / fps))
    json.dump({"frames": n_out, "frame_w": w, "frame_h": h, "fps": fps_out, "anchor": [w // 2, h - round(24 * scale * 0.5)],
               "loop": True, "source_frames": [int(i) for i in idx]}, open(out.replace(".webp", ".json"), "w"), indent=1)
    # looping GIF preview over a flat colour, plus a contact sheet of the chosen frames
    bg = Image.new("RGBA", loop[0].size, (110, 140, 90, 255))
    gif = [Image.alpha_composite(bg, f).convert("P", palette=Image.ADAPTIVE) for f in loop]
    gif[0].save(f"art-src/anim/{name}.gif", save_all=True, append_images=gif[1:], duration=int(1000 / max(fps_out, 1)), loop=0)
    print(f"{name}: {n_out} frames of {w}x{h} at {fps_out} fps, {os.path.getsize(out) / 1024:.1f} KB; source frames {idx}")
