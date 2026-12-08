"""Store art from the Magnific sources in art-src/store/src: the game icon and the feature graphic in three versions
each (light, dark, transparent), written to art-src/store/out.

    art-src/.venv/bin/python tools/art/build_store.py
"""
import os

from PIL import Image

ROOT = os.path.join(os.path.dirname(__file__), "..", "..")
SRC = os.path.join(ROOT, "art-src", "store", "src")
OUT = os.path.join(ROOT, "art-src", "store", "out")
LOGO = os.path.join(ROOT, "client", "android-game", "assets", "ui", "logo.webp")


def load(name):
    return Image.open(os.path.join(SRC, name)).convert("RGBA")


def save(im, name, flat=False):
    path = os.path.join(OUT, name)
    (im.convert("RGB") if flat else im).save(path, optimize=True)
    print(name, im.size, os.path.getsize(path) // 1024, "KB")


def fit_cover(im, w, h, focus=0.5):
    s = max(w / im.width, h / im.height)
    im = im.resize((round(im.width * s), round(im.height * s)), Image.LANCZOS)
    top = int((im.height - h) * focus)
    left = (im.width - w) // 2
    return im.crop((left, top, left + w, top + h))


def emblem():
    """The town-hall island cut out, trimmed and centred with room around it."""
    e = load("icon_island_alpha.png")
    e = e.crop(e.getbbox())
    return e


def main():
    os.makedirs(OUT, exist_ok=True)
    # icons, 512x512
    for name, src in (("icon-light.png", "icon_day.png"), ("icon-dark.png", "icon_night.png")):
        save(load(src).resize((512, 512), Image.LANCZOS), name, flat=True)
    e = emblem()
    s = 440 / max(e.size)
    e = e.resize((round(e.width * s), round(e.height * s)), Image.LANCZOS)
    canvas = Image.new("RGBA", (512, 512), (0, 0, 0, 0))
    canvas.alpha_composite(e, ((512 - e.width) // 2, (512 - e.height) // 2))
    save(canvas, "icon-alpha.png")
    # adaptive icon layers (Android): foreground in the 66% safe zone of 432x432 plus a flat background
    fg = Image.new("RGBA", (432, 432), (0, 0, 0, 0))
    s2 = 280 / max(e.size)
    e2 = e.resize((round(e.width * s2), round(e.height * s2)), Image.LANCZOS)
    fg.alpha_composite(e2, ((432 - e2.width) // 2, (432 - e2.height) // 2))
    save(fg, "icon-adaptive-foreground.png")
    # feature graphics, 1024x500
    logo = Image.open(LOGO).convert("RGBA")
    lw = 500
    logo = logo.resize((lw, round(lw * logo.height / logo.width)), Image.LANCZOS)
    for name, src in (("feature-light.png", "feature_day.png"), ("feature-dark.png", "feature_night.png")):
        bg = fit_cover(load(src), 1024, 500, focus=0.55)
        bg.alpha_composite(logo, ((1024 - lw) // 2, 26))
        save(bg, name, flat=True)
    # transparent: the title banner above the emblem
    t = Image.new("RGBA", (1024, 500), (0, 0, 0, 0))
    t.alpha_composite(logo, ((1024 - lw) // 2, 14))
    h = 330
    e3 = e.resize((round(e.width * h / e.height), h), Image.LANCZOS)
    t.alpha_composite(e3, ((1024 - e3.width) // 2, 500 - h - 8))
    save(t, "feature-alpha.png")


if __name__ == "__main__":
    main()
