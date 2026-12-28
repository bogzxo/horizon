"""Makes the files of the mark of Horizon from the numbers below, into the folder of this script.

    python mark.py            all files
    python mark.py --rise F   the mark at eight steps of the sunrise into the folder F, to compare a renderer with

Needs the packages pillow and numpy.

    mark.svg                          the master
    mark_one.svg                      in one color, that of the text around it
    mark_<size>.png                   16, 24, 32, 48, 64, 128, 256, 512, 1024
    mark_on_dark_<size>.png           in one light color for dark ground, the same sizes, and mark_on_dark.svg
    mark_on_light_<size>.png          in one dark color for light ground, the same sizes, and mark_on_light.svg
    horizon.ico                       16, 20, 24, 32, 40, 48, 64, 96, 128, 256

The mark is a disc. Its upper part is the sky with the sun half below the horizon, its lower part the water with three lights on it.
An icon isn't one drawing that is scaled: up to 48 px the edges of the sky, the water and the lights are on whole pixels, with
numbers of their own for each size (SNAPPED). Above that the flat edges are moved to the nearest pixel.
"""
import io
import struct
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
# On a field of 64 by 64 with y downwards. The files show the part from 1 to 63.
MIDDLE, RADIUS = 32.0, 30.0
SKY, WATER = (2.0, 34.5), (38.0, 62.0)
SUN = 14.0
# Top, foot and half the width of each light, with round ends.
LIGHTS = [(41.4, 46.0, 15.5), (49.0, 52.6, 9.5), (55.4, 58.0, 4.5)]
# How far the light of the sky reaches from the sun, to the side and upwards.
FAR = (37.0, 38.0)

# Each hour: the sun, the light of the sky from the sun outwards, the water at the horizon and at the foot, the last light on it.
NIGHT = ("#ff7a35", [(0, "#8c2c1e"), (0.36, "#6e2020"), (0.68, "#4e181d"), (1, "#36121a")], ("#48171d", "#2e1015"), "#d8552c")
ORANGE = ("#fff0cf", [(0, "#ffd98a"), (0.36, "#ffa64d"), (0.68, "#ec5f33"), (1, "#b23440")], ("#b53538", "#82242b"), "#ff9a4a")
GOLDEN = ("#fff8df", [(0, "#ffeaa0"), (0.34, "#ffd159"), (0.68, "#fdab30"), (1, "#ec7f1f")], ("#d65a1b", "#a53a17"), "#ffc04d")
ON_DARK, ON_LIGHT = "#f2ede8", "#1b1513"

SIZES = [16, 24, 32, 48, 64, 128, 256, 512, 1024]
WINDOWS = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
# In pixels: the free rows above, the sky, the gap, the water, the radius of the sun, and from the top of the water each light with
# half its width.
SNAPPED = {
    16: (0, 8, 1, 7, 4, [(1, 3, 4), (4, 5, 2)]),
    20: (0, 10, 1, 9, 5, [(1, 3, 5), (4, 6, 3), (7, 8, 1)]),
    24: (0, 12, 1, 11, 5, [(1, 4, 6), (5, 7, 4), (8, 9, 2)]),
    32: (0, 16, 2, 14, 7, [(2, 5, 8), (6, 8, 5), (10, 11, 2)]),
    48: (0, 25, 2, 21, 11, [(3, 7, 12), (9, 12, 7), (15, 17, 3)]),
}


def rgb(color):
    return np.array([int(color[at : at + 2], 16) for at in (1, 3, 5)], dtype=np.float64) / 255


def reach(y):
    """Half the width of the disc at a height, below 0 outside of it."""
    return np.sqrt(np.maximum(0.0, RADIUS**2 - (y - MIDDLE) ** 2)) - (np.abs(y - MIDDLE) > RADIUS)


def drawn(size, one=None, risen=1.0):
    """`one` is a single color, with holes for the sun and its lights. `risen` says how far the sun has come, from 0 to 1."""
    down = (1 - risen) * SUN
    times = max(4, 1024 // size)
    big = size * times
    unit, upper, wide, sun = size / 62.0, 1.0, reach, SUN
    if size in SNAPPED:
        begin, sky, gap, bar, sun, marks = SNAPPED[size]
        end = begin + sky + gap + bar
        unit = (end - begin) / (WATER[1] - SKY[0])
        upper = SKY[0] - begin / unit
        heights = [upper + row / unit for row in (begin, begin + sky, begin + sky + gap, end)]
        # Every height keeps the width that it has in the large drawing.
        wide = lambda y: np.where((y < heights[0]) | (y > heights[-1]), -1, reach(np.interp(y, heights, [*SKY, *WATER])))
        lights = [(heights[2] + low / unit, heights[2] + high / unit, half / unit) for low, high, half in marks]
        sun /= unit
    else:
        fit = lambda y: upper + round((y - upper) * unit) / unit
        heights = [fit(y) for y in (*SKY, *WATER)]
        lights = [(fit(low), fit(high), half) for low, high, half in LIGHTS]
    horizon = heights[1]
    at = (np.arange(big) + 0.5) / (unit * times)
    x, y = np.meshgrid(at + MIDDLE - size / 2 / unit, at + upper)
    inside = np.abs(x - MIDDLE) <= wide(y)

    def lit(hour):
        sunlight, stops, (near, deep), last = hour
        away = np.clip(np.hypot((x - MIDDLE) / FAR[0], (y - horizon - down * 0.5) / FAR[1]), 0, 1)
        colors = np.array([rgb(color) for _, color in stops])
        skylight = np.stack([np.interp(away, [end for end, _ in stops], colors[:, part]) for part in range(3)], axis=-1)
        share = np.clip((y - horizon) / (WATER[1] - horizon), 0, 1)[..., None]
        between = lambda first, second: rgb(first) * (1 - share) + rgb(second) * share
        return [np.broadcast_to(color, (big, big, 3)) for color in (rgb(sunlight), skylight, between(near, deep), between(sunlight, last))]

    if one:
        parts = [np.broadcast_to(rgb(one), (big, big, 3))] * 4
    elif risen < 1:
        step = int(risen * 2)
        way = (NIGHT, ORANGE, GOLDEN)
        parts = [old + (new - old) * (risen * 2 - step) for old, new in zip(lit(way[step]), lit(way[step + 1]))]
    else:
        parts = lit(GOLDEN)
    image = np.zeros((big, big, 4))

    def over(color, mask, hole=False):
        image[mask] = 0 if one and hole else np.concatenate([color[mask], np.ones((mask.sum(), 1))], axis=-1)

    over(parts[1], (y >= heights[0]) & (y < horizon) & inside)
    over(parts[2], (y >= heights[2]) & (y < heights[3]) & inside)
    over(parts[0], (np.hypot(x - MIDDLE, y - horizon - down) <= sun) & (y < horizon) & inside, hole=True)
    for number, (low, high, half) in enumerate(lights):
        half *= np.clip(risen * 1.75 - number * 0.375, 0, 1)
        if half * 2 < high - low:
            continue
        end = (high - low) / 2
        along = np.maximum(0, np.abs(x - MIDDLE) - (half - end))
        round_ends = np.hypot(along, y - (low + high) / 2) <= end
        over(parts[3], round_ends if size > 48 else (y >= low) & (y < high) & (np.abs(x - MIDDLE) <= half), hole=True)
    small = image.reshape(size, times, size, times, 4)
    alpha = small[..., 3:].mean(axis=(1, 3))
    color = (small[..., :3] * small[..., 3:]).mean(axis=(1, 3))
    color = np.divide(color, alpha, out=np.zeros_like(color), where=alpha > 0)
    return Image.fromarray((np.concatenate([color, alpha], axis=-1) * 255).round().astype(np.uint8), "RGBA")


def number(value):
    return f"{round(value, 3):g}"


def outlines():
    """The sky, the water, the sun and the three lights as paths."""
    n, r = number, number(RADIUS)
    sky, water = [float(reach(np.float64(y))) for y in (SKY[1], WATER[0])]
    left, right = MIDDLE - SUN, MIDDLE + SUN
    paths = [
        f"M{n(MIDDLE - sky)} {n(SKY[1])}A{r} {r} 0 1 1 {n(MIDDLE + sky)} {n(SKY[1])}Z",
        f"M{n(MIDDLE - water)} {n(WATER[0])}H{n(MIDDLE + water)}A{r} {r} 0 0 1 {n(MIDDLE - water)} {n(WATER[0])}Z",
        f"M{n(left)} {n(SKY[1])}A{n(SUN)} {n(SUN)} 0 0 1 {n(right)} {n(SKY[1])}Z",
    ]
    for low, high, half in LIGHTS:
        end = (high - low) / 2
        a, b = n(MIDDLE - half + end), n(MIDDLE + half - end)
        paths.append(f"M{a} {n(low)}H{b}A{n(end)} {n(end)} 0 0 1 {b} {n(high)}H{a}A{n(end)} {n(end)} 0 0 1 {a} {n(low)}Z")
    return paths


def svg(inside):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="1 1 62 62" role="img" aria-label="Horizon">{inside}</svg>\n'


def vector():
    sunlight, stops, water, last = GOLDEN
    gradient = lambda stops: "".join(f'<stop offset="{at:g}" stop-color="{color}"/>' for at, color in stops)
    down = f'gradientUnits="userSpaceOnUse" x1="0" x2="0" y1="{SKY[1]:g}" y2="{WATER[1]:g}"'
    lights = (
        f'<radialGradient id="sky" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="1" gradientTransform="translate({MIDDLE:g} {SKY[1]:g})'
        f' scale({FAR[0]:g} {FAR[1]:g})">{gradient(stops)}</radialGradient>'
        f'<linearGradient id="water" {down}>{gradient(zip((0, 1), water))}</linearGradient>'
        f'<linearGradient id="light" {down}>{gradient([(0, sunlight), (1, last)])}</linearGradient>'
    )
    sky, sea, sun, *glints = outlines()
    drawing = f'<path d="{sky}" fill="url(#sky)"/><path d="{sea}" fill="url(#water)"/><path d="{sun}" fill="{sunlight}"/>'
    return svg(f'<defs>{lights}</defs>{drawing}<path d="{"".join(glints)}" fill="url(#light)"/>')


def vector_one(color):
    sky, water, sun, *lights = outlines()
    return svg(f'<path fill="{color}" fill-rule="evenodd" d="{sky}{sun}{water}{"".join(lights)}"/>')


def ico(images):
    """An icon file for Windows with each of the images as it is."""
    entries, data, start = b"", b"", 6 + 16 * len(images)
    for image in images:
        packed = io.BytesIO()
        image.save(packed, "PNG", optimize=True)
        side = image.width % 256
        entries += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, packed.tell(), start + len(data))
        data += packed.getvalue()
    return struct.pack("<HHH", 0, 1, len(images)) + entries + data


def job(what):
    file, *how = what
    image = drawn(*how)
    if file:
        image.save(file, optimize=True)
    return image


def main():
    if sys.argv[1:2] == ["--rise"]:
        folder = Path(sys.argv[2])
        folder.mkdir(parents=True, exist_ok=True)
        jobs = [(folder / f"rise_192_{step}.png", 192, None, step / 100) for step in (0, 14, 29, 43, 57, 71, 86, 100)]
    else:
        for name, text in (("", vector()), ("_one", vector_one("currentColor")), ("_on_dark", vector_one(ON_DARK)), ("_on_light", vector_one(ON_LIGHT))):
            (HERE / f"mark{name}.svg").write_text(text, encoding="utf-8", newline="\n")
        looks = (("", None), ("_on_dark", ON_DARK), ("_on_light", ON_LIGHT))
        jobs = [(HERE / f"mark{name}_{size}.png", size, one) for name, one in looks for size in SIZES]
        jobs = [(None, size) for size in WINDOWS] + jobs
    with ProcessPoolExecutor(4) as pool:
        images = list(pool.map(job, jobs))
    if jobs[0][0] is None:
        (HERE / "horizon.ico").write_bytes(ico(images[: len(WINDOWS)]))


if __name__ == "__main__":
    main()
