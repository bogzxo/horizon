# Contributing to Horizon

Engineering standards and workflow for the `horizon/rust` workspace. The C# projects in the parent directory (`Horizon/`, `Horizon.UI/`) are legacy and no longer define behavior.

- Prefer small owned types, traits for polymorphism, explicit handles for long-lived objects, iterators, `Result`, and `Option`.
- Keep dependency trees narrow and every crate buildable standalone.

## Units and conventions

- Time uses seconds, and screen/UI/2D world coordinates use logical pixels with `+X` right and `+Y` down.
- Use the workspace `glam` dependency for math.
- `horizon_core::Rect { x, y, width, height }` uses `f32` fields with top-left inclusive and bottom-right exclusive edges (`Rect::new`, `min()`, `max()`, `size()`, `center()`, `right()`, `bottom()`, `contains(Vec2)`, `inset(Insets)`, `intersection(Rect) -> Option<Rect>`).
- `Insets { left, top, right, bottom }` provides `Insets::all(v)` and `Insets::symmetric(h, v)`.
- `Color { r, g, b, a }` stores normalized straight-alpha `f32` channels (`Color::rgba`, `rgb8`, `rgba8`, `to_rgba8()`, `from_hex`, `WHITE`, `BLACK`, `TRANSPARENT`).
- Render through Horizon GPU. Desktop drivers target DX12, Vulkan and Metal. Browser builds use WebGPU. Shared WGSL shaders use a `0` to `1` depth range. Keep native calls in the native backend and its private drivers.
- `unsafe_code` is forbidden by default except in explicitly designated modules.

## Unsafe code

Prefer safe Rust or an established crate when performance is equivalent. When `unsafe` delivers a measurable speedup:

- Record before-and-after timings from a quiet machine in the commit message.
- Place a `SAFETY` comment above every `unsafe` block stating the invariant, why it holds, and what enforces it.
- Isolate the code in a small dedicated module behind a safe API, change the crate lint from `forbid` to `deny`, and add an allowlist test such as `unsafe_is_only_where_it_is_allowed` in `horizon-graphics`.
- Add debug assertions for the precondition where practical and unit tests covering boundary cases.

## Keep it portable

Every library crate must compile for `wasm32-unknown-unknown`.

- Never use `std::time::Instant` or `SystemTime` directly (use `web_time`, or `horizon_core::MonotonicClock` for ticks).
- Never use `std::thread::spawn` or blocking waits on the Wasm path (route background work through `horizon_core::threading::WorkScheduler`, driven cooperatively via `pump()` in browsers).
- Keep platform I/O out of simulation and UI crates so pure logic runs headless.
- Add shared value types to `horizon-core` instead of duplicating them across crates.

## Workflow

Run from `horizon/rust` with Cargo on `PATH`:

```sh
cargo fmt --all
cargo check -p horizon-NAME --lib
cargo check -p horizon-NAME --lib --target wasm32-unknown-unknown
cargo check --workspace --lib --keep-going --message-format short
cargo test -p horizon-NAME
```

- `scripts/verify.ps1` runs the full static and opt-in runtime checks repeatably.
- GPU tests are marked `#[ignore]` and require an explicit run on a machine with a GPU adapter.
- State clearly in every change description what was tested and what wasn't.

## Adding a feature

1. Place shared functionality in the lowest owning crate rather than duplicating it.
2. Return `Result` for fallible operations and never panic on invalid user, file, or clock input.
3. Document new public types and register script-visible APIs in the HIDL schema so the reference stays in sync.
4. Add headless unit tests wherever a GPU isn't required.
