//! A furnished room with a window and three lamps, as large as a real one. Its walls, floor and ceiling only touch
//! where they meet, as a level editor leaves them.

use glam::{Quat, Vec3};
use horizon_nanite::gpu::*;

use super::rig::{Receiver, Rig, instance, looking};
use super::yard::{BALL, BOX, Random, Rays, omni, spot, yard};
use crate::RenderWorld3D;

/// The way the light travels, through the window and onto the floor.
const SUN: Vec3 = Vec3::new(0.8, -0.62, 0.22);

/// A box from corner to corner.
fn block(lo: [f32; 3], hi: [f32; 3]) -> GpuInstance {
    let [lo, hi] = [lo, hi].map(Vec3::from);
    instance(BOX, (lo + hi) * 0.5, Quat::IDENTITY, hi - lo)
}

/// 6 x 2.7 x 5 metres inside, with the floor at 0.
pub fn room(extent: [u32; 2], pool: [u32; 2]) -> RenderWorld3D {
    let mut world = yard(extent, pool);
    world.instances = vec![
        // Floor, ceiling, and the walls to the north, south and east.
        block([-3.15, -0.2, -2.65], [3.15, 0.0, 2.65]),
        block([-3.15, 2.7, -2.65], [3.15, 2.9, 2.65]),
        block([-3.15, 0.0, -2.65], [3.15, 2.7, -2.5]),
        block([-3.15, 0.0, 2.5], [3.15, 2.7, 2.65]),
        block([3.0, 0.0, -2.5], [3.15, 2.7, 2.5]),
        // The wall to the west in four pieces around the window, its bars and its sill.
        block([-3.15, 0.0, -2.5], [-3.0, 0.9, 2.5]),
        block([-3.15, 2.2, -2.5], [-3.0, 2.7, 2.5]),
        block([-3.15, 0.9, -2.5], [-3.0, 2.2, -1.2]),
        block([-3.15, 0.9, 1.0], [-3.0, 2.2, 2.5]),
        block([-3.10, 0.9, -0.12], [-3.06, 2.2, -0.08]),
        block([-3.10, 1.55, -1.2], [-3.06, 1.59, 1.0]),
        block([-3.15, 0.875, -1.25], [-2.85, 0.9, 1.05]),
        // A table, a crate, a rug, and three boards on the wall.
        block([-1.2, 0.72, -1.3], [0.4, 0.75, -0.4]),
        block([-1.18, 0.0, -1.28], [-1.14, 0.72, -1.24]),
        block([0.34, 0.0, -1.28], [0.38, 0.72, -1.24]),
        block([-1.18, 0.0, -0.46], [-1.14, 0.72, -0.42]),
        block([0.34, 0.0, -0.46], [0.38, 0.72, -0.42]),
        block([-2.2, 0.0, 0.5], [-1.7, 0.45, 1.0]),
        block([-1.4, 0.0, 0.0], [0.9, 0.008, 1.5]),
        block([1.0, 0.6, -2.5], [2.4, 0.618, -2.22]),
        block([1.0, 1.0, -2.5], [2.4, 1.018, -2.22]),
        block([1.0, 1.4, -2.5], [2.4, 1.418, -2.22]),
        // A bowl on the table, a lamp on the floor and balls on a board.
        instance(BALL, Vec3::new(-0.6, 0.87, -0.8), Quat::IDENTITY, Vec3::splat(0.12)),
        instance(BALL, Vec3::new(1.4, 1.058, -2.36), Quat::IDENTITY, Vec3::splat(0.04)),
        instance(BALL, Vec3::new(1.9, 1.088, -2.36), Quat::IDENTITY, Vec3::splat(0.07)),
        instance(BOX, Vec3::new(1.6, 0.25, 0.6), Quat::from_rotation_y(0.6), Vec3::new(0.5, 0.5, 0.5)),
    ];
    world.environment.sun_direction = SUN.normalize().into();
    world.lights = vec![
        omni(Vec3::new(0.2, 2.45, 0.4), 9.0, Vec3::new(1.0, 0.8, 0.55)),
        omni(Vec3::new(2.6, 1.3, -1.9), 4.0, Vec3::new(1.2, 0.5, 0.2)),
        spot(Vec3::new(-2.6, 2.5, 2.2), Vec3::new(-0.8, 0.0, 0.0), 30.0, 7.0, Vec3::new(0.3, 0.6, 1.2)),
    ];
    world.views = vec![looking(Vec3::new(2.5, 1.65, 2.0), Vec3::new(-1.2, 0.6, -0.8), extent, pool)];
    world
}

/// The same without the window, so that no sun gets in.
pub fn closed_room(extent: [u32; 2], pool: [u32; 2]) -> RenderWorld3D {
    let mut world = room(extent, pool);
    world.instances.push(block([-3.15, 0.9, -1.2], [-3.0, 2.2, 1.0]));
    world
}

/// Points the camera sees within `reach` of a line where two things meet: along the room's edges, and around the
/// feet of what stands on the floor.
pub fn near_joints(world: &RenderWorld3D, count: usize, reach: f32) -> Vec<Receiver> {
    let mut random = Random(23);
    let scene = Rays::new(world);
    let mut lines = vec![];
    let mut around = |lo: Vec3, hi: Vec3, y: f32| {
        let [a, b, c, d] = [[lo.x, lo.z], [hi.x, lo.z], [hi.x, hi.z], [lo.x, hi.z]].map(|[x, z]| Vec3::new(x, y, z));
        lines.extend([(a, b), (b, c), (c, d), (d, a)]);
    };
    let [lo, hi] = [Vec3::new(-3.0, 0.0, -2.5), Vec3::new(3.0, 2.7, 2.5)];
    around(lo, hi, 0.0);
    around(lo, hi, 2.7);
    for i in [13, 14, 15, 16, 17, 18, 25] {
        let world = Rig::world_of(&world.instances[i].world);
        let [a, b] = [-0.5, 0.5].map(|v| world.transform_point3(Vec3::splat(v)));
        around(a.min(b), a.max(b), 0.0);
    }
    lines.extend([[-3.0, -2.5], [3.0, -2.5], [-3.0, 2.5]].map(|[x, z]| (Vec3::new(x, 0.0, z), Vec3::new(x, 2.7, z))));
    let eye = world.views[0].camera.position;
    let mut found = vec![];
    while found.len() < count {
        let (a, b) = lines[(random.unit() * lines.len() as f32) as usize];
        let mut near = || random.between(-reach, reach);
        let shift = Vec3::new(near(), near(), near());
        let way = a.lerp(b, random.unit()) + shift - eye;
        // What the camera sees in that direction, if it is still near the line.
        let Some((t, normal)) = scene.first(eye, way, 1.2) else { continue };
        let position = eye + way * t;
        let along = ((position - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
        if in_view(world, position) && position.distance(a.lerp(b, along)) <= reach {
            found.push(Receiver { position, normal, light: NONE });
        }
    }
    found
}
pub fn in_view(world: &RenderWorld3D, position: Vec3) -> bool {
    let view = &world.views[0];
    let crate::Projection3D::Perspective { fov } = view.camera.projection else { return false };
    let half = (fov.to_radians() * 0.5).tan();
    let at = view.camera.rotation.inverse() * (position - view.camera.position);
    let aspect = view.extent[0] as f32 / view.extent[1] as f32;
    at.z < 0.0 && at.y.abs() < -at.z * half && at.x.abs() < -at.z * half * aspect
}
