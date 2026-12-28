# The loading screen in numbers

All numbers of the loading screen with the mark in Golden Hour. `rust/src/loading/sunrise.rs` draws it from them. `mark.py` draws the mark from the same ones, and its frames at eight steps are in `rise/` for the test that compares both. They aren't meant for the program.

`p` is the progress from 0 to 1. Colors are sRGB and are mixed in sRGB (not in linear light), as in a browser. Lengths of the screen are logical pixels, so multiply them by the scale of the display.

## 1. Screen

**Ground:** a radial gradient, its middle at 50 % of the width and 46 % of the height, its radii 60 % of the width and 50 % of the height.

| Distance from the middle | Color |
|---|---|
| 0 | `#1b1513` |
| 0.6 | `#110e0d` |
| 1 and beyond | `#0d0b0b` |

The colors are close to each other, so add noise of ±0.5 of 255 if steps show. The screen is dark in the light theme too.

**Size of the mark** `m`, a square, from the height `h` of the window or viewport, linear between the rows:

| h | 150 | 300 | 751 | 1080 | above |
|---|---|---|---|---|---|
| m | 40 | 64 | 128 | 144 | 144 · h / 1080 |

Then `m = min(m, 0.287 · width)`, which gives 112 on a window of 390 × 844. Round to whole physical pixels.

**All other sizes follow from `m`**, linear between the columns. Above 144 all of them are multiplied by `m / 144`.

| m | 40 | 64 | 112 | 128 | 144 |
|---|---|---|---|---|---|
| Name, font size | none | none | 24 | 24 | 30 |
| Name, line top below the foot of the mark | | | 26 | 24 | 30 |
| Status text, font size | 13 | 14 | 15 | 16 | 17 |
| Status text, line top below the foot of the mark | 12 | 18 | 57 | 55 | 64 |
| Progress line, top below the foot of the mark | 42 | 54 | 101 | 99 | 112 |
| Progress line, width | 96 | 180 | 220 | 280 | 320 |

- Each line of text is 20 high with the text centered in it. With Inter the baseline is at line top + 10 + 0.364 × font size.
- The progress line is 2 high.
- The whole group, from the top of the mark to the foot of the progress line, is centered in the window. Its top is at `(h − m − line top − 2) / 2`, for 1920 × 1080 at 411.
- Without a name the texts move up as in the first two columns. This depends on the height, not on `m`.

**Limits of the height `h`:**

| h | Shown |
|---|---|
| 360 and more | mark, name, status text, progress line |
| 200 to 359 | no name, "Loading textures, 71 of 80" |
| under 200 | no name, only the numbers, "71 of 80" |

For `m` from 72 to 112 the name is 20 to 24 high, with the gaps of the column for 112.

**Texts:** Inter, centered, digits of equal width so that the line doesn't move while it counts.

| | Weight | Color |
|---|---|---|
| Name | 600, letter spacing 0.01 em | `#f2ede8` |
| Status text | 400 | `#b0a8a2` |

**Progress line:** the track is white at 11 % (`#ffffff1c`) with corners of 1. The filled part is `p · width` wide, with a gradient across the filled part from `#e8641f` at the left to `#ffd159` at the right.

## 2. Mark

The drawing has a field of 62 × 62 units, so one unit is `m / 62`. Here x and y begin at the upper left corner of the field, y downwards. (`mark.py` and the SVG have the same numbers plus 1.)

| Part | Shape |
|---|---|
| Disc | middle (31, 31), radius 30. Sky and water are cut out of it |
| Sky | the disc from y = 1 to y = 33.5. The horizon is y = 33.5 |
| Gap | y = 33.5 to 37, the ground shows through |
| Water | the disc from y = 37 to y = 61 |
| Sun | circle, radius 14, middle (31, 33.5 + down), only what is above the horizon |
| Light 1 | y = 40.4 to 45, half width 15.5, round ends |
| Light 2 | y = 48 to 51.6, half width 9.5, round ends |
| Light 3 | y = 54.4 to 57, half width 4.5, round ends |

**Whole pixels:** round each y of sky, water and lights to physical pixels, `round(y · m / 62)`. At 48 px and less take the table `SNAPPED` in `mark.py` for 16, 20, 24, 32 and 48, or the finished PNG. There the lights have square ends.

## 3. Sunrise

**Sun:** `down = (1 − p) · 14` units, that is `(1 − p) · 0.2258 · m`. At 0 it touches the horizon from below and can't be seen, at 1 it is half risen.

**Lights on the water:** each grows from the middle to both sides. Half width = full half width × share.

| | Share, limited to 0 to 1 | Appears at p | Full at p |
|---|---|---|---|
| Light 1 | 1.75 p | 0.085 | 0.571 |
| Light 2 | 1.75 p − 0.375 | 0.323 | 0.786 |
| Light 3 | 1.75 p − 0.75 | 0.594 | 1 |

A light is drawn only once it is at least as wide as high, so it begins as a round point.

**Colors:** three states. Up to p = 0.5 mix from night to orange with `2p`, after that from orange to gold with `2p − 1`.

| | Night, p = 0 | Orange, p = 0.5 | Golden Hour, p = 1 |
|---|---|---|---|
| Sun | `#ff7a35` | `#fff0cf` | `#fff8df` |
| Sky, at the sun, 0 | `#8c2c1e` | `#ffd98a` | `#ffeaa0` |
| Sky, second stop | `#6e2020` at 0.36 | `#ffa64d` at 0.36 | `#ffd159` at 0.34 |
| Sky, at 0.68 | `#4e181d` | `#ec5f33` | `#fdab30` |
| Sky, outer edge, 1 | `#36121a` | `#b23440` | `#ec7f1f` |
| Water at the horizon | `#48171d` | `#b53538` | `#d65a1b` |
| Water at the foot | `#2e1015` | `#82242b` | `#a53a17` |
| Lights at the foot | `#d8552c` | `#ff9a4a` | `#ffc04d` |

- **Sky:** a radial gradient with the radii 37 to the side and 38 upwards, in units. Its middle is (31, 33.5 + down / 2), it rises half as far as the sun.
- **Water:** linear from y = 33.5 (horizon) to y = 61 (foot).
- **Lights:** linear over the same way, from the color of the sun at y = 33.5 to "Lights at the foot" at y = 61.
- The colors and the place of the second stop may be mixed first and the gradient drawn once. The error is under 1 of 255.

To check against, the colors halfway:

| p | Sun | Sky 0 | second | 0.68 | 1 | Water, horizon | Water, foot | Lights, foot |
|---|---|---|---|---|---|---|---|---|
| 0.25 | `#ffb582` | `#c68254` | `#b66336` | `#9d3c28` | `#74232d` | `#7e262a` | `#581a20` | `#ec783b` |
| 0.75 | `#fff4d7` | `#ffe295` | `#ffbc53` | `#f48532` | `#cf5a30` | `#c6482a` | `#932f21` | `#ffad4c` |

## 4. Behavior

- Sun, colors, lights and progress line all follow the same `p`. It never runs back.
- **Reduced motion:** the mark stands at p = 1. Only the progress line and the numbers move.
- On the screen within 1 s. No loading screen if loading takes less than 0.3 s.
- It fades into the first finished frame in 0.15 s.
- One status text, what is being done and how much of it: "Compiling shaders, 34 of 112". No tips and no jokes.
