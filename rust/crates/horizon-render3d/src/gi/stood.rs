//! What stood where, to say which things are others now and where they are.

use glam::Vec3;
use horizon_nanite::MeshAsset;
use horizon_nanite::gpu::{GpuInstance, INSTANCE_VISIBLE};

use super::keep::{mesh_name, mixed};
use super::sight::Ball;
use crate::RenderWorld3D;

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
            if let Some(material) = world.materials.get(*at as usize) {
                look = mixed(look, bytemuck::bytes_of(material));
            }
        }
        Self { ball: Some(Ball { center: place(shape.ball.center), radius: shape.ball.radius * largest(&rows, scale) }), look }
    }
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
    use horizon_nanite::gpu::GpuMaterial;

    use super::*;

    fn thing(x: f32) -> GpuInstance {
        let world = [[2.0, 0.0, 0.0, x], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
        GpuInstance { world, flags: INSTANCE_VISIBLE, ..bytemuck::Zeroable::zeroed() }
    }
    fn ball(x: f32) -> Ball {
        Ball { center: Vec3::new(x + 2.0, 0.0, 0.0), radius: 1.0 }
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
    fn many_balls_become_few_that_hold_them() {
        let balls: Vec<_> = (0..1000u16).map(|at| ball(f32::from(at))).collect();
        let few = together(balls.clone());
        assert!(few.len() <= BALLS);
        assert!(balls.iter().all(|b| few.iter().any(|f| f.center.distance(b.center) + b.radius <= f.radius + 1.0e-3)));
    }
}
