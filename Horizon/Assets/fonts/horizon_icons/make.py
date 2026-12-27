"""Makes horizon_icons.ttf from icons.txt, both beside this file.

Needs the packages fonttools and shapely. The lines of an icon are widened to their stroke and joined to one outline, so that
the font draws them like any letter, sharp at each size.
"""
import re
import sys
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.recordingPen import RecordingPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.svgLib.path import parse_path
from shapely.geometry import LineString, Point, Polygon
from shapely.geometry.polygon import orient
from shapely.ops import unary_union

HERE = Path(__file__).resolve().parent
EM, SIDE, STROKE, FIRST = 2048, 16, 1.35, 0xE000


def curve(points, steps=14):
    """The points of a curve of any degree after its start."""
    for step in range(1, steps + 1):
        t, row = step / steps, points
        while len(row) > 1:
            row = [((1 - t) * a[0] + t * b[0], (1 - t) * a[1] + t * b[1]) for a, b in zip(row, row[1:])]
        yield row[0]


def lines(data):
    pen = RecordingPen()
    parse_path(data, pen)
    line = []
    for word, points in pen.value:
        if word == "moveTo":
            line = [points[0]]
        elif word == "lineTo":
            line.append(points[0])
        elif word in ("curveTo", "qCurveTo"):
            line.extend(curve([line[-1], *points]))
        elif word in ("closePath", "endPath"):
            if word == "closePath" and line[0] != line[-1]:
                line.append(line[0])
            yield line


def shape(drawn):
    half, parts = STROKE / 2, []
    for piece in (part.strip() for part in drawn.split("|")):
        word, *rest = piece.split()
        if word == "circle":
            x, y, r = map(float, rest)
            parts.append(Point(x, y).buffer(r + half, 24).difference(Point(x, y).buffer(r - half, 24)))
        elif word == "rect":
            x, y, w, h, corner = map(float, rest)
            c = min(corner, w / 2, h / 2)
            box = Polygon([(x + c, y + c), (x + w - c, y + c), (x + w - c, y + h - c), (x + c, y + h - c)])
            edge = box.buffer(c, 8).exterior if c else Polygon([(x, y), (x + w, y), (x + w, y + h), (x, y + h)]).exterior
            parts.append(LineString(edge.coords).buffer(half, 8))
        else:
            for line in lines(piece):
                closed = line[0] == line[-1]
                parts.append((Polygon(line).exterior if closed and len(line) > 3 else LineString(line)).buffer(half, 8))
    return unary_union(parts).simplify(0.006)


def glyph(area):
    pen = TTGlyphPen(None)
    for part in getattr(area, "geoms", [area]):
        part = orient(part, -1)
        for ring in [part.exterior, *part.interiors]:
            # The y of a font goes up, and that turns each ring around.
            points = [(round(x * EM / SIDE), round((SIDE - y) * EM / SIDE)) for x, y in ring.coords[:-1]][::-1]
            pen.moveTo(points[0])
            for point in points[1:]:
                pen.lineTo(point)
            pen.closePath()
    return pen.glyph()


def main():
    icons = [
        re.split(r"\s+", line, maxsplit=1)
        for line in (HERE / "icons.txt").read_text(encoding="utf-8").splitlines()
        if line and not line.startswith("#")
    ]
    names = [name for name, _ in icons]
    assert len(set(names)) == len(names), "two icons have the same name"
    font = FontBuilder(EM, isTTF=True)
    font.setupGlyphOrder([".notdef", *names])
    font.setupCharacterMap({FIRST + n: name for n, name in enumerate(names)})
    font.setupGlyf({".notdef": TTGlyphPen(None).glyph(), **{name: glyph(shape(drawn)) for name, drawn in icons}})
    font.setupHorizontalMetrics({name: (EM, 0) for name in [".notdef", *names]})
    font.setupHorizontalHeader(ascent=EM, descent=0)
    font.setupNameTable({"familyName": "Horizon Icons", "styleName": "Regular"})
    font.setupOS2(sTypoAscender=EM, sTypoDescender=0, usWinAscent=EM, usWinDescent=0)
    font.setupPost()
    # The same icons give the same file, whenever it is made.
    font.font["head"].created = font.font["head"].modified = 0
    font.font.recalcTimestamp = False
    font.save(HERE / "horizon_icons.ttf")
    print(len(names), "icons,", (HERE / "horizon_icons.ttf").stat().st_size, "bytes")


sys.exit(main())
