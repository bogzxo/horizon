# Built-in tree maps

These maps are embedded in `Horizon.dll` (logical names `Horizon.Foliage.<file>`) and read by
`Rendering/3D/Foliage/FoliageTreeAtlas.cs`. Nothing is downloaded at run time.

All sources are from [Poly Haven](https://polyhaven.com/license), released under
[CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/): no attribution is required. Credit is given anyway.

## Files

| File | Size | SHA-256 | Made from |
| --- | --- | --- | --- |
| `tree_bark.jpg` | 512², sRGB | `d70602dac28d4306b12b30e541abcde30f98c09ebec3caf221e67370fff2d57a` | bark_brown_02 diffuse, box-filtered 2:1, mean luminance set to 0.12 linear |
| `tree_bark_normal.jpg` | 512², linear, OpenGL (+Y) | `643b9495fc47a9a13629a02f63e97e51ab2e0ca3976be3a9c207700422d0dca0` | bark_brown_02 nor_gl, averaged 2:1 and renormalised |
| `tree_leaves.jpg` + `tree_leaves_alpha.png` | 1024², 2×2 tiles | `7f033b5a177e03d92aa08fe04f55e18bfa640a18fd4be3bcf8b02a3ba8884596` / `87e33e0e15cc3ca94357c38a8e968c44a36071d21214b14a79d204442d702045` | three alternate-leaved sprays and one dense cluster, composed from the eight whole leaves of island_tree_02 (leaves diff + alpha) |
| `tree_needles.jpg` + `tree_needles_alpha.png` | 1024², 2×2 tiles | `85d4371382f13cacdd24a8c3f1e73be94b6b89f8317c8b9d7b16431176c4cad2` / `7e76d6bad8b956b2cbdd0b792821f9389b76164f086974c75f0a7b0d15a9b362` | four boughs on a woody stem, each layered from sprays with the back ones shaded darker: two of fir, one of pine, and a dense ten-spray fir bough for the far LOD, from the five largest fir sprays of fir_tree_01 and the needle branch of pine_tree_01 (twig diff + alpha) |

The hashes above are for the files as first baked. If you re-bake, the tool prints the new ones; update the table.

Colour is graded once per atlas, with one per-channel gain, so that the covered texels average a plausible linear
albedo. Leaves average about (0.06, 0.10, 0.03), needles about (0.04, 0.07, 0.03). The engine tints each card with
vertex colour on top of that, for species, depth in the crown and sky exposure.

The colour of every transparent texel is dilated from the nearest covered texel within its own tile, so filtering and
mips never pull in a dark fringe. The alpha mips are built at load time by `AlphaCoverage.BuildMipChain`, which
preserves coverage at one 0.5 cutoff.

Spray stems sit on the bottom row of each tile, centred. `FoliageTreeAtlas.LeafTileRects` and `NeedleTileRects` hold
each spray's tight rectangle, measured from these alpha maps.

## Sources (Poly Haven, CC0)

| Asset | Authors | File | MD5 (as listed by api.polyhaven.com) |
| --- | --- | --- | --- |
| [bark_brown_02](https://polyhaven.com/a/bark_brown_02) | Rob Tuytel | https://dl.polyhaven.org/file/ph-assets/Textures/jpg/1k/bark_brown_02/bark_brown_02_diff_1k.jpg | `6669cca520594bdca19f94084984ab72` |
| | | https://dl.polyhaven.org/file/ph-assets/Textures/jpg/1k/bark_brown_02/bark_brown_02_nor_gl_1k.jpg | `1cad3fe0349a44df2d4d1c2859c79920` |
| [island_tree_02](https://polyhaven.com/a/island_tree_02) | Rob Tuytel (scanning), Rico Cilliers (cleanup) | https://dl.polyhaven.org/file/ph-assets/Models/jpg/1k/island_tree_02/island_tree_02_leaves_diff_1k.jpg | `1356cbb5a5dd1318f9f2a01eddbf03e1` |
| | | https://dl.polyhaven.org/file/ph-assets/Models/png/1k/island_tree_02/island_tree_02_leaves_alpha_1k.png | `5ad9fb9a06e70c069bd3d3ba23577375` |
| [fir_tree_01](https://polyhaven.com/a/fir_tree_01) | Rob Tuytel (photography), Rico Cilliers (modelling) | https://dl.polyhaven.org/file/ph-assets/Models/jpg/1k/fir_tree_01/fir_tree_01_twig_diff_1k.jpg | `d267b1117a5d6dbbbd620bd997fb498e` |
| | | https://dl.polyhaven.org/file/ph-assets/Models/png/1k/fir_tree_01/fir_tree_01_twig_alpha_1k.png | `02ab808c8b2ff77ad9fdb2f92892db80` |
| [pine_tree_01](https://polyhaven.com/a/pine_tree_01) | Rob Tuytel (photography), Rico Cilliers (modelling) | https://dl.polyhaven.org/file/ph-assets/Models/jpg/1k/pine_tree_01/pine_tree_01_twig_diff_1k.jpg | `b6e5f4e8c228c275e5ff75cb165c2e1f` |
| | | https://dl.polyhaven.org/file/ph-assets/Models/png/1k/pine_tree_01/pine_tree_01_twig_alpha_1k.png | `641911a5a3f543911dad04ebb26e7bca` |

The bake tool reads the 1k files above, after their MD5 is checked against the Poly Haven API. It is a single-file
C# program using StbImageSharp and StbImageWriteSharp, the engine's own image libraries.
