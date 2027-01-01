//! From lists of visible clusters to the visibility buffer (plan section 5.5).

pub mod hardware;
pub mod merge;
pub mod mesh;
pub mod software;
pub mod vertex;

use horizon_gpu::{BindGroupLayoutEntry, ShaderStages};

use crate::pass::storage;
use crate::resources::Gpu;

/// Group 1 of every rasteriser, as `geometry.wgsl` and `raster.wgsl` declare it: instances, headers, page
/// slots, geometry heap, visible clusters, raster list and counters.
pub const fn geometry_bindings(geometry: ShaderStages, lists: ShaderStages) -> [BindGroupLayoutEntry; 7] {
    [
        storage(0, geometry),
        storage(1, geometry),
        storage(2, geometry),
        storage(3, geometry),
        storage(4, geometry),
        storage(5, lists),
        storage(6, lists),
    ]
}

pub struct Raster {
    pub hardware: hardware::Hardware,
    pub software: software::Software,
    pub merge: merge::Merge,
}

impl Raster {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            hardware: hardware::Hardware::new(gpu),
            software: software::Software::new(gpu),
            merge: merge::Merge::new(gpu),
        }
    }
}
