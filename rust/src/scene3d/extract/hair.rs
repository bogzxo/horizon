//! Which figures have strands of hair, see [`Hair3D`], and which bones the strands follow.
//!
//! An instance with strands says in its flags which of its material slots has the hair cards. A view that shows the strands leaves
//! those triangles out, and the cards still throw the shadow.

use super::*;
use crate::components3d::Hair3D;
use crate::render3d::hair::{Groom, Hair};

/// The slot of the cards, and one more, has six bits in the flags.
const CARDS: u32 = 63 << INSTANCE_STRANDS_SHIFT;
/// Grooms and meshes that nobody shows any more are forgotten when there are so many.
const MOST_FITS: usize = 32;

/// How a groom sits on a mesh.
struct Fit {
    mesh: (MeshHandle, u32),
    groom: Arc<Groom>,
    /// The flags of the instance, and for each bone of the groom that of the mesh. `None` if the mesh has none of them.
    is: Option<(u32, Vec<u32>)>,
}

#[derive(Default)]
pub(super) struct Hairs {
    /// The components that are switched on.
    pub listed: Vec<ComponentId>,
    fits: Vec<Fit>,
    /// Instances whose flags name a slot.
    dressed: Vec<u32>,
    pub out: Vec<Hair>,
    /// Whether a groom of the scene is still being read.
    pub is_loading: bool,
}

impl Fit {
    fn new(mesh: (MeshHandle, u32), ready: &ReadyMesh3D, groom: &Arc<Groom>) -> Self {
        let find = |rig: &crate::render3d::nanite::mesh3d::rig::Rig| {
            let number = |name: &String| rig.bones.iter().position(|bone| rig.joints.get(bone.joint as usize).is_some_and(|joint| joint.name == *name));
            let bones: Vec<_> = groom.bones.iter().map(number).collect();
            // A figure without a ponytail of its own keeps those strands on its head.
            let first = bones.iter().flatten().next().copied()?;
            Some(bones.into_iter().map(|bone| bone.unwrap_or(first) as u32).collect())
        };
        let bones = ready.mesh.rig().and_then(|rig| find(rig));
        let slot = ready.slots.iter().position(|name| *name == groom.slot).filter(|slot| *slot < 63);
        let flags = slot.map_or(0, |slot| (slot as u32 + 1) << INSTANCE_STRANDS_SHIFT);
        Self { mesh, groom: groom.clone(), is: bones.map(|bones| (flags, bones)) }
    }
}

impl Extractor3D {
    /// Has the hair of this frame ready. It comes after all instances and their bones are where they belong.
    pub(super) fn dress_hair(&mut self, world: &World) {
        let mut hairs = std::mem::take(&mut self.hairs);
        hairs.out.clear();
        let mut dressed = Vec::with_capacity(hairs.listed.len());
        let files = world.resources.get::<LookFiles3D>();
        hairs.is_loading = files.is_some_and(|files| files.grooms_to_come > 0);
        for id in &hairs.listed {
            let Some(hair) = world.component::<Hair3D>(*id) else { continue };
            let Some(groom) = files.and_then(|files| files.groom(&hair.groom)) else { continue };
            // Its model stands on the same entity.
            let mut at = self.heads.get(id.owner.index()).copied().unwrap_or(NONE);
            while let Some(Some(slot)) = self.slots.get(at as usize) {
                if slot.component.owner == id.owner && matches!(slot.shape, Shape::Mesh(_)) && slot.run.is_some() {
                    break;
                }
                at = slot.next;
            }
            let Some(slot) = self.slots.get(at as usize).and_then(Option::as_ref) else { continue };
            let Some(mesh) = slot.mesh else { continue };
            let (version, Some(ready)) = self.meshes.get(mesh) else { continue };
            let key = (mesh, version);
            let known = hairs.fits.iter().position(|fit| fit.mesh == key && Arc::ptr_eq(&fit.groom, &groom));
            let known = known.unwrap_or_else(|| {
                if hairs.fits.len() >= MOST_FITS {
                    hairs.fits.clear();
                }
                hairs.fits.push(Fit::new(key, ready, &groom));
                hairs.fits.len() - 1
            });
            let Some((flags, bones)) = &hairs.fits[known].is else { continue };
            let now = self.instances[at as usize];
            if now.flags & INSTANCE_SWAYS != 0 {
                continue;
            }
            self.write(at as usize, GpuInstance { flags: now.flags & !CARDS | flags, ..now });
            dressed.push(at);
            hairs.out.push(Hair {
                groom,
                instance: at,
                bones: bones.clone(),
                root: rgb(hair.color, 1.0),
                tip: rgb(hair.tip_color, 1.0),
                thickness: hair.thickness.max(0.0) * 0.001,
                density: hair.density,
                gloss: hair.gloss,
            });
        }
        for at in std::mem::replace(&mut hairs.dressed, dressed) {
            if hairs.dressed.contains(&at) {
                continue;
            }
            // Somebody else may have the place by now. The bits of what sways say something else.
            let now = self.instances[at as usize];
            if now.flags & INSTANCE_SWAYS == 0 {
                self.write(at as usize, GpuInstance { flags: now.flags & !CARDS, ..now });
            }
        }
        self.hairs = hairs;
    }
}
