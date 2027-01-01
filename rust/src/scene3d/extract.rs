//! One walk over what has changed in the world a frame, see [`visits`]: the pose, mesh and materials of everything that
//! is drawn, each in the instance slot it keeps while it lives.

use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{Affine3, IVec2, Vec3, Vec4};

use crate::assets3d::{AssetPath, Keep, MadeMesh, MeshSource, Whole};
use crate::blockout3d::csg::BlockTree;
use crate::blockout3d::pieces::INTERIOR;
use crate::components3d::{
    AudioArea3D, AudioListener3D, AudioSource3D, BlockCsg3D, ByHand3D, Camera3D, CameraFade3D, CastShadows3D, DirectionalLight3D, Exposure3D, FogShape3D, FogVolume3D, Garment3D, Garments3D, Hair3D,
    Terrain3D, GroundMasks3D, LightProbeVolume3D, LookFiles3D, Material3D, Materials3D, Mesh3D, OmniLight3D, ParticleEmitter3D, PlantField3D, PlantKind3D,
    Growth3D, Pieces3D, Plants3D, ProbeRefresh3D, PrototypeBlock3D, Quality3D,
    ReflectionProbe3D, Sky3D, SpotLight3D, Switch3D, ToneMap3D, WindKind3D, Environment3D, EnvironmentPresets3D, EnvironmentVolume3D,
    VolumeNow, answer_the_storm, gloom, with_volumes, behind_the_pivot, block_tree, collider_made_of, day, jumps, made_of_painted,
};
use crate::core::Color;
use crate::core::diagnostics::SlowRender;
use crate::nature::{Clouds, SurfaceType, Outside, River3D, Water3D, Weather, WeatherNow};
use crate::physics3d::{CharacterBody3D, RigidBody3D};
use crate::render3d::debug::MARKED;
use crate::render3d::grass::{Earth, GrassField, MOST_AMOUNT, gives};
use crate::render3d::nanite::gpu::*;
use crate::render3d::nanite::mesh3d::import::ImportedMaterial;
use crate::render3d::wind::{Wind, phase};
use crate::render3d::{
    Camera, DebugView, GpuLayer, LightProbeVolume, LightStore, MeshHandle, Pick3D, PickAnswer, PickTicket,
    Projection3D, Redraw, ReflectionProbe, Settings3D, Stats3D, View3D, Weather3D,
};
use crate::scene::{Component, ComponentId, Entity, EntityId, SeenChanges, World};

use super::cuts::{Role, first, is_as_it_was, role};
use super::held::{Held, room};
use super::link::{Link, WorldFrame3D};
use super::materials::{
    GroundLook, MaterialTable, RunId, block_material, dry_until, dyed, ground, grown, imported, keeps_holes, made, raster_flags, soaking, textured,
};
use super::meshes::{MeshTable, Meshes3D, ReadyMesh3D};
use super::ring::Ring;
use super::roofs::Roofs;
use super::textures::{TextureTable, Used};
use super::uses::{UseTable, UsesId};
use visits::{Passed, Visits, is_listed, put};

mod bones;
mod shape_keys;
mod breaking;
mod clothes;
mod crops;
#[cfg(not(target_arch = "wasm32"))]
mod streaming;
mod falls;
mod flash;
mod growths;
mod hair;
pub use hair::{HairFault, HairStyles3D};
mod particles;
mod paths;
mod places;
mod plants;
mod rain;
mod splashes;
mod terrains;
mod tracks;
mod under;
mod visits;
mod waters;
mod worn;

/// More ranges than this are joined, because every range is an upload of its own.
const MOST_RANGES: usize = 256;

/// A cut block that has stood still for so many frames is no longer being dragged, and its mesh is worth keeping.
const CALM: u32 = 30;

/// Metres that a camera looks ahead at most, see [`LOOK_AHEAD`](crate::render3d::trial::LOOK_AHEAD). One that jumped went further.
const MOST_AHEAD: f32 = 30.0;

/// Where a camera that went from `last` to `now` in a frame is when a texture that is asked for now has come.
fn ahead(last: Vec3, now: Vec3) -> Vec3 {
    now + ((now - last) * crate::render3d::trial::LOOK_AHEAD.get()).clamp_length_max(MOST_AHEAD)
}

/// Another number for each component, the same one as long as it lives.
fn number_of(id: ComponentId) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

/// Frames in which all instances have said once how large they are seen. The eye sees nothing of it if a texture comes a few
/// frames later, and there are many thousands of them.
const LOOKS: usize = 4;
/// How many one frame looks at. A level with more takes more frames, but never more than [`MOST_LOOKS`].
const LOOKED_AT: usize = 4096;
const MOST_LOOKS: usize = 16;

/// The frames in which so many have all been looked at.
fn looks_for(sights: usize) -> usize {
    sights.div_ceil(LOOKED_AT).clamp(LOOKS, MOST_LOOKS)
}

/// Metres by which a volume of light probes is larger than its box at least. Lying exactly at its edge, walls would be half
/// inside and half outside.
const REACH: f32 = 0.05;

/// How fine meshes are drawn, see the fields of [`Settings3D`] with the same names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail3D {
    pub threshold_px: f32,
    pub triangle_budget: u32,
    pub lod_distance: f32,
}

/// How a view is drawn, and from where.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewRequest3D {
    pub layer: GpuLayer,
    /// Pixels.
    pub extent: [u32; 2],
    /// `None` takes the scene's active [`Camera3D`]. Without one the view is left out.
    pub camera: Option<Camera>,
    /// The scene's own quality goes before it.
    pub settings: Settings3D,
    /// What the player or a script asked for, which goes before the scene's quality. `Auto` leaves it to the scene.
    pub quality: Quality3D,
    /// Single values that go before the quality, whoever chose it.
    pub by_hand: ByHand3D,
    /// For a scene for which nobody has chosen one, see [`Quality3D::for_card`]. With `Auto` it has the `settings`.
    pub for_card: Quality3D,
    /// Bytes that meshes may take on this card, where the quality leaves them less.
    pub mesh_room: u64,
    /// Goes before all of them, for whoever tries it out in an editor.
    pub detail: Option<Detail3D>,
    pub debug: DebugView,
    pub freeze_culling: bool,
    pub count_culling: bool,
    /// The colour of the line round what is [marked](Extractor3D::mark), in sRGB from 0 to 1.
    pub outline: Option<[f32; 3]>,
    pub pick_strands: bool,
}

impl Default for ViewRequest3D {
    fn default() -> Self {
        Self {
            layer: GpuLayer::default(),
            extent: [1280, 720],
            camera: None,
            settings: Settings3D::default(),
            quality: Quality3D::Auto,
            by_hand: ByHand3D::default(),
            for_card: Quality3D::Auto,
            mesh_room: 0,
            detail: None,
            debug: DebugView::default(),
            freeze_culling: false,
            count_culling: false,
            outline: None,
            pick_strands: false,
        }
    }
}

/// What a slot was made from, to see when it changes.
#[derive(Clone, PartialEq)]
enum Shape {
    Mesh(Mesh3D),
    /// Something that the figure of the same entity wears.
    Garment(Box<clothes::Garment>),
    Block(PrototypeBlock3D),
    Cut(Box<Cut>),
    Pieces(Box<breaking::InPieces>),
    /// A piece of a terrain, by its x and z.
    Terrain(IVec2),
    Made(paths::Made),
}

impl Shape {
    /// The model that it is, or was before it broke.
    fn model(&self) -> Option<&Mesh3D> {
        match self {
            Self::Mesh(mesh) => Some(mesh),
            Self::Garment(garment) => Some(&garment.mesh),
            Self::Pieces(pieces) => pieces.model.as_ref(),
            Self::Block(_) | Self::Cut(_) | Self::Terrain(_) | Self::Made(_) => None,
        }
    }
}

/// A block with everything that acts on it.
#[derive(Clone, PartialEq)]
struct Cut {
    tree: BlockTree,
    /// Frames until the mesh of its last change goes into the cache, 0 if it is there.
    calm: u32,
}

/// Belongs to one component. Its place is the instance's.
struct Slot {
    component: ComponentId,
    /// Which of the plants of a [`Growth3D`](crate::components3d::Growth3D) it is, and 0 for everything else.
    number: u32,
    /// The next slot of the same entity.
    next: u32,
    /// The walk that last came by.
    seen: u32,
    shape: Shape,
    mesh: Option<MeshHandle>,
    /// The same model for another wind. `mesh` is drawn until this one is ready.
    coming: Option<MeshHandle>,
    /// Of the mesh the materials were chosen for.
    version: u32,
    /// Of a block, from its canonical mesh.
    scale: Vec3,
    overrides: Vec<Material3D>,
    /// Of the material files that it was dressed by.
    files_version: u64,
    ground: Option<Box<GroundLook>>,
    /// The colors of the hair of a figure on its cards and its scalp.
    dye: Option<[[f32; 3]; 2]>,
    /// What the collider said when the materials were made.
    made_of: Option<SurfaceType>,
    /// The number of what grows on it, 0 for nothing.
    growth: u32,
    materials: Option<RunId>,
    /// What the materials took from the texture table, and its version then.
    textures: Option<UsesId>,
    texture_version: u32,
    /// Of [`MaterialTable::raster_flags`].
    raster: u32,
    /// Its mesh has weights for the wind.
    sways: bool,
    /// `INSTANCE_GLASS` for one with glass.
    glass: bool,
    /// It is a block that hangs on a body, whose grid goes with it.
    rides: bool,
    /// Of something in pieces, how dry its cracks still are.
    crack: breaking::Crack,
    /// From the shape: `GpuInstance::tint`, what its size is multiplied by to get `max_scale`, and how much coarser it
    /// may be, as flags.
    look: (u32, f32, u32),
    /// The pose the instance was last made for and whether it was shown. `None` when something else about it
    /// has changed since.
    made_for: Option<(Affine3, bool)>,
    /// Its bones, if it is animated.
    run: Option<bones::Run>,
    /// Its shared parts. Never there unless [`Extractor3D::share_parts`] is on.
    plant: Option<Box<plants::Plant>>,
    /// The many places it stands at, for a [`PlantKind3D`].
    crop: Option<Box<crops::Crop>>,
}

/// What the instance in a place has from others, side by side because a frame in which something new has arrived looks
/// through all of them.
#[derive(Clone, Copy, Default)]
struct Has {
    /// With its version.
    mesh: Option<(MeshHandle, u32)>,
    textures: Option<UsesId>,
    plant: bool,
}

/// How an instance and its textures are seen. Side by side for the same reason.
#[derive(Clone, Copy)]
struct Sight {
    /// The corners of its box in the world.
    low: Vec3,
    high: Vec3,
    /// How much its textures are stretched.
    scale: f32,
    textures: UsesId,
}

#[derive(Clone, Copy)]
struct LastView {
    /// The entity it looked from, `None` for a camera of the caller's.
    from: Option<EntityId>,
    camera: Camera,
    /// Of the frame that was drawn before that one.
    previous: Camera,
    /// How much of the way to the camera of `from` was done, see [`CameraFade3D`].
    share: f32,
}

/// Faces of light probes in a frame that nobody sees. It may take longer, and the less is dark when the cover comes off.
const FACES_BEHIND_A_COVER: u32 = 64;

/// How many faces of light probes a frame draws.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Faces {
    /// As many as the settings say, and more behind a cover.
    #[default]
    Usual,
    AtLeast(u32),
    /// So many whatever the settings say, but none in a scene that has no probes. With 0 the light stays as it is.
    Just(u32),
}

/// Belongs to the simulation, one for each [`World`] that is drawn in 3D.
///
/// Everything about the renderer that could go wrong is taken care of here and in
/// [`SceneRenderer3D`](super::SceneRenderer3D): a dropped frame, a lost device or another scene in between
/// need no call.
#[derive(Default)]
pub struct Extractor3D {
    #[cfg(not(target_arch = "wasm32"))]
    cells: Option<Box<streaming::Resident>>,
    #[cfg(not(target_arch = "wasm32"))]
    proxies: streaming::Proxies,
    ring: Ring,
    link: Arc<Link>,
    meshes: MeshTable,
    materials: MaterialTable,
    textures: TextureTable,
    /// As the last extracted frame has them. A place is stable while its component lives.
    instances: Vec<GpuInstance>,
    /// Most places are those of plants and bones, which have none, so a slot is only as large as a pointer there.
    slots: Vec<Option<Box<Slot>>>,
    cut_draft: Option<(ComponentId, Arc<MadeMesh>)>,
    /// By place, as `slots` are.
    has: Vec<Has>,
    /// By place. `None` for one that shows no texture.
    sights: Vec<Option<Sight>>,
    /// Places whose sight is another one in this frame.
    seen_anew: Vec<u32>,
    /// What the views of the last frame give the textures.
    texture_budget: Option<u64>,
    /// How many of [`LOOKS`] are done, and up to which place.
    looks: (usize, usize),
    uses: UseTable,
    /// What a material took, on its way to `uses`.
    used: Vec<Used>,
    /// Versions of the meshes and textures that everybody knows of.
    known: (u32, u32),
    visits: Visits,
    /// Places whose component is gone.
    gone: Vec<u32>,
    free: Vec<u32>,
    bones: bones::Bones,
    /// The first slot of each entity, by its index.
    heads: Vec<u32>,
    /// One bit an instance that differs from the last frame's.
    dirty: Vec<u64>,
    lights: Vec<GpuLight>,
    /// Who each of them is.
    light_ids: Vec<u64>,
    probes: Vec<ReflectionProbe>,
    light_probes: Vec<LightProbeVolume>,
    fogs: Vec<crate::render3d::FogVolume3D>,
    hairs: hair::Hairs,
    clothes: clothes::Clothes,
    /// Places with a preset of the environment of their own.
    volumes: Vec<VolumeNow>,
    /// The fields of grass that are switched on, and where they are.
    grass: Vec<(ComponentId, Vec3)>,
    /// What each of them stands on. A list stays the same one as long as it says the same.
    earths: Vec<Arc<[Earth]>>,
    /// What emitters of particles have thrown so far.
    flows: particles::Flows,
    /// What grows on models.
    overgrown: growths::Overgrown,
    /// The sources of sound that are switched on, and where they are. The first entity that listens, too.
    sounds: Vec<(ComponentId, Affine3)>,
    listener: Option<EntityId>,
    light: Option<Arc<dyn LightStore>>,
    views: Vec<LastView>,
    camera: Option<EntityId>,
    /// Slots of the world with a [`Camera3D`], and of when that is.
    cameras: (SeenChanges, Vec<u32>),
    walks: u32,
    cut: bool,
    marked: HashSet<EntityId>,
    /// Whether an instance of this frame has more that is new than its mark.
    differs: bool,
    /// See [`share_parts`](Self::share_parts).
    shares: bool,
    /// By model, with the version of the mesh it belongs to.
    outlines: HashMap<AssetPath, (u32, Arc<plants::Outline>)>,
    made_parts: Vec<GpuInstance>,
    /// Slots of a [`PlantKind3D`], and how much of them the last views wanted.
    crops: Vec<u32>,
    foliage: f32,
    /// Where the last views looked from, and what room there was for the plants around them.
    eyes: Vec<crops::Eye>,
    around: crops::Around,
    nothing_sown: Arc<crate::components3d::Sown>,
    /// The first places of groups in the list that no plants stand in.
    free_groups: Vec<u32>,
    /// See [`set_time`](Self::set_time).
    time: f64,
    /// See [`set_frame_time`](Self::set_frame_time).
    frame_time: Option<f32>,
    /// See [`cover`](Self::cover).
    covered: bool,
    /// See [`light_with`](Self::light_with).
    faces: Faces,
    /// See [`redraw`](Self::redraw).
    redraw: Redraw,
    /// Instances that the wind moves.
    swaying: usize,
    /// See [`sways`](Self::sways).
    windy: bool,
    /// The weather that the scene asks for, of the first that is switched on.
    weather: Option<Weather>,
    /// The wind that the last frame was to have, and the one that it had. Only a world without ticks goes by it, as in an
    /// editor.
    wind: [Wind; 2],
    rain: rain::Rain,
    /// See [`set_soft_flashes`](Self::set_soft_flashes).
    soft_flashes: bool,
    waters: waters::Seen,
    splashes: splashes::Splashes,
    falls: falls::Falls,
    tracks: tracks::Tracks,
    roofs: Roofs,
    terrains: terrains::Terrains,
    /// Of what has broken.
    dust: breaking::Dust,
    /// Of what may break soon.
    ahead: breaking::Ahead,
}

impl Extractor3D {
    /// Where meshes come from. Without a library nothing but the sky is drawn.
    pub fn set_library(&mut self, library: Option<&Meshes3D>) {
        if self.meshes.set_library(library) {
            self.textures.set_library(library);
            self.uses = UseTable::default();
            self.flows.forget_textures();
            self.sights.fill(None);
            self.light = library.and_then(Meshes3D::light);
            for slot in self.slots.iter_mut().flatten() {
                slot.textures = None;
                slot.version = 0;
                if let Some(plant) = &mut slot.plant {
                    plant.forget_textures();
                }
            }
            self.visits.all = true;
        }
    }

    /// The seconds the world of the next frame has run. The wind goes by them, so it stops in a pause and any moment can be
    /// drawn again.
    pub fn set_time(&mut self, seconds: f64) {
        self.time = seconds;
    }

    /// Whether lightning swells and fades softly from now on, see [`Pipeline3D::soft_flashes`](super::Pipeline3D::soft_flashes).
    pub fn set_soft_flashes(&mut self, on: bool) {
        self.soft_flashes = on;
    }

    /// The seconds that each frame counts as, if that isn't what the clock says, as in a film that is recorded frame by frame.
    /// Then the exposure gets used to a new light as fast as it does in the game, however long a frame takes to draw.
    pub fn set_frame_time(&mut self, seconds: Option<f32>) {
        self.frame_time = seconds;
    }

    /// Whether something covers the picture of the next frame, see [`View3D::covered`].
    pub fn cover(&mut self, on: bool) {
        self.covered = on;
    }

    /// How many faces of light probes the next frames draw. For those that nobody sees, because the same moment is drawn until its light is
    /// there. The few of a game that runs would take minutes for that.
    pub(crate) fn light_with(&mut self, faces: Faces) {
        self.faces = faces;
    }

    /// Whether the next frames may be drawn again, or are drawn again, see [`Redraw`].
    pub(crate) fn redraw(&mut self, redraw: Redraw) {
        self.redraw = redraw;
    }

    /// Whether the last frame had particles, waves, or wind and something that moves in it. An editor that rests as long as nothing happens
    /// goes on drawing then, and counts the seconds for [`set_time`](Self::set_time) itself.
    pub fn sways(&self) -> bool {
        self.windy || self.flows.flows() || self.waters.move_on
    }

    /// Whether the last frame had particles that land on something. In a world that nobody plays physics has to be told of its
    /// colliders for them, see [`Plants3D::find_ground`].
    pub fn needs_ground(&self) -> bool {
        self.flows.lands
    }

    /// Whether something isn't drawn yet as it should be, because a mesh or texture isn't ready.
    pub fn is_loading(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.cells.as_ref().is_some_and(|r| r.loading()) { return true; }
        self.is_loading_models() || self.textures.is_loading() || self.hairs.to_come > 0
    }

    /// Whether a model or the heights of a terrain are still on their way. Nothing collides with one before it is there.
    pub fn is_loading_models(&self) -> bool {
        self.meshes.is_loading() || self.waits_for_heights()
    }

    /// Whether the heights of a terrain aren't read yet, which [`Meshes3D::provide_collisions`] does.
    pub fn waits_for_heights(&self) -> bool {
        self.meshes.has_library() && self.terrains.is_loading()
    }

    /// How many meshes and how many textures [`is_loading`](Self::is_loading) waits for.
    pub fn left_to_load(&self) -> (usize, usize) {
        (self.meshes.loading(), self.textures.loading())
    }

    /// How many `.groom` files [`is_loading`](Self::is_loading) waits for.
    pub fn grooms_to_load(&self) -> usize {
        self.hairs.to_come
    }

    /// Whether something was missing in the last picture because its pipelines were still being made.
    pub(crate) fn lacks_pipelines(&self) -> bool {
        self.link.lacks_pipelines()
    }

    /// Whether a worker is busy with a mesh or texture right now.
    pub fn is_at_work(&self) -> bool {
        self.meshes.is_at_work()
    }

    pub(crate) fn has_library(&self) -> bool {
        self.meshes.has_library()
    }

    pub(crate) fn failed_files(&self) -> impl Iterator<Item = (&AssetPath, &str)> {
        self.meshes.failed_files()
    }

    /// How much work the meshes are that aren't there yet, and all meshes of the scene. A large model counts for many small ones,
    /// and one that is cooked for as much as is left of it.
    pub fn work_to_load(&mut self) -> [f32; 2] {
        self.meshes.work().0
    }

    pub(crate) fn preparing_models(&mut self) -> ([f32; 2], bool) {
        self.meshes.work()
    }

    pub(crate) fn waiting_for(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        if self.cells.as_ref().is_some_and(|cells| cells.loading()) {
            return "streaming cells".into();
        }
        if self.waits_for_heights() {
            return "terrain heights".into();
        }
        self.link.waiting_for()
    }

    /// Whether a texture is still on its way, also one that only gets the size it is seen with. A picture that is
    /// compared with others waits for this and for [`is_loading`](Self::is_loading).
    pub fn is_sharpening(&self) -> bool {
        self.textures.is_busy() || self.textures.unsettled() > 0
    }

    /// How many textures are still to come in the size they are seen with, also those that nothing is loaded for yet.
    pub fn left_to_sharpen(&self) -> usize {
        self.textures.unsettled()
    }

    /// Whether the next frames show more than this one although nobody does anything: textures get sharper, and cells of a landscape
    /// come, fade in or are put together. A view that draws only when something changes goes on until this is over.
    pub fn is_settling(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.cells.as_ref().is_some_and(|cells| cells.is_settling()) || self.proxies.is_changing() {
            return true;
        }
        self.is_loading() || self.is_sharpening() || self.ahead.soon.iter().any(|soon| soon.now)
    }

    /// Whether everything near the camera that may break can come apart without holes: the geometry of its pieces is there, as of the last
    /// frames. An editor waits for that before it lays them apart, but not for ever, as the memory for geometry may be full.
    pub fn has_pieces_ready(&self) -> bool {
        self.link.are_ready(self.ahead.soon.iter().map(|soon| soon.id))
    }

    /// Whether nothing of a landscape around the camera is there yet.
    pub fn awaits_cells(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.cells.as_ref().is_some_and(|cells| cells.awaits_first());
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// The next frame has nothing to do with the last one: a snapshot was restored, the time jumped, or the
    /// camera was moved to another place. New scenes, new cameras and cameras of other entities cut by
    /// themselves.
    pub fn cut(&mut self) {
        self.cut = true;
    }

    /// With `true`, a frame that would look like the last one is not drawn again, and the layers keep their
    /// picture. For a view inside a window that is redrawn for other reasons, such as an editor's.
    pub fn rest_when_still(&self, on: bool) {
        self.link.rest_when_still(on);
    }

    /// Whether the program goes on without a picture of this scene while the renderer is made, which can take
    /// seconds. Otherwise the first frame waits for it.
    pub fn wait_for_renderer(&self, on: bool) {
        self.link.wait_for_renderer(on);
    }

    /// Whether the renderer has drawn this scene.
    pub fn was_drawn(&self) -> bool {
        self.link.drawn() > 0
    }

    /// Whether the renderer has drawn this scene and no other one since, so that all it had of it is still there.
    pub(crate) fn is_in_renderer(&self) -> bool {
        self.link.taken() > 0
    }

    /// Whether the last picture had everything that belongs in it: every mesh and texture is there, and the geometry
    /// that this view asks for has been read.
    pub fn is_whole(&self) -> bool {
        self.was_drawn() && self.link.is_whole() && !self.is_loading()
    }

    /// Says that something is missing in the last picture that only the next one has, as grass that has just grown.
    /// [`is_whole`](Self::is_whole) counts anew from there.
    pub(crate) fn lacks_some(&self) {
        self.link.preparing_ground();
    }

    /// Something may be in another place now. [`is_whole`](Self::is_whole) looks at some more pictures, and at all of them if the camera
    /// has jumped.
    pub(crate) fn looks_again(&self) {
        self.link.looks_again();
    }

    /// Whether the last picture lacked nothing but the light of its probes. A cover stays for that too, but not for longer than the
    /// renderer says.
    pub(crate) fn waits_for_light(&self) -> bool {
        self.was_drawn() && !self.is_loading() && self.link.waits_for_light()
    }

    /// Whether the last picture lacked geometry for which a loading screen doesn't wait any longer, as it can't come. The memory for
    /// geometry is full then, or a file can't be read.
    pub(crate) fn goes_without_pages(&self) -> bool {
        self.link.goes_without_pages()
    }

    /// How many pages of geometry the renderer holds, and how many the last picture lacked.
    pub fn pages(&self) -> [u32; 2] {
        self.link.pages()
    }

    /// How much of the light that a loading screen waits for is there, from 0 to 1.
    pub(crate) fn lit(&self) -> f32 {
        self.link.lit()
    }

    /// Asks what is under a pixel of a view, counted in [`ViewRequest3D::extent`], for a caller who has no hold of
    /// the renderer. It is drawn with the next frame and answered a few frames later, see [`picked`](Self::picked).
    pub fn pick(&self, view: usize, pixel: [u32; 2]) -> PickTicket {
        self.link.ask(view, pixel)
    }

    /// The answer to a [`pick`](Self::pick). Once it is not `Pending` the ticket is used up.
    /// [`entity_at`](Self::entity_at) says which entity it is.
    pub fn picked(&self, ticket: PickTicket) -> PickAnswer {
        self.link.answer(ticket)
    }

    /// Chooses what [`ViewRequest3D::outline`] draws its line round, in place of what was chosen before. The children
    /// of an entity are not part of it.
    pub fn mark(&mut self, entities: impl IntoIterator<Item = EntityId>) {
        let entities: HashSet<_> = entities.into_iter().collect();
        for id in entities.symmetric_difference(&self.marked) {
            let mut at = self.heads.get(id.index()).copied().unwrap_or(NONE);
            while let Some(Some(slot)) = self.slots.get_mut(at as usize) {
                if slot.component.owner == *id {
                    slot.made_for = None;
                }
                at = slot.next;
            }
            self.visits.next_time(*id);
        }
        self.marked = entities;
    }

    /// What the renderer did for this world a few frames ago. It is kept from the first time
    /// somebody asks, so that answer is empty.
    pub fn read_stats(&self, into: &mut Stats3D) {
        self.link.read_stats(into);
    }

    /// The entity whose [`Camera3D`] the world is seen from: the first one that is active, on an entity that
    /// is enabled.
    pub fn active_camera(&mut self, world: &World) -> Option<EntityId> {
        let active = |id: EntityId, entity: &Entity| {
            component::<Camera3D>(world, entity).is_some_and(|(_, camera)| camera.active)
                && world.hierarchy_enabled(id)
        };
        // Most of the time nothing changed. Another camera only counts when it comes first, and a world
        // where two are active for long is a mistake anyway.
        if let Some(id) = self.camera
            && world.entity(id).is_some_and(|entity| active(id, entity))
        {
            return self.camera;
        }
        // Every layer of a game asks in every frame, also one that is flat.
        let (seen, cameras) = &mut self.cameras;
        let has = |entity: &Entity| entity.component_infos().any(|info| info.type_id == TypeId::of::<Camera3D>());
        match world.changes_since(seen) {
            Some(changes) => {
                changes
                    .for_each(|slot| put(cameras, slot, world.entity_in(slot).is_some_and(|(_, entity)| has(entity))));
            }
            None => {
                cameras.clear();
                cameras.extend(world.iter().filter(|(_, entity)| has(entity)).map(|(id, _)| id.index() as u32));
            }
        }
        let found =
            cameras.iter().filter_map(|slot| world.entity_in(*slot as usize)).find(|(id, entity)| active(*id, entity));
        self.camera = found.map(|(id, _)| id);
        self.camera
    }

    /// How many entities the last frame had to look at. In a world where little moves it is far smaller than the world.
    pub fn visited(&self) -> usize {
        self.visits.count
    }

    /// Lets the next frame look at the whole world, as the first one does. It looks the same, or something is wrong with
    /// what a frame leaves out.
    #[cfg(test)]
    pub(super) fn look_at_everything(&mut self) {
        self.visits.all = true;
    }

    /// How many plants of every [`PlantKind3D`] a camera of the last frame has in its reach, also those that it doesn't look at. For
    /// tools that measure.
    pub fn plants_around(&self) -> usize {
        let is_near = |plant: &&GpuInstance| {
            let at = Vec3::from(plant.world.map(|row| row[3]));
            self.eyes.iter().any(|eye| eye.distance(at) <= f32::from_bits(plant.user))
        };
        let plants = self.instances.iter().filter(|instance| instance.flags & crops::ENDS == crops::ENDS && instance.flags & INSTANCE_VISIBLE != 0);
        plants.filter(is_near).count()
    }

    /// The fields of grass that the last frame found, for [`Plants3D::grow`].
    pub fn grass(&self) -> &[(ComponentId, Vec3)] {
        &self.grass
    }

    /// The camera that a [`ViewRequest3D`] without one of its own takes, where it really stands: at the end of its
    /// [`SpringArm3D`] if it has one, and on its way there during a [`CameraFade3D`]. An editor starts here to show a
    /// scene as the game does.
    pub fn own_camera(&mut self, world: &World, interpolation: f32) -> Option<(EntityId, Camera)> {
        let id = self.active_camera(world)?;
        Some((id, CameraFade3D::shown(world, id, interpolation)?.as_drawn()))
    }

    /// Every [`AudioSource3D`] that is switched on, where the last frame had it.
    #[cfg(feature = "audio")]
    pub(crate) fn sounds(&self) -> &[(ComponentId, Affine3)] {
        &self.sounds
    }

    /// Where the last frame is heard from: the first active [`AudioListener3D`], or else the camera. One below a
    /// [`SpringArm3D`] is at its end, as the camera is.
    #[cfg(feature = "audio")]
    pub(crate) fn ears(&mut self, world: &World, interpolation: f32) -> Option<(EntityId, Affine3)> {
        let id = self.listener.or_else(|| self.active_camera(world))?;
        if self.listener.is_none() && CameraFade3D::running(world, id).is_some() {
            let seen = CameraFade3D::shown(world, id, interpolation)?;
            return Some((id, Affine3::from_rotation_translation(seen.rotation, seen.position)));
        }
        let mut place = world.interpolated_matrix(id, interpolation)?;
        place.translation += behind_the_pivot(world, id, interpolation);
        Some((id, place))
    }

    /// `interpolation` is `Frame::interpolation`: how far the frame is from the last tick to the next.
    pub fn extract(&mut self, world: &World, interpolation: f32, views: &[ViewRequest3D]) -> WorldFrame3D {
        let _slow = SlowRender::scope("3D scene", "walk over the world");
        // A frame that was made but never drawn leaves the poses of the one before it on the screen. One that
        // is still on its way will be drawn.
        let drawn = self.ring.is_held() || self.link.drawn() >= self.ring.epoch();
        let cut = std::mem::take(&mut self.cut) || self.ring.epoch() == 0;
        self.walks = self.walks.wrapping_add(1);
        self.differs = false;
        self.dirty.clear();
        self.dirty.resize(self.instances.len().div_ceil(64), 0);
        self.lights.clear();
        self.light_ids.clear();
        self.probes.clear();
        self.light_probes.clear();
        self.fogs.clear();
        self.hairs.listed.clear();
        self.volumes.clear();
        self.grass.clear();
        self.flows.listed.clear();
        self.weather = None;
        self.waters.listed.clear();
        self.tracks.listed.clear();
        self.sounds.clear();
        self.listener = None;
        {
            let _slow = SlowRender::scope("3D scene", "take in meshes");
            #[cfg(not(target_arch = "wasm32"))]
            if !self.covered && crate::render3d::trial::CELL_BUDGET.on()
                && world.resources.contains::<crate::scene3d::streaming::authored::Runtime>() {
                self.meshes.update_cells(self.ring.epoch() + 1);
            } else {
                self.meshes.update(self.ring.epoch() + 1, self.covered);
            }
            #[cfg(target_arch = "wasm32")]
            self.meshes.update(self.ring.epoch() + 1, self.covered);
        }
        let slow = SlowRender::scope("3D scene", "take in textures");
        // What the quality of the scene gives them is known once its look is found, further down.
        if let Some(budget) = self.texture_budget.or_else(|| views.iter().map(|view| view.settings.texture_budget_bytes).max()) {
            self.textures.set_budget(budget);
        }
        self.textures.cover(self.covered);
        // Read once: what is sent has to fit what the renderer is told the frame needs.
        let taken = self.link.taken();
        let bc7 = self.link.bc7();
        let heritage = bc7.and_then(|_| self.link.take_heritage());
        self.textures.update(taken, self.ring.epoch() + 1, bc7, heritage, world.resources.get::<GroundMasks3D>());
        self.materials.follow(&self.textures);
        if let Some(names) = self.textures.names() {
            self.link.name_maps(names);
        }
        drop(slow);
        let slow = SlowRender::scope("3D scene", "look at what has changed");
        let mut environment = GpuEnvironment::default();
        let mut look = None;
        let changes = world.changes_since(&mut self.visits.seen);
        let changes = changes.filter(|_| !std::mem::take(&mut self.visits.all) && !horizon_render3d::trial::WHOLE_WALK.on());
        self.visits.all = false;
        let own = self.own_camera(world, interpolation);
        let walk = Walk { world, views, camera: own.map(|(_, camera)| camera), alpha: interpolation, fresh: cut, drawn, all: changes.is_none() };
        self.visits.start(walk.all);
        self.shape_views_changed(&walk);
        self.pose_ahead(&walk);
        let overgrown = self.overgrown.look(world, self.walks, &mut self.materials, &mut self.textures, &mut self.uses, &mut self.used);
        let known = std::mem::replace(&mut self.known, (self.meshes.version, self.textures.version));
        match changes {
            None => {
                self.visit_new_by_place(&walk, world.iter().map(|(id, _)| id));
                for (id, entity) in world.iter() {
                    self.visit(&walk, id, entity);
                }
                let gone = |slot: &Option<Box<Slot>>| slot.as_ref().is_some_and(|slot| slot.seen != self.walks);
                self.gone.clear();
                self.gone.extend((0..).zip(&self.slots).filter(|(_, slot)| gone(slot)).map(|(at, _)| at));
            }
            Some(changes) => {
                for slot in changes {
                    match world.entity_in(slot) {
                        Some((id, _)) => self.visits.now(id),
                        None => {
                            self.visits.leave(slot);
                            self.find_the_gone(slot);
                        }
                    }
                }
                self.visit_users_of_what_is_new(known);
                for id in self.terrains.with_new_heights(world).into_iter().chain(overgrown) {
                    self.visits.now(id);
                }
                if horizon_render3d::trial::BY_PLACE.on() {
                    let waiting = self.visits.waiting().to_vec();
                    self.visit_new_by_place(&walk, waiting.into_iter());
                }
                while let Some(id) = self.visits.next() {
                    if let Some(entity) = world.entity(id) {
                        self.visit(&walk, id, entity);
                    }
                }
            }
        }
        self.remove_the_gone();
        let listed = std::mem::take(&mut self.visits.listed);
        for (id, entity) in listed.iter().filter_map(|slot| world.entity_in(*slot as usize)) {
            self.list(&walk, id, entity, &mut environment, &mut look);
        }
        self.visits.listed = listed;
        drop(slow);
        environment.probe_count = self.probes.len() as u32;
        if let Some((look, hours)) = look.and_then(|look| Some((look, look.time_of_day?))) {
            shine(hours, look, &mut environment);
        }

        #[cfg(not(target_arch = "wasm32"))]
        let own = self.stream_cells(world, own, views, look);
        {
            let _slow = SlowRender::scope("3D scene", "put plants where they grow");
            self.plant_crops(world, views, own.map(|(_, camera)| camera), look);
        }

        self.look_at_textures(views, own.map(|(_, camera)| camera), cut);

        self.find_earths(world);

        let camera = views.first().and_then(|view| view.camera).or(own.map(|(_, camera)| camera)).map(|camera| camera.position);
        let files = world.resources.get::<LookFiles3D>();
        // The renderer has one fog for all views, that of the first.
        let inside = look.zip(camera).and_then(|(look, eye)| with_volumes(look, &self.volumes, eye, files));
        if let Some((inside, _)) = &inside {
            environment = with_fog_of(&environment_of(inside), environment);
        }
        let shafts = inside.as_ref().map(|(inside, _)| inside).or(look).map(|look| look.fog.shafts);
        let wind = self.wind_of_frame(world, interpolation, cut);
        let weather = self.weather_of_frame(world, camera);
        let roofs = self.rain.roofs(weather.as_ref().and_then(|weather| weather.cover.clone()));
        let around = particles::Around { world, time: self.time, wind: wind.speed(), camera, drawn, cut, roofs: roofs.as_ref() };
        self.flows.go_on(&around, &mut self.materials, &mut self.textures, &mut self.uses, &mut self.used);
        self.rain_falls(world, &wind, camera, cut, roofs);
        let asked = self.weather.as_ref().map(|weather| (weather, self.time));
        self.waters.look(world, asked, interpolation);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(cells) = &self.cells {
            self.waters.stream(cells.waters(), wind.speed(), self.time);
        }
        self.splashes.look(world, self.time, cut, &mut self.flows.out);
        self.falls.look(self.waters.falls(), camera, self.time, cut, &mut self.flows.out);
        self.dust.fly(world, self.time, &mut self.flows.out);
        self.look_for_breakables(world, views, own.map(|(_, camera)| camera));
        let sky = self.sky_of_frame(world);
        let clouds = self.clouds_of_frame(world, interpolation);
        let weather_now = world.resources.get::<WeatherNow>();
        if let Some(sky) = &sky {
            under::fog(sky, &mut environment);
        }
        let grass = !self.grass.is_empty();
        #[cfg(not(target_arch = "wasm32"))]
        let grass = grass || self.cells.as_ref().is_some_and(|cells| cells.has_grass());
        self.tracks.look(world, sky.as_ref(), grass, crate::render3d::trial::TRACKS.on());

        self.dress_hair(world);
        let moved = self.ring.advance();
        for gap in [0, 8, 64, u32::MAX] {
            ranges(&self.dirty, gap, moved);
            if moved.len() <= MOST_RANGES {
                break;
            }
        }
        let loading = self.is_loading();
        let gloom = weather.as_ref().map_or(0.0, |weather| gloom(weather.clouds, weather.rain));
        let _slow = SlowRender::scope("3D scene", "write down the frame");
        let world = self.ring.fill(&self.instances, &self.materials, |out| {
            out.only_marks = !self.differs;
            if let Some(drawings) = world.resources.get::<crate::render3d::DebugDraw3D>() {
                out.debug_draw.clone_from(drawings);
            }
            out.lights.extend_from_slice(&self.lights);
            out.light_ids.extend_from_slice(&self.light_ids);
            out.probes.extend_from_slice(&self.probes);
            out.light_probes.extend_from_slice(&self.light_probes);
            out.fog_volumes.extend_from_slice(&self.fogs);
            out.hair.extend_from_slice(&self.hairs.out);
            out.fog_shafts = shafts;
            out.emitters.extend_from_slice(&self.flows.out);
            out.growths.extend_from_slice(self.overgrown.sets());
            out.waters.extend_from_slice(&self.waters.out);
            #[cfg(not(target_arch = "wasm32"))]
            {
                out.streams_water = world.resources.get::<super::streaming::Streaming3D>().is_some_and(|cells| cells.source.has_water());
            }
            out.ripples.extend(self.waters.ripples(world));
            out.ground.presses.extend_from_slice(&self.tracks.out.presses);
            (out.ground.remembers, out.ground.fills) = (self.tracks.out.remembers, self.tracks.out.fills);
            out.seconds = self.time;
            out.soon.extend_from_slice(&self.ahead.soon);
            out.bursts = world.resources.get::<Pieces3D>().is_some_and(|all| !all.is_empty());
            if let Some(grown) = world.resources.get::<Plants3D>() {
                let fields = self.grass.iter().zip(&self.earths);
                out.grass.extend(fields.filter_map(|((field, _), earths)| {
                    Some(GrassField { earths: earths.clone(), ..grown.of(field.owner)?.clone() })
                }));
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(cells) = &self.cells {
                out.grass.extend(cells.grass());
                out.sun_ground.clone_from(&cells.sun_ground);
                out.crowns.clone_from(&cells.crowns);
            }
            self.meshes.send(taken, &mut out.meshes);
            self.textures.send(&mut out.textures);
            out.sharper.extend(self.textures.sharper());
            out.texture_layers = self.textures.layers();
            for request in views {
                let (from, camera) = match (request.camera, own) {
                    (Some(camera), _) => (None, camera),
                    (None, Some((id, camera))) => (Some(id), camera),
                    (None, None) => continue,
                };
                let at = out.views.len();
                let share = from.map_or(1.0, |id| CameraFade3D::share_of(world, id, interpolation));
                // A view that leaves for another camera goes on from where it was.
                let fades = from.is_some_and(|id| CameraFade3D::running(world, id).is_some());
                let goes_on = |last: &&LastView| match last.from == from {
                    true => !jumps(last.share, share),
                    false => fades && last.from.is_some(),
                };
                let last = self.views.get(at).filter(|last| !cut && goes_on(last)).copied();
                let previous = match last {
                    Some(last) if drawn => last.camera,
                    Some(last) => last.previous,
                    None => camera,
                };
                let now = LastView { from, camera, previous, share };
                match self.views.get_mut(at) {
                    Some(view) => *view = now,
                    None => self.views.push(now),
                }
                let inside = look.and_then(|look| with_volumes(look, &self.volumes, camera.position, files));
                #[cfg(not(target_arch = "wasm32"))]
                let streaming = self.cells.is_some();
                #[cfg(target_arch = "wasm32")]
                let streaming = false;
                let mut settings = settings_for(request, inside.as_ref().map(|(inside, _)| inside).or(look), streaming);
                let response = inside.as_ref().map(|(inside, _)| inside).or(look).map_or(0.0, |look| look.grading.storm_response);
                match (inside, look) {
                    (Some((_, colors)), _) => settings.look = colors,
                    (None, Some(look)) => settings.look = look.look(files),
                    (None, None) => {}
                }
                answer_the_storm(&mut settings, response, gloom);
                // The lens belongs to the camera of the scene. An editor looks through none.
                if let Some(own) = from.and_then(|id| CameraFade3D::shown(world, id, interpolation)) {
                    settings.lens = own.camera.lens(files);
                }
                if loading {
                    // What a light probe sees now would be wrong as soon as the next wall is there.
                    settings.light_probe_faces = 0;
                } else if settings.light_probe_faces > 0 {
                    let covered = if self.covered { FACES_BEHIND_A_COVER } else { 0 };
                    settings.light_probe_faces = match self.faces {
                        Faces::Usual => settings.light_probe_faces.max(covered),
                        Faces::AtLeast(faces) => settings.light_probe_faces.max(covered).max(faces),
                        Faces::Just(faces) => faces,
                    };
                }
                out.views.push(View3D {
                    layer: request.layer,
                    extent: request.extent.map(|e| e.max(1)),
                    camera,
                    previous,
                    cut: last.is_none(),
                    redraw: self.redraw,
                    seconds: self.frame_time,
                    covered: self.covered,
                    settings,
                    debug: request.debug,
                    freeze_culling: request.freeze_culling,
                    count_culling: request.count_culling,
                    outline: request.outline.filter(|_| !self.marked.is_empty()),
                    pick_strands: request.pick_strands,
                });
            }
            out.environment = environment;
            out.weather = weather;
            out.clouds = clouds;
            // Also without clouds, or what the last ones left would stay.
            out.shares = under::shares(&clouds, &environment);
            if clouds.cover > 0.0 {
                // One that is set by hand stays as it is set.
                if out.views.first().is_some_and(|view| view.settings.auto_exposure) {
                    out.environment.exposure_bias -= under::darker(&out.shares, &environment);
                }
            }
            if let (Some(now), Some(eye)) = (weather_now, camera) {
                out.bolt = flash::look(now, interpolation, self.soft_flashes, eye, &environment, &mut out.shares);
            }
            // Without anything to move, a wind that is somewhere else in every frame would only keep the renderer awake.
            let moves = self.swaying > 0 || !out.grass.is_empty() || self.flows.feels_wind();
            out.wind = if moves { wind } else { Wind::default() };
            self.windy = out.wind.blows() || clouds.cover > 0.0 || out.bolt.is_some();
        });
        self.views.truncate(world.views.len());
        self.texture_budget = world.views.iter().map(|view| view.settings.texture_budget_bytes).max();
        self.link.tell_held(|| self.held());
        WorldFrame3D { world, since: taken, link: self.link.clone(), light: self.light.clone() }
    }

    /// What it holds in main memory, by kind.
    fn held(&self) -> Held {
        let slots = self.slots.iter().flatten().count() as u64 * size_of::<Slot>() as u64;
        let entities = room(&self.instances) + room(&self.slots) + slots + room(&self.has) + room(&self.sights) + room(&self.heads);
        vec![
            ("shapes, lights and materials of the scene", entities + room(&self.lights) + room(&self.light_ids) + room(&self.dirty)),
            ("the same in transfer to the renderer", self.ring.held()),
            ("textures in transfer", self.textures.held()),
        ]
    }

    /// The wind of this frame. A world that ticks has worked it out, and one that doesn't has the wind that its weather would
    /// have after a while.
    fn wind_of_frame(&mut self, world: &World, interpolation: f32, cut: bool) -> Wind {
        if let Some(now) = world.resources.get::<WeatherNow>() {
            return now.in_frame(interpolation);
        }
        let wind = self.weather.as_ref().map(|weather| *WeatherNow::settled(weather, self.time).blowing()).unwrap_or_default();
        let [asked, blowing] = &mut self.wind;
        // A frame of the same moment has the same wind, also while that is still turning.
        if cut {
            *blowing = wind;
        } else if wind != *asked {
            *blowing = wind.after(blowing);
        }
        *asked = wind;
        *blowing
    }

    /// The weather of this frame, as [`wind_of_frame`](Self::wind_of_frame) has its wind.
    fn sky_of_frame(&self, world: &World) -> Option<Outside> {
        let now = world.resources.get::<WeatherNow>().map(WeatherNow::outside);
        now.or_else(|| self.weather.as_ref().map(|weather| WeatherNow::settled(weather, self.time).outside()))
    }

    /// The clouds of this frame, in the same way.
    fn clouds_of_frame(&self, world: &World, interpolation: f32) -> Clouds {
        let now = world.resources.get::<WeatherNow>().map(|now| now.clouds(interpolation));
        let settled = || self.weather.as_ref().map(|weather| WeatherNow::settled(weather, self.time).clouds(1.0));
        now.or_else(settled).unwrap_or_default()
    }

    /// Rain and snow around the camera.
    fn rain_falls(&mut self, world: &World, wind: &Wind, camera: Option<Vec3>, cut: bool, roofs: Option<Arc<crate::render3d::particles::Floor>>) {
        let Some(now) = self.sky_of_frame(world) else {
            self.rain = Default::default();
            return;
        };
        let Some(eye) = camera else { return };
        let wind = if now.rain + now.snow > 0.0 { wind.gusts().air_at(eye) } else { wind.speed() };
        let sky = rain::Sky { rain: now.rain, snow: now.snow, wind, eye, time: self.time, cut, roofs };
        self.rain.fall(&sky, &mut self.flows.out);
        // Drops land too, and in an editor that is what makes the ground known.
        self.flows.lands |= now.rain + now.snow > 0.0;
    }

    /// Rain, snow and what they leave behind. `None` if the scene has no weather.
    fn weather_of_frame(&mut self, world: &World, camera: Option<Vec3>) -> Option<Weather3D> {
        let now = world.resources.get::<WeatherNow>().map(WeatherNow::outside);
        let Outside { rain, snow, wetness, puddles, snow_depth, clouds, seconds, .. } =
            now.or_else(|| self.weather.as_ref().map(|weather| WeatherNow::settled(weather, self.time).outside()))?;
        // Nobody sees a roof before something comes down.
        let falls = rain + snow + wetness + puddles + snow_depth > 0.0;
        let cover = camera.filter(|_| falls).and_then(|eye| self.roofs.around(world, eye));
        Some(Weather3D { rain, snow, wetness, puddles, snow_depth, clouds, seconds, cover })
    }

    /// Which materials the grass stands on, by their places in this frame.
    fn find_earths(&mut self, world: &World) {
        let mut all = std::mem::take(&mut self.earths);
        all.resize_with(self.grass.len(), || Arc::new([]));
        if let Some(grown) = world.resources.get::<Plants3D>() {
            for ((field, _), earths) in self.grass.iter().zip(&mut all) {
                // Somebody who has set how much of the colour the blades take gets it everywhere.
                let is_set = world.get::<PlantField3D>(field.owner).is_some_and(|own| own.ground_color != PlantField3D::default().ground_color);
                let found = grown.stands_on(field.owner).iter().map(|(ground, part)| {
                    let earth = self.earth(world, *ground, *part);
                    if is_set { Earth { gives: gives::ANY_COLOR, ..earth } } else { earth }
                });
                if !found.clone().eq(earths.iter().copied()) {
                    *earths = found.collect();
                }
            }
        }
        self.earths = all;
    }

    /// The material of an entity's ground. One that has only the collider may have a child that is seen.
    fn earth(&self, world: &World, ground: EntityId, part: u8) -> Earth {
        let of = |id: EntityId| {
            // The plants of a field may stand on the entity that has the ground, and are none.
            let mut at = *self.heads.get(id.index())?;
            let slot = loop {
                let slot = self.slots.get(at as usize)?.as_deref()?;
                if slot.crop.is_none() {
                    break slot;
                }
                at = slot.next;
            };
            let run = slot.materials.filter(|_| slot.component.owner == id)?;
            let material = self.materials.earth(run, part)?;
            let gives = if self.materials.is_real_ground(run, material) { gives::COLOR } else { gives::NOTHING };
            Some(Earth { material, tint: slot.look.0, gives })
        };
        let children = || world.entity(ground)?.children().iter().find_map(|child| of(*child));
        of(ground).or_else(children).unwrap_or(Earth { material: u32::MAX, tint: 0, gives: gives::NOTHING })
    }

    /// The entity a pick hit, unless it is gone.
    pub fn entity_at(&self, pick: &Pick3D) -> Option<EntityId> {
        let owner = self.trunk(pick.instance)?.component.owner;
        (owner.index() as u32 == pick.entity).then_some(owner)
    }

    /// The lowest and highest corner of everything an entity itself shows, in the world, where the last frame had
    /// it. `None` while nothing of it is ready.
    pub fn bounds(&self, id: EntityId) -> Option<(Vec3, Vec3)> {
        let mut at = *self.heads.get(id.index())?;
        let mut sum: Option<(Vec3, Vec3)> = None;
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            if slot.component.owner != id {
                return None;
            }
            at = slot.next;
            let Some((low, high)) = box_of(slot, &self.meshes) else { continue };
            sum = Some(sum.map_or((low, high), |sum| (sum.0.min(low), sum.1.max(high))));
        }
        sum
    }

    /// Tells every texture how many texels it needs for the pictures of these views. What is hidden or behind the camera
    /// counts too, so that nothing has to come when the camera turns, but what is before it is loaded first.
    fn look_at_textures(&mut self, views: &[ViewRequest3D], own: Option<Camera>, cut: bool) {
        if views.is_empty() {
            self.looks = (0, 0);
            self.uses.look_away();
            self.textures.look_away();
            self.seen_anew.clear();
            return;
        }
        let (look, start) = self.looks;
        let looks = looks_for(self.sights.len());
        let end = self.sights.len() * (look + 1).min(looks) / looks;
        for (request, last) in views.iter().zip(self.views.iter().map(Some).chain(std::iter::repeat(None))) {
            let Some(camera) = request.camera.or(own) else { continue };
            let soon = last.filter(|_| !cut).map_or(camera.position, |last| ahead(last.camera.position, camera.position));
            let height = request.extent[1] as f32 * request.settings.render_scale;
            // Pixels that a metre has, which in perspective is one that is a metre away.
            let (pixels, near) = match camera.projection {
                Projection3D::Perspective { fov } => (height * 0.5 / (fov.to_radians() * 0.5).tan(), Some(camera.near)),
                Projection3D::Orthographic { height: metres } => (height / metres, None),
            };
            let forward = camera.rotation * Vec3::NEG_Z;
            let farthest = forward.cmpge(Vec3::ZERO);
            // One that is new may be in a part that was looked at already, and what nobody has seen is made small.
            let anew = self.seen_anew.iter().filter_map(|at| self.sights[*at as usize].as_ref());
            for sight in self.sights[start.min(end)..end].iter().flatten().chain(anew).chain(&self.overgrown.sights) {
                let away = near.map_or(1.0, |near| {
                    let from = |eye: Vec3| eye.clamp(sight.low, sight.high).distance(eye);
                    from(camera.position).min(from(soon)).max(near)
                });
                let corner = Vec3::select(farthest, sight.high, sight.low);
                let is_before = forward.dot(corner - camera.position) > 0.0;
                self.uses.see(sight.textures, sight.scale * pixels / away, is_before);
            }
        }
        self.seen_anew.clear();
        self.looks = (look + 1, end);
        if self.looks.0 >= looks {
            self.looks = (0, 0);
            self.uses.tell(&mut self.textures);
            self.textures.settle();
        }
    }

    /// Lets this frame visit everybody whose mesh or textures are other ones than in the last. `known` are the versions
    /// it had.
    fn visit_users_of_what_is_new(&mut self, known: (u32, u32)) {
        if known == self.known {
            return;
        }
        // A texture in another size is nobody's concern here.
        if !self.uses.compare(&self.textures, known.1) && known.0 == self.known.0 {
            return;
        }
        for (at, has) in self.has.iter().enumerate() {
            let is_new = has.mesh.is_some_and(|(mesh, version)| self.meshes.get(mesh).0 != version)
                || has.textures.is_some_and(|set| self.uses.is_new(set));
            if !is_new && !has.plant {
                continue;
            }
            if let Some(slot) = &self.slots[at]
                && (is_new || slot.plant.as_ref().is_some_and(|plant| plant.is_behind(&self.meshes, &self.uses)))
            {
                self.visits.now(slot.component.owner);
            }
        }
    }

    /// Visits those of `ids` that have no place in the list of instances yet, in an order that gives neighbours places next to each
    /// other. If there are only a few nothing happens, and they are visited with the others.
    fn visit_new_by_place(&mut self, walk: &Walk<'_>, ids: impl Iterator<Item = EntityId>) {
        if !horizon_render3d::trial::BY_PLACE.on() {
            return;
        }
        let new: Vec<(Vec3, EntityId)> = ids
            .filter(|id| self.heads.get(id.index()).is_none_or(|head| *head == NONE))
            .filter_map(|id| {
                let shown = [TypeId::of::<Mesh3D>(), TypeId::of::<PrototypeBlock3D>()];
                walk.world.entity(id)?.component_infos().find(|info| shown.contains(&info.type_id))?;
                Some((walk.matrix(id)?.translation, id))
            })
            .collect();
        if new.len() < places::MANY {
            return;
        }
        // The last one is taken first.
        self.free.sort_unstable_by(|a, b| b.cmp(a));
        for id in places::by_place(&new) {
            if let Some(entity) = walk.world.entity(id) {
                self.visit(walk, id, entity);
            }
        }
    }

    /// Brings everything that is drawn of an entity up to date.
    fn visit(&mut self, walk: &Walk<'_>, id: EntityId, entity: &Entity) {
        if !self.visits.is_first(id.index(), self.walks) {
            return;
        }
        // Found once an entity, and only if it has something to show.
        let mut place = None;
        let mut place = || *place.get_or_insert_with(|| (is_shown(walk.world, id), walk.matrix(id)));
        // Whoever is in pieces isn't there whole.
        let broken = self.break_up(walk, id, entity, &mut place);
        let (mut drawn, mut listed, mut has_ground) = (broken, false, false);
        let (mut figure, mut has_clothes) = (None, false);
        for info in entity.component_infos() {
            let kind = info.type_id;
            if kind == TypeId::of::<Mesh3D>() {
                let (Some(mesh), (shown, Some(matrix))) = (walk.world.component::<Mesh3D>(info.id), place())
                else {
                    continue;
                };
                let at = self.slot(info.id, |shape| matches!(shape, Shape::Mesh(old) if old == mesh), || {
                    Shape::Mesh(mesh.clone())
                });
                let shown = shown && info.enabled && mesh.visible && !broken;
                self.instance_with_cut_draft(walk, entity, info.id, at, matrix, shown);
                figure = figure.or(Some((mesh, matrix, shown)));
                drawn = true;
            } else if kind == TypeId::of::<PlantKind3D>() {
                let (Some(plant), (shown, Some(_))) = (walk.world.component::<PlantKind3D>(info.id), place()) else {
                    continue;
                };
                let mesh = plant.mesh();
                let at = self.slot(info.id, |shape| matches!(shape, Shape::Mesh(old) if *old == mesh), || Shape::Mesh(mesh.clone()));
                self.sow(at);
                self.instance(walk, entity, at, Affine3::IDENTITY, shown && info.enabled);
                drawn = true;
            } else if kind == TypeId::of::<Growth3D>() {
                let (Some(growth), (shown, Some(_))) = (walk.world.component::<Growth3D>(info.id), place()) else {
                    continue;
                };
                for number in 0..growth.plants.len() {
                    let Some(mesh) = growth.plant(number).map(|plant| plant.mesh()) else { continue };
                    let is = |shape: &Shape| matches!(shape, Shape::Mesh(old) if *old == mesh);
                    let at = self.numbered_slot(info.id, number as u32, is, || Shape::Mesh(mesh.clone()));
                    self.sow(at);
                    self.instance(walk, entity, at, Affine3::IDENTITY, shown && info.enabled && !broken);
                    drawn = true;
                }
            } else if kind == TypeId::of::<PrototypeBlock3D>() {
                if crate::components3d::cut_replaces_block(entity) {
                    continue;
                }
                let (Some(block), (shown, Some(matrix))) = (walk.world.component::<PrototypeBlock3D>(info.id), place())
                else {
                    continue;
                };
                let plain = || Shape::Block(block.clone());
                let at = match role(walk.world, entity, info.id, block) {
                    // What is switched off keeps its mesh.
                    _ if !info.enabled => self.slot(info.id, |_| true, plain),
                    Role::Cut => self.cut_slot(walk.world, id, entity, info.id, block),
                    Role::Whole => {
                        self.slot(info.id, |shape| matches!(shape, Shape::Block(old) if old == block), plain)
                    }
                    Role::Part => continue,
                };
                self.instance_with_cut_draft(walk, entity, info.id, at, matrix, shown && info.enabled && !broken);
                drawn = true;
            } else if kind == TypeId::of::<crate::components3d::sections::MadeSection3D>() {
                if let Some(section) = walk.world.component::<crate::components3d::sections::MadeSection3D>(info.id)
                    && let (shown, Some(matrix)) = place()
                {
                    let at = self.made_slot(info.id, section);
                    self.instance(walk, entity, at, matrix, shown && info.enabled && !broken);
                    drawn = true;
                }
            } else if kind == TypeId::of::<Terrain3D>() {
                // Only the first counts, for physics and for its layers too.
                if let Some(look) = walk.world.component::<Terrain3D>(info.id).filter(|_| info.enabled && !has_ground).and_then(|ground| ground.look_for(entity))
                    && let (shown, Some(matrix)) = place()
                {
                    drawn |= self.terrain(walk, entity, info.id, look, (matrix, shown));
                }
                has_ground |= info.enabled;
            } else {
                has_clothes |= kind == TypeId::of::<Garment3D>();
                listed |= is_listed(kind);
            }
        }
        // They follow its pose, whichever component comes first.
        if let Some((mesh, matrix, shown)) = figure.filter(|_| has_clothes) {
            drawn |= self.dress(walk, entity, mesh, matrix, shown);
        }
        put(&mut self.visits.listed, id.index(), listed);
        if !walk.all {
            self.find_the_gone(id.index());
        }

        let is_group = !entity.children().is_empty();
        let passed = is_group.then(|| {
            let (shown, matrix) = place();
            Passed { matrix, shown, block: first(walk.world, entity).is_some() && !crate::components3d::cut_replaces_block(entity) }
        });
        if self.visits.pass_on(id.index(), passed) && !walk.all {
            entity.children().iter().for_each(|child| self.visits.now(*child));
        }
        if !walk.all
            && let Some(parent) = entity.parent()
            && self.is_in_block_of(walk.world, entity, parent)
        {
            self.visits.now(parent);
        }
        if (drawn || is_group) && walk.world.is_between_poses(id) {
            self.visits.next_time(id);
        }
    }

    /// Whether the mesh of a parent, or of one above it, may have to do with this child, or had in the last frame.
    fn is_in_block_of(&self, world: &World, entity: &Entity, parent: EntityId) -> bool {
        let Some(parent_entity) = world.entity(parent) else { return false };
        let Some((_, block)) = first(world, parent_entity) else { return false };
        let acts = |block: &PrototypeBlock3D| block.csg != BlockCsg3D::None;
        let is_cut = || {
            let mut at = self.heads.get(parent.index()).copied().unwrap_or(NONE);
            while let Some(Some(slot)) = self.slots.get(at as usize) {
                if matches!(slot.shape, Shape::Cut(_)) {
                    return true;
                }
                at = slot.next;
            }
            false
        };
        acts(block) || crate::components3d::cut_replaces_block(parent_entity) || first(world, entity).is_some_and(|(_, block)| acts(block)) || is_cut()
    }

    /// Lists what an entity has of lights, sounds and the like. That is done anew in every frame, in the order of the
    /// world, because the first of some of them counts.
    fn list<'w>(
        &mut self,
        walk: &Walk<'w>,
        id: EntityId,
        entity: &'w Entity,
        environment: &mut GpuEnvironment,
        look: &mut Option<&'w Environment3D>,
    ) {
        // Found once an entity, and only if it has something to show.
        let mut place = None;
        let mut place = || *place.get_or_insert_with(|| (is_shown(walk.world, id), walk.matrix(id)));
        for info in entity.component_infos() {
            let kind = info.type_id;
            if !info.enabled {
                continue;
            } else if kind == TypeId::of::<OmniLight3D>() {
                let (Some(light), (true, Some(matrix))) = (walk.world.component::<OmniLight3D>(info.id), place())
                else {
                    continue;
                };
                self.light_ids.push(number_of(info.id));
                self.lights.push(GpuLight {
                    position: matrix.translation.into(),
                    range: light.range,
                    color: rgb(light.color, light.intensity),
                    kind: LIGHT_OMNI,
                    direction: Vec3::NEG_Z.into(),
                    cos_outer: -1.0,
                    cos_inner: -1.0,
                    source_radius: light.source_radius,
                    shadow: if light.cast_shadows { LIGHT_CASTS_SHADOWS } else { 0 },
                    flags: 0,
                });
            } else if kind == TypeId::of::<SpotLight3D>() {
                let (Some(light), (true, Some(matrix))) = (walk.world.component::<SpotLight3D>(info.id), place())
                else {
                    continue;
                };
                // A script may have divided nothing by nothing.
                let number = |angle: f32| if angle.is_nan() { 0.0 } else { angle };
                let outer = number(light.outer_angle).clamp(0.1, 89.0);
                let inner = number(light.inner_angle).clamp(0.0, outer);
                self.light_ids.push(number_of(info.id));
                self.lights.push(GpuLight {
                    position: matrix.translation.into(),
                    range: light.range,
                    color: rgb(light.color, light.intensity),
                    kind: LIGHT_SPOT,
                    direction: forward(&matrix).into(),
                    cos_outer: outer.to_radians().cos(),
                    cos_inner: inner.to_radians().cos(),
                    source_radius: light.source_radius,
                    shadow: if light.cast_shadows { LIGHT_CASTS_SHADOWS } else { 0 },
                    flags: 0,
                });
            } else if kind == TypeId::of::<DirectionalLight3D>() {
                let (Some(sun), (true, Some(matrix))) = (walk.world.component::<DirectionalLight3D>(info.id), place())
                else {
                    continue;
                };
                // There is one sun, the first.
                if environment.sun_color == [0.0; 3] {
                    environment.sun_direction = forward(&matrix).into();
                    environment.sun_cos_radius = (sun.angular_size * 0.5).to_radians().cos();
                    environment.sun_color = rgb(sun.color, sun.illuminance);
                    // A game may turn it down to nothing at night, and nobody would see its shadows then.
                    let shines = environment.sun_color != [0.0; 3];
                    environment.flags |= if sun.cast_shadows && shines { SUN_SHADOWS } else { 0 };
                }
            } else if kind == TypeId::of::<ReflectionProbe3D>() {
                let (Some(probe), (true, Some(matrix))) = (walk.world.component::<ReflectionProbe3D>(info.id), place())
                else {
                    continue;
                };
                let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                self.probes.push(ReflectionProbe {
                    entity: id.index() as u32,
                    position,
                    rotation: rotation.normalize(),
                    half_extent: probe.size * scale.abs() * 0.5,
                    blend: probe.blend,
                    priority: probe.priority,
                    always: probe.refresh == ProbeRefresh3D::Always,
                });
            } else if kind == TypeId::of::<LightProbeVolume3D>() {
                let (Some(volume), (true, Some(matrix))) =
                    (walk.world.component::<LightProbeVolume3D>(info.id), place())
                else {
                    continue;
                };
                let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                let blend = volume.blend.max(0.0);
                self.light_probes.push(LightProbeVolume {
                    entity: id.index() as u32,
                    position,
                    rotation: rotation.normalize(),
                    // The renderer fades inside of the box, and a box that ends at the walls has to light them in full.
                    half_extent: (volume.size * scale).abs() * 0.5 + blend.max(REACH),
                    spacing: volume.spacing,
                    blend,
                    priority: volume.priority,
                });
            } else if kind == TypeId::of::<FogVolume3D>() {
                let (Some(fog), (true, Some(matrix))) = (walk.world.component::<FogVolume3D>(info.id), place()) else {
                    continue;
                };
                let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                self.fogs.push(crate::render3d::FogVolume3D {
                    shape: match fog.shape {
                        FogShape3D::Box => crate::render3d::FogShape3D::Box,
                        FogShape3D::Sphere => crate::render3d::FogShape3D::Sphere,
                    },
                    position,
                    rotation: rotation.normalize(),
                    size: (fog.size * scale).abs(),
                    density: fog.density,
                    color: rgb(fog.color, 1.0).into(),
                    edge_fade: fog.edge_fade,
                });
            } else if kind == TypeId::of::<Hair3D>() && walk.world.hierarchy_enabled(id) {
                self.hairs.listed.push(info.id);
            } else if kind == TypeId::of::<EnvironmentVolume3D>() && walk.world.hierarchy_enabled(id) {
                let presets = walk.world.resources.get::<EnvironmentPresets3D>();
                let volume = walk.world.component::<EnvironmentVolume3D>(info.id);
                if let (Some(volume), Some(matrix), Some(presets)) = (volume, place().1, presets) {
                    self.volumes.extend(VolumeNow::new(volume, entity, matrix, presets));
                }
            } else if kind == TypeId::of::<PlantField3D>() && walk.world.hierarchy_enabled(id) {
                // One for each entity, as it is kept by.
                if let Some(matrix) = place().1
                    && self.grass.last().is_none_or(|(last, _)| last.owner != id)
                {
                    self.grass.push((info.id, matrix.translation.into()));
                }
            } else if kind == TypeId::of::<ParticleEmitter3D>() {
                if let (true, Some(matrix)) = place() {
                    self.flows.listed.push((info.id, matrix));
                }
            } else if (kind == TypeId::of::<AudioSource3D>() || kind == TypeId::of::<AudioArea3D>())
                && walk.world.hierarchy_enabled(id)
            {
                if let Some(matrix) = place().1 {
                    self.sounds.push((info.id, matrix));
                }
            } else if kind == TypeId::of::<AudioListener3D>()
                && self.listener.is_none()
                && walk.world.component::<AudioListener3D>(info.id).is_some_and(|ears| ears.active)
                && walk.world.hierarchy_enabled(id)
            {
                self.listener = Some(id);
            } else if kind == TypeId::of::<Weather>() && self.weather.is_none() && walk.world.hierarchy_enabled(id) {
                self.weather = walk.world.component::<Weather>(info.id).cloned();
            } else if kind == TypeId::of::<Water3D>() || kind == TypeId::of::<River3D>() {
                // One for each entity.
                if self.waters.listed.last() != Some(&id) {
                    self.waters.listed.push(id);
                }
            } else if kind == TypeId::of::<CharacterBody3D>() && walk.world.hierarchy_enabled(id) {
                self.tracks.listed.push(id);
            } else if kind == TypeId::of::<Environment3D>()
                && look.is_none()
                && walk.world.hierarchy_enabled(id)
                && let Some(from) = walk.world.component::<Environment3D>(info.id)
            {
                *look = Some(from);
                *environment = GpuEnvironment {
                    sun_direction: environment.sun_direction,
                    sun_cos_radius: environment.sun_cos_radius,
                    sun_color: environment.sun_color,
                    flags: environment.flags | sky_flags(from),
                    ..environment_of(from)
                };
            }
        }
    }

    /// Supplies an editor-only cut mesh, without changing an entity or its collision shape.
    pub fn set_cut_draft(&mut self, draft: Option<(ComponentId, Arc<MadeMesh>)>) {
        let same = match (&self.cut_draft, &draft) {
            (Some((old, a)), Some((new, b))) => old == new && Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let before = std::mem::replace(&mut self.cut_draft, draft);
            for (id, _) in before.iter().chain(&self.cut_draft) {
                self.visits.next_time(id.owner);
            }
        }
    }

    fn instance_with_cut_draft(&mut self, walk: &Walk, entity: &Entity, id: ComponentId, at: usize, matrix: Affine3, shown: bool) {
        let mut shows_draft = false;
        if let Some((_, recipe)) = self.cut_draft.as_ref().filter(|(piece, _)| *piece == id) {
            let recipe = recipe.clone();
            let draft = self.cut_draft_slot(id, &recipe);
            self.instance(walk, entity, draft, matrix, shown);
            if let Some(mesh) = self.slots[draft].as_ref().and_then(|slot| slot.mesh) {
                shows_draft = self.meshes.get(mesh).1.is_some();
                if self.meshes.waits_for(mesh) {
                    self.visits.next_time(id.owner);
                }
            }
        }
        self.instance(walk, entity, at, matrix, shown && !shows_draft);
    }

    /// The slot of a block that others act on. Its mesh follows them one step after the other.
    fn cut_slot(
        &mut self,
        world: &World,
        id: EntityId,
        entity: &Entity,
        component: ComponentId,
        block: &PrototypeBlock3D,
    ) -> usize {
        let tree = || block_tree(world, id).unwrap_or_else(|| BlockTree::new(block.spec(), &block.material));
        let at = self.slot(component, |shape| matches!(shape, Shape::Cut(_)), || {
            Shape::Cut(Box::new(Cut { tree: tree(), calm: 0 }))
        });
        let Some(Slot { shape: Shape::Cut(cut), mesh: Some(mesh), .. }) = self.slots[at].as_deref_mut() else { return at };
        let mut waits = false;
        if !is_as_it_was(world, entity, block, &cut.tree) {
            let tree = tree();
            if self.meshes.recut(*mesh, MeshSource::Cut(tree.clone()), Keep::Passing) {
                **cut = Cut { tree, calm: CALM };
            } else {
                waits = true;
            }
        } else if cut.calm > 1 || (cut.calm == 1 && self.meshes.recut(*mesh, MeshSource::Cut(cut.tree.clone()), Keep::Final)) {
            cut.calm -= 1;
        }
        if waits || cut.calm > 0 {
            self.visits.next_time(id);
        }
        at
    }

    /// The slot of a component, made or changed so that it has the shape.
    fn slot(&mut self, id: ComponentId, is: impl Fn(&Shape) -> bool, shape: impl FnOnce() -> Shape) -> usize {
        self.numbered_slot(id, 0, is, shape)
    }

    /// The same for a component that has several.
    fn numbered_slot(&mut self, id: ComponentId, number: u32, is: impl Fn(&Shape) -> bool, shape: impl FnOnce() -> Shape) -> usize {
        let index = id.owner.index();
        if self.heads.len() <= index {
            self.heads.resize(index + 1, NONE);
        }
        let mut at = self.heads[index];
        while at != NONE {
            let Some(slot) = &mut self.slots[at as usize] else { break };
            if slot.component == id && slot.number == number {
                if !is(&slot.shape) {
                    let shape = shape();
                    // The new mesh first, so that one they share isn't given up in between.
                    let (mesh, scale) = mesh_of(&mut self.meshes, id, &shape);
                    if let Some(old) = slot.coming.take() {
                        self.meshes.release(old);
                    }
                    let same_model =
                        matches!((&slot.shape, &shape), (Shape::Mesh(old), Shape::Mesh(new)) if old.asset == new.asset);
                    let there = |mesh: MeshHandle| self.meshes.get(mesh).1.is_some();
                    if same_model && slot.mesh.is_some_and(there) && !mesh.is_some_and(there) {
                        slot.coming = mesh;
                    } else if let Some(old) = std::mem::replace(&mut slot.mesh, mesh) {
                        self.meshes.release(old);
                    }
                    (slot.look, slot.made_for) = (look_of(&shape), None);
                    (slot.shape, slot.scale, slot.version) = (shape, scale, 0);
                    if let Some(plant) = slot.plant.take() {
                        self.uproot(*plant);
                    }
                }
                return at as usize;
            }
            at = slot.next;
        }
        let shape = shape();
        let (mesh, scale) = mesh_of(&mut self.meshes, id, &shape);
        let at = self.new_slot(id, shape, mesh, scale);
        if let Some(slot) = &mut self.slots[at] {
            slot.number = number;
        }
        at
    }

    /// One more slot for a component, before its others.
    fn new_slot(&mut self, id: ComponentId, shape: Shape, mesh: Option<MeshHandle>, scale: Vec3) -> usize {
        let index = id.owner.index();
        if self.heads.len() <= index {
            self.heads.resize(index + 1, NONE);
        }
        let slot = Slot {
            component: id,
            number: 0,
            next: self.heads[index],
            seen: self.walks.wrapping_sub(1),
            look: look_of(&shape),
            made_for: None,
            shape,
            mesh,
            coming: None,
            version: 0,
            scale,
            overrides: vec![],
            files_version: 0,
            ground: None,
            dye: None,
            made_of: None,
            growth: 0,
            materials: None,
            textures: None,
            texture_version: 0,
            raster: 0,
            sways: false,
            glass: false,
            rides: false,
            crack: Default::default(),
            run: None,
            plant: None,
            crop: None,
        };
        let at = self.vacant();
        self.slots[at] = Some(Box::new(slot));
        self.heads[index] = at as u32;
        at
    }

    /// A place in the list of instances that nobody has.
    fn vacant(&mut self) -> usize {
        self.free.pop().map_or_else(|| self.another(), |at| at as usize)
    }

    /// One more place at the end of the list.
    fn another(&mut self) -> usize {
        self.slots.push(None);
        self.has.push(Has::default());
        self.sights.push(None);
        self.instances.push(GpuInstance::zeroed());
        self.dirty.resize(self.instances.len().div_ceil(64), 0);
        self.slots.len() - 1
    }

    /// Draws a slot with the mesh it waits for, once that is there.
    fn take_over(&mut self, at: usize) {
        let Some(slot) = &mut self.slots[at] else { return };
        let Some(next) = slot.coming else { return };
        if self.meshes.get(next).1.is_none() {
            self.visits.next_time(slot.component.owner);
            return;
        }
        slot.coming = None;
        if let Some(old) = slot.mesh.replace(next) {
            self.meshes.release(old);
        }
        (slot.version, slot.made_for) = (0, None);
        if let Some(plant) = slot.plant.take() {
            self.uproot(*plant);
        }
    }

    fn instance(&mut self, walk: &Walk, entity: &Entity, at: usize, matrix: Affine3, shown: bool) {
        self.take_over(at);
        let is_crop = self.slots[at].as_ref().is_some_and(|slot| slot.crop.is_some());
        if self.shares && !is_crop {
            self.grow(at);
        }
        let posed = self.pose(walk, entity, at);
        let Some(slot) = &mut self.slots[at] else { return };
        slot.seen = self.walks;
        let is_block = match &slot.shape {
            Shape::Block(_) | Shape::Cut(_) => true,
            // The largest part of a crate is still the crate, and its squares stay where they were.
            Shape::Pieces(pieces) => pieces.is_block(),
            Shape::Mesh(_) | Shape::Garment(_) | Shape::Terrain(_) | Shape::Made(_) => false,
        };
        let rides = std::mem::replace(&mut slot.rides, is_block && hangs_on_a_body(walk.world, entity));
        let (version, ready) = slot.mesh.map_or((NONE, None), |mesh| self.meshes.get(mesh));
        // What a field stands on may be beside it, and its materials aren't those of the plants.
        let building = match &slot.shape {
            Shape::Made(made) => matches!(made.recipe.as_ref(), MadeMesh::Building(_) | MadeMesh::Polygon { .. } | MadeMesh::BlockDraft(_)),
            Shape::Pieces(pieces) => matches!(pieces.of.of, Whole::Made(_)),
            _ => false,
        };
        let materials = if building {
            crate::components3d::cached_building_materials(walk.world, slot.component.owner)
        } else {
            &[]
        };
        let paints = || materials.iter().chain(entity.enabled_components::<Material3D>());
        let same = match &slot.shape {
            // The materials beside it are those of the figure.
            Shape::Garment(garment) => slot.overrides == garment.looks,
            _ => {
                is_crop
                    || slot.overrides.iter().eq(paints())
                        && GroundLook::is_of(slot.ground.as_deref(), entity)
                        && slot.dye == hair::dye_of(entity)
                        && slot.made_of == collider_made_of(entity)
            }
        };
        // The plants of a growth stand on it and have nothing on themselves.
        let growth = if is_crop || !matches!(slot.shape, Shape::Mesh(_)) { 0 } else { self.overgrown.number(slot.component.owner) };
        let overgrown = std::mem::replace(&mut slot.growth, growth) != growth;
        let since = std::mem::replace(&mut slot.texture_version, self.textures.version);
        let retouched = since != self.textures.version
            && slot.textures.is_some_and(|set| self.uses.changed_since(set, &self.textures, since));
        let files = walk.world.resources.get::<Materials3D>();
        let files_version = files.map_or(0, Materials3D::version);
        let rewritten = slot.files_version != files_version && slot.overrides.iter().any(|m| !(m.material.is_empty() && m.layer.material.is_empty()));
        slot.files_version = files_version;
        if slot.version != version || !same || retouched || rewritten || overgrown || rides != slot.rides {
            slot.version = version;
            slot.made_for = None;
            // Given back when the new materials have theirs, so that a texture in both stays where it is.
            let old_textures = slot.textures.take();
            if let Shape::Garment(garment) = &slot.shape {
                slot.overrides.clone_from(&garment.looks);
            } else if !same {
                slot.overrides.clear();
                slot.overrides.extend(paints().cloned());
                slot.ground = GroundLook::of(entity).map(Box::new);
                slot.dye = hair::dye_of(entity);
                slot.made_of = collider_made_of(entity);
                if slot.ground.is_some()
                    && let Some(fault) = Terrain3D::fault(entity)
                {
                    crate::core::log_warning!("{}: {fault}.", entity.name);
                }
                if let Some(plant) = &mut slot.plant {
                    // It has chosen its materials for this frame already.
                    plant.repaint();
                    self.visits.next_time(slot.component.owner);
                }
            }
            let old = slot.materials.take();
            if let Some(ready) = ready {
                let block = |name: &str| {
                    let mut material = match &slot.shape {
                        Shape::Block(block) => block_material(&block.material),
                        Shape::Cut(_) => block_material(name),
                        Shape::Pieces(pieces) if pieces.is_block() => block_material(name),
                        Shape::Mesh(_) | Shape::Garment(_) | Shape::Pieces(_) | Shape::Terrain(_) | Shape::Made(_) => return None,
                    };
                    material.flags |= if slot.rides { MATERIAL_OWN_GRID } else { 0 };
                    Some(material)
                };
                let count = (ready.mesh.header().material_slot_count as usize).max(1);
                // Of a model with several materials each says by its name what it is, and the collider speaks for the rest.
                // The faces of the cracks are no material that somebody has given it.
                let own_slots = count - usize::from(count > 1 && matches!(slot.shape, Shape::Pieces(_)) && ready.slots.last().is_some_and(|name| name == INTERIOR));
                let whole = match own_slots {
                    _ if matches!(slot.shape, Shape::Garment(_)) => Some(SurfaceType::Cloth),
                    1 => made_of_painted(walk.world, slot.component.owner, || None).known(),
                    _ => slot.made_of,
                };
                let dry = slot.crack.dry();
                let mut looks: Vec<_> = slot.overrides.iter().map(|from| Materials3D::resolved(files, from)).collect();
                if let Shape::Garment(garment) = &slot.shape {
                    garment.finish(&mut looks);
                }
                if building && entity.enabled_components::<crate::components3d::FloorPlan3D>().next().is_some() {
                    // The roof supplies metre-scaled rows along the eaves. A tile size still
                    // gives the repeat in metres, but the rows come from the mesh, not the axes.
                    if let Some(roof) = looks.iter_mut().rfind(|look| look.slot == "Roof").filter(|look| look.tile_size > 0.0) {
                        let roof = roof.to_mut();
                        roof.uv_scale = glam::Vec2::splat(roof.tile_size.recip());
                        roof.tile_size = 0.0;
                    }
                }
                let looks: Vec<&Material3D> = looks.iter().map(|look| &**look).collect();
                let run = self.materials.acquire((0..count).map(|i| {
                    let name = ready.slots.get(i).map_or("", String::as_str);
                    let metres = ready.texture_metres.get(i).copied().unwrap_or(f32::INFINITY);
                    let (mut i, mut name) = (i, name);
                    let dry = if matches!(slot.shape, Shape::Pieces(_)) && name == INTERIOR { dry } else { 0.0 };
                    if let Shape::Pieces(pieces) = &slot.shape
                        && name == INTERIOR
                        && !looks.iter().any(|m| m.slot == INTERIOR)
                    {
                        if let Some(from) = pieces.picture(name) {
                            // Water gets into the cracks as it does into the thing itself.
                            return dry_until(made(textured(&from, None, files, metres, &mut self.textures, &mut self.used), whole), dry);
                        }
                        // It looks like the thing itself.
                        (i, name) = (0, ready.slots.first().map_or("", String::as_str));
                    }
                    let named = |m: &&Material3D| if m.slot.is_empty() { i == 0 } else { m.slot == name };
                    let own = ready.materials.get(i).and_then(Option::as_ref);
                    let on = |look: &&Box<GroundLook>| if look.ground.slot.is_empty() { i == 0 } else { look.ground.slot == name };
                    let over = looks.iter().copied().rfind(named);
                    let by_name = || if own_slots > 1 { SurfaceType::of_name(name) } else { None };
                    let of = over.and_then(|from| from.surface.known()).filter(|_| own_slots > 1).or_else(by_name).or(whole);
                    let dressed = if let Some(look) = slot.ground.as_ref().filter(on) {
                        return ground(look, &mut self.textures, &mut self.used);
                    } else if let Some(from) = over {
                        textured(from, own.map(|own| (own, &*ready.textures)), files, metres, &mut self.textures, &mut self.used)
                    } else if let Some(block) = block(name) {
                        block.into()
                    } else if let Some(from) = own {
                        imported(from, &ready.textures, metres, &mut self.textures, &mut self.used)
                    } else {
                        GpuMaterial::default().into()
                    };
                    let mut dressed = made(dressed, of);
                    if let Some(from) = over {
                        dressed = soaking(dressed, from);
                    }
                    if let Some((color, is_painted)) = slot.dye.and_then(|dye| hair::dye_for(name, own, dye)) {
                        dressed = dyed(dressed, color, is_painted);
                    }
                    let growth = if growth != 0 && crate::components3d::takes_growth(name, own, over) { growth } else { 0 };
                    grown(dry_until(dressed, dry), growth)
                }));
                slot.materials = Some(run);
                slot.textures = self.uses.acquire(&mut self.used, &mut self.textures);
                let cooked = |slot: usize| is_masked(&ready.materials, slot);
                let own = |i: usize| ready.materials.get(i).and_then(Option::as_ref);
                let outlined = |i: usize| {
                    let name = ready.slots.get(i).map_or("", String::as_str);
                    let from = looks.iter().copied().rfind(|m| if m.slot.is_empty() { i == 0 } else { m.slot == name });
                    ready.outlined.get(i) == Some(&true) && keeps_holes(from, own(i))
                };
                let sways = ready.mesh.header().flags & CLUSTER_SWAYS != 0;
                let share = |i: usize| share_of(&ready.materials, i, sways);
                slot.raster = self.materials.raster_flags(run, cooked, outlined, share);
                slot.glass = self.materials.has_glass(run);
                slot.sways = sways;
            }
            if let Some(old) = old {
                self.materials.release(old);
            }
            if let Some(set) = old_textures {
                self.uses.release(set, &mut self.textures);
            }
        }
        let mesh = slot.mesh.map(|mesh| (mesh, version));
        self.has[at] = Has { mesh, textures: slot.textures, plant: slot.plant.is_some() };

        let old = &self.instances[at];
        // Most things stand still, and what stood still in the last frame too has nothing to upload.
        let settled = is_settled(old);
        if slot.made_for.replace((matrix, shown)) == Some((matrix, shown)) && settled && !posed.changed {
            if posed.moving {
                self.visits.next_time(slot.component.owner);
            }
            return;
        }
        let mut now = GpuInstance::zeroed();
        if let (Some(mesh), Some(run), true) = (slot.mesh, slot.materials, shown) {
            let cast_shadows = slot.shape.model().map_or(CastShadows3D::On, |mesh| mesh.cast_shadows);
            let (tint, finer, coarser) = slot.look;
            let matrix = Affine3 {
                matrix3: matrix.matrix3 * glam::Mat3::from_diagonal(slot.scale),
                translation: matrix.translation,
            };
            let rows = matrix.matrix3.transpose();
            let t = matrix.translation;
            now.world = [rows.x_axis.extend(t.x), rows.y_axis.extend(t.y), rows.z_axis.extend(t.z)].map(Into::into);
            now.max_scale = largest_scale(&matrix) * finer;
            now.pose = posed.start;
            now.mesh = mesh.0;
            now.material_base = self.materials.base(run);
            now.entity = slot.component.owner.index() as u32;
            now.tint = tint;
            let visibility = match cast_shadows {
                CastShadows3D::On => INSTANCE_VISIBLE,
                CastShadows3D::Off => INSTANCE_VISIBLE | INSTANCE_NO_SHADOW,
                CastShadows3D::Only => INSTANCE_SHADOW_ONLY,
            };
            now.flags = visibility | coarser | drawn_as(slot.raster, slot.glass, &matrix);
            now.user = if self.marked.contains(&slot.component.owner) { MARKED } else { 0 };
            if matches!(slot.shape, Shape::Pieces(_)) {
                now.user |= crate::render3d::nanite::gpu::INSTANCE_DEBRIS;
            }
            // What was on the screen last, not where the last tick had it. An instance that wasn't on it, or
            // that had another mesh, has not moved.
            let was = old.flags & (INSTANCE_VISIBLE | INSTANCE_SHADOW_ONLY) != 0 && old.mesh == now.mesh && !walk.fresh;
            if slot.sways && !slot.glass {
                // It keeps its phase when it moves, or it would jump to another moment of its swaying.
                let phase = if was { old.flags >> INSTANCE_PHASE_SHIFT & 63 } else { phase(t.into()) };
                now.flags |= INSTANCE_SWAYS | phase << INSTANCE_PHASE_SHIFT | turn(&matrix) << INSTANCE_TURN_SHIFT;
                if matches!(&slot.shape, Shape::Mesh(mesh) if mesh.wind == WindKind3D::Tree) {
                    now.flags |= INSTANCE_SLOW;
                }
            }
            now.prev_world = match (was, walk.drawn) {
                (false, _) => now.world,
                (true, true) => old.world,
                (true, false) => old.prev_world,
            };
        }
        if let Some(crop) = &mut slot.crop {
            crop.is_new(now);
            self.sights[at] = None;
            return;
        }
        if !is_settled(&now) || posed.moving {
            // The next frame has to say that it hasn't moved since this one.
            self.visits.next_time(slot.component.owner);
        }
        let sight = sight_of(slot, &self.meshes);
        if sight.is_some() {
            self.seen_anew.push(at as u32);
        }
        self.sights[at] = sight;
        self.place_parts(at, &mut now);
        self.write(at, now);
        if posed.changed {
            // Whoever looks for what has moved looks at the instance and not at its bones.
            self.dirty[at / 64] |= 1 << (at % 64);
        }
    }

    fn write(&mut self, at: usize, now: GpuInstance) {
        let old = &mut self.instances[at];
        if bytemuck::bytes_of(old) != bytemuck::bytes_of(&now) {
            self.differs |= GpuInstance { user: now.user, ..*old } != now;
            self.swaying -= usize::from(old.flags & INSTANCE_SWAYS != 0);
            self.swaying += usize::from(now.flags & INSTANCE_SWAYS != 0);
            *old = now;
            self.dirty[at / 64] |= 1 << (at % 64);
        }
    }

    /// Places of a slot of the world that the walk didn't come by belong to components that are gone.
    fn find_the_gone(&mut self, slot: usize) {
        let mut at = self.heads.get(slot).copied().unwrap_or(NONE);
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            if slot.seen != self.walks {
                self.gone.push(at);
            }
            at = slot.next;
        }
    }

    /// Others get the places from the next frame on, so that nobody inherits a pose, and what the gone had is given back
    /// after everybody has taken theirs, so that a mesh that goes from one to the other stays.
    fn remove_the_gone(&mut self) {
        while let Some(at) = self.gone.pop() {
            let at = at as usize;
            let Some(slot) = self.slots[at].take().map(|slot| *slot) else { continue };
            (self.has[at], self.sights[at]) = (Has::default(), None);
            let index = slot.component.owner.index();
            if self.heads[index] == at as u32 {
                self.heads[index] = slot.next;
            } else {
                let mut before = self.heads[index];
                while let Some(Some(other)) = self.slots.get_mut(before as usize) {
                    if other.next == at as u32 {
                        other.next = slot.next;
                        break;
                    }
                    before = other.next;
                }
            }
            for mesh in [slot.mesh, slot.coming].into_iter().flatten() {
                self.meshes.release(mesh);
            }
            if let Shape::Terrain(piece) = slot.shape {
                self.terrains.forget(slot.component, piece);
            }
            if let Some(run) = slot.materials {
                self.materials.release(run);
            }
            if let Some(set) = slot.textures {
                self.uses.release(set, &mut self.textures);
            }
            if let Some(plant) = slot.plant {
                self.uproot(*plant);
            }
            if let Some(crop) = slot.crop {
                self.reap(at, *crop);
            }
            if let Some(run) = slot.run {
                self.drop_run(run);
            }
            self.write(at, GpuInstance::zeroed());
            self.free.push(at as u32);
        }
    }
}

/// Whether physics or a script moves this entity or one above it.
fn hangs_on_a_body(world: &World, entity: &Entity) -> bool {
    let is_moved = |entity: &Entity| {
        entity.components::<RigidBody3D>().next().is_some() || entity.components::<CharacterBody3D>().next().is_some()
    };
    let mut at = Some(entity);
    while let Some(entity) = at {
        if is_moved(entity) {
            return true;
        }
        at = entity.parent().and_then(|parent| world.entity(parent));
    }
    false
}

/// Whether it stood still in the last frame too.
fn is_settled(instance: &GpuInstance) -> bool {
    instance.world == instance.prev_world
}

fn sight_of(slot: &Slot, meshes: &MeshTable) -> Option<Sight> {
    let textures = slot.textures?;
    let ((low, high), (matrix, _)) = (box_of(slot, meshes)?, slot.made_for?);
    let scale = (matrix.matrix3 * glam::Mat3::from_diagonal(slot.scale)).to_cols_array_2d();
    let scale = scale.map(|axis| Vec3::from(axis).length_squared()).into_iter().fold(0.0, f32::max).sqrt();
    Some(Sight { low, high, scale, textures })
}

/// The lowest and highest corner of what a slot shows, in the world. `None` while it shows nothing.
fn box_of(slot: &Slot, meshes: &MeshTable) -> Option<(Vec3, Vec3)> {
    // Plants stand all over their field.
    if slot.crop.is_some() {
        return None;
    }
    let (matrix, true) = slot.made_for? else { return None };
    let header = meshes.get(slot.mesh?).1?.mesh.header();
    let (low, high) = match &slot.run {
        Some(run) => run.room,
        None => (Vec3::from(header.bounds_min) * slot.scale, Vec3::from(header.bounds_max) * slot.scale),
    };
    let centre = matrix.transform_point3((low + high) * 0.5);
    let half = (high - low).abs() * 0.5;
    let half = matrix.matrix3.x_axis.abs() * half.x
        + matrix.matrix3.y_axis.abs() * half.y
        + matrix.matrix3.z_axis.abs() * half.z;
    Some((centre - half, centre + half))
}

struct Walk<'w> {
    world: &'w World,
    views: &'w [ViewRequest3D],
    camera: Option<Camera>,
    alpha: f32,
    /// Nothing has a last pose.
    fresh: bool,
    /// The last extracted frame is, or will be, on the screen.
    drawn: bool,
    /// It comes by every entity.
    all: bool,
}

impl Walk<'_> {
    fn matrix(&self, id: EntityId) -> Option<Affine3> {
        self.world.interpolated_matrix(id, self.alpha)
    }
}

/// The first enabled component of a type.
pub(super) fn component<'w, T: Component>(world: &'w World, entity: &Entity) -> Option<(ComponentId, &'w T)> {
    let kind = std::any::TypeId::of::<T>();
    let info = entity.component_infos().find(|info| info.enabled && info.type_id == kind)?;
    Some((info.id, world.component::<T>(info.id)?))
}

fn is_shown(world: &World, id: EntityId) -> bool {
    let mut next = Some(id);
    while let Some(entity) = next.and_then(|id| world.entity(id)) {
        if !entity.enabled || !entity.visible {
            return false;
        }
        next = entity.parent();
    }
    true
}

fn mesh_of(meshes: &mut MeshTable, id: ComponentId, shape: &Shape) -> (Option<MeshHandle>, Vec3) {
    match shape {
        Shape::Mesh(mesh) => (meshes.file(&mesh.asset, mesh.plant()), Vec3::ONE),
        Shape::Garment(garment) => (meshes.file(&garment.mesh.asset, None), Vec3::ONE),
        Shape::Block(block) => meshes.block(&block.spec()).map_or((None, Vec3::ONE), |(mesh, scale)| (Some(mesh), scale)),
        Shape::Cut(cut) => (meshes.cut(id, &cut.tree), Vec3::ONE),
        Shape::Pieces(pieces) => (meshes.pieces(&pieces.of), Vec3::ONE),
        // Made with the heights at hand, see `Extractor3D::terrain`.
        Shape::Terrain(_) => (None, Vec3::ONE),
        Shape::Made(made) => (meshes.made(id, &made.recipe), Vec3::ONE),
    }
}

/// See `Slot::look`.
fn look_of(shape: &Shape) -> (u32, f32, u32) {
    match shape.model() {
        // A larger scale asks for finer levels. A smaller one than the real one would also shrink the spheres
        // of the LOD test, and then a cut could have holes, so a coarser mesh says so in its flags.
        Some(mesh) => {
            let finer = (-mesh.lod_bias.clamp(-8.0, 0.0)).exp2();
            (tint_of(mesh.tint), finer, coarser_flags(mesh.lod_bias.clamp(0.0, 8.0).exp2()))
        }
        None => (0, 1.0, 0),
    }
}

/// Merges the set bits into ranges, over holes of up to `gap` instances.
fn ranges(dirty: &[u64], gap: u32, into: &mut Vec<std::ops::Range<u32>>) {
    into.clear();
    for (word, bits) in dirty.iter().enumerate() {
        let mut bits = *bits;
        while bits != 0 {
            let first = bits.trailing_zeros();
            let length = (bits >> first).trailing_ones();
            bits &= if first + length == 64 { 0 } else { u64::MAX << (first + length) };
            let start = word as u32 * 64 + first;
            match into.last_mut() {
                Some(last) if start - last.end <= gap => last.end = start + length,
                _ => into.push(start..start + length),
            }
        }
    }
}

/// At least as large as anything the matrix stretches, and exact when it only scales and turns.
fn largest_scale(matrix: &Affine3) -> f32 {
    let m = matrix.matrix3;
    let squares = m.transpose() * m;
    let row = |v: Vec3| v.abs().element_sum();
    row(squares.x_axis).max(row(squares.y_axis)).max(row(squares.z_axis)).sqrt()
}

fn forward(matrix: &Affine3) -> Vec3 {
    (-matrix.matrix3.z_axis).normalize_or(Vec3::NEG_Z)
}

fn rgb(color: Color, strength: f32) -> [f32; 3] {
    let c = color.linear();
    [c.r, c.g, c.b].map(|v| v * strength)
}

fn packed(color: Color) -> u32 {
    let c = color.linear().clamped();
    u32::from_le_bytes([c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8))
}

/// 0 stands for no tint.
fn tint_of(color: Color) -> u32 {
    match packed(color) {
        u32::MAX => 0,
        // Black that can't be seen through anyway would look like none.
        0 => 1 << 24,
        tint => tint,
    }
}

/// Whether the clusters of a slot were cooked for the rasteriser for alpha-tested and two-sided materials.
fn is_masked(materials: &[Option<ImportedMaterial>], slot: usize) -> bool {
    materials.get(slot).and_then(Option::as_ref).is_some_and(|m| m.two_sided || m.alpha_cutout > 0.0)
}

/// The part of a model's surface that a slot has, or 1 where nobody knows. All of a plant counts as leaves.
fn share_of(materials: &[Option<ImportedMaterial>], slot: usize, sways: bool) -> f32 {
    if sways { 1.0 } else { materials.get(slot).and_then(Option::as_ref).map_or(1.0, |own| own.share) }
}

/// The bits of `GpuInstance::flags` that say how something is drawn, from those of [`raster_flags`] and where it stands.
fn drawn_as(raster: u32, glass: bool, matrix: &Affine3) -> u32 {
    let mut flags = raster;
    if matrix.matrix3.determinant() < 0.0 {
        flags |= INSTANCE_MIRRORED;
    }
    if glass {
        // Glass goes the masked way, which the compute rasteriser doesn't have.
        flags &= !INSTANCE_NO_HOLES;
        flags |= INSTANCE_GLASS | INSTANCE_FORCE_MASKED;
    }
    flags
}

/// A model at a place as a scene draws it, for programs that measure or show one without a scene. `materials` are those of its slots, see
/// [`material_of`](super::material_of). The number of the mesh and the place of the materials are left to the caller.
pub fn instance_of(model: &ReadyMesh3D, materials: &[GpuMaterial], wind: WindKind3D, place: glam::Affine3A) -> GpuInstance {
    let place = Affine3::from(place);
    let rows = place.matrix3.transpose();
    let t = place.translation;
    let world = [rows.x_axis.extend(t.x), rows.y_axis.extend(t.y), rows.z_axis.extend(t.z)].map(Into::into);
    let sways = model.mesh.header().flags & CLUSTER_SWAYS != 0;
    let raster = raster_flags(
        materials.iter(),
        |slot| is_masked(&model.materials, slot),
        |slot| model.outlined.get(slot) == Some(&true),
        |slot| share_of(&model.materials, slot, sways),
    );
    let glass = materials.iter().any(|material| material.shader_class == CLASS_GLASS);
    let (tint, finer, coarser) = look_of(&Shape::Mesh(Mesh3D::default()));
    let mut flags = INSTANCE_VISIBLE | coarser | drawn_as(raster, glass, &place);
    if sways && !glass {
        flags |= INSTANCE_SWAYS | phase(t.into()) << INSTANCE_PHASE_SHIFT | turn(&place) << INSTANCE_TURN_SHIFT;
        flags |= if wind == WindKind3D::Tree { INSTANCE_SLOW } else { 0 };
    }
    GpuInstance { world, prev_world: world, max_scale: largest_scale(&place) * finer, tint, flags, ..Zeroable::zeroed() }
}

/// Where the x axis of an instance points to on the ground, in 64ths of a turn.
fn turn(matrix: &Affine3) -> u32 {
    let axis = matrix.matrix3.x_axis;
    (axis.z.atan2(axis.x) / std::f32::consts::TAU * 64.0).round() as i32 as u32 & 63
}

/// Puts the sun or the moon of a time of day into the sky, in place of the scene's own sun.
fn shine(hours: f32, look: &Environment3D, environment: &mut GpuEnvironment) {
    let lamp = day::lamp(hours, &look.sky);
    environment.sun_direction = (-lamp.to).into();
    environment.sun_cos_radius = (lamp.size * 0.5).to_radians().cos();
    environment.sun_color = lamp.light;
    environment.stars = day::stars(hours).into();
    environment.flags &= !SUN_SHADOWS;
    environment.flags |= if lamp.light == [0.0; 3] { 0 } else { SUN_SHADOWS };
    environment.flags |= if lamp.is_moon { SUN_IS_MOON } else { 0 };
}

fn sky_flags(from: &Environment3D) -> u32 {
    match from.sky.mode {
        Sky3D::None => SKY_NONE,
        Sky3D::Atmosphere => SKY_ATMOSPHERE,
        Sky3D::Color => SKY_COLOR | (packed(from.sky.color) & 0xff_ffff) << SKY_COLOR_SHIFT,
    }
}

fn environment_of(from: &Environment3D) -> GpuEnvironment {
    GpuEnvironment {
        sky_intensity: from.sky.intensity,
        // The renderer counts in the radiance that comes from each direction.
        ambient: rgb(from.gi.ambient_color, from.gi.ambient_intensity / std::f32::consts::PI),
        gi_intensity: from.gi.intensity,
        fog_color: rgb(from.fog.color, 1.0),
        fog_density: from.fog.density,
        fog_height: from.fog.height,
        fog_falloff: from.fog.falloff,
        fog_anisotropy: from.fog.anisotropy,
        exposure_bias: from.exposure.bias,
        // The settings of the view have the last word, see `settings_of`.
        gi_mode: GI_PROBES,
        tone_map: match from.grading.tonemap {
            ToneMap3D::None => TONE_NONE,
            ToneMap3D::Aces => TONE_ACES,
            ToneMap3D::Agx => TONE_AGX,
            ToneMap3D::Reinhard => TONE_REINHARD,
        },
        ..Default::default()
    }
}

/// What a volume can change of what the renderer has around a scene.
fn with_fog_of(inside: &GpuEnvironment, scene: GpuEnvironment) -> GpuEnvironment {
    GpuEnvironment {
        fog_color: inside.fog_color,
        fog_density: inside.fog_density,
        fog_height: inside.fog_height,
        fog_falloff: inside.fog_falloff,
        fog_anisotropy: inside.fog_anisotropy,
        exposure_bias: inside.exposure_bias,
        tone_map: inside.tone_map,
        ..scene
    }
}

/// The one place that says how a view is drawn, for the running game, the published one and an editor alike. Each goes
/// before the ones in front of it: what the host has, the quality for the card, the scene's quality and its single values,
/// the quality a player or a script chose, their single values, and what an editor tries out.
fn settings_of(request: &ViewRequest3D, look: Option<&Environment3D>) -> Settings3D {
    settings_for(request, look, false)
}

fn quality_of(request: &ViewRequest3D, look: Option<&Environment3D>) -> Option<Quality3D> {
    let scene = look.map_or(Quality3D::Auto, |look| look.quality);
    [request.quality, scene, request.for_card].into_iter().find(|quality| *quality != Quality3D::Auto)
}

fn settings_for(request: &ViewRequest3D, look: Option<&Environment3D>, streaming: bool) -> Settings3D {
    let mut settings = request.settings.clone();
    let chosen = quality_of(request, look);
    chosen.unwrap_or_default().apply(&mut settings);
    if streaming {
        crate::render3d::vegetation::Vegetation::for_foliage(settings.foliage).apply(&mut settings);
    }
    // Without a quality the host has said itself how much it is.
    if chosen.is_some() {
        settings.geometry_heap_bytes = settings.geometry_heap_bytes.max(request.mesh_room);
    }
    if let Some(look) = look {
        apply_look(look, request.quality, &mut settings);
    }
    request.by_hand.apply(&mut settings);
    settings.foliage *= look.map_or(1.0, |look| look.foliage_amount.max(0.0));
    if let Some(Detail3D { threshold_px, triangle_budget, lod_distance }) = request.detail {
        settings = Settings3D { threshold_px, triangle_budget, lod_distance, ..settings };
    }
    if cfg!(target_arch = "wasm32") { settings.in_a_browser() } else { settings }
}

/// What the scene decides although it is a setting of the view. When the player has `chosen` a quality, a scene may ask
/// for less than that and not for more, because it doesn't know their card.
fn apply_look(look: &Environment3D, chosen: Quality3D, settings: &mut Settings3D) {
    let is_free = chosen == Quality3D::Auto;
    let of = |wanted: Quality3D| if is_free { wanted } else { wanted.min(chosen) };
    ByHand3D { shadows: of(look.shadows), textures: of(look.textures), foliage: of(look.foliage), ..Default::default() }
        .apply(settings);
    let switch = |wanted: Switch3D, now: bool| wanted.or(now) && (is_free || now);
    settings.rays.local_shadows = look.ray_local_shadows.or(settings.rays.local_shadows);
    settings.rays.occlusion = look.ray_occlusion.or(settings.rays.occlusion);
    settings.gtao = switch(look.ambient_occlusion, settings.gtao || settings.rays.occlusion);
    settings.contact_shadows = look.contact_shadows.or(settings.contact_shadows);
    settings.rays.sun_shadows = look.ray_shadows.or(settings.rays.sun_shadows);
    settings.rays.rtxgi = look.rtxgi.or(settings.rays.rtxgi);
    look.upscaling.apply(settings);
    settings.dlss.ray_reconstruction = look.ray_reconstruction.or(settings.dlss.ray_reconstruction);
    settings.dlss.model = look.dlss_model;
    settings.dlss.ray_model = look.ray_model;
    if let Some(value) = look.nis_sharpness { settings.enhancements.sharpness = value; }
    if let Some(value) = look.dynamic_vibrance { settings.enhancements.vibrance = value; }
    if let Some(value) = look.saturation_boost { settings.enhancements.saturation_boost = value; }
    if let Some(distance) = look.ray_distance { settings.rays.distance = distance; }
    if let Some(limit) = look.ray_geometry_mib { settings.rays.geometry_mib = limit; }
    if let Some(limit) = look.ray_cache_mib { settings.rays.cache_mib = limit; }
    if let Some(frames) = look.ray_history { settings.rays.history = frames; }
    if let Some(scale) = look.ray_scene_scale { settings.rays.scene_scale = scale; }
    settings.rays.reflections = look.ray_reflections.or(settings.rays.reflections);
    settings.reflections = switch(look.reflections, settings.reflections || settings.rays.reflections);
    if let Some(wanted) = look.gi.mode.mode() {
        settings.gi = if is_free { wanted } else { wanted.min(settings.gi) };
    }
    settings.bloom &= look.bloom.intensity > 0.0;
    settings.bloom_intensity = look.bloom.intensity;
    settings.bloom_threshold = look.bloom.threshold;
    settings.taa &= look.antialiasing;
    settings.auto_exposure &= look.exposure.mode == Exposure3D::Auto;
    settings.exposure_ev100 = look.exposure.ev100;
    settings.exposure_to_brighter = look.exposure.speed_up.max(0.0);
    settings.exposure_to_darker = look.exposure.speed_down.max(0.0);
    settings.exposure_ignored = look.exposure.histogram_clip.clamp(0.0, 0.45);
    settings.white_temperature = look.grading.white_temperature;
    settings.white_tint = look.grading.white_tint;
    // The renderer divides by these, and code can set what a document can't.
    if let Some(error) = look.lod_error.filter(|error| *error > 0.0 && (is_free || *error > settings.threshold_px)) {
        settings.threshold_px = error;
    }
    let fewer = |budget: &u32| *budget > 0 && (is_free || settings.triangle_budget == 0 || *budget < settings.triangle_budget);
    if let Some(budget) = look.triangle_budget.filter(fewer) {
        settings.triangle_budget = budget;
    }
    let nearer = |metres: &f32| *metres > 0.0 && (is_free || settings.lod_distance <= 0.0 || *metres < settings.lod_distance);
    if let Some(metres) = look.lod_distance.filter(nearer) {
        settings.lod_distance = metres;
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;
    use crate::components3d::{EnvironmentGi3D, Gi3D};
    use crate::render3d::GiMode;

    #[test]
    fn streamed_foliage_gets_bend_unless_the_scene_or_player_opts_out() {
        let mut view = ViewRequest3D::default();
        let mut look = Environment3D::default();
        assert!(settings_for(&view, Some(&look), true).contact_shadows);
        assert!(!settings_for(&view, Some(&look), false).contact_shadows);
        look.contact_shadows = Switch3D::Off;
        assert!(!settings_for(&view, Some(&look), true).contact_shadows);
        view.by_hand.contact_shadows = Switch3D::On;
        assert!(settings_for(&view, Some(&look), true).contact_shadows);
        look.contact_shadows = Switch3D::On;
        view.by_hand.contact_shadows = Switch3D::Off;
        assert!(!settings_for(&view, Some(&look), true).contact_shadows);
    }

    #[test]
    fn single_values_of_a_scene_go_before_its_quality_and_a_player_may_ask_for_less() {
        let after = |look: &Environment3D, chosen: Quality3D, settings: Settings3D| {
            let mut settings = settings;
            apply_look(look, chosen, &mut settings);
            (settings.threshold_px, settings.triangle_budget, settings.lod_distance)
        };
        let of = |threshold_px, triangle_budget, lod_distance| Settings3D { threshold_px, triangle_budget, lod_distance, ..Default::default() };
        let look = Environment3D { lod_error: Some(2.0), triangle_budget: Some(500), lod_distance: Some(40.0), ..Default::default() };
        for chosen in [Quality3D::Auto, Quality3D::Balanced] {
            assert_eq!(after(&Environment3D::default(), chosen, of(0.5, 700, 30.0)), (0.5, 700, 30.0));
            assert_eq!(after(&look, chosen, of(1.0, 0, 0.0)), (2.0, 500, 40.0));
        }
        assert_eq!(after(&look, Quality3D::Auto, of(4.0, 300, 20.0)), (2.0, 500, 40.0));
        assert_eq!(after(&look, Quality3D::Balanced, of(4.0, 300, 20.0)), (4.0, 300, 20.0));

        let rich = Environment3D {
            quality: Quality3D::Performance,
            shadows: Quality3D::Quality,
            textures: Quality3D::Balanced,
            foliage: Quality3D::Quality,
            gi: EnvironmentGi3D { mode: Gi3D::Probes, ..Default::default() },
            ambient_occlusion: Switch3D::On,
            reflections: Switch3D::On,
            ..Default::default()
        };
        let low = Settings3D::low();
        let settings = settings_of(&ViewRequest3D::default(), Some(&rich));
        assert_eq!(settings.shadow_pool, Settings3D::high().shadow_pool);
        assert_eq!(settings.texture_budget_bytes, Settings3D::balanced().texture_budget_bytes);
        assert_eq!((settings.foliage, settings.gi), (1.0, GiMode::Probes));
        assert!(settings.gtao && settings.reflections);
        assert_eq!((settings.threshold_px, settings.render_scale), (low.threshold_px, low.render_scale));
        // A player whose card can't do that gets none of it.
        let chosen = ViewRequest3D { quality: Quality3D::Performance, ..Default::default() };
        assert_eq!(settings_of(&chosen, Some(&rich)), low);
        // One who wants it all the same sets it by hand.
        let by_hand = ByHand3D {
            shadows: Quality3D::Quality,
            reflections: Switch3D::On,
            antialiasing: Switch3D::Off,
            render_scale: Some(0.9),
            ..Default::default()
        };
        let settings = settings_of(&ViewRequest3D { by_hand, ..chosen }, Some(&rich));
        let high = Settings3D::high();
        let expected = Settings3D {
            shadow_pool: high.shadow_pool,
            shadow_page_limit: high.shadow_page_limit,
            shadow_work_limit: high.shadow_work_limit,
            reflections: true,
            taa: false,
            render_scale: 0.9,
            ..low
        };
        assert_eq!(settings, expected);
    }

    /// The textures of a scene get what its quality gives them, not what the host would have given.
    #[test]
    fn the_quality_of_a_scene_sets_the_budget_of_its_textures() {
        let mut world = World::new();
        let entity = world.spawn("look");
        let look = Environment3D { quality: Quality3D::Cinematic, ..Default::default() };
        world.add(entity, look);
        let camera = Camera { position: Vec3::Z, ..Default::default() };
        let view = ViewRequest3D { camera: Some(camera), ..Default::default() };
        let mut extractor = Extractor3D::default();
        let frame = extractor.extract(&world, 1.0, std::slice::from_ref(&view));
        let budget = frame.views[0].settings.texture_budget_bytes;
        assert_eq!(Some(budget), Quality3D::Cinematic.settings().map(|own| own.texture_budget_bytes));
        assert!(budget > view.settings.texture_budget_bytes);
        assert_eq!(extractor.texture_budget, Some(budget), "the next frame has it");
    }

    /// In the street of the Bistro `Performance` drew the rods of an awning through its cloth, and trees without any shade.
    #[test]
    fn a_lower_quality_is_plainer_and_not_broken() {
        for quality in [Quality3D::Performance, Quality3D::Balanced, Quality3D::Quality, Quality3D::Cinematic] {
            let settings = quality.settings().unwrap();
            let shown = settings.threshold_px / settings.render_scale;
            assert!(shown <= 1.5, "{quality:?} is {shown} shown pixels off");
            assert!(settings.gtao, "{quality:?} has no shade in the crown of a tree");
        }
    }

    #[test]
    fn the_card_decides_when_nobody_else_does() {
        use crate::graphics::Card;
        use crate::graphics::gpu::{Backend, DeviceType::*};
        let card = |kind, backend, gigabytes: Option<f32>| {
            let memory = gigabytes.map(|size| (size * 1e9) as u64);
            Quality3D::for_card(&Card { name: String::new(), kind, backend, memory, unified: None })
        };
        // As cards of 2, 4, 12 and 16 GB report themselves.
        assert_eq!(card(DiscreteGpu, Backend::Dx12, Some(2.1)), Quality3D::Performance);
        assert_eq!(card(DiscreteGpu, Backend::Dx12, Some(4.2)), Quality3D::Balanced);
        assert_eq!(card(DiscreteGpu, Backend::Vulkan, Some(12.7)), Quality3D::Balanced);
        assert_eq!(card(DiscreteGpu, Backend::Vulkan, Some(17.0)), Quality3D::Quality);
        assert_eq!(card(DiscreteGpu, Backend::Vulkan, None), Quality3D::Balanced);
        assert_eq!(card(IntegratedGpu, Backend::Vulkan, Some(17.0)), Quality3D::Performance);
        assert_eq!(card(IntegratedGpu, Backend::Metal, None), Quality3D::Balanced);
        assert_eq!(card(Cpu, Backend::Dx12, None), Quality3D::Performance);
        assert_eq!(card(Other, Backend::BrowserWebGpu, None), Quality3D::Balanced);

        let mac = |available: u64, in_use: u64| {
            let unified = crate::graphics::UnifiedMemory { recommended: available << 30, allocated: in_use << 30 };
            let card = Card {
                name: String::new(), kind: IntegratedGpu, backend: Backend::Metal, memory: None, unified: Some(unified),
            };
            Quality3D::mesh_room(&card)
        };
        assert_eq!(mac(4, 5), 0);
        assert_eq!(mac(6, 1), 0);
        assert_eq!(mac(8, 2), 384 << 20);
        assert_eq!(mac(12, 2), 512 << 20);
        assert_eq!(mac(96, 1), 512 << 20);

        let of = |quality, scene| {
            let request = ViewRequest3D { quality, for_card: Quality3D::Performance, ..Default::default() };
            settings_of(&request, Some(&Environment3D { quality: scene, ..Default::default() }))
        };
        let room = |mesh_room, quality| settings_of(&ViewRequest3D { mesh_room, quality, ..Default::default() }, None).geometry_heap_bytes;
        assert_eq!([0, 512 << 20].map(|more| room(more, Quality3D::Balanced)), [256 << 20, 512 << 20]);
        assert_eq!(room(512 << 20, Quality3D::Auto), Settings3D::default().geometry_heap_bytes);
        let large = |memory| {
            let card = Card { name: String::new(), kind: DiscreteGpu, backend: Backend::Vulkan, memory, unified: None };
            Quality3D::mesh_room(&card)
        };
        assert_eq!([Some(4_200_000_000), Some(12_700_000_000), None].map(large), [0, 512 << 20, 0]);
        assert_eq!(of(Quality3D::Auto, Quality3D::Auto), Settings3D::low());
        assert_eq!(of(Quality3D::Auto, Quality3D::Balanced), Settings3D::balanced());
        assert_eq!(of(Quality3D::Balanced, Quality3D::Quality), Settings3D::balanced());
    }

    #[test]
    fn a_script_goes_before_the_scene_and_the_scene_before_the_host() {
        let host = Settings3D { sw_max_px: Some(3.0), occlusion_culling: false, ..Default::default() };
        let of = |script, scene: Option<Quality3D>| {
            let request = ViewRequest3D { settings: host.clone(), quality: script, ..Default::default() };
            settings_of(&request, scene.map(|quality| Environment3D { quality, ..Default::default() }).as_ref())
        };
        assert_eq!(of(Quality3D::Auto, None), host);
        assert_eq!(of(Quality3D::Auto, Some(Quality3D::Auto)), host);
        let same = |settings: Settings3D, quality: Settings3D| {
            // How the card draws stays the host's.
            assert_eq!(settings, Settings3D { sw_max_px: Some(3.0), occlusion_culling: false, ..quality });
        };
        same(of(Quality3D::Auto, Some(Quality3D::Performance)), Settings3D::low());
        let high = Settings3D { geometry_heap_bytes: 512 << 20, ..Settings3D::high() };
        same(of(Quality3D::Quality, Some(Quality3D::Performance)), high);
        same(of(Quality3D::Balanced, None), Settings3D::balanced());

        let look = Environment3D {
            quality: Quality3D::Quality,
            ambient_occlusion: Switch3D::Off,
            antialiasing: false,
            reflections: Switch3D::Off,
            ..Default::default()
        };
        let detail = Some(Detail3D { threshold_px: 5.0, triangle_budget: 7, lod_distance: 9.0 });
        let settings = settings_of(&ViewRequest3D { detail, ..Default::default() }, Some(&look));
        assert!(!settings.gtao && !settings.taa && !settings.reflections);
        assert_eq!((settings.threshold_px, settings.triangle_budget, settings.lod_distance), (5.0, 7, 9.0));
        assert_eq!(settings.shadow_pool, Settings3D::high().shadow_pool);
    }
}
