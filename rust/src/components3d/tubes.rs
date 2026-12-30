//! Cables, ropes and pipes along a path.

use serde::{Deserialize, Serialize};

use super::{AssetPath, place};
use crate::scene::{Component, Context};

/// The most tubes that lie beside each other.
pub(super) const MOST_BESIDE: u32 = 32;
/// The fewest and the most sides that a tube has.
pub(super) const SIDES: [u32; 2] = [3, 32];

/// Reserved for cables, ropes and pipes along the [`Path3D`](crate::nature::Path3D) of the same entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tube3D {
    /// Metres from its middle to its surface.
    pub radius: f32,
    /// How far it hangs down between two points of the path, as a share of their distance.
    pub sag: f32,
    /// How many lie side by side.
    pub count: u32,
    /// Metres from the middle of one to the middle of the next.
    pub spacing: f32,
    /// Metres above the path, or above the ground with follows_terrain.
    pub height: f32,
    /// Whether its points stand as high above the ground as height says.
    pub follows_terrain: bool,
    /// Metres. The radius of the bends at the points of a path with sharp corners.
    pub bend_radius: f32,
    /// Number of sides around the tube.
    pub sides: u32,
    /// The material file of its surface.
    pub material: AssetPath,
    /// Whether things bump into it.
    pub collision: bool,
}

impl Default for Tube3D {
    fn default() -> Self {
        Self {
            radius: 0.05,
            sag: 0.0,
            count: 1,
            spacing: 0.3,
            height: 0.0,
            follows_terrain: false,
            bend_radius: 0.0,
            sides: 12,
            material: AssetPath::default(),
            collision: true,
        }
    }
}

impl Component for Tube3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}
