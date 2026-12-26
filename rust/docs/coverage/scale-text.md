# Horizon 2D `text_scale` parity and root-cause report

## Root cause (verified from source)

The app-wide ~20–34% text-scale overshoot in Rust came from two exact mismatches between C# and Rust (not a 96 vs 72 DPI mismatch and not a global multiplier):

1. **`font.size` unit mismatch (`ascent - descent` vs `units_per_em`)**:
   - C# `DistanceFieldFont.BuildFromTrueTypeData` (`Horizon/Rendering/2D/Text/DistanceFieldFont.cs:153-160`) and `GlyphOutlines` (`Horizon/Rendering/2D/Text/GlyphOutlines.cs:87,369`) scale TrueType fonts with `stbtt_ScaleForPixelHeight(info, emSize)`, which divides by **`ascent - descent`** (not `units_per_em`).
   - `UISkin.Loading.cs:362-380` passes `font.size` straight through to `UIFont` (`flat/skin.hor:25`: `size: 96` for `inter.ttf`; `adventure`/`kenney`/`retro_windows`/`scifi`: `size: 55` for `cascadia_mono.ttf`).
   - `UIDrawList.Text.cs:150` renders at `GlyphAtlas.SizeOf(font.Field.EmSize * scale * pixels)`, so `line_height = font.size * scale` and effective `em_px = font.size * scale * (units_per_em / (ascent - descent))`.
   - Rust `horizon_graphics::Font` (`crates/horizon-graphics/src/font.rs:862-875,1312`) interprets `px` as **pixels per em** (`scale = px / units_per_em`).

| Shipped TTF | `upem` | `hhea` (asc, desc, gap) | `asc - desc` | `upem / (asc - desc)` | Old Rust overshoot | Example `font.size * scale` -> exact `em_px` |
| --- | ---: | --- | ---: | ---: | ---: | --- |
| `inter.ttf` | 2048 | `(1984, -494, 0)` | 2478 | `0.826473` | **+21.00%** | `96 * 0.13 = 12.48` -> **`10.3144 px`** |
| `cascadia_mono.ttf` | 2048 | `(1900, -480, 0)` | 2380 | `0.860504` | **+16.21%** | `55 * 0.40 = 22.00` -> **`18.9311 px`** |
| `hack.ttf` | 2048 | `(1901, -483, 0)` | 2384 | `0.859060` | **+16.41%** | `96 * 0.15 = 14.40` -> **`12.3705 px`** |

2. **Double-scaling and readback skew on compounding controls**:
   - `Button` (`controls.rs:1510-1536`), `Toggle` (`controls.rs:3025-3044`), and `TextBox` (`controls.rs:1910-1916,2267`) multiply `label_scale` / `text_scale` by `self.body_px` (`theme.text_size(14.0, TextRole::Body)`).
   - `Table` (`choices.rs:1322`, `lists.rs:775-781`), `FormPanel` (`forms.rs:327-334,1322-1329`), and `TabStripView` (`lists.rs:1194,1443`) multiply `text_scale` by `theme_text` (`theme.text_ratio(13.0, TextRole::Body)`).
   - `layout_script.rs`, `layout_script/kinds.rs`, `layout_script/properties.rs`, and `layout_script/live.rs` previously divided/multiplied by hardcoded `14.0` or `13.0` (and `TabStripView` used `14.0` instead of `TAB_TEXT = 13.0`). Under a flat skin (`size: 96`, `text_scale: 0.15`), `Table` compounded to `15.95 px` em instead of `11.90 px` (**+34.0%**).

## Independent paired screenshot verification

Measured directly on `C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\runner\runs\20261220-165727\images\sales-dashboard\sales-dashboard-shot1-side-by-side.png` (`1440x900` C# left, `1440x900` Rust right):

| Element | C# measured | C# formula prediction | Old Rust measured | Old Rust prediction |
| --- | --- | --- | --- | --- |
| `Annual Recurring Revenue` (`text_scale: 0.13`, `dashboard.layout.hor:41`) | `w = 129 px`, solved Inter `em = 10.20 px` (`78.46 * 0.13`) | `10.314 px` (`79.34 * 0.13`, width `129.75 px`) | `w = 156 px`, solved Inter `em = 12.40 px` (`95.38 * 0.13`) | `12.480 px` (`96.00 * 0.13`, width `156.50 px`) |
| `Monthly Bookings vs Target ($K)` (`text_scale: 0.16`, `dashboard.layout.hor:68`) | (clipped/merged in auto-scan box) | `12.695 px` (`79.34 * 0.16`) | `w = 237 px`, solved Inter `em = 15.20 px` (`95.00 * 0.16`) | `15.360 px` (`96.00 * 0.16`) |
| `$4.82M ARR` readout (`text_scale: 0.24`, `unit_scale: 0.13`) | `w = 93 px` | `19.04 px` / `10.31 px` | `w = 93 px` | Compensated by `examples/sales_dashboard.rs:217-218` (`* 80.`) |

Note on `comparisons.md` section 15's `9.4 px` (`72.3 * 0.13`): independent re-measurement of the actual `Annual Recurring Revenue` ink box in the C# half gives `w = 129 px` (`em = 10.20 px`, `78.46 * 0.13`), matching `96 * (2048 / 2478) = 79.34` within 1 px rounding. There is no 72 DPI factor in C# `Horizon.UI`.

## Changes made (owned files only)

- `crates/horizon-ui/src/layout_script.rs`:
  - `LayoutHost::text_px`: delegates directly to `crate::theme::authored_height_to_em(f32::from(size) * factor, &self.ui.font)` (reusing the theme owner's shared helper — zero duplicated conversion or double-conversion). Bitmap skins (no `font.size`) and bare UI fall back to `scaled(base, factor)` against `0.4` unchanged.
  - Added `LayoutHost::theme_denom(base, theme_base)`, `relative_text_scale(base, theme_base, scale)`, and `relative_to_script(base, theme_base, ratio)` so construction, mutation, and readback cancel `theme.text_ratio(theme_base, TextRole::Body)` cleanly both before and after `Theme::text_size` populates `font_height_ratio`.
  - `make_button`: resolves `region = self.region_of("button", props)?` and calls `button.set_flat(region.ends_with("_flat"))` using the theme owner's `Button::set_flat(bool)` API, matching C# `Button.cs:19,312,432`.
- `crates/horizon-ui/src/layout_script/kinds.rs`:
  - `make_tab_strip`: switched from `self.text_px(14.0, scale) / 14.0` to `self.relative_text_scale(13.0, 13.0, scale)` (matching `TAB_TEXT = 13.0` and `lists.rs:1443`).
- `crates/horizon-ui/src/layout_script/properties.rs`:
  - `set_control_property`: `TextBox` and `Button` use `self.relative_text_scale(14.0, 14.0, raw_scale)`; `TabPanel` resets to `0.0` when `raw_scale <= 0.0` (matching `live.rs:341-348`).
  - `get_control_property`: `TextBox` and `Button` use `self.relative_to_script(14.0, 14.0, ...)`.
- `crates/horizon-ui/src/layout_script/live.rs`:
  - Fixed `E0282` (`let scale: Result<f32, String> = ...`) across `Toggle`, `TabStripView`, `Table`, and `FormPanel`.
  - `set_live_property` / `get_live_property`: `Toggle` (`14.0, 14.0`), `TabStripView` (`13.0, 13.0`), `Table` (`13.0, 13.0`), and `FormPanel` (`14.0, 13.0`) use `relative_text_scale` / `relative_to_script` for exact authored-unit roundtrips.
- `crates/horizon-ui/tests/sonnet_scripted_properties.rs`:
  - `frames::a_caption_is_the_size_of_the_font_of_the_skin_the_ui_has_when_the_layout_loads`: replaced raw `96.0 * factor` em comparison (which encoded the old em/height bug) **without weakening assertions**: asserts loaded Inter face ratio matches fixed known TTF constants (`2478.0 / 2048.0`), `label.size` equals independently derived `(96.0 * factor) * (2048.0 / 2478.0)` within `1e-3`, `ui.font.line_height(label.size)` equals the exact original authored **`96.0 * factor`** within `1e-3` across default `body` (`0.15`) and explicit `caption`/`small` (`0.13`, `0.12`), ordering holds, and bare UI preserves default `Label::new("").size` and explicit `0.4` pixel-skin ratio (`< 6.0`).
  - `the_buttons_toggles_sliders_and_labels_take_what_the_controls_gained`: added `button_flat`, `nav_flat`, trimmed `"  button_flat  "`, and default/primary non-flat assertions via `Button::flat()`.
- `crates/horizon-ui/tests/text_scale_reference.rs`:
  - 6 CPU-only tests covering `inter.ttf`, `cascadia_mono.ttf`, `hack.ttf` ratios/line heights/baselines, `SalesDashboard` ARR label width (~`129.75 px`), `LayoutOptions::skin` / bitmap / bare UI fallbacks, non-compounding controls, wrapping height and `(ui_scale, display_scale)` invariance, and full construction + mutation + readback roundtrips across 14 controls and 4 font/DPI combinations (`inter_1x`, `inter_1.25x`, `cascadia_1.5x2`, `hack_1x`).

## Verification commands and results

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, free physical/virtual memory checked before each invocation (`9.64`–`13.81 GiB` free). Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\scaleCommon\`.

| Step | Command | Result | Log |
| --- | --- | --- | --- |
| Previous blocker | `cargo test -p horizon-ui --locked --test text_scale_reference --test sonnet_scripted_properties --no-fail-fast` | exit 101 (`live.rs:614` E0282 — fixed immediately) | `01-native-tests.log` |
| Native focused | `cargo test -p horizon-ui --locked --test text_scale_reference --test sonnet_scripted_properties --no-fail-fast` | **EXIT 0**: `sonnet_scripted_properties` **61/61 PASS**; `text_scale_reference` **6/6 PASS** | `02-native-tests.log` |
| Wasm check | `cargo check -p horizon-ui --locked --target wasm32-unknown-unknown --test text_scale_reference --test sonnet_scripted_properties` | **EXIT 0** (0 errors, 7 pre-existing lib warnings) | `03-wasm-check.log` |

Earlier (prior pass, unchanged files): `script_screen_contracts` **4/4 PASS** and `skin_pack` **17/17 PASS** (`manual-next\textScale\06-existing-ui-tests.log`).

Crosswalk rows: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\scaleCommon.csv` (exact `docs/coverage/crosswalk/manual-mappings.csv` header, exact `package|it:target|module::test` keys, `read+executed` only for executed tests, `partial` where paint/GPU/pixel checks remain deferred).

## Remaining gaps / handoffs

- **No GPU/desktop re-capture in this pass**: re-run the paired desktop comparison after the theme/samples/flat-button batch lands to visually verify `SalesDashboard` row counts, `AcrylicBank` flat sidebar/filter buttons, `Counterparty` clipping, and `SystemMonitor` tree labels.
- **Samples (`examples/acrylic_bank.rs:214-215`, `sales_dashboard.rs:217-218`, `system_monitor.rs:304`)**: outside our ownership; still carry hardcoded `* 80.` / `FLAT_EM * scale` workarounds for `Readout` that can move to `theme::authored_height_to_em`.
- **Pre-existing warning in `controls.rs:1371`**: `value assigned to ink is never read` (theme owner's file, not edited).
- **Subtle non-scale metric differences**: `GlyphOutlines.cs:232` vertical-only `Hinted(scale)` (`0.88..1.12`) and `DistanceFieldFont.cs:158-159` integer rounding of `LineHeight`/`Base` at `EmSize` differ slightly from `fontdue`'s unhinted float metrics (documented in `typography.md`).
- **Ready for freeze** for all assigned paths (`layout_script.rs`, `layout_script/*.rs`, `tests/text_scale_reference.rs`, `tests/sonnet_scripted_properties.rs`, `docs/coverage/scale-text.md`).
