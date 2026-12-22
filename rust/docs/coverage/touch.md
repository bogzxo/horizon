# Touch and pointer routing

The reference is `Horizon.Tests/UI/UITouchRoutingTests.cs`. The Rust integration tests in `crates/horizon-ui/tests/touch_routing.rs` drive timestamped events through the real compositor and widget tree. They use a 60 Hz clock and inspect capture, hover, focus, actions, IME state, soft-keyboard requests and offsets. They do not open a system keyboard or exercise physical touch hardware.

| C# behavior | Rust path | Evidence and limits |
| --- | --- | --- |
| `UICompositor.Touch.cs` first finger, cancellation and press deferral | `compositor/gestures.rs` tracks one contact, holds a press over scrollable content and text inputs, then delivers a tap or a drag | Tests cover a complete tap in one update, wobble within slop, competing fingers, a mouse drag and a slider inside a list. |
| `TouchHeld`, `PanBy`, inertia | `compositor.rs` routes pixel scroll events by contact origin. `runtime.rs` routes along the hit chain and lets an ancestor scroll before stretching a nested panel at its limit. | Both the contact origin and the original module and widget handles are retained through momentum. Removing the original tree cannot hand the gesture to its replacement. |
| `OpenContext` and held tooltips | The runtime offers a right press to the captured or hit widget. A handler consumes the event to claim the hold. A tooltip takes precedence over a normal held click and is shown after release. | The test probe consumes the right press it handles. A plain button still clicks on release when no action accepts the hold. |
| `ApplyTouchFocus` | `Ui::soft_keyboard_requested` distinguishes touch focus from desktop `Ui::ime_enabled`. | Tests check both values and edit the field. The platform host chooses how to display a software keyboard. |
| `UICompositor.Input.cs` mouse, wheel and middle-button routing | `compositor/gestures.rs` and `UiModule::convert` preserve the middle origin, pixel motion, release and latch semantics. | The reference checks continuous movement of list, tree and table rows, release, reversal and occlusion. |

## Evidence

On 20 December 2026 the previous Windows binary reproduced seven failing reference cases. Twelve reference cases passed and a temporary logging probe had no assertions. The original output remains under `%LOCALAPPDATA%\HorizonNativePhase1\gallery-evidence\touch-original.log`. The logging probe is now a separate regression for panning without mouse hover. Three more cases cover a held tooltip, replacement of a scroll tree during a pan and changes in tree viewport height. The original middle-scroll loop now reports list, tree and table separately, preserving all assertions.


The final focused command was `cargo test --locked -p horizon-ui --test touch_routing --message-format short`. All 25 cases passed in `editor-touch8.log` in the same evidence directory. The earlier logs remain available.

- `editor-touch5.log` captured a routing regression. Ordinary widgets report that any overlay they provide is a popup by default. Bubbling must stop only when the widget also has an actual popup rectangle. With this fixed, seven cases recovered in `editor-touch6.log`.
- `editor-touch7.log` isolated two failures. List movement stopped at the second step and Tree never acquired the middle-scroll origin. Table already passed. The list owner addressed the list path. `Widget::accepts_scroll_in` now receives current layout bounds via `Ui::accepts_scroll`. Tree compares its row viewport to content height and clamps the existing offset on resize. The resize test checks a fitting tree, a smaller scrolling viewport and a return to a fitting viewport before any paint.
- These native checks establish input routing and widget state. They do not establish platform keyboard visibility, display timing, browser behavior or hardware gesture delivery.
