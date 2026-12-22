# VirtualStack and VirtualStackView (C# reference parity)

Scope: integrated production paths for `horizon_layout::VirtualStack` (`crates/horizon-layout/src/lib.rs`), `horizon_ui::containers::VirtualStackView` (`crates/horizon-ui/src/containers.rs`), reusable rich-row `horizon_ui::containers::VirtualStackWidget` + `VirtualStackSource` (`crates/horizon-ui/src/containers/virtual_stack.rs`), and minimal additive hooks in `crates/horizon-ui/src/widget.rs` and `crates/horizon-ui/src/runtime.rs`.

## Current blocker (external, unowned)

- **`crates/horizon-ui/src/layout_script.rs:987:14`**: `error[E0599]: no method named 'theme' found for mutable reference '&'a mut runtime::Ui' in the current scope` (field, not a method).
- Zero errors in any of our owned files (`widget.rs`, `runtime.rs`, `containers.rs`, `containers/virtual_stack.rs`, `horizon-layout/src/lib.rs`).
- Because `horizon-ui` lib cannot finish compiling until `layout_script.rs:987` is fixed, the newly added integrated tests below are **authored / source-only** and NOT yet executed (`basis=read` in `stackIntegrated.csv`). Previous passing runs remain preserved separately under `manual-next\heliumStack\`.

## Integrated fixes added this round

### 1. Pending reveal vs wheel event inside `Ui::update` (no global reorder)
- `crates/horizon-ui/src/widget.rs`: added default-no-op `Widget::cancel_pending_scroll(&mut self) {}`.
- `crates/horizon-ui/src/runtime.rs`: added `Ui::prepare_scroll_inputs(&mut self, input: &InputState)` called immediately before `self.tick_all(dt, &mut out)`:
  - Zero work when `self.pointer_shielded()` or when `input.events()` has no nonzero `InputEvent::Scroll`.
  - Walks the exact same target chain as `route_scroll` (`capture -> pan_from -> hit_test(event.mouse) -> hovered -> hit_test(last_pointer)`), honoring `is_visible_enabled`, modal scope, `popup_overlay`, `pass` for nested `ScrollPanel`s, and `accepts_scroll_in(bounds)`.
  - Calls `node.widget.cancel_pending_scroll()` without changing `tick_all` -> `route_event` ordering for any other widget.
- Implemented `cancel_pending_scroll` on both `VirtualStackView` and `VirtualStackWidget` to call `self.inner.cancel_pending_reveal()`.
- Also fixed accidental `cancel_pending_scroll` addition on `Splitter` in `containers.rs`.

### 2. Measured wrap vs painted wrap in `VirtualStackView`
- `crates/horizon-ui/src/containers.rs`:
  - Shared `wrap_width(width) = (width - 18.0).max(20.0)` between `measure_row_height` and `paint`.
  - `measure_row_height` uses `font.layout_shared(text, 14.0, &TextOptions { max_width: Some(wrap_width), ..default() }).size.y + 8.0`.
  - `paint` uses `c.text_with(ctx.font, text, ..., &wrap_opts, ctx.theme.text)` so painted lines and measured height come from the exact same `TextLayout` cache entry.
- Updated `widget_text_view_spacing_padding_true_wrap_and_wheel_cancels_pending` to assert actual submitted glyph quads via `Canvas::quad_geometry()` span multiple Y line buckets within `wrap_w`.

### 3. Global Tab traversal for recycled rich-row focus (`VirtualStackWidget`)
- `crates/horizon-ui/src/widget.rs`: added default-no-op `Widget::focus_entered(&mut self, _reverse: bool) {}`.
- `crates/horizon-ui/src/runtime.rs`: in `route_key`, when `plain_tab` navigation moves `self.focused` to a new widget (`self.focused != before_nav`), calls `node.widget.focus_entered(event.modifiers.shift)`.
- `crates/horizon-ui/src/containers/virtual_stack.rs`:
  - `focusable_realized_rows()` collects and sorts only focusable realized rows intersecting `self.last_content` (`O(visible)`, never scanning full `item_count`, avoiding offscreen buffer rows).
  - `wants_tab()` returns `true` when `focused_row.is_some()` or a focusable realized row exists.
  - `focus_entered(reverse)` enters the first (forward `Tab`) or last (reverse `Shift+Tab`) visible focusable row.
  - `plain_tab` inside `event` offers Tab to a focused child with `wants_tab()` first, otherwise steps forward/backward sending `InputEvent::Focus(false)` / `Focus(true)`, and on stepping past the end clears `focused_row` and leaves the event unconsumed so `runtime.rs` advances global Tab to the next/previous sibling.
  - `InputEvent::Focus(false)` forwards focus loss to `focused_row` if realized and clears `focused_row`, `hovered_row`, and `pressed_row`.

## Integrated tests authored in `crates/horizon-ui/tests/virtual_stack_reference.rs`
- `widget_rich_rows_resize_remeasures_and_wheel_cancels_pending_reveal`: now verifies same-frame `Ui::update` wheel cancellation on `VirtualStackWidget`.
- `widget_text_view_spacing_padding_true_wrap_and_wheel_cancels_pending`: now verifies `TextOptions` wrap height + `Canvas::quad_geometry()` multi-line wrapped glyph bounds + same-frame `Ui::update` wheel cancellation on `VirtualStackView`.
- `integrated_global_tab_traversal_enters_steps_and_exits_rich_rows`: forward `Tab` and reverse `Shift+Tab` across `[prev Button, VirtualStackWidget(Button, non-focusable Label, CheckBox), next Button]`, plus clicking outside clearing internal `focused_row` via `Focus(false)`.
- `integrated_disabled_and_covered_wheel_does_not_cancel_pending_reveal`: disabled stack keeps its pending reveal across wheel events; enabled uncovered stack cancels it.

## Verification status

### This round (`manual-next\stackIntegrated\`)
- `cargo test -p horizon-ui --test virtual_stack_reference --locked` — **BLOCKED (exit 101)**: external `crates\horizon-ui\src\layout_script.rs:987:14` (`E0599`: `self.ui.theme()` — field, not a method). Zero errors in owned files. Log: `manual-next\stackIntegrated\virtual_stack_reference.log`.
- Crosswalk rows: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\stackIntegrated.csv` (`basis=read` until rerun after `layout_script.rs` fix).
- Focused reruns still pending once `layout_script.rs:987` is fixed:
  - `cargo test -p horizon-ui --test virtual_stack_reference --locked`
  - `cargo test -p horizon-ui --test reference_upstream_fixes --locked`
  - `cargo test -p horizon-ui --test touch_routing --locked`
  - `cargo check -p horizon-ui --target wasm32-unknown-unknown --test virtual_stack_reference --locked`

### Previous verified baseline (preserved distinctly under `manual-next\heliumStack\`)
- `cargo test -p horizon-ui --test virtual_stack_reference --locked`: **20/20 PASS** (1.34s, before this round's `runtime.rs`/`widget.rs`/wrap/Tab additions).
- `cargo test -p horizon-layout --test reference_layout --locked`: **14/14 PASS** (0.00s).
- `cargo test -p horizon-ui --test reference_upstream_fixes --locked`: **5/5 PASS** (0.09s).
- `cargo check -p horizon-ui --target wasm32-unknown-unknown --test virtual_stack_reference --locked`: **PASS (exit 0)**.
- `cargo check -p horizon-layout --target wasm32-unknown-unknown --test reference_layout --locked`: **PASS (exit 0)**.

## Remaining parity gaps / intentional differences
- Scrollbar chrome remains a simple thumb rather than `ScrollPanel`'s animated auto-hide bar and edge fade.
- `VirtualStackWidget` `key_of` sync runs only on structural mutations (`new`, `set_item_count`, `insert_items`, `remove_items`, `reset`, `set_source`), never on scroll/tick/paint; huge external lists can leave `source.key_of` unset and call `set_keys` directly.
- Once `layout_script.rs:987` is repaired, run the pending native, touch, and Wasm checks above to confirm green before freeze.
