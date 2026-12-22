# Input verification (Phase 1, 2026-12-20)

Owner: `owner15` (`crates/horizon-input/**`, `tests/input_workflows.rs`, `docs/coverage/input-reference.md`, `docs/coverage/input-verification.md`).

No window, no GPU, no physical keyboard/mouse/touch/gamepad, no rumble hardware, and no timing benchmarks were run. Root web event and IME bridging remain owned separately by `o2`.

## Production changes verified (and fix made)
- **`crates/horizon-input/src/script.rs`**:
  - A scripted key pressed and released inside one frame stays down for that frame and emits its release at the original timestamp on the next frame (`lingering`).
  - A second tap of the same key in one frame emits the pending release before the new press.
  - Focus loss lets go of active keys; `ScriptPlayer` re-presses still-held scripted keys only after focus returns and never touches real keyboard keys.
  - **Fix added during this run**: `ScriptPlayer::release_lingering` previously drained a `BTreeMap<Key, f64>`, emitting deferred releases in `Key` enum order instead of release-time order when multiple keys were swallowed in one frame (e.g. `Key::A` ending at `0.20` before `Key::Z` ending at `0.10`). It now returns early when empty (zero allocation on normal frames) and sorts pending releases by `(time, key)`. Added `a_scripted_chord_in_one_slow_tick_keeps_modifier_and_releases_in_time_order` and `deferred_releases_emit_in_release_time_order_across_multiple_keys`.
- **`crates/horizon-input/src/gamepad.rs` and `lib.rs`**:
  - `Gamepad::hear` handles queued `InputEvent::GamepadState` events with one-frame press survival and latest-analog-wins (distinct from `Gamepad::update`, which treats each sample as a frame of its own).
  - Reconnecting a disconnected pad under a new id reuses its old slot by name (ahead of a stranger) and preserves bindings without leaking old device samples.
  - All 7 `QueuedGamepadTests` parity tests pass.
- **`tests/input_workflows.rs`**: 12 headless `GameEngine` workflow tests covering scripted keys across `1/60`, `0.1`, `0.25`, `0.6`, and `2.5` s frames (capture stall replay), long holds, focus loss/resume (and expired hold/real key non-revival), one-frame tap vs keyboard pad, mouse/wheel/text/quit, DPI rebase, touch/pressure/gestures, keyboard gamepad, and gamepad dead zone/reconnect.

## One-frame press+release differences (intentional)
- **Normal keyboard/mouse events (`InputState::push`)**: a key or button pushed down and up inside one frame sets `pressed = true`, `released = true`, and `down = false` (matches `InputState` edge contract).
- **Scripted keys (`ScriptPlayer::advance`)**: a key pressed and released inside one frame keeps `down = true, pressed = true` for that frame and emits the release on the next frame at its original timestamp so polling games (`input.down(...)`) never miss a short hold during a stall. Side effect: if a modifier ends inside the same slow tick before a later unrelated key is pressed, the lingering modifier is still down for that frame's modifier snapshot.
- **Queued gamepad samples (`Gamepad::hear`) and keyboard gamepad (`keyboard_state`)**: a button pressed and released between two frames stays `is_down = true, was_pressed = true` for that frame and reports `was_released = true, is_down = false` on the next frame (matches C# `GamepadInputManager`).

## Results (2026-12-20)
Standardized environment: `CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'`, `CARGO_BUILD_JOBS='2'`, `CARGO_INCREMENTAL='0'`, `--locked`, one cargo job at a time. Full UTF-8 logs with `Running` headers, test names, and `EXIT_CODE=0` under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner15\`.

| Command | Result | Log |
| --- | --- | --- |
| `cargo test --locked -p horizon-input --lib` | **49 passed; 0 failed** (`EXIT_CODE=0`) | `horizon_input_lib.log` |
| `cargo test --locked -p horizon-input --test portable_input_reference` | **4 passed; 0 failed** (`EXIT_CODE=0`) | `portable_input_reference.log` |
| `cargo test --locked --test input_workflows` | **12 passed; 0 failed** (`EXIT_CODE=0`) | `input_workflows.log` |
| `cargo check --locked -p horizon-input --no-default-features --tests --target wasm32-unknown-unknown` | clean (`EXIT_CODE=0`) | `wasm_check_horizon_input_tests.log` |
| `cargo check --locked -p horizon-input --features hardware --tests --target wasm32-unknown-unknown` | clean (`EXIT_CODE=0`) | `wasm_check_horizon_input_hardware.log` |

Crosswalk rows mapping real C# assertions (`QueuedGamepadTests.cs`, `PlatformInputTests.cs`) to executed Rust test keys are in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner15.csv`.

An earlier `input_workflows` attempt hit a transient `E0599` in an unrelated file (`src/graphics_menu/sheet.rs:423,425`, `RightShoulder`/`LeftShoulder` vs `RightBumper`/`LeftBumper`); the subsequent rerun above passed 12/12 with zero warnings in any file owned by this assignment.

## Remaining gaps / limits
- C# `InputManager` wrapper (`ReadsGamepads = false` / `Post` / `UpdateState`) has no 1:1 Rust type; `InputState`, `Gamepads`, `KeyboardGamepad`, and `ScriptPlayer` cover the underlying semantics directly.
- `tests/input_workflows.rs` is `#![cfg(not(target_arch = "wasm32"))]` (uses `GameEngine`). Wasm coverage here is compile-time `cargo check` for `horizon-input` (`--no-default-features` and `--features hardware`).
- No physical device, OS global input, browser runtime, or rumble motor verification.
