//! Scene components for 3D: meshes, blocks, lights, cameras and sound. Those of the physics world come
//! from [`physics3d`](crate::physics3d).
//!
//! The fields and defaults are the contract. Angles are degrees, lengths metres. `registry` has what a
//! document calls them, `snapshot` how a snapshot keeps them, and `shapes` gives blocks and meshes their
//! colliders.

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

pub use crate::assets3d::AssetPath;
use crate::assets3d::{TextureKind, TextureSource};
use crate::blockout3d::{BlockShape, BlockSpec, RoomOpening, RoomSide};
use crate::core::Color;
use crate::graphics::Card;
use crate::graphics::wgpu::{Backend, DeviceType};
use crate::nature::{Happenings, SurfaceType};
pub use crate::nature::{Path3D, River3D, Water3D, WaterShape3D};
pub use crate::physics3d::{
    BlockCollider3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, Joint3D, JointKind3D, RigidBody3D,
    SpringArm3D,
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
mod breaking;
mod camera;
mod ground;
mod help;
mod limbs;
mod locomotion;
mod look;
mod made;
mod particles;
mod plant_field;
mod plant_kind;
mod ragdoll;
mod registry;
mod shapes;
mod snapshot;
mod steps;
#[cfg(test)]
mod tests;
mod nav_mesh;
mod nav_mesh_agent;

pub use anatomy::Anatomy;
pub use animator::{
    AnimationEnds3D, AnimationEvents3D, Animator3D, ClipEvent3D, Poses, Rigs3D, preview_rig, provide_events, provide_rig, provide_rig_with,
};
pub use attachment::{BoneAttachment3D, attach_to_bone, bone_place};
pub(crate) use breaking::{Puff, pieces_of};
pub use breaking::{Breakable3D, Look3D, Pieces3D};
pub(crate) use camera::{active_camera, jumps};
pub use camera::{CameraAim3D, CameraAims3D, CameraFade3D, SeenView3D};
pub(crate) use ground::GroundAsked;
pub use ground::{Terrain3D, GroundFrame, TerrainLayer3D, GroundMasks3D, GroundPaint, GroundPart3D, GroundUnder, PixelRect};
pub use help::field_help;
pub use limbs::{FootPlacement3D, Limbs3D};
pub use locomotion::{Goal3D, Locomotion3D, LocomotionChanges3D, LocomotionEnds3D, LocomotionState3D, Locomotions3D};
pub use look::LookFiles3D;
pub(crate) use look::{LookFile, LookKind, look_files};
pub use made::made_of;
pub(crate) use made::{collider_made_of, made_of_painted};
pub use particles::{ParticleBlend3D, ParticleEmitter3D, ParticleLands3D, ParticleLook3D, ParticleShape3D};
pub use plant_field::{PlantField3D, PlantGround3D, PlantPaint, Plants3D};
pub use plant_kind::{Block, Placed, PlantKind3D, Sown};
#[cfg(test)]
pub(crate) use ragdoll::tests::rig as somebody_for_tests;
pub use ragdoll::{Ragdoll3D, RagdollChanges3D, RagdollShape, RagdollState3D, Ragdolls3D, ragdoll_shapes};
pub(crate) use registry::register;
pub use shapes::{MeshShapes3D, block_tree, provide_collision};
#[cfg(feature = "nanite")]
pub(crate) use shapes::{provide_shape, shape_of_mesh, wanted_of_meshes};
pub use snapshot::register_snapshot_codecs;
pub use steps::{Footsteps3D, FootstepSound3D, Steps3D};
pub use nav_mesh::{NavMesh3D, NavMeshes3D};
pub use nav_mesh_agent::{NavigationChanges3D, NavigationState3D, NavMeshAgent3D, NavMeshAgents3D};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mesh3D {
    /// The model. `street.glb#Lamp` takes one part of a file.
    pub asset: AssetPath,
    /// Whether it throws shadows.
    pub cast_shadows: bool,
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
            cast_shadows: true,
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

/// Replaces a material of the mesh beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material3D {
    /// Name of the slot of the model that gets this material. Empty for the first one.
    pub slot: String,
    /// What it is made of. Its weight, its grip, the sound of a step on it and how it looks in the rain go by that. `Auto`
    /// goes by a word in the names of the slot and of the entity.
    #[serde(default)]
    pub surface: SurfaceType,
    /// Colour of the surface, multiplied with its map.
    pub base_color: Vec4,
    /// 1 for metal, 0 for everything else.
    pub metallic: f32,
    /// 0 mirrors, 1 is dull.
    pub roughness: f32,
    /// Colour it glows in by itself.
    pub emissive: Vec3,
    /// How bright it glows.
    pub emissive_strength: f32,
    /// How deep the bumps of the normal map look. 0 for a flat surface.
    pub normal_strength: f32,
    /// How much the map darkens gaps, from 0 to 1.
    pub occlusion: f32,
    /// A clear layer on top, as on car paint, from 0 to 1.
    pub clearcoat: f32,
    /// Roughness of that layer.
    pub clearcoat_roughness: f32,
    /// Below 1 it is glass, and one sees through it.
    pub opacity: f32,
    /// How strongly glass bends light: 1.5 for glass, 1.33 for water.
    pub ior: f32,
    /// Leaves out every spot that is less opaque than this. 0 for none.
    pub alpha_cutout: f32,
    /// Draws the back of its triangles too, for leaves and cloth.
    pub two_sided: bool,
    /// How much of the light behind leaves, paper or cloth comes through, up to 1. 0 for anything thick.
    pub translucency: f32,
    /// Shows its colour as it is, without light and shadow.
    pub unlit: bool,
    /// How often its maps repeat.
    pub uv_scale: Vec2,
    /// Lays the maps on from three sides in metres, for meshes without texture coordinates.
    pub triplanar: bool,
    /// Keeps each picture the model came with where this has none of its own. Only the pictures: all numbers are the ones here.
    pub model_maps: bool,
    /// Picture with the colour of the surface.
    pub base_color_map: AssetPath,
    /// Picture with the bumps of the surface.
    pub normal_map: AssetPath,
    /// Picture with occlusion in red, roughness in green and metallic in blue.
    pub orm_map: AssetPath,
    /// Picture of what glows.
    pub emissive_map: AssetPath,
}

impl Material3D {
    /// The ORM map with what the bumps do from afar, as the renderer wants it. Without a normal map it is the file as it is.
    pub(crate) fn surface_map(&self) -> Option<TextureSource> {
        TextureSource::surface(&self.orm_map, &AssetPath::default(), &self.normal_map)
    }

    /// What the alpha of the base colour means, which decides how it looks from afar.
    pub(crate) fn base_color_kind(&self) -> TextureKind {
        if self.alpha_cutout > 0.0 { TextureKind::Holes } else { TextureKind::Color }
    }
}

impl Default for Material3D {
    fn default() -> Self {
        Self {
            slot: String::new(),
            surface: SurfaceType::Auto,
            base_color: Vec4::ONE,
            metallic: 0.0,
            roughness: 0.6,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
            normal_strength: 1.0,
            occlusion: 1.0,
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            opacity: 1.0,
            ior: 1.5,
            alpha_cutout: 0.0,
            two_sided: false,
            translucency: 0.0,
            unlit: false,
            uv_scale: Vec2::ONE,
            triplanar: false,
            model_maps: false,
            base_color_map: AssetPath::default(),
            normal_map: AssetPath::default(),
            orm_map: AssetPath::default(),
            emissive_map: AssetPath::default(),
        }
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
                Settings3D { threshold_px: 0.5, triangle_budget: 0, lod_distance: 0.0, foliage: 2.5, ..Settings3D::high() }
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
        settings.render_scale = own.render_scale;
        settings.gi = own.gi;
        settings.glass_layers = own.glass_layers;
        settings.light_probe_faces = own.light_probe_faces;
        settings.reflections &= own.reflections;
        settings.gtao &= own.gtao;
        settings.taa &= own.taa;
        settings.bloom &= own.bloom;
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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Environment3D {
    /// A sky with air and sun, one colour, or nothing.
    pub sky: Sky3D,
    /// The colour of a sky that has only one.
    pub sky_color: Color,
    /// Makes the sky brighter or darker, and with it the light it gives.
    pub sky_intensity: f32,
    /// Light from everywhere, for a scene without bounced light.
    pub ambient: Color,
    /// In lux, what a surface gets of white `ambient`. The sun has 90,000.
    pub ambient_intensity: f32,
    /// Light that comes back from surfaces: none, only from the sky, or from light probes. `Auto` leaves it to the quality.
    pub gi: Gi3D,
    /// Makes that light stronger or weaker. 1 is what it is in nature.
    pub gi_intensity: f32,
    /// How thick the fog is. 0 for none.
    pub fog_density: f32,
    /// Metres. Up to this height the fog has its full density.
    pub fog_height: f32,
    /// How quickly the fog thins out above that height. 0 for the same everywhere.
    pub fog_falloff: f32,
    /// Where the fog sends light: from -1, back towards the lamp, to 1, straight on.
    pub fog_anisotropy: f32,
    /// Colour of the fog itself. Lights shine in it with their own.
    pub fog_color: Color,
    /// Gets used to the brightness by itself, or stays as `exposure_ev100` says.
    pub exposure: Exposure3D,
    /// Brightness a manual exposure is set to, as a camera has it at ISO 100: 15 for full sun, 12 for an overcast day,
    /// 5 to 8 for a lit room.
    pub exposure_ev100: f32,
    /// Makes the image brighter above 0 and darker below, in stops.
    pub exposure_bias: f32,
    /// How fast the exposure follows when it gets brighter: with 3, most of the way in a second.
    pub exposure_speed_up: f32,
    /// How fast it follows when it gets darker. Eyes take longer for that.
    pub exposure_speed_down: f32,
    /// The share of the darkest and of the brightest pixels that doesn't count for the exposure, from 0 to below 0.5. So neither
    /// a lamp nor a black corner decides alone.
    pub exposure_histogram_clip: f32,
    /// The colour of light that looks white, in kelvin.
    pub white_temperature: f32,
    /// How much greener the light that looks white is, from -1 to 1. Above 0 makes the image more magenta.
    pub white_tint: f32,
    /// How bright light is brought into what a screen can show.
    pub tonemap: ToneMap3D,
    /// What black becomes in red, green and blue. White stays as it is.
    pub lift: Vec3,
    /// Makes what lies between black and white brighter above 1, in red, green and blue.
    pub gamma: Vec3,
    /// Times the light in red, green and blue, before it is brought into what a screen can show.
    pub gain: Vec3,
    /// 0 is grey, and 1 leaves colours as they are.
    pub saturation: f32,
    /// How much further apart dark and bright get. 1 leaves them.
    pub contrast: f32,
    /// A .cube file with a table for the finished colours, from any program for grading.
    pub lut: AssetPath,
    /// How much of that table counts, from 0 to 1.
    pub lut_intensity: f32,
    /// Bright spots shine over their edges.
    pub bloom: bool,
    /// How much of the light over `bloom_threshold` lies around what glows. Most of that is close by.
    pub bloom_intensity: f32,
    /// In whites, after the exposure.
    pub bloom_threshold: f32,
    /// How far, in pixels, the drawn meshes may be from the finest ones. Without a number it is that of
    /// the quality.
    #[serde(default)]
    pub lod_error: Option<f32>,
    /// The triangles to draw at most. Without a number they are those of the quality.
    #[serde(default)]
    pub triangle_budget: Option<u32>,
    /// Metres from which on meshes get coarser with the distance. Without a number they are those of the quality.
    #[serde(default)]
    pub lod_distance: Option<f32>,
    /// How much of the graphics card the scene is meant to use. Other fields that say something about it go before it, and
    /// a script's `pipeline3d.set_preset` before all of them.
    #[serde(default)]
    pub quality: Quality3D,
    /// Shadows as this quality has them. `Auto` for the quality of the scene.
    #[serde(default)]
    pub shadows: Quality3D,
    /// How sharp textures are, in the same way.
    #[serde(default)]
    pub textures: Quality3D,
    /// How many plants there are, in the same way: blades of grass and what is painted among them. Those of a lower quality are a
    /// part of those of a higher one, and `cinematic` hides the floor where a field is as dense as it can be.
    #[serde(default)]
    pub foliage: Quality3D,
    /// More or fewer plants than the quality has. 1 leaves it as it is, 0.5 is half of them, and 0 leaves only the kinds that never
    /// thin out.
    #[serde(default = "one")]
    pub foliage_amount: f32,
    /// Darkens corners and gaps where little light gets.
    #[serde(default)]
    pub ambient_occlusion: Switch3D,
    #[serde(default = "on")]
    /// Smooths edges with the help of earlier frames.
    pub antialiasing: bool,
    /// Smooth surfaces mirror what the screen shows. Without it only probes and the sky.
    #[serde(default)]
    pub reflections: Switch3D,
}

fn on() -> bool {
    true
}

fn one() -> f32 {
    1.0
}

impl Default for Environment3D {
    fn default() -> Self {
        Self {
            sky: Sky3D::Atmosphere,
            sky_color: Color { r: 0.4, g: 0.6, b: 0.9, a: 1.0 },
            sky_intensity: 1.0,
            ambient: Color::BLACK,
            // Open shade on a sunny day.
            ambient_intensity: 10_000.0,
            gi: Gi3D::Auto,
            gi_intensity: 1.0,
            fog_density: 0.0,
            fog_height: 0.0,
            fog_falloff: 0.1,
            fog_anisotropy: 0.3,
            fog_color: Color::WHITE,
            exposure: Exposure3D::Auto,
            exposure_ev100: 15.0,
            exposure_bias: 0.0,
            exposure_speed_up: 3.0,
            exposure_speed_down: 1.0,
            exposure_histogram_clip: 0.05,
            white_temperature: 6500.0,
            white_tint: 0.0,
            tonemap: ToneMap3D::Aces,
            lift: Vec3::ZERO,
            gamma: Vec3::ONE,
            gain: Vec3::ONE,
            saturation: 1.0,
            contrast: 1.0,
            lut: AssetPath::default(),
            lut_intensity: 1.0,
            bloom: true,
            bloom_intensity: 0.3,
            bloom_threshold: 1.0,
            lod_error: None,
            triangle_budget: None,
            lod_distance: None,
            quality: Quality3D::Auto,
            shadows: Quality3D::Auto,
            textures: Quality3D::Auto,
            foliage: Quality3D::Auto,
            foliage_amount: 1.0,
            ambient_occlusion: Switch3D::Auto,
            antialiasing: true,
            reflections: Switch3D::Auto,
        }
    }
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
    Material3D, Terrain3D, TerrainLayer3D, DirectionalLight3D, OmniLight3D, SpotLight3D, Environment3D, ReflectionProbe3D,
    LightProbeVolume3D, PlantKind3D, ParticleEmitter3D, AudioSource3D, AudioListener3D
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
