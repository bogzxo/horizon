//! What clothes say about a figure and about each other, for the header of its pose.

use super::*;
use crate::components3d::{GarmentLayer, Garments3D, Materials3D, Outfit3D, worn};
use crate::render3d::nanite::mesh3d::rig::BodyZones;
use crate::render3d::trial::BODY_ZONES;

/// The same for a figure and for a garment, which has the pose of the figure that wears it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Worn {
    /// Covered by something further out. A cluster that shows nothing else isn't drawn.
    pub hidden: BodyZones,
    pub layer: GarmentLayer,
}

impl Worn {
    /// The third row of the header of a pose. The shaders read the zones in `is_covered`.
    pub fn row(self) -> [f32; 4] {
        let [low, middle, high] = if BODY_ZONES.on() { self.hidden.words() } else { [0.0; 3] };
        [low, middle, f32::from(self.layer as u8), high]
    }
}

impl Extractor3D {
    /// What the clothes of an entity say about one of its slots, the figure itself or something that it wears. A garment only covers what
    /// is worn further in, and only once it is drawn: until then there would be a hole in the figure.
    pub(super) fn worn_of(&self, walk: &Walk, entity: &Entity, at: usize) -> Worn {
        if walk.world.resources.get::<Garments3D>().is_none() {
            return Worn::default();
        }
        let (layer, model) = match self.slots[at].as_ref().map(|slot| &slot.shape) {
            Some(Shape::Mesh(_)) => (GarmentLayer::Body, None),
            Some(Shape::Garment(garment)) => (garment.slot().layer(), Some(&garment.mesh.asset)),
            _ => return Worn::default(),
        };
        let hides = component::<Outfit3D>(walk.world, entity).is_none_or(|(_, outfit)| outfit.hide_covered);
        let materials = walk.world.resources.get::<Materials3D>();
        let over = worn(walk.world, entity).filter(|(_, _, file)| {
            hides && file.slot.layer() > layer
                && materials.and_then(|all| all.get(&file.fabric)).is_none_or(|fabric| fabric.can_hide_underlayers())
        });
        let hidden = over.filter(|(id, ..)| self.is_worn(*id)).fold(BodyZones::NONE, |all, (.., file)| {
            let covered = match model {
                None => file.covers,
                Some(model) => file.covers_garments.get(model).copied().unwrap_or_default(),
            };
            all | covered
        });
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
