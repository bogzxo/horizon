//! CPU geometry for buildings and editable blocks.

#![forbid(unsafe_code)]

mod mesh;
mod plan;
mod polygon;
mod roof;

pub use plan::{
    Building, EditableBuilding, FloorPlan, MAX_FLOORS, Opening, OpeningFault, OpeningPlacement, PlanEditError, PlanError, Room,
    Stairwell,
};
pub use polygon::{EditError, Polygon, PolygonMesh, Selection};
pub use roof::{Roof, RoofFault, RoofStyle};
