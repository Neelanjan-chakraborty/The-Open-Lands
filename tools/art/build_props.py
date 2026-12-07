#!/usr/bin/env python3
"""Sprite sheets on magenta -> transparent sprites packed into one atlas per sheet.

  art-src/props/<sheet>.png   (4x3 grid of sprites on flat #FF00FF)
    -> key the magenta out (soft contact shadows kept as translucent black)
    -> trim, scale so the largest sprite is MAX px, pack a uniform grid atlas
    -> client/android-game/assets/props/<sheet>.webp + <sheet>.json
       (per sprite: x, y, w, h and the anchor = bottom-centre of the object)

Usage: python3 tools/art/build_props.py [max_px=192]
"""
import json, os, sys
import numpy as np
from scipy import ndimage
from PIL import Image, ImageFilter

MAX = int(sys.argv[1]) if len(sys.argv) > 1 and sys.argv[1].isdigit() else 192
SRC, DST = "art-src/props", "client/android-game/assets/props"
COLS, ROWS, PAD = 4, 3, 2
# Largest sprite edge per sheet (px); buildings fill a hex, units are small on it.
SHEET_MAX = {"buildings": 256, "buildings2": 256, "units": 144, "icons_economy": 96,
             "icons_military": 96, "icons_ui": 96, "animals": 128}

NAMES = {
    "trees": ["oak", "broadleaf", "birch", "willow", "pine", "snow_pine", "maple_autumn", "dead_tree",
              "palm", "sapling", "cypress", "apple_tree"],
    "rocks": ["pebbles", "mossy_boulder", "granite_boulder", "standing_stone", "slab", "sandstone",
              "snowy_rock", "rock_pile", "crystal_rock", "ruined_pillar", "iron_ore", "stepping_stones"],
    "plants": ["bush", "flowering_bush", "tall_grass", "wildflowers", "ferns", "reeds", "cactus",
               "desert_shrub", "snowy_shrub", "wheat_sheaf", "mushrooms", "lily_pads"],
    "buildings": ["farm", "lumberyard", "quarry", "market", "house", "storehouse", "outpost", "camp",
                  "village", "town", "castle", "construction"],
    "buildings2": ["farm_l3", "lumberyard_l3", "quarry_l3", "market_l3", "house_l3", "storehouse_l3",
                   "outpost_l3", "burnt_ruin", "farm_damaged", "market_damaged", "storehouse_damaged",
                   "outpost_damaged"],
    "units": ["spearman", "archer", "cavalry", "worker", "farmer", "lumberjack", "miner", "merchant",
              "settlers", "commander", "scout", "refugees"],
    "icons_economy": ["food", "wood", "stone", "gold", "population", "storage", "production", "build",
                      "upgrade", "repair", "time", "trade"],
    "icons_military": ["army", "march", "attack", "defend", "scout", "declare_war", "peace_treaty",
                       "alliance", "siege", "retreat", "recruit", "supply"],
    "icons_ui": ["kingdom", "territory_claim", "province", "chat", "settings", "notifications",
                 "leaderboard", "chronicle", "map", "profile", "home", "close"],
    "animals": ["deer", "wolf", "bear", "boar", "horse", "cow", "sheep", "chicken", "rabbit", "eagle",
                "goat", "camel"],
    "rural": ["fence", "haystack", "cart", "firewood", "barrels_crates", "wooden_bridge", "signpost",
              "campfire", "well", "scarecrow", "market_stall", "stone_road"],
}


def is_background(rgb: np.ndarray) -> np.ndarray:
    """Magenta and its darker shadow shades: red and blue high and alike, green far lower."""
    r, g, b = (rgb[..., i].astype(int) for i in range(3))
    low = np.minimum(r, b)
    return (low > 55) & (np.abs(r - b) < 55) & (g < 0.62 * low)


def key(cell: Image.Image) -> Image.Image:
    rgb = np.asarray(cell.convert("RGB"))
    bg = is_background(rgb)
    r = rgb[..., 0].astype(float)
    shadow = np.where(bg, np.clip((255 - r) / 255 * 1.15 - 0.08, 0, 0.75), 0.0)  # darker magenta = shadow
    # Keep only the sprite that belongs to this cell: drop specks of neighbours
    # (and noise) that are far smaller than the main object.
    labels, count = ndimage.label(~bg, structure=np.ones((3, 3)))
    if count:
        sizes = ndimage.sum(np.ones_like(labels), labels, index=range(1, count + 1))
        edge = np.zeros_like(labels, dtype=bool)
        edge[0, :] = edge[-1, :] = edge[:, 0] = edge[:, -1] = True
        on_edge = set(np.unique(labels[edge])) - {0}
        # Specks are dropped; so are small pieces touching the cell border (a neighbour's spill).
        keep = [i + 1 for i, size in enumerate(sizes)
                if size >= 0.02 * max(sizes) and not (i + 1 in on_edge and size < 0.1 * max(sizes))]
        bg = ~np.isin(labels, keep)
    # Shadows are only wanted next to the kept object.
    near = ndimage.binary_dilation(~bg, iterations=40)
    shadow = np.where(near, shadow, 0.0)
    fg = (~bg).astype(np.uint8) * 255
    fg_img = Image.fromarray(fg).filter(ImageFilter.MinFilter(3)).filter(ImageFilter.GaussianBlur(0.7))
    fg_a = np.asarray(fg_img).astype(float) / 255
    alpha = np.maximum(fg_a, shadow * (1 - fg_a))
    colour = np.where(fg_a[..., None] > 0.02, rgb, 0)  # shadow = black
    out = np.dstack([colour, (alpha * 255).astype(np.uint8)]).astype(np.uint8)
    return Image.fromarray(out, "RGBA")


def cut(cell: Image.Image) -> Image.Image | None:
    """key() then trim to the visible pixels."""
    img = key(cell)
    box = img.getchannel("A").point(lambda v: 255 if v > 20 else 0).getbbox()
    return img.crop(box) if box else None


def object_bottom(sprite: Image.Image) -> int:
    """Lowest row that belongs to the object itself (not its translucent shadow)."""
    a = np.asarray(sprite.getchannel("A")).astype(int)
    rgb = np.asarray(sprite.convert("RGB")).sum(axis=2)
    solid = (a > 200) & (rgb > 30)
    rows = np.where(solid.any(axis=1))[0]
    return int(rows[-1]) if len(rows) else sprite.height - 1


if __name__ == "__main__":
    os.makedirs(DST, exist_ok=True)
    total = 0
    for sheet, names in NAMES.items():
        path = f"{SRC}/{sheet}.png"
        if not os.path.exists(path):
            continue
        im = Image.open(path)
        cw, ch = im.width // COLS, im.height // ROWS
        sprites = []
        for i, name in enumerate(names):
            c, r = i % COLS, i // COLS
            s = cut(im.crop((c * cw, r * ch, (c + 1) * cw, (r + 1) * ch)))
            sprites.append((name, s))
        biggest = max(max(s.size) for _, s in sprites if s)
        scale = SHEET_MAX.get(sheet, MAX) / biggest
        resized = []
        for name, s in sprites:
            w, h = max(1, round(s.width * scale)), max(1, round(s.height * scale))
            resized.append((name, s.resize((w, h), Image.LANCZOS), object_bottom(s) * scale))
        cellw = max(s.width for _, s, _ in resized) + PAD * 2
        cellh = max(s.height for _, s, _ in resized) + PAD * 2
        atlas = Image.new("RGBA", (cellw * COLS, cellh * ROWS), (0, 0, 0, 0))
        meta = {}
        for i, (name, s, bottom) in enumerate(resized):
            x, y = (i % COLS) * cellw + PAD, (i // COLS) * cellh + PAD
            atlas.paste(s, (x, y))
            meta[name] = {"x": x, "y": y, "w": s.width, "h": s.height,
                          "anchor_x": s.width // 2, "anchor_y": round(bottom)}
        out = f"{DST}/{sheet}.webp"
        atlas.save(out, "WEBP", quality=82, method=6)
        json.dump({"cell": [cellw, cellh], "sprites": meta}, open(f"{DST}/{sheet}.json", "w"), indent=1)
        total += os.path.getsize(out)
        print(f"{sheet:7s} atlas {atlas.width}x{atlas.height}  {os.path.getsize(out) / 1024:6.1f} KB")
    print(f"total {total / 1024:.0f} KB")
