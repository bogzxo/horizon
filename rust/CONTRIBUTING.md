# Contributing to Horizon 2D for Rust

The C# engine (`Horizon/`) and Horizon.UI (`Horizon.UI/`) in the parent directory define the intended behavior. Preserve familiar concepts in a Rust interface rather than translating line by line. Prefer small owned types, traits for behavior, explicit handles for long-lived objects, iterators, `Result` and `Option`. Keep dependencies narrow and each crate buildable on its own.

## Units and conventions

- Time is in seconds. Space is logical pixels; the UI and 2D world both use +X right, +Y down.
- Use `glam` from the workspace for math.
- `horizon_core::Rect { x, y, width, height }` has `f32` fields. Constructors and queries: `Rect::new`, `min()`, `max()`, `size()`, `center()`, `right()`, `bottom()`, `contains(Vec2)`, `inset(Insets)`, `intersection(Rect) -> Option<Rect>`. An edge is inclusive at the top-left and exclusive at the bottom-right.
- `Insets { left, top, right, bottom }` with `Insets::all(v)` and `Insets::symmetric(h, v)`.
- `Color { r, g, b, a }` stores normalized straight-alpha `f32` channels: `Color::rgba`, `rgb8`, `rgba8`, `to_rgba8()`, `from_hex`, plus `WHITE`, `BLACK`, `TRANSPARENT`.
- Rendering uses WebGPU with WGSL, the 0 to 1 depth range and no native-only extensions.
- `unsafe_code` is forbidden, except in modules made for it.

## Unsafe code

A safe way or an established crate with the same speed comes first. Where `unsafe` saves time that can be measured, it is allowed:

- The commit names the time before and after, on a quiet machine.
- A `SAFETY` comment above each one says what must be true, why it is true here and what checks it.
- It stands in a small module of its own behind a safe function. That crate changes `unsafe_code` from `forbid` to `deny`, and a test names the modules that allow it, like `unsafe_is_only_where_it_is_allowed` in `horizon-graphics`.
- Debug builds check the condition where they can, and a test covers the edges.

## Keep it portable

Every library crate must compile for `wasm32-unknown-unknown`.

- No `std::time::Instant` or `SystemTime`; use `web_time`, or `horizon_core::MonotonicClock` for tick sources.
- No `std::thread::spawn` or blocking waits on the Wasm path. Background work goes through `horizon_core::threading::WorkScheduler`, which runs cooperatively from `pump()` in the browser.
- Keep platform code out of simulation and UI crates. Pure logic should be runnable headless.
- Add new shared value types to `horizon-core` rather than duplicating them in another crate.

## Workflow

From `horizon/rust`, with `%USERPROFILE%\.cargo\bin` on `PATH` (see the README):

```sh
cargo fmt --all
cargo check -p horizon-NAME --lib
cargo check -p horizon-NAME --lib --target wasm32-unknown-unknown
cargo check --workspace --lib --keep-going --message-format short
cargo test -p horizon-NAME
```

`scripts/verify.ps1` runs the same steps as a repeatable set. GPU tests are `#[ignore]` and opt-in; run them explicitly on a machine with an adapter. Verify behavior against the C# fixtures and tests (`Horizon.Tests`) where they exist, and say plainly in the change description what was not ported.

## Adding to the port

1. Find the C# source and decide which crate owns it ([PORTING.md](PORTING.md) has the map).
2. Mirror the public concepts and names in idiomatic Rust (`Update(dt)` becomes a trait method, events become `Action`/`Event` values, `null` becomes `Option`).
3. Return `Result` for fallible operations; do not panic on bad input from users, files or clocks.
4. Update the relevant PORTING.md row when a gap closes or a new one is found.
