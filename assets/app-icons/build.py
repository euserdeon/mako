"""Builds Mako's Liquid Glass app icons.

One recipe (the constants below) and one table (icons.json) make every icon:

    python build.py                  # all icons
    python build.py discord spotify  # only these

Reads source/<slug>.svg (the logo exactly as it was downloaded) and writes
png/<slug>.png (1024 px) and <slug>.icns (16 to 1024 px). Needs Pillow, numpy and
Playwright for Python; it drives a Chromium browser without a window (see BROWSER).

A row of icons.json:
  slug, name   file name and the name shown on the review page
  tile         "#hex"          brand colour; the recipe makes the gradient from it
               ["#top", ...]   the gradient itself, top to bottom
  symbol       "original"      keep the logo's own colours
               "white"         the recipe's white
               "#hex"          one colour, with the recipe's faint gradient
  size         multiplies the automatic size (1 = as the recipe decides)
  dx, dy       moves the symbol, in pixels of the 1024 px picture
  drop / keep  shapes of the SVG to leave out / to keep alone, counted from 0
  crop         [x, y, w, h] in the SVG's units: use only this part
  invert       true: use the holes of the logo instead of its body
  source, url, license   where the logo came from and under what terms
"""
import colorsys, io, json, re, struct, sys, tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
from PIL import Image
from playwright.sync_api import sync_playwright

HERE = Path(__file__).resolve().parent
BROWSER = "C:/Program Files/BraveSoftware/Brave-Browser/Application/brave.exe"

# ---------------------------------------------------------------- the recipe
CANVAS = 1024
TILE = 824              # side of the tile: Apple's grid for macOS icons
SQUIRCLE = 5            # exponent of the superellipse

TILE_LIGHTEN = 0.15     # top of the tile: this much white over the brand colour
TILE_LIGHTEN_WARM = 0.10 # the same for reds and oranges, which turn to salmon with more
TILE_VIVID = 1.30       # and this much more saturated, as white alone makes it grey
TILE_DARKEN = 0.80      # bottom of the tile: the brand colour times this

RIM_LINE = (6, 0.90, 0.45, 0.22)    # line of light: width, strength top / middle / bottom
RIM_GLOW = (26, 0.50, 0.30, 0.06)   # the soft light just inside it
RIM_BLUR = 6
RIM_ON_DARK = 0.55      # the rim is weaker on a near-black tile
HAIRLINE = 0.10         # dark hairline around, so that a white tile ends on a white page
TILE_SHADOWS = ((5, 5, 0.26), (16, 18, 0.28))       # offset, blur, strength

SYMBOL_AREA = 0.575     # symbol: its size over the tile's side, between its area and its longest side
SYMBOL_MAX = 0.70       # and never wider or taller than this
SYMBOL_WHITE = ["#ffffff", "#f1f2f6"]               # "white" in the table, top and bottom
SYMBOL_LIGHTEN = 0.08   # one-colour symbol: white at its top
SYMBOL_DARKEN = 0.95    # and its colour times this at its bottom
SHEEN = (0.07, 0.04)    # symbol in its own colours: white at the top, black at the bottom
BEVEL = (2.4, 0.42)     # thin light all around the symbol: width, strength
BEVEL_TOP = (3.4, 0.50) # extra light on the edges that face up
BEVEL_UNDER = (3.0, 0.13)                           # shade on the edges that face down
SYMBOL_SHADOWS = ((3, 3, 0.22), (11, 10, 0.30))     # offset, blur, strength

# icns types that hold a PNG, and the side of each picture
ICNS = (("icp4", 16), ("icp5", 32), ("ic11", 32), ("ic12", 64), ("ic07", 128),
        ("ic08", 256), ("ic09", 512), ("ic10", 1024))
# ---------------------------------------------------------------------------

SVG = "http://www.w3.org/2000/svg"
SHAPES = {"path", "rect", "circle", "ellipse", "polygon", "polyline", "line", "use", "text", "image"}
ET.register_namespace("", SVG)
ET.register_namespace("xlink", "http://www.w3.org/1999/xlink")


def rgb(h):
    h = h.lstrip("#")
    h = "".join(c * 2 for c in h) if len(h) == 3 else h
    return np.array([int(h[i:i + 2], 16) for i in (0, 2, 4)], float)


def hexa(c):
    return "#" + "".join(f"{int(round(min(255, max(0, v)))):02x}" for v in c)


def luminance(c):
    v = np.asarray(c) / 255
    v = np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)
    return float(v @ [0.2126, 0.7152, 0.0722])


def vivid(c, much):
    """`c` with its colour that much stronger, as light as it was; greys stay grey."""
    c = np.asarray(c, float)
    grey = c @ [0.2126, 0.7152, 0.0722]
    far = c - grey
    # no further than where a channel would be cut, which turns the colour into another
    room = min([(255 - grey) / v if v > 0 else grey / -v for v in far if abs(v) > 0.5] or [1])
    return grey + far * max(1, min(much, room))


def tile_stops(tile):
    if isinstance(tile, list):
        return [hexa(vivid(rgb(c), TILE_VIVID)) for c in tile]
    c = rgb(tile)
    # a light colour turns muddy when darkened as much as a deep one
    dark = TILE_DARKEN + 0.12 * min(1, luminance(c) / 0.6)
    hue, _, _ = colorsys.rgb_to_hsv(*c / 255)
    warm = max(0, 1 - abs((hue * 360 + 180) % 360 - 180 - 10) / 45)     # 1 at red-orange, 0 past yellow and pink
    top = c + (255 - c) * (TILE_LIGHTEN + (TILE_LIGHTEN_WARM - TILE_LIGHTEN) * min(1, warm * 2))
    return [hexa(vivid(top, TILE_VIVID)), hexa(vivid(c * dark, TILE_VIVID))]


def squircle(side, cx=CANVAS / 2, cy=CANVAS / 2, n=SQUIRCLE, points=360):
    t = np.linspace(0, 2 * np.pi, points, endpoint=False)
    f = lambda v: np.sign(v) * np.abs(v) ** (2 / n) * side / 2
    x, y = cx + f(np.cos(t)), cy + f(np.sin(t))
    return "M" + "L".join(f"{a:.2f} {b:.2f}" for a, b in zip(x, y)) + "Z"


UNITS = {"mm": 96 / 25.4, "cm": 96 / 2.54, "in": 96, "pt": 4 / 3, "pc": 16}


def number(v, default):
    """A length of the SVG in pixels."""
    m = re.match(r"\s*([\d.]+)\s*(\w*)", v or "")
    return float(m.group(1)) * UNITS.get(m.group(2), 1) if m and "%" not in v else default


def load_symbol(icon):
    """The logo as (viewBox, opening attributes, inner markup), with drop/keep applied."""
    raw = (HERE / "source" / f"{icon['slug']}.svg").read_text(encoding="utf8", errors="replace")
    # Illustrator writes its namespaces as entities: put the plain values in, once, and drop the rest
    plain = dict(re.findall(r'<!ENTITY\s+(\w+)\s+"([^"&<]{0,200})"\s*>', raw))
    raw = re.sub(r"<!DOCTYPE[^\[>]*(\[.*?\])?\s*>", "", raw, flags=re.S)
    raw = re.sub(r"&(\w+);", lambda m: plain.get(m[1], m[0]), raw)
    root = ET.fromstring(raw.strip())
    box = root.get("viewBox")
    box = [float(v) for v in re.split(r"[\s,]+", box.strip())] if box else \
        [0, 0, number(root.get("width"), 100), number(root.get("height"), 100)]
    keep, drop, count = icon.get("keep"), set(icon.get("drop", ())), [0]

    def walk(e, hidden):
        for c in list(e):
            tag = c.tag.split("}")[-1] if isinstance(c.tag, str) else ""
            inside = hidden or tag in ("defs", "clipPath", "mask", "symbol", "pattern")
            if tag in ("script", "foreignObject"):
                e.remove(c)
                continue
            if tag in SHAPES and not inside:
                i, count[0] = count[0], count[0] + 1
                if i in drop or (keep is not None and i not in keep):
                    e.remove(c)
                    continue
            walk(c, inside)

    walk(root, False)
    if icon.get("crop"):
        box = icon["crop"]
    skip = {"width", "height", "x", "y", "viewBox", "preserveAspectRatio", "id"}
    attrs = " ".join(f'{k}="{v}"' for k, v in root.attrib.items() if k not in skip and "}" not in k)
    inner = "".join(ET.tostring(c, encoding="unicode") for c in root)
    return box, attrs, inner


def nested(sym, box, x, y, w, h):
    _, attrs, inner = sym
    return (f'<svg xmlns:xlink="http://www.w3.org/1999/xlink" {attrs} x="{x:.3f}" y="{y:.3f}" width="{w:.3f}" '
            f'height="{h:.3f}" viewBox="{" ".join(f"{v:.5f}" for v in box)}" preserveAspectRatio="none">{inner}</svg>')


def holes(body, x, y, w, h):
    """Markup that covers what `body` leaves open inside a rectangle."""
    return (f'<mask id="mk-holes" maskUnits="userSpaceOnUse" x="{x}" y="{y}" width="{w}" height="{h}">'
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#fff"/>'
            f'<g style="filter:brightness(0)">{body}</g></mask>'
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" mask="url(#mk-holes)"/>')


class Studio:
    """A browser without a window that turns SVG into pictures."""

    def __enter__(self):
        self.profile = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.pw = sync_playwright().start()
        self.ctx = self.pw.chromium.launch_persistent_context(
            self.profile.name, executable_path=BROWSER, headless=True, offline=True,
            viewport={"width": CANVAS, "height": CANVAS}, device_scale_factor=1)
        self.page = self.ctx.new_page()
        return self

    def __exit__(self, *_):
        self.ctx.close()
        self.pw.stop()
        self.profile.cleanup()

    def picture(self, body):
        self.page.set_content(
            f'<style>html,body{{margin:0;background:transparent}}svg{{display:block}}</style>'
            f'<svg xmlns="{SVG}" width="{CANVAS}" height="{CANVAS}" viewBox="0 0 {CANVAS} {CANVAS}">{body}</svg>')
        return Image.open(io.BytesIO(self.page.screenshot(omit_background=True))).convert("RGBA")


def measure(studio, icon, sym):
    """Where the ink of the logo is, in its own units: box, and how full the box is."""
    bx, by, bw, bh = sym[0]
    k = 1000 / max(bw, bh)
    body = nested(sym, sym[0], 0, 0, bw * k, bh * k)
    if icon.get("invert"):
        body = holes(body, 0, 0, bw * k, bh * k)
    a = np.asarray(studio.picture(body))[..., 3].astype(float) / 255
    rows, cols = np.where(a.max(1) > 0.12)[0], np.where(a.max(0) > 0.12)[0]
    if not len(rows):
        raise ValueError("the logo is empty")
    x0, x1, y0, y1 = cols[0], cols[-1] + 1, rows[0], rows[-1] + 1
    ys, xs = np.mgrid[0:a.shape[0], 0:a.shape[1]] + 0.5
    ink = a.sum()
    centre = ((xs * a).sum() / ink, (ys * a).sum() / ink)
    return {"box": [bx + x0 / k, by + y0 / k, (x1 - x0) / k, (y1 - y0) / k],
            "off": [(centre[0] - (x0 + x1) / 2) / (x1 - x0), (centre[1] - (y0 + y1) / 2) / (y1 - y0)],
            "fill": ink / ((x1 - x0) * (y1 - y0))}


def place(icon, m):
    """Size and place by weight, so that all symbols look equally large and centred."""
    _, _, w, h = m["box"]
    side = TILE * SYMBOL_AREA * icon.get("size", 1)
    k = side / ((w * h) ** 0.25 * max(w, h) ** 0.5) * (0.70 / max(0.45, min(1, m["fill"]))) ** 0.20
    k = min(k, TILE * SYMBOL_MAX * max(1, icon.get("size", 1)) / max(w, h))
    w, h = w * k, h * k
    # half way between the middle of the box and the middle of the ink, within 2.5 % of the tile
    lim = TILE * 0.025
    ox = -max(-lim, min(lim, m["off"][0] * w * 0.5)) + icon.get("dx", 0)
    oy = -max(-lim, min(lim, m["off"][1] * h * 0.5)) + icon.get("dy", 0)
    return CANVAS / 2 - w / 2 + ox, CANVAS / 2 - h / 2 + oy, w, h


def stops(colours, alphas=None):
    n = len(colours) - 1
    return "".join(f'<stop offset="{i / n:.3f}" stop-color="{c}"'
                   + (f' stop-opacity="{alphas[i]:.3f}"' if alphas else "") + "/>" for i, c in enumerate(colours))


def compose(icon, sym, m):
    x, y, w, h = place(icon, m)
    bx, by, bw, bh = m["box"]
    pad = 0.01                              # room for the smooth edge
    body = nested(sym, [bx - bw * pad, by - bh * pad, bw * (1 + 2 * pad), bh * (1 + 2 * pad)],
                  x - w * pad, y - h * pad, w * (1 + 2 * pad), h * (1 + 2 * pad))
    if icon.get("invert"):
        body = holes(body, x, y, w, h)
    tile = tile_stops(icon["tile"])
    top_light = luminance(rgb(tile[0]))
    rim = RIM_ON_DARK + (1 - RIM_ON_DARK) * min(1, top_light / 0.25)
    lo, half = (CANVAS - TILE) / 2, CANVAS / 2
    vertical = lambda a, b: f'gradientUnits="userSpaceOnUse" x1="0" x2="0" y1="{a:.2f}" y2="{b:.2f}"'
    white = ["#fff"] * 3

    def shadow_chain(shadows, source):
        return "".join(f'<feGaussianBlur in="{source}" stdDeviation="{b}"/><feOffset dy="{d}"/>'
                       f'<feComponentTransfer result="s{i}"><feFuncR type="linear" slope="0"/><feFuncG type="linear" slope="0"/>'
                       f'<feFuncB type="linear" slope="0"/><feFuncA type="linear" slope="{s}"/></feComponentTransfer>'
                       for i, (d, b, s) in enumerate(shadows))

    defs = f'''
<path id="mk-tile" d="{squircle(TILE)}"/><clipPath id="mk-clip"><use href="#mk-tile"/></clipPath>
<linearGradient id="mk-fill" {vertical(lo, lo + TILE)}>{stops(tile)}</linearGradient>
<linearGradient id="mk-line" {vertical(lo, lo + TILE)}>{stops(white, [v * rim for v in RIM_LINE[1:]])}</linearGradient>
<linearGradient id="mk-glow" {vertical(lo, lo + TILE)}>{stops(white, [v * rim for v in RIM_GLOW[1:]])}</linearGradient>
<filter id="mk-soft" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="{RIM_BLUR}"/></filter>
<filter id="mk-fine" x="-5%" y="-5%" width="110%" height="110%"><feGaussianBlur stdDeviation="0.6"/></filter>
<filter id="mk-drop" filterUnits="userSpaceOnUse" x="0" y="0" width="{CANVAS}" height="{CANVAS}" color-interpolation-filters="sRGB">
{shadow_chain(TILE_SHADOWS, "SourceAlpha")}<feMerge><feMergeNode in="s1"/><feMergeNode in="s0"/></feMerge></filter>
<filter id="mk-raise" filterUnits="userSpaceOnUse" x="0" y="0" width="{CANVAS}" height="{CANVAS}" color-interpolation-filters="sRGB">
{shadow_chain(SYMBOL_SHADOWS, "SourceAlpha")}
<feMorphology in="SourceAlpha" operator="erode" radius="{BEVEL[0] * .5}"/><feGaussianBlur stdDeviation="{BEVEL[0] * .5}" result="in"/>
<feFlood flood-color="#fff" flood-opacity="{BEVEL[1]}"/><feComposite in2="SourceAlpha" operator="in"/><feComposite in2="in" operator="out" result="edge"/>
<feOffset in="SourceAlpha" dy="{BEVEL_TOP[0]}"/><feGaussianBlur stdDeviation="0.8" result="down"/>
<feFlood flood-color="#fff" flood-opacity="{BEVEL_TOP[1]}"/><feComposite in2="SourceAlpha" operator="in"/><feComposite in2="down" operator="out" result="top"/>
<feOffset in="SourceAlpha" dy="{-BEVEL_UNDER[0]}"/><feGaussianBlur stdDeviation="0.8" result="up"/>
<feFlood flood-color="#000" flood-opacity="{BEVEL_UNDER[1]}"/><feComposite in2="SourceAlpha" operator="in"/><feComposite in2="up" operator="out" result="under"/>
<feMerge><feMergeNode in="s1"/><feMergeNode in="s0"/><feMergeNode in="SourceGraphic"/><feMergeNode in="under"/><feMergeNode in="edge"/><feMergeNode in="top"/></feMerge></filter>
<mask id="mk-shape" maskUnits="userSpaceOnUse" x="0" y="0" width="{CANVAS}" height="{CANVAS}" style="mask-type:alpha">{body}</mask>'''

    cover = f'<rect x="0" y="0" width="{CANVAS}" height="{CANVAS}" fill="url(#mk-ink)" mask="url(#mk-shape)"/>'
    if icon["symbol"] == "original":
        ink = (f'<linearGradient id="mk-ink" {vertical(y, y + h)}><stop offset="0" stop-color="#fff" stop-opacity="{SHEEN[0]}"/>'
               f'<stop offset=".5" stop-color="#fff" stop-opacity="0"/><stop offset=".5" stop-color="#000" stop-opacity="0"/>'
               f'<stop offset="1" stop-color="#000" stop-opacity="{SHEEN[1]}"/></linearGradient>')
        # ids must stay unique: the mask holds one copy of the logo, this is the other
        art = body + cover
    else:
        if icon["symbol"] == "white":
            pair = SYMBOL_WHITE
        else:
            c = rgb(icon["symbol"])
            pair = [hexa(c + (255 - c) * SYMBOL_LIGHTEN), hexa(c * SYMBOL_DARKEN)]
        ink = f'<linearGradient id="mk-ink" {vertical(y, y + h)}>{stops(pair)}</linearGradient>'
        art = cover

    return f'''<defs>{defs}{ink}</defs>
<use href="#mk-tile" filter="url(#mk-drop)"/>
<use href="#mk-tile" fill="none" stroke="#000" stroke-opacity="{HAIRLINE}" stroke-width="3"/>
<use href="#mk-tile" fill="url(#mk-fill)"/>
<g clip-path="url(#mk-clip)"><use href="#mk-tile" fill="none" stroke="url(#mk-glow)" stroke-width="{RIM_GLOW[0]}" filter="url(#mk-soft)"/>
<use href="#mk-tile" fill="none" stroke="url(#mk-line)" stroke-width="{RIM_LINE[0]}" filter="url(#mk-fine)"/></g>
<g filter="url(#mk-raise)">{art}</g>'''


def shrink(img, side):
    """Smaller copy, averaged with the alpha so that no dark fringe appears."""
    if side == img.width:
        return img
    a = np.asarray(img).astype(np.float32) / 255
    a[..., :3] *= a[..., 3:]
    small = np.stack([np.asarray(Image.fromarray(a[..., i]).resize((side, side), Image.LANCZOS)) for i in range(4)], -1)
    alpha = np.clip(small[..., 3:], 0, 1)
    small[..., :3] = np.where(alpha > 1 / 512, small[..., :3] / np.maximum(alpha, 1 / 512), 0)
    small[..., 3:] = alpha
    return Image.fromarray((np.clip(small, 0, 1) * 255 + 0.5).astype(np.uint8), "RGBA")


def write_icns(img, path):
    parts, done = [], {}
    for kind, side in ICNS:
        if side not in done:
            b = io.BytesIO()
            shrink(img, side).save(b, "PNG", optimize=True)
            done[side] = b.getvalue()
        parts.append(kind.encode() + struct.pack(">I", len(done[side]) + 8) + done[side])
    data = b"".join(parts)
    path.write_bytes(b"icns" + struct.pack(">I", len(data) + 8) + data)


def main(only):
    table = json.loads((HERE / "icons.json").read_text(encoding="utf8"))
    unknown = set(only) - {i["slug"] for i in table}
    if unknown:
        sys.exit("not in icons.json: " + ", ".join(sorted(unknown)))
    (HERE / "png").mkdir(exist_ok=True)
    failed = []
    with Studio() as studio:
        for icon in table:
            if only and icon["slug"] not in only:
                continue
            try:
                sym = load_symbol(icon)
                img = studio.picture(compose(icon, sym, measure(studio, icon, sym)))
                img.save(HERE / "png" / f"{icon['slug']}.png", optimize=True)
                write_icns(img, HERE / f"{icon['slug']}.icns")
            except Exception as e:
                failed.append(icon["slug"])
                print(f"{icon['slug']}: {e}")
    print(f"{len(only) or len(table)} asked, {len(failed)} failed")
    return bool(failed)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
