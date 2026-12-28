# Contributing to Horizon

This workspace is the engine. The C# projects in the parent directory (`Horizon/`, `Horizon.UI/`) are its previous version and no longer define the behavior. Prefer small owned types, traits for behavior, explicit handles for long-lived objects, iterators, `Result` and `Option`. Keep dependencies narrow and each crate buildable on its own.

## Units and conventions

- Time is in seconds. Space is logical pixels; the UI and 2D world both use +X right, +Y down.
- Use `glam` from the workspace for math.
- `horizon_core::Rect { x, y, width, height }` has `f32` fields. Constructors and queries: `Rect::new`, `min()`, `max()`, `size()`, `center()`, `right()`, `bottom()`, `contains(Vec2)`, `inset(Insets)`, `intersection(Rect) -> Option<Rect>`. An edge is inclusive at the top-left and exclusive at the bottom-right.
- `Insets { left, top, right, bottom }` with `Insets::all(v)` and `Insets::symmetric(h, v)`.
- `Color { r, g, b, a }` stores normalized straight-alpha `f32` channels: `Color::rgba`, `rgb8`, `rgba8`, `to_rgba8()`, `from_hex`, plus `WHITE`, `BLACK`, `TRANSPARENT`.
- Rendering uses WebGPU with WGSL and the 0 to 1 depth range. Code that runs in the browser uses no native-only extensions.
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

`scripts/verify.ps1` runs the same steps as a repeatable set. GPU tests are `#[ignore]` and opt-in; run them explicitly on a machine with an adapter. The change description states what was tested and what was not.

## Adding a feature

1. Decide which crate owns it. Code that more than one crate needs belongs in a lower crate, not in a copy.
2. Return `Result` for operations that can fail. Do not panic on invalid input from users, files or clocks.
3. Document new public types. If scripts can use them, add them to the schema of HIDL, from which the reference is generated.
4. Add tests that run without a GPU where possible.
