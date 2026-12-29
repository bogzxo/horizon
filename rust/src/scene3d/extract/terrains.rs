//! Ground that somebody has sculpted. It is drawn in pieces, each an instance with a mesh of its own, so that a brush only makes
//! those anew that are under it.

use std::collections::{BTreeMap, HashMap};

use glam::{Affine3, IVec2, Vec3};

use super::{CALM, Extractor3D, Keep, Shape, Walk};
use crate::assets3d::MeshSource;
use crate::components3d::{Terrain3D, TerrainHeights3D, TerrainLook};
use crate::core::diagnostics::SlowRender;
use crate::scene::{ComponentId, Entity, EntityId, World};
use crate::terrain::{Area, Heights};

/// The terrains of a scene that have heights.
#[derive(Default)]
pub(super) struct Terrains {
    all: HashMap<ComponentId, Ground>,
    /// Of all heights, when somebody last looked for who has new ones.
    version: u64,
}

struct Ground {
    look: TerrainLook,
    /// The version of its heights that `pieces` go by. `None` before they are read.
    seen: Option<u64>,
    /// By x and z.
    pieces: BTreeMap<(i32, i32), Piece>,
}

struct Piece {
    /// Its place in the list of instances.
    at: u32,
    /// Its mesh is that of older heights.
    is_old: bool,
    /// Frames until the mesh of its last change is made with all levels and kept, 0 if it is.
    calm: u32,
}

impl Terrains {
    /// Whether the files of a terrain aren't read yet.
    pub fn is_loading(&self) -> bool {
        self.all.values().any(|ground| ground.seen.is_none())
    }

    /// Entities whose heights are others than they were.
    pub fn with_new_heights(&mut self, world: &World) -> Vec<EntityId> {
        let Some(heights) = world.resources.get::<TerrainHeights3D>() else { return vec![] };
        if std::mem::replace(&mut self.version, heights.version()) == heights.version() {
            return vec![];
        }
        // One whose entity went before its heights came has no piece that anybody would miss.
        self.all.retain(|component, _| world.component::<Terrain3D>(*component).is_some());
        let is_new = |ground: &Ground| heights.since(&ground.look.path, ground.seen).is_some_and(|now| ground.seen != Some(now.version));
        self.all.iter().filter(|(_, ground)| is_new(ground)).map(|(component, _)| component.owner).collect()
    }

    /// Somebody else gets the place of a piece.
    pub fn forget(&mut self, component: ComponentId, piece: IVec2) {
        if let Some(ground) = self.all.get_mut(&component) {
            ground.pieces.remove(&(piece.x, piece.y));
            if ground.pieces.is_empty() && ground.seen.is_some() {
                self.all.remove(&component);
            }
        }
    }
}

impl Extractor3D {
    /// Brings all pieces of a terrain up to date. Returns whether it has any.
    pub(super) fn terrain(
        &mut self,
        walk: &Walk<'_>,
        entity: &Entity,
        component: ComponentId,
        look: TerrainLook,
        (matrix, shown): (Affine3, bool),
    ) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let look = match crate::scene3d::streaming::authored::section(walk.world, component.owner) {
            Some(area) => TerrainLook { area, ..look },
            None => look,
        };
        #[cfg(not(target_arch = "wasm32"))]
        let areas = crate::scene3d::streaming::authored::visible_sections(walk.world, component.owner);
        #[cfg(target_arch = "wasm32")]
        let areas: Option<&[Area]> = None;
        let pieces = || {
            areas.unwrap_or(std::slice::from_ref(&look.area)).iter().flat_map(|&area| {
                Area { max: area.max - 1, ..area }.squares(crate::terrain::PIECE)
            })
        };
        let _slow = SlowRender::scope("a terrain", "bring up to date");
        // In no list as long as it is worked on, because its pieces are made with the help of all others.
        let known = self.terrains.all.remove(&component);
        let mut ground = known.unwrap_or_else(|| Ground { look: look.clone(), seen: None, pieces: BTreeMap::new() });
        if (&ground.look.path, ground.look.cell) != (&look.path, look.cell) {
            ground.seen = None;
        }
        let heights = walk.world.resources.get::<TerrainHeights3D>();
        let now = heights.and_then(|heights| heights.since(&look.path, ground.seen));
        let mut goes_on = false;
        if let Some(now) = &now
            && (ground.seen != Some(now.version) || ground.look != look)
        {
            for piece in look.changed(now.changed) {
                if let Some(piece) = ground.pieces.get_mut(&(piece.x, piece.y)) {
                    piece.is_old = true;
                }
            }
            ground.seen = Some(now.version);
        }
        if let Some(now) = &now {
            // They share their tiles with those of the world.
            let mut own: Option<Heights> = None;
            let mut source = |piece: IVec2| {
                let own = own.get_or_insert_with(|| now.heights.clone().with_cell(look.cell));
                MeshSource::Terrain(own.part(Area::of_piece(piece)))
            };
            for place in pieces() {
                let piece = ground.pieces.entry((place.x, place.y)).or_insert_with(|| {
                    let mesh = self.meshes.terrain(component, place, || source(place));
                    Piece { at: self.new_slot(component, Shape::Terrain(place), mesh, Vec3::ONE) as u32, is_old: false, calm: 0 }
                });
                let mesh = self.slots[piece.at as usize].as_ref().and_then(|slot| slot.mesh);
                if let Some(mesh) = mesh {
                    if piece.is_old {
                        if self.meshes.recut(mesh, source(place), Keep::Passing) {
                            (piece.is_old, piece.calm) = (false, CALM);
                        }
                    } else if piece.calm > 1 || (piece.calm == 1 && self.meshes.recut(mesh, source(place), Keep::Final)) {
                        piece.calm -= 1;
                    }
                    goes_on |= piece.is_old || piece.calm > 0;
                }
            }
        }
        // Those beyond a new edge aren't visited, so they are gone after this frame.
        for place in pieces() {
            if let Some(piece) = ground.pieces.get(&(place.x, place.y)) {
                self.instance(walk, entity, piece.at as usize, matrix, shown);
            }
        }
        ground.look = look;
        let is_there = !ground.pieces.is_empty();
        self.terrains.all.insert(component, ground);
        if goes_on {
            self.visits.next_time(component.owner);
        }
        is_there
    }
}
