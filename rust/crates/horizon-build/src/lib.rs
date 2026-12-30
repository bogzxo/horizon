//! CPU geometry for buildings and editable blocks.

#![forbid(unsafe_code)]

mod mesh;
mod plan;
mod polygon;
mod roof;

pub use plan::{
    Building, FloorPlan, MAX_FLOORS, Opening, OpeningFault, OpeningPlacement, PlanError, Room,
    Stairwell,
};
pub use polygon::{EditError, Polygon, PolygonMesh, Selection};
pub use roof::{Roof, RoofFault, RoofStyle};
