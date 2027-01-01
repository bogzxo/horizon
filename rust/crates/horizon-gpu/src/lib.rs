//! Horizon GPU devices. Desktop builds talk to the native drivers.
//! Only a browser uses WebGPU at run time.

#[cfg(target_arch = "wasm32")]
pub use wgpu::*;

#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;
