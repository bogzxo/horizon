//! What a [`Growth3D`] has let grow, as the renderer takes it: one record for each model, whose number is in the materials of the
//! model, and the material of each kind.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::components3d::{Growth3D, Growths3D, MeshShapes3D, Shown3D};
use crate::render3d::growth::{GrowthKind, GrowthSet};

/// The material of one kind, for as long as it grows.
struct Coat {
    asset: AssetPath,
    run: RunId,
    uses: Option<UsesId>,
    /// Of the textures and of the material files that it was made from.
    versions: (u32, u64),
    /// The walk that last came by.
    seen: u32,
}

#[derive(Default)]
pub(super) struct Overgrown {
    /// Tells the covers of this scene from those of any other.
    own: u64,
    /// The number of each model, counted from 1. It has that until nothing grows on it any more.
    numbers: BTreeMap<EntityId, u32>,
    free: Vec<u32>,
    coats: HashMap<ComponentId, Coat>,
    /// By number, less one.
    sets: Vec<GrowthSet>,
    /// How the textures of the kinds are seen.
    pub sights: Vec<Sight>,
}

impl Overgrown {
    /// What a material of this entity carries. 0 where nothing grows.
    pub fn number(&self, id: EntityId) -> u32 {
        self.numbers.get(&id).copied().unwrap_or(0)
    }

    pub fn sets(&self) -> &[GrowthSet] {
        &self.sets
    }

    /// Takes in what has grown, before anybody is visited. Returns the entities that have another number now.
    pub fn look(
        &mut self,
        world: &World,
        walk: u32,
        materials: &mut MaterialTable,
        textures: &mut TextureTable,
        uses: &mut UseTable,
        used: &mut Vec<Used>,
    ) -> Vec<EntityId> {
        self.sights.clear();
        let grown = world.resources.get::<Growths3D>();
        if grown.is_none() && self.numbers.is_empty() {
            return vec![];
        }
        if self.own == 0 {
            static LAST: AtomicU64 = AtomicU64::new(0);
            self.own = LAST.fetch_add(1, Ordering::Relaxed) + 1;
        }
        let models: BTreeSet<EntityId> = grown.into_iter().flat_map(Growths3D::models).collect();
        let mut others: Vec<EntityId> = vec![];
        self.numbers.retain(|id, number| {
            let stays = models.contains(id);
            if !stays {
                self.free.push(*number);
                others.push(*id);
            }
            stays
        });
        self.sets.iter_mut().for_each(|set| set.kinds.clear());
        for id in models {
            let (Some(entity), Some(grown)) = (world.entity(id), grown) else { continue };
            // The first of two that are as strong wins, so they come in the order in which the entity has them.
            let kinds: Vec<(ComponentId, &Shown3D)> = entity.component_infos().filter_map(|info| Some((info.id, grown.shown(info.id)?))).collect();
            let Some((_, first)) = kinds.first() else { continue };
            let number = *self.numbers.entry(id).or_insert_with(|| {
                others.push(id);
                self.free.pop().unwrap_or_else(|| {
                    self.sets.push(GrowthSet { size: 0.0, kinds: vec![] });
                    self.sets.len() as u32
                })
            });
            let room = room_of(world, id);
            let size = first.size;
            let mut set = GrowthSet { size, kinds: Vec::with_capacity(kinds.len()) };
            for (component, shown) in kinds {
                let Some(look) = world.component::<Growth3D>(component) else { continue };
                // Cells of one size for each model, that of what is painted on it.
                if shown.size != size {
                    continue;
                }
                let coat = self.coat(world, component, look, materials, textures, uses, used);
                coat.seen = walk;
                if let (Some(textures), Some((low, high))) = (coat.uses, room) {
                    self.sights.push(Sight { low, high, scale: 1.0, textures });
                }
                let Some(material) = materials.earth(self.coats[&component].run, 0) else { continue };
                set.kinds.push(GrowthKind { material, joints: look.joints, key: self.key(component), cover: shown.cover.clone() });
            }
            self.sets[number as usize - 1] = set;
        }
        let gone: Vec<_> = self.coats.extract_if(|_, coat| coat.seen != walk).collect();
        for (_, coat) in gone {
            drop_coat(coat, materials, textures, uses);
        }
        others
    }

    fn key(&self, component: ComponentId) -> u64 {
        let mut hash = DefaultHasher::new();
        (self.own, component).hash(&mut hash);
        hash.finish()
    }

    /// Finds the material of a kind.
    #[allow(clippy::too_many_arguments)]
    fn coat(
        &mut self,
        world: &World,
        component: ComponentId,
        look: &Growth3D,
        materials: &mut MaterialTable,
        textures: &mut TextureTable,
        uses: &mut UseTable,
        used: &mut Vec<Used>,
    ) -> &mut Coat {
        let files = world.resources.get::<Materials3D>();
        let versions = (textures.version, files.map_or(0, Materials3D::version));
        let old = self.coats.remove(&component);
        let is_known = old.as_ref().is_some_and(|coat| {
            coat.asset == look.material && coat.versions.1 == versions.1 && !coat.uses.is_some_and(|set| uses.changed_since(set, textures, coat.versions.0))
        });
        let coat = match old {
            Some(old) if is_known => Coat { versions, ..old },
            old => {
                let from = Material3D { material: look.material.clone(), ..Material3D::default() };
                let over = Materials3D::resolved(files, &from);
                // As a layer it is only what it is by itself, without files it gets no layer or detail of its own.
                let dressed = soaking(made(textured(&over, None, None, f32::INFINITY, textures, used), Some(over.surface)), &over);
                let run = materials.acquire(std::iter::once(dressed));
                let coat = Coat { asset: look.material.clone(), run, uses: uses.acquire(used, textures), versions: (textures.version, versions.1), seen: 0 };
                // The new one first, so that a texture in both stays where it is.
                if let Some(old) = old {
                    drop_coat(old, materials, textures, uses);
                }
                coat
            }
        };
        self.coats.entry(component).insert_entry(coat).into_mut()
    }
}

fn drop_coat(coat: Coat, materials: &mut MaterialTable, textures: &mut TextureTable, uses: &mut UseTable) {
    materials.release(coat.run);
    if let Some(set) = coat.uses {
        uses.release(set, textures);
    }
}

/// The corners of a box around a model in the world.
fn room_of(world: &World, id: EntityId) -> Option<(Vec3, Vec3)> {
    let mesh = world.entity(id)?.enabled_components::<Mesh3D>().next()?;
    let [low, high] = world.resources.get::<MeshShapes3D>()?.bounds(&mesh.asset)?;
    let matrix = world.world_matrix(id)?;
    let (middle, half) = (matrix.transform_point3((low + high) * 0.5), (high - low) * 0.5);
    let axes = matrix.matrix3;
    let half = Vec3::from(axes.x_axis.abs()) * half.x + Vec3::from(axes.y_axis.abs()) * half.y + Vec3::from(axes.z_axis.abs()) * half.z;
    Some((middle - half, middle + half))
}
