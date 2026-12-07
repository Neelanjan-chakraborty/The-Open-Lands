"""Make a thin outline strip for every worker clip: the silhouette grown by two pixels minus the silhouette itself
(white, alpha only). The client draws it above everything in the player's gold when a builder is selected, so the
builder can be found when it stands behind a tree, a rock or a building.

    art-src/.venv/bin/python tools/art/build_worker_outlines.py
"""
import glob
import os

import cv2
import numpy as np
from PIL import Image

ANIM = os.path.join(os.path.dirname(__file__), "..", "..", "client", "android-game", "assets", "anim")


def main():
    kernel = cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (5, 5))
    count = 0
    for path in sorted(glob.glob(os.path.join(ANIM, "worker_*_front.webp")) + glob.glob(os.path.join(ANIM, "worker_*_back.webp"))):
        im = np.asarray(Image.open(path).convert("RGBA"))
        alpha = im[..., 3]
        solid = (alpha > 40).astype(np.uint8) * 255
        grown = cv2.dilate(solid, kernel, iterations=1)
        ring = cv2.subtract(grown, solid)
        ring = cv2.GaussianBlur(ring, (3, 3), 0)
        out = np.zeros_like(im)
        out[..., :3] = 255
        out[..., 3] = ring
        dest = path.replace(".webp", "_outline.webp")
        Image.fromarray(out, "RGBA").save(dest, lossless=True, quality=100, method=6)
        count += 1
    print(f"{count} outline strips")


if __name__ == "__main__":
    main()
