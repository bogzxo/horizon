//! A mesh library in memory, for the tests of this module and for the window test.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use glam::{Affine3A, Vec3};

use crate::assets3d::pieces::broken_up;
use crate::assets3d::{AssetPath, CookId, CookTicket, Keep, MeshSource, Whole};
use crate::blockout3d::BlockKey;
use crate::blockout3d::shape::canonical_spec;
use crate::components3d::provide_collision;
use crate::render3d::nanite::mesh3d::import::{ImportedNode, ModelOutline};
use crate::render3d::nanite::{CollisionMesh, CookOptions, MeshAsset, PlantSway, SerialJobs, cook, fixtures};
use crate::scene::{EntityId, Spatial, Transform3D, World};
use crate::scene3d::meshes::{MeshLibrary3D, MeshState3D, ReadyMesh3D};

#[derive(Default)]
pub(super) struct Shelf {
    pub(super) tickets: Vec<Option<MeshSource>>,
    /// Requests are answered with "waiting" while this is on.
    pub(super) slow: bool,
    /// Goes up when the file on disk changes.
    pub(super) edition: u64,
    pub(super) files: HashMap<u64, ReadyMesh3D>,
    /// Models that are something else than `files`.
    pub(super) others: HashMap<&'static str, ReadyMesh3D>,
    /// Collision triangles provided once `slow` is off.
    pub(super) collisions: HashMap<AssetPath, CollisionMesh>,
    pub(super) blocks: Mutex<HashMap<BlockKey, ReadyMesh3D>>,
    pub(super) pieces: Mutex<HashMap<CookId, ReadyMesh3D>>,
    /// What tickets had before their last replacement, while `slow` is on.
    pub(super) before: HashMap<u64, ReadyMesh3D>,
    pub(super) replaced: Vec<Keep>,
    /// Every model is a trunk with seven twigs, a metre apart along X.
    pub(super) tree: bool,
}

pub(super) fn ready(mesh: Arc<dyn MeshAsset>) -> ReadyMesh3D {
    let slots = ["left".to_string(), "right".to_string()];
    ReadyMesh3D { mesh, slots: slots.into(), texture_metres: [].into(), outlined: [].into(), materials: [None].into(), textures: [].into() }
}

impl MeshLibrary3D for Shelf {
    fn request(&mut self, source: MeshSource, _: Option<PlantSway>) -> CookTicket {
        self.files.entry(self.edition).or_insert_with(|| ready(Arc::new(fixtures::three_levels())));
        self.tickets.push(Some(source));
        CookTicket(self.tickets.len() as u64)
    }
    fn state(&self, ticket: CookTicket) -> MeshState3D {
        if self.slow {
            return self.before.get(&ticket.0).map_or(MeshState3D::Waiting, |mesh| MeshState3D::Ready(mesh.clone()));
        }
        match &self.tickets[ticket.0 as usize - 1] {
            None => MeshState3D::Failed("released".into()),
            Some(MeshSource::File(path)) if path.as_str() == "missing.glb" => MeshState3D::Failed("no file".into()),
            Some(MeshSource::File(path)) if self.others.contains_key(path.as_str()) => MeshState3D::Ready(self.others[path.as_str()].clone()),
            Some(MeshSource::File(_) | MeshSource::Terrain(_) | MeshSource::Made(_)) => MeshState3D::Ready(self.files[&self.edition].clone()),
            Some(MeshSource::Block(spec)) => {
                let mut blocks = self.blocks.lock().unwrap();
                let make = || {
                    let mesh = canonical_spec(spec).mesh();
                    ready(Arc::new(cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap()))
                };
                MeshState3D::Ready(blocks.entry(spec.canonical().0).or_insert_with(make).clone())
            }
            Some(MeshSource::Pieces(pieces)) => {
                let Whole::Block(tree) = &pieces.of else { return MeshState3D::Failed("no file".into()) };
                let make = || {
                    let mesh = broken_up(&tree.mesh().unwrap(), &pieces.cutting, &crate::blockout3d::pieces::serial).unwrap();
                    let slots = mesh.slots.iter().map(|slot| slot.name.clone()).collect();
                    ReadyMesh3D { slots, ..ready(Arc::new(cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap())) }
                };
                MeshState3D::Ready(self.pieces.lock().unwrap().entry(pieces.id()).or_insert_with(make).clone())
            }
            Some(MeshSource::Cut(tree)) => {
                let mesh = match tree.mesh() {
                    Ok(mesh) => mesh,
                    Err(problem) => return MeshState3D::Failed(problem.to_string()),
                };
                let slots = mesh.slots.iter().map(|slot| slot.name.clone()).collect();
                let mesh = Arc::new(cook(&mesh, &CookOptions::default(), &SerialJobs).unwrap());
                MeshState3D::Ready(ReadyMesh3D { slots, ..ready(mesh) })
            }
        }
    }
    fn replace(&mut self, ticket: CookTicket, source: MeshSource, keep: Keep) -> bool {
        if self.slow {
            return false;
        }
        if let MeshState3D::Ready(mesh) = self.state(ticket) {
            self.before.insert(ticket.0, mesh);
        }
        self.tickets[ticket.0 as usize - 1] = Some(source);
        self.replaced.push(keep);
        true
    }
    fn is_replacing(&self, _: CookTicket) -> bool {
        self.slow
    }
    fn outline(&self, _: &AssetPath) -> Option<ModelOutline> {
        let node = |i: usize| ImportedNode {
            name: String::new(),
            parent: i.checked_sub(1),
            transform: Affine3A::from_translation(if i > 0 { Vec3::X } else { Vec3::ZERO }),
            mesh: Some(usize::from(i > 0)),
            skin: None,
        };
        self.tree.then(|| ModelOutline {
            nodes: (0..8).map(node).collect(),
            parts: vec!["Trunk".into(), "Twig".into()],
        })
    }
    fn version(&self) -> u64 {
        self.edition
    }
    fn release(&mut self, ticket: CookTicket) {
        self.tickets[ticket.0 as usize - 1] = None;
    }
    fn provide_collisions(&mut self, world: &mut World) {
        if self.slow {
            return;
        }
        for (asset, mesh) in &self.collisions {
            if world.resources.get::<crate::components3d::MeshShapes3D>().and_then(|shapes| shapes.get(asset)).is_none() {
                provide_collision(world, asset, mesh);
            }
        }
    }
}

pub(super) fn place(world: &mut World, at: Vec3) -> EntityId {
    let id = world.spawn("thing");
    world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
    id
}
