# Input reference coverage (portable)

Source reference: `horizon/Horizon.Tests/Audio/Pass1AudioContentInputTests.cs` (`InputScript_And_InputManager_UpdateAndResetState`, input portion).

## Covered by existing Rust public tests/API
- Script hold/tap/chord/key timing, release behavior, focus-loss resume, short-tap visibility, and stop/release semantics (`horizon-input` script tests).
- Input state key/button edge tracking, repeat handling, modifier snapshots, touch/contact separation, focus clearing (`horizon-input` lib tests).

## Added in this scope
- `crates/horizon-input/tests/portable_input_reference.rs`: deterministic `text` script command regression.
  - `0.1 text buy milk` emits one genuine `InputEvent::Text("buy milk")` at 0.1s.
  - No synthesized key events; no duplicate emission on later frames.
  - Raw payload preserves spaces/Unicode (including leading payload spaces after one separator, and tab-separated payload).
  - Malformed lines are reported; valid lines still parse.
  - Text coexists with held keys/chords.

## Host script feed (exact)
- Parse: `let (script, problems) = InputScript::parse("2.0 text buy milk\n");`
- Play: `let mut player = ScriptPlayer::new(script); player.advance(dt_seconds, &mut input);` before `input.end_frame()`.
- Builder: `script.text(2.0, "buy milk");`

## Verified in owner15 follow-up (2026-12-20)
See [input-verification.md](input-verification.md) for full details and logs (`manual-next/owner15/`):
- `horizon-input --lib`: **49 passed; 0 failed** (includes `ScriptPlayer` short hold, double tap, split hold, focus loss/resume, restart, chronological deferred release ordering for multiple keys in one slow frame, C# `PlatformInputTests` parity cases, and 7 `QueuedGamepadTests` parity cases).
- `horizon-input --test portable_input_reference`: **4 passed; 0 failed**.
- `horizon --test input_workflows`: **12 passed; 0 failed** (headless `GameEngine` workflows across frame rates including 0.6/2.5 s stalls, focus loss/resume, DPI rebase, touch/pressure/gestures, keyboard gamepad, and gamepad dead zone/reconnect).
- `cargo check --locked -p horizon-input --no-default-features --tests --target wasm32-unknown-unknown` and `--features hardware --tests --target wasm32-unknown-unknown`: clean (`EXIT_CODE=0`).

## Gaps / blockers
- C# `InputManager` (enabled/disabled Post + ReadsGamepads + UpdateState wrapper) has no 1:1 Rust type in `horizon-input`; only lower-level `InputState`/`Gamepads`/`ScriptPlayer` public APIs are verified here.
- One-frame press+release differs intentionally between normal `InputState::push` (`pressed=true, released=true, down=false`) vs `ScriptPlayer::advance` and `Gamepad::hear`/keyboard pad (`pressed=true, down=true` this frame, released next frame).
- Deferred `ScriptPlayer` modifier releases stay down during the slow frame where they ended, so a second key pressed later inside that same slow frame still sees the modifier as held.
- Root web event and IME bridging are owned separately by `o2`.
- Native real-device gamepad polling is host-fed via `poll_native_gamepads`/`push_gamepad_snapshot`; no real OS/global input injection, browser runtime execution, or device/rumble claims.
