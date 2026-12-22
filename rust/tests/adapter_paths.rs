//! Real-adapter pixel regressions for the 2D render paths no other test draws: the canvas fragment
//! entry points left over by `horizon-graphics/tests/gpu.rs`, the FXAA scaler, the tint and vignette
//! effect, GPU particle drawing, and the pipeline's exposure, grade, fade and transition passes.
//!
//! Every case draws with the public engine API on a real adapter, reads the pixels back and compares
//! them against a hand-derived oracle (the shader maths written out on the CPU, a Porter-Duff
//! equation, or an invariant such as "premultiplied edges fade as a whole"). The C# counterparts of
//! each case are listed in `docs/coverage/adapter-paths.md`.
//!
//! All cases are `#[ignore = "requires a WebGPU adapter"]` and refuse to run without
//! `HORIZON_GPU_TEST=1`: with the variable missing, or with no adapter, or with only a software
//! adapter (unless `HORIZON_GPU_ALLOW_SOFTWARE=1`), a case FAILS. None can pass without drawing.
//!
//! ```text
//! $env:HORIZON_GPU_TEST = "1"
//! cargo test -p horizon --all-features --test adapter_paths -- --ignored --nocapture --test-threads=1
//! ```
#![cfg(not(target_arch = "wasm32"))]

#[path = "adapter_paths/canvas.rs"]
mod canvas;
#[path = "adapter_paths/effects.rs"]
mod effects;
#[path = "adapter_paths/particles.rs"]
mod particles;
#[path = "adapter_paths/pipeline.rs"]
mod pipeline;
#[path = "adapter_paths/srgb.rs"]
mod srgb;
#[path = "adapter_paths/support.rs"]
mod support;
