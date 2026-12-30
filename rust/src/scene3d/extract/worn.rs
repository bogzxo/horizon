//! What clothes say about a figure and about each other, for the header of its pose.

use super::*;
use crate::components3d::{GarmentSlot, Garments3D, Outfit3D, worn};
use crate::render3d::nanite::mesh3d::rig::BodyZones;
use crate::render3d::trial::BODY_ZONES;

/// How far out something is worn. The one further out is in front where two of them touch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Layer {
    #[default]
    Body,
    Under,
    /// Tights and socks.
    Skin,
    Mid,
    Outer,
}

impl Layer {
    const fn of(slot: GarmentSlot) -> Self {
        match slot {
            GarmentSlot::Under => Self::Under,
            GarmentSlot::Skin => Self::Skin,
            GarmentSlot::Outer | GarmentSlot::Hat => Self::Outer,
            GarmentSlot::Neck | GarmentSlot::Top | GarmentSlot::Hands | GarmentSlot::Waist | GarmentSlot::Legs | GarmentSlot::Full | GarmentSlot::Shoes => Self::Mid,
        }
    }
}

/// The same for a figure and for a garment, which has the pose of the figure that wears it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Worn {
    /// Covered by something further out. A cluster that shows nothing else isn't drawn.
    pub hidden: BodyZones,
    pub layer: Layer,
}

impl Worn {
    /// The third row of the header of a pose. The shaders read the zones in `is_covered`.
    pub fn row(self) -> [f32; 4] {
        let [low, high] = if BODY_ZONES.on() { self.hidden.halves() } else { [0.0; 2] };
        [low, high, f32::from(self.layer as u8), 0.0]
    }
}

impl Extractor3D {
    /// What the clothes of an entity say about one of its slots, the figure itself or something that it wears. A garment only covers what
    /// is worn further in, and only once it is drawn: until then there would be a hole in the figure.
    pub(super) fn worn_of(&self, walk: &Walk, entity: &Entity, at: usize) -> Worn {
        if walk.world.resources.get::<Garments3D>().is_none() {
            return Worn::default();
        }
        let layer = match self.slots[at].as_ref().map(|slot| &slot.shape) {
            Some(Shape::Mesh(_)) => Layer::Body,
            Some(Shape::Garment(garment)) => Layer::of(garment.slot()),
            _ => return Worn::default(),
        };
        let hides = component::<Outfit3D>(walk.world, entity).is_none_or(|(_, outfit)| outfit.hide_covered);
        let over = worn(walk.world, entity).filter(|(_, _, file)| hides && Layer::of(file.slot) > layer);
        let hidden = over.filter(|(id, ..)| self.is_worn(*id)).fold(BodyZones::NONE, |all, (.., file)| all | file.covers);
        Worn { hidden, layer }
    }

    /// Whether a garment was drawn in the last walk.
    fn is_worn(&self, id: ComponentId) -> bool {
        let mut at = self.heads.get(id.owner.index()).copied().unwrap_or(NONE);
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            if slot.component == id {
                return self.clothes.fits(id) && slot.mesh.is_some_and(|mesh| self.meshes.get(mesh).1.is_some());
            }
            at = slot.next;
        }
        false
    }
}
