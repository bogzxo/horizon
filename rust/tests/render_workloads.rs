//! Repeatable render workloads: the same result produced the way a host can produce it in more
//! than one way, with parity assertions in ordinary tests and opt-in timing next to them.
//!
//! What is here, and the C# paths it is held against, is in `docs/coverage/render-workloads.md`.
//!
//! The ordinary tests (`cargo test -p horizon --test render_workloads`) build small scenes and
//! assert that every way gives the same canvas, the same counts and the same repaint decisions.
//! They take a second or two and measure nothing.
//!
//! The timing tests are `#[ignore]`d and need a release build; nothing in them asserts a speed.
//! They run each candidate in a balanced order after warmups and print every raw sample with the
//! counts of the work done:
//!
//! ```text
//! cargo test -p horizon --release --test render_workloads -- --ignored --nocapture --test-threads=1
//! ```
//!
//! See `scripts/measure-render-workloads.ps1`, which sets the target directory, an output
//! directory and the sizes. `HORIZON_WORKLOAD_WARMUPS`, `_ROUNDS` and `_INNER` change the plan,
//! `HORIZON_WORKLOAD_OUT` is a directory that receives one JSON file per workload.
#![cfg(not(target_arch = "wasm32"))]

#[path = "render_workloads/batches.rs"]
mod batches;
#[path = "render_workloads/compositor.rs"]
mod compositor;
#[path = "render_workloads/editor.rs"]
mod editor;
#[path = "render_workloads/support.rs"]
mod support;

use support::Plan;

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_batches_static() {
    let art = batches::Art::new();
    batches::time_static(&art, 2000, Plan::from_env(50)).emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_batches_scroll() {
    let art = batches::Art::new();
    batches::time_scroll(&art, 2000, Plan::from_env(50)).emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_batches_adjacent_textures() {
    let art = batches::Art::new();
    batches::time_batching(&art, 8192, Plan::from_env(50)).emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_compositor_idle() {
    compositor::time(
        "compositor_idle",
        compositor::Change::Nothing,
        8,
        40,
        Plan::from_env(50),
    )
    .emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_compositor_one_module_changes() {
    compositor::time(
        "compositor_one_module",
        compositor::Change::OneModule,
        8,
        40,
        Plan::from_env(50),
    )
    .emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_compositor_every_module_changes() {
    compositor::time(
        "compositor_every_module",
        compositor::Change::EveryModule,
        8,
        40,
        Plan::from_env(50),
    )
    .emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_editor_scroll() {
    let text = editor::document(20_000);
    editor::time_scroll(&text, false, Plan::from_env(100)).emit();
    editor::time_scroll(&text, true, Plan::from_env(100)).emit();
}

#[test]
#[ignore = "release timing workload, see docs/coverage/render-workloads.md"]
fn time_editor_edit() {
    let text = editor::document(20_000);
    editor::time_edit(&text, 20_000, false, Plan::from_env(20)).emit();
    editor::time_edit(&text, 20_000, true, Plan::from_env(20)).emit();
}
