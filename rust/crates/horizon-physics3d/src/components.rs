use glam::{IVec2, Vec3};
use horizon_nature::SurfaceType;
use horizon_scene::{Component, Context, EntityId, Resources};
use serde::{Deserialize, Serialize};

use crate::solver::Source;
use crate::{ALL_LAYERS, Joint3D, Physics3D, ShapeKey, place};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind3D {
    #[default]
    Dynamic,
    /// Moved by its pose, and pushes others.
    Kinematic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RigidBody3D {
    /// Falls and is pushed, or is moved by its pose and pushes others. Whatever stands still needs a collider only.
    pub kind: BodyKind3D,
    /// Kilograms. Without a number the weight comes from its size and what it is made of.
    pub mass: Option<f32>,
    /// How much of it is air, from 0 to 1, where the weight comes from its size. A crate has about 0.85.
    pub hollow: f32,
    /// Metres a second it starts with.
    pub velocity: Vec3,
    /// Radians a second.
    pub angular_velocity: Vec3,
    /// How much it holds on to what it touches, and what touches it to this one. 0 slides as on ice. Without a
    /// number it is that of what it is made of.
    pub friction: Option<f32>,
    /// How much it bounces. 0 stays down, 1 comes back up as high as it fell.
    pub restitution: f32,
    /// How quickly it gets slower by itself.
    pub linear_damping: f32,
    /// How quickly it stops turning by itself.
    pub angular_damping: f32,
    /// How strongly it falls. 0 floats, 1 is normal.
    pub gravity_scale: f32,
    /// How much of the wind it feels. 0 for none, 1 for all.
    pub wind: f32,
    /// Never turns, whatever hits it.
    pub lock_rotation: bool,
    /// Continuous collision detection, for small fast bodies.
    pub continuous: bool,
}

impl Default for RigidBody3D {
    fn default() -> Self {
        Self {
            kind: BodyKind3D::Dynamic,
            mass: None,
            hollow: 0.0,
            velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            friction: None,
            restitution: 0.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            gravity_scale: 1.0,
            wind: 1.0,
            lock_rotation: false,
            continuous: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CharacterBody3D {
    /// The steepest floor it can stand on, in degrees.
    pub slope_limit: f32,
    /// Metres. How high a step it walks up without a jump.
    pub step_height: f32,
    /// Metres. How far down it keeps to the floor on stairs and slopes.
    pub snap_distance: f32,
    /// Metres it keeps away from walls, so that it never gets stuck in one.
    pub skin_width: f32,
    /// Newtons it pushes loose bodies with. 600 get a wooden crate of a metre going.
    pub push_force: f32,
    /// Is carried along by the platform it stands on.
    pub inherit_platform: bool,
    /// Metres a second it starts with.
    pub velocity: Vec3,
}

impl Default for CharacterBody3D {
    fn default() -> Self {
        Self {
            slope_limit: 46.0,
            step_height: 0.35,
            snap_distance: 0.25,
            skin_width: 0.02,
            push_force: 600.0,
            inherit_platform: true,
            velocity: Vec3::ZERO,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColliderShape3D {
    #[default]
    Box,
    Sphere,
    Capsule,
    Cylinder,
    /// The hull of the sibling mesh.
    Convex,
    /// The collision section of the sibling mesh. For static and kinematic bodies only.
    Mesh,
}

/// Static, unless a `RigidBody3D` or `CharacterBody3D` stands beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Collider3D {
    /// The shape things bump into: a simple one, or the model beside it.
    pub shape: ColliderShape3D,
    /// Metres. Of a box.
    pub size: Vec3,
    /// Metres. Of a sphere, capsule or cylinder.
    pub radius: f32,
    /// Metres. Whole height of a capsule or cylinder.
    pub height: f32,
    /// Where its middle is, seen from the entity.
    pub offset: Vec3,
    /// Notices what goes in and out, and stops nothing.
    pub sensor: bool,
    /// Whether it is there at all.
    pub enabled: bool,
    /// The layers this collider is on.
    pub layer: u32,
    /// The layers it touches.
    pub mask: u32,
    /// What it is made of. Its weight, its grip, the sound of a step on it and how it looks in the rain go by that. `Auto`
    /// goes by what the painted ground, the material or a word in a name says.
    #[serde(default)]
    pub surface: SurfaceType,
    /// The shape `Convex` and `Mesh` stand for. The engine fills it in from the sibling's `.hmesh`, and it
    /// is no document field.
    pub geometry: Option<ShapeKey>,
}

impl Default for Collider3D {
    fn default() -> Self {
        Self {
            shape: ColliderShape3D::Box,
            size: Vec3::ONE,
            radius: 0.5,
            height: 2.0,
            offset: Vec3::ZERO,
            sensor: false,
            enabled: true,
            layer: 1,
            mask: ALL_LAYERS,
            surface: SurfaceType::Auto,
            geometry: None,
        }
    }
}

/// The static collider of a `PrototypeBlock3D` with `collide: true`. The engine adds and removes it with
/// the block, and it is never written into a document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockCollider3D {
    pub geometry: ShapeKey,
    pub layer: u32,
}

/// The ground of one piece of a `Terrain3D` that has heights. The engine adds, changes and removes it with the terrain, and it is
/// never written into a document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainCollider3D {
    pub geometry: ShapeKey,
    /// The middle of the piece, in metres from the entity.
    pub offset: Vec3,
    /// Which piece it is, along x and z.
    pub piece: IVec2,
    pub layer: u32,
}

/// Holds a camera behind its pivot and pulls it in when something is in between.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpringArm3D {
    /// Metres from the pivot to the camera when nothing is in the way.
    pub length: f32,
    /// Metres it keeps between the camera and walls.
    pub radius: f32,
    /// The layers that stop it.
    pub layer: u32,
    /// Metres a second at which it gets longer again.
    pub return_speed: f32,
}

impl Default for SpringArm3D {
    fn default() -> Self {
        Self { length: 4.0, radius: 0.2, layer: ALL_LAYERS, return_speed: 8.0 }
    }
}

macro_rules! physical {
    ($($name:ident $({ $source:ident })?),*) => {
        $(impl Component for $name {
            fn initialize(&mut self, ctx: &mut Context<'_>) {
                place(ctx);
            }
            fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
                Physics3D::request(ctx);
            }
            fn stays_as_it_is(&self) -> bool {
                true
            }
            $(fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
                if !active {
                    Physics3D::drop_collider(resources, owner, &Source::$source(self.clone()));
                }
            })?
        })*
    };
}
physical!(Joint3D, RigidBody3D, CharacterBody3D, SpringArm3D, Collider3D { Collider }, BlockCollider3D { Block }, TerrainCollider3D { Terrain });
