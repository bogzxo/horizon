//! Models whose parts are placed many times, such as a tree of a few twigs: near by their parts are drawn, each an
//! instance of a mesh that all of them share, and far away the model as one mesh. See
//! [`parts`](crate::render3d::nanite::parts) for how the two change over.
//!
//! The instances of the parts follow the slot of the model. Their own places in the list have no slot.

use std::sync::Arc;

use glam::Affine3A;

use super::*;
use crate::render3d::nanite::mesh3d::import::ModelOutline;
use crate::render3d::nanite::parts::{self, Part};

/// Clusters of the whole, without bricks, from which on it is worth drawing instead of its parts.
const FEW: usize = 32;
/// Each mesh has to stand in the model this often on average, or sharing saves nothing.
const OFTEN: usize = 4;
/// A model with more parts than this is a scene and not a plant.
const MOST_PARTS: usize = 4_096;

/// The meshes of a model and where they stand in it.
#[derive(Default)]
pub(super) struct Outline {
    meshes: Vec<AssetPath>,
    places: Vec<(usize, Affine3A)>,
}

impl Outline {
    /// Nothing, if the model gains nothing from shared parts.
    pub fn new(asset: &AssetPath, model: &ModelOutline) -> Self {
        let mut whole: Vec<Affine3A> = vec![];
        let mut places = vec![];
        for node in &model.nodes {
            let place = node.parent.map_or(Affine3A::IDENTITY, |parent| whole[parent]) * node.transform;
            whole.push(place);
            places.extend(node.mesh.map(|mesh| (mesh, place)));
        }
        let mut used: Vec<usize> = places.iter().map(|(mesh, _)| *mesh).collect();
        used.sort_unstable();
        used.dedup();
        if used.is_empty() || places.len() < used.len() * OFTEN || places.len() > MOST_PARTS {
            return Self::default();
        }
        places.iter_mut().for_each(|(mesh, _)| *mesh = used.binary_search(mesh).unwrap_or(0));
        Self { meshes: used.iter().map(|mesh| asset.with_part(&model.parts[*mesh])).collect(), places }
    }
}

/// One mesh of a plant, with the materials it has in it.
struct Shared {
    mesh: MeshHandle,
    /// Of the mesh the materials were chosen for.
    version: u32,
    materials: Option<RunId>,
    textures: Option<UsesId>,
    raster: u32,
}

/// The parts of one slot.
pub(super) struct Plant {
    /// Of the mesh of the whole.
    version: u32,
    outline: Arc<Outline>,
    shared: Vec<Shared>,
    /// Places in the list of instances, one for each of the outline.
    at: Vec<u32>,
    error: f32,
    /// Of the texture table when the materials were chosen.
    textures: u32,
}

impl Plant {
    /// Lets it choose its materials again.
    pub fn repaint(&mut self) {
        self.shared.iter_mut().for_each(|shared| shared.version = 0);
    }

    /// The textures went with their table, and nothing is to be given back.
    pub fn forget_textures(&mut self) {
        self.shared.iter_mut().for_each(|shared| (shared.version, shared.textures) = (0, None));
    }

    /// Whether a mesh or texture of a part is another one than in the last frame.
    pub fn is_behind(&self, meshes: &MeshTable, uses: &UseTable) -> bool {
        self.shared.iter().any(|shared| {
            shared.version != meshes.get(shared.mesh).0 || shared.textures.is_some_and(|set| uses.is_new(set))
        })
    }
}

impl Extractor3D {
    /// Draws the parts of a model near by instead of the whole, for models that place each of their meshes several
    /// times. Off by default. Switching it off takes effect for a model when its mesh changes.
    pub fn share_parts(&mut self, on: bool) {
        self.visits.all |= self.shares != on;
        self.shares = on;
    }

    /// Gets a slot its parts if its model has any, and follows their meshes.
    pub(super) fn grow(&mut self, at: usize) {
        let Some(slot) = &mut self.slots[at] else {
            return;
        };
        // The wind moves a mesh by where its own ground is, and a part doesn't know where that of the whole is.
        let (Shape::Mesh(model), Some(mesh)) = (&slot.shape, slot.mesh) else {
            return;
        };
        if model.plant().is_some() {
            return;
        }
        let asset = &model.asset;
        let (version, ready) = self.meshes.get(mesh);
        if slot.plant.as_ref().is_none_or(|plant| plant.version != version) {
            let Some(ready) = ready else { return };
            let error = parts::whole_error(&*ready.mesh, FEW);
            let known = self.outlines.get(asset).filter(|(of, _)| *of == version);
            let outline = known.map(|(_, outline)| outline.clone()).unwrap_or_else(|| {
                let outline = Arc::new(self.meshes.outline(asset).map(|o| Outline::new(asset, &o)).unwrap_or_default());
                self.outlines.insert(asset.clone(), (version, outline.clone()));
                outline
            });
            let old = slot.plant.take();
            // The new ones first, so that a mesh in both isn't given up in between.
            let shared = outline.meshes.iter().filter_map(|part| self.meshes.file(part, None)).map(|mesh| Shared {
                mesh,
                version: 0,
                materials: None,
                textures: None,
                raster: 0,
            });
            let plant = Plant { version, shared: shared.collect(), outline, at: vec![], error, textures: 0 };
            slot.made_for = None;
            if let Some(old) = old {
                self.uproot(*old);
            }
            let Some(slot) = &mut self.slots[at] else {
                return;
            };
            slot.plant = Some(Box::new(plant));
        }

        let Some(Slot { plant: Some(plant), overrides, made_for, .. }) = self.slots[at].as_deref_mut() else {
            return;
        };
        let since = std::mem::replace(&mut plant.textures, self.textures.version);
        for shared in &mut plant.shared {
            let (version, ready) = self.meshes.get(shared.mesh);
            let changed = |set| self.uses.changed_since(set, &self.textures, since);
            if shared.version == version && !shared.textures.is_some_and(changed) {
                continue;
            }
            (shared.version, *made_for) = (version, None);
            let old = (shared.materials.take(), shared.textures.take());
            if let Some(ready) = ready {
                let own = |i: usize| ready.materials.get(i).and_then(Option::as_ref);
                let count = (ready.mesh.header().material_slot_count as usize).max(1);
                let run = self.materials.acquire((0..count).map(|i| {
                    let name = ready.slots.get(i).map_or("", String::as_str);
                    // The whole has the same textures, and says how large they are seen.
                    let metres = 0.0;
                    // A material without a name is for the first slot of the whole, which no part can know.
                    if let Some(from) = overrides.iter().rfind(|m| !m.slot.is_empty() && m.slot == name) {
                        textured(from, own(i).map(|own| (own, &*ready.textures)), None, metres, &mut self.textures, &mut self.used)
                    } else if let Some(from) = own(i) {
                        imported(from, &ready.textures, metres, &mut self.textures, &mut self.used)
                    } else {
                        GpuMaterial::default().into()
                    }
                }));
                shared.materials = Some(run);
                shared.textures = self.uses.acquire(&mut self.used, &mut self.textures);
                let cooked = |i: usize| own(i).is_some_and(|m| m.two_sided || m.alpha_cutout > 0.0);
                let outlined = |i: usize| {
                    let name = ready.slots.get(i).map_or("", String::as_str);
                    let from = overrides.iter().rfind(|m| !m.slot.is_empty() && m.slot == name);
                    ready.outlined.get(i) == Some(&true) && keeps_holes(from, own(i))
                };
                // They grow in a field or a forest, whether the wind moves them or not.
                shared.raster = self.materials.raster_flags(run, cooked, outlined, |_| 1.0);
            }
            if let Some(run) = old.0 {
                self.materials.release(run);
            }
            if let Some(set) = old.1 {
                self.uses.release(set, &mut self.textures);
            }
        }
    }

    /// Writes the instances of the parts of a slot, whose own instance will be `now`, and makes that step aside for
    /// them. Until all of their meshes are there the whole is drawn at every distance.
    pub(super) fn place_parts(&mut self, at: usize, now: &mut GpuInstance) {
        let Some(slot) = &mut self.slots[at] else {
            return;
        };
        let Some(mut plant) = slot.plant.take() else {
            return;
        };
        let shown = now.flags & INSTANCE_VISIBLE != 0 && !plant.shared.is_empty();
        let mut made = std::mem::take(&mut self.made_parts);
        made.clear();
        if shown
            && plant.shared.len() == plant.outline.meshes.len()
            && plant.shared.iter().all(|s| s.materials.is_some())
        {
            let all: Vec<Part> = plant
                .outline
                .places
                .iter()
                .map(|(mesh, place)| {
                    let shared = &plant.shared[*mesh];
                    Part {
                        mesh: shared.mesh.0,
                        material_base: shared.materials.map_or(0, |run| self.materials.base(run)),
                        flags: shared.raster,
                        place: *place,
                    }
                })
                .collect();
            while plant.at.len() < all.len() {
                plant.at.push(self.vacant() as u32);
            }
            parts::place(now, at as u32, plant.error, &all, &mut made);
        }
        for (index, place) in plant.at.iter().enumerate() {
            self.write(*place as usize, made.get(index).copied().unwrap_or(GpuInstance::zeroed()));
        }
        self.made_parts = made;
        if let Some(slot) = &mut self.slots[at] {
            slot.plant = Some(plant);
        }
    }

    /// Gives back everything a plant had.
    pub(super) fn uproot(&mut self, plant: Plant) {
        for shared in plant.shared {
            self.meshes.release(shared.mesh);
            if let Some(run) = shared.materials {
                self.materials.release(run);
            }
            if let Some(set) = shared.textures {
                self.uses.release(set, &mut self.textures);
            }
        }
        for at in plant.at {
            self.write(at as usize, GpuInstance::zeroed());
            self.free.push(at);
        }
    }

    /// The slot of the model that an instance is a part of, or its own.
    pub(super) fn trunk(&self, instance: u32) -> Option<&Slot> {
        match self.slots.get(instance as usize)? {
            Some(slot) => Some(slot),
            None => {
                let part = &self.instances[instance as usize];
                if part.flags & crops::ENDS == crops::ENDS {
                    return self.slots.get(*self.heads.get(part.entity as usize)? as usize)?.as_deref();
                }
                let is_part = part.flags & INSTANCE_PART != 0;
                is_part.then(|| self.slots.get(part.user as usize)?.as_deref()).flatten()
            }
        }
    }
}
