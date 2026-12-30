//! Geometry for models, tubes and surfaces along a path.

mod bend;
mod frames;
mod junction;
mod strip;
mod sweep;

pub use bend::{Bend, ModelAxis, bend, bend_repeated};
pub use frames::{Frame, FrameMode, Frames};
pub use junction::{
    Crossing, JunctionPlan, JunctionShape, Mouth, crossings, edge_at, junction, junction_mesh,
    junction_plans,
};
pub use strip::{RoadEdge, SKIRT_DEPTH, SURFACE_RISE, road_edges, road_strip};
pub use sweep::{Tube, sweep};

/// Maximum length in meters of a cooked section.
pub const SECTION_LENGTH: f32 = 64.0;
/// Maximum total number of triangles per path.
pub const TRIANGLE_LIMIT: usize = 2_000_000;

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("a path needs at least two distinct finite points")]
    InvalidPath,
    #[error("invalid path distance interval")]
    InvalidInterval,
    #[error("a bent model needs a static mesh with positive length")]
    InvalidModel,
    #[error(transparent)]
    Mesh(#[from] horizon_mesh3d::MeshError),
    #[error("a tube needs a positive radius and 3 to 32 sides")]
    InvalidTube,
    #[error("a road needs a positive surface repeat length")]
    InvalidSurfaceLength,
    #[error("path exceeds the limit of {TRIANGLE_LIMIT} triangles")]
    TriangleLimit,
    #[error("path exceeds the limit of {0} mesh sections")]
    SectionLimit(usize),
}
