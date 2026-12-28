#!/usr/bin/env python3
"""Paints the art of the three small skins and the bitmap font that the tests and the gallery use, into
Assets/examples/skins and Assets/examples/fonts. All of it was drawn for Horizon and is under its licence.

usage  python Art/make_test_skins.py        from Horizon.Testing, needs nothing but Python

  skins/blocks    pixel art, a layer per theme, the states of a button in blocks one after the other
  skins/patches   a few pieces of its own, the rest is borrowed from blocks at three times its size
  skins/glass     smooth art at twice its size, with icons of its own
  fonts/blocks    the printable ASCII, five by seven pixels a letter, drawn six times that size

Where a piece is, is written twice: here, and in the sprites.hor of its skin. Change both.
"""
import math
import os
import struct
import zlib

ASSETS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "Assets", "examples")
CLEAR = (0, 0, 0, 0)
INK = (27, 29, 43, 255)
WHITE = (255, 255, 255, 255)


def rgb(text):
    return tuple(int(text[i:i + 2], 16) for i in (0, 2, 4)) + (255,)


def write(data, *where):
    path = os.path.normpath(os.path.join(ASSETS, *where))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as file:
        file.write(data)
    print("wrote", path, len(data))


class Picture:
    def __init__(self, width, height):
        self.width, self.height = width, height
        self.rows = [[CLEAR] * width for _ in range(height)]

    def put(self, x, y, color):
        if 0 <= x < self.width and 0 <= y < self.height:
            self.rows[y][x] = color

    def box(self, x, y, width, height, color):
        for row in range(y, y + height):
            for column in range(x, x + width):
                self.put(column, row, color)

    def plate(self, x, y, width, height, color, cut=1):
        """A box without its corners."""
        for row in range(height):
            edge = max(0, cut - min(row, height - 1 - row))
            self.box(x + edge, y + row, width - 2 * edge, 1, color)

    def draw(self, x, y, rows, colors):
        """A drawing in letters, each of them a color. A dot is see-through."""
        for down, row in enumerate(rows):
            for along, letter in enumerate(row):
                if letter != ".":
                    self.put(x + along, y + down, colors[letter])

    def bytes(self):
        return b"".join(bytes(pixel) for row in self.rows for pixel in row)


def png(picture):
    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    raw = b"".join(b"\0" + b"".join(bytes(pixel) for pixel in row) for row in picture.rows)
    header = struct.pack(">IIBBBBB", picture.width, picture.height, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def aseprite(layers):
    """One frame with a layer for each (name, picture). Only the first can be seen when the file is opened."""
    def chunk(kind, body):
        return struct.pack("<IH", len(body) + 6, kind) + body

    first = layers[0][1]
    chunks = []
    colors = sorted({pixel for _, picture in layers for row in picture.rows for pixel in row if pixel[3] == 255})[:255]
    palette = [CLEAR] + colors
    chunks.append(chunk(0x2019, struct.pack("<III8x", len(palette), 0, len(palette) - 1)
                        + b"".join(struct.pack("<H4B", 0, *color) for color in palette)))
    for index, (name, _) in enumerate(layers):
        text = name.encode()
        chunks.append(chunk(0x2004, struct.pack("<HHHHHHB3xH", 3 if index == 0 else 2, 0, 0, 0, 0, 0, 255, len(text)) + text))
    for index, (_, picture) in enumerate(layers):
        body = struct.pack("<HhhBHh5xHH", index, 0, 0, 255, 2, 0, picture.width, picture.height)
        chunks.append(chunk(0x2005, body + zlib.compress(picture.bytes(), 9)))
    body = b"".join(chunks)
    frame = struct.pack("<IHHH2xI", len(body) + 16, 0xF1FA, len(chunks), 100, len(chunks)) + body
    header = struct.pack("<IHHHHHIHIIB3xHBBhhHH84x", 128 + len(frame), 0xA5E0, 1, first.width, first.height, 32, 1, 100,
                         0, 0, 0, len(palette), 1, 1, 0, 0, 16, 16)
    return header + frame


# ---- The letters, five by seven, two rows below the line for those that hang ----

LETTERS = {
    " ": "", "!": "#/#/#/#/#/./#", '"': "#.#/#.#", "#": ".#.#./#####/.#.#./.#.#./#####/.#.#.",
    "$": "..#../.####/#.#../.###./..#.#/####./..#..", "%": "##..#/##.#./..#../..#../.#.##/#..##",
    "&": ".##../#..#./#.#../.#.../#.#.#/#..#./.##.#", "'": "#/#", "(": ".#/#./#./#./#./#./.#",
    ")": "#./.#/.#/.#/.#/.#/#.", "*": "/#.#/.#./###/.#./#.#", "+": "//..#../..#../#####/..#../..#..",
    ",": "//////.#/.#/#.", "-": "////####", ".": "//////#", "/": "....#/...#./...#./..#../.#.../.#.../#....",
    "0": ".###./#...#/#..##/#.#.#/##..#/#...#/.###.", "1": ".#./##./.#./.#./.#./.#./###",
    "2": ".###./#...#/....#/..##./.#.../#..../#####", "3": "####./....#/....#/.###./....#/....#/####.",
    "4": "...#./..##./.#.#./#..#./#####/...#./...#.", "5": "#####/#..../####./....#/....#/#...#/.###.",
    "6": "..##./.#.../#..../####./#...#/#...#/.###.", "7": "#####/....#/...#./..#../..#../.#.../.#...",
    "8": ".###./#...#/#...#/.###./#...#/#...#/.###.", "9": ".###./#...#/#...#/.####/....#/...#./.##..",
    ":": "//#///#", ";": "//.#////.#/.#/#.", "<": "/...#/..#./.#../#.../.#../..#./...#", "=": "///####//####",
    ">": "/#.../.#../..#./...#/..#./.#../#...", "?": ".###./#...#/....#/..##./..#..//..#..",
    "@": ".###./#...#/#.###/#.#.#/#.###/#..../.####", "A": "..#../.#.#./#...#/#...#/#####/#...#/#...#",
    "B": "####./#...#/#...#/####./#...#/#...#/####.", "C": ".###./#...#/#..../#..../#..../#...#/.###.",
    "D": "###../#..#./#...#/#...#/#...#/#..#./###..", "E": "#####/#..../#..../####./#..../#..../#####",
    "F": "#####/#..../#..../####./#..../#..../#....", "G": ".###./#...#/#..../#.###/#...#/#...#/.####",
    "H": "#...#/#...#/#...#/#####/#...#/#...#/#...#", "I": "###/.#./.#./.#./.#./.#./###",
    "J": "..###/...#./...#./...#./...#./#..#./.##..", "K": "#...#/#..#./#.#../##.../#.#../#..#./#...#",
    "L": "#..../#..../#..../#..../#..../#..../#####", "M": "#...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#",
    "N": "#...#/##..#/##..#/#.#.#/#..##/#..##/#...#", "O": ".###./#...#/#...#/#...#/#...#/#...#/.###.",
    "P": "####./#...#/#...#/####./#..../#..../#....", "Q": ".###./#...#/#...#/#...#/#.#.#/#..#./.##.#",
    "R": "####./#...#/#...#/####./#.#../#..#./#...#", "S": ".####/#..../#..../.###./....#/....#/####.",
    "T": "#####/..#../..#../..#../..#../..#../..#..", "U": "#...#/#...#/#...#/#...#/#...#/#...#/.###.",
    "V": "#...#/#...#/#...#/#...#/#...#/.#.#./..#..", "W": "#...#/#...#/#...#/#.#.#/#.#.#/##.##/#...#",
    "X": "#...#/#...#/.#.#./..#../.#.#./#...#/#...#", "Y": "#...#/#...#/.#.#./..#../..#../..#../..#..",
    "Z": "#####/....#/...#./..#../.#.../#..../#####", "[": "##/#./#./#./#./#./##",
    "\\": "#..../.#.../.#.../..#../...#./...#./....#", "]": "##/.#/.#/.#/.#/.#/##", "^": "..#../.#.#./#...#",
    "_": "///////#####", "`": "#./.#", "a": "//.###./....#/.####/#...#/.####",
    "b": "#..../#..../####./#...#/#...#/#...#/####.", "c": "//.####/#..../#..../#..../.####",
    "d": "....#/....#/.####/#...#/#...#/#...#/.####", "e": "//.###./#...#/#####/#..../.####",
    "f": ".##/#../###/#../#../#../#..", "g": "//.####/#...#/#...#/#...#/.####/....#/.###.",
    "h": "#..../#..../####./#...#/#...#/#...#/#...#", "i": "#//#/#/#/#/#", "j": "..#//..#/..#/..#/..#/..#/..#/##.",
    "k": "#.../#.../#..#/#.#./##../#.#./#..#", "l": "#./#./#./#./#./#./.#", "m": "//##.#./#.#.#/#.#.#/#.#.#/#.#.#",
    "n": "//####./#...#/#...#/#...#/#...#", "o": "//.###./#...#/#...#/#...#/.###.",
    "p": "//####./#...#/#...#/#...#/####./#..../#....", "q": "//.####/#...#/#...#/#...#/.####/....#/....#",
    "r": "//#.##/##../#.../#.../#...", "s": "//.####/#..../.###./....#/####.", "t": ".#../####/.#../.#../.#../.#../..##",
    "u": "//#...#/#...#/#...#/#...#/.####", "v": "//#...#/#...#/#...#/.#.#./..#..",
    "w": "//#...#/#.#.#/#.#.#/#.#.#/.#.#.", "x": "//#...#/.#.#./..#../.#.#./#...#",
    "y": "//#...#/#...#/#...#/#...#/.####/....#/.###.", "z": "//#####/...#./..#../.#.../#####",
    "{": "..#/.#./.#./#../.#./.#./..#", "|": "#/#/#/#/#/#/#/#/#", "}": "#../.#./.#./..#/.#./.#./#..",
    "~": "///.#..#/#.##.",
}
KERNING = [("A", "V"), ("A", "T"), ("A", "Y"), ("L", "T"), ("L", "V"), ("L", "Y"), ("T", "a"), ("T", "e"), ("T", "o"),
           ("V", "A"), ("V", "a"), ("Y", "A"), ("Y", "o"), ("P", "A"), ("r", "a")]


def letter(name):
    return LETTERS[name].split("/")


def wide(name):
    return max((len(row) for row in letter(name)), default=0)


def font():
    dot, cell_width, cell_height, along = 6, 48, 64, 24
    names = [chr(code) for code in range(32, 127)]
    page = Picture(cell_width * along, cell_height * math.ceil(len(names) / along))
    lines = [f'info face="Blocks" size=48 bold=0 italic=0 charset="" unicode=1 stretchH=100 smooth=0 aa=0 padding=0,0,0,0 '
             'spacing=0,0 outline=0',
             f"common lineHeight={cell_height} base=48 scaleW={page.width} scaleH={page.height} pages=1 packed=0",
             'page id=0 file="blocks.png"', f"chars count={len(names)}"]
    for index, name in enumerate(names):
        x, y = index % along * cell_width, index // along * cell_height
        for down, row in enumerate(letter(name)):
            for across, dots in enumerate(row):
                if dots == "#":
                    page.box(x + dot + across * dot, y + dot + down * dot, dot, dot, WHITE)
        advance = (wide(name) + 1) * dot if name != " " else 4 * dot
        lines.append(f"char id={ord(name)} x={x} y={y} width={cell_width} height={cell_height} xoffset={-dot} yoffset=0 "
                     f"xadvance={advance} page=0 chnl=15")
    lines.append(f"kernings count={len(KERNING)}")
    lines += [f"kerning first={ord(a)} second={ord(b)} amount={-dot}" for a, b in KERNING]
    write(("\n".join(lines) + "\n").encode(), "fonts", "blocks", "blocks.fnt")
    write(png(page), "fonts", "blocks", "blocks.png")


# ---- The icons, sixteen by sixteen at most ----

ICONS = {
    "heart": ["..ooo...ooo..", ".oaaao.oaaao.", "oallaaoaaaaso", "oalaaaaaaaaso", "oaaaaaaaaaaso", "oaaaaaaaaasso",
              ".oaaaaaaaaso.", "..oaaaaaaso..", "...oaaaaso...", "....oaaso....", ".....oso.....", "......o......"],
    "gem": ["...ooooooo...", "..olllaasso..", ".olllaaaasso.", "ooooooooooooo", ".olaaaaaasso.", "..olaaaasso..",
            "...olaasso...", "....olaso....", ".....oso.....", "......o......"],
    "star": ["......o......", ".....olo.....", ".....olo.....", "....ollao....", "ooooollaooooo", "olllllaaaaaso",
             ".ollllaaaaso.", "..olllaaaso..", "...ollaaso...", "..olllaaaso..", "..ollasaaso..", ".ollasoosaso.",
             ".oooo...oooo."],
    "sword": ["..........ooo", ".........olao", "........olaso", ".......olaso.", "......olaso..", ".....olaso...", "o...olaso....",
              "oo.olaso.....", ".ooolso......", "..obbo.......", ".obboooo.....", "obbo..oo.....", ".oo.........."],
    "shield": ["ooooooooooo", "olllllaaaso", "ollwwwwwaso", "ollwaaawaso", "ollwaaawaso", "ollwaaawaso", "olllwawaaso",
               ".ollwwwaso.", ".olllwaaso.", "..ollaaso..", "...oaaso...", "....oso....", ".....o....."],
    "lock": ["...ooooo...", "..owwwwwo..", ".owwooowwo.", ".owo...owo.", ".owo...owo.", "ooooooooooo", "olllaaaaaso",
             "ollaaoaaaso", "ollaoooaaso", "ollaaoaaaso", "olllaaaaaso", "ossssssssso", "ooooooooooo"],
    "arrow": ["....o....", "...oao...", "..oaaao..", ".oaaaaao.", "oaaaaaaao", "ooooooooo"],
    "check": [".......", "......a", ".....aa", "a...aa.", "aa.aa..", ".aaa...", "..a...."],
    "cross": ["a.....a", "aa...aa", ".aa.aa.", "..aaa..", ".aa.aa.", "aa...aa", "a.....a"],
    "plus": ["...a...", "...a...", "...a...", "aaaaaaa", "...a...", "...a...", "...a..."],
    "minus": [".......", ".......", ".......", "aaaaaaa"],
    "square": ["aaaaaaa", "a.....a", "a.....a", "a.....a", "a.....a", "a.....a", "aaaaaaa"],
    "circle": ["..aaa..", ".a...a.", "a.....a", "a.....a", "a.....a", ".a...a.", "..aaa.."],
    "triangle": ["...a...", "..a.a..", "..a.a..", ".a...a.", ".a...a.", "a.....a", "aaaaaaa"],
}
RED, BLUE, GOLD, GREEN, STEEL = (
    {"o": INK, "l": rgb(l), "a": rgb(a), "s": rgb(s), "w": WHITE, "b": rgb("9a6240")}
    for l, a, s in [("ff9d9d", "e5484d", "a82b3a"), ("9ad1ff", "3d8bea", "2560ad"), ("ffe79a", "f0b429", "b97a12"),
                    ("a8eba0", "46a758", "2a7a3f"), ("f4f7fb", "b9c3d3", "7b879c")])


def turned(rows, times):
    """The drawing a quarter to the right, as often as said."""
    for _ in range(times % 4):
        rows = ["".join(row[i] for row in reversed(rows)) for i in range(len(rows[0]))]
    return rows


def middle(rows, size=16):
    return (size - max(len(row) for row in rows)) // 2, (size - len(rows)) // 2


def disc(picture, x, y, size, colors, down=0):
    """A round button with a lip under it, pressed as far as said."""
    radius, center = size / 2 - 1, size / 2 - 0.5
    for row in range(size):
        for column in range(size):
            away = math.hypot(column - center, row - center)
            if away <= radius + 0.4:
                shine = row < center - radius * 0.45 and not down
                color = colors["o"] if away > radius - 0.8 else colors["l"] if shine else colors["a"]
                picture.put(x + column, y + row + min(down, 1), color)


def cap(picture, x, y, width, label, pressed):
    """A key of a keyboard with a letter on it."""
    lift = 0 if pressed else 2
    picture.plate(x, y + 1 + (2 - lift), width, 14 - (2 - lift), INK)
    picture.box(x + 1, y + 13 - lift + 1, width - 2, lift, rgb("9aa3b5"))
    picture.box(x + 1, y + 2 + (2 - lift), width - 2, 10, rgb("eef1f7"))
    rows = letter(label) if len(label) == 1 else []
    left = x + (width - 5) // 2
    for down, row in enumerate(rows):
        for along, dot in enumerate(row):
            if dot == "#":
                picture.put(left + along, y + 4 + (2 - lift) + down, INK)


def icons():
    """One layer, cells of sixteen, sixteen of them in a row. They come in their own colors, not in themes."""
    page = Picture(256, 112)

    def icon(name, column, row, colors, only=None):
        rows = ICONS[name]
        left, top = middle(rows)
        kept = rows if only is None else ["".join(c if c in only else "." for c in r) for r in rows]
        page.draw(column * 16 + left, row * 16 + top, kept, colors)

    grey = {**STEEL, "l": rgb("555b70"), "a": rgb("454a5e"), "s": rgb("383c4e")}
    icon("heart", 0, 0, RED)
    icon("heart", 1, 0, BLUE)
    icon("heart", 2, 0, grey)
    icon("gem", 3, 0, BLUE)
    icon("gem", 4, 0, GREEN)
    icon("lock", 5, 0, GOLD)
    icon("sword", 6, 0, STEEL)
    icon("shield", 7, 0, BLUE)
    icon("star", 8, 0, GOLD)
    icon("star", 9, 0, grey)
    icon("star", 10, 0, BLUE)

    # A star that glints, a coin that turns, something to wait with and a click that bursts
    for frame in range(4):
        icon("star", frame, 1, GOLD)
        for step in range(-5, 6):
            x, y = frame * 16 + 2 + frame * 3 + step // 2, 16 + 7 - step
            if page.rows[y][x][3] and page.rows[y][x] != INK and frame:
                page.put(x, y, WHITE)
        half = [6, 4, 1, 4][frame]
        for row in range(13):
            side = round(half * math.sqrt(max(0.0, 1 - ((row - 6) / 6.5) ** 2)))
            x, y = (4 + frame) * 16 + 8, 17 + row
            page.box(x - side - 1, y, 2 * side + 2, 1, INK)
            if row not in (0, 12):
                page.box(x - side, y, 2 * side, 1, GOLD["a"])
                page.put(x - side, y, GOLD["l"])
        for dot in range(8):
            angle = math.tau * dot / 8
            x, y = (8 + frame) * 16 + 7 + round(5 * math.cos(angle)), 16 + 7 + round(5 * math.sin(angle))
            page.box(x, y, 2, 2, WHITE if (dot - 2 * frame) % 8 < 2 else rgb("7b879c"))
        for dot in range(8):
            angle, reach = math.tau * dot / 8, 1 + 2 * frame
            page.put((12 + frame) * 16 + 8 + round(reach * math.cos(angle)), 24 + round(reach * math.sin(angle)), GOLD["l"])

    # The round buttons, one as it sits and two of it going down
    letters = [("A", GREEN), ("B", RED), ("X", BLUE), ("Y", GOLD)]
    shapes = [("cross", BLUE), ("circle", RED), ("square", GOLD), ("triangle", GREEN)]
    for index in range(4):
        for frame in range(3):
            x = (index * 3 + frame) * 16
            down = 1 if frame else 0
            name, colors = letters[index]
            colors = colors if frame < 2 else {**colors, "a": colors["s"]}
            disc(page, x, 32, 15, colors, down)
            page.draw(x + 5, 36 + down, [row.replace("#", "w") for row in letter(name)], colors)
            name, colors = shapes[index]
            disc(page, x, 48, 15, {**grey, "a": grey["a"] if frame < 2 else grey["s"]}, down)
            page.draw(x + 4, 52 + down, [row.replace("a", "l") for row in ICONS[name]], colors)

    # The pad for the thumb and the sticks
    for x, y in [(192, 32), (208, 32)]:
        page.plate(x + 5, y + 1, 6, 14, INK)
        page.plate(x + 1, y + 5, 14, 6, INK)
        page.box(x + 6, y + 2, 4, 12, STEEL["a"])
        page.box(x + 2, y + 6, 12, 4, STEEL["a"])
    page.box(214, 34, 4, 5, RED["a"])
    for index, (x, y) in enumerate([(224, 32), (240, 32), (224, 48), (240, 48)]):
        rows = turned(ICONS["arrow"], index)
        left, top = middle(rows)
        page.draw(x + left, y + top, rows, STEEL)

    # Keys, each as it sits and pressed, and the mouse
    for index, name in enumerate("WASDEQ"):
        cap(page, index * 32, 64, 16, name, False)
        cap(page, index * 32 + 16, 64, 16, name, True)
    cap(page, 0, 80, 48, "", False)
    cap(page, 48, 80, 48, "", True)
    page.box(16, 87, 16, 1, INK)
    page.box(64, 88, 16, 1, INK)
    for index in range(3):
        x = 192 + index * 16
        page.plate(x + 2, 64, 12, 16, INK, 2)
        page.plate(x + 3, 65, 10, 14, STEEL["l"], 1)
        page.box(x + 3, 70, 10, 1, INK)
        page.box(x + 7, 65, 2, 5, INK)
        if index:
            page.box(x + (3 if index == 1 else 9), 66, 4, 4, RED["a"])

    # Something to put round whatever is picked, white so that it takes a tint
    for x, y, across, along in [(96, 80, 1, 1), (117, 80, -1, 1), (96, 101, 1, -1), (117, 101, -1, -1)]:
        for step in range(7):
            for thick in range(2):
                page.put(x + across * step, y + along * thick, WHITE)
                page.put(x + across * thick, y + along * step, WHITE)
    return page


# ---- Blocks ----

RAMPS = {
    "blue": ("8cc4ff", "3a7bd5", "28569c", "1c2f55"),
    "red": ("ffa3a0", "d6494c", "9b2f3a", "4a1a25"),
    "yellow": ("fff0ad", "f2c230", "bd8c17", "5a430f"),
    "grey": ("ffffff", "c3cad6", "8d97a8", "3b4152"),
    "white": ("ffffff", "e8ecf3", "aab3c2", "3b4152"),
    "wood": ("dca977", "a86f42", "754626", "3d2413"),
    "moss": ("b4d484", "6f9a4a", "4a6b32", "263a1b"),
}


def ramp(name):
    return [rgb(color) for color in RAMPS[name]]


def raised(page, x, y, width, height, colors, pressed=False, cut=1):
    """A button: an edge, a face with a light line on top and a lip below it that is gone when it is pressed."""
    light, face, shade, edge = colors
    top = 2 if pressed else 0
    page.plate(x, y + top, width, height - top, edge, cut)
    page.plate(x + 1, y + 1 + top, width - 2, height - 2 - top, shade, max(cut - 1, 0))
    lip = 1 if pressed else 3
    page.plate(x + 1, y + 1 + top, width - 2, height - 2 - lip - top + 1, face, max(cut - 1, 0))
    page.box(x + 1 + cut, y + 1 + top, width - 2 - 2 * cut, 1, light)


def hollow(page, x, y, width, height, edge, inside=CLEAR, cut=1, thick=1):
    page.plate(x, y, width, height, edge, cut)
    page.plate(x + thick, y + thick, width - 2 * thick, height - 2 * thick, inside, max(cut - thick, 0))


def lit(colors):
    light, face, _, edge = colors
    mixed = tuple((a * 2 + b) // 3 for a, b in zip(face, light))
    return light, mixed, face, edge


def buttons(theme):
    page = Picture(512, 40)
    for state in range(4):
        at = state * 128
        plain = ramp(theme)
        colors = lit(plain) if state == 1 else plain
        light, face, _, edge = colors
        pressed = state == 2
        # Blue with a hint of the theme behind it, for what is only an outline
        dark = tuple(c // 4 for c in face[:3]) + (255,)
        if state == 3:
            colors = (WHITE, light, face, edge)
        raised(page, at + 1, 1, 24, 18, colors, pressed)
        raised(page, at + 27, 1, 24, 18, colors, pressed, 4)
        hollow(page, at + 53, 1, 24, 16, [CLEAR, face[:3] + (90,), face[:3] + (140,), face][state], [CLEAR, face[:3] + (90,), face[:3] + (140,), face][state])
        hollow(page, at + 79, 1, 24, 16, WHITE if state == 3 else light if state == 1 else face, dark)
        raised(page, at + 105, 1, 18, 18, (WHITE, rgb("e8ecf3") if state != 1 else WHITE, rgb("aab3c2"), INK), pressed)
        for x in (1, 23):
            page.plate(at + x, 21, 20, 16, edge, 3)
            page.box(at + x, 28, 20, 7, edge)
            page.plate(at + x + 1, 22, 18, 14, face if state else colors[2], 2)
            page.box(at + x + 1, 28, 18, 7, face if state else colors[2])
            page.box(at + x, 35, 20, 2, CLEAR)
        hollow(page, at + 45, 21, 28, 16, light if state else face, dark)
        page.draw(at + 62, 26, turned(["..a..", ".aaa.", "aaaaa"], 2), {"a": WHITE})
        page.draw(at + 75, 21, ICONS["cross"], {"a": WHITE if state else light})
    return page


def panels(theme):
    page = Picture(128, 48)
    light, face, shade, edge = ramp(theme)
    dark = tuple(c // 5 + 10 for c in face[:3]) + (245,)
    hollow(page, 1, 1, 24, 24, face, dark)
    hollow(page, 27, 1, 32, 24, edge, face)
    hollow(page, 29, 5, 28, 17, edge, dark, 0)
    page.box(29, 2, 28, 1, light)
    hollow(page, 61, 1, 24, 24, shade, dark)
    page.box(62, 18, 22, 6, shade)
    hollow(page, 87, 1, 24, 24, face, CLEAR, 1, 2)
    page.plate(1, 27, 32, 11, edge)
    page.plate(2, 28, 30, 9, face, 0)
    page.box(2, 28, 30, 1, light)
    hollow(page, 35, 27, 16, 16, shade, rgb("14151d"))
    hollow(page, 53, 27, 16, 16, edge, rgb("14151d"))
    hollow(page, 71, 27, 16, 16, light, face)
    return page


def form(theme):
    page = Picture(128, 48)
    light, face, shade, edge = ramp(theme)
    dark = rgb("14151d")
    hollow(page, 1, 1, 10, 10, shade, dark)
    hollow(page, 13, 1, 10, 10, light, dark)
    hollow(page, 25, 1, 10, 10, edge, face)
    page.draw(27, 2, [row[:7] for row in ICONS["check"]], {"a": WHITE})
    hollow(page, 37, 1, 10, 10, edge, face)
    page.box(40, 5, 4, 2, WHITE)
    for index, (ring, dot) in enumerate([(shade, None), (light, None), (shade, face)]):
        x = 49 + index * 12
        hollow(page, x, 1, 10, 10, ring, dark, 3)
        if dot:
            page.plate(x + 3, 4, 4, 4, dot, 1)
    for index, name in enumerate(["check", "cross", "plus", "minus"]):
        x = 1 + index * 13
        disc(page, x, 13, 12, {"o": edge, "l": face, "a": face})
        page.draw(x + 2, 15, ICONS[name], {"a": WHITE if theme != "white" else INK})
    hollow(page, 53, 13, 32, 8, edge, dark, 2)
    raised(page, 87, 13, 10, 10, (light, face, shade, edge), False, 2)
    hollow(page, 1, 27, 32, 10, edge, dark, 1)
    page.box(35, 27, 12, 6, face)
    page.box(35, 27, 12, 2, light)
    colors = {"o": edge, "a": light}
    for index, (x, y) in enumerate([(49, 27), (79, 27), (60, 27), (71, 27)]):
        page.draw(x, y, turned(ICONS["arrow"], index), colors)
    hollow(page, 87, 27, 16, 16, light)
    return page


def blocks():
    themes = ["blue", "red", "yellow", "grey"]
    write(aseprite([(theme, buttons(theme)) for theme in themes]), "skins", "blocks", "buttons.aseprite")
    write(aseprite([(theme, panels(theme)) for theme in themes]), "skins", "blocks", "panels.aseprite")
    write(aseprite([(theme, form(theme)) for theme in ["blue", "red", "white"]]), "skins", "blocks", "form.aseprite")
    write(aseprite([("art", icons())]), "skins", "blocks", "icons.aseprite")


# ---- Patches ----

def patches():
    def art(theme):
        page = Picture(72, 32)
        colors = ramp(theme)
        for index, look in enumerate([colors, lit(colors), colors, (WHITE, colors[0], colors[1], colors[3])]):
            raised(page, 1 + index * 17, 1, 16, 12, look, index == 2)
        light, _, shade, edge = colors
        hollow(page, 1, 14, 16, 16, edge, shade)
        for x, y in [(4, 17), (11, 17), (4, 24), (11, 24)]:
            page.put(x, y, light)
        hollow(page, 18, 14, 16, 16, edge, CLEAR, 1, 2)
        raised(page, 35, 14, 16, 9, colors)
        return page

    write(aseprite([(theme, art(theme)) for theme in ["wood", "moss"]]), "skins", "patches", "art.aseprite")


# ---- Glass ----

def over(under, color, part):
    """A color laid over another, as much of it as said."""
    alpha = color[3] / 255 * part
    whole = alpha + under[3] / 255 * (1 - alpha)
    if whole <= 0:
        return CLEAR
    mixed = [round((c * alpha + u * under[3] / 255 * (1 - alpha)) / whole) for c, u in zip(color[:3], under[:3])]
    return tuple(mixed) + (round(whole * 255),)


def pane(page, x, y, width, height, radius, color, ring=None, thick=3.0):
    """A box with round corners and soft edges, or only its ring."""
    for row in range(y, y + height):
        for column in range(x, x + width):
            across = abs(column + 0.5 - x - width / 2) - width / 2 + radius
            along = abs(row + 0.5 - y - height / 2) - height / 2 + radius
            away = math.hypot(max(across, 0), max(along, 0)) + min(max(across, along), 0) - radius
            inside = min(max(0.5 - away, 0), 1)
            if color:
                page.rows[row][column] = over(page.rows[row][column], color, inside)
            if ring:
                edge = min(max(0.5 - (abs(away + thick / 2) - thick / 2), 0), 1)
                page.rows[row][column] = over(page.rows[row][column], ring, edge)


def smooth(page, x, y, rows, colors, size=64):
    """A drawing made of letters, drawn large with soft edges."""
    left, top = middle(rows)
    small = Picture(18, 18)
    small.draw(left + 1, top + 1, rows, colors)
    for row in range(size):
        for column in range(size):
            u, v = (column + 0.5) * 16 / size + 0.5, (row + 0.5) * 16 / size + 0.5
            c, r = int(u), int(v)
            total, sums = 0.0, [0.0, 0.0, 0.0]
            for dy in (0, 1):
                for dx in (0, 1):
                    pixel = small.rows[min(r + dy, 17)][min(c + dx, 17)]
                    part = abs(1 - dx - (u - c)) * abs(1 - dy - (v - r)) * pixel[3] / 255
                    total += part
                    sums = [s + p * part for s, p in zip(sums, pixel)]
            if total > 0:
                color = tuple(min(255, round(s / total)) for s in sums) + (255,)
                page.rows[y + row][x + column] = over(page.rows[y + row][x + column], color, min(max(total * 3 - 1, 0), 1))


def glass():
    def art(theme):
        page = Picture(512, 384)
        _, face, shade, _ = ramp(theme)
        slate, mist = rgb("2e3347"), (255, 255, 255, 150)

        def at(column, row):
            return column * 64 + 2, row * 64 + 2

        def plate(column, row, radius, color, ring=None, height=60, thick=3.0):
            x, y = at(column, row)
            pane(page, x, y, 60, height, radius, color, ring, thick)

        def drawn(column, row, name, colors, turns=0):
            smooth(page, column * 64, row * 64, turned(ICONS[name], turns), colors)

        for column, (color, ring) in enumerate([(face, shade), (lit(ramp(theme))[1], shade), (shade, shade), (mist, face),
                                                (face[:3] + (28,), None), (face[:3] + (70,), None), (None, face), (WHITE, slate)]):
            plate(column, 0, 14, color, ring)
        plate(0, 1, 16, mist, face)
        plate(1, 1, 16, (255, 255, 255, 215), face, thick=5.0)
        plate(2, 1, 16, None, face, thick=5.0)
        plate(3, 1, 10, face)
        plate(4, 1, 10, (255, 255, 255, 90), shade)
        plate(5, 1, 14, face)
        smooth(page, 320, 64, ICONS["check"], {"a": WHITE})
        plate(6, 1, 14, mist, shade)
        plate(7, 1, 30, face)
        pane(page, 7 * 64 + 20, 64 + 20, 24, 24, 12, WHITE)
        plate(0, 2, 30, mist, shade)
        pane(page, 66, 128 + 22, 60, 20, 10, (255, 255, 255, 120), shade)
        plate(2, 2, 30, WHITE, face, thick=5.0)
        pane(page, 194, 128 + 16, 60, 32, 12, (255, 255, 255, 120), shade)
        pane(page, 258, 128 + 20, 60, 24, 9, face)
        plate(5, 2, 14, None, WHITE, thick=5.0)
        for column, name in [(6, "check"), (7, "cross")]:
            plate(column, 2, 30, face)
            smooth(page, column * 64, 128, ICONS[name], {"a": WHITE})
        soft = {"o": face, "a": face}
        for turns in range(4):
            drawn(turns, 3, "arrow", soft, turns)
        drawn(4, 3, "heart", {**RED, "o": RED["s"]})
        drawn(5, 3, "star", {**GOLD, "o": GOLD["s"]})
        drawn(6, 3, "lock", GOLD)
        drawn(7, 3, "sword", STEEL)
        drawn(0, 4, "shield", BLUE)
        for column, name, colors in [(1, "A", GREEN), (2, "B", RED), (3, "X", BLUE), (4, "Y", GOLD)]:
            plate(column, 4, 30, colors["a"], colors["s"])
            smooth(page, column * 64, 256, [row.replace("#", "w") for row in letter(name)], colors)
        plate(5, 4, 30, slate)
        smooth(page, 320, 256, ICONS["cross"], {"a": BLUE["l"]})
        pane(page, 6 * 64 + 22, 256 + 4, 20, 56, 5, slate)
        pane(page, 6 * 64 + 4, 256 + 22, 56, 20, 5, slate)
        for column in (0, 1):
            x, y = at(column, 5)
            pane(page, x, y, 60 if column == 0 else 124, 60, 12, rgb("aab3c2"), slate)
            pane(page, x + 3, y + 3, 54 if column == 0 else 118, 46, 9, WHITE)
        smooth(page, 0, 317, [row.replace("#", "o") for row in letter("W")], STEEL)
        pane(page, 100, 340, 56, 6, 3, slate)
        for column in (3, 4):
            pane(page, column * 64 + 12, 322, 40, 60, 18, WHITE, slate)
            pane(page, column * 64 + (16 if column == 3 else 34), 327, 14, 20, 6, RED["a"])
        plate(7, 4, 30, None, slate)
        smooth(page, 448, 256, ICONS["arrow"], {"o": slate, "a": slate})
        return page

    write(aseprite([(theme, art(theme)) for theme in ["blue", "red"]]), "skins", "glass", "art.aseprite")


if __name__ == "__main__":
    font()
    blocks()
    patches()
    glass()
