#!/usr/bin/env python3
"""How consistent is an AI-generated animation strip? Splits N equal cells, keys the
magenta, and reports per-frame size, colour and ground-line drift, how much the legs
actually move, and whether the last frame leads smoothly back to the first.

Usage: python3 tools/art/analyze_anim.py <strip.png> [frames=6] [--gif out.gif]
"""
import sys
import numpy as np
from PIL import Image
sys.path.insert(0, "tools/art")
from build_props import cut, object_bottom  # noqa: E402


def frames_of(path, n):
    im = Image.open(path)
    cw = im.width // n
    return [cut(im.crop((i * cw, 0, (i + 1) * cw, im.height))) for i in range(n)]


def solid(sprite):
    a = np.asarray(sprite.getchannel("A")) > 200
    rgb = np.asarray(sprite.convert("RGB")).sum(axis=2) > 30
    return a & rgb


def stabilise(sprites, size):
    """Place every frame on a common canvas, feet (bottom-centre of the solid mask) aligned."""
    W, H = size
    out = []
    for s in sprites:
        m = solid(s)
        ys, xs = np.where(m)
        bottom, cx = ys.max(), int(np.median(xs))
        canvas = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        canvas.paste(s, (W // 2 - cx, H - 12 - bottom), s)
        out.append(canvas)
    return out


if __name__ == "__main__":
    path = sys.argv[1]
    n = int(sys.argv[2]) if len(sys.argv) > 2 and sys.argv[2].isdigit() else 6
    sprites = frames_of(path, n)
    print(f"{path}")
    hs, ws, cols, bots = [], [], [], []
    for i, s in enumerate(sprites):
        m = solid(s)
        ys, xs = np.where(m)
        hs.append(ys.max() - ys.min()); ws.append(xs.max() - xs.min())
        rgb = np.asarray(s.convert("RGB")).astype(float)[m]
        cols.append(rgb.mean(axis=0))
        bots.append(s.height - 1 - ys.max())
    hs, ws, cols = np.array(hs), np.array(ws), np.array(cols)
    print(f"  object height   mean {hs.mean():.0f}px  spread {100 * (hs.max() - hs.min()) / hs.mean():.1f}%")
    print(f"  object width    mean {ws.mean():.0f}px  spread {100 * (ws.max() - ws.min()) / ws.mean():.1f}%")
    drift = np.abs(cols - cols.mean(axis=0)).max()
    print(f"  mean colour drift (max channel) {drift:.1f}/255")
    st = stabilise(sprites, (max(s.width for s in sprites) + 40, max(s.height for s in sprites) + 40))
    arr = [np.asarray(f.convert("RGB")).astype(float) for f in st]
    # compare lower body (legs) only
    h = arr[0].shape[0]
    legs = [a[int(h * 0.62):] for a in arr]
    step = [np.abs(legs[i] - legs[(i + 1) % n]).mean() for i in range(n)]
    print("  leg change frame->next (last wraps to first): " + " ".join(f"{v:.1f}" for v in step))
    print(f"  loop closure (last->first) vs typical step: {step[-1]:.1f} vs {np.mean(step[:-1]):.1f}")
    print(f"  distinct leg poses (steps > 1.5): {sum(v > 1.5 for v in step)} of {n}")
    if "--gif" in sys.argv:
        out = sys.argv[sys.argv.index("--gif") + 1]
        bg = Image.new("RGBA", st[0].size, (110, 140, 90, 255))
        gif = [Image.alpha_composite(bg, f).convert("P", palette=Image.ADAPTIVE) for f in st]
        gif[0].save(out, save_all=True, append_images=gif[1:], duration=120, loop=0)
        print(f"  wrote {out}")
