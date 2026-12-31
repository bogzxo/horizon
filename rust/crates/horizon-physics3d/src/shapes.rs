use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Quat, Vec3};
use horizon_terrain::Part;
use rapier3d::math::Pose;
use rapier3d::parry::query::{Ray, RayCast};
use rapier3d::parry::shape::{
    ConvexPolyhedron, HeightField, HeightFieldCellStatus, HeightFieldFlags, SharedShape, TriMesh, TriMeshFlags,
};
use rapier3d::parry::utils::Array2;

use crate::convert::{pose, vec3, vector};
use crate::scaled::Scaled;

/// The content hash of a static shape. Equal shapes share one key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ShapeKey(pub [u8; 32]);

#[derive(Clone, Debug, PartialEq)]
pub enum ShapePiece {
    Box {
        center: Vec3,
        rotation: Quat,
        half_extent: Vec3,
    },
    Ball {
        center: Vec3,
        radius: f32,
    },
    /// Along Y.
    Cylinder {
        center: Vec3,
        half_height: f32,
        radius: f32,
    },
    /// Along Y. `half_height` is that of the straight part.
    Capsule {
        center: Vec3,
        half_height: f32,
        radius: f32,
    },
    /// The hull of these points.
    Convex {
        points: Vec<Vec3>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeData {
    /// Triangles, such as the collision section of a `.hmesh`, which is shared with whoever read it.
    Mesh { positions: Arc<[[f32; 3]]>, indices: Arc<[[u32; 3]]> },
    /// What a prototype block is made of.
    Pieces(Vec<ShapePiece>),
    /// What something breaks into.
    Fragments(Fragments3D),
    /// A piece of a terrain. The shape lies around its own middle, see [`TerrainCollider3D::offset`](crate::TerrainCollider3D).
    Heights(Part),
}

/// A piece of something that breaks, in the space of the whole.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Fragment3D {
    /// The corners of a closed convex body that touches no other piece.
    pub points: Vec<Vec3>,
    /// Counter-clockwise from outside.
    pub triangles: Vec<[u32; 3]>,
    /// The middle of its volume.
    pub middle: Vec3,
    /// Cubic metres.
    pub volume: f32,
    /// Metres across, where it is longest.
    pub length: f32,
}

/// Where two pieces hold on to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Bond3D {
    pub pieces: [u16; 2],
    /// Square metres in which they touch.
    pub area: f32,
    /// The middle of that.
    pub middle: Vec3,
}

/// All pieces of something that breaks. Volumes, areas and lengths are those in the world for something that is scaled as much
/// as `scale`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Fragments3D {
    pub pieces: Vec<Fragment3D>,
    pub bonds: Vec<Bond3D>,
    pub scale: Vec3,
}

impl Fragments3D {
    /// For the file of a cooked mesh.
    pub fn to_bytes(&self) -> Vec<u8> {
        // Numbers and lists of them always can be written.
        bincode::serialize(self).unwrap_or_default()
    }

    /// `None` for bytes that somebody else has written.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        use bincode::Options;
        // Without a limit a damaged length would ask for more memory than there is.
        let options = bincode::DefaultOptions::new().with_fixint_encoding().with_limit(bytes.len() as u64);
        options.deserialize(bytes).ok().filter(Self::is_sound)
    }

    /// By how much volumes are larger at another scale.
    pub(crate) fn growth(&self, scale: Vec3) -> f32 {
        let was = self.scale.abs().element_product();
        if was > 0.0 { scale.abs().element_product() / was } else { 0.0 }
    }

    /// The same for lengths, which grow by the axis that grows most.
    pub fn longer(&self, scale: Vec3) -> f32 {
        (scale.abs() / self.scale.abs()).max_element()
    }

    /// A piece that is loose and no longer than so many metres at this scale is dust and splinters and has no body.
    pub fn dust(&self, scale: Vec3) -> f32 {
        const DUST: f32 = 0.1;
        // Of small things so much of their length.
        const SHARE: f32 = 0.25;
        let (low, high) = self.pieces.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), piece| {
            (low.min(piece.middle), high.max(piece.middle))
        });
        DUST.min(((high - low) * scale).length() * SHARE)
    }

    /// Whether every number in it can be used.
    pub(crate) fn is_sound(&self) -> bool {
        let count = self.pieces.len();
        let whole = |piece: &Fragment3D| {
            let corners = piece.points.len();
            piece.points.iter().all(|point| point.is_finite())
                && piece.triangles.iter().flatten().all(|corner| (*corner as usize) < corners)
                && piece.middle.is_finite()
                && piece.volume.is_finite()
                && piece.length.is_finite()
        };
        (2..=usize::from(u16::MAX)).contains(&count)
            && self.pieces.iter().all(whole)
            && self.bonds.iter().all(|bond| {
                bond.pieces.iter().all(|piece| usize::from(*piece) < count) && bond.middle.is_finite() && bond.area >= 0.0
            })
    }
}

impl Fragment3D {
    fn shape(&self, scale: Vec3) -> Option<SharedShape> {
        let points: Vec<_> = self.points.iter().map(|point| vector(*point * scale)).collect();
        if points.len() < 4 {
            return None;
        }
        // Seen in a mirror, every side is turned the other way.
        let mirrored = scale.element_product() < 0.0;
        let sides: Vec<_> = self.triangles.iter().map(|&[a, b, c]| if mirrored { [a, c, b] } else { [a, b, c] }).collect();
        let known = ConvexPolyhedron::from_convex_mesh(points.clone(), &sides);
        known.or_else(|| ConvexPolyhedron::from_convex_hull(&points)).map(SharedShape::new)
    }

    fn box_at(&self, scale: Vec3) -> Option<SharedShape> {
        if self.points.len() < 4 {
            return None;
        }
        let (low, high) = self.points.iter().map(|point| *point * scale).fold(
            (Vec3::INFINITY, Vec3::NEG_INFINITY),
            |(low, high), point| (low.min(point), high.max(point)),
        );
        let half = (high - low) * 0.5;
        if !half.is_finite() || half.min_element() <= 0.0 {
            return None;
        }
        let center = (low + high) * 0.5;
        // A compound keeps the offset from the model origin and identifies the temporary shape.
        Some(SharedShape::compound(vec![(
            Pose::translation(center.x, center.y, center.z),
            SharedShape::cuboid(half.x, half.y, half.z),
        )]))
    }
}

pub(crate) fn worker_hulls() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("HORIZON_TRIAL_WORKER_HULLS").is_some_and(|value| value == "1"))
}

/// Every static shape a world may use. It is filled from cooked meshes and blocks, never from a snapshot.
#[derive(Clone, Debug)]
pub struct ShapeRegistry {
    shapes: BTreeMap<ShapeKey, SharedData>,
    losses: u64,
}

/// A static shape and what was worked out from it, for a [`ShapeRegistry`]. Its copies share both, so one thread can work out
/// what the world of another one will ask for.
#[derive(Clone, Debug)]
pub struct SharedData {
    data: Arc<ShapeData>,
    worked_out: Arc<WorkedOut>,
}

/// Keeps what takes long to work out from triangles for the next start. The names stand for the triangles and for what was made
/// of them, so what is there under a name never changes. Whoever keeps it finds out by themselves whether it was damaged.
pub trait ShapeStore: Send + Sync {
    fn has(&self, name: &str) -> bool;
    fn read(&self, name: &str) -> Option<Vec<u8>>;
    /// Nobody is told if it can't, since it is only worked out again then.
    fn write(&self, name: &str, bytes: Vec<u8>);
}

/// What the bytes of a [`ShapeStore`] are made by. Another release of the physics engine may lay out its shapes in another way
/// or calculate them differently, and doesn't read those of this one.
const MADE_BY: &str = "rapier3d =0.36.1, 1";

/// Where the shapes of some triangles are kept.
#[derive(Clone)]
struct Kept {
    key: ShapeKey,
    store: Arc<dyn ShapeStore>,
}

impl Kept {
    /// Every corner lies at its own place in a mesh of another scale, so that is a part of the name.
    fn name(&self, scale: Vec3, hull: bool) -> String {
        let key: String = self.key.0.iter().map(|byte| format!("{byte:02x}")).collect();
        let [x, y, z] = scale.to_array().map(f32::to_bits);
        format!("{MADE_BY} {key} {x:08x} {y:08x} {z:08x} {}", if hull { "hull" } else { "mesh" })
    }

    /// Reads a shape, or makes it and keeps it if `writes` says so. Nothing is kept of triangles that make no shape.
    fn get<T: serde::Serialize + serde::de::DeserializeOwned>(&self, name: &str, writes: bool, make: impl FnOnce() -> Option<T>) -> Option<T> {
        if let Some(there) = self.store.read(name).and_then(|bytes| bincode::deserialize(&bytes).ok()) {
            return Some(there);
        }
        let made = make()?;
        if writes && let Ok(bytes) = bincode::serialize(&made) {
            self.store.write(name, bytes);
        }
        Some(made)
    }
}

/// What was worked out from the triangles of a shape at their own size. Things that stand around are of all sizes, and
/// working it out for each took seconds in a level with a few hundred boulders, and 60 MB for each size of a large cliff. Worlds that
/// share a shape share this too.
#[derive(Default)]
struct WorkedOut {
    mesh: OnceLock<Option<Arc<TriMesh>>>,
    hull: OnceLock<Option<ConvexPolyhedron>>,
    /// Those of [`SharedData::work_out`] until somebody takes them, by scale and whether it is the hull.
    ahead: Mutex<Vec<(Vec3, bool, Option<SharedShape>)>>,
    /// The pieces of something that breaks, by scale, the last ones at the end.
    pieces: Mutex<Vec<(Vec3, Arc<[Option<SharedShape>]>)>>,
    kept: Option<Kept>,
}

/// Things that break are of few sizes at a time.
const SIZES: usize = 8;

impl std::fmt::Debug for WorkedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has = |is_there: bool| if is_there { "calculated" } else { "pending" };
        write!(f, "mesh {}, hull {}", has(self.mesh.get().is_some()), has(self.hull.get().is_some()))
    }
}

impl SharedData {
    pub fn new(data: impl Into<Arc<ShapeData>>) -> Self {
        Self { data: data.into(), worked_out: Arc::default() }
    }

    /// The same for triangles whose shapes `store` keeps. `key` has to be the hash of the triangles.
    pub fn kept(key: ShapeKey, data: impl Into<Arc<ShapeData>>, store: Arc<dyn ShapeStore>) -> Self {
        let worked_out = WorkedOut { kept: Some(Kept { key, store }), ..Default::default() };
        Self { data: data.into(), worked_out: Arc::new(worked_out) }
    }

    /// Lets the store have the triangles, or with `true` the hull, at each of these scales, and keeps none of them in memory.
    /// For what nobody needs yet. Without a store it does nothing.
    pub fn keep(&self, wanted: &[(Vec3, bool)]) {
        let Some(kept) = &self.worked_out.kept else { return };
        for (scale, hull) in wanted {
            // The same as in `triangles`.
            let evenly = scale.x > 0.0 && *scale == Vec3::splat(scale.x);
            let of = if *hull || evenly { Vec3::ONE } else { *scale };
            if !kept.store.has(&kept.name(of, *hull)) {
                let worked_out = Arc::new(WorkedOut { kept: Some(kept.clone()), ..Default::default() });
                _ = Self { data: self.data.clone(), worked_out }.triangles(of, *hull, true);
            }
        }
    }

    /// Works out the triangles, or with `true` the hull, at each of these scales. The first world that asks for one of them
    /// has it at once.
    pub fn work_out(&self, wanted: &[(Vec3, bool)]) {
        if let ShapeData::Fragments(_) = &*self.data {
            wanted.iter().for_each(|(scale, _)| _ = self.pieces(*scale));
            return;
        }
        for (scale, hull) in wanted {
            if self.ahead().iter().any(|(of, is_hull, _)| of == scale && is_hull == hull) {
                continue;
            }
            let shape = match (&*self.data, *hull) {
                (ShapeData::Pieces(pieces), false) => compound(pieces, *scale, false),
                _ => self.triangles(*scale, *hull, true),
            };
            self.ahead().push((*scale, *hull, shape));
        }
    }

    /// The shapes of all pieces at a scale. `None` stands for one that is too thin for physics, and none are there for
    /// another kind of shape.
    pub(crate) fn pieces(&self, scale: Vec3) -> Arc<[Option<SharedShape>]> {
        let ShapeData::Fragments(fragments) = &*self.data else { return Arc::default() };
        if let Some(shapes) = self.known_pieces(scale) {
            return shapes;
        }
        let build = || fragments.pieces.iter().map(|piece| piece.shape(scale)).collect::<Arc<[_]>>();
        #[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
        let shapes = crate::tick_profile::hulls(fragments.pieces.len(), build);
        #[cfg(not(all(feature = "tick-profile", not(target_arch = "wasm32"))))]
        let shapes = build();
        let mut known = self.worked_out.pieces.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, shapes)) = known.iter().find(|(of, _)| *of == scale) {
            return shapes.clone();
        }
        if known.len() == SIZES {
            known.remove(0);
        }
        known.push((scale, shapes.clone()));
        shapes
    }

    pub(crate) fn known_pieces(&self, scale: Vec3) -> Option<Arc<[Option<SharedShape>]>> {
        let known = self.worked_out.pieces.lock().unwrap_or_else(PoisonError::into_inner);
        known.iter().find(|(of, _)| *of == scale).map(|(_, shapes)| shapes.clone())
    }

    /// Returns the colliders for a fracture and whether their boxes are temporary.
    pub(crate) fn impact_pieces(&self, scale: Vec3) -> (Arc<[Option<SharedShape>]>, bool) {
        if !worker_hulls() {
            return (self.pieces(scale), false);
        }
        self.worker_pieces(scale)
    }

    fn worker_pieces(&self, scale: Vec3) -> (Arc<[Option<SharedShape>]>, bool) {
        if let Some(shapes) = self.known_pieces(scale) {
            return (shapes, false);
        }
        let Some(fragments) = self.fragments() else { return (Arc::default(), false) };
        (fragments.pieces.iter().map(|piece| piece.box_at(scale)).collect(), true)
    }

    /// The pieces, if it is something that breaks.
    pub fn fragments(&self) -> Option<&Fragments3D> {
        match &*self.data {
            ShapeData::Fragments(fragments) => Some(fragments),
            _ => None,
        }
    }

    fn ahead(&self) -> std::sync::MutexGuard<'_, Vec<(Vec3, bool, Option<SharedShape>)>> {
        self.worked_out.ahead.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_ahead(&self, scale: Vec3, hull: bool) -> Option<Option<SharedShape>> {
        let mut ahead = self.ahead();
        let at = ahead.iter().position(|(of, is_hull, _)| *of == scale && *is_hull == hull)?;
        Some(ahead.swap_remove(at).2)
    }

    /// From the store if there is one that has it. `writes` lets it keep what is new, which takes time.
    fn from_store<T: serde::Serialize + serde::de::DeserializeOwned>(
        &self,
        scale: Vec3,
        hull: bool,
        writes: bool,
        make: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        match &self.worked_out.kept {
            Some(kept) => kept.get(&kept.name(scale, hull), writes, make),
            None => make(),
        }
    }

    /// The triangles or their hull at a scale. `None` without a volume and triangles, and for a shape of another kind.
    fn triangles(&self, scale: Vec3, hull: bool, writes: bool) -> Option<SharedShape> {
        let ShapeData::Mesh { positions, indices } = &*self.data else { return None };
        let points = |scale| positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect::<Vec<_>>();
        // `scaled` of a mesh and of a hull turns their normals the wrong way when the sides grow by different amounts.
        let evenly = scale.x > 0.0 && scale == Vec3::splat(scale.x);
        if hull {
            let whole = self.worked_out.hull.get_or_init(|| {
                let make = || ConvexPolyhedron::from_convex_hull(&points(Vec3::ONE));
                if positions.len() < 4 { None } else { self.from_store(Vec3::ONE, true, writes, make) }
            });
            let whole = whole.as_ref()?;
            if evenly {
                return whole.clone().scaled(vector(scale)).map(SharedShape::new);
            }
            // The corners of the hull are those of the scaled one too, and few.
            return SharedShape::convex_hull(&whole.points().iter().map(|p| *p * vector(scale)).collect::<Vec<_>>());
        }
        // Mirrored triangles go round the other way, and their insides would be the side that counts.
        let is_mirrored = |scale: Vec3| scale.x * scale.y * scale.z < 0.0;
        let around = |scale| match is_mirrored(scale) {
            true => indices.iter().map(|[a, b, c]| [*a, *c, *b]).collect(),
            false => indices.to_vec(),
        };
        // Without the fix a body that slides over a flat floor trips on the edges inside it.
        let make = |scale| TriMesh::with_flags(points(scale), around(scale), TriMeshFlags::FIX_INTERNAL_EDGES).ok();
        let mesh = |scale| self.from_store(scale, false, writes, || make(scale));
        if !evenly {
            return mesh(scale).map(SharedShape::new);
        }
        let whole = self.worked_out.mesh.get_or_init(|| mesh(Vec3::ONE).map(Arc::new)).as_ref()?;
        if scale == Vec3::ONE {
            return Some(SharedShape(whole.clone()));
        }
        Some(match Scaled::new(whole.clone(), scale.x) {
            Some(shared) => SharedShape::new(shared),
            None => SharedShape::new(TriMesh::clone(whole).scaled(vector(scale))),
        })
    }
}

impl Default for ShapeRegistry {
    fn default() -> Self {
        Self { shapes: BTreeMap::new(), losses: next() }
    }
}

/// One counter for all registries, so that a new one is never taken for the one before.
fn next() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Rays against the original triangles of a model in its own space, without putting a body in a scene.
#[derive(Clone)]
pub struct MeshRay(SharedData);

impl MeshRay {
    /// Makes the ray accelerator if a collider has not needed it. Do this on a worker.
    pub fn prepare(&self) {
        _ = self.0.triangles(Vec3::ONE, false, false);
    }

    /// Whether preparing the accelerator has ended, including meshes with no usable triangles.
    pub fn ready(&self) -> bool {
        self.0.worked_out.mesh.get().is_some()
    }

    /// Whether the prepared accelerator has triangles that rays can hit.
    pub fn has_triangles(&self) -> bool {
        self.0.worked_out.mesh.get().is_some_and(Option::is_some)
    }

    /// The point and its face normal at the first triangle along the ray. The length of `along` is counted in `reach`.
    pub fn cast(&self, from: Vec3, along: Vec3, reach: f32) -> Option<(Vec3, Vec3)> {
        let mesh = self.0.worked_out.mesh.get()?.as_ref()?;
        let ray = Ray::new(vector(from), vector(along));
        let hit = mesh.cast_local_ray_and_get_normal(&ray, reach, true)?;
        Some((from + along * hit.time_of_impact, vec3(hit.normal)))
    }
}

impl ShapeRegistry {
    pub fn insert(&mut self, key: ShapeKey, shape: impl Into<Arc<ShapeData>>) {
        self.insert_shared(key, SharedData::new(shape));
    }
    /// The same with what is worked out from the shape already.
    pub fn insert_shared(&mut self, key: ShapeKey, shape: SharedData) {
        self.shapes.insert(key, shape);
    }
    pub fn get(&self, key: ShapeKey) -> Option<&Arc<ShapeData>> {
        self.shapes.get(&key).map(|shape| &shape.data)
    }
    /// Rays for a registered triangle mesh, using the same accelerator as its collider.
    pub fn mesh_ray(&self, key: ShapeKey) -> Option<MeshRay> {
        let shape = self.shared(key)?;
        matches!(&*shape.data, ShapeData::Mesh { .. }).then(|| MeshRay(shape.clone()))
    }

    pub(crate) fn shared(&self, key: ShapeKey) -> Option<&SharedData> {
        self.shapes.get(&key)
    }
    pub fn remove(&mut self, key: ShapeKey) -> bool {
        let was = self.shapes.remove(&key).is_some();
        if was {
            self.losses = next();
        }
        was
    }
    /// Takes over every shape of `other`.
    pub fn merge(&mut self, other: &Self) {
        for (key, shape) in &other.shapes {
            self.shapes.entry(*key).or_insert_with(|| shape.clone());
        }
    }
    /// Another number whenever a shape was taken out, and in every new registry. While it stays the same, a shape that
    /// was there is there.
    pub fn losses(&self) -> u64 {
        self.losses
    }
    pub fn len(&self) -> usize {
        self.shapes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}

/// Which registered shape a collider has, in a snapshot and in the cache of built shapes.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Built {
    pub key: ShapeKey,
    pub scale: Vec3,
    /// The hull of the shape instead of the shape.
    pub hull: bool,
    /// Whether it goes along with a body or a character, and so moves in every tick.
    pub carried: bool,
    /// Whether it belongs to a body. Triangles that do have a mesh of their own at every scale, see `put_back` in snapshot.rs.
    pub of_body: bool,
    /// One piece of something that breaks.
    pub piece: Option<u16>,
}

pub(crate) type Order = (ShapeKey, [u32; 3], [bool; 3], Option<u16>);

/// From this many corners on, a hull that is carried gets a list around it.
const MANY: usize = 32;

impl Built {
    /// The same with a total order.
    pub fn order(&self) -> Order {
        (self.key, self.scale.to_array().map(f32::to_bits), [self.hull, self.carried, self.of_body], self.piece)
    }

    /// `None` when the registry lacks the shape or it has no volume and no triangles.
    pub fn build(&self, registry: &ShapeRegistry) -> Option<SharedShape> {
        let shape = registry.shapes.get(&self.key)?;
        match (&*shape.data, self.hull) {
            (ShapeData::Mesh { .. }, hull) => {
                let built = shape.take_ahead(self.scale, hull).unwrap_or_else(|| shape.triangles(self.scale, hull, false))?;
                match built.as_shape::<Scaled>() {
                    Some(shared) if self.of_body => Some(SharedShape::new(shared.alone())),
                    _ => Some(built),
                }
            }
            (ShapeData::Pieces(pieces), false) => {
                if !self.carried
                    && let Some(done) = shape.take_ahead(self.scale, false)
                {
                    return done;
                }
                compound(pieces, self.scale, self.carried)
            }
            (ShapeData::Heights(part), _) => heights(part, self.scale),
            (ShapeData::Fragments(_), _) => {
                shape.pieces(self.scale).get(usize::from(self.piece?)).cloned().flatten()
            }
            (ShapeData::Pieces(pieces), true) => hull(pieces.iter().flat_map(corners).map(|p| p * self.scale)),
        }
    }
}

/// The ground of a terrain, with the diagonals that are drawn. `None` for one that is turned inside out or as flat as a line.
fn heights(part: &Part, scale: Vec3) -> Option<SharedShape> {
    let size = part.area().size();
    if scale.min_element() <= 0.0 || size.min_element() < 2 {
        return None;
    }
    let (rows, columns) = (size.y as usize, size.x as usize);
    // It wants them column after column.
    let all = (0..columns).flat_map(|column| (0..rows).map(move |row| part.at(row, column))).collect();
    let metres = (size - 1).as_vec2() * part.cell();
    let scale = vector(Vec3::new(metres.x, 1.0, metres.y) * scale);
    // Without the fix a body that slides over the ground trips on the edges inside it.
    let mut field = HeightField::with_flags(Array2::new(rows, columns, all), scale, HeightFieldFlags::FIX_INTERNAL_EDGES);
    for (row, column) in (0..rows - 1).flat_map(|row| (0..columns - 1).map(move |column| (row, column))) {
        if part.is_rising(row, column) {
            field.set_cell_status(row, column, HeightFieldCellStatus::ZIGZAG_SUBDIVISION);
        }
    }
    for (row, column) in part.holes() {
        field.set_cell_status(row, column, HeightFieldCellStatus::CELL_REMOVED);
    }
    Some(SharedShape::new(field))
}

fn corners_of(shape: &SharedShape) -> usize {
    shape.as_convex_polyhedron().map_or(0, |hull| hull.points().len())
}

fn hull(points: impl Iterator<Item = Vec3>) -> Option<SharedShape> {
    let points: Vec<_> = points.map(vector).collect();
    if points.len() < 4 { None } else { SharedShape::convex_hull(&points) }
}

fn compound(pieces: &[ShapePiece], scale: Vec3, carried: bool) -> Option<SharedShape> {
    let mut parts: Vec<_> = pieces.iter().filter_map(|piece| part(piece, scale)).collect();
    match parts.len() {
        0 => None,
        // One piece in the middle needs no list around it.
        // But rapier turns every corner of a hull to find the box around it, each time it moves. A list
        // knows its own box, and only that is turned.
        1 if parts[0].0 == Pose::IDENTITY && !(carried && corners_of(&parts[0].1) >= MANY) => parts.pop().map(|(_, shape)| shape),
        _ => Some(SharedShape::compound(parts)),
    }
}

fn part(piece: &ShapePiece, scale: Vec3) -> Option<(Pose, SharedShape)> {
    let size = scale.abs();
    let around = size.x.max(size.z);
    let at = |center: &Vec3, rotation: Quat| pose(*center * scale, rotation);
    Some(match piece {
        ShapePiece::Box { center, rotation, half_extent } => {
            let half = *half_extent * size;
            (at(center, *rotation), SharedShape::cuboid(half.x, half.y, half.z))
        }
        ShapePiece::Ball { center, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::ball(radius * size.max_element()))
        }
        ShapePiece::Cylinder { center, half_height, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::cylinder(half_height * size.y, radius * around))
        }
        ShapePiece::Capsule { center, half_height, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::capsule_y(half_height * size.y, radius * around))
        }
        ShapePiece::Convex { points } => (Pose::IDENTITY, hull(points.iter().map(|p| *p * scale))?),
    })
}

/// Points whose hull holds the piece. A round piece is held by its box.
fn corners(piece: &ShapePiece) -> Vec<Vec3> {
    let (center, rotation, half) = match piece {
        ShapePiece::Convex { points } => return points.clone(),
        ShapePiece::Box { center, rotation, half_extent } => (*center, *rotation, *half_extent),
        ShapePiece::Ball { center, radius } => (*center, Quat::IDENTITY, Vec3::splat(*radius)),
        ShapePiece::Cylinder { center, half_height, radius } => {
            (*center, Quat::IDENTITY, Vec3::new(*radius, *half_height, *radius))
        }
        ShapePiece::Capsule { center, half_height, radius } => {
            (*center, Quat::IDENTITY, Vec3::new(*radius, half_height + radius, *radius))
        }
    };
    let sign = |bit: i32| if bit == 0 { -1.0 } else { 1.0 };
    (0..8).map(|i| center + rotation * (half * Vec3::new(sign(i & 1), sign(i & 2), sign(i & 4)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::parry::query::Ray;

    #[test]
    fn an_impact_uses_boxes_until_the_worker_prepares_its_hulls() {
        let fragment = Fragment3D {
            points: [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z].map(|point| point + Vec3::X).to_vec(),
            triangles: vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]],
            ..Default::default()
        };
        let shape = SharedData::new(ShapeData::Fragments(Fragments3D {
            pieces: vec![fragment], bonds: vec![], scale: Vec3::ONE,
        }));
        let (boxes, temporary) = shape.worker_pieces(Vec3::ONE);
        assert!(temporary);
        let box_shape = boxes[0].as_ref().unwrap();
        assert!(box_shape.as_compound().is_some());
        assert_eq!(box_shape.compute_local_aabb().mins.x, 1.0);
        assert!(shape.known_pieces(Vec3::ONE).is_none(), "the impact must not build any hulls");

        std::thread::scope(|scope| _ = scope.spawn(|| shape.work_out(&[(Vec3::ONE, false)])));
        let (hulls, temporary) = shape.worker_pieces(Vec3::ONE);
        assert!(!temporary);
        assert!(hulls[0].as_ref().unwrap().as_convex_polyhedron().is_some());
    }

    /// What was worked out ahead is what the first world gets, and nothing of it stays behind.
    #[test]
    fn a_shape_worked_out_ahead_is_taken_once() {
        let ball = horizon_mesh3d::primitives::sphere(1.0, 12);
        let shape = SharedData::new(ShapeData::Mesh {
            positions: ball.positions.iter().map(|p| p.to_array()).collect(),
            indices: ball.indices.into(),
        });
        let wanted = [(Vec3::splat(2.0), true), (Vec3::ONE, false), (Vec3::splat(3.0), false)];
        std::thread::scope(|scope| _ = scope.spawn(|| shape.work_out(&wanted)));
        let mut registry = ShapeRegistry::default();
        registry.insert_shared(ShapeKey([9; 32]), shape.clone());
        for (left, (scale, hull)) in wanted.into_iter().enumerate().map(|(at, wanted)| (2 - at, wanted)) {
            for carried in [false, true] {
                let built = Built { key: ShapeKey([9; 32]), scale, hull, carried, of_body: carried, piece: None }.build(&registry).unwrap();
                assert!((built.compute_local_aabb().maxs.x - scale.x).abs() < 0.05, "{scale}");
                assert_eq!(built.as_convex_polyhedron().is_some(), hull);
                assert_eq!(built.as_shape::<Scaled>().is_some(), !hull && !carried && scale != Vec3::ONE);
                assert_eq!(shape.ahead().len(), left);
            }
        }
    }

    /// Keeps shapes in memory, and counts how often somebody wrote one.
    #[derive(Default)]
    struct Memory(Mutex<BTreeMap<String, Vec<u8>>>, AtomicU64);

    impl ShapeStore for Memory {
        fn has(&self, name: &str) -> bool {
            self.0.lock().unwrap().contains_key(name)
        }
        fn read(&self, name: &str) -> Option<Vec<u8>> {
            self.0.lock().unwrap().get(name).cloned()
        }
        fn write(&self, name: &str, bytes: Vec<u8>) {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.lock().unwrap().insert(name.into(), bytes);
        }
    }

    #[test]
    fn a_kept_shape_is_the_one_that_was_worked_out() {
        let ball = horizon_mesh3d::primitives::sphere(1.0, 24);
        let data: Arc<ShapeData> = Arc::new(ShapeData::Mesh {
            positions: ball.positions.iter().map(|p| p.to_array()).collect(),
            indices: ball.indices.into(),
        });
        let (key, store) = (ShapeKey([3; 32]), Arc::new(Memory::default()));
        let uneven = Vec3::new(1.0, 2.0, 1.0);
        let wanted = [(Vec3::splat(2.0), true), (Vec3::ONE, false), (Vec3::splat(3.0), false), (uneven, false)];
        let first = SharedData::kept(key, data.clone(), store.clone());
        first.keep(&wanted);
        assert_eq!(store.1.load(Ordering::Relaxed), 3, "all even scales share one mesh");
        assert!(first.worked_out.mesh.get().is_none() && first.ahead().is_empty(), "nothing stays in memory");
        first.keep(&wanted);
        let next = SharedData::kept(key, data.clone(), store.clone());
        next.work_out(&wanted);
        assert_eq!(store.1.load(Ordering::Relaxed), 3, "the next start writes nothing");
        let plain = SharedData::new(data.clone());
        let bytes = |shape: &SharedData, scale, hull| bincode::serialize(&shape.triangles(scale, hull, false).unwrap().as_trimesh().cloned()).unwrap();
        assert!(bytes(&next, uneven, false) == bytes(&plain, uneven, false) && bytes(&next, Vec3::ONE, false) == bytes(&plain, Vec3::ONE, false));
        // Bytes that are no shape are made again.
        store.0.lock().unwrap().values_mut().for_each(|bytes| bytes.truncate(9));
        assert!(SharedData::kept(key, data, store).triangles(Vec3::ONE, false, false).is_some());
    }

    /// The bytes that are kept belong to one release of the physics engine.
    /// What a kept shape saves, by the number of triangles. Reading the file from a disk comes on top.
    #[test]
    #[ignore = "measures"]
    fn times_of_kept_shapes() {
        for rings in [24, 48, 96, 200, 400] {
            let ball = horizon_mesh3d::primitives::sphere(1.0, rings);
            let triangles = ball.indices.len();
            let data: Arc<ShapeData> =
                Arc::new(ShapeData::Mesh { positions: ball.positions.iter().map(|p| p.to_array()).collect(), indices: ball.indices.into() });
            for hull in [false, true] {
                let (key, store) = (ShapeKey([3; 32]), Arc::new(Memory::default()));
                let took = |work: &dyn Fn()| {
                    let began = std::time::Instant::now();
                    work();
                    began.elapsed().as_secs_f64() * 1000.0
                };
                let wanted = [(Vec3::ONE, hull)];
                let made = took(&|| SharedData::new(data.clone()).work_out(&wanted));
                SharedData::kept(key, data.clone(), store.clone()).keep(&wanted);
                let read = took(&|| SharedData::kept(key, data.clone(), store.clone()).work_out(&wanted));
                let bytes: usize = store.0.lock().unwrap().values().map(Vec::len).sum();
                println!("{triangles} triangles, hull {hull}: made in {made:.2} ms, read in {read:.2} ms, {bytes} bytes");
            }
        }
    }

    #[test]
    fn kept_shapes_name_the_release_that_made_them() {
        let workspace = include_str!("../../../Cargo.toml");
        let line = workspace.lines().find(|line| line.starts_with("rapier3d = ")).unwrap();
        let release = line.split('"').nth(1).unwrap();
        assert!(MADE_BY.starts_with(&format!("rapier3d {release},")), "MADE_BY has to name {release}");
    }

    /// Things of many sizes share what is worked out at one size, and it is the shape that each would get by itself.
    #[test]
    fn a_scaled_shape_is_the_one_made_of_scaled_corners() {
        let mut lump = horizon_mesh3d::primitives::sphere(1.0, 24);
        for at in &mut lump.positions {
            *at *= 1.0 + 0.2 * (at.x * 5.0).sin() * (at.y * 4.0 + at.z).cos();
        }
        let positions: Arc<[[f32; 3]]> = lump.positions.iter().map(|p| p.to_array()).collect();
        let indices: Arc<[[u32; 3]]> = lump.indices.clone().into();
        let key = ShapeKey([7; 32]);
        let mut registry = ShapeRegistry::default();
        registry.insert(key, ShapeData::Mesh { positions: positions.clone(), indices: indices.clone() });
        let beside = registry.clone();
        let mirrored = [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(2.0, -1.0, -1.5), Vec3::splat(-1.0)];
        let whole = [Vec3::ONE, Vec3::splat(2.5), Vec3::splat(0.31), Vec3::new(1.0, 3.0, 0.5)];
        for scale in whole.into_iter().chain(mirrored) {
            // An odd number of mirrors turns the triangles round.
            let odd = scale.to_array().iter().filter(|side| **side < 0.0).count() % 2 == 1;
            let indices: Vec<_> = indices.iter().map(|[a, b, c]| if odd { [*a, *c, *b] } else { [*a, *b, *c] }).collect();
            let points: Vec<_> = positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect();
            let built = |hull| Built { key, scale, hull, ..Default::default() }.build(&registry).unwrap();
            let own = [
                SharedShape::trimesh_with_flags(points.clone(), indices, TriMeshFlags::FIX_INTERNAL_EDGES).unwrap(),
                SharedShape::convex_hull(&points).unwrap(),
            ];
            for (shared, own) in [built(false), built(true)].iter().zip(&own) {
                let (a, b) = (shared.compute_local_aabb(), own.compute_local_aabb());
                assert!((a.mins - b.mins).length() + (a.maxs - b.maxs).length() < 1e-4, "{scale}: {a:?} and {b:?}");
                for i in 0..200 {
                    let turn = i as f32 * 0.7;
                    let from = Vec3::new(turn.cos() * 9.0, (i as f32 * 0.31).sin() * 6.0, turn.sin() * 9.0);
                    let ray = Ray::new(vector(from), vector((Vec3::new(0.05, 0.1, 0.0) - from).normalize()));
                    let hit = |shape: &SharedShape| shape.cast_local_ray_and_get_normal(&ray, 100.0, true).unwrap();
                    let (a, b) = (hit(shared), hit(own));
                    assert!((a.time_of_impact - b.time_of_impact).abs() < 1e-3, "{scale}: {a:?} and {b:?}");
                    assert!(a.normal.dot(b.normal) > 0.99, "{scale}: {a:?} and {b:?}");
                }
            }
            // Whoever goes by the way the triangles turn finds the outside where it is.
            let whole = Built { key, scale, of_body: true, ..Default::default() }.build(&registry).unwrap();
            for triangle in whole.as_trimesh().unwrap().triangles().step_by(7) {
                if let Some(normal) = triangle.normal() {
                    assert!(normal.dot(triangle.center()) > 0.0, "{scale}: {triangle:?} shows its inside");
                }
            }
        }
        let known = &beside.shapes[&key].worked_out;
        assert!(known.mesh.get().is_some() && known.hull.get().is_some(), "another world works it out again");
    }
}
