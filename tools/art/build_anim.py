#!/usr/bin/env python3
"""Animation strip -> stabilised, game-sized frame strip + manifest.

  art-src/anim/<name>.png  (N frames in a row on magenta)
    -> key, align every frame to one ground point (feet, bottom-centre), common canvas
    -> scale so the tallest frame is HEIGHT px, WebP strip with alpha
    -> client/android-game/assets/anim/<out>.webp + <out>.json

Usage: python3 tools/art/build_anim.py <strip.png> <out_name> [frames=6] [height=160] [fps=8]
"""
import json, os, sys
import numpy as np
from PIL import Image
sys.path.insert(0, "tools/art")
from analyze_anim import frames_of, solid, stabilise  # noqa: E402

if __name__ == "__main__":
    src, name = sys.argv[1], sys.argv[2]
    n = int(sys.argv[3]) if len(sys.argv) > 3 else 6
    height = int(sys.argv[4]) if len(sys.argv) > 4 else 160
    fps = int(sys.argv[5]) if len(sys.argv) > 5 else 8
    sprites = frames_of(src, n)
    canvas = (max(s.width for s in sprites) + 40, max(s.height for s in sprites) + 40)
    frames = stabilise(sprites, canvas)
    # crop every frame to the union bounding box so nothing jitters
    box = None
    for f in frames:
        b = f.getchannel("A").point(lambda v: 255 if v > 20 else 0).getbbox()
        box = b if box is None else (min(box[0], b[0]), min(box[1], b[1]), max(box[2], b[2]), max(box[3], b[3]))
    frames = [f.crop(box) for f in frames]
    scale = height / frames[0].height
    w, h = round(frames[0].width * scale), height
    frames = [f.resize((w, h), Image.LANCZOS) for f in frames]
    strip = Image.new("RGBA", (w * n, h), (0, 0, 0, 0))
    for i, f in enumerate(frames):
        strip.paste(f, (i * w, 0))
    os.makedirs("client/android-game/assets/anim", exist_ok=True)
    out = f"client/android-game/assets/anim/{name}.webp"
    strip.save(out, "WEBP", quality=84, method=6)
    # anchor = feet: bottom-centre of the frame, a few px above the bottom edge
    anchor_y = h - round(12 * scale)
    json.dump({"frames": n, "frame_w": w, "frame_h": h, "fps": fps, "anchor": [w // 2, anchor_y],
               "loop": True}, open(f"client/android-game/assets/anim/{name}.json", "w"), indent=1)
    print(f"{name}: {n} frames of {w}x{h}, {os.path.getsize(out) / 1024:.1f} KB")
