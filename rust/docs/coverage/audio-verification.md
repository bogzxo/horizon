# Audio verification (Phase 1)

Scope: `crates/horizon-audio/**` and `docs/coverage/audio-verification.md`. No root, web, `Cargo.lock`, or dependency-version changes. No OS audio device, browser, desktop, or audible playback was run in this pass.

## 2026-12-20 Web Audio (`AudioWorklet`) & native contract follow-up

### Production changes (`crates/horizon-audio`)

- **`Cargo.toml`:** Added 4 zero-new-dependency `web-sys` features (`Blob`, `BlobPropertyBag`, `MessageEvent`, `Url`) on the already-locked `web-sys 0.3.107`. `Cargo.lock` unchanged (`--locked` verified). Kept `ScriptProcessorNode` and `AudioProcessingEvent` only for the fallback path.
- **`src/device.rs` — Modern Web Audio `AudioWorklet` path:**
  - Replaced unconditional `ScriptProcessorNode` creation (which triggered Edge's deprecated `ScriptProcessorNode` warning in `web_canvas`) with an inline ES-module `AudioWorkletProcessor` (`horizon-audio-mixer-v1`) loaded via `Blob` + `Url::create_object_url_with_blob` + `BaseAudioContext::audio_worklet()?.add_module(&url)`.
  - Fixed-size planar ring buffer (`RING_FRAMES = 4096`, `CHUNK_FRAMES = 512` ≈ 10.7 ms at 48 kHz, `TARGET_FRAMES = 1024` ≈ 21.3 ms) driven by a closed loop of **3 transferred `Float32Array` stereo buffers** (`12 KiB` total, zero steady-state allocations/GC, bounded queue).
  - Pulls from the actual production `AudioMixer` via shared `fill_worklet_chunk(...)` (returns `false` and zeros when paused, stopped, or silent). Mono output downmixes `(L + R) * 0.5`; multi-channel alternates L/R (matching native `write_output`).
  - Idempotent `registerProcessor` guard (`try { ... } catch (_) {}`), `Url::revoke_object_url` immediately after `addModule` settles (success, error, or late stop), `spawn_local` + `JsFuture` (no leaked `.then`/`.catch` closures), `state.is_stopped()` checked before node install, full teardown (`-3` stop code so `process()` returns `false`, `set_onmessage(None)`, `port.close()`, `node.disconnect()`, gesture listeners removed, `context.close()`).
  - Pause/resume (`-1` / `-2`) holds the worklet ring position untouched and suspends/resumes the `AudioContext`. Autoplay unlock (`needs_unlock`, `unlock`, window gesture listeners) unchanged.
  - Preserves `ScriptProcessorNode` fallback **only** when `AudioWorklet` / `Blob` / `addModule` / `AudioWorkletNode` is unavailable or fails at runtime, logging one `console.warn` diagnostic. Never drops audio or suppresses warnings.
- **`src/device.rs` — Shared callback/lifecycle seam (no fake `IAudioOutput`):**
  - Extracted `AudioDeviceState` (`try_pause`, `try_resume`, `try_stop`), `SampleFromF32`, and `write_output<T>(...) -> bool` so `cpal`, `WebDevice`, and deterministic unit tests all execute the exact same state-transition and output-render code with zero OS device access.
- **`tests/audio_tests.rs`:** Added deterministic regressions adapted from `Horizon.Tests/Audio/Pass1AudioContentInputTests.cs`:
  - `non_finite_pitch_falls_back_safely` (`NaN`, `+Inf`, `-Inf` in `play` and `set_pitch`).
  - `stream_decode_does_not_hold_mixer_lock` (blocking `AudioStream::read` with bounded deadline + drop guard, proving `play`/`is_playing`/`stop_all` do not deadlock and stream is dropped after `stop_all`).
  - `wav_rejects_overflowing_or_truncated_chunk_size` (`0x7FFF_FFFF`, `0xFFFF_FFFF`, `9999`).
  - `wav_rejects_unsupported_bit_depth` (12-bit PCM).
  - `wav_rejects_missing_or_bad_header_and_empty_format`.

### Root consumer check (advisory — no root/web edits made)

- `src/sound.rs` (`AudioSystem`) and `examples/web_canvas.rs` already use `AudioDevice::{open_or_disabled, disabled, needs_unlock, unlock, pause, resume, stop, mixer}`. No root or `web/` API changes are required.
- Browser owner should rebuild `web_canvas` (and other audio examples) and verify in headless/live Edge that the `ScriptProcessorNode` deprecation warning is gone, playback works after user gesture unlock, and pause/resume/teardown are clean. Note: strict CSP policies blocking `blob:` module URLs trigger the documented `ScriptProcessorNode` fallback with a console warning.

### Verification (real runs, `--locked`, C target, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`)

Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\webAudio\`; crosswalk CSV at `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\webAudio.csv`.

| Command | Result | Log |
| --- | --- | --- |
| `cargo test --locked -p horizon-audio --no-default-features --lib --test audio_tests --no-fail-fast` | **PASS** — `lib` **14/0/0**, `audio_tests` **18/0/0** (exit 0, 0 warnings) | `native-nodefault.log` |
| `cargo test --locked -p horizon-audio --features device --lib --no-fail-fast` | **PASS** — `lib` **14/0/0** (exit 0, 0 warnings; no OS device opened) | `native-device-lib.log` |
| `cargo check --locked -p horizon-audio --features device --tests --target wasm32-unknown-unknown` | **PASS** (exit 0, 0 warnings; compiles `AudioWorklet` + fallback + tests) | `wasm-device-tests.log` |
| `cargo check --locked -p horizon-audio --no-default-features --lib --target wasm32-unknown-unknown` | **PASS** (exit 0, 0 warnings) | `wasm-nodefault-lib.log` |

### Remaining parity gaps & intentional differences

- **Browser runtime unverified here:** `AudioWorklet` execution, autoplay unlock gesture, pause/resume latency, glitch-free playback, and absence of the `ScriptProcessorNode` warning require the browser owner's Edge/WebGPU rerun.
- **`AudioOutputTests` platform-specific parts:** Rust has no injectable `IAudioOutput` trait (intentional; avoids introducing a fake backend abstraction). Format-open failure (`AnOutputThatWontOpenIsNoSoundAndIsLetGo`), mono-device rejection (`AnOutputThatGivesBackMonoIsNoSound`), and pull-on-start ordering (`ThePullCanComeStraightAwayBecauseTheMixerIsThereFirst`) remain backend-specific (`native::NativeDevice::new` / `web::WebDevice::new`).
- **`WaveFile.Is` span helper:** Rust has no public `WaveFile::is` API (`decode_wav` validates internally).
- **`SoundCache` source-key isolation & content/retention tests:** Already tracked separately (`crates/horizon-audio/src/content.rs` keys `load_from_store` by `store.cache_key(path)`); `ASoundIsReadOutOfThePackageAndItsCacheKnowsWhichSource` remains a separate `content`-feature test gap.
- **Root `tests/audio_workflows.rs` device test:** Separate ignored hardware-device test from crate `tests/audio_workflows.rs`; neither was run in this offline pass.

---

## Historical earlier Phase 1 notes (preserved)

Earlier offline runs (logged at `CARGO_BUILD_JOBS=3`):
- `cargo test -p horizon-audio --test audio_workflows --features scene` — PASS (4 passed).
- `cargo test -p horizon-audio --test audio_tests --no-default-features` — PASS (13 passed).
- `cargo check -p horizon-audio --lib --no-default-features --target wasm32-unknown-unknown` — PASS.
- `cargo check -p horizon-audio --lib --no-default-features --features scene --target wasm32-unknown-unknown` — PASS.
- Default-output silent-device lifecycle (opt-in, silence only): `cargo test -p horizon-audio --test audio_workflows --features device -- --ignored device_opens_pauses_and_stops_with_nothing_to_hear --nocapture` — PASS (48000 Hz / 2 ch, all-zero PCM voice completed naturally).
- Root `tests/sound_scene_integration.rs` was previously blocked by unrelated concurrent `horizon-ui` compile errors (`LaidOutPiece.bold_overhang`).
- Defects previously fixed: restored `SceneAudioSource2D`/listener integration behavior; fixed crate workflow test import/path for bundled `Fighter2D` asset and `AudioStream::rewind`.
- Occlusion has no mixer API; host pause is covered via `AudioSystem` offline path in `tests/` / `src/sound.rs`.
