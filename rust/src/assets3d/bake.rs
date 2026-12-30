//! Files of things that break. `name.chunks.glb` holds the chunks of a model with what physics needs of them, so that a game
//! cuts nothing, and `name.rubble.glb` is one ordinary mesh of the chunks where they lie at some moment.
//!
//! In the first one each chunk goes with a node of its own, so any 3D program can move them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::{Affine3A, Mat3A, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::cache::digest;
use super::{AssetPath, CookFailure, CookId, PiecesOf, Whole, flatten};
use crate::blockout3d::pieces::{Bond, Hull, INTERIOR, Piece, Pieces, PiecesError, cut};
use crate::physics3d::{Bond3D, Fragment3D, Fragments3D};
use crate::render3d::nanite::mesh3d::export::{Export, extras_of, glb};
use crate::render3d::nanite::mesh3d::import::{self, FolderFiles, ImportFiles, ImportedImage, ImportedMaterial};
use crate::render3d::nanite::mesh3d::rig::{Bone, Influence, Joint, Placement, Rig};
use crate::render3d::nanite::mesh3d::{MaterialSlot, TriMesh};

/// Goes up when files from before can't be read any more.
const VERSION: u32 = 1;

/// What a file of chunks says besides its meshes.
#[derive(Serialize, Deserialize)]
struct Chunks {
    version: u32,
    /// What was cut, and how.
    of: PiecesOf,
    /// Of the model file, to see later whether it has changed.
    content: CookId,
    volume: f32,
    /// Hulls, volumes and bonds.
    physics: Fragments3D,
}

/// Whether a file of chunks still fits what it was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BakeState {
    UpToDate,
    /// The model or the settings have changed since.
    Outdated,
    /// There is no such file, or it can't be read.
    Missing,
}

/// Something that was written.
#[derive(Clone, Debug, PartialEq)]
pub struct Bake {
    /// The content of the `.glb` file.
    pub bytes: Vec<u8>,
    pub chunks: usize,
    pub triangles: usize,
}

/// A model as it is before it is cut.
pub(super) struct Source {
    pub mesh: TriMesh,
    /// By slot.
    pub materials: Vec<ImportedMaterial>,
    pub images: Vec<ImportedImage>,
    pub content: CookId,
}

pub(super) fn failure(file: &str, message: impl Into<String>) -> CookFailure {
    CookFailure::Bake { file: file.into(), message: message.into() }
}

/// All threads but those that somebody works with.
pub(super) fn spread(count: usize, job: Arc<dyn Fn(usize) + Send + Sync>) {
    let threads = std::thread::available_parallelism().map_or(1, |all| all.get().saturating_sub(2).max(1)).min(count);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    if at >= count {
                        return;
                    }
                    job(at);
                }
            });
        }
    });
}

pub(super) fn source_of(root: &Path, whole: &Whole) -> Result<Source, CookFailure> {
    let block = |mesh: TriMesh, content| {
        let materials = mesh.slots.iter().map(|slot| {
            let (color, metallic, roughness) = crate::scene3d::block_look(&slot.name);
            ImportedMaterial { name: slot.name.clone(), base_color: Vec4::from(color), metallic, roughness, ..Default::default() }
        }).collect();
        Source { mesh, materials, images: vec![], content }
    };
    let path = match whole {
        Whole::Model(path) => path,
        Whole::Block(tree) => {
            let mesh = tree.mesh()?;
            return Ok(block(mesh, digest(format!("{tree:?}").as_bytes())));
        }
        Whole::Made(recipe) => {
            let read = |path: &AssetPath| {
                FolderFiles::in_project(root, path.as_str()).and_then(|files| files.read(path.as_str()))
                    .map_err(|why| failure(path.as_str(), why.to_string()))
            };
            let (mesh, _) = super::building::mesh(recipe, true, |path| read(path).map(|bytes| bytes.to_vec()))?;
            let content = generated_content(recipe, |path| read(path).ok().map(|bytes| bytes.to_vec()))
                .unwrap_or_else(|| recipe.key());
            return Ok(block(mesh, content));
        }
    };
    if super::kitchen::is_cooked(path.file()) {
        return Err(PiecesError::Cooked.into());
    }
    let refuse = |source| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) };
    let files = FolderFiles::in_project(root, path.file()).map_err(refuse)?;
    // The same path without any `..` in it.
    let name = path.file().rsplit('/').next().unwrap_or_default();
    let name = if files.folder().is_empty() { name.to_owned() } else { format!("{}/{name}", files.folder()) };
    let bytes = files.read(&name).map_err(refuse)?;
    let model = match path.split().1 {
        Some(part) => import::import_part(&name, &bytes, &files, part),
        None => import::import(&name, &bytes, &files),
    };
    let model = model.map_err(|error| CookFailure::Import(Arc::new(error)))?;
    let (mesh, slots) = flatten(&model).map_err(|message| failure(path.as_str(), message))?;
    let material = |(slot, number): (&MaterialSlot, &Option<usize>)| {
        let known = number.and_then(|number| model.materials.get(number)).cloned();
        ImportedMaterial { name: slot.name.clone(), ..known.unwrap_or_default() }
    };
    let materials = mesh.slots.iter().zip(&slots).map(material).collect();
    Ok(Source { mesh, materials, images: model.images, content: digest(&bytes) })
}

/// The chunks of something, from its file if there is one.
fn chunks_of(root: &Path, pieces: &PiecesOf, source: &Source) -> Result<Pieces, CookFailure> {
    if pieces.baked.is_empty() {
        return Ok(cut(&source.mesh, &pieces.cutting, &spread)?);
    }
    let files = FolderFiles::in_project(root, pieces.baked.as_str());
    let files = files.map_err(|why| failure(pieces.baked.as_str(), why.to_string()))?;
    read_chunks(&pieces.baked, &files, &source.mesh.slots).map(|(pieces, _)| pieces)
}

/// The material for each slot of the chunks. That of the cracks looks as the first one does.
fn materials_of(pieces: &Pieces, source: &Source) -> Vec<ImportedMaterial> {
    let slots = pieces.pieces.first().map_or(&[][..], |piece| &piece.mesh.slots);
    let own = |slot: &MaterialSlot| {
        let at = source.mesh.slots.iter().position(|old| old == slot).unwrap_or(0);
        ImportedMaterial { name: slot.name.clone(), ..source.materials.get(at).cloned().unwrap_or_default() }
    };
    slots.iter().map(own).collect()
}

/// Several meshes with the same slots as one.
pub(super) fn append(all: &mut TriMesh, mesh: &TriMesh, place: Option<&Affine3A>) {
    let first = all.positions.len() as u32;
    match place {
        None => {
            all.positions.extend(&mesh.positions);
            all.normals.extend(&mesh.normals);
        }
        Some(place) => {
            let normals = Mat3A::inverse(&place.matrix3).transpose();
            all.positions.extend(mesh.positions.iter().map(|p| place.transform_point3(*p)));
            all.normals.extend(mesh.normals.iter().map(|n| (normals * *n).try_normalize().unwrap_or(Vec3::Y)));
        }
    }
    all.uvs.extend(&mesh.uvs);
    if let Some(colors) = &mesh.colors {
        all.colors.get_or_insert_default().extend(colors);
    }
    let mirrored = place.is_some_and(|place| place.matrix3.determinant() < 0.0);
    all.indices.extend(mesh.indices.iter().map(|corners| {
        let [a, b, c] = corners.map(|corner| corner + first);
        if mirrored { [a, c, b] } else { [a, b, c] }
    }));
    all.triangle_slots.extend(&mesh.triangle_slots);
    if all.slots.is_empty() {
        all.slots.clone_from(&mesh.slots);
    }
}

fn written(name: &str, mesh: &TriMesh, materials: &[ImportedMaterial], images: &[ImportedImage], extras: Option<&serde_json::Value>, chunks: usize) -> Result<Bake, CookFailure> {
    let export = Export { name, mesh, materials, images, extras };
    let bytes = glb(&export).map_err(|error| failure(name, error.to_string()))?;
    Ok(Bake { bytes, chunks, triangles: mesh.indices.len() })
}

/// Cuts something and gives the file of its chunks. It works on many threads and still takes seconds for a large model, so
/// nobody calls it who has to draw. The textures stay in the model, which the game needs as long as the thing is whole.
pub fn bake_chunks(root: &Path, pieces: &PiecesOf) -> Result<Bake, CookFailure> {
    let pieces = PiecesOf { baked: AssetPath::default(), ..pieces.clone() };
    let source = source_of(root, &pieces.of)?;
    let done = chunks_of(root, &pieces, &source)?;
    let mut materials = materials_of(&done, &source);
    for material in &mut materials {
        [material.base_color_map, material.normal_map, material.orm_map, material.emissive_map] = [None; 4];
    }
    let mut mesh = TriMesh::default();
    let mut rig = Rig::default();
    for (number, piece) in (0u32..).zip(&done.pieces) {
        append(&mut mesh, &piece.mesh, None);
        mesh.influences.resize(mesh.positions.len(), Influence::stiff(number as u8));
        rig.joints.push(Joint {
            name: format!("chunk_{number:03}"),
            parent: None,
            rest: Placement { translation: piece.middle, ..Placement::IDENTITY },
        });
        rig.bones.push(Bone { joint: number, bind: Affine3A::from_translation(-piece.middle), low: Vec3::ONE, high: Vec3::ZERO });
    }
    mesh.rig = Some(Arc::new(rig));
    let physics = Fragments3D {
        pieces: done.pieces.iter().map(fragment).collect(),
        bonds: done.bonds.iter().map(|bond| Bond3D { pieces: bond.pieces, area: bond.area, middle: bond.middle }).collect(),
        scale: pieces.cutting.scale.abs(),
    };
    let about = Chunks { version: VERSION, of: pieces, content: source.content, volume: done.volume, physics };
    let about = serde_json::to_value(about).map_err(|error| failure("chunks", error.to_string()))?;
    let extras = serde_json::json!({ "horizon_chunks": about });
    written("chunks", &mesh, &materials, &[], Some(&extras), done.pieces.len())
}

pub(super) fn fragment(piece: &Piece) -> Fragment3D {
    Fragment3D {
        points: piece.hull.points.clone(),
        triangles: piece.hull.triangles.clone(),
        middle: piece.middle,
        volume: piece.volume,
        length: piece.length,
    }
}

/// Only the pictures that somebody looks at. The materials that are used find theirs in them, and the others have none.
pub(super) fn used_images(materials: &mut [ImportedMaterial], used: &[bool], all: &[ImportedImage]) -> Vec<ImportedImage> {
    let mut images: Vec<ImportedImage> = vec![];
    let mut known: HashMap<usize, usize> = HashMap::new();
    for (material, used) in materials.iter_mut().zip(used) {
        for map in [&mut material.base_color_map, &mut material.normal_map, &mut material.orm_map, &mut material.emissive_map] {
            *map = map.filter(|_| *used).and_then(|image| {
                let from = all.get(image).filter(|from| !from.pixels.is_empty())?;
                Some(*known.entry(image).or_insert_with(|| {
                    images.push(from.clone());
                    images.len() - 1
                }))
            });
        }
    }
    images
}

/// One mesh of the chunks where they are. `places` brings each of them from the space of the whole to that of the new mesh, and
/// one without a place is gone. It has all the textures it needs.
pub fn bake_rubble(root: &Path, pieces: &PiecesOf, places: &[Option<Affine3A>]) -> Result<Bake, CookFailure> {
    let source = source_of(root, &pieces.of)?;
    let done = chunks_of(root, pieces, &source)?;
    if places.len() != done.pieces.len() {
        return Err(failure("rubble", format!("{} positions for {} chunks. The model has changed", places.len(), done.pieces.len())));
    }
    let mut mesh = TriMesh::default();
    let mut chunks = 0;
    for (piece, place) in done.pieces.iter().zip(places) {
        if let Some(place) = place.filter(|place| place.is_finite() && place.matrix3.determinant().abs() > 1e-9) {
            append(&mut mesh, &piece.mesh, Some(&place));
            chunks += 1;
        }
    }
    if mesh.is_empty() {
        return Err(failure("rubble", "no chunk is left"));
    }
    let mut materials = materials_of(&done, &source);
    let used: Vec<bool> = (0..materials.len()).map(|slot| mesh.triangle_slots.iter().any(|own| usize::from(*own) == slot)).collect();
    let images = used_images(&mut materials, &used, &source.images);
    written("rubble", &mesh, &materials, &images, None, chunks)
}

fn about_of(bytes: &[u8]) -> Option<Chunks> {
    let mut extras = extras_of(bytes)?;
    serde_json::from_value(extras.get_mut("horizon_chunks")?.take()).ok().filter(|about: &Chunks| about.version == VERSION)
}

/// The chunks in a file, and the scale for which they were cut. `slots` are those of the model, by whose names the chunks find
/// their materials.
pub(super) fn read_chunks(path: &AssetPath, files: &dyn ImportFiles, slots: &[MaterialSlot]) -> Result<(Pieces, Vec3), CookFailure> {
    let refuse = |message: &str| failure(path.as_str(), message);
    let bytes = files.read(path.as_str()).map_err(|source| CookFailure::File { path: path.as_str().into(), source: Arc::new(source) })?;
    let about = about_of(&bytes).ok_or_else(|| refuse("the file has no data about chunks. Bake it again"))?;
    // Checks every number.
    let physics = Fragments3D::from_bytes(&about.physics.to_bytes()).ok_or_else(|| refuse("the data about the chunks is damaged. Bake it again"))?;
    let model = import::import(path.as_str(), &bytes, files).map_err(|error| CookFailure::Import(Arc::new(error)))?;
    let read = model.meshes.first().map(|mesh| &mesh.mesh).filter(|mesh| mesh.influences.len() == mesh.positions.len());
    let read = read.ok_or_else(|| refuse("the file has no chunks. Bake it again"))?;

    let own: Vec<u8> = read
        .slots
        .iter()
        .map(|slot| slots.iter().position(|known| known.name == slot.name && slot.name != INTERIOR).unwrap_or(slots.len()) as u8)
        .collect();
    let mut all_slots = slots.to_vec();
    all_slots.push(MaterialSlot::opaque(INTERIOR));
    let empty = || TriMesh { slots: all_slots.clone(), colors: read.colors.as_ref().map(|_| Vec::new()), ..TriMesh::default() };
    let mut meshes: Vec<TriMesh> = physics.pieces.iter().map(|_| empty()).collect();
    let mut places: HashMap<(usize, u32), u32> = HashMap::new();
    for (corners, slot) in read.indices.iter().zip(&read.triangle_slots) {
        let chunk = usize::from(read.influences[corners[0] as usize].bones[0]);
        let mesh = meshes.get_mut(chunk).ok_or_else(|| refuse("the file has more chunks than its data says. Bake it again"))?;
        let corners = corners.map(|corner| {
            *places.entry((chunk, corner)).or_insert_with(|| {
                let from = corner as usize;
                mesh.positions.push(read.positions[from]);
                mesh.normals.push(read.normals[from]);
                mesh.uvs.push(read.uvs[from]);
                if let (Some(colors), Some(all)) = (&mut mesh.colors, &read.colors) {
                    colors.push(all[from]);
                }
                mesh.positions.len() as u32 - 1
            })
        });
        mesh.indices.push(corners);
        mesh.triangle_slots.push(own.get(usize::from(*slot)).copied().unwrap_or(0));
    }
    let piece = |(mesh, from): (TriMesh, Fragment3D)| Piece {
        mesh,
        hull: Hull { points: from.points, triangles: from.triangles },
        middle: from.middle,
        volume: from.volume,
        length: from.length,
    };
    let bonds = physics.bonds.iter().map(|bond| Bond { pieces: bond.pieces, area: bond.area, middle: bond.middle }).collect();
    let pieces = meshes.into_iter().zip(physics.pieces).map(piece).collect();
    Ok((Pieces { pieces, bonds, volume: about.volume }, physics.scale))
}

/// The content of a model as it is now.
pub(super) fn digest_of(root: &Path, whole: &Whole) -> Option<CookId> {
    match whole {
        Whole::Model(path) => {
            let path = path.file();
            let bytes = FolderFiles::in_project(root, path).and_then(|files| files.read(path)).ok()?;
            Some(digest(&bytes))
        }
        Whole::Block(tree) => Some(digest(format!("{tree:?}").as_bytes())),
        Whole::Made(recipe) => generated_content(recipe, |asset| {
            let path = asset.as_str();
            FolderFiles::in_project(root, path).and_then(|files| files.read(path)).ok().map(|bytes| bytes.to_vec())
        }),
    }
}

/// Whether the chunks in `file` are those that these settings give now. It reads the model, so it takes as long as that.
pub fn bake_state(root: &Path, pieces: &PiecesOf, file: &AssetPath) -> BakeState {
    let read = |path: &str| FolderFiles::in_project(root, path).and_then(|files| files.read(path)).ok();
    let Some(about) = read(file.as_str()).and_then(|bytes| about_of(&bytes)) else { return BakeState::Missing };
    let content = digest_of(root, &pieces.of);
    let now = PiecesOf { baked: AssetPath::default(), ..pieces.clone() };
    if about.of.is_like(&now) && content == Some(about.content) { BakeState::UpToDate } else { BakeState::Outdated }
}

fn generated_content(recipe: &super::MadeMesh, read: impl FnOnce(&AssetPath) -> Option<Vec<u8>>) -> Option<CookId> {
    match recipe {
        super::MadeMesh::Polygon { file, .. } => read(file).map(|bytes| {
            super::key::Key::new("edited block contents").part(&recipe.key().0).part(&bytes).finish()
        }),
        _ => Some(recipe.key()),
    }
}
