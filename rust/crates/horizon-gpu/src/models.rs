//! Model preferences can be serialized and loaded on every host, even if the
//! native runtime used to create the project is unavailable.

/// Apple scaling algorithm. A requested mode can be authored on any host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetalFxMode {
    Spatial,
    Temporal,
    Denoised,
}

/// NVIDIA Super Resolution and DLAA model preference. Automatic keeps the
/// driver's choice for each quality mode. Other values are requests, not a
/// guarantee that the installed plugin loaded a particular model.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u32)]
pub enum DlssModel {
    #[default]
    Automatic = 0,
    J = 10,
    K = 11,
    L = 12,
    M = 13,
}

/// Ray Reconstruction uses a different set of neural models from DLSS SR.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u32)]
pub enum RayModel {
    #[default]
    Automatic = 0,
    D = 4,
    E = 5,
    F = 6,
}
