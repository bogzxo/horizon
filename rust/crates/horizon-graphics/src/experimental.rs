//! The only unsafe code of Horizon's renderer. A test counts it, see `one_unsafe_expression`.
#![allow(unsafe_code)]

/// Turns on wgpu's experimental features for a device. Only `GraphicsDevice::request_3d_with` calls
/// this, and only for an adapter that has mesh shaders.
pub(crate) fn token() -> wgpu::ExperimentalFeatures {
    // SAFETY: wgpu asks us to accept that these features may still have bugs that lead to undefined
    // behaviour. The shaders that use them go through naga's validation with every runtime check on,
    // and the 3D renderer draws the same image without them where an adapter misbehaves.
    unsafe { wgpu::ExperimentalFeatures::enabled() }
}
