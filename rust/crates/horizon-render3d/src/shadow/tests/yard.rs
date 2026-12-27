//! A yard of boxes and balls on a floor, and rays through it that need no renderer.

use bytemuck::Zeroable;
use glam::{Mat4, Quat, Vec3};
use horizon_nanite::NaniteMesh;
use horizon_nanite::gpu::*;
use horizon_nanite::mesh3d::primitives;

use super::rig::{Receiver, Rig, cook, instance, looking};
use crate::RenderWorld3D;

pub const BOX: u32 = 0;
pub const BALL: u32 = 1;
pub const SUN: Vec3 = Vec3::new(0.45, -1.0, 0.3);

/// Repeatable numbers.
pub struct Random(pub u64);
impl Random {
    pub fn unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u32 << 24) as f32
    }
    pub fn between(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
    pub fn rotation(&mut self) -> Quat {
        let mut part = || self.between(-1.0, 1.0);
        Quat::from_xyzw(part(), part(), part(), part() + 1e-3).normalize()
    }
}

/// A cube one metre wide and a ball of one metre radius.
pub fn meshes() -> Vec<NaniteMesh> {
    vec![cook(&primitives::cuboid(Vec3::ONE)), cook(&primitives::sphere(1.0, 120))]
}

/// The floor is instance 0.
pub fn yard(extent: [u32; 2], pool: [u32; 2]) -> RenderWorld3D {
    let mut random = Random(7);
    let mut instances = vec![instance(BOX, Vec3::new(0.0, -0.5, 0.0), Quat::IDENTITY, Vec3::new(80.0, 1.0, 80.0))];
    for i in 0..60 {
        let place = Vec3::new(random.between(-14.0, 14.0), random.between(0.2, 3.5), random.between(-16.0, 9.0));
        let size = Vec3::new(random.between(0.2, 2.0), random.between(0.2, 2.5), random.between(0.2, 2.0));
        let turn = if i % 3 == 0 { random.rotation() } else { Quat::from_rotation_y(random.between(0.0, 3.0)) };
        instances.push(if i % 4 == 3 {
            instance(BALL, place, turn, Vec3::splat(size.x * 0.5))
        } else {
            instance(BOX, place, turn, size)
        });
    }
    // Poles and a wall.
    instances.push(instance(BOX, Vec3::new(-3.0, 3.0, 2.0), Quat::IDENTITY, Vec3::new(0.12, 6.0, 0.12)));
    instances.push(instance(BOX, Vec3::new(4.0, 2.0, 1.0), Quat::from_rotation_z(0.4), Vec3::new(0.08, 5.0, 0.08)));
    instances.push(instance(BOX, Vec3::new(0.0, 1.5, -18.0), Quat::IDENTITY, Vec3::new(30.0, 3.0, 0.3)));
    let environment = GpuEnvironment {
        sun_direction: SUN.normalize().into(),
        sun_cos_radius: 1.0,
        flags: SUN_SHADOWS,
        ..Zeroable::zeroed()
    };
    let views = vec![looking(Vec3::new(1.0, 7.0, 15.0), Vec3::new(0.0, 0.5, -2.0), extent, pool)];
    RenderWorld3D { views, instances, environment, ..Default::default() }
}

pub fn omni(position: Vec3, range: f32, color: Vec3) -> GpuLight {
    let color = color.into();
    GpuLight { position: position.into(), range, color, shadow: 1, source_radius: 0.05, ..Zeroable::zeroed() }
}
pub fn spot(position: Vec3, to: Vec3, degrees: f32, range: f32, color: Vec3) -> GpuLight {
    let direction = (to - position).normalize().into();
    GpuLight { kind: LIGHT_SPOT, direction, cos_outer: degrees.to_radians().cos(), ..omni(position, range, color) }
}

/// From a point to its light, or `None` where the light doesn't reach or falls at too flat an angle. What looks away
/// from a light is dark without a map.
pub fn to_light(world: &RenderWorld3D, receiver: &Receiver, least_facing: f32) -> Option<Vec3> {
    let to_light = if receiver.light == NONE {
        -Vec3::from(world.environment.sun_direction) * 1000.0
    } else {
        let light = &world.lights[receiver.light as usize];
        let to_light = Vec3::from(light.position) - receiver.position;
        let cone = -to_light.normalize().dot(Vec3::from(light.direction));
        if to_light.length() > light.range * 0.95 || (light.kind == LIGHT_SPOT && cone < light.cos_outer) {
            return None;
        }
        to_light
    };
    (receiver.normal.dot(to_light.normalize()) >= least_facing).then_some(to_light)
}

struct Shape {
    ball: bool,
    into: Mat4,
    out: Mat4,
}
pub struct Rays(Vec<Shape>);
/// Metres up to which three rings around a point find every shadow of the yard.
const FEW_ARE_ENOUGH: f32 = 0.5;

impl Rays {
    pub fn new(world: &RenderWorld3D) -> Self {
        let throws = |i: &&GpuInstance| i.flags & INSTANCE_VISIBLE != 0;
        let shape = |i: &GpuInstance| {
            let out = Rig::world_of(&i.world);
            Shape { ball: i.mesh == BALL, into: out.inverse(), out }
        };
        Self(world.instances.iter().filter(throws).map(shape).collect())
    }

    /// The first thing on the way: how far, 0 when it starts inside, and which way its surface looks. `way` need not
    /// have length 1, and the distance is in its lengths.
    pub fn first(&self, origin: Vec3, way: Vec3, most: f32) -> Option<(f32, Vec3)> {
        let mut found: Option<(f32, Vec3)> = None;
        for shape in &self.0 {
            let (o, d) = (shape.into.transform_point3(origin), shape.into.transform_vector3(way));
            let limit = found.map_or(most, |f| f.0);
            let hit = if shape.ball {
                let (a, b, c) = (d.dot(d), o.dot(d), o.dot(o) - 1.0);
                let root = b * b - a * c;
                let (t, end) = ((-b - root.max(0.0).sqrt()) / a, (-b + root.max(0.0).sqrt()) / a);
                (root > 0.0 && end > 0.0).then(|| (t.max(0.0), o + d * t))
            } else {
                let (lo, hi) = ((-0.5 - o) / d, (0.5 - o) / d);
                let (near, far) = (lo.min(hi), lo.max(hi));
                let t = near.max_element();
                (far.min_element() > 0.0 && t <= far.min_element()).then(|| {
                    let axis = (0..3).find(|a| near[*a] == t).unwrap();
                    let mut normal = Vec3::ZERO;
                    normal[axis] = -d[axis].signum();
                    (t.max(0.0), normal)
                })
            };
            if let Some((t, normal)) = hit.filter(|h| h.0 < limit) {
                found = Some((t, shape.into.transpose().transform_vector3(normal).normalize()));
                debug_assert!(shape.out.is_finite());
            }
        }
        found
    }

    /// What the camera sees in the middle of a pixel: where, and which way the surface looks.
    pub fn seen(&self, world: &RenderWorld3D, pixel: [u32; 2]) -> Option<(Vec3, Vec3)> {
        let view = world.views.last().unwrap();
        let crate::Projection3D::Perspective { fov } = view.camera.projection else { panic!("a flat camera") };
        let half = (fov.to_radians() * 0.5).tan();
        let [width, height] = view.extent.map(|v| v as f32);
        let [x, y] = [0, 1].map(|side| (pixel[side] as f32 + 0.5) * 2.0);
        let way = view.camera.rotation * Vec3::new((x - width) / height * half, (1.0 - y / height) * half, -1.0);
        self.first(view.camera.position, way, 1e4).map(|(t, normal)| (view.camera.position + way * t, normal))
    }

    /// Points the camera sees, each with what the light at `position`, or the sun, does there: `None` near the edge
    /// of a shadow, where a map of these texels can't know. `margin` is in metres at the point.
    pub fn receivers(
        &self,
        world: &RenderWorld3D,
        light: Option<u32>,
        margin: impl Fn(Vec3) -> f32,
        count: usize,
        random: &mut Random,
    ) -> Vec<(Receiver, Option<bool>)> {
        let view = world.views.last().unwrap();
        let aspect = view.extent[0] as f32 / view.extent[1] as f32;
        let crate::Projection3D::Perspective { fov } = view.camera.projection else { panic!("a flat camera") };
        let half = (fov.to_radians() * 0.5).tan();
        let mut found = vec![];
        while found.len() < count {
            let at = Vec3::new(random.between(-aspect, aspect) * half, random.between(-half, half), -1.0);
            let way = view.camera.rotation * at;
            let Some((t, normal)) = self.first(view.camera.position, way, 1e4) else { continue };
            let position = view.camera.position + way * t;
            let receiver = Receiver { position, normal, light: light.unwrap_or(NONE) };
            if let Some(to_light) = to_light(world, &receiver, 0.1) {
                found.push((receiver, self.light_at(&receiver, to_light, margin(position))));
            }
        }
        found
    }

    /// Whether light arrives at a point and everywhere around it, `None` when an edge of a shadow is within `reach`.
    /// Around is along the surface, and off it too, because a map is read a little in front of the surface. A crack
    /// between two things that touch is no edge: the points in front of it are as dark as those beside it.
    pub fn light_at(&self, receiver: &Receiver, to_light: Vec3, reach: f32) -> Option<bool> {
        let Receiver { position, normal, .. } = *receiver;
        let start = position + normal * 1e-3;
        let open = |shift: Vec3| self.first(start + shift, to_light - shift, 1.0).is_none();
        let lit = open(Vec3::ZERO);
        let side = to_light.any_orthogonal_vector().normalize();
        let other = side.cross(to_light).normalize();
        // Along the surface, because a point beside it would be inside of something.
        let to_light = to_light.normalize();
        let along = |v: Vec3| v - to_light * normal.dot(v) / normal.dot(to_light);
        // Rings around the point. Where the reach is metres, as for the coarsest levels of the sun, the shadow of something small
        // fits between a few of them, even right beside the point.
        const RINGS: [f32; 8] = [1.0, 0.6, 0.3, 0.8, 0.45, 0.15, 0.07, 0.03];
        let (rings, ways) = if reach > FEW_ARE_ENOUGH { (8, 24) } else { (3, 8) };
        // On the surface, and above it, where a ray doesn't start inside of something thin that lies there.
        let sure = (0..2 * rings * ways).all(|i| {
            let (sine, cosine) = (i as f32 * std::f32::consts::TAU / ways as f32 + 0.1).sin_cos();
            let above = normal * if i < rings * ways { 0.0 } else { reach };
            open(along(side * cosine + other * sine) * reach * RINGS[i / ways % rings] + above) == lit
        });
        let sure = sure && [0.3, 0.6, 1.0].iter().all(|part| open(normal * reach * part) == lit);
        sure.then_some(lit)
    }
}
