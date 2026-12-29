//! Openings in terrains, for the way into a cellar or a tunnel. The files of the terrain know nothing of them, as with the beds of
//! rivers, so the ground is whole again where a hole has moved away.

use std::collections::BTreeSet;

use glam::{Affine3, IVec2, Vec2, Vec3};
use serde::{Deserialize, Serialize};

use super::place;
use super::terrain::TerrainLook;
use crate::scene::{Component, Context};
use crate::terrain::Area;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HoleShape3D {
    #[default]
    Rectangle,
    /// As wide as `size` along both sides, so it is an ellipse if they aren't the same.
    Disc,
}

/// Takes the ground away from every [`Terrain3D`](super::Terrain3D) above and below it, for the eye and for bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainHole3D {
    /// A rectangle, or a disc that is as wide as `size` along both sides.
    pub shape: HoleShape3D,
    /// Metres along x and z of the entity.
    pub size: Vec2,
}

impl Default for TerrainHole3D {
    fn default() -> Self {
        Self { shape: HoleShape3D::Rectangle, size: Vec2::splat(4.0) }
    }
}

impl Component for TerrainHole3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// A hole at its place in the world.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Opening {
    pub hole: TerrainHole3D,
    pub place: Affine3,
}

impl Opening {
    /// Adds the cells of a terrain whose middles are in it.
    pub fn cells(&self, (look, terrain): (&TerrainLook, &Affine3), into: &mut BTreeSet<(i32, i32)>) {
        let (back, half) = (self.place.inverse(), self.hole.size.abs() * 0.5);
        let own = terrain.inverse() * self.place;
        if !(back.is_finite() && own.is_finite() && half.is_finite()) || half.min_element() <= 0.0 {
            return;
        }
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, z)| {
            let at = own.transform_point3(Vec3::new(x * half.x, 0.0, z * half.y));
            Vec2::new(at.x, at.z) / look.cell
        });
        let (low, high) = corners.iter().fold((Vec2::MAX, Vec2::MIN), |(low, high), at| (low.min(*at), high.max(*at)));
        let whole = Area { max: look.area.max - 1, ..look.area };
        let cells = Area::new(low.floor().as_ivec2(), high.ceil().as_ivec2()).overlap(&whole);
        for (x, z) in (cells.min.y..cells.max.y).flat_map(|z| (cells.min.x..cells.max.x).map(move |x| (x, z))) {
            let middle = (IVec2::new(x, z).as_vec2() + 0.5) * look.cell;
            // Seen from above, however high the ground is there.
            let at = own.inverse().transform_point3(Vec3::new(middle.x, own.translation.y, middle.y));
            let part = Vec2::new(at.x, at.z).abs() / half;
            let is_in = match self.hole.shape {
                HoleShape3D::Rectangle => part.max_element() <= 1.0,
                HoleShape3D::Disc => part.length_squared() <= 1.0,
            };
            if is_in {
                into.insert((x, z));
            }
        }
    }
}
