"""Логотип с надписью в кривых (Inter Display Medium). Нужен fonttools.
python3 brand/build-lockup.py <InterDisplay-Medium.otf>"""
import re, sys
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

f = TTFont(sys.argv[1])
gs, cm = f.getGlyphSet(), f.getBestCmap()
k, x, gap = 40 / f["OS/2"].sCapHeight, 0, 9
pen = SVGPathPen(gs, lambda v: ("%.2f" % v).rstrip("0").rstrip("."))
for ch in "VITRUM":
    g = gs[cm[ord(ch)]]
    g.draw(TransformPen(pen, (k, 0, 0, -k, 108 + x, 71)))
    x += g.width * k + gap
for name, color in (("dark", "#F4F1EA"), ("vaida", "#F4F1EA"), ("light", "#0E1318")):
    mark = open(f"brand/logo/mark-on-{name}.svg").read()
    inner = re.search(r"<svg[^>]*>(.*)</svg>", mark, re.S).group(1)
    open(f"brand/logo/lockup-on-{name}.svg", "w").write(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="10 12 {98 + x - gap:.0f} 78">{inner}<path fill="{color}" d="{pen.getCommands()}"/></svg>\n')
