# Control interaction coverage (controls/textbox button/label scope)

Scope: `crates/horizon-ui/src/controls.rs` only (+ new test/doc). No widget/runtime API changes.

## Compared (C# refs)
- `Horizon.Tests/UI/HorizonUIUpstreamFixesTests.cs`: `TextBox_OnEscape_invokes_TakeKey_and_OnEscapePressed` (TakeKey precedence, then OnEscapePressed, then composition cancel).
- `Horizon.Tests/UI/HorizonUIUpstreamFixesTests.cs`: `Button_and_Label_honor_UIComponent_Padding` (reference only; no double-padding regression in this change).
- `Horizon.Tests/UI/FluidMotionTests.cs`: `Button_press_hold_squishes...` (reference only; existing press squish/reduced-motion code left intact).

## Ported / behavior
- `TextBox` additive hooks: `set_take_key(impl FnMut(Key) -> bool + 'static)` and `set_on_escape_pressed(impl FnMut() -> bool + 'static)`.
- `on_escape()` and Escape key-event path share precedence: `take_key` -> `on_escape_pressed` -> cancel active composition (emits Changed on key path). Callbacks are borrowed mutably (`as_mut()`), not moved/consumed.
- Capturing closures supported (owner capture). No callback allocation per frame/tick/paint; allocation only when setter is called.
- Old constructor/default remain (`take_key`/`on_escape_pressed` default to `None`).
- `Clone` for `TextBox` drops callbacks (cannot clone closures) while preserving existing field clone behavior; `Debug` reports hook presence.

## Tests (real behavior)
- `crates/horizon-ui/tests/control_interaction.rs`: ordering + owner capture via `on_escape()`; keyboard Escape event precedence/consumption; handler-before-composition; fallback composition cancel; disabled keyboard path ignores hooks.

## Gaps / handoffs
- No public field API for hooks (setters used to keep idiomatic Rust and allow capturing closures without exposing Box fields).
- Focus routing is runtime-owned; tests cover widget-level enabled/keyboard/event paths, not global focus automation.