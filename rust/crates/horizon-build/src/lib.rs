//! CPU geometry for buildings and editable blocks.

#![forbid(unsafe_code)]

mod mesh;
mod plan;
mod roof;

pub use plan::{
    Building, FloorPlan, MAX_FLOORS, Opening, OpeningFault, OpeningPlacement, PlanError, Room,
    Stairwell,
};
pub use roof::{Roof, RoofFault, RoofStyle};
