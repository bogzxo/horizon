//! What crosses from the simulation to the renderer and back.

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Quat, Vec3};
use horizon_core::threading::WorkScheduler;
use horizon_nanite::MeshAsset;
use horizon_nanite::gpu::{GpuEnvironment, GpuInstance, GpuLight, GpuMaterial};

use crate::clouds::Clouds;
pub use crate::sky::bolt::Bolt;
use crate::grass::GrassField;
use crate::look::{Lens3D, Look3D};
use crate::material::textures::level_layout;
use crate::particles::Emitter;
use crate::tracks::Ground;
use crate::water::{Patch, Water};
use crate::weather::Weather3D;
use crate::wind::Wind;
use crate::{GpuLayer, HardwareRaster, SoftwareRaster};

/// Four sizes for each kind of map.
pub const TEXTURE_ARRAYS: usize = 12;

/// How much of its light each kind of source gives in this frame, for clouds, a flash or a power cut. Light that comes back from
/// surfaces follows at once, without a probe that is drawn again. So whatever changes often belongs here, and
/// `RenderWorld3D::environment` and `lights` say what the sources are without it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightShares {
    /// Of each colour of the sun. More than 1 is allowed, as in the other two.
    pub sun: [f32; 3],
    /// Of the light of the sky, and of the ambient light.
    pub sky: [f32; 3],
    /// Of all lamps together and of everything that glows. Surfaces without shading (`UNLIT`) and particles keep theirs.
    pub lamps: f32,
}

impl Default for LightShares {
    fn default() -> Self {
        Self::ALL
    }
}

impl LightShares {
    /// Every light as the world has it.
    pub const ALL: Self = Self { sun: [1.0; 3], sky: [1.0; 3], lamps: 1.0 };

    /// The surroundings with the light that is left of them. The sky itself isn't in them, its maps are made with
    /// [`sky`](Self::sky) (`sky/atmosphere.rs`).
    pub(crate) fn on(&self, environment: &GpuEnvironment) -> GpuEnvironment {
        let of = |light: [f32; 3], share: [f32; 3]| [0, 1, 2].map(|i| light[i] * share[i].max(0.0));
        GpuEnvironment { sun_color: of(environment.sun_color, self.sun), ambient: of(environment.ambient, self.sky), ..*environment }
    }
    /// When the sky closes, no direct beam reaches the view. Captures use
    /// ALL so the contributions of the clear sky can still be reused.
    pub(crate) fn direct_sun(&self) -> bool {
        self.sun.iter().any(|&s| s > 0.)
    }

    pub(crate) fn of_lamp(&self, lamp: &GpuLight) -> [f32; 3] {
        lamp.color.map(|light| light * self.glow())
    }
    /// What lamps and everything that glows are multiplied by.
    pub(crate) fn glow(&self) -> f32 {
        self.lamps.max(0.0)
    }
}

/// Shape inscribed in the full local dimensions of a fog volume.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FogShape3D {
    #[default]
    Box,
    Sphere,
}

/// A local contribution to the common extinction and in-scattering field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FogVolume3D {
    pub shape: FogShape3D,
    pub position: Vec3,
    pub rotation: Quat,
    /// Full dimensions in metres. Non-uniform sphere sizes make ellipsoids.
    pub size: Vec3,
    /// Extinction per metre.
    pub density: f32,
    /// Single-scattering albedo, linear RGB.
    pub color: Vec3,
    /// Fraction of the radius over which extinction falls to zero.
    pub edge_fade: f32,
}

impl Default for FogVolume3D {
    fn default() -> Self {
        Self {
            shape: FogShape3D::Box,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            size: Vec3::ONE,
            density: 0.0,
            color: Vec3::ONE,
            edge_fade: 0.25,
        }
    }
}

/// Written by the simulation, read by the renderer. `Send + Sync`, no `Rc`, no references into the world.
#[derive(Default)]
pub struct RenderWorld3D {
    /// Goes up with every filled world.
    pub epoch: u64,
    /// Usually one. Hex has one a pane.
    pub views: Vec<View3D>,
    /// World-space lines and triangles drawn after the 3D image is finished.
    pub debug_draw: crate::DebugDraw3D,
    /// Dense, with a stable index while an entity lives. `GpuInstance::mesh` is a [`MeshHandle`]'s number.
    pub instances: Vec<GpuInstance>,
    /// Merged ranges of `instances`, the only part that is uploaded.
    pub moved: Vec<Range<u32>>,
    /// Nothing about them is new but [`MARKED`](crate::debug::MARKED), so only an editor's line looks different.
    pub only_marks: bool,
    /// Material numbers. An instance's slots start at its `material_base`.
    pub instance_materials: Vec<u32>,
    pub materials: Vec<GpuMaterial>,
    /// Numbers of what is in `instance_materials` and in `materials`. A list with the same number as in another world is the
    /// same, and nobody has to compare it. 0 for one that nobody numbers.
    pub material_versions: [u64; 2],
    /// Positions are in world space here. The renderer makes them relative to each view's camera.
    pub lights: Vec<GpuLight>,
    /// Who each of them is, from frame to frame, so that its shadow stays its own when others come and go. Without them a
    /// light is its place in the list.
    pub light_ids: Vec<u64>,
    pub probes: Vec<ReflectionProbe>,
    pub light_probes: Vec<LightProbeVolume>,
    pub fog_volumes: Vec<FogVolume3D>,
    /// Directional in-scattering. None uses the physical strength of one.
    pub fog_shafts: Option<f32>,
    pub grass: Vec<GrassField>,
    /// Strands that figures have in place of their hair cards.
    pub hair: Vec<crate::hair::Hair>,
    /// Height samples from the same published cells as the meshes.
    pub sun_ground: Option<Arc<crate::shadow::SunGround>>,
    pub crowns: Option<Arc<crate::material::CrownTable>>,
    /// What grows on models. Materials name one by its place here, counted from 1.
    pub growths: Vec<crate::growth::GrowthSet>,
    /// Where smoke, sparks and rain come from.
    pub emitters: Vec<Emitter>,
    /// An emitter may come at any moment and is over soon, as when something breaks. So the particle pipelines are made ahead.
    pub bursts: bool,
    pub waters: Vec<Water>,
    /// The level has lakes or rivers even when their cells have yet to arrive.
    pub streams_water: bool,
    /// The waves that something has made on them.
    pub ripples: Vec<Patch>,
    /// What presses on grass and snow.
    pub ground: Ground,
    /// The seconds that the world has run. What goes on by itself on the card goes by them.
    pub seconds: f64,
    pub environment: GpuEnvironment,
    pub shares: LightShares,
    /// What lies between the land and the sun. The light that is left of it on average belongs into `shares`.
    pub clouds: Clouds,
    /// Lightning that is seen in this frame. Its light on the world is a part of `shares`.
    pub bolt: Option<Bolt>,
    /// What plants sway in.
    pub wind: Wind,
    /// Rain, snow and what they leave behind. `None` for a world without weather, which then costs nothing.
    pub weather: Option<Weather3D>,
    /// What may come into view from one frame to the next, those first that matter most.
    pub soon: Vec<Soon>,
    /// New since the last epoch.
    pub meshes: Vec<(MeshHandle, Arc<dyn MeshAsset>)>,
    /// New or changed since the last epoch, a large one in parts over some of them. The number is the handle of section 6.3, so it names the array and
    /// layer: `1 << 15 | class << 11 | layer`, where `class` is `size_index + 4 * kind`. The size index is 0
    /// to 3 for 512, 1024, 2048 and 4096. The kind is 0 for base colour and emissive maps, which are sRGB, 1 for
    /// ORM maps and 2 for normal maps, which are linear. Layers count from 0 and none is reserved. A handle of 0 in a material means no map. All textures of one
    /// array have the same format.
    pub textures: Vec<TexturePart>,
    /// Handles in `textures` that take the place of a smaller one of the same picture, and by how many levels it was smaller.
    pub sharper: Vec<(u16, u8)>,
    /// Layers that each texture array has to have, whether their textures have arrived or not. So it grows once and
    /// not again and again while a scene loads, and gives back what it no longer needs. All 0 if nobody knows.
    pub texture_layers: [u16; TEXTURE_ARRAYS],
}

impl RenderWorld3D {
    /// Empties it for the next frame and keeps every allocation. `epoch` stays.
    pub fn clear(&mut self) {
        self.views.clear();
        self.debug_draw = crate::DebugDraw3D::default();
        self.instances.clear();
        self.moved.clear();
        self.only_marks = false;
        self.instance_materials.clear();
        self.materials.clear();
        self.material_versions = [0; 2];
        self.lights.clear();
        self.light_ids.clear();
        self.probes.clear();
        self.light_probes.clear();
        self.fog_volumes.clear();
        self.fog_shafts = None;
        self.grass.clear();
        self.hair.clear();
        self.sun_ground = None;
        self.crowns = None;
        self.growths.clear();
        self.emitters.clear();
        self.bursts = false;
        self.waters.clear();
        self.streams_water = false;
        self.ripples.clear();
        self.ground.clear();
        self.seconds = 0.0;
        self.soon.clear();
        self.meshes.clear();
        self.textures.clear();
        self.sharper.clear();
        self.texture_layers = [0; TEXTURE_ARRAYS];
        self.environment = GpuEnvironment::default();
        self.shares = LightShares::default();
        self.clouds = Clouds::default();
        self.bolt = None;
        self.wind = Wind::default();
        self.weather = None;
    }
}

/// Something that isn't in view yet and may be from one frame to the next, all of it and close by, as the pieces of something that breaks.
/// The pages it needs then are read ahead, and [`Render3D::ready`](crate::Render3D::ready) says when they are there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Soon {
    /// Chosen by the caller.
    pub id: u64,
    pub mesh: MeshHandle,
    /// The ball around it in the world.
    pub middle: Vec3,
    pub radius: f32,
    /// As in [`GpuInstance::max_scale`](horizon_nanite::gpu::GpuInstance::max_scale).
    pub scale: f32,
    /// It waits for its pages, so they come before all others.
    pub now: bool,
}

/// A material map ready to upload. `mips` holds every level of one layer, largest first, tightly packed.
pub struct CookedTexture {
    pub format: TextureFormat3D,
    /// Width and height of the largest level. One of 512, 1024, 2048, 4096.
    pub size: u32,
    pub mips: Vec<Vec<u8>>,
}

/// A texture for the place that its handle names, or some rows of one. The handle can be used once its last row is there.
#[derive(Clone)]
pub struct TexturePart {
    pub handle: u16,
    pub texture: Arc<CookedTexture>,
    /// Counted as in [`CookedTexture::rows`].
    pub rows: Range<u32>,
}

impl TexturePart {
    pub fn whole(handle: u16, texture: Arc<CookedTexture>) -> Self {
        let rows = 0..texture.rows();
        Self { handle, texture, rows }
    }

    pub fn is_last(&self) -> bool {
        self.rows.end >= self.texture.rows()
    }
}

impl CookedTexture {
    /// Rows of texels or, where it has them, of blocks, of all levels together. Those of the largest level come first.
    pub fn rows(&self) -> u32 {
        (0..self.mips.len()).map(|level| level_layout(self.format, (self.size >> level).max(1)).1).sum()
    }

    /// Where a part ends that starts with row `first` and has no more than `most` bytes, but at least one row, and the bytes
    /// it has.
    pub fn part(&self, first: u32, most: u64) -> (u32, u64) {
        let (mut end, mut bytes, mut below) = (first, 0, 0);
        for level in 0..self.mips.len() {
            let (row, rows, _) = level_layout(self.format, (self.size >> level).max(1));
            below += rows;
            while end < below {
                if end > first && bytes + u64::from(row) > most {
                    return (end, bytes);
                }
                (end, bytes) = (end + 1, bytes + u64::from(row));
            }
        }
        (end, bytes)
    }

    /// The levels that these rows are in, which rows of the level they are, and what they hold.
    pub fn levels(&self, rows: Range<u32>) -> impl Iterator<Item = (u32, Range<u32>, &[u8])> {
        let mut before = 0;
        (0..).zip(&self.mips).filter_map(move |(level, bytes)| {
            let (row, count, _) = level_layout(self.format, (self.size >> level).max(1));
            let [start, end] = [rows.start, rows.end].map(|row| row.saturating_sub(before).min(count));
            before += count;
            let bytes = bytes.get((start * row) as usize..(end * row) as usize)?;
            (start < end).then_some((level, start..end, bytes))
        })
    }

    /// Without the levels that are larger.
    pub fn from(mut self, largest: u32) -> Self {
        while self.size > largest && self.mips.len() > 1 {
            self.mips.remove(0);
            self.size /= 2;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureFormat3D {
    Rgba8,
    Bc7,
    /// Red and green only, each as fine as 8 bits. For normal maps.
    Bc5,
}

/// The number of a mesh, given out by the simulation and never used twice while a mesh is alive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeshHandle(pub u32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection3D {
    /// Vertical angle in degrees. There is no far plane.
    Perspective { fov: f32 },
    /// Metres from the bottom of the view to its top.
    Orthographic { height: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub position: Vec3,
    /// Identity looks along -Z with Y up.
    pub rotation: Quat,
    pub projection: Projection3D,
    /// Metres.
    pub near: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            projection: Projection3D::Perspective { fov: 70.0 },
            near: 0.05,
        }
    }
}

/// Whether the same moment is drawn more than once, as for a film that waits until nothing is missing in a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Redraw {
    #[default]
    No,
    /// The next frame may show the same moment as this one. The renderer keeps the motion of this one for it.
    May,
    /// The same moment as in the last frame, which this one takes the place of. The antialiasing goes on from the frame before that one, so
    /// each moment counts once in it, and what moves keeps its motion.
    Again,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View3D {
    pub layer: GpuLayer,
    /// Pixels of the pane. The layer is `Settings3D::render_scale` times as large.
    pub extent: [u32; 2],
    pub camera: Camera,
    /// Of the last rendered frame, not of the last tick.
    pub previous: Camera,
    /// The camera jumped, or time did: history and the last HZB are not used.
    pub cut: bool,
    pub redraw: Redraw,
    /// Since the last frame, for the exposure, which gets used to a new light over time. Without it the renderer looks at the
    /// clock, and what a picture shows depends on how fast it was drawn. More than a tenth counts as a tenth.
    pub seconds: Option<f32>,
    /// Something covers the picture, as while a scene loads. The exposure then is right in every frame, so that nobody sees
    /// how it gets used to a scene that has just come.
    pub covered: bool,
    pub settings: Settings3D,
    pub debug: DebugView,
    /// Meshes are culled for the camera of the frame before this was turned on, and with what that one hid, while the image goes on
    /// with `camera`. Grass, water and particles aren't held, they belong to `camera` as always.
    pub freeze_culling: bool,
    /// Finds out how much culling leaves out of this view and why, for [`Stats3D::left_out`]. It costs a walk through the whole scene,
    /// so it is off in a game. [`DebugView::Culling`] does it too.
    pub count_culling: bool,
    /// Draws a line of this colour, in sRGB from 0 to 1, round the instances with [`MARKED`](crate::debug::MARKED) in
    /// their `user` word.
    pub outline: Option<[f32; 3]>,
    /// Keeps the visible strand at a pixel available for the Character Editor.
    pub pick_strands: bool,
}

impl View3D {
    /// Whether it shows something else than in the frame before.
    pub fn is_sudden(&self) -> bool {
        crate::forecast::Forecast::is_sudden(self)
    }
}

impl Default for View3D {
    fn default() -> Self {
        Self {
            layer: GpuLayer::default(),
            extent: [1280, 720],
            camera: Camera::default(),
            previous: Camera::default(),
            cut: true,
            redraw: Redraw::No,
            seconds: None,
            covered: false,
            settings: Settings3D::default(),
            debug: DebugView::Lit,
            freeze_culling: false,
            count_culling: false,
            outline: None,
            pick_strands: false,
        }
    }
}

/// A box that captures its surroundings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReflectionProbe {
    /// Stays the same while the probe lives.
    pub entity: u32,
    pub position: Vec3,
    pub rotation: Quat,
    pub half_extent: Vec3,
    /// Metres over which it fades at the box's edge.
    pub blend: f32,
    /// The higher one wins where boxes overlap.
    pub priority: i32,
    /// Captured again all the time, and not only when it moves.
    pub always: bool,
}

/// A box with a grid of light probes (plan section 7.3). Inside it, indirect light comes from the probes and not from the
/// sky. It should reach a little past the walls of the rooms in it, because it fades at its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightProbeVolume {
    /// Stays the same while the volume lives.
    pub entity: u32,
    pub position: Vec3,
    pub rotation: Quat,
    pub half_extent: Vec3,
    /// Metres from one probe to the next. The grid takes the nearest distance that fits the box.
    pub spacing: f32,
    /// Metres over which it fades at the box's edge.
    pub blend: f32,
    /// The higher one wins where boxes overlap.
    pub priority: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GiMode {
    Off,
    Sky,
    #[default]
    Probes,
}

/// The daylight of a streamed landscape: its sky, its exposure, and the light in leaves and under trees. Every preset has it, or
/// the same place would have another brightness and another mood in each of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LandscapeLight {
    /// The light of any other scene. No preset takes it, only settings that are put together by hand.
    #[default]
    Basic,
    /// `Quality` and `Cinematic` differ in the samples of clouds and air alone.
    Quality,
    Cinematic,
}

/// Reconstruction runs on scene-linear HDR before the lens and tone map.
/// Native uses the view's render scale and its ordinary antialiasing settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reconstruction3D {
    #[default]
    Native,
    Dlss(DlssQuality),
    /// NVIDIA Image Scaling after Horizon temporal antialiasing.
    Nis(NisMode),
    /// Apple's spatial scaler follows Horizon TAA. The temporal scalers
    /// instead consume raw HDR color, reversed depth and motion directly.
    MetalFx(MetalFxMode, MetalFxQuality),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DlssQuality {
    Dlaa,
    #[default]
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

pub use horizon_gpu::{DlssModel, MetalFxMode, RayModel};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NisMode {
    Sharpen,
    #[default]
    Quality,
    Performance,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageEnhancements3D {
    /// NIS edge sharpening, 0 to 1.
    pub sharpness: f32,
    /// RTX Dynamic Vibrance after tone mapping. Zero bypasses the pass.
    pub vibrance: f32,
    /// Extra color intensity when Dynamic Vibrance is enabled.
    pub saturation_boost: f32,
}

impl Default for ImageEnhancements3D {
    fn default() -> Self { Self { sharpness: 0.25, vibrance: 0., saturation_boost: 0.25 } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MetalFxQuality {
    /// Render at two thirds of the output width and height.
    #[default]
    Quality,
    /// Render at one half of the output width and height.
    Performance,
}

/// Model choices for a DLSS view. The default follows the installed driver.
/// Ray Reconstruction replaces the scaling pass and needs noisy lighting,
/// per-pixel surface data and specular hit distances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DlssOptions3D {
    pub model: DlssModel,
    pub ray_reconstruction: bool,
    pub ray_model: RayModel,
}

/// The primary view. An active provider has actually recorded a frame.
/// The first frame and a switch of mode may still be awaiting evaluation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconstructionStats {
    pub requested: Reconstruction3D,
    pub active: Reconstruction3D,
    pub vibrance_active: bool,
    pub vibrance_fallback: Option<std::sync::Arc<str>>,
    /// True only after the device accepted the guided neural reconstruction.
    pub ray_reconstruction: bool,
    pub rendered: [u32; 2],
    pub output: [u32; 2],
    pub fallback: Option<std::sync::Arc<str>>,
}

/// Everything about one view that is a matter of taste or speed. What the scene looks like, such as the
/// sun and the fog, is in `GpuEnvironment`.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings3D {
    /// How far, in pixels, a drawn LOD may be from the finest one.
    pub threshold_px: f32,
    /// The triangles to draw at most, 0 for no such target. While there are more, the pixel error grows, and it goes
    /// back to `threshold_px` when there is room. It follows the picture within about a second. It grows to 4 pixels at most, and
    /// to 2 where plants are made of cubes further away. What is still too much is drawn, and `Stats3D::over_budget` says so.
    pub triangle_budget: u32,
    /// Distances and geometry limits of a streamed world.
    pub vegetation: Option<crate::vegetation::Vegetation>,
    pub landscape_light: LandscapeLight,
    /// Metres from which on the pixel error grows with the distance: twice as far away it is twice as large. 0 for the
    /// same error everywhere. Leaves only follow it with `coarser_leaves`, but `triangle_budget` makes them coarser
    /// like everything else.
    pub lod_distance: f32,
    /// Whether `lod_distance` counts for leaves too. A plant then loses them long before its error can be seen. With
    /// a small `triangle_budget` that happens anyway, and this keeps more for the plants nearby.
    pub coarser_leaves: bool,
    pub render_scale: f32,
    pub reconstruction: Reconstruction3D,
    pub dlss: DlssOptions3D,
    pub enhancements: ImageEnhancements3D,
    /// Texels of the shadow atlas. Its width counts as the power of two below it.
    pub shadow_pool: [u32; 2],
    /// Pages of the shadow atlas a view may draw in one frame, 0 for no limit. The others show their old shadow for a few
    /// frames, the least important ones longest. The first frame and one after a cut have no limit.
    pub shadow_page_limit: u32,
    /// The work a view may put into pages of the shadow atlas in one frame, 0 for no limit. It counts pairs of a cluster of
    /// triangles and a page it is drawn into, and goes by what each page cost the last time. The rest waits as above. Pages that only lack what moves in them may take
    /// half as much again, because a figure with its old shadow on itself flickers.
    pub shadow_work_limit: u32,
    /// The most that may run. The scene's own `gi_mode` can ask for less.
    pub gi: GiMode,
    pub glass_layers: u32,
    /// Smooth surfaces mirror what the screen shows. The light probes and the sky fill the rest, and stand alone without it.
    pub reflections: bool,
    /// Clusters at most this large on screen go to the compute rasteriser. `None` takes what was measured for the
    /// card, and 0 without 64-bit atomics.
    pub sw_max_px: Option<f32>,
    /// The most the pages of meshes may take. It starts small and grows as the scene needs it. When this is too little for
    /// what is in view, everything is drawn coarser until it fits.
    pub geometry_heap_bytes: u64,
    /// What the textures may take. With less than they need all of them are less sharp than the picture could show.
    pub texture_budget_bytes: u64,
    /// `None` takes what the device does best.
    pub hardware_raster: Option<HardwareRaster>,
    pub software_raster: Option<SoftwareRaster>,
    /// Meshes outside of the view are left out. Off is for looking at what that saves, and in a large scene the lists get full.
    pub view_culling: bool,
    /// Meshes hidden behind others are left out.
    pub occlusion_culling: bool,
    /// Short-range detail in direct sunlight using Bend Studio's screen-space shadows.
    /// This works independently of ray tracing and ambient occlusion.
    pub contact_shadows: bool,
    /// Native scene traversal and its working set. No allocations while off.
    pub rays: RaySettings3D,
    pub gtao: bool,
    pub taa: bool,
    /// TAA lets go of what was there when a pixel hasn't stood out from the ones around it for all eight places of the jitter.
    /// Then what vanishes leaves no ghost, also when nobody says `cut`. Without it a faint one can stay for seconds.
    pub taa_memory: bool,
    pub bloom: bool,
    /// How much of the light over `bloom_threshold` lies around what glows, 0.3 of it. Most of that is close by.
    pub bloom_intensity: f32,
    /// In whites, after the exposure.
    pub bloom_threshold: f32,
    /// Measures how bright the image is and gets used to it. Off takes `exposure_ev100`. The environment's
    /// `exposure_bias` comes on top of both, in stops, and above 0 it makes the image brighter.
    pub auto_exposure: bool,
    /// The exposure without `auto_exposure`, as a camera at ISO 100 has it: what a light meter shows for a scene with a
    /// mean luminance of 0.125 * 2^EV cd/m², which then comes out as middle grey, the same as with `auto_exposure`. 15 is
    /// for full sun, 12 for an overcast day, 5 to 8 for a lit room, and 1 more makes the image half as bright.
    pub exposure_ev100: f32,
    /// How fast the eye gets used to more light with `auto_exposure`, and how fast to less: the rate a second at which the way
    /// that is left shrinks. 3 has done most of it in a second. Eyes get used to the dark much more slowly.
    pub exposure_to_brighter: f32,
    pub exposure_to_darker: f32,
    /// The share of the picture that `auto_exposure` leaves out at the darkest and at the brightest end, so that neither a lamp nor
    /// a black corner decides alone. At most 0.45.
    pub exposure_ignored: f32,
    /// The light that looks white, in kelvin: 3000 for a room under warm lamps. 6500 leaves colours as they are. Lower
    /// makes the image colder.
    pub white_temperature: f32,
    /// How much greener than daylight or a lamp that light is, from -1 to 1, as fluorescent tubes are. Above 0 makes the
    /// image more magenta.
    pub white_tint: f32,
    /// What is done to the finished colours.
    pub look: Look3D,
    pub lens: Lens3D,
    /// How many cube faces of light probes may be drawn a frame, six for a probe. 0 leaves all probes as they are.
    pub light_probe_faces: u32,
    /// How many plants there are, blades of grass and painted ones: 1 is as many as their fields ask for, and up to 4 times as
    /// many can be had. Every plant has a rank, so those of a smaller amount are a part of those of a larger one, at the same
    /// places. Fewer blades are wider.
    pub foliage: f32,
    /// Figures with strands of hair show them. Without it they keep their hair cards, which cost less.
    pub hair: bool,
    /// Places across, down and away from the camera at which the light in the fog is worked out.
    pub fog_size: [u32; 3],
}

impl Default for Settings3D {
    fn default() -> Self {
        Self {
            threshold_px: 1.0,
            triangle_budget: 0,
            vegetation: None,
            landscape_light: LandscapeLight::Basic,
            lod_distance: 0.0,
            coarser_leaves: false,
            render_scale: 1.0,
            reconstruction: Reconstruction3D::Native,
            enhancements: ImageEnhancements3D::default(),
            dlss: DlssOptions3D::default(),
            shadow_pool: [4096, 4096],
            shadow_page_limit: 256,
            shadow_work_limit: 12_000,
            gi: GiMode::Probes,
            glass_layers: 2,
            reflections: true,
            sw_max_px: None,
            geometry_heap_bytes: 128 << 20,
            texture_budget_bytes: 512 << 20,
            hardware_raster: None,
            software_raster: None,
            view_culling: true,
            occlusion_culling: true,
            contact_shadows: false,
            rays: RaySettings3D::default(),
            gtao: true,
            taa: true,
            taa_memory: true,
            bloom: true,
            bloom_intensity: 0.3,
            bloom_threshold: 1.0,
            auto_exposure: true,
            exposure_ev100: 15.0,
            exposure_to_brighter: 3.0,
            exposure_to_darker: 1.0,
            exposure_ignored: 0.05,
            white_temperature: 6500.0,
            white_tint: 0.0,
            look: Look3D::default(),
            lens: Lens3D::default(),
            light_probe_faces: 6,
            foliage: 1.0,
            hair: true,
            fog_size: [160, 90, 64],
        }
    }
}

/// One physical sky and sun for streamed worlds, independent of the sample
/// budgets of the four presets. Cooking needs the same values before the
/// renderer has seen the first camera.
pub struct StreamedDaylight {
    pub sun: [f32; 3],
    pub lux: f32,
    pub sky: f32,
    pub indirect: f32,
    pub clouds: f32,
    pub wind: f32,
    pub aerosol: f32,
    pub cloud_edge: f32,
    pub plant_sky: f32,
    pub distant_sun: f32,
}

impl Settings3D {
    pub const STREAMED_DAY: StreamedDaylight = StreamedDaylight {
        sun: [1.0, 0.99, 0.97],
        lux: 80_000.0,
        sky: 0.74,
        indirect: 0.8,
        clouds: 0.38,
        wind: 0.16,
        aerosol: 0.35,
        cloud_edge: 0.55,
        plant_sky: 1.0,
        distant_sun: 1.0,
    };

    pub fn low() -> Self {
        Self {
            landscape_light: LandscapeLight::Quality,
            // One and a half of the pixels that are shown. With twice that, cloth sank below the rods that hold it up.
            threshold_px: 1.0,
            triangle_budget: 2_000_000,
            lod_distance: 60.0,
            coarser_leaves: true,
            render_scale: 0.67,
            shadow_pool: [2048, 2048],
            shadow_page_limit: 128,
            shadow_work_limit: 6_000,
            gi: GiMode::Sky,
            glass_layers: 1,
            reflections: false,
            // Without light probes nothing else puts any shade into the crown of a tree or under a table.
            gtao: true,
            foliage: 0.35,
            hair: false,
            fog_size: [96, 54, 48],
            geometry_heap_bytes: 128 << 20,
            texture_budget_bytes: 256 << 20,
            ..Self::default()
        }
    }

    /// The defaults with limits for large scenes. The defaults themselves have none, because pictures and probes that
    /// are drawn once build on them.
    pub fn balanced() -> Self {
        Self {
            landscape_light: LandscapeLight::Quality,
            triangle_budget: 3_000_000,
            lod_distance: 120.0,
            geometry_heap_bytes: 256 << 20,
            foliage: 0.6,
            ..Self::default()
        }
    }

    /// The geometry heap is cut to what the device can bind.
    pub fn high() -> Self {
        Self {
            landscape_light: LandscapeLight::Quality,
            threshold_px: 0.7,
            triangle_budget: 6_000_000,
            lod_distance: 250.0,
            shadow_pool: [8192, 4096],
            shadow_page_limit: 512,
            shadow_work_limit: 24_000,
            glass_layers: 4,
            geometry_heap_bytes: 2 << 30,
            texture_budget_bytes: 1 << 30,
            ..Self::default()
        }
    }

    /// The same with no more memory than a page may count on. A browser ends a page that takes too much, on computers
    /// without a graphics card of their own long before a game on the same computer would run out.
    pub fn in_a_browser(self) -> Self {
        let [width, height] = self.shadow_pool;
        Self {
            geometry_heap_bytes: self.geometry_heap_bytes.min(128 << 20),
            texture_budget_bytes: self.texture_budget_bytes.min(384 << 20),
            shadow_pool: [width.min(4096), height.min(4096)],
            hair: false,
            ..self
        }
    }
}

/// The visualisers of plan section 13.4.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DebugView {
    #[default]
    Lit,
    /// Each cluster in a color of its own.
    Clusters,
    /// The image as it is, and over it what culling has left out, in a color and a pattern for each reason.
    Culling,
    /// The edges of the triangles.
    Triangles,
    /// The level of detail of each cluster.
    Lod,
    /// How many triangles lie on a pixel.
    Overdraw,
    Normals,
    RoughnessMetallic,
    /// All light on surfaces of the same grey.
    Lighting,
}

impl DebugView {
    pub const ALL: [Self; 9] = [
        Self::Lit,
        Self::Clusters,
        Self::Culling,
        Self::Triangles,
        Self::Lod,
        Self::Overdraw,
        Self::Normals,
        Self::RoughnessMetallic,
        Self::Lighting,
    ];

    /// The name `pipeline3d.debug_view` takes. `freeze_culling` is a switch of its own, see [`View3D`].
    pub fn name(self) -> &'static str {
        match self {
            Self::Lit => "lit",
            Self::Clusters => "clusters",
            Self::Culling => "culling",
            Self::Triangles => "triangles",
            Self::Lod => "lod",
            Self::Overdraw => "overdraw",
            Self::Normals => "normals",
            Self::RoughnessMetallic => "roughness_metallic",
            Self::Lighting => "lighting",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.name() == name)
    }

    /// Whether the image is lit as that of a game, with something laid over it or other surfaces in it. The others are drawn from the
    /// surfaces alone, without the steps that need several frames.
    pub fn is_lit(self) -> bool {
        matches!(self, Self::Lit | Self::Culling | Self::Lighting)
    }

    /// What the colors of a view mean, in sRGB from 0 to 1, for whoever shows it to write beside it. Empty where they mean nothing
    /// that can be listed.
    pub fn legend(self) -> &'static [([f32; 3], &'static str)] {
        match self {
            Self::Lit | Self::Clusters | Self::Triangles | Self::Lighting => &[],
            Self::Culling => &[
                ([0.90, 0.62, 0.00], "Outside the view frustum (diagonal lines, rising)"),
                ([0.34, 0.71, 0.91], "Occluded by other geometry (diagonal lines, falling)"),
                ([0.80, 0.47, 0.65], "Backfacing (horizontal lines)"),
                ([0.94, 0.89, 0.26], "Smaller than 1 pixel (squares)"),
            ],
            Self::Lod => &[
                ([0.99, 0.91, 0.14], "LOD 0, source mesh"),
                ([0.63, 0.85, 0.22], "LOD 1"),
                ([0.29, 0.76, 0.43], "LOD 2"),
                ([0.12, 0.63, 0.53], "LOD 3"),
                ([0.15, 0.50, 0.56], "LOD 4"),
                ([0.21, 0.36, 0.55], "LOD 5"),
                ([0.27, 0.20, 0.49], "LOD 6"),
                ([0.40, 0.06, 0.45], "LOD 7 and higher"),
            ],
            Self::Overdraw => &[
                ([0.26, 0.04, 0.41], "1 triangle on the pixel"),
                ([0.58, 0.15, 0.40], "2 triangles"),
                ([0.87, 0.32, 0.23], "4 triangles"),
                ([0.99, 0.65, 0.04], "8 triangles"),
                ([0.99, 1.00, 0.64], "16 triangles or more"),
            ],
            Self::Normals => &[([1.0, 0.5, 0.5], "+X"), ([0.5, 1.0, 0.5], "+Y, up"), ([0.5, 0.5, 1.0], "+Z")],
            Self::RoughnessMetallic => &[
                ([0.0, 0.0, 0.0], "Smooth, non-metallic"),
                ([0.0, 1.0, 0.0], "Rough"),
                ([0.0, 0.0, 1.0], "Smooth metal"),
                ([0.0, 1.0, 1.0], "Rough metal"),
            ],
        }
    }
}

/// What became of the objects or the clusters of a view, by the first reason that culling found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CullingCounts {
    pub drawn: u32,
    pub outside: u32,
    pub occluded: u32,
    /// Turned away from the camera. Only clusters.
    pub backfacing: u32,
    /// Only clusters, and none with TAA, whose jitter reaches them.
    pub too_small: u32,
}

impl CullingCounts {
    pub fn tested(&self) -> u32 {
        self.drawn + self.outside + self.occluded + self.backfacing + self.too_small
    }
}

/// Everything that is there of a view, by what became of it. Of clusters, those of the level of detail that the view asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Culled3D {
    pub objects: CullingCounts,
    pub clusters: CullingCounts,
    pub shadows: ShadowCulling,
}

/// What culling did for the pages of the shadow maps that were drawn in a frame, all of them together. Nothing in a frame that draws
/// none, because the pages stay while nothing in them moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShadowCulling {
    pub objects_drawn: u32,
    pub clusters_tested: u32,
    pub clusters_drawn: u32,
}

/// Native effects requested by a view. Distances are in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RaySettings3D {
    /// Opaque world-space sun occlusion, including offscreen casters.
    pub sun_shadows: bool,
    /// Trace soft shadows from nearby point and spot lights that cast shadows.
    pub local_shadows: bool,
    /// Trace nearby occluders in world space instead of relying on visible
    /// depth alone. Requires ambient occlusion on the view.
    pub occlusion: bool,
    /// Continue unresolved screen reflections against the world acceleration structure.
    pub reflections: bool,
    /// Indirect diffuse light from the NVIDIA RTXGI radiance cache.
    pub rtxgi: bool,
    /// Geometry within this distance of a camera can enter the ray scene.
    pub distance: f32,
    /// Upper bound on resident mesh acceleration structures, in MiB.
    pub geometry_mib: u32,
    /// Maximum spatial radiance cache per view, in MiB. 10, 20, 40, 80 and
    /// 160 select powers of two. Does not include screen history.
    pub cache_mib: u32,
    /// Frames of diffuse radiance to accumulate. Shorter reacts faster.
    pub history: u32,
    /// Higher values select smaller world-space cells.
    pub scene_scale: f32,
}

impl Default for RaySettings3D {
    fn default() -> Self {
        Self {
            sun_shadows: false, local_shadows: false, occlusion: false, reflections: false, rtxgi: false, distance: 128., geometry_mib: 192,
            cache_mib: 40, history: 16, scene_scale: 32.,
        }
    }
}

impl RaySettings3D {
    pub fn enabled(self) -> bool { self.sun_shadows || self.local_shadows || self.occlusion || self.reflections || self.rtxgi }
    pub fn cache_entries(self) -> u32 {
        let entries = u64::from(self.cache_mib.min(160)) * (1 << 20) / 40;
        if entries < 65536 { 0 } else { 1 << entries.ilog2() }
    }
    pub fn reach(self) -> f32 {
        if self.distance.is_finite() { self.distance.clamp(1., 16384.) } else { Self::default().distance }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RayStatus3D {
    #[default]
    Off,
    Unsupported,
    Loading,
    NoGeometry,
    Ready,
    Limited,
}

/// Actual work submitted by the scene and the reason for any fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RayStats3D {
    pub backend: &'static str,
    pub gi_fallback: Option<&'static str>,
    /// True when the hardware reflection shader was submitted for at least one view.
    pub reflections: bool,
    pub reflection_fallback: Option<&'static str>,
    /// Shared primitive attributes used by GI and specular rays.
    pub hit_bytes: u64,
    /// Spatial caches and per-view screen history, in bytes.
    pub gi_bytes: u64,
    pub gi_entries: u32,
    /// Candidate secondary rays in this frame, before background rejection.
    pub gi_queries: u64,
    pub status: RayStatus3D,
    pub meshes: u32,
    pub instances: u32,
    pub triangles: u64,
    pub bytes: u64,
    pub pending: u32,
    pub skipped: u32,
    pub rebuilds: u64,
    pub refits: u64,
    pub sun_shadows: bool,
    pub local_shadows: bool,
    /// At least one view wrote occlusion from ray queries this frame.
    pub occlusion: bool,
    pub rtxgi: bool,
}

/// Of a frame two or three frames ago.
#[derive(Clone, Debug, PartialEq)]
pub struct Stats3D {
    pub rays: RayStats3D,
    pub reconstruction: ReconstructionStats,
    pub instances: u32,
    /// In all views, those that are in view and weren't hidden in the frame before, and those that were put off because they were.
    pub instances_seen: u32,
    pub instances_put_off: u32,
    pub clusters_tested: u32,
    pub clusters_hardware: u32,
    pub clusters_software: u32,
    /// Of all clusters that were drawn, those that came before anything was known of what this frame hides.
    pub clusters_first: u32,
    pub triangles: u32,
    /// Those of them that stand for the cubes of far plants, six for each brick of 64 cells.
    pub triangles_of_cubes: u32,
    /// Drawn clusters of individual plants, groups and canopy in views with culling counts on.
    pub vegetation_clusters: [u32; 3],
    /// Distinct atlas slots drawn per view, summed over the frame. A slot with a moving layer counts once.
    pub shadow_pages_drawn: u32,
    /// Overflow flags from the shadow draw lists, separate from camera geometry.
    pub shadow_overflow: u32,
    /// The pixel error that was drawn with, which a budget or full lists can make larger than the settings say. The
    /// largest of all views, up to `Settings3D::lod_distance`.
    pub error_px: f32,
    /// Some view has more triangles than its budget, and nothing in it may get coarser.
    pub over_budget: bool,
    pub water: crate::water::WaterStats,
    pub pages_resident: u32,
    pub pages_missing: u32,
    /// Of the missing geometry pages, those first requested by a shadow.
    pub shadow_geometry_missing: u32,
    /// Zero-based outer forest level, followed by near relief above six.
    pub forest_cut: u32,
    /// Those that are missing can't come: the geometry heap is as large as it may get and full of what is in use, or none of them is
    /// being read, as after a fault. A single frame may say so in the middle of a load.
    pub pages_stuck: bool,
    /// The bits of the `C_OVERFLOW` counter: 1 nodes, 2 clusters, 4 visible clusters.
    pub overflow: u32,
    pub hardware: HardwareRaster,
    pub software: SoftwareRaster,
    /// Of the first view, while it has [`View3D::count_culling`] or shows [`DebugView::Culling`].
    pub left_out: Option<Culled3D>,
    /// Milliseconds a step, by [`frame::Step::name`](crate::frame::Step::name). Empty without timestamps.
    pub gpu_ms: Vec<(&'static str, f32)>,
    /// Strands submitted to the hair pass across the views of the last frame.
    pub hair_strands: u32,
    /// What some of the steps consist of, such as `lighting: drawing`. It is in `gpu_ms` as well, so it isn't to be added to that.
    pub gpu_parts: Vec<(&'static str, f32)>,
    /// How much work the light of a pixel is, while `light_counts` of [`trial`](crate::trial) is on.
    pub light_counts: Vec<LightCount>,
    pub light_probes: u32,
    /// How many of them are still to be drawn, and how many reflection probes. 0 too while nothing can be drawn, because
    /// there are more than four views, which leave no shadows of the sun for them.
    pub light_probes_left: u32,
    /// How often light probes are still drawn at most. It falls with each one that is drawn and rises only when the light or
    /// the world has changed. If it doesn't fall for long, the probes begin again and again.
    pub light_probe_steps: u32,
    /// How far the light of the light probes is, from 0 to 1.
    pub light_probe_share: f32,
    /// Cube faces that were drawn for them ahead of the last frame.
    pub light_probe_faces: u32,
    /// Shadows may still get finer or appear, because they are drawn within `Settings3D::shadow_work_limit`. So it is while
    /// anything moves too. Whoever compares pictures, or shows a level only when it is complete, waits for `false`.
    pub shadows_waiting: bool,
}

impl Stats3D {
    /// Milliseconds of the GPU that culling for the camera takes, with the depth pyramid that it reads. Zero without timestamps.
    pub fn culling_ms(&self) -> f32 {
        let is_culling = |name: &str| ["reset arguments", "instance cull", "node cull", "cluster cull", "args after", "hzb"].iter().any(|start| name.starts_with(start));
        self.gpu_ms.iter().filter(|(name, _)| is_culling(name)).map(|(_, ms)| ms).sum()
    }

    /// What culling counted, with a name for each.
    pub fn culled(&self) -> [(&'static str, u32); 8] {
        [
            ("instances", self.instances),
            ("instances seen", self.instances_seen),
            ("instances put off", self.instances_put_off),
            ("clusters tested", self.clusters_tested),
            ("clusters drawn", self.clusters_hardware + self.clusters_software),
            ("clusters drawn first", self.clusters_first),
            ("triangles", self.triangles),
            ("triangles of cubes", self.triangles_of_cubes),
        ]
    }
}

impl Default for Stats3D {
    fn default() -> Self {
        Self {
            rays: RayStats3D::default(),
            reconstruction: ReconstructionStats::default(),
            instances: 0,
            instances_seen: 0,
            instances_put_off: 0,
            clusters_tested: 0,
            clusters_hardware: 0,
            clusters_software: 0,
            clusters_first: 0,
            triangles: 0,
            triangles_of_cubes: 0,
            vegetation_clusters: [0; 3],
            shadow_pages_drawn: 0,
            shadow_overflow: 0,
            error_px: 0.0,
            over_budget: false,
            water: Default::default(),
            pages_resident: 0,
            pages_missing: 0,
            shadow_geometry_missing: 0,
            forest_cut: 0,
            pages_stuck: false,
            overflow: 0,
            hardware: HardwareRaster::VertexPulling,
            software: SoftwareRaster::Off,
            left_out: None,
            gpu_ms: vec![],
            hair_strands: 0,
            gpu_parts: vec![],
            light_counts: vec![],
            light_probes: 0,
            light_probes_left: 0,
            light_probe_steps: 0,
            light_probe_share: 0.0,
            light_probe_faces: 0,
            shadows_waiting: false,
        }
    }
}

/// Something that is counted for each pixel that light falls on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightCount {
    pub name: &'static str,
    pub mean: f32,
    /// 95 % of the pixels have this many or fewer.
    pub nearly_all: u32,
    /// No pixel has more, up to 511.
    pub most: u32,
}

/// Asks [`Render3D::picked`](crate::Render3D::picked) for the answer of one pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PickTicket(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickAnswer {
    /// Ask again in the next frame.
    Pending,
    /// The sky, a pixel outside the view, or a ticket that was already answered.
    Nothing,
    Hit(Pick3D),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick3D {
    /// `GpuInstance::entity` of what is there.
    pub entity: u32,
    /// Place in [`RenderWorld3D::instances`] when the pick was drawn.
    pub instance: u32,
    /// In world space, on the surface under the pixel.
    pub position: Vec3,
    pub normal: Vec3,
    /// The strand on the surface when the viewport asks to pick hair.
    pub strand: Option<StrandAt>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StrandAt {
    pub number: u32,
    /// The share from the root to the tip in the groom, even when the strand has been cut.
    pub along: f32,
}

/// Runs the page reads of the streamer somewhere else than on the render thread.
pub trait PageJobs: Send + Sync {
    /// Runs `job` once, soon, on any thread. It must not wait for it.
    fn start(&self, job: Box<dyn FnOnce() + Send>);
}

/// Keeps the light of light probes between two runs, also while it isn't finished. Each volume has a name of its own, which
/// changes with the volume and with the light that reaches it. A game keeps it on the disk.
pub trait LightStore: Send + Sync {
    /// What was saved under this name. Called on the render thread, and in every frame again while the light is on its way.
    fn load(&self, name: &[u8]) -> KeptLight;
    /// Takes the place of what had this name. Called on any thread.
    fn save(&self, name: &[u8], light: Vec<u8>);
    /// Whether it keeps what is saved. If not, nothing is read back from the card for it.
    fn saves(&self) -> bool {
        true
    }
}

/// The answer of a [`LightStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeptLight {
    There(Vec<u8>),
    /// A browser is still fetching it.
    OnItsWay,
    Missing,
}

impl PageJobs for Arc<WorkScheduler> {
    fn start(&self, job: Box<dyn FnOnce() + Send>) {
        static READS: AtomicU64 = AtomicU64::new(0);
        let key = format!("nanite-page-{}", READS.fetch_add(1, Ordering::Relaxed));
        let work = move |_| {
            job();
            Ok(())
        };
        WorkScheduler::start(self, key, "Streaming geometry", work, None, false);
    }
}

/// Reads on the caller's thread, for tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct InlineJobs;

impl PageJobs for InlineJobs {
    fn start(&self, job: Box<dyn FnOnce() + Send>) {
        job();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_takes_no_more_memory_than_browsers_give() {
        for settings in [Settings3D::low(), Settings3D::balanced(), Settings3D::high()] {
            let page = settings.clone().in_a_browser();
            let shadows = u64::from(page.shadow_pool[0]) * u64::from(page.shadow_pool[1]) * 4;
            assert!(page.geometry_heap_bytes + page.texture_budget_bytes + shadows <= 576 << 20);
            // Everything else stays as it was asked for, and nothing gets more.
            assert_eq!((page.threshold_px, page.triangle_budget), (settings.threshold_px, settings.triangle_budget));
            assert!(page.texture_budget_bytes <= settings.texture_budget_bytes);
        }
        assert_eq!(Settings3D::low().in_a_browser(), Settings3D::low());
    }

    #[test]
    fn every_preset_has_the_daylight_of_landscapes() {
        for settings in [Settings3D::low(), Settings3D::balanced(), Settings3D::high()] {
            assert_ne!(settings.landscape_light, LandscapeLight::Basic);
            assert!(settings.auto_exposure, "the exposure of landscapes comes with the automatic one");
        }
    }

    #[test]
    fn a_render_world_crosses_threads() {
        fn crosses<T: Send + Sync>() {}
        crosses::<RenderWorld3D>();
    }

    #[test]
    fn debug_views_are_found_by_name() {
        for view in DebugView::ALL {
            assert_eq!(DebugView::from_name(view.name()), Some(view));
        }
        assert_eq!(DebugView::from_name("freeze_culling"), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn page_jobs_run_on_the_scheduler() {
        let jobs: Arc<dyn PageJobs> = Arc::new(WorkScheduler::new(2));
        let (done, ended) = std::sync::mpsc::channel();
        for page in 0..8 {
            let done = done.clone();
            jobs.start(Box::new(move || done.send(page).unwrap()));
        }
        drop(done);
        let mut pages: Vec<i32> = ended.iter().collect();
        pages.sort_unstable();
        assert_eq!(pages, (0..8).collect::<Vec<_>>());
    }
}
