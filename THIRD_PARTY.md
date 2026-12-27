# Third-party material

The MIT licence in [LICENSE](LICENSE) covers the source code of Horizon. Art, fonts, models, sounds and other assets keep the licences of their authors and aren't covered by it, unless this file says so.

What is listed here isn't ours and keeps its own licence. If a file has a licence of its own beside it, that one counts.

## Fonts, in `Horizon/Assets/fonts`

| Font | By | Licence |
|---|---|---|
| Cascadia Mono | Microsoft Corporation | SIL Open Font License 1.1 |
| Codicons 0.0.36 | Microsoft Corporation | CC BY 4.0 |
| Devicon 2.16.0 | Devicon contributors | MIT. The logos are trademarks of their owners |
| Hack 3.003 | Source Foundry Authors | MIT, and the Bitstream Vera License for what comes from Bitstream Vera |
| Inter 4.1 | Rasmus Andersson | SIL Open Font License 1.1 |
| KaTeX 0.19.4, 19 of its 20 fonts | Design Science, Inc., Khan Academy | SIL Open Font License 1.1 |

Copyright notices and licences are in the folder of each of these fonts. The bitmap fonts `klaxon_mono` and `vcr_mono`: used under a licence held by the author of this repository, not covered by MIT.

## Skins, in `Horizon/Assets/uix`

| Skin | Made from | By | Licence |
|---|---|---|---|
| `adventure` | [UI Pack - Pixel Adventure](https://kenney.nl/assets/ui-pack-pixel-adventure) | Kenney | CC0 1.0 |
| `dead_revolver`, and the icons that other skins take from it | [Pixel UI & HUD](https://deadrevolver.itch.io/pixel-ui-hud-pack) | Dead Revolver | Used under a licence held by the author of this repository, not covered by MIT |
| `dead_revolver`, the three `gdb-` files | [Gamepad UI](https://greatdocbrown.itch.io/gamepad-ui) | greatdocbrown | CC0 1.0 |
| `dragon` | [Tiny RPG - Dragon Regalia GUI](https://opengameart.org/content/tiny-rpg-dragon-regalia-gui) | tiopalada | CC0 1.0 |
| `ink` | [Generic Dark Pixel UI](https://flatus.itch.io/generic-dark-pixel-ui) | Flatus | CC0 1.0 |
| `ink` | [Fantasy UI Borders](https://opengameart.org/content/fantasy-ui-borders) | Kenney | CC0 1.0 |
| `kenney` | [UI Pack](https://kenney.nl/assets/ui-pack) | Kenney | CC0 1.0 |
| `retro_windows` | [Retro Windows GUI](https://comp3interactive.itch.io/retro-windows-gui) | Comp-3 Interactive | No licence file. The author writes "Just use it however you like, credit isn't required but always appreciated." |
| `scifi` | [UI Pack - Sci-Fi](https://kenney.nl/assets/ui-pack-sci-fi), [Input Prompts](https://kenney.nl/assets/input-prompts), [Game Icons](https://kenney.nl/assets/game-icons), [Board Game Icons](https://kenney.nl/assets/board-game-icons) | Kenney | CC0 1.0 |

## Images

| Where | Made from | By | Licence |
|---|---|---|---|
| `Horizon/Assets/foliage` | Textures of [Poly Haven](https://polyhaven.com/license), listed in `PROVENANCE.md` there | Poly Haven | CC0 1.0 |
| `Horizon.Testing/Assets/examples/village` | [Tiny RPG Town](https://ansimuz.itch.io/tiny-rpg-town) | Luis Zuno (ansimuz) | CC0 1.0 |
| `Horizon.Testing/Assets/examples/village/interior.png` | [AxulArt's Basic Top-down Interior](https://axulart.itch.io/axularts-basic-top-down-interior), turned from a palette image into colors | AxulArt | CC BY 4.0 |

## Code

| Where | What | By | Licence |
|---|---|---|---|
| `rust/vendor/wgpu-hal` | wgpu-hal 31.0.1 with changes that `rust/vendor/README.md` lists | The gfx-rs developers | MIT or Apache-2.0 |
| `rust/crates/horizon-syntax/grammars` | Grammars of Visual Studio Code and its sources, each named in `NOTICE.md` there | Microsoft Corporation and others | As `NOTICE.md` says |
| `rust/crates/horizon-graphics/vendor/dxc` | `dxcompiler.dll`, the DirectX shader compiler of the Windows SDK | Microsoft Corporation | Terms of the Windows SDK, `x64/LICENSE.rtf` |
| `rust/crates/horizon-graphics/src/effects/fsr1_easu.wgsl`, `fsr1_rcas.wgsl` | Port of FidelityFX Super Resolution 1 | Advanced Micro Devices, Inc. | MIT, in the files |
| `rust/crates/horizon-graphics/src/effects/cas.wgsl` | Port of FidelityFX Contrast Adaptive Sharpening | Advanced Micro Devices, Inc. | MIT, below |
| `rust/crates/horizon-graphics/src/effects/gsr1.wgsl` | Port of Snapdragon Game Super Resolution 1 | Qualcomm Innovation Center, Inc. | BSD-3-Clause, in the file |
| `rust/crates/horizon-math/tests/formulas.txt` | The list of formulas that [RaTeX](https://github.com/erweixin/RaTeX) compares with KaTeX | The RaTeX contributors | MIT |
| `rust/crates/horizon-graphics/src/font_raster.rs` | Changed parts of [fontdue](https://github.com/mooman219/fontdue) 0.9 | Joe C (mooman219) | MIT, Apache-2.0 or Zlib |

### FidelityFX Contrast Adaptive Sharpening

> Copyright (c) 2017-2019 Advanced Micro Devices, Inc. All rights reserved.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Crates

The programs are built with crates from [crates.io](https://crates.io). They aren't part of this repository and keep their own licences: MIT, Apache-2.0 (also with the LLVM exception), BSD-2-Clause, BSD-3-Clause, ISC, Zlib, BSL-1.0, Unlicense, MIT-0, CC0-1.0, Unicode-3.0 and, for `boolmesh` and `nucleo-matcher`, MPL-2.0. Where a crate offers several licences, one of these is taken. None of them is linked under the GPL or the AGPL.

This lists each crate with its version and licence:

```
cd rust
cargo tree --workspace --all-features --target all --prefix none --format "{p} {l}"
```
