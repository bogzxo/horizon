# Desktop 2D Reference Parity (`desktop-design`)

Scope: app-specific corrections for defects 4–7 from [comparisons.md](comparisons.md) section 15 (`C:\Users\bogdan\AppData\Local\HorizonCompare2D\desktop-20261220-165602\`) across `hello_desktop_app`, `acrylic_bank`, `sales_dashboard`, and `system_monitor`. Shared text-scale and theme defects (1–3) remain owned separately. No shared library, scripts, or web files were edited.

## Verified Evidence Corrections

- **Title-bar app icons are already rendered in Rust for all four apps.** Direct pixel inspection of the section 15 side-by-side PNGs (accounting for the 8 px divider; Rust starts at `x = width + 8`) confirmed the shared Codicon glyphs are drawn on the Rust side:
  - `acrylic_bank` (`briefcase`): 156 px, `mean_rgb=(14, 97, 201)` (C#: 173 px).
  - `sales_dashboard` (`graph`): 215 px, `mean_rgb=(15, 93, 192)` (C#: 229 px).
  - `system_monitor` (`pulse`): 72 px, `mean_rgb=(139, 165, 196)` (C#: 94 px).
  - `hello_desktop_app` (`notebook`): 113 px, `mean_rgb=(87, 122, 181)` (C#: 233 px, orange host accent).
- **Hello row highlight was the `ListBox` zebra stripe, not row 1 selection.** Pixel inspection of `hello-print-side-by-side.png` showed C# selected row 0 `(49, 57, 67)` with no striping `(13, 20, 33)` on rows 1–2, while Rust had no selection on row 0 `(18, 20, 26)` and a bright alternating stripe `(60, 61, 63)` on row 1.

## App-Specific Fixes Implemented

1. **`examples/acrylic_bank.rs` & `examples/acrylic_bank/theme.rs`**
   - Kept `btn_acrylic`, `btn_mica`, and `btn_solid` neutral (`primary = false`, `selected = false`) matching C# `BankScene.cs:205-207` (removed the bright cyan-blue `Solid Surface` highlight).
   - Switched `nav_buttons` and `filter_buttons` from `primary = true` to `set_selected(id == source)` with `primary = false`, matching `bank.hor:37,101` and C# `BankScene.cs:223`. `send_btn` remains `primary = true`.
   - Matched each sidebar nav notification icon to its item (`home`, `credit-card`, `lock`, `arrow-swap`, `file-text`) matching C# `BankScene.cs:202`.
   - Changed `BackdropKind::Solid.state_label()` from `"Solid"` to `"Off"` so the status bar reads `"Backdrop: None (Off)"`, matching C# `BankScene.cs:324`.
2. **`examples/sales_dashboard.rs`**
   - Replaced `TabStripView::from_labels(...)` (which defaults `TabItem::closable = true` and draws spurious `+` glyphs on every tab) with explicit `TabItem::new(...).with_closable(false)` for all three dashboard tabs.
   - Matched tab-switch notification icons (`dashboard`, `table`, `globe`) to C# `DashboardScene.cs:123-125,130`.
   - Reported `"Backdrop: None (Off)"` in the status bar when `requested_backdrop == BackdropKind::Solid` and inactive (keeping `"Solid"` in the dropdown/menu).
   - Centered `mix_title` and `ch_lbl_0..3` horizontally (`Origin::Top`), pinned `mix_stack` to `Origin::TopLeft` so `Revenue Channel Mix` stays top-aligned on the tall `Regional Targets` tab, and explicitly kept `ch_meter_0..3` thin (`8.0` px height) in `fit_layout`.
3. **`examples/hello_desktop_app.rs`**
   - Centered the `"Tasks"` `heading` label horizontally (`Origin::Top`) without modifying `notes.layout.hor`.
   - Selected row `0` on startup (matching C# `HelloDesktopApp`) and preserved the clamped selected index across `refresh_list()` updates while leaving selection empty when cleared.
4. **`examples/system_monitor.rs`**
   - Set `cpu_prog.show_text = false` in `build()`, matching C# `MonitorScene.cs:148` (removes the spurious `"70%"` overlay text).
5. **Reusable skin font height → em conversion (`examples/acrylic_bank.rs`, `examples/sales_dashboard.rs`, `examples/system_monitor.rs`)**
   - Per [scale-text.md](scale-text.md), removed hardcoded `* 80.` and `const FLAT_EM: f32 = 96.0` multipliers for KPI `Readout` sizing and replaced them with `skin_text_em(&ui, scale)`, which computes `(font.size * scale) / (ui.font.ascent(1.0) + ui.font.descent(1.0))` from the active skin's `default` font entry.

## Preserved Invariants & Intentional Differences

- Preserved responsive layouts: `acrylic_bank` 6-column `Recent Transactions` (5 painted + 1 hidden key cell) at `1100x700`, `sales_dashboard` 7-column `Active Pipeline` at `1100x700`, `system_monitor` compact `900x600` diagnostics layout keeping both `Runtime Environment` and `Window Backdrop Diagnostics` above the status bar.
- Preserved existing menu, modal/popup, table sort/filter/scroll, and isolated task storage fixes (all 19 app workflows remain intact in `desktop_workflows` / example unit tests).
- Intentional documented differences remain unchanged: invariant US number formatting and UTC timestamps, honest unseeded `system_monitor` metrics (`Frame Time`, `Process Resident Set`, `Logical CPUs`, `Desired / WantsAlpha: n/a`), and no hardcoded host accent colors.

## Missing Shared APIs / Shared-Owner Requests

1. **`StatusBar` / `StatusItem` icons (`crates/horizon-ui/src/panels.rs:1450-1465, 1788-1789`)**: `StatusItem` has no `icon` field and `StatusBar::paint` renders plain text with `ctx.font` (never `Font::icons()` or `$(name)` token parsing). Passing raw Codicon PUA characters would draw missing-glyph boxes, so apps cannot render C# `$(sparkle)`, `$(check)`, or `$(pulse)` status-bar icons until `StatusBar` supports them.
2. **`TabItem` icons & flat borderless tabs (`crates/horizon-ui/src/choices.rs:1694-1709`, `crates/horizon-ui/src/lists.rs:1491-1533`)**: `TabItem` lacks an `icon` field (C# `StripTab.Icon`), `TabStrip::paint` draws boxed `stroke_rect` borders instead of C#'s flat borderless style, and closable tabs draw a `+` cross instead of `×`.
3. **`Button` `button_flat` styling & `selected` fill (`crates/horizon-ui/src/layout_script.rs`, `crates/horizon-ui/src/controls.rs:1345-1416`)**: `style: "button_flat"` is not yet rendered borderless/transparent when inactive (script/skin owners underway), and `selected: true` without `tinted: true` draws a `2.0` px accent outline instead of a soft translucent fill.
4. **`Badge` translucency (`crates/horizon-ui/src/display.rs:2342-2343`)**: `FILL_ALPHA` (`0.16`) and `RIM_ALPHA` (`0.32`) are private constants with no override API.
5. **`ListBox` alternating row stripe (`crates/horizon-ui/src/lists.rs:160-162`)**: `ctx.theme.hover.with_alpha(0.04)` paints a disproportionately bright zebra stripe on row 1 in dark `flat` themes (no opt-out flag on `ListBox`).
6. **`Label` default alignment in stretched vertical stacks (`crates/horizon-ui/src/layout_script.rs:1031`)**: defaults to `Origin::TopLeft` instead of centering like C# (addressed app-side for `heading`, `mix_title`, and `ch_lbl_0..3`).
7. **`TitleBar` icon accent & `ProgressBar` track (`crates/horizon-ui/src/panels.rs:1245`, `crates/horizon-ui/src/controls.rs:3804-3807`)**: `TitleBar` icon uses `theme.accent` (blue in `flat/skin.hor` vs orange host accent in C#); `ProgressBar` uses a hardcoded rounded `theme.border` track rather than skin/theme surface ramps.
8. **Defects 1–3**: shared text scale (`layout_script.rs` / `theme.rs`), `Send Transfer` primary button foreground contrast, and `aero_utility` dark-navy text contrast remain with the shared text-size and theme owners.

## Verification

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `--locked`. Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\desktopDesign\`.

| Step | Command | Result | Log |
| --- | --- | --- | --- |
| Integration test | `cargo test --locked --test desktop_design_reference` | **4 passed, 0 failed** | `01-test-desktop_design_reference.log` |
| Hello Desktop | `cargo test --locked --example hello_desktop_app` | **16 passed, 0 failed** | `02-test-hello_desktop_app.log` |
| Acrylic Bank | `cargo test --locked --example acrylic_bank` | **3 passed, 0 failed** (pre-`skin_text_em` patch) | `03-test-acrylic_bank.log` |
| Sales Dashboard | `cargo test --locked --example sales_dashboard` | **3 passed, 0 failed** (pre-`skin_text_em` patch) | `04-test-sales_dashboard.log` |
| System Monitor | `cargo test --locked --example system_monitor` | **1 passed, 0 failed** (pre-`skin_text_em` patch) | `05-test-system_monitor.log` |
| Clean re-run | `cargo test --locked --test desktop_design_reference` | **BLOCKED** by concurrent `horizon-ui` error (`crates/horizon-ui/src/layout_script/live.rs:614`, `E0282`) | `06-test-desktop_design_reference-clean.log` |

Live paired screenshot rerun is deferred to a separate owner after freeze.
