//! Scene components for 3D: meshes, blocks, lights, cameras and sound. Those of the physics world come
//! from [`physics3d`](crate::physics3d).
//!
//! The fields and defaults are the contract. Angles are degrees, lengths metres. `registry` has what a
//! document calls them, `snapshot` how a snapshot keeps them, and `shapes` gives blocks and meshes their
//! colliders.

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

pub use crate::assets3d::AssetPath;
use crate::blockout3d::{BlockShape, BlockSpec, RoomOpening, RoomSide};
use crate::core::Color;
use crate::graphics::Card;
use crate::graphics::gpu::{Backend, DeviceType};
use crate::nature::{Happenings, SurfaceType};
pub use crate::nature::{Path3D, PathCorners3D, River3D, Water3D, WaterShape3D};
pub use crate::physics3d::{
    BlockCollider3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, Joint3D, JointKind3D, RigidBody3D,
    SpringArm3D, TerrainCollider3D,
};
pub use crate::render3d::{GiMode, Projection3D};
use crate::physics3d::{Physics3D, place};
use crate::render3d::Settings3D;
use crate::render3d::look::fov_of;
use crate::render3d::nanite::{PlantKind, PlantSway};
use crate::scene::{Component, Context, EntityId, World};

mod anatomy;
mod animator;
mod attachment;
mod audio_area;
mod beds;
mod breaking;
mod camera;
pub(crate) mod day;
mod preset;
mod environment;
mod ground;
mod growth;
mod growth_plants;
mod ruin;
mod help;
mod landscape;
mod limbs;
mod locomotion;
mod look;
mod made;
mod material;
mod measures;
mod particles;
mod plant_field;
mod plant_kind;
mod ragdoll;
mod registry;
mod path_meshes;
pub(crate) mod sections;
mod paths;
mod holes;
mod tubes;
mod floor_plan;
mod block_mesh;
mod buildings;
mod kit;
mod roads;
mod shores;
mod survey;
mod scatter;
mod shapes;
mod snapshot;
mod soft_motion;
mod wear;
mod steps;
mod streaming;
mod terrain;
mod volume;
#[cfg(test)]
mod tests;
mod nav_mesh;
mod outfit;
mod nav_mesh_agent;

pub use anatomy::Anatomy;
pub use audio_area::{AudioArea3D, AudioAreaReverb3D, AudioAreaShape3D, AudioReverbPreset3D};
pub(crate) use animator::{ShapeOverrides3D, ShapePose};
pub use animator::{
    AnimationEnds3D, AnimationEvents3D, Animator3D, ClipEvent3D, Poses, Rigs3D, preview_rig, provide_events, provide_rig, provide_rig_with,
};
pub use environment::{
    Environment3D, EnvironmentBloom3D, EnvironmentExposure3D, EnvironmentFog3D, EnvironmentGi3D, EnvironmentGrading3D, EnvironmentSky3D,
};
pub use day::{DayPhase, sun_height};
pub use preset::{FieldSet3D, between, eased};
pub use attachment::{BoneAttachment3D, attach_to_bone, bone_place};
pub(crate) use breaking::{Cooked as CookedFragments, Puff, pieces_of};
pub use breaking::{Breakable3D, ChunkHit3D, Cut3D, CutRemoved3D, Look3D, Pieces3D, cut_pieces_of, cut_replaces_block, model_before_cuts};
#[cfg(not(target_arch = "wasm32"))]
pub use breaking::{Cause3D, Trial3D, base_cuts_of, cut_problem, cuts_of, ruin_of};
pub(crate) use camera::{active_camera, jumps};
pub use camera::{CameraAim3D, CameraAims3D, CameraFade3D, SeenView3D};
pub(crate) use ground::{GroundAsked, up_at};
pub use ground::{Terrain3D, GroundFrame, TerrainEditLayer3D, TerrainLayer3D, GroundMasks3D, GroundPaint, GroundPart3D, GroundUnder, MAX_TERRAIN_EDIT_LAYERS, PixelRect};
pub use growth::{Growth3D, GrowthFile3D, GrowthStatus, Growths3D, Shown3D, painted_parts};
pub use ruin::{Ruin3D, RuinSummary};
pub(crate) use growth::takes_growth;
pub use help::field_help;
pub use limbs::{FootPlacement3D, Limbs3D};
pub use locomotion::{Goal3D, Locomotion3D, LocomotionChanges3D, LocomotionEnds3D, LocomotionState3D, Locomotions3D};
pub use look::LookFiles3D;
pub(crate) use look::{LookFile, LookKind, answer_the_storm, gloom, look_files};
pub use made::made_of;
pub use material::{
    Displacement3D, LayerFrom3D, Material3D, MaterialField3D, MaterialBrushed3D, MaterialCoat3D, MaterialDetail3D, MaterialDisplacement3D, MaterialEmission3D,
    MaterialFabric3D, MaterialGlass3D, MaterialLayer3D, MaterialMaps3D, MaterialSheer3D, MaterialSkin3D, MaterialWeather3D, Materials3D, Weave3D,
};
pub use measures::field_measure;
pub(crate) use made::{collider_made_of, made_of_painted};
pub use particles::{ParticleBlend3D, ParticleEmitter3D, ParticleLands3D, ParticleLook3D, ParticleShape3D};
pub use plant_field::{PlantField3D, PlantGround3D, PlantPaint, Plants3D};
pub use plant_kind::{Block, Placed, PlantKind3D, Sown};
#[cfg(test)]
pub(crate) use ragdoll::tests::rig as somebody_for_tests;
pub use ragdoll::{Ragdoll3D, RagdollChanges3D, RagdollShape, RagdollState3D, Ragdolls3D, ragdoll_shapes};
pub(crate) use registry::register;
pub use path_meshes::{PathMesh3D, PathMeshFit3D, PathSide3D, show_path_meshes, tight_path_meshes};
pub use paths::{has_path_geometry, limit_path_sections, path_issues, road_junctions, show_path_geometry};
pub(crate) use path_meshes::{PathPart3D, PathMeshes, update as lay_path_meshes};
pub use holes::{HoleShape3D, TerrainHole3D};
pub use tubes::Tube3D;
pub use floor_plan::{FloorPlan3D, Opening3D, RoofShape3D};
pub use block_mesh::BlockMesh3D;
pub use buildings::{FLOOR_PLAN_PART_TAG, building_section, end_building_preview, floor_plan, has_buildings, invalid_openings, invalid_plan, prepare_buildings, preview_block, preview_plan, stairs_in, show_buildings};
pub(crate) use buildings::{BuildingCollider3D, BuildingPart3D, building_materials, building_recipe, cached_building_materials, previews_building};
pub use kit::KitPiece3D;
pub use roads::Road3D;
pub use shores::{Depth3D, Near3D, Shore3D, Shores3D};
pub use survey::{Spot3D, Survey3D};
pub use scatter::{KNEE, Scatter3D, ScatterCollision3D, ScatterShape3D, ScatterSide3D};
pub use shapes::{MeshShapes3D, block_tree, provide_collision};
#[cfg(feature = "nanite")]
pub(crate) use shapes::{GrowthMaterials, forget_unused, provide_shape, shape_of_mesh, wanted_of_meshes};
pub use snapshot::register_snapshot_codecs;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use soft_motion::{SOFTENED, soften};
pub(crate) use soft_motion::SoftBodyMotion3D;
pub use soft_motion::{MotionTrial3D, SoftBuild3D, SoftMotion3D, SoftMotions3D, SoftRegion3D, TrialPart3D};
pub use steps::{Footsteps3D, FootstepSound3D, Steps3D};
pub use streaming::{Area3D, Streaming3D};
pub use wear::{MOST_EFFECTS, MaterialWear3D, WearEffect3D, WearPreset3D};
pub use landscape::{CoverKind3D, GroundCover3D, Landscape3D, StandHabitat3D, TreeStand3D};
pub use terrain::{HeightLayerInputs, PreparedHeightLayer, TerrainHeights3D};
pub(crate) use terrain::{Site, TerrainLook, TerrainStack, sites_in};
pub use volume::{EnvironmentPresets3D, EnvironmentVolume3D};
pub(crate) use volume::{VolumeNow, with_volumes};
pub(crate) use volume::wrong_value;
pub use nav_mesh::{NavMesh3D, NavMeshes3D};
pub use outfit::{Garment3D, GarmentCoverage, GarmentFile, GarmentSlot, Garments3D, Outfit3D, OutfitFile, Support3D, take_off, wear, worn};
pub use nav_mesh_agent::{NavigationChanges3D, NavigationState3D, NavMeshAgent3D, NavMeshAgents3D};

/// How a [`Mesh3D`] participates in shadow maps and cameras.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CastShadows3D {
    /// Drawn in cameras, reflections, and light probes, and casts shadows.
    #[default]
    On,
    /// Drawn without casting shadows.
    Off,
    /// Casts shadows without being drawn in cameras, reflections, or light probes.
    Only,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mesh3D {
    /// The model. `street.glb#Lamp` takes one part of a file.
    pub asset: AssetPath,
    /// Whether it casts shadows (`on`, `off`, or `only`).
    pub cast_shadows: CastShadows3D,
    /// Whether it is drawn. Its collider stays either way.
    pub visible: bool,
    /// How coarse it may be drawn, in powers of two: 1 allows twice the error, -1 half of it.
    pub lod_bias: f32,
    /// Multiplies the colour of all its materials.
    pub tint: Color,
    /// How it moves in the wind: as grass, as a bush or as a tree. Without one it stands still.
    pub wind: WindKind3D,
    /// How far `wind` moves it, from 0 for not at all to 4. 1 is usual, 2 twice as far.
    pub sway: f32,
}

impl Mesh3D {
    /// How the wind moves it, if it does.
    pub fn plant(&self) -> Option<PlantSway> {
        PlantSway::new(self.wind.kind()?, self.sway)
    }
}

impl Default for Mesh3D {
    fn default() -> Self {
        Self {
            asset: AssetPath::default(),
            cast_shadows: CastShadows3D::On,
            visible: true,
            lod_bias: 0.0,
            tint: Color::WHITE,
            wind: WindKind3D::None,
            sway: 1.0,
        }
    }
}

/// How a mesh moves in the wind of the [`Weather`](crate::nature::Weather). Each kind is a cook of its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindKind3D {
    /// It stands still.
    #[default]
    None,
    /// Blades that bend from the ground up.
    Grass,
    /// Branches from the ground on.
    Bush,
    /// A trunk that hardly moves, with branches.
    Tree,
}

impl WindKind3D {
    fn kind(self) -> Option<PlantKind> {
        match self {
            Self::None => None,
            Self::Grass => Some(PlantKind::Grass),
            Self::Bush => Some(PlantKind::Bush),
            Self::Tree => Some(PlantKind::Tree),
        }
    }
}

/// The `shape` of a [`PrototypeBlock3D`], in the order of [`BlockShape`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlockKind3D {
    #[default]
    Box,
    Sphere,
    Cylinder,
    Capsule,
    Wedge,
    LinearStairs,
    CurvedStairs,
    Archway,
    DoorwayWall,
    WindowWall,
    HollowRoom,
    Corridor,
    Pillar,
}

/// What a block does to the blocks it overlaps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlockCsg3D {
    #[default]
    None,
    Subtract,
    Union,
}

/// A block of the prototype kit. A shape ignores the fields it has no use for, so switching to another
/// shape and back loses nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrototypeBlock3D {
    /// What the block looks like. The other fields that a shape has no use for do nothing.
    pub shape: BlockKind3D,
    /// Metres along x, y and z.
    pub size: Vec3,
    /// Name of a prototype material, such as `orange` or `putty`.
    pub material: String,
    /// What it is made of. Its weight, its grip, the sound of a step on it and how it looks in the rain go by that. `Auto`
    /// goes by a word in the name of the material.
    #[serde(default)]
    pub surface: SurfaceType,
    /// Whether things bump into it.
    pub collision: bool,
    /// How many steps stairs have.
    pub steps: u16,
    /// Stairs with room below. Without it they are solid down to the ground.
    pub open_below: bool,
    /// How many sides everything round has.
    pub sides: u16,
    /// Metres. How thick the walls of an archway, room or corridor are, and how high a pillar's base and capital.
    pub thickness: f32,
    /// x, y, width and height of a hole, from the middle of the wall's bottom edge. A room has it in its
    /// front wall, unless it has no width or height.
    pub opening: Vec4,
    /// The hole in the back wall of a room, seen from outside. Without a width there is none, as in the other walls.
    pub opening_back: Vec4,
    /// The hole in the left wall of a room.
    pub opening_left: Vec4,
    /// The hole in the right wall of a room.
    pub opening_right: Vec4,
    /// The hole in the floor of a room. Its x counts from the middle and its y from the front wall to the back.
    pub opening_floor: Vec4,
    /// The hole in the ceiling of a room, measured as in the floor.
    pub opening_ceiling: Vec4,
    /// How far curved stairs turn, in degrees.
    pub angle: f32,
    /// Inner radius of curved stairs, in metres.
    pub radius: f32,
    /// Cuts this block out of those it overlaps, or joins it with them.
    pub csg: BlockCsg3D,
}

impl Default for PrototypeBlock3D {
    fn default() -> Self {
        Self {
            shape: BlockKind3D::Box,
            size: Vec3::ONE,
            material: "putty".into(),
            surface: SurfaceType::Auto,
            collision: true,
            steps: 8,
            open_below: false,
            sides: 32,
            thickness: 0.3,
            opening: Vec4::new(0.0, 0.0, 1.0, 2.0),
            opening_back: Vec4::ZERO,
            opening_left: Vec4::ZERO,
            opening_right: Vec4::ZERO,
            opening_floor: Vec4::ZERO,
            opening_ceiling: Vec4::ZERO,
            angle: 90.0,
            radius: 1.0,
            csg: BlockCsg3D::None,
        }
    }
}

impl PrototypeBlock3D {
    /// The block its mesh, collider and distance function are made from.
    pub fn spec(&self) -> BlockSpec {
        let walls = [
            (RoomSide::Front, self.opening),
            (RoomSide::Back, self.opening_back),
            (RoomSide::Left, self.opening_left),
            (RoomSide::Right, self.opening_right),
            (RoomSide::Floor, self.opening_floor),
            (RoomSide::Ceiling, self.opening_ceiling),
        ];
        let Self { steps, sides, thickness, opening, angle, radius, open_below: open, .. } = *self;
        let shape = match self.shape {
            BlockKind3D::Box => BlockShape::Box,
            BlockKind3D::Sphere => BlockShape::Sphere { sides },
            BlockKind3D::Cylinder => BlockShape::Cylinder { sides },
            BlockKind3D::Capsule => BlockShape::Capsule { sides },
            BlockKind3D::Wedge => BlockShape::Wedge,
            BlockKind3D::LinearStairs => BlockShape::LinearStairs { steps, open },
            BlockKind3D::CurvedStairs => BlockShape::CurvedStairs { steps, angle, inner_radius: radius, open },
            BlockKind3D::Archway => BlockShape::Archway { thickness, sides },
            BlockKind3D::DoorwayWall => BlockShape::DoorwayWall { opening },
            BlockKind3D::WindowWall => BlockShape::WindowWall { opening },
            BlockKind3D::HollowRoom => BlockShape::HollowRoom {
                thickness,
                openings: walls
                    .into_iter()
                    .filter(|(_, opening)| opening.z > 0.0 && opening.w > 0.0)
                    .map(|(side, opening)| RoomOpening { side, opening })
                    .collect(),
            },
            BlockKind3D::Corridor => BlockShape::Corridor { thickness },
            BlockKind3D::Pillar => BlockShape::Pillar { sides, base: thickness, capital: thickness },
        };
        BlockSpec { shape, size: self.size }
    }
}

/// Shines along the entity's -Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DirectionalLight3D {
    /// Colour of the light.
    pub color: Color,
    /// Brightness in lux. The sun at noon has 90,000.
    pub illuminance: f32,
    /// Degrees. How large it looks in the sky, which softens its shadows.
    pub angular_size: f32,
    /// Whether things throw shadows in it.
    pub cast_shadows: bool,
}

impl Default for DirectionalLight3D {
    fn default() -> Self {
        Self { color: Color::WHITE, illuminance: 90_000.0, angular_size: 0.53, cast_shadows: true }
    }
}

/// Shines in every direction.
///
/// Light probes take everything that glows within 30 cm of a lit lamp for its shade or its glass. It looks bright, but only the
/// lamp lights the room. A screen or a sign that should light the room itself needs more distance from a lamp than that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OmniLight3D {
    /// Colour of the light.
    pub color: Color,
    /// Brightness in candela.
    pub intensity: f32,
    /// Metres after which it has no effect.
    pub range: f32,
    /// Metres. A larger lamp has softer shadows and larger highlights.
    pub source_radius: f32,
    /// Whether things throw shadows in it. Every lamp with shadows costs time.
    pub cast_shadows: bool,
}

impl Default for OmniLight3D {
    fn default() -> Self {
        Self { color: Color::WHITE, intensity: 800.0, range: 10.0, source_radius: 0.05, cast_shadows: false }
    }
}

/// Shines along the entity's -Z.
///
/// Light probes take everything that glows within 30 cm of a lit lamp for its shade or its glass. It looks bright, but only the
/// lamp lights the room. A screen or a sign that should light the room itself needs more distance from a lamp than that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpotLight3D {
    /// Colour of the light.
    pub color: Color,
    /// Brightness in candela.
    pub intensity: f32,
    /// Metres after which it has no effect.
    pub range: f32,
    /// Metres. A larger lamp has softer shadows and larger highlights.
    pub source_radius: f32,
    /// Whether things throw shadows in it. Every lamp with shadows costs time.
    pub cast_shadows: bool,
    /// Degrees from the axis to where the light starts to fall off.
    pub inner_angle: f32,
    /// Degrees from the axis to where the light ends.
    pub outer_angle: f32,
}

impl Default for SpotLight3D {
    fn default() -> Self {
        Self {
            color: Color::WHITE,
            intensity: 800.0,
            range: 10.0,
            source_radius: 0.05,
            cast_shadows: false,
            inner_angle: 20.0,
            outer_angle: 35.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sky3D {
    #[default]
    Atmosphere,
    Color,
    None,
}

/// Light that comes back from surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Gi3D {
    /// As the quality says.
    #[default]
    Auto,
    Off,
    Sky,
    Probes,
}

impl Gi3D {
    /// `None` for [`Auto`](Self::Auto).
    pub fn mode(self) -> Option<GiMode> {
        match self {
            Self::Auto => None,
            Self::Off => Some(GiMode::Off),
            Self::Sky => Some(GiMode::Sky),
            Self::Probes => Some(GiMode::Probes),
        }
    }
}

/// A saved preference. Auto inherits the project or preset. Native explicitly
/// returns to Horizon's anti-aliasing and render scale on this view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Upscaling3D {
    #[default]
    Auto,
    Native,
    Dlaa,
    DlssQuality,
    DlssBalanced,
    DlssPerformance,
    DlssUltraPerformance,
    NisSharpen,
    NisQuality,
    NisPerformance,
    MetalFxQuality,
    MetalFxPerformance,
    MetalFxDenoised,
    MetalFxDenoisedPerformance,
    MetalFxSpatial,
    MetalFxSpatialPerformance,
}

impl Upscaling3D {
    pub fn uses_nis(self) -> bool {
        matches!(self, Self::NisQuality | Self::NisPerformance | Self::NisSharpen)
    }

    pub fn uses_temporal_metal_fx(self) -> bool {
        matches!(self, Self::MetalFxQuality | Self::MetalFxPerformance | Self::MetalFxDenoised | Self::MetalFxDenoisedPerformance)
    }

    pub fn uses_dlss(self) -> bool {
        matches!(self,Self::Dlaa | Self::DlssQuality | Self::DlssBalanced | Self::DlssPerformance | Self::DlssUltraPerformance)
    }

    pub fn apply(self, settings: &mut Settings3D) {
        use crate::render3d::{DlssQuality as Q, MetalFxMode as M, MetalFxQuality as F, Reconstruction3D as R};
        settings.reconstruction = match self {
            Self::Auto => return,
            Self::Native => R::Native,
            Self::NisQuality => R::Nis(crate::render3d::NisMode::Quality),
            Self::NisPerformance => R::Nis(crate::render3d::NisMode::Performance),
            Self::NisSharpen => R::Nis(crate::render3d::NisMode::Sharpen),
            Self::Dlaa => R::Dlss(Q::Dlaa),
            Self::DlssQuality => R::Dlss(Q::Quality),
            Self::DlssBalanced => R::Dlss(Q::Balanced),
            Self::DlssPerformance => R::Dlss(Q::Performance),
            Self::DlssUltraPerformance => R::Dlss(Q::UltraPerformance),
            Self::MetalFxQuality => R::MetalFx(M::Temporal, F::Quality),
            Self::MetalFxPerformance => R::MetalFx(M::Temporal, F::Performance),
            Self::MetalFxDenoised => R::MetalFx(M::Denoised, F::Quality),
            Self::MetalFxDenoisedPerformance => R::MetalFx(M::Denoised, F::Performance),
            Self::MetalFxSpatial => R::MetalFx(M::Spatial, F::Quality),
            Self::MetalFxSpatialPerformance => R::MetalFx(M::Spatial, F::Performance),
        };
    }
}

/// Something that the quality turns on or off, unless somebody says it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Switch3D {
    /// As the quality says.
    #[default]
    Auto,
    On,
    Off,
}

impl Switch3D {
    pub fn or(self, otherwise: bool) -> bool {
        match self {
            Self::Auto => otherwise,
            Self::On => true,
            Self::Off => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Exposure3D {
    #[default]
    Auto,
    Manual,
}

/// How much of the graphics card a scene is meant to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Quality3D {
    /// What suits the graphics card, see [`for_card`](Self::for_card).
    #[default]
    Auto,
    Performance,
    Balanced,
    Quality,
    /// For pictures that may take their time: `Quality` at the finest detail there is.
    Cinematic,
}

impl Quality3D {
    /// Bytes on the card for meshes at most. All of it is taken at once, also for a scene of ten blocks, and what
    /// doesn't fit is streamed. The renderer's highest settings ask for 2 GB, which is all a whole scene should need.
    const MESH_ROOM: u64 = 512 << 20;

    /// What a game begins with on this card. Never `Cinematic`, which is not made for playing.
    ///
    /// The memory says best what a card is for: one with less than 4 GB is small or old, and one with 16 GB is among the
    /// fastest. A graphics unit inside a processor gets `Performance`, except in a Mac, where it is as fast as a card.
    pub fn for_card(card: &Card) -> Self {
        // Drivers keep a little of the memory for themselves.
        const GB: u64 = 950 << 20;
        match (card.kind, card.memory) {
            _ if card.backend == Backend::Metal => Self::Balanced,
            (DeviceType::DiscreteGpu, Some(memory)) if memory < 4 * GB => Self::Performance,
            (DeviceType::DiscreteGpu, Some(memory)) if memory >= 16 * GB => Self::Quality,
            (DeviceType::DiscreteGpu, _) => Self::Balanced,
            // Browsers don't say what they draw with.
            (DeviceType::Other, _) if card.backend == Backend::BrowserWebGpu => Self::Balanced,
            _ => Self::Performance,
        }
    }

    /// What meshes may take on this card if a scene needs it, whatever its quality leaves them. 0 where that is all.
    ///
    /// A card with 6 GB has room for as much as `Quality` takes beside everything else of a scene. Nothing of it is taken before
    /// a scene has filled the rest, and without it such a scene is drawn coarser.
    pub fn mesh_room(card: &Card) -> u64 {
        const LARGE: u64 = 6 * (950 << 20);
        // Streaming grows the pool in response to demand. Keep at most one
        // sixteenth of the initial Metal working-set headroom for geometry.
        // Round down in 128 MiB steps. Never reduce the scene's chosen quality.
        if card.backend == Backend::Metal && let Some(budget) = card.unified {
            let step = 128 << 20;
            let room = (budget.headroom() / 16 / step * step).min(Self::MESH_ROOM);
            return if room > 256 << 20 { room } else { 0 };
        }
        let is_large = card.kind == DeviceType::DiscreteGpu && card.memory.is_some_and(|memory| memory >= LARGE);
        if is_large { Self::MESH_ROOM } else { 0 }
    }

    /// `None` for [`Auto`](Self::Auto).
    pub fn settings(self) -> Option<Settings3D> {
        Some(match self {
            Self::Auto => return None,
            Self::Performance => Settings3D::low(),
            Self::Balanced => Settings3D::balanced(),
            Self::Quality => Settings3D::high(),
            Self::Cinematic => {
                Settings3D {
                    threshold_px: 0.5,
                    triangle_budget: 0,
                    lod_distance: 0.0,
                    foliage: 2.5,
                    landscape_light: crate::render3d::LandscapeLight::Cinematic,
                    ..Settings3D::high()
                }
            }
        })
    }

    /// Puts everything that costs time or memory into `settings`. How the card draws, what is looked at and what an
    /// exposure is stay as they are, and what is off in `settings` stays off.
    pub(crate) fn apply(self, settings: &mut Settings3D) {
        let Some(own) = self.settings() else { return };
        self.detail(settings);
        self.shadows(settings);
        self.textures(settings);
        self.foliage(settings);
        self.fog(settings);
        settings.landscape_light = own.landscape_light;
        settings.render_scale = own.render_scale;
        settings.gi = own.gi;
        settings.glass_layers = own.glass_layers;
        settings.light_probe_faces = own.light_probe_faces;
        settings.reflections &= own.reflections;
        settings.gtao &= own.gtao;
        settings.taa &= own.taa;
        settings.bloom &= own.bloom;
        settings.hair &= own.hair;
    }

    /// How finely meshes are drawn, and what they may take on the card.
    fn detail(self, settings: &mut Settings3D) {
        let Some(own) = self.settings() else { return };
        settings.threshold_px = own.threshold_px;
        settings.triangle_budget = own.triangle_budget;
        settings.lod_distance = own.lod_distance;
        settings.coarser_leaves = own.coarser_leaves;
        settings.geometry_heap_bytes = own.geometry_heap_bytes.min(Self::MESH_ROOM);
    }

    fn shadows(self, settings: &mut Settings3D) {
        let Some(own) = self.settings() else { return };
        settings.shadow_pool = own.shadow_pool;
        settings.shadow_page_limit = own.shadow_page_limit;
        settings.shadow_work_limit = own.shadow_work_limit;
    }

    fn textures(self, settings: &mut Settings3D) {
        settings.texture_budget_bytes = self.settings().map_or(settings.texture_budget_bytes, |own| own.texture_budget_bytes);
    }

    fn foliage(self, settings: &mut Settings3D) {
        settings.foliage = self.settings().map_or(settings.foliage, |own| own.foliage);
    }

    fn fog(self, settings: &mut Settings3D) {
        settings.fog_size = self.settings().map_or(settings.fog_size, |own| own.fog_size);
    }
}

/// Single values that go before the quality, for a menu in which a player sets them one by one. Everything is `Auto` or
/// `None` at first, which leaves it to the quality.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ByHand3D {
    /// How finely meshes are drawn: as finely as this quality does.
    pub detail: Quality3D,
    pub shadows: Quality3D,
    pub textures: Quality3D,
    /// How many plants there are. A scene's own `foliage_amount` still counts.
    pub foliage: Quality3D,
    pub fog: Quality3D,
    /// Pixels that are drawn for each one that is shown, along a side. From 0.25 to 1.
    pub render_scale: Option<f32>,
    pub gi: Gi3D,
    pub reflections: Switch3D,
    pub ambient_occlusion: Switch3D,
    pub contact_shadows: Switch3D,
    pub ray_shadows: Switch3D,
    pub ray_occlusion: Switch3D,
    pub ray_local_shadows: Switch3D,
    /// Continue unresolved reflections in the ray scene where supported.
    pub ray_reflections: Switch3D,
    pub rtxgi: Switch3D,
    pub upscaling: Upscaling3D,
    pub ray_reconstruction: Switch3D,
    pub dlss_model: crate::render3d::DlssModel,
    pub ray_model: crate::render3d::RayModel,
    pub nis_sharpness: Option<f32>,
    pub dynamic_vibrance: Option<f32>,
    pub saturation_boost: Option<f32>,
    pub ray_distance: Option<f32>,
    pub ray_geometry_mib: Option<u32>,
    pub ray_cache_mib: Option<u32>,
    pub ray_history: Option<u32>,
    pub ray_scene_scale: Option<f32>,
    pub antialiasing: Switch3D,
    pub bloom: Switch3D,
}

impl ByHand3D {
    pub(crate) fn apply(&self, settings: &mut Settings3D) {
        self.detail.detail(settings);
        self.shadows.shadows(settings);
        self.textures.textures(settings);
        self.foliage.foliage(settings);
        self.fog.fog(settings);
        settings.render_scale = self.render_scale.map_or(settings.render_scale, |scale| scale.clamp(0.25, 1.0));
        settings.gi = self.gi.mode().unwrap_or(settings.gi);
        settings.reflections = self.reflections.or(settings.reflections);
        settings.gtao = self.ambient_occlusion.or(settings.gtao);
        settings.contact_shadows = self.contact_shadows.or(settings.contact_shadows);
        settings.rays.sun_shadows = self.ray_shadows.or(settings.rays.sun_shadows);
        settings.rays.local_shadows = self.ray_local_shadows.or(settings.rays.local_shadows);
        settings.rays.occlusion = self.ray_occlusion.or(settings.rays.occlusion);
        if self.ray_occlusion == Switch3D::On && self.ambient_occlusion != Switch3D::Off { settings.gtao = true; }
        settings.rays.rtxgi = self.rtxgi.or(settings.rays.rtxgi);
        settings.rays.reflections = self.ray_reflections.or(settings.rays.reflections);
        if self.ray_reflections == Switch3D::On && self.reflections != Switch3D::Off { settings.reflections = true; }
        self.upscaling.apply(settings);
        settings.dlss.ray_reconstruction = self.ray_reconstruction.or(settings.dlss.ray_reconstruction);
        if self.dlss_model != Default::default() { settings.dlss.model = self.dlss_model; }
        if self.ray_model != Default::default() { settings.dlss.ray_model = self.ray_model; }
        if let Some(value) = self.nis_sharpness { settings.enhancements.sharpness = value; }
        if let Some(value) = self.dynamic_vibrance { settings.enhancements.vibrance = value; }
        if let Some(value) = self.saturation_boost { settings.enhancements.saturation_boost = value; }
        if let Some(distance) = self.ray_distance { settings.rays.distance = distance; }
        if let Some(limit) = self.ray_geometry_mib { settings.rays.geometry_mib = limit; }
        if let Some(limit) = self.ray_cache_mib { settings.rays.cache_mib = limit; }
        if let Some(frames) = self.ray_history { settings.rays.history = frames; }
        if let Some(scale) = self.ray_scene_scale { settings.rays.scene_scale = scale; }
        settings.taa = self.antialiasing.or(settings.taa);
        settings.bloom = self.bloom.or(settings.bloom);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToneMap3D {
    None,
    #[default]
    Aces,
    Agx,
    /// Only softens the brightest and changes no other colour, for a look that is graded by hand.
    Reinhard,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProbeRefresh3D {
    /// When it is placed or moved.
    #[default]
    Once,
    Always,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReflectionProbe3D {
    /// Metres. The box around the entity in which it counts.
    pub size: Vec3,
    /// Metres from the box's edge inwards over which it fades.
    pub blend: f32,
    /// When its picture is taken.
    pub refresh: ProbeRefresh3D,
    /// The higher one wins where boxes overlap.
    pub priority: i32,
}

impl Default for ReflectionProbe3D {
    fn default() -> Self {
        Self { size: Vec3::splat(10.0), blend: 1.0, refresh: ProbeRefresh3D::Once, priority: 0 }
    }
}

/// The outline of a [`FogVolume3D`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FogShape3D {
    #[default]
    Box,
    /// Fills `size`, so three different sizes give an ellipsoid.
    Sphere,
}

/// Fog in one place, such as mist over a pond or dust in a beam of light. It adds to the fog of the scene, and the sun, lamps and
/// shadows light it in the same way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FogVolume3D {
    /// Whether it fills a box, or a sphere that touches the sides of that box.
    pub shape: FogShape3D,
    /// Metres. The space around the entity that it fills. It turns and grows with the entity.
    pub size: Vec3,
    /// How thick the fog is, as `fog.density` of the environment. 0 for none.
    pub density: f32,
    /// Color of the fog itself. Lights shine in it with their own.
    pub color: Color,
    /// The part of the way from the edge to the middle over which it thins out, from 0 for a hard edge to 1.
    pub edge_fade: f32,
}

impl Default for FogVolume3D {
    fn default() -> Self {
        Self { shape: FogShape3D::Box, size: Vec3::new(10.0, 4.0, 10.0), density: 0.1, color: Color::WHITE, edge_fade: 0.25 }
    }
}

/// How the hair of one region of a head differs from the rest. Both are shares of what [`Hair3D`] says for the whole head.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HairRegion3D {
    /// From 0 for a bald region to 2. Up to 1 it is the share of the strands that are drawn, above that they are wider.
    pub density: f32,
    /// From 0.1 to 1.5. Hair that ends in a ponytail can be shorter, but not longer.
    pub length: f32,
}

impl Default for HairRegion3D {
    fn default() -> Self {
        Self { density: 1.0, length: 1.0 }
    }
}

/// Strands of hair on the head of a figure, beside its `Mesh3D` and `Animator3D`. They take the place of the hair cards of the model
/// with the qualities `cinematic`, `quality` and `balanced`, up to about 30 m from the camera. The cards still throw the shadow, and
/// they are the hair everywhere else. Every value can change at any time, and nothing has to be cooked again for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hair3D {
    /// A `.groom` file, which was made for the model. It names the bones that the strands follow and the material of the cards.
    pub groom: AssetPath,
    /// The color that the hair has as a whole in even light, near the roots.
    pub color: Color,
    /// The same toward the tips.
    pub tip_color: Color,
    /// How much darker the hair is where it grows out of the head, from 0 to 1. The scalp takes this color too.
    pub root_darkness: f32,
    /// How much strands differ from one another in their color, from 0 to 1.
    pub variation: f32,
    /// From 0 for dull hair to 1 for hair with narrow, bright highlights.
    pub gloss: f32,
    /// From 0 to 2. Up to 1 it is the share of the strands in the file, above that they are wider.
    pub density: f32,
    /// The share of the length in the file, from 0.1 to 1.5. Hair that ends in a ponytail keeps its length.
    pub length: f32,
    /// Millimeters across a strand at its root.
    pub thickness: f32,
    /// Millimeters across a strand at its tip.
    pub tip_thickness: f32,
    /// How far strands come together to locks toward their tips, from 0 for hair as it is in the file to 1.
    pub clumping: f32,
    /// How curly it is, from 0 for hair as it is in the file to 1.
    pub wave: f32,
    /// Meters from one wave to the next, from 0.02 to 1. Short ones are curls.
    pub wave_length: f32,
    /// How far strands stand off by themselves, from 0 to 1.
    pub frizz: f32,
    /// Hair that falls beside or over the face, and the short hairs above the forehead.
    pub fringe: HairRegion3D,
    pub crown: HairRegion3D,
    /// Above and behind the ears.
    pub sides: HairRegion3D,
    pub nape: HairRegion3D,
    /// The ponytail or braid, which is all hair that hangs from bones of its own.
    pub tail: HairRegion3D,
}

impl Default for Hair3D {
    fn default() -> Self {
        Self {
            groom: AssetPath::default(),
            color: Color::rgb8(60, 46, 37),
            tip_color: Color::rgb8(84, 64, 50),
            root_darkness: 0.35,
            variation: 0.3,
            gloss: 0.5,
            density: 1.0,
            length: 1.0,
            thickness: 0.12,
            tip_thickness: 0.05,
            clumping: 0.0,
            wave: 0.0,
            wave_length: 0.08,
            frizz: 0.0,
            fringe: HairRegion3D::default(),
            crown: HairRegion3D::default(),
            sides: HairRegion3D::default(),
            nape: HairRegion3D::default(),
            tail: HairRegion3D::default(),
        }
    }
}

/// Light that comes back from walls, floors and ceilings in a room or a street. A grid of probes keeps how much light arrives
/// everywhere in the box, so the sky no longer lights what is under a roof.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightProbeVolume3D {
    /// Metres. The box around the entity. Everything in it gets its light, also the walls at its edge.
    pub size: Vec3,
    /// Metres from one probe to the next.
    pub spacing: f32,
    /// Metres outside the box over which it fades.
    pub blend: f32,
    /// The higher one wins where boxes overlap.
    pub priority: i32,
}

impl Default for LightProbeVolume3D {
    fn default() -> Self {
        Self { size: Vec3::new(10.0, 4.0, 10.0), spacing: 1.0, blend: 0.5, priority: 0 }
    }
}

impl LightProbeVolume3D {
    /// How many probes it has. Each of them takes memory, and time until it has its light.
    pub fn count(&self) -> u64 {
        crate::render3d::gi::probe_counts(self.size, self.spacing).iter().map(|count| u64::from(*count)).product()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CameraProjection3D {
    #[default]
    Perspective,
    Orthographic,
}

/// Looks along the entity's -Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera3D {
    /// Vertical angle of view of a perspective camera, in degrees.
    pub fov: f32,
    /// Metres. Nothing closer than this is drawn.
    pub near: f32,
    /// Whether the game shows what it sees.
    pub active: bool,
    /// Things get smaller with distance, or keep their size.
    pub projection: CameraProjection3D,
    /// Metres from the bottom of the view to its top, for an orthographic camera.
    pub height: f32,
    /// Millimetres, as on a camera for 35 mm film: 24 for a wide view, 50 as the eye sees, 85 for a face. It stands in for `fov`,
    /// and without a number that counts.
    pub focal_length: Option<f32>,
    /// The f-number: 1.4 blurs much of what is out of focus and 16 hardly any. Without a number everything is sharp.
    pub aperture: Option<f32>,
    /// Metres to what is sharp, for a camera with an `aperture`.
    pub focus_distance: f32,
    /// The blades of the aperture, which give lamps out of focus their shape. 0 is round, and a shape needs 5.
    pub bokeh_blades: u32,
    /// The part of a frame for which the shutter is open, from 0 to 1. What moves is blurred along its way. Film has 0.5.
    pub motion_blur: f32,
    /// How much darker the corners are, from 0 to 1.
    pub vignette: f32,
    /// How far red and blue lie apart towards the edge of the image, from 0 to 1.
    pub chromatic_aberration: f32,
    /// How much dirt on the glass catches of what glows, from 0 to 1. It needs `bloom`.
    pub lens_dirt_intensity: f32,
    /// A texture that is bright where the lens is dirty. Without one there is dust, and spots that dried.
    pub lens_dirt_texture: AssetPath,
}

impl Default for Camera3D {
    fn default() -> Self {
        Self {
            fov: 70.0,
            near: 0.05,
            active: true,
            projection: CameraProjection3D::Perspective,
            height: 10.0,
            focal_length: None,
            aperture: None,
            focus_distance: 10.0,
            bokeh_blades: 0,
            motion_blur: 0.0,
            vignette: 0.0,
            chromatic_aberration: 0.0,
            lens_dirt_intensity: 0.0,
            lens_dirt_texture: AssetPath::default(),
        }
    }
}

impl Camera3D {
    /// As the renderer takes it.
    pub fn projection(&self) -> Projection3D {
        // Code can set what a document can't.
        let length = self.focal_length.filter(|length| *length > 0.0);
        match self.projection {
            CameraProjection3D::Perspective => Projection3D::Perspective { fov: length.map_or(self.fov, fov_of) },
            CameraProjection3D::Orthographic => Projection3D::Orthographic { height: self.height },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioBus3D {
    Music,
    #[default]
    Effects,
    Interface,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioRolloff3D {
    #[default]
    Linear,
    Logarithmic,
}

/// As `AudioSource2D`, with a place in 3D. It holds the path of its clip and no voice, so scenes that use
/// it load without the `audio` feature too.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioSource3D {
    /// The sound file.
    pub clip: AssetPath,
    /// The bus of the mixer it goes to.
    pub bus: AudioBus3D,
    /// 1 plays it as loud as the file is.
    pub volume: f32,
    /// 2 plays it twice as fast and an octave higher.
    pub pitch: f32,
    /// Starts again when it has ended.
    pub looping: bool,
    /// Starts with the scene, and not only when a script says so.
    pub autoplay: bool,
    /// Heard from where the entity is. Without it, equally loud everywhere.
    pub spatialize: bool,
    /// Metres up to which it has its full volume.
    pub min_distance: f32,
    /// Metres from which on it is silent.
    pub max_distance: f32,
    /// How it gets quieter with distance.
    pub rolloff: AudioRolloff3D,
    /// Seconds a started sound takes to come up from silence.
    pub fade_in: f32,
    /// Whole angle of the cone along -Z it is heard in. 360 for every direction.
    pub cone_angle: f32,
    /// How much walls between it and whoever listens muffle it, from 0 to 1.
    pub occlusion: f32,
    /// How much the room around whoever listens sends it back, from 0 to 1.
    pub reverb: f32,
}

impl Default for AudioSource3D {
    fn default() -> Self {
        Self {
            clip: AssetPath::default(),
            bus: AudioBus3D::Effects,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            autoplay: false,
            spatialize: true,
            min_distance: 1.0,
            max_distance: 40.0,
            rolloff: AudioRolloff3D::Linear,
            fade_in: 0.0,
            cone_angle: 360.0,
            occlusion: 1.0,
            reverb: 1.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioListener3D {
    /// Whether the game hears from here.
    pub active: bool,
}

impl Default for AudioListener3D {
    fn default() -> Self {
        Self { active: true }
    }
}

/// How far a camera or listener right below a [`SpringArm3D`] stands behind it, in the world. Physics says how long the
/// arm is, because something may be in the way. Without physics, as in an editor, it has its full length.
pub fn behind_the_pivot(world: &World, id: EntityId, interpolation: f32) -> Vec3 {
    let behind = || {
        let pivot = world.parent_of(id).flatten()?;
        let entity = world.entity(pivot)?;
        let kind = std::any::TypeId::of::<SpringArm3D>();
        let arm = entity.component_infos().find(|info| info.enabled && info.type_id == kind)?;
        let arm = world.component::<SpringArm3D>(arm.id)?;
        let physics = world.resources.get::<Physics3D>();
        let length = physics.and_then(|physics| physics.arm_length(pivot)).unwrap_or(arm.length.max(0.0));
        let (_, rotation, _) = world.interpolated_matrix(pivot, interpolation)?.to_scale_rotation_translation();
        Some(rotation.normalize() * Vec3::Z * length)
    };
    behind().unwrap_or(Vec3::ZERO)
}

/// Whether an entity is at the end of the arm it is right below, and not at its pivot.
pub(crate) fn hangs_on_an_arm(world: &World, id: EntityId) -> bool {
    world.get::<Camera3D>(id).is_some() || world.get::<AudioListener3D>(id).is_some()
}

/// Every one gives its entity a 3D pose if it has none.
macro_rules! placed {
    ($($name:ident),*) => {
        $(impl Component for $name {
            fn initialize(&mut self, ctx: &mut Context<'_>) {
                place(ctx);
            }
            fn stays_as_it_is(&self) -> bool {
                true
            }
        })*
    };
}
placed!(
    Material3D, TerrainEditLayer3D, TerrainLayer3D, DirectionalLight3D, OmniLight3D, SpotLight3D, ReflectionProbe3D,
    LightProbeVolume3D, EnvironmentVolume3D, FogVolume3D, Hair3D, Garment3D, Outfit3D, PlantKind3D, ParticleEmitter3D, AudioSource3D, AudioArea3D, AudioListener3D,
    Streaming3D, Area3D, Landscape3D, TreeStand3D, GroundCover3D
);

impl Component for PlantField3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        // Grass lies where somebody has stepped.
        Happenings::listen(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Component for Mesh3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        shapes::attach(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Component for Terrain3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        shapes::attach(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        let streamed = ctx.resources.get::<crate::scene3d::streaming::Streaming3D>().is_some();
        #[cfg(target_arch = "wasm32")]
        let streamed = false;
        if !self.heights.is_empty() || streamed {
            Physics3D::request(ctx);
        }
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Component for PrototypeBlock3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        shapes::attach(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        Physics3D::request(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}
