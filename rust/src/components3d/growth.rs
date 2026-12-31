//! Moss, lichen and ivy on models, whatever way their surface faces.
//!
//! What grows by itself is worked out from the model and from what a [`Growth3D`] says. What somebody has painted lies in a file
//! beside the scene and only says how much more or less than that there is. So another seed or amount keeps every stroke.
//!
//! Both are in the space of the model. They stay with it when it moves, and a model that was cut keeps what is left.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::growth_plants::Plants;
use super::plant_kind::Sown;
use super::shapes::GrowthMaterials;
use super::{AssetPath, DirectionalLight3D, Environment3D, LookFiles3D, Material3D, Materials3D, Mesh3D, MeshShapes3D, RigidBody3D, day, place};
use crate::render3d::nanite::CollisionMesh;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::scene::{Component, ComponentId, Context, Entity, EntityId, Holders, World};
use crate::surface::{Cells, Cover, Growth, Paint, Patch};

/// One kind of growth on the [`Mesh3D`] beside it. Several of them may be there. Glass, leaves, ground and materials without shading
/// stay bare. Growth also leaves bare any imported slot or material with a word beginning or ending in `door` or `glass` in its
/// name, ignoring case. `indoor` and `outdoor` do not count as doors.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Growth3D {
    /// The material file of what covers the surface.
    pub material: AssetPath,
    /// Models that stand out of the surface where enough of it grows.
    pub plants: Vec<String>,
    /// How often each of them comes beside the others. 1 counts where nothing stands.
    pub weights: Vec<f32>,
    /// How many of the places for plants have one where the cover is full, from 0 to 1.
    pub plant_density: f32,
    /// A multiple of the size of the plants.
    pub plant_scale: f32,
    /// How much of the surface it covers by itself, from 0 to 1.
    pub amount: f32,
    /// The most metres above the foot of the model that it climbs. 0 for no end.
    pub max_height: f32,
    /// How much it prefers joints and other low spots of the material below it, from 0 to 1.
    pub joints: f32,
    /// How much it grows on what faces up, from 0 to 1.
    pub top_faces: f32,
    /// How much less of it there is on the sunny side, from 0 to 1.
    pub damp_side: f32,
    /// Metres from one patch to the next. 0 for a cover without patches.
    pub patch_size: f32,
    /// Whether the plants follow the surface upward from their `roots`, as ivy does.
    pub climbs: bool,
    /// Where they are rooted, in the space of the model. With none they are at its foot.
    pub roots: Vec<Vec3>,
    /// Metres that they grow from their roots.
    pub length: f32,
    /// Metres up to which plants are drawn. The cover is seen at every distance.
    pub draw_distance: f32,
    /// Another number gives other patches.
    pub seed: u32,
    /// The file with what somebody has painted, and the name of this kind in it, as in `growth/Yard_House.growth#moss`.
    pub painted: String,
}

impl Default for Growth3D {
    fn default() -> Self {
        Self {
            material: AssetPath::default(),
            plants: vec![],
            weights: vec![],
            plant_density: 0.5,
            plant_scale: 1.0,
            amount: 0.0,
            max_height: 2.0,
            joints: 0.6,
            top_faces: 0.5,
            damp_side: 0.5,
            patch_size: 0.8,
            climbs: false,
            roots: vec![],
            length: 4.0,
            draw_distance: 40.0,
            seed: 1,
            painted: String::new(),
        }
    }
}

impl Component for Growth3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        // Nobody looks for growth in a world without this.
        ctx.resources.get_or_default::<Growths3D>();
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// The file and the name of the kind in a [`Growth3D::painted`].
#[must_use]
pub fn painted_parts(painted: &str) -> (&str, &str) {
    painted.split_once('#').unwrap_or((painted, ""))
}

/// Everything that is painted on one model, by the name of the kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GrowthFile3D {
    /// Of a cell, in metres of the model.
    pub size: f32,
    pub kinds: BTreeMap<String, Arc<Paint>>,
}

impl GrowthFile3D {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let (size, kinds) = crate::surface::read(bytes).map_err(|why| why.to_string())?;
        Ok(Self { size, kinds })
    }

    #[must_use]
    pub fn bytes(&self) -> Vec<u8> {
        crate::surface::write(self.size, &self.kinds)
    }
}

/// Metres of a cell on a model that is large, and on a small one.
const CELL: f32 = 0.08;
const SMALLEST: f32 = 0.025;
/// Cells along the longest side of a small model.
const ACROSS: f32 = 80.0;
/// The cosine of the angle by which a model may turn before moss grows on another side of it.
const TURNED: f32 = 0.985;

/// Cells of a model that a worker is still at, or that are ready.
type Cut = Arc<OnceLock<Cells>>;

struct Model {
    mesh: CollisionMesh,
    surfaces: Vec<Surface>,
}

struct Surface {
    size: u32,
    allowed: Arc<[bool]>,
    cells: Cut,
    triangles: Arc<[[u32; 3]]>,
}

#[derive(Default)]
struct SlotPolicy {
    changed: Option<u64>,
    version: u64,
    model: Option<GrowthMaterials>,
    overrides: Vec<Material3D>,
    allowed: Arc<[bool]>,
    seen: bool,
}

/// What decides about a cover.
#[derive(Clone)]
struct Wanted {
    cells: Cut,
    triangles: Arc<[[u32; 3]]>,
    /// Of a cell.
    size: f32,
    growth: Growth,
    paint: Arc<Paint>,
}

impl PartialEq for Wanted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cells, &other.cells) && self.size == other.size && self.growth == other.growth && Arc::ptr_eq(&self.paint, &other.paint)
    }
}

/// State of a [`Growth3D`] component's surface cover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrowthStatus {
    /// The surface grid and cover are ready.
    Ready,
    /// Waiting for the model's cooked triangles to be provided.
    WaitingForModel,
    /// Building the surface grid and cover on a worker thread.
    PreparingCover,
    /// The component is disabled or has not been processed yet.
    Disabled,
    /// The entity has no enabled `Mesh3D` with an asset path.
    NoMesh,
    /// The model referenced by `Mesh3D` failed to load, with the failure reason.
    ModelFailed(Arc<str>),
    /// The entity's world transform has zero or non-finite scale.
    InvalidScale,
    /// The model has no triangles.
    EmptyMesh,
    /// Every material slot on the model is excluded from growth.
    NoGrowableSurfaces,
}

/// What has grown of one component.
struct Grown {
    painted: String,
    shown: Option<Display>,
    /// What `shown` was made from.
    of: Option<Wanted>,
    coming: Option<(Wanted, Arc<OnceLock<Display>>)>,
    status: GrowthStatus,
    plants: Plants,
    seen: bool,
}

/// The paint and the cover are on the same grid, even when the file used smaller cells.
#[derive(Clone)]
struct Display {
    shown: Shown3D,
    paint: Arc<Paint>,
}

/// How much of a [`Growth3D`] there is all over its model.
#[derive(Clone)]
pub struct Shown3D {
    pub cover: Arc<Cover>,
    /// Of a cell, in metres of the model.
    pub size: f32,
    /// Another number after each change.
    pub version: u64,
}

/// What grows on the models of a world. An editor whose brush is down puts here what it paints.
#[derive(Default)]
pub struct Growths3D {
    holders: Holders<Growth3D>,
    models: BTreeMap<AssetPath, Model>,
    slots: HashMap<EntityId, SlotPolicy>,
    /// What is painted now, by [`Growth3D::painted`], with the size of its cells. It goes before the files.
    hands: BTreeMap<String, (f32, Arc<Paint>)>,
    grown: HashMap<ComponentId, Grown>,
    /// Components that have already logged a missing model path, so the warning is emitted once.
    logged_missing: HashMap<ComponentId, AssetPath>,
    nothing: Arc<Paint>,
    version: u64,
}

impl Growths3D {
    /// Shows `paint` in place of what the file of `painted` says, until [`let_go`](Self::let_go). `changed` has what is different
    /// since the last call for it, and then only that is worked out anew. `size` is that of the cells.
    pub fn paint(&mut self, painted: &str, size: f32, paint: Arc<Paint>, changed: Option<&Patch>) {
        self.hands.insert(painted.to_owned(), (size, paint.clone()));
        let Some(changed) = changed else { return };
        for grown in self.grown.values_mut().filter(|grown| grown.painted == painted && grown.coming.is_none()) {
            let (Some(of), Some(display)) = (&mut grown.of, &mut grown.shown) else { continue };
            let Some(cells) = of.cells.get().filter(|cells| cells.size() == size) else { continue };
            let bricks = Arc::make_mut(&mut display.shown.cover).follow(cells, &of.growth, &paint, changed);
            display.paint = paint.clone();
            of.size = size;
            of.paint = paint.clone();
            if !bricks.is_empty() {
                grown.plants.paint_changed(bricks);
                self.version += 1;
                display.shown.version = self.version;
            }
        }
    }

    /// Goes back to the file, once it is written.
    pub fn let_go(&mut self, painted: &str) {
        self.hands.remove(painted);
    }

    /// The cells of the model of a [`Growth3D`], for a brush. `None` until they are ready.
    #[must_use]
    pub fn cells(&self, growth: ComponentId) -> Option<&Cells> {
        self.grown.get(&growth)?.of.as_ref()?.cells.get()
    }

    /// Whether a [`Growth3D`]'s surface grid is ready, being prepared, or cannot grow on its model.
    #[must_use]
    pub fn status(&self, growth: ComponentId) -> GrowthStatus {
        self.grown.get(&growth).map_or(GrowthStatus::Disabled, |grown| grown.status.clone())
    }

    /// Whether any [`Growth3D`] is still waiting for its model's cooked triangles.
    #[must_use]
    pub fn awaits_models(&self) -> bool {
        self.grown.values().any(|grown| grown.status == GrowthStatus::WaitingForModel)
    }

    /// How many [`Growth3D`] components are still waiting or preparing, and whether a worker is actively building them.
    pub(crate) fn pending(&self, has_library: bool) -> (usize, bool) {
        let mut waiting = 0;
        let mut working = false;
        for grown in self.grown.values() {
            let active = grown.coming.is_some() || grown.plants.is_growing();
            working |= active;
            if active || (has_library && grown.status == GrowthStatus::WaitingForModel) {
                waiting += 1;
            }
        }
        (waiting, working)
    }

    /// What is painted for a [`Growth3D`], fitted to the cells that the brush uses now.
    #[must_use]
    pub fn painted(&self, growth: ComponentId) -> Option<&Arc<Paint>> {
        let grown = self.grown.get(&growth)?;
        let display = grown.shown.as_ref()?;
        let hand = self.hands.get(&grown.painted).filter(|(size, _)| *size == display.shown.size);
        Some(hand.map_or(&display.paint, |(_, paint)| paint))
    }

    /// What a renderer shows of a [`Growth3D`]. That from before a change stays until the new one is ready.
    #[must_use]
    pub fn shown(&self, growth: ComponentId) -> Option<&Shown3D> {
        Some(&self.grown.get(&growth)?.shown.as_ref()?.shown)
    }

    /// Where one of the [`Growth3D::plants`] stands. The same list as long as nothing has changed.
    pub(crate) fn sown(&self, growth: ComponentId, number: usize) -> Option<&Arc<Sown>> {
        self.grown.get(&growth)?.plants.sown.get(number)
    }

    /// The entities on which something is to be seen.
    pub(crate) fn models(&self) -> impl Iterator<Item = EntityId> {
        let has_any = |display: &Display| display.shown.cover.bricks().next().is_some();
        self.grown.iter().filter(move |(_, grown)| grown.shown.as_ref().is_some_and(has_any)).map(|(id, _)| id.owner)
    }

    /// Whether some of it is still on its way.
    #[must_use]
    pub fn is_growing(&self) -> bool {
        self.grown.values().any(|grown| grown.coming.is_some() || grown.plants.is_growing())
    }

    /// Brings all of it up to date with the world. The work is done on other threads, so most of it is seen some frames later.
    /// Whether anything looks different now.
    pub fn grow(world: &mut World) -> bool {
        let Some(all) = world.resources.get_mut::<Self>() else { return false };
        let mut all = std::mem::take(all);
        let changed = all.follow(world);
        *world.resources.get_or_default::<Self>() = all;
        changed
    }

    fn follow(&mut self, world: &World) -> bool {
        self.grown.values_mut().for_each(|grown| grown.seen = false);
        self.slots.values_mut().for_each(|slots| slots.seen = false);
        let mut changed = false;
        let mut holders = std::mem::take(&mut self.holders);
        let light = std::cell::OnceCell::new();
        for (id, entity) in holders.find(world) {
            let growths = entity.component_infos().filter(|info| info.enabled).filter_map(|info| Some((info.id, world.component::<Growth3D>(info.id)?)));
            for (component, look) in growths {
                changed |= self.follow_one(world, id, entity, component, look, || *light.get_or_init(|| ivy_light(world)));
            }
        }
        self.holders = holders;
        let before = self.grown.len();
        self.grown.retain(|_, grown| grown.seen);
        self.logged_missing.retain(|component, _| self.grown.contains_key(component));
        self.slots.retain(|_, slots| slots.seen);
        changed | (before != self.grown.len())
    }

    fn follow_one(&mut self, world: &World, id: EntityId, entity: &Entity, component: ComponentId, look: &Growth3D, light: impl FnOnce() -> Vec3) -> bool {
        let before = self.grown.get(&component).and_then(|grown| grown.of.as_ref().or(grown.coming.as_ref().map(|(of, _)| of))).cloned();
        let wanted = self.wanted(world, id, entity, component, look, before.as_ref());
        let grown = self.grown.entry(component).or_insert_with(|| Grown {
            painted: String::new(), shown: None, of: None, coming: None, status: GrowthStatus::WaitingForModel, plants: Plants::default(), seen: true,
        });
        grown.seen = true;
        if grown.painted != look.painted {
            grown.painted.clone_from(&look.painted);
        }
        let mut changed = false;
        if let Some((of, ready)) = grown.coming.take_if(|(_, ready)| ready.get().is_some()) {
            let mut display = ready.get().unwrap().clone();
            self.version += 1;
            display.shown.version = self.version;
            grown.shown = Some(display);
            grown.of = Some(of);
            grown.plants.cover_replaced();
            changed = true;
        }
        let wanted = match wanted {
            Ok(wanted) => wanted,
            Err(status) => {
                // No model, or it isn't there yet.
                grown.status = status;
                grown.of = None;
                grown.plants.clear();
                return grown.shown.take().is_some() || changed;
            }
        };
        // The one that is on its way comes first, or somebody who drags a slider sees nothing until they stop.
        if grown.coming.is_none() && grown.of.as_ref() != Some(&wanted) {
            let mesh = &self.models[&mesh_of(entity)].mesh;
            grown.coming = Some((wanted.clone(), start(wanted, mesh.clone())));
        }
        grown.status = if grown.of.as_ref().and_then(|of| of.cells.get()).is_some() {
            GrowthStatus::Ready
        } else {
            GrowthStatus::PreparingCover
        };
        if let (Some(of), Some(display), Some(matrix)) = (&grown.of, &grown.shown, world.world_matrix(id)) {
            let mesh = CollisionMesh { indices: of.triangles.clone(), ..self.models[&mesh_of(entity)].mesh.clone() };
            let shown = &display.shown;
            let painting = self.hands.contains_key(&grown.painted);
            changed |= grown.plants.follow(look, shown.version, &shown.cover, &of.cells, &mesh, of.growth.up, matrix, painting, light);
        }
        changed
    }

    /// What a component asks for now, or why it cannot grow yet.
    fn wanted(&mut self, world: &World, id: EntityId, entity: &Entity, component: ComponentId, look: &Growth3D, before: Option<&Wanted>) -> Result<Wanted, GrowthStatus> {
        let asset = mesh_of(entity);
        if asset.is_empty() {
            self.logged_missing.remove(&component);
            return Err(GrowthStatus::NoMesh);
        }
        let shapes = world.resources.get::<MeshShapes3D>().ok_or(GrowthStatus::WaitingForModel)?;
        if let Some(why) = shapes.failed(&asset) {
            if self.logged_missing.get(&component) != Some(&asset) {
                crate::core::log_warning!(
                    "Growth on '{}' skipped: model '{}' could not be loaded ({why}).",
                    entity.name,
                    asset.as_str()
                );
                self.logged_missing.insert(component, asset);
            }
            return Err(GrowthStatus::ModelFailed(Arc::from(why)));
        }
        self.logged_missing.remove(&component);
        let mesh = shapes.mesh(&asset).ok_or(GrowthStatus::WaitingForModel)?.clone();
        let matrix = world.world_matrix(id).ok_or(GrowthStatus::InvalidScale)?;
        let det = matrix.matrix3.determinant();
        if !(det.abs() > 1e-12 && det.is_finite()) {
            return Err(GrowthStatus::InvalidScale);
        }
        let (scale, rotation, _) = matrix.to_scale_rotation_translation();
        let scale = scale.abs().element_product().cbrt();
        if !(scale > 1e-4 && scale.is_finite()) {
            return Err(GrowthStatus::InvalidScale);
        }
        if mesh.indices.is_empty() {
            return Err(GrowthStatus::EmptyMesh);
        }
        let (size, paint) = self.paint_of(world, &look.painted).unwrap_or_else(|| {
            let across = shapes.bounds(&asset);
            let across = across.map_or(0.0, |[low, high]| (high - low).max_element() * scale);
            ((across / ACROSS).clamp(SMALLEST, CELL) / scale, self.nothing.clone())
        });
        let allowed = self.slots.entry(id).or_default().follow(world, id, entity, shapes.growth_materials(&asset));
        let model = self.models.entry(asset).or_insert_with(|| Model { mesh: mesh.clone(), surfaces: vec![] });
        if !Arc::ptr_eq(&model.mesh.positions, &mesh.positions) || !Arc::ptr_eq(&model.mesh.indices, &mesh.indices) {
            *model = Model { mesh: mesh.clone(), surfaces: vec![] };
        }
        let (cells, triangles) = match model.surfaces.iter().find(|surface| {
            surface.allowed == allowed && (surface.size == size.to_bits() || surface.cells.get().is_some_and(|cells| cells.size() == size))
        }) {
            Some(surface) => (surface.cells.clone(), surface.triangles.clone()),
            None => {
                // Those of another size are only there as long as something is shown with them.
                model.surfaces.retain(|surface| Arc::strong_count(&surface.cells) > 1);
                let cells = Cut::default();
                let triangles = growable_triangles(&mesh, &allowed);
                model.surfaces.push(Surface { size: size.to_bits(), allowed, cells: cells.clone(), triangles: triangles.clone() });
                (cells, triangles)
            }
        };
        if triangles.is_empty() {
            return Err(GrowthStatus::NoGrowableSurfaces);
        }
        let mut growth = look.growth(scale, rotation);
        if let Some(before) = before {
            let stays = growth.up.dot(before.growth.up) > TURNED && growth.damp.dot(before.growth.damp) > TURNED;
            // What rolls doesn't grow anew at every turn.
            if stays || entity.components::<RigidBody3D>().next().is_some() {
                (growth.up, growth.damp) = (before.growth.up, before.growth.damp);
            }
        }
        let foot = |mesh: &CollisionMesh| mesh.positions.iter().map(|at| Vec3::from(*at).dot(growth.up)).fold(f32::MAX, f32::min);
        growth.foot = match before.filter(|before| before.growth.up == growth.up && Arc::ptr_eq(&before.cells, &cells)) {
            Some(before) => before.growth.foot,
            None => foot(&mesh),
        };
        Ok(Wanted { cells, triangles, size, growth, paint })
    }

    fn paint_of(&self, world: &World, painted: &str) -> Option<(f32, Arc<Paint>)> {
        if painted.is_empty() {
            return None;
        }
        if let Some(hand) = self.hands.get(painted) {
            return Some(hand.clone());
        }
        let (path, kind) = painted_parts(painted);
        let file = world.resources.get::<LookFiles3D>()?.growth(&AssetPath::new(path))?;
        Some((file.size, file.kinds.get(kind).unwrap_or(&self.nothing).clone()))
    }
}

impl Growth3D {
    /// The same in the space of a model that is turned and scaled like this.
    fn growth(&self, scale: f32, rotation: Quat) -> Growth {
        let back = rotation.inverse();
        Growth {
            amount: self.amount,
            max_height: if self.max_height > 0.0 { self.max_height / scale } else { f32::INFINITY },
            foot: 0.0,
            up: back * Vec3::Y,
            top_faces: self.top_faces,
            damp_side: self.damp_side,
            damp: back * Vec3::NEG_Z,
            patch_size: self.patch_size.max(0.0) / scale,
            seed: self.seed,
        }
    }
}

fn mesh_of(entity: &Entity) -> AssetPath {
    entity.enabled_components::<Mesh3D>().next().map(|mesh| mesh.asset.clone()).unwrap_or_default()
}

impl SlotPolicy {
    fn follow(&mut self, world: &World, id: EntityId, entity: &Entity, model: Option<&GrowthMaterials>) -> Arc<[bool]> {
        self.seen = true;
        let same_model = match (self.model.as_ref(), model) {
            (Some((old_names, old_materials)), Some((names, materials))) => {
                Arc::ptr_eq(old_names, names) && Arc::ptr_eq(old_materials, materials)
            }
            (None, None) => true,
            _ => false,
        };
        let changed = world.changed(id);
        let files = world.resources.get::<Materials3D>();
        let version = files.map_or(0, Materials3D::version);
        let same_overrides = self.changed == changed || entity.enabled_components::<Material3D>().eq(self.overrides.iter());
        self.changed = changed;
        if !same_model || !same_overrides || self.version != version {
            if !same_overrides {
                self.overrides = entity.enabled_components::<Material3D>().cloned().collect();
            }
            self.version = version;
            self.model = model.cloned();
            self.allowed = model.map_or_else(Arc::default, |(names, imported)| {
                let overrides: Vec<_> = self.overrides.iter().map(|look| Materials3D::resolved(files, look)).collect();
                names.iter().enumerate().map(|(slot, name)| {
                    let over = overrides.iter().rfind(|look| if look.slot.is_empty() { slot == 0 } else { look.slot == *name });
                    takes_growth(name, imported.get(slot).and_then(Option::as_ref), over.map(|look| &**look))
                }).collect()
            });
        }
        self.allowed.clone()
    }
}

fn ivy_light(world: &World) -> Vec3 {
    let environments = world.iter().filter(|(id, _)| world.hierarchy_enabled(*id))
        .flat_map(|(_, entity)| entity.enabled_components::<Environment3D>());
    if let Some((look, hour)) = environments.take(1).find_map(|look| Some((look, look.time_of_day?))) {
        let sun = day::lamp(hour, &look.sky);
        return if !sun.is_moon && sun.light != [0.0; 3] && sun.to.y > 0.0 { sun.to } else { Vec3::Y };
    }
    let lights = world.iter().filter(|(id, _)| world.hierarchy_enabled(*id)).flat_map(|(id, entity)| {
        entity.enabled_components::<DirectionalLight3D>().map(move |sun| (id, sun))
    });
    lights.filter(|(_, sun)| {
        let color = sun.color.linear();
        sun.illuminance > 0.0 && [color.r, color.g, color.b] != [0.0; 3]
    }).find_map(|(id, _)| {
        world.world_matrix(id)?.transform_vector3(Vec3::Z).try_normalize()
    }).filter(|light| light.y > 0.0).unwrap_or(Vec3::Y)
}

/// Keeps growth off doors and glass using the same material information for the layer and for plant placement.
pub(crate) fn takes_growth(slot: &str, imported: Option<&ImportedMaterial>, over: Option<&Material3D>) -> bool {
    let protected = |name: &str| name.split(|letter: char| !letter.is_ascii_alphanumeric()).any(|word| {
        let ends = |tail: &str| word.get(word.len().saturating_sub(tail.len())..).is_some_and(|span| span.eq_ignore_ascii_case(tail));
        !["indoor", "outdoor", "indoors", "outdoors"].iter().any(|tail| ends(tail)) && ["glass", "door"].iter().any(|kind| {
            word.get(..kind.len()).is_some_and(|span| span.eq_ignore_ascii_case(kind)) || ends(kind)
        })
    });
    if protected(slot) || imported.is_some_and(|material| protected(&material.name)) {
        return false;
    }
    if let Some(from) = over {
        return !from.unlit && from.glass.opacity >= 1.0 && from.translucency <= 0.0;
    }
    imported.is_none_or(|from| !from.unlit && from.opacity >= 1.0 && from.translucency <= 0.0)
}

fn growable_triangles(mesh: &CollisionMesh, allowed: &[bool]) -> Arc<[[u32; 3]]> {
    if allowed.iter().all(|slot| *slot) {
        return mesh.indices.clone();
    }
    mesh.indices.iter().enumerate().filter_map(|(index, triangle)| {
        let slot = usize::from(mesh.slots.get(index).copied().unwrap_or(0));
        allowed.get(slot).copied().unwrap_or(true).then_some(*triangle)
    }).collect()
}

/// Lets another thread work out a cover, and the cells of its model if nobody has.
fn start(wanted: Wanted, mesh: CollisionMesh) -> Arc<OnceLock<Display>> {
    let cover = Arc::new(OnceLock::new());
    let to = cover.clone();
    let work = move || {
        let cells = wanted.cells.get_or_init(|| {
            let points: Vec<Vec3> = mesh.positions.iter().map(|at| Vec3::from(*at)).collect();
            Cells::new(&points, &wanted.triangles, wanted.size)
        });
        let size = cells.size();
        let paint = if size != wanted.size && !wanted.paint.is_empty() {
            Arc::new(wanted.paint.fitted(wanted.size, cells))
        } else {
            wanted.paint
        };
        let shown = Shown3D { cover: Arc::new(Cover::new(cells, &wanted.growth, &paint)), size, version: 0 };
        _ = to.set(Display { shown, paint });
    };
    on_another_thread(work);
    cover
}

/// Does it at once where there is no other thread.
pub(super) fn on_another_thread(work: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_arch = "wasm32"))]
    match crate::threads::pool() {
        Some(pool) => pool.spawn(work),
        None => work(),
    }
    #[cfg(target_arch = "wasm32")]
    work();
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use glam::Affine3;

    use super::*;
    use crate::components3d::{LookKind, look_files, provide_collision};
    use crate::surface::Brush;

    #[test]
    fn ivy_uses_the_wall_beside_glass_and_doors() {
        let glass = ImportedMaterial { opacity: 0.15, ..Default::default() };
        let leaves = ImportedMaterial { translucency: 0.25, ..Default::default() };
        let clear_coat = Material3D { coat: super::super::MaterialCoat3D { strength: 0.8, ..Default::default() }, ..Default::default() };
        let allowed = [
            takes_growth("Wall", None, None),
            takes_growth("Window", Some(&glass), None),
            takes_growth("FrontDoor", None, None),
            takes_growth("PlacedLeaves", Some(&leaves), None),
            takes_growth("Painted wall", None, Some(&clear_coat)),
            takes_growth("wall_outdoor", None, None),
            takes_growth("wall_Indoor", None, None),
        ];
        assert_eq!(allowed, [true, false, false, false, true, true, true]);
        let mesh = CollisionMesh {
            indices: Arc::from([[0, 1, 2], [3, 4, 5], [6, 7, 8], [9, 10, 11], [12, 13, 14]]),
            slots: Arc::from([0, 1, 2, 3, 4]),
            ..Default::default()
        };
        assert_eq!(&*growable_triangles(&mesh, &allowed), &[[0, 1, 2], [12, 13, 14]]);
        let encoded_glass = CollisionMesh { indices: Arc::from([[0, 1, 2]]), ..Default::default() };
        assert!(growable_triangles(&encoded_glass, &[false]).is_empty());
    }

    #[test]
    fn eligibility_is_cached_until_slots_or_materials_change() {
        let mut world = World::new();
        let house = world.spawn("house");
        let mut slots = SlotPolicy::default();
        let model = (Arc::from([String::from("wall")]), Arc::from([None]));
        let flags = slots.follow(&world, house, world.entity(house).unwrap(), Some(&model));
        assert_eq!(&*flags, &[true]);
        // General changes to the entity need not resolve its materials again.
        world.entity_mut(house).unwrap().tags.push("house".into());
        let again = slots.follow(&world, house, world.entity(house).unwrap(), Some(&model));
        assert!(Arc::ptr_eq(&flags, &again));

        let path = AssetPath::new("materials/wall.material.hor");
        world.add(house, Material3D { material: path.clone(), ..Default::default() });
        let initial = slots.follow(&world, house, world.entity(house).unwrap(), Some(&model));
        assert_eq!(&*initial, &[true]);
        let preset = super::super::FieldSet3D { fields: vec![("glass.opacity".into(), crate::hidl::Value::Number(0.2))] };
        let (files, problems) = Materials3D::new([(path, preset)]);
        assert!(problems.is_empty(), "{problems:?}");
        // A new file version alone is enough to invalidate the cache.
        world.resources.insert(files);
        let revised = slots.follow(&world, house, world.entity(house).unwrap(), Some(&model));
        assert_eq!(&*revised, &[false]);

        let model = (Arc::from([String::from("other"), String::from("bare_masonry")]), Arc::from([None, None]));
        let revised = slots.follow(&world, house, world.entity(house).unwrap(), Some(&model));
        assert_eq!(&*revised, &[false, true]);
    }

    #[test]
    fn time_of_day_supplies_the_light_for_ivy_instead_of_the_scene_lamp() {
        let mut world = World::new();
        let sky = world.spawn("sky");
        world.add(sky, Environment3D { time_of_day: Some(9.0), ..Default::default() });
        let sun = world.spawn("scene lamp");
        world.add(sun, DirectionalLight3D::default());
        assert_eq!(ivy_light(&world), day::to_sun(9.0));
        world.get_mut::<Environment3D>(sky).unwrap().time_of_day = Some(0.0);
        assert_eq!(ivy_light(&world), Vec3::Y);
    }

    /// Two walls that stand back to back, 4 metres wide and 3 high.
    fn wall() -> CollisionMesh {
        let side = |z: f32| [[-2.0, 0.0, z], [2.0, 0.0, z], [2.0, 3.0, z], [-2.0, 3.0, z]];
        let positions: Vec<[f32; 3]> = side(0.2).into_iter().chain(side(-0.2)).collect();
        let indices = vec![[0, 1, 2], [0, 2, 3], [4, 6, 5], [4, 7, 6]];
        CollisionMesh { positions: positions.into(), indices: indices.into(), ..Default::default() }
    }

    fn scene(growth: Growth3D) -> (World, EntityId, ComponentId) {
        let mut world = World::new();
        let id = world.spawn("House");
        let asset = AssetPath::new("house.glb");
        world.add(id, Mesh3D { asset: asset.clone(), ..Default::default() });
        world.add(id, growth);
        world.initialize_all();
        provide_collision(&mut world, &asset, &wall());
        let component = world.entity(id).unwrap().component_infos().find(|info| world.component::<Growth3D>(info.id).is_some()).unwrap().id;
        (world, id, component)
    }

    /// Whether anything looked different on the way.
    fn wait(world: &mut World) -> bool {
        let end = Instant::now() + Duration::from_secs(20);
        let mut changed = Growths3D::grow(world);
        while world.resources.get::<Growths3D>().unwrap().is_growing() {
            assert!(Instant::now() < end, "it never ends");
            std::thread::sleep(Duration::from_millis(1));
            changed |= Growths3D::grow(world);
        }
        changed
    }

    fn at(world: &World, growth: ComponentId, place: Vec3) -> f32 {
        let shown = world.resources.get::<Growths3D>().unwrap().shown(growth).unwrap();
        shown.cover.at(place, shown.size)
    }

    fn all_over() -> Growth3D {
        Growth3D { amount: 1.0, max_height: 0.0, damp_side: 0.0, patch_size: 0.0, ..Default::default() }
    }

    #[test]
    fn a_model_is_covered_and_changes_with_its_component() {
        let (mut world, id, growth) = scene(all_over());
        assert!(wait(&mut world) && at(&world, growth, Vec3::new(0.0, 1.5, 0.2)) > 0.9);
        assert!(!wait(&mut world), "nothing has changed");
        // Moving it changes nothing.
        assert!(world.set_world_matrix(id, Affine3::from_translation(Vec3::new(9.0, 0.0, 3.0))));
        assert!(!wait(&mut world));
        world.component_mut::<Growth3D>(growth).unwrap().amount = 0.0;
        assert!(wait(&mut world) && at(&world, growth, Vec3::new(0.0, 1.5, 0.2)) == 0.0);
        world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::new("other.glb");
        assert!(wait(&mut world) && world.resources.get::<Growths3D>().unwrap().shown(growth).is_none());
    }

    #[test]
    fn a_stroke_is_seen_at_once_and_stays_with_another_seed() {
        let painted = "growth/House.growth#moss";
        let (mut world, _, growth) = scene(Growth3D { painted: painted.into(), ..Default::default() });
        wait(&mut world);
        let front = Vec3::new(0.0, 1.5, 0.2);
        let growths = world.resources.get_mut::<Growths3D>().unwrap();
        let cells = growths.cells(growth).unwrap();
        let (size, reached) = (cells.size(), cells.reach(front, Vec3::Z, 0.5));
        let (mut paint, mut patch) = (Paint::default(), Patch::default());
        paint.dab(&reached, &Brush { strength: 1.0, ..Default::default() }, &mut patch);
        growths.paint(painted, size, Arc::new(paint.clone()), Some(&patch));
        let before = growths.shown(growth).unwrap().version;
        assert!(at(&world, growth, front) > 0.9 && at(&world, growth, Vec3::new(0.0, 1.5, -0.2)) == 0.0);
        assert!(!wait(&mut world) && world.resources.get::<Growths3D>().unwrap().shown(growth).unwrap().version == before);
        world.component_mut::<Growth3D>(growth).unwrap().seed = 5;
        wait(&mut world);
        assert!(at(&world, growth, front) > 0.9);

        // From its file it is the same.
        let kinds = BTreeMap::from([("moss".to_owned(), Arc::new(paint))]);
        let file = GrowthFile3D { size, kinds };
        assert_eq!(GrowthFile3D::read(&file.bytes()), Ok(file.clone()));
        world.resources.get_mut::<Growths3D>().unwrap().let_go(painted);
        wait(&mut world);
        assert_eq!(at(&world, growth, front), 0.0, "nobody has read it yet");
        let (kind, path) = look_files(world.find("House").and_then(|id| world.entity(id)).unwrap()).next().unwrap();
        assert_eq!((kind, path.as_str()), (LookKind::Growth, "growth/House.growth"));
        let mut files = LookFiles3D::default();
        for (_, to) in files.wanted(&world) {
            *to = Some(crate::components3d::LookFile::read(&file.bytes(), LookKind::Growth).unwrap());
        }
        world.resources.insert(files);
        wait(&mut world);
        assert!(at(&world, growth, front) > 0.9);
    }

    #[test]
    fn a_stroke_keeps_existing_paint_when_a_dense_mesh_uses_larger_cells() {
        let painted = "growth/House.growth#moss";
        let (mut world, _, growth) = scene(Growth3D { painted: painted.into(), ..Default::default() });
        let original = wall();
        let size = 0.025;
        let positions: Vec<_> = original.positions.iter().copied().map(Vec3::from).collect();
        let fine = Cells::new(&positions, &original.indices, size);
        let first = Vec3::new(-1.0, 1.5, 0.2);
        let second = Vec3::new(1.0, 1.5, 0.2);
        let brush = Brush { strength: 1.0, radius: 0.4, ..Default::default() };
        let mut paint = Paint::default();
        paint.dab(&fine.reach(first, Vec3::Z, brush.radius), &brush, &mut Patch::default());

        // Many overlapping triangles reach the sampling limit while the visible wall stays small.
        let dense = CollisionMesh { indices: original.indices.repeat(80).into(), ..original };
        provide_collision(&mut world, &AssetPath::new("house.glb"), &dense);
        let file_of = |size, paint| GrowthFile3D { size, kinds: BTreeMap::from([("moss".to_owned(), paint)]) };
        let read = |world: &mut World, file: GrowthFile3D| {
            let mut files = LookFiles3D::default();
            for (_, to) in files.wanted(world) {
                *to = Some(crate::components3d::LookFile::read(&file.bytes(), LookKind::Growth).unwrap());
            }
            world.resources.insert(files);
        };
        read(&mut world, file_of(size, Arc::new(paint)));
        wait(&mut world);
        assert!(at(&world, growth, first) > 0.9);
        assert_eq!(at(&world, growth, second), 0.0);

        let growths = world.resources.get_mut::<Growths3D>().unwrap();
        let cells = growths.cells(growth).unwrap();
        let larger = cells.size();
        assert!(larger > size);
        let first_cell = cells.reach(first, Vec3::Z, brush.radius)[0].cell;
        let mut paint = growths.painted(growth).unwrap().as_ref().clone();
        assert!(paint.more(first_cell) > 0.9);
        let mut patch = Patch::default();
        paint.dab(&cells.reach(second, Vec3::Z, brush.radius), &brush, &mut patch);
        growths.paint(painted, larger, Arc::new(paint), Some(&patch));
        assert!(at(&world, growth, first) > 0.9 && at(&world, growth, second) > 0.9);
        assert!(!wait(&mut world), "the brush already updated the active grid");

        let growths = world.resources.get_mut::<Growths3D>().unwrap();
        let saved = file_of(larger, growths.painted(growth).unwrap().clone());
        growths.let_go(painted);
        read(&mut world, saved);
        wait(&mut world);
        assert!(at(&world, growth, first) > 0.9 && at(&world, growth, second) > 0.9);
    }

    #[test]
    fn three_strokes_stay_in_the_file_while_a_cover_is_on_its_way() {
        let painted = "growth/House.growth#moss";
        let (mut world, _, growth) = scene(Growth3D { painted: painted.into(), ..Default::default() });
        wait(&mut world);
        world.component_mut::<Growth3D>(growth).unwrap().seed = 5;
        Growths3D::grow(&mut world);
        let growths = world.resources.get_mut::<Growths3D>().unwrap();
        assert!(growths.grown[&growth].coming.is_some());
        let points = [-1.2, 0.0, 1.2].map(|x| Vec3::new(x, 1.5, 0.2));
        let brush = Brush { radius: 0.3, strength: 1.0, ..Default::default() };
        for point in points {
            let cells = growths.cells(growth).unwrap();
            let size = cells.size();
            let mut paint = growths.painted(growth).unwrap().as_ref().clone();
            let mut patch = Patch::default();
            paint.dab(&cells.reach(point, Vec3::Z, brush.radius), &brush, &mut patch);
            growths.paint(painted, size, Arc::new(paint), Some(&patch));
        }
        let cells = growths.cells(growth).unwrap();
        let file = GrowthFile3D {
            size: cells.size(), kinds: BTreeMap::from([("moss".to_owned(), growths.painted(growth).unwrap().clone())]),
        };
        let saved = GrowthFile3D::read(&file.bytes()).unwrap();
        for point in points {
            let number = cells.reach(point, Vec3::Z, brush.radius)[0].cell;
            assert!(saved.kinds["moss"].more(number) > 0.9, "lost the stroke at {point}");
        }
        wait(&mut world);
        assert!(points.into_iter().all(|point| at(&world, growth, point) > 0.9));
    }

    #[test]
    fn registry_growth_prepares_cover_without_initializing_world() {
        use crate::assets2d::{Registry, SpawnContext, SpawnReport};
        use crate::hidl::Value;

        let registry = Registry::standard();
        let mut world = World::new();
        let id = world.spawn("House");
        let mut ctx = SpawnContext::new(None);
        let mut report = SpawnReport::default();
        registry.add_component(
            &mut world,
            id,
            &mut ctx,
            "Mesh3D",
            &[("asset".into(), Value::String("house.glb".into()))],
            &mut report,
        );
        registry.add_component(
            &mut world,
            id,
            &mut ctx,
            "Growth3D",
            &[
                ("amount".into(), Value::Number(1.0)),
                ("max_height".into(), Value::Number(0.0)),
                ("damp_side".into(), Value::Number(0.0)),
                ("patch_size".into(), Value::Number(0.0)),
            ],
            &mut report,
        );
        assert!(report.is_clean(), "{:?}", report.failures);
        assert!(world.resources.contains::<Growths3D>(), "attaching Growth3D must register Growths3D for editor worlds");

        let growth = world.entity(id).unwrap().component_infos().find(|info| world.component::<Growth3D>(info.id).is_some()).unwrap().id;
        Growths3D::grow(&mut world);
        let growths = world.resources.get::<Growths3D>().unwrap();
        assert_eq!(growths.status(growth), GrowthStatus::WaitingForModel);
        assert!(growths.awaits_models());

        provide_collision(&mut world, &AssetPath::new("house.glb"), &wall());
        assert!(wait(&mut world));
        let growths = world.resources.get::<Growths3D>().unwrap();
        assert_eq!(growths.status(growth), GrowthStatus::Ready);
        assert!(!growths.awaits_models());
        assert!(growths.cells(growth).is_some());
        assert!(at(&world, growth, Vec3::new(0.0, 1.5, 0.2)) > 0.5);
    }

    #[test]
    fn growth_status_reports_why_a_surface_cannot_grow() {
        let (mut world, id, growth) = scene(all_over());
        wait(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::Ready);

        // Excluded material slots leave no growable triangles.
        let excluded = (Arc::from([String::from("FrontDoor")]), Arc::from([None]));
        world.resources.get_or_default::<MeshShapes3D>().give_growth_materials(&AssetPath::new("house.glb"), &excluded);
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::NoGrowableSurfaces);

        // Restore growable slot and test zero scale.
        let wall_slot = (Arc::from([String::from("Wall")]), Arc::from([None]));
        world.resources.get_or_default::<MeshShapes3D>().give_growth_materials(&AssetPath::new("house.glb"), &wall_slot);
        world.set_spatial(id, crate::scene::Spatial::D3(crate::scene::Transform3D { scale: Vec3::ZERO, ..Default::default() }));
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::InvalidScale);

        // Restore scale and test empty collision mesh.
        world.set_spatial(id, crate::scene::Spatial::D3(crate::scene::Transform3D::default()));
        provide_collision(&mut world, &AssetPath::new("house.glb"), &CollisionMesh::default());
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::EmptyMesh);

        // A model that failed to load reports ModelFailed with the reason.
        let broken = AssetPath::new("broken.glb");
        world.get_mut::<Mesh3D>(id).unwrap().asset = broken.clone();
        world.resources.get_or_default::<MeshShapes3D>().fail_mesh(&broken, "file not found");
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::ModelFailed(Arc::from("file not found")));

        // Empty asset path reports NoMesh.
        world.get_mut::<Mesh3D>(id).unwrap().asset = AssetPath::default();
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::NoMesh);

        // Disabling the Growth3D component reports Disabled.
        world.set_enabled(growth, false);
        Growths3D::grow(&mut world);
        assert_eq!(world.resources.get::<Growths3D>().unwrap().status(growth), GrowthStatus::Disabled);
    }
}
