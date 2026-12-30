//! Buildings from a floor plan: an outline, inner walls, openings, floors and a roof.

use glam::{Vec2, Vec4};
use serde::{Deserialize, Serialize};

use super::{AssetPath, place};
use crate::scene::{Component, Context};

/// The most floors that a building has.
pub(super) const MOST_FLOORS: u32 = 64;

const fn roof_thickness() -> f32 {
    0.18
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoofShape3D {
    /// The highest floor is open to the sky.
    None,
    #[default]
    Flat,
    /// Two slopes that meet at a ridge.
    Gable,
    /// A slope on every side.
    Hip,
}

/// Builds a house from the closed [`Path3D`](crate::nature::Path3D) with sharp corners on the same entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloorPlan3D {
    /// Metres from one floor to the next.
    pub height: f32,
    /// Metres. How thick the walls are.
    pub thickness: f32,
    /// How many floors there are, one above the other.
    pub floors: u32,
    /// The walls inside, each from x and z to another x and z of the entity.
    pub inner_walls: Vec<Vec4>,
    /// What is on top.
    pub roof: RoofShape3D,
    /// Degrees. How steep a gable or hip roof is.
    pub roof_pitch: f32,
    /// Metres that the roof stands out beyond the walls.
    pub roof_overhang: f32,
    /// Vertical depth of the roof at the eaves, in metres.
    #[serde(default = "roof_thickness")]
    pub roof_thickness: f32,
    /// The material file of the walls outside.
    pub outer_material: AssetPath,
    /// The material file of the walls inside.
    pub inner_material: AssetPath,
    /// The material file of the floors.
    pub floor_material: AssetPath,
    /// The material file of the roof. Its tile size gives the repeat along the eaves and up the slope.
    pub roof_material: AssetPath,
    /// The material file of the underside and fascia. Empty uses the roof material.
    #[serde(default)]
    pub roof_trim_material: AssetPath,
    /// Whether things bump into it.
    pub collision: bool,
}

impl Default for FloorPlan3D {
    fn default() -> Self {
        Self {
            height: 3.0,
            thickness: 0.25,
            floors: 1,
            inner_walls: vec![],
            roof: RoofShape3D::Flat,
            roof_pitch: 35.0,
            roof_overhang: 0.4,
            roof_thickness: roof_thickness(),
            outer_material: AssetPath::default(),
            inner_material: AssetPath::default(),
            floor_material: AssetPath::default(),
            roof_material: AssetPath::default(),
            roof_trim_material: AssetPath::default(),
            collision: true,
        }
    }
}

impl FloorPlan3D {
    pub fn roof_trim(&self) -> &AssetPath {
        if self.roof_trim_material.is_empty() { &self.roof_material } else { &self.roof_trim_material }
    }
}

impl Component for FloorPlan3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        super::buildings::watch_building(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// Cuts a doorway or window into the parent [`FloorPlan3D`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opening3D {
    /// Which wall it is in. The outer walls come first, in the order of the points of the path, and then the inner ones.
    pub wall: u32,
    /// Metres from the start of the wall to the middle of the opening.
    pub along: f32,
    /// Metres. How wide and how high it is.
    pub size: Vec2,
    /// Metres from the floor to its lower edge, 0 for a door.
    pub sill: f32,
    /// Which floor it is on, 0 for the lowest.
    pub floor: u32,
    /// The model of the door or the window. Without one the opening stays empty.
    pub model: AssetPath,
}

impl Default for Opening3D {
    fn default() -> Self {
        Self { wall: 0, along: 1.0, size: Vec2::new(0.9, 2.1), sill: 0.0, floor: 0, model: AssetPath::default() }
    }
}

impl Component for Opening3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}
