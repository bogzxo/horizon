//! Contract tests for the public desktop platform API, ported from the C# `Horizon.Tests/Platform`
//! suite and the `Core/PlatformPathsTests` it sits beside.
//!
//! The C# tests exercise pure helpers that the Win32 and SDL windows call; the Rust helpers they map to
//! are public in `horizon::desktop`, so the cases run against those and need no window, GPU, display or
//! system clipboard. Anything that touches the disk does so in a folder of its own under the system's
//! temporary folder, which is removed afterwards (see `support::TempTree`). Nothing reads or writes
//! the user's real settings, data, state or cache folders, and nothing sets an environment variable.
//!
//! `docs/coverage/platform-contracts.md` lists which C# test each case comes from, what has no Rust
//! counterpart, and how the portable surface choices compare with the C# expectations.
//!
//! The sample-data and tab workflows are in `desktop_workflows.rs` and `document_tabs.rs`.

#[path = "platform_contracts/backdrop.rs"]
mod backdrop;
#[path = "platform_contracts/bounds.rs"]
mod bounds;
#[path = "platform_contracts/clipboard.rs"]
mod clipboard;
#[path = "platform_contracts/display.rs"]
mod display;
#[path = "platform_contracts/haptics.rs"]
mod haptics;
#[path = "platform_contracts/paths.rs"]
mod paths;
#[path = "platform_contracts/platform_shared.rs"]
mod platform_shared;
#[path = "platform_contracts/storage.rs"]
mod storage;
#[path = "platform_contracts/support.rs"]
mod support;
#[path = "platform_contracts/window_state.rs"]
mod window_state;
