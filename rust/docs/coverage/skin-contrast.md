# Skin Contrast, Button Flat Styling & Theme Text Scale (`comparisons.md` §15 Defects 1–4)

Fixes and regression coverage in `crates/horizon-ui` against C# `Horizon.UI` (`UIPalette.cs`, `UISkinTokens.cs`, `Button.cs`, `Readout.cs`, `StatusBar.cs`, `Collapsible.cs`) and the paired desktop captures under `C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\` (`bank-1100x700-side-by-side.png`, `monitor-900x600-side-by-side.png`).

## Shared Public APIs Added (for `layout_script.rs` and downstream callers)

- **`Button` flat style API** (`crates/horizon-ui/src/controls.rs`):
  - `pub fn flat(&self) -> bool`
  - `pub fn set_flat(&mut self, flat: bool)`
  - `pub fn with_flat(mut self, flat: bool) -> Self`
- **Measured per-face authored-height → em conversion** (`crates/horizon-ui/src/theme.rs`):
  - `ThemeMetrics::font_height_ratio: Option<f32>` (hashed in `ThemeMetrics::hash_into`, preserved by `skin/metrics.rs::to_theme`, populated by `runtime.rs::refresh_theme` and on font change in `runtime.rs::layout`).
  - `pub fn font_height_ratio(font: &horizon_graphics::Font) -> Option<f32>`
  - `pub fn authored_height_to_em(pixel_height: f32, font: &horizon_graphics::Font) -> f32`
  - `pub fn authored_height_to_em_with_ratio(pixel_height: f32, height_ratio: Option<f32>) -> f32`
  - `Theme::with_font_height_ratio(mut self, ratio: Option<f32>) -> Self`
  - `Theme::with_font(self, font: &horizon_graphics::Font) -> Self`
  - `Theme::text_size_for(&self, font: &horizon_graphics::Font, base: f32, role: TextRole) -> f32`
  - No hardcoded `80` or `72` factors anywhere; bare themes (`body_scale: None`) and bitmap skins (`font_size: None`) retain their original semantics.

## Root Causes, Actual Measured Colors & Fixes

### Defect 1 — `Theme::text_size` C# `ascent - descent` vs Rust `em` units
- Updated `Theme::text_size` (`crates/horizon-ui/src/theme.rs`) to convert `size * scale` via `authored_height_to_em_with_ratio(size * scale, m.font_height_ratio)` when `font_size` is `Some(size)`.
- Preserved `font_height_ratio` in `crates/horizon-ui/src/skin/metrics.rs:248` (`to_theme`).
- Populated `theme = theme.with_font(&self.font)` in `crates/horizon-ui/src/runtime.rs` (`refresh_theme` and font-change check in `layout`).
- Verified `text_scale_reference` passes **6/6** with zero double-scaling.

### Defect 2 — Dark foreground on blue `Send Transfer` button (`AcrylicBank`)
- Measured pixel in `bank-1100x700-side-by-side.png`: Rust `Send Transfer` darkest pixel was `#10141c` (`Color::rgb8(16, 20, 28)`) on `#007aff`.
- `samples/AcrylicBank/Assets/uix/flat/themes/acrylic_dark.hor` sets `accent_color: "system"` (`#007AFF`), `surface` (`panel`) = `(0.118, 0.141, 0.184, 1.0)`, `text_color` = `(0.925, 0.945, 0.975, 1.0)`, and inherits `bar_text_color: WHITE` from `flat/skin.hor`.
- Contrast against `#007AFF`: `WHITE = 4.021129`, `panel = 3.873621`, synthetic `rgb8(16,20,28) = 4.5856414`.
- C# `UIPalette.OnAccent` (`UIPalette.cs:299-311`) compares `bar_text` vs `text` and falls back to opaque `panel` only if `best < 4.5` and `panel` beats `best` — picking **`WHITE`**.
- **Fixes**:
  - `Palette::on_accent` (`skin/palette.rs:361-378`) and `SkinPack::apply_to_theme` (`skin.rs:991-1004`): already ported from prior pass, honoring explicit `on_accent` and `overrides.on_accent`.
  - `Theme::on_accent_for` (`theme.rs`): for skinned themes (`bar_text.is_some()`), matches C# `UIPalette.OnAccent` instead of injecting synthetic `rgb8(16, 20, 28)`. Unskinned themes keep existing candidate logic (preserving `Theme::dark().with_accent(orange)` returning `rgb8(16, 20, 28)`).
  - `Button::paint_face` and `Button::text_color` (`controls.rs`): use `theme.on_accent` directly for `primary` buttons (honoring explicit overrides verbatim) and `on_fill` (exact port of C# `Button.cs:389-396`) for `danger`/toned filled buttons.

### Defect 3 — Washed-out text in `SystemMonitor` (`aero_utility`)
- Sampled pixels directly from `monitor-900x600-side-by-side.png`:
  - `Rust 208.6 val` = `#182332` (exact match to C# `28.2 val` `#182332`).
  - `Rust EnvInfo2` = `#40566e` (exact match to `aero_utility.hor`'s `dim_text_color`).
  - **`Rust ms unit`** = **`#969ea7`** and **`Rust MiB unit`** = **`#a9abad`** (~`2.3–2.6:1` contrast on white) — caused by `Readout::paint` (`display.rs:3506`) emitting `theme.text.with_alpha(theme.text.a * 0.62)`, which linear-space DX12 sRGB blending washes out to `#a7aab0` (`< 3.0:1`), vs sRGB blending (`> 4.0:1`).
  - **`Rust StatusBar`** = **`#7f848a`** vs **`CS StatusBar`** = **`#4b5567`** — caused by `StatusBar::paint` (`panels.rs:1737`) emitting `fade(theme.text, 0.78)`, which linear-space DX12 sRGB blending washes out to `#83868c` (`~3.7:1`), vs sRGB blending (`#4b535c`, `~7.9:1`).
  - **`Rust ClearHist bg`** = **`#d0d7de`** (darkened from authored `control_color` `#e6ebf0` = `(0.902, 0.922, 0.941)` by `Theme::control()` recomputing `towards(surface, text, 0.14)`).
- **Fixes (without globally altering alpha or lowering contrast)**:
  - `Readout::paint` (`crates/horizon-ui/src/display.rs:3504-3516`): when `unit_color` is `None`, pre-blends `theme.text` toward opaque `theme.surface` in sRGB at `0.62` (`towards(surface, text, 0.62).with_alpha(text.a)`). On `aero_utility`, emits opaque `(0.413, 0.449, 0.494, 1.0)` (`#69727e`, `>= 4.5:1` on white). Explicit `unit_color` overrides are honored verbatim.
  - `StatusBar::paint` (`crates/horizon-ui/src/panels.rs:1736-1748`): when `text_color` is `None`, compares `theme.text` vs `theme.bar_text()` (matching C# `StatusBar.cs:353`) and pre-blends toward opaque `bar` in sRGB at `TEXT_SHARE` (`0.78`). On `aero_utility`, emits opaque `#47515e` (`>= 4.5:1`). Explicit `text_color` overrides are honored verbatim.
  - `Theme::readable_muted` (`crates/horizon-ui/src/theme.rs`): fallback loop returns an opaque `composite(c, self.surface)` color rather than keeping translucent alpha (`self.muted.a.max(0.75)`), preventing washout under linear-space targets when a theme specifies low-contrast translucent `muted`.

### Defect 4 — Over-heavy inactive borders/fill and `button_flat` styling
- **Fixes**:
  - `Theme::control` (`crates/horizon-ui/src/theme.rs`): returns authored `self.elevated` (`control_color`) when `!self.metrics.is_empty()` instead of recomputing `towards(surface, text, 0.14)`. Exact match verified: `acrylic_dark` `(0.165, 0.198, 0.258, 1.0)` (was `(0.231, 0.254, 0.295, 1.0)`), `aero_utility` `(0.902, 0.922, 0.941, 1.0)`.
  - `Button::paint_face` (`crates/horizon-ui/src/controls.rs`):
    - Added `flat` (`button_flat`) matching C# `Button.cs:432-454` + `UISkinTokens.cs:378-402`: no fill or border at rest or disabled; selected draws `0.18` accent tint + `0.45` rim (`0.26` fill when selected+hovered, matching C# `Pass4NeonMinimapAndPolishTests`); neutral hover draws `theme.hover` with no border.
    - Normal (non-flat) button matches C# `Button.cs:486,494`: border alpha `0.5 * theme.border.a` enabled / `0.35 * theme.border.a` disabled; disabled fill alpha `0.7 * fill.a`; enabled ink `theme.control_text()`.
    - Disabled button label (`disabled_button_label`, matching C# `Button.cs:400-417`): full `theme.muted` with no double-fade, nudged toward `theme.control_text()` in `0.1` steps only if contrast `< 4.5:1`.

## `panels.rs` Handoff Record

Stopped editing `crates/horizon-ui/src/panels.rs` immediately upon handoff request. Only two edits were made before handoff:
1. Line 18: added `opaque_over_black, towards` to `use crate::theme::{...}`.
2. Lines 1736–1748 (`StatusBar::paint`): pre-blended default ink in sRGB toward opaque `bar` using `theme.text` vs `theme.bar_text()`.
`Panel` and `TitleBar` were not touched.

## Verification Results

All logs saved under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\skinDisplay\`:
- `contrast-reference.log` — `cargo test -p horizon-ui --test contrast_reference --locked -- --nocapture` — **13 passed; 0 failed**, `EXIT=0`.
- `focused-native.log` — `cargo test -p horizon-ui --lib ... --locked --no-fail-fast` — `EXIT=101`, blocked by unrelated concurrent edit in `crates/horizon-ui/src/terminal_widget/features_tests.rs:524:26` (`E0616: field 'block' of struct terminal_widget::features::Badge is private`). Left untouched.
- `focused-integration.log` — `cargo test -p horizon-ui --test contrast_reference --test skin_pack --test skin_pack_reference --test text_scale_reference --test control_interaction --test control_geometry --test button_icons --test panel_contracts --locked --no-fail-fast` — **139 passed; 0 failed; 0 ignored**, `EXIT=0`:
  - `button_icons`: `8 passed; 0 failed`
  - `contrast_reference`: `13 passed; 0 failed`
  - `control_geometry`: `43 passed; 0 failed`
  - `control_interaction`: `5 passed; 0 failed`
  - `panel_contracts`: `34 passed; 0 failed`
  - `skin_pack`: `17 passed; 0 failed`
  - `skin_pack_reference`: `13 passed; 0 failed`
  - `text_scale_reference`: `6 passed; 0 failed`
- `wasm-check.log` — `cargo check --target wasm32-unknown-unknown -p horizon-ui --lib --test contrast_reference --locked` — **`EXIT=0`** (0 errors, 6 pre-existing unrelated lib warnings).

Crosswalk CSV: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\skinDisplay.csv` (1 verified C# test mapping: `Pass4NeonMinimapAndPolishTests.Flat_selected_button_draws_chosen_pill_without_stacking_hover_fill_unless_pointer_hovered`).

## Remaining Out-of-Scope Gaps

- **`layout_script.rs`**: wire `button.set_flat(region.ends_with("_flat"))` in `make_button` (API ready).
- **`examples/acrylic_bank.rs`**: still sets `btn_solid.primary = self.requested_backdrop == BackdropKind::Solid`.
- **`horizon-ui` `--lib` unit tests**: blocked by concurrent `terminal_widget/features_tests.rs:524:26` (`E0616`), to be re-run after that owner fixes it.
- **No GPU / desktop re-captures** taken in this pass (per assignment constraint); a fresh paired desktop comparison will visually confirm `Send Transfer`, `button_flat`, `Readout`/`StatusBar` contrast, and `aero_utility` button fill.
- **`Badge` (`display.rs:2443`)**: keeps C# `FILL = 0.16` / `RIM = 0.32`; linear-space blending on light cards makes the pale green tint subtler than C#'s sRGB blend, though darkest sampled ink in `0.5 s Event-Driven` was `#41743e` (`>= 4.5:1` on white).
