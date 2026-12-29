//! Shared value types, transforms, timing, logging and diagnostics for the Horizon runtime.
pub use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};

mod clock;
mod color;
pub mod diagnostics;
mod geometry;
pub mod logging;
pub mod math;
pub use clock::{MonotonicClock, Stopwatch};
pub use color::{Color, ColorParseError};
pub use geometry::{Insets, Origin, OutlineStep, Rect};
pub mod marching_squares;
pub mod shelf;
pub mod threading;
