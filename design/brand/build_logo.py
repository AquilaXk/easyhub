"""EasyHub logo: Inter Display's own e (mirrored about a vertical axis) and h, boolean-unioned.

Usage: python3 build_logo.py <output dir> <InterDisplay-Bold.otf> [overlap, default 1.0]
Needs fonttools and skia-pathops (see README.md). Writes every SVG master of this folder.

The shared h stem is the symmetry axis: the mirrored e bowl on its left reflects the h arch on its right.

Why the font's glyphs: the type designer already tuned stem/hairline contrast, overshoot and the
arch-to-stem join (the thinning that keeps the h's shoulder from going dark). We only position the
two glyphs so θ's right curve lands inside h's stem, then union them (skia-pathops).

Variants:
  theta  : lowercase θ (ascender height) overlapping h's stem by OVERLAP of a stem width
"""
import sys
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.boundsPen import BoundsPen
import pathops

OUT = Path(sys.argv[1])
OUT.mkdir(parents=True, exist_ok=True)
font = TTFont(sys.argv[2])
OVERLAP = float(sys.argv[3]) if len(sys.argv) > 3 else 1.0  # in stem widths
gs = font.getGlyphSet()
cmap = font.getBestCmap()
upm = font["head"].unitsPerEm


def glyph(ch):
    return gs[cmap[ord(ch)]]


def bounds_of(g, dx=0):
    bp = BoundsPen(gs)
    g.draw(TransformPen(bp, (1, 0, 0, 1, dx, 0)))
    return bp.bounds


W = bounds_of(glyph("l"))[2] - bounds_of(glyph("l"))[0]
h = glyph("h")
eg = glyph("e")
eb = bounds_of(eg)
# Mirror: x -> -x. Mirrored ink spans -eb[2] .. -eb[0].
tb = (-eb[2], eb[1], -eb[0], eb[3])
hb = bounds_of(h)
# h's stem spans hb[0] .. hb[0] + W. Put θ's right ink edge at hb[0] + OVERLAP * W, so its right
# curve sinks into the stem (1.0 = flush with the stem's right edge).
dx_theta = (hb[0] + OVERLAP * W) - tb[2]

path = pathops.Path()
pen = path.getPen()
eg.draw(TransformPen(pen, (-1, 0, 0, 1, dx_theta, 0)))
hp = pathops.Path()
h.draw(hp.getPen())
union = pathops.op(path, hp, pathops.PathOp.UNION)

ub = union.bounds  # xMin, yMin, xMax, yMax in font units
MARK_W = ub[2] - ub[0]
MARK_H = ub[3] - ub[1]


def mark_d(tx, ty, s):
    """SVG path for the mark: font units -> px, with (tx, ty) = position of the mark's left ink edge and baseline."""
    sp = SVGPathPen(None)
    union.draw(TransformPen(sp, (s, 0, 0, -s, tx - ub[0] * s, ty)))
    return sp.getCommands()


def text_path(text, s, x, baseline, tracking):
    sp = SVGPathPen(gs)
    cursor = x
    for i, ch in enumerate(text):
        g = glyph(ch)
        g.draw(TransformPen(sp, (s, 0, 0, -s, cursor, baseline)))
        cursor += (g.width + (tracking * upm if i < len(text) - 1 else 0)) * s
    return sp.getCommands(), cursor - x


def svg(name, w, h_, body, title="EasyHub"):
    (OUT / name).write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0f}" height="{h_:.0f}" viewBox="0 0 {w:.0f} {h_:.0f}" '
        f'fill="none" role="img" aria-label="{title}"><title>{title}</title>{body}</svg>\n'
    )


asc = max(ub[3], bounds_of(h)[3])
desc = -bounds_of(glyph("y"))[1]


def lockup(ink, size=96, pad=4):
    s = size / upm
    baseline = pad + asc * s
    # Space mark -> text like the font spaces two round/straight letters: h's right side bearing
    # plus e's left side bearing, plus one stem of air so the mark reads as a symbol, not a letter.
    gap = (h.width - hb[2] + bounds_of(glyph("e"))[0] + W) * s
    mark = f'<path fill="{ink}" d="{mark_d(pad, baseline, s)}"/>'
    td, tw = text_path("easyhub", s, pad + MARK_W * s + gap - bounds_of(glyph("e"))[0] * s, baseline, -0.02)
    w = pad + MARK_W * s + gap - bounds_of(glyph("e"))[0] * s + tw + pad
    hgt = baseline + desc * s + pad
    return w, hgt, mark + f'<path fill="{ink}" d="{td}"/>'


for name, ink in (("easyhub-logo-light.svg", "#0A0A0A"), ("easyhub-logo-dark.svg", "#FFFFFF")):
    w, hgt, body = lockup(ink)
    svg(name, w, hgt, body)

G = 96
s = 76 / max(MARK_W, MARK_H)
for name, ink in (("easyhub-mark.svg", "#0A0A0A"), ("easyhub-mark-dark.svg", "#FFFFFF")):
    tx = (G - MARK_W * s) / 2
    base = (G - MARK_H * s) / 2 + ub[3] * s
    svg(name, G, G, f'<path fill="{ink}" d="{mark_d(tx, base, s)}"/>')

# Favicon/app icon on a 32 grid: pick the scale so the h stem is a whole number of pixels (4 px)
# and shift so the stem's left edge lands on a pixel boundary. Crisp at 16/32/64.
GI = 32
s_i = 4.0 / W
stem_left_font = hb[0]  # h stem left edge in font units (h drawn at origin)
tx = round((GI - MARK_W * s_i) / 2)
tx += round((tx + (stem_left_font - ub[0]) * s_i)) - (tx + (stem_left_font - ub[0]) * s_i)
base = round((GI - MARK_H * s_i) / 2 + ub[3] * s_i)
svg("easyhub-icon.svg", GI, GI,
    f'<rect width="{GI}" height="{GI}" rx="7" fill="#0A0A0A"/>'
    f'<path fill="#FFFFFF" d="{mark_d(tx, base, s_i)}"/>')
print(f"W={W} theta={tb} h={hb} mark={MARK_W:.0f}x{MARK_H:.0f} icon_scale_markW={MARK_W * s_i:.1f}px")

# App icon masters on a 1024 grid (rasterized per platform by design/brand/README steps).
# Tile: macOS/Windows/desktop launcher. Foreground: Android adaptive / iOS layer, mark inside the
# 66% safe zone on a transparent canvas, white ink (the background layer is solid #0A0A0A).
G2 = 1024
s3 = 560 / max(MARK_W, MARK_H)
tx3 = (G2 - MARK_W * s3) / 2
base3 = (G2 - MARK_H * s3) / 2 + ub[3] * s3
svg("easyhub-icon-1024.svg", G2, G2,
    f'<rect width="{G2}" height="{G2}" rx="230" fill="#0A0A0A"/>'
    f'<path fill="#FFFFFF" d="{mark_d(tx3, base3, s3)}"/>')
s4 = (G2 * 0.66 * 0.78) / max(MARK_W, MARK_H)
tx4 = (G2 - MARK_W * s4) / 2
base4 = (G2 - MARK_H * s4) / 2 + ub[3] * s4
svg("easyhub-icon-foreground-1024.svg", G2, G2, f'<path fill="#FFFFFF" d="{mark_d(tx4, base4, s4)}"/>')
svg("easyhub-icon-background-1024.svg", G2, G2, f'<rect width="{G2}" height="{G2}" fill="#0A0A0A"/>')
