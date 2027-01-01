//! One of the places with unsafe code, next to src/trusted.rs and src/card.rs. See `unsafe_is_only_where_it_is_allowed`.
#![allow(unsafe_code)]

/// Enables the experimental shader features for a device. Only `GraphicsDevice::request_3d_with` calls
/// this, and only for an adapter that has mesh shaders or ray queries.
pub(crate) fn token() -> horizon_gpu::ExperimentalFeatures {
    // SAFETY: the feature token acknowledges that these features may still have bugs that lead to undefined
    // behaviour. The shaders that use them go through naga's validation, and the checks for them stay on
    // even in our own shaders, see src/trusted.rs. The 3D renderer draws the same image without them where an
    // adapter misbehaves.
    unsafe { horizon_gpu::ExperimentalFeatures::enabled() }
}
