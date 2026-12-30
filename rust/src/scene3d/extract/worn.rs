//! What clothes say about a figure and about each other, for the header of its pose.

use super::*;
use crate::render3d::nanite::mesh3d::rig::BodyZones;
use crate::render3d::trial::BODY_ZONES;

/// How far out something is worn. The one further out is in front where two of them touch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[allow(dead_code)]
pub(super) enum Layer {
    #[default]
    Body,
    Under,
    /// Tights and socks.
    Skin,
    Mid,
    Outer,
}

/// The same for a figure and for a garment, which has the pose of the figure that wears it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Worn {
    /// Covered by something further out. A cluster that shows nothing else isn't drawn.
    pub hidden: BodyZones,
    pub layer: Layer,
}

impl Worn {
    /// Nothing is worn as long as no component says so.
    pub fn of(_: &Walk, _: &Entity) -> Self {
        Self::default()
    }

    /// The third row of the header of a pose. The shaders read the zones in `is_covered`.
    pub fn row(self) -> [f32; 4] {
        let [low, high] = if BODY_ZONES.on() { self.hidden.halves() } else { [0.0; 2] };
        [low, high, f32::from(self.layer as u8), 0.0]
    }
}
