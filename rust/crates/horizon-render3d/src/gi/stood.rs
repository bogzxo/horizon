//! What stood where, to say which things are others now and where they are.

use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_nanite::MeshAsset;
use horizon_nanite::gpu::{CLASS_GROUND, GpuInstance, GpuMaterial, INSTANCE_VISIBLE};

use super::keep::{mesh_name, mixed};
use super::sight::{Ball, SMALLEST};
use crate::{LightProbeVolume, RenderWorld3D};

/// Balls that are looked for one by one. More of them are put together, those beside each other in the list.
const BALLS: usize = 64;

/// What is known of a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Tells it from others in every run.
    pub name: u64,
    pub ball: Ball,
    pub materials: u32,
}

impl Shape {
    pub const NONE: Self = Self { name: 0, ball: Ball { center: Vec3::ZERO, radius: 0.0 }, materials: 0 };

    pub fn of(mesh: &dyn MeshAsset) -> Self {
        let header = mesh.header();
        let (low, high) = (Vec3::from(header.bounds_min), Vec3::from(header.bounds_max));
        let ball = Ball { center: (low + high) * 0.5, radius: (high - low).length() * 0.5 };
        Self { name: mesh_name(mesh), ball, materials: header.material_slot_count }
    }
}

/// A thing as it was when it was last looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Thing {
    /// Nothing for what can't be seen.
    ball: Option<Ball>,
    /// All that decides how it looks to a probe.
    look: u64,
}

impl Thing {
    fn of(instance: &GpuInstance, world: &RenderWorld3D, shapes: &[Shape]) -> Self {
        let shape = shapes.get(instance.mesh as usize).filter(|_| instance.flags & INSTANCE_VISIBLE != 0);
        let Some(shape) = shape else { return Self { ball: None, look: 0 } };
        let rows = instance.world;
        let place = |p: Vec3| Vec3::from(rows.map(|row| Vec3::new(row[0], row[1], row[2]).dot(p) + row[3]));
        let axis = |at: usize| Vec3::from(rows.map(|row| row[at])).length();
        let scale = axis(0).max(axis(1)).max(axis(2));
        let mut look = mixed(shape.name ^ u64::from(instance.flags), bytemuck::bytes_of(&rows));
        let first = instance.material_base as usize;
        for at in world.instance_materials.iter().skip(first).take(shape.materials.max(1) as usize) {
            for material in with_layers(world, *at) {
                look = mixed(look, bytemuck::bytes_of(&material));
            }
        }
        Self { ball: Some(Ball { center: place(shape.ball.center), radius: shape.ball.radius * largest(&rows, scale) }), look }
    }
}

/// A material, and those of its layers if it is ground. That one has their numbers, which are taken out.
fn with_layers(world: &RenderWorld3D, at: u32) -> impl Iterator<Item = GpuMaterial> + '_ {
    let mut material = world.materials.get(at as usize).copied();
    let mut layers = [-1.0; 4];
    if let Some(ground) = material.as_mut().filter(|material| material.shader_class == CLASS_GROUND) {
        layers = std::mem::replace(&mut ground.reserved, [0.0; 4]);
    }
    let layers = layers.into_iter().filter(|layer| *layer >= 0.0);
    material.into_iter().chain(layers.filter_map(|layer| world.materials.get(layer as usize).copied()))
}

/// No vector gets longer than this in a matrix, also in one that shears. For one without shear it is its largest scale.
fn largest(rows: &[[f32; 4]; 3], scale: f32) -> f32 {
    let columns = [0, 1, 2].map(|at| Vec3::from(rows.map(|row| row[at])));
    let [a, b, c] = columns;
    let shear = [a.dot(b), b.dot(c), c.dot(a)].map(f32::abs).into_iter().fold(0.0, f32::max);
    (scale * scale + 2.0 * shear).sqrt()
}

/// All instances of a world, by their place in it.
#[derive(Default)]
pub struct Stood(Vec<Thing>);

impl Stood {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_known(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn forget(&mut self) {
        self.0.clear();
    }

    pub fn learn(&mut self, world: &RenderWorld3D, shapes: &[Shape]) {
        self.0.clear();
        self.0.extend(world.instances.iter().map(|instance| Thing::of(instance, world, shapes)));
    }

    /// Where things are, and where they were, that aren't what they were. Only those are looked at that the world says moved.
    pub fn changes(&mut self, world: &RenderWorld3D, shapes: &[Shape]) -> Vec<Ball> {
        let count = world.instances.len();
        let mut balls = vec![];
        // Those that are gone, and those that are new.
        balls.extend(self.0.drain(count.min(self.0.len())..).filter_map(|thing| thing.ball));
        self.0.resize(count, Thing { ball: None, look: 0 });
        for at in world.moved.iter().flat_map(|range| range.start as usize..(range.end as usize).min(count)) {
            let now = Thing::of(&world.instances[at], world, shapes);
            let before = std::mem::replace(&mut self.0[at], now);
            if before != now {
                balls.extend([before.ball, now.ball].into_iter().flatten());
            }
        }
        together(balls)
    }
}

/// A thing as a file knows it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Known {
    center: [f32; 3],
    radius: f32,
    /// The same for the same thing in every run.
    look: u64,
}

impl Known {
    fn ball(&self) -> Ball {
        Ball { center: self.center.into(), radius: self.radius }
    }
}

/// All that can be seen in a world. The numbers of meshes and materials are none of it, because they depend on what was loaded
/// first.
pub fn all(world: &RenderWorld3D, shapes: &[Shape]) -> Vec<Known> {
    let known = |instance: &GpuInstance| {
        let ball = Thing::of(instance, world, shapes).ball?;
        let shape = &shapes[instance.mesh as usize];
        let mut look = mixed(shape.name, bytemuck::bytes_of(&instance.world));
        let first = instance.material_base as usize;
        for at in world.instance_materials.iter().skip(first).take(shape.materials.max(1) as usize) {
            for material in with_layers(world, *at) {
                look = mixed(look, bytemuck::bytes_of(&material.base_color));
                look = mixed(look, bytemuck::bytes_of(&material.emissive));
                look = mixed(look, bytemuck::bytes_of(&material.reserved));
                if material.shader_class == CLASS_GROUND {
                    // Where the mask lies, and how hard its edges are.
                    let mask = [material.clearcoat, material.clearcoat_roughness, material.metallic];
                    look = mixed(look, bytemuck::bytes_of(&mask));
                    look = mixed(look, bytemuck::bytes_of(&material.uv_scale));
                }
            }
        }
        Some(Known { center: ball.center.into(), radius: ball.radius, look })
    };
    world.instances.iter().filter_map(known).collect()
}

/// Those that are large enough for some probe of a volume to see them.
pub fn seen_from(volume: &LightProbeVolume, all: &[Known]) -> Vec<Known> {
    let back = volume.rotation.inverse();
    let far = |thing: &Known| {
        let to = back * (Vec3::from(thing.center) - volume.position);
        (to.abs() - volume.half_extent).max(Vec3::ZERO).length()
    };
    all.iter().filter(|thing| far(thing) * SMALLEST <= thing.radius).copied().collect()
}

/// Where the things are that only one of the lists has. The order in them doesn't matter.
pub fn differences(before: &[Known], now: &[Known]) -> Vec<Ball> {
    let mut more: HashMap<u64, i32> = HashMap::new();
    now.iter().for_each(|thing| *more.entry(thing.look).or_default() += 1);
    before.iter().for_each(|thing| *more.entry(thing.look).or_default() -= 1);
    let mut balls = vec![];
    for (list, step) in [(before, 1), (now, -1)] {
        for thing in list {
            if let Some(more) = more.get_mut(&thing.look).filter(|more| **more * step < 0) {
                *more += step;
                balls.push(thing.ball());
            }
        }
    }
    together(balls)
}

/// The same balls, or fewer that hold all of them.
fn together(balls: Vec<Ball>) -> Vec<Ball> {
    if balls.len() <= BALLS {
        return balls;
    }
    let each = balls.len().div_ceil(BALLS);
    balls.chunks(each).filter_map(|some| some.iter().copied().reduce(Ball::with)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thing(x: f32) -> GpuInstance {
        let world = [[2.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        GpuInstance { world, flags: INSTANCE_VISIBLE, ..bytemuck::Zeroable::zeroed() }
    }
    fn ball(x: f32) -> Ball {
        Ball { center: Vec3::new(x + 2.0, 0.0, 0.0), radius: 1.0 }
    }
    #[test]
    fn ground_is_the_same_whatever_numbers_its_layers_have() {
        let (mut world, shapes, _) = stage();
        let colored = |red: f32| GpuMaterial { base_color: [red, 0.0, 0.0, 1.0], ..Default::default() };
        let ground = |base: f32, red: f32, size: f32| GpuMaterial {
            shader_class: CLASS_GROUND,
            uv_scale: [size; 2],
            reserved: [base, red, -1.0, -1.0],
            ..Default::default()
        };
        let mut looks = |ground: GpuMaterial, others: [GpuMaterial; 3]| {
            world.materials = vec![ground];
            world.materials.extend(others);
            let whole = Thing::of(&world.instances[0], &world, &shapes).look;
            (all(&world, &shapes)[0].look, whole)
        };
        let first = looks(ground(1.0, 2.0, 0.1), [colored(0.1), colored(0.2), colored(0.3)]);
        assert_eq!(first, looks(ground(3.0, 1.0, 0.1), [colored(0.2), colored(0.7), colored(0.1)]));
        for other in [
            looks(ground(1.0, 2.0, 0.2), [colored(0.1), colored(0.2), colored(0.3)]),
            looks(ground(1.0, 2.0, 0.1), [colored(0.1), colored(0.4), colored(0.3)]),
            looks(ground(2.0, 1.0, 0.1), [colored(0.1), colored(0.2), colored(0.3)]),
        ] {
            assert!(other.0 != first.0 && other.1 != first.1, "another mask, another colour, another order");
        }
    }

    fn stage() -> (RenderWorld3D, [Shape; 1], Stood) {
        let mut world = RenderWorld3D::default();
        world.instances = [0.0, 10.0, 20.0].map(thing).to_vec();
        world.instance_materials = vec![0];
        world.materials = vec![GpuMaterial::default()];
        let shapes = [Shape { name: 7, ball: Ball { center: Vec3::X, radius: 0.5 }, materials: 1 }];
        let mut stood = Stood::default();
        stood.learn(&world, &shapes);
        (world, shapes, stood)
    }

    #[test]
    fn only_what_is_another_counts() {
        let (mut world, shapes, mut stood) = stage();
        // The world joins ranges, so still things are in them as well.
        world.instances[1] = thing(12.0);
        world.moved = vec![0..3];
        assert_eq!(stood.changes(&world, &shapes), [ball(10.0), ball(12.0)]);
        assert_eq!(stood.changes(&world, &shapes), []);
        world.materials[0].base_color = [0.5; 4];
        world.moved = vec![2..3];
        assert_eq!(stood.changes(&world, &shapes), [ball(20.0), ball(20.0)]);
    }

    #[test]
    fn what_comes_and_goes_counts_once() {
        let (mut world, shapes, mut stood) = stage();
        world.instances.truncate(2);
        assert_eq!(stood.changes(&world, &shapes), [ball(20.0)]);
        world.instances[0] = bytemuck::Zeroable::zeroed();
        world.instances.push(thing(30.0));
        world.moved = vec![0..1, 2..3];
        assert_eq!(stood.changes(&world, &shapes), [ball(0.0), ball(30.0)]);
        assert_eq!(stood.changes(&world, &shapes), []);
    }

    #[test]
    fn a_list_from_a_file_is_compared_whatever_its_order() {
        let (mut world, shapes, _) = stage();
        world.instances.push(thing(20.0));
        let before = all(&world, &shapes);
        world.instances.rotate_left(1);
        assert_eq!(differences(&before, &all(&world, &shapes)), []);
        // One of the two at 20 m goes, and another one comes.
        world.instances[1] = thing(30.0);
        assert_eq!(differences(&before, &all(&world, &shapes)), [ball(20.0), ball(30.0)]);
        world.materials[0].base_color = [0.5; 4];
        assert_eq!(differences(&all(&stage().0, &shapes), &all(&world, &shapes)).len(), 7);
        let other = [Shape { name: 8, ..shapes[0] }];
        assert_eq!(differences(&all(&world, &shapes), &all(&world, &other)).len(), 8);
        let volume = LightProbeVolume {
            entity: 0,
            position: Vec3::ZERO,
            rotation: glam::Quat::IDENTITY,
            half_extent: Vec3::ONE,
            spacing: 1.0,
            blend: 0.0,
            priority: 0,
        };
        world.instances = [thing(60.0), thing(70.0)].to_vec();
        assert_eq!(seen_from(&volume, &all(&world, &shapes)).len(), 1);
    }

    #[test]
    fn many_balls_become_few_that_hold_them() {
        let balls: Vec<_> = (0..1000u16).map(|at| ball(f32::from(at))).collect();
        let few = together(balls.clone());
        assert!(few.len() <= BALLS);
        assert!(balls.iter().all(|b| few.iter().any(|f| f.center.distance(b.center) + b.radius <= f.radius + 1.0e-3)));
    }
}
