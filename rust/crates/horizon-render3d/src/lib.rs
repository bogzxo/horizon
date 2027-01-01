//! The 3D renderer: every mesh is a cooked cluster mesh, culled on the GPU, drawn into a visibility
//! buffer and shaded once a pixel.
//!
//! The public types of this file, [`frame`], [`pass`], [`resources`], [`shaders`] and [`view`] are
//! frozen after wave 0. Each later slot fills one folder and the shaders it owns:
//!
//! - [`frame`] holds the order of the whole frame and calls one method a step. Methods are empty until
//!   their slot fills them, and a frame with empty steps is still a valid frame.
//! - A folder describes its bindings in a `PASSES` list of [`pass::PassDesc`]. The tests hold every list
//!   to the limits of core WebGPU, and to the shader once it exists.
//! - [`resources`] holds the buffers and textures that more than one folder uses. What only one folder
//!   uses belongs to that folder.
#![forbid(unsafe_code)]

pub use horizon_nanite as nanite;

mod at_once;
pub mod api;
mod budget;
pub mod capture;
mod closing;
pub mod clouds;
mod commands;
pub mod cover;
pub mod cull;
pub mod debug;
pub mod debug_draw;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod every_shader;
pub mod fog;
pub mod frame;
mod forecast;
mod fresh;
pub mod gi;
pub mod glass;
pub mod grass;
pub mod growth;
pub mod hair;
pub mod particles;
mod inputs;
mod late;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod left_out;
mod nearest;
pub mod light;
pub mod look;
pub mod material;
pub mod memory;
mod parts;
pub mod pass;
pub mod post;
mod priority;
pub mod probe;
pub mod raster;
#[cfg(not(target_arch = "wasm32"))]
mod rays;
#[cfg(target_arch = "wasm32")]
mod rehearsal;
mod renderer;
mod upscale;
pub mod resources;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod same_picture;
mod seam;
pub mod shaders;
pub mod shadow;
pub mod sky;
pub mod stream;
pub mod tracks;
pub mod trial;
pub mod vegetation;
pub mod view;
pub mod water;
pub mod weather;
pub mod wind;

pub use api::*;
pub use debug_draw::{DebugDraw3D, DebugDrawing3D, DebugGeometry3D, DebugOcclusion3D, DebugVertex3D, PreparedDebugGeometry3D};
pub use gi::FrameTime;
pub use look::{ColorTable, DirtMask, Lens3D, Look3D, Mask, TableError, TableShare, mix_kelvin};
pub use weather::Weather3D;
#[cfg(target_arch = "wasm32")]
pub use rehearsal::Rehearsal;
pub use renderer::{BeforeStep, HeldStill, Render3D};
pub use seam::{Caps3D, GpuLayer, GpuLayers, HardwareRaster, SoftwareRaster};
