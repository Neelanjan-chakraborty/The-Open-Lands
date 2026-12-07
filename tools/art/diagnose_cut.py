#!/usr/bin/env python3
"""Where does the keyer lose parts of a character? For a video frame it shows: the raw frame, the
keyed sprite over green, and the pixels that are NOT magenta in the raw frame but are missing
(alpha < 60) from the keyed sprite, painted red, plus whether the figure touches the video frame edge.

Usage: art-src/.venv/bin/python tools/art/diagnose_cut.py <out.png> <video.mp4>[:frame] ...
"""
import sys
import cv2
import numpy as np
from PIL import Image
sys.path.insert(0, "tools/art")
import build_props as bp  # noqa: E402


def frame(path, i):
    cap = cv2.VideoCapture(path)
    cap.set(cv2.CAP_PROP_POS_FRAMES, i)
    ok, bgr = cap.read()
    return Image.fromarray(cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB)) if ok else None


if __name__ == "__main__":
    out, specs = sys.argv[1], sys.argv[2:]
    tiles = []
    for spec in specs:
        path, _, idx = spec.partition(":")
        img = frame(path, int(idx or 60))
        rgb = np.asarray(img)
        bg = bp.is_background(rgb)
        fg = ~bg
        spr = bp.key(img)                           # full-frame RGBA, nothing cropped
        alpha = np.asarray(spr.getchannel("A"))
        lost = fg & (alpha < 60)
        edge = {k: bool(v) for k, v in zip("TBLR", [fg[0].any(), fg[-1].any(), fg[:, 0].any(), fg[:, -1].any()])}
        print(f"{spec}: fg px {int(fg.sum())}, lost by keyer {int(lost.sum())} ({100 * lost.sum() / max(fg.sum(), 1):.2f}%), "
              f"figure touches video edge {edge}")
        green = Image.new("RGB", img.size, (110, 140, 90))
        green.paste(spr, (0, 0), spr)
        red = np.asarray(img).copy()
        red[lost] = (255, 0, 0)
        for im in (img, green, Image.fromarray(red)):
            tiles.append(im.resize((320, 320)))
    sheet = Image.new("RGB", (960, 320 * len(specs)))
    for i, t in enumerate(tiles):
        sheet.paste(t, ((i % 3) * 320, (i // 3) * 320))
    sheet.save(out)
