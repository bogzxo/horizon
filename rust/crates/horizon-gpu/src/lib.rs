//! Horizon GPU devices. Desktop builds talk to the native drivers.
//! Only a browser uses WebGPU at run time.

mod models;
pub use models::{DlssModel, MetalFxMode, RayModel};

#[cfg(target_arch = "wasm32")]
pub use wgpu::*;

#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

/// Contents begin and end in one render pass. On GPUs with on-chip tile
/// storage this lets the driver omit the backing allocation altogether.
/// Clear at the start, discard at the end. Never sample or copy this target.
pub fn transient_attachment_usage() -> TextureUsages {
    #[cfg(not(target_arch = "wasm32"))]
    { TextureUsages::RENDER_ATTACHMENT | TextureUsages::TRANSIENT_ATTACHMENT }
    #[cfg(target_arch = "wasm32")]
    { TextureUsages::RENDER_ATTACHMENT }
}
