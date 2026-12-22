# Dock chrome (Rust `DockHost`)

C# refs compared:
- `Horizon.UI/Components/Docking/DockTypes.cs` (`DockChromeStyle`, pane/header action model)
- `Horizon.UI/Components/Docking/DockPaneHost.cs` (header/chrome button/title/tab geometry, style resolution rules)
- `Horizon.UI/Components/Docking/DockWorkspace.cs/.Paint.cs/.Layout.cs/.Drag.cs` (effective header/splitter, card inset body, style-specific paint, floating/docked hit flow)

Rust target:
- `crates/horizon-ui/src/dock_widget.rs` (`DockHost`)

## Implemented
- Added `DockChromeStyle` (`Auto|None|Flat|Embedded|Carded`) with bool-compat behavior preserved (`chrome()`/`set_chrome()`/`set_chrome_visible()` still work; `None` hides chrome).
- Style-aware effective geometry: header height still resolves from explicit override -> theme pane header height -> default; splitter resolves from explicit override, else Carded derives from theme `card_inset*2` (clamped), else stored default.
- Carded/Embedded/Flat/None paint paths in `DockHost`: carded group/floating card surface+border+inset body, embedded avoids double-fill slab, flat preserves legacy fill/border look, none suppresses chrome drawing.
- Real content/hit geometry uses card inset for body bounds (`pane_content_bounds`, pane body forwarding/hit routing, floating/docked paint bounds). Button hit rects use theme icon scale (`icon_scale`) instead of fixed-only sizing.
- Existing layout JSON/save-load, popout flow, focus/visibility actions, drag/drop routing through `horizon-docking` preserved.

## Gaps / upstream needed
- C# `Auto` resolves via skin/surface context (`UISurfaceContext`/`PrefersEmbeddedChrome`); Rust has no surface-context input, so `Auto` currently resolves to `Flat` (safe default) unless a concrete style is set.
- C# `DockPaneHost` subtitle/title-actions/leading-actions and rich tab measurement are not represented in `horizon-docking` arranged model or `DockPaneView`; only title/close/float chrome is exposed. Upstream model/API needed for subtitle/actions parity.
- Dock structural hit/arrange rects still come from `horizon-docking` (no card inset concept there); Rust host compensates by insetting content bounds/forwarding/paint.
- Scripted setters for chrome style are not exposed in this change (method API only); upstream script binding may be needed.

## Tests
- `crates/horizon-ui/tests/dock_chrome.rs` (style bool compat, carded vs flat inset content bounds, floating bounds, carded splitter default from theme).
- Existing scoped regressions: `tree_dock_contracts`, `dock_pane_title_locale`.
