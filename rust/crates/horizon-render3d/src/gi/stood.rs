//! What stood where, to say which things are others now and where they are.

use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use horizon_nanite::MeshAsset;
use horizon_nanite::gpu::{CLASS_GROUND, GpuInstance, GpuMaterial, INSTANCE_PART, INSTANCE_VISIBLE, INSTANCE_WHOLE};

use super::keep::{mesh_name, mixed};
use super::sight::{Ball, SMALLEST, balls_in};
use crate::glass::is_glass;
use crate::glass::panes::LEAST;
use crate::{LightProbeVolume, RenderWorld3D};

/// Balls that are looked for one by one in a frame. More of them are put together, those beside each other in space.
const BALLS: usize = 64;
/// The same when a scene is compared with its file, which happens once.
const BALLS_OF_A_FILE: usize = 4096;
/// Frames that a thing moves before the probes no longer follow it. A fan never stops, and they would never be done.
const RESTLESS: u32 = 120;
/// Frames that it stands still before they look at it again.
const REST: u32 = 30;
/// A thing that never stands still goes somewhere as long as it gets a tenth of its radius away from where it was within so many frames.
/// Otherwise it turns or shakes in its place.
const GOES: (f32, u32) = (0.1, 60);
/// How often in a row a thing may go far in one frame until the light beside it takes its turns again.
const FAR: u32 = 8;

/// Metres. A plant that ends further away than this never does. `ENDLESS` in cull.wgsl.
const ENDLESS: f32 = 1.0e30;

/// Whether it is one of the small plants that are only there around the camera. No probe sees them, see `VIEW_OF_PROBE`, or its light
/// would be another one wherever somebody has walked.
fn ends(instance: &GpuInstance) -> bool {
    let both = INSTANCE_PART | INSTANCE_WHOLE;
    instance.flags & both == both && f32::from_bits(instance.user) < ENDLESS
}

/// What is known of a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// Tells it from others in every run.
    pub name: u64,
    /// The same for meshes that differ in nothing but their normals and what else is on their vertices.
    pub outline: u64,
    pub ball: Ball,
    pub materials: u32,
}

impl Shape {
    pub const NONE: Self = Self { name: 0, outline: 0, ball: Ball { center: Vec3::ZERO, radius: 0.0 }, materials: 0 };

    pub fn of(mesh: &dyn MeshAsset) -> Self {
        let header = mesh.header();
        let (low, high) = (Vec3::from(header.bounds_min), Vec3::from(header.bounds_max));
        let ball = Ball { center: (low + high) * 0.5, radius: (high - low).length() * 0.5 };
        Self { name: mesh_name(mesh), outline: mixed(2, bytemuck::bytes_of(header)), ball, materials: header.material_slot_count }
    }
}

/// A thing as it was when it was last looked at.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Thing {
    /// Nothing for what no probe can see. That goes for bottles and drinking glasses too, see panes.rs, and for figures with
    /// bones, which are left out of the faces.
    ball: Option<Ball>,
    /// All that decides how it looks to a probe.
    look: u64,
}

impl Thing {
    fn of(instance: &GpuInstance, world: &RenderWorld3D, shapes: &[Shape]) -> Self {
        let shape = shapes.get(instance.mesh as usize).filter(|_| instance.flags & INSTANCE_VISIBLE != 0 && instance.pose == 0 && !ends(instance));
        let Some(shape) = shape else { return Self { ball: None, look: 0 } };
        let rows = instance.world;
        let place = |p: Vec3| Vec3::from(rows.map(|row| Vec3::new(row[0], row[1], row[2]).dot(p) + row[3]));
        let axis = |at: usize| Vec3::from(rows.map(|row| row[at])).length();
        let scale = axis(0).max(axis(1)).max(axis(2));
        let of = |name: u64| mixed(name ^ u64::from(instance.flags), bytemuck::bytes_of(&rows));
        let mut look = of(shape.name);
        let first = instance.material_base as usize;
        let mut clear = true;
        for at in world.instance_materials.iter().skip(first).take(shape.materials.max(1) as usize) {
            for material in with_layers(world, *at) {
                look = mixed(look, bytemuck::bytes_of(&material));
                clear &= is_glass(&material);
            }
        }
        let radius = shape.ball.radius * largest(&rows, scale);
        if clear && radius < LEAST {
            return Self { ball: None, look: 0 };
        }
        // A pane ends what a probe sees of a room, and that is all.
        if clear {
            look = of(shape.outline);
        }
        Self { ball: Some(Ball { center: place(shape.ball.center), radius }), look }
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

/// A thing that moved a moment ago.
struct Mover {
    /// Frames in which it moved, and those since the last of them.
    moved: u32,
    still: u32,
    /// Where it was when the probes last heard of it.
    told: Option<Ball>,
    /// Where it was when it last got away from its place, and the frames since, see [`GOES`].
    left: Vec3,
    stays: u32,
}

/// All instances of a world, by their place in it.
#[derive(Default)]
pub struct Stood {
    things: Vec<Thing>,
    movers: BTreeMap<usize, Mover>,
    /// Where something appeared or was gone from one frame to the next, see `jumped`.
    jumped: Vec<Ball>,
}

impl Stood {
    /// Where things are that went farther than their own radius in this frame, and where they were, and those that came or went.
    pub fn jumped(&mut self) -> Vec<Ball> {
        together(std::mem::take(&mut self.jumped), BALLS)
    }

    pub fn len(&self) -> usize {
        self.things.len()
    }

    pub fn is_known(&self) -> bool {
        !self.things.is_empty()
    }

    /// Whether something moved a moment ago. Then `changes` has to be asked in frames without any movement too.
    pub fn has_movers(&self) -> bool {
        !self.movers.is_empty()
    }

    /// Whether something that the probes had left alone stands still now. They look at it again after some frames, which have to be
    /// drawn for that.
    pub fn comes_to_rest(&self) -> bool {
        self.movers.values().any(|mover| mover.moved > RESTLESS && mover.still > 0)
    }

    /// Where things are that the probes have left alone because they never stand still, and which of them go somewhere.
    pub fn restless(&self) -> Vec<(Ball, bool)> {
        let restless = self.movers.iter().filter(|(_, mover)| mover.moved > RESTLESS);
        restless.filter_map(|(at, mover)| Some((self.things.get(*at)?.ball?, mover.stays < GOES.1))).collect()
    }

    /// Where things are that moved a moment ago or still do, and where the probes last heard of them.
    pub fn on_the_move(&self) -> Vec<Ball> {
        let now = |at: &usize| self.things.get(*at).and_then(|thing| thing.ball);
        together(self.movers.iter().flat_map(|(at, mover)| [mover.told, now(at)]).flatten().collect(), BALLS)
    }

    pub fn forget(&mut self) {
        self.things.clear();
        self.movers.clear();
    }

    pub fn learn(&mut self, world: &RenderWorld3D, shapes: &[Shape]) {
        self.forget();
        self.things.extend(world.instances.iter().map(|instance| Thing::of(instance, world, shapes)));
    }

    /// All that can be seen in a world, and its volumes of probes. The numbers of meshes and materials are none of it, because they depend on what was loaded
    /// first.
    pub fn all(&self, world: &RenderWorld3D, shapes: &[Shape]) -> Vec<Known> {
        let known = |(at, instance): (usize, &GpuInstance)| {
            let ball = Thing::of(instance, world, shapes).ball?;
            let shape = &shapes[instance.mesh as usize];
            let first = instance.material_base as usize;
            let slots = world.instance_materials.iter().skip(first).take(shape.materials.max(1) as usize);
            let materials: Vec<_> = slots.flat_map(|at| with_layers(world, *at)).collect();
            let clear = materials.iter().all(is_glass);
            let mut colors = [0.0; 2];
            if !clear {
                let sum = |numbers: &mut dyn Iterator<Item = f32>| {
                    (1..).zip(numbers).map(|(at, number)| number * (0.5 + (at as f32 * 0.618_034).fract())).sum::<f32>()
                };
                // Where the mask of a ground lies, and how hard its edges are.
                let mask = |material: &GpuMaterial| {
                    let [across, along] = material.uv_scale;
                    let mask = [material.clearcoat, material.clearcoat_roughness, material.metallic, across, along];
                    (material.shader_class == CLASS_GROUND).then_some(mask).into_iter().flatten()
                };
                colors = [
                    sum(&mut (materials.iter())
                        .flat_map(|material| material.base_color.into_iter().chain(material.reserved).chain(mask(material)))),
                    sum(&mut materials.iter().flat_map(|material| material.emissive)),
                ];
            }
            Some(Known {
                center: ball.center.into(),
                radius: ball.radius,
                world: instance.world,
                colors,
                mesh: if clear { shape.outline } else { shape.name },
                restless: self.movers.get(&at).is_some_and(|mover| mover.moved > RESTLESS).into(),
                instance: at as u32,
            })
        };
        // Light goes from one volume to another too, so one that came or went is something that others see.
        let volumes = world.light_probes.iter().flat_map(|volume| {
            (0..).zip(balls_in(volume)).map(|(number, ball): (u64, Ball)| Known {
                center: ball.center.into(),
                radius: ball.radius,
                world: [
                    ball.center.extend(volume.spacing).into(),
                    volume.rotation.into(),
                    volume.half_extent.extend(0.0).into(),
                ],
                colors: [0.0; 2],
                mesh: mixed(number, b"light probes"),
                restless: 0,
                instance: u32::MAX,
            })
        });
        world.instances.iter().enumerate().filter_map(known).chain(volumes).collect()
    }

    /// Finds what never rested when a list was written, wherever it is `now`, and leaves it alone again until it rests.
    pub fn leave_alone(&mut self, before: &[Known], now: &mut [Known]) {
        for old in before.iter().filter(|thing| thing.restless != 0) {
            let far = |thing: &Known| Vec3::from(thing.center).distance_squared(old.center.into());
            let same = now.iter_mut().filter(|thing| thing.mesh == old.mesh);
            if let Some(thing) = same.min_by(|a, b| far(a).total_cmp(&far(b))) {
                thing.restless = 1;
                let ball = old.ball();
                let restless = Mover { moved: RESTLESS + 1, still: 0, told: Some(ball), left: ball.center, stays: GOES.1 };
                self.movers.entry(thing.instance as usize).or_insert(restless).moved = RESTLESS + 1;
            }
        }
    }

    /// Where things are, and where they were, that aren't what they were. Only those are looked at that the world says moved,
    /// unless it doesn't tell of all of them. One that goes on moving is left out until it stands still.
    pub fn changes(&mut self, world: &RenderWorld3D, shapes: &[Shape], tells: bool) -> Vec<Ball> {
        let count = world.instances.len();
        let whole = [0..count as u32];
        let mut balls = vec![];
        // Those that are gone, and those that are new.
        balls.extend(self.things.drain(count.min(self.things.len())..).filter_map(|thing| thing.ball));
        self.jumped.extend(&balls);
        balls.extend(self.movers.split_off(&count).into_values().filter_map(|mover| mover.told));
        self.movers.values_mut().for_each(|mover| (mover.still, mover.stays) = (mover.still + 1, mover.stays.saturating_add(1)));
        self.things.resize(count, Thing { ball: None, look: 0 });
        for at in if tells { &world.moved[..] } else { &whole[..] }.iter().flat_map(|range| range.start as usize..(range.end as usize).min(count)) {
            let now = Thing::of(&world.instances[at], world, shapes);
            let before = std::mem::replace(&mut self.things[at], now);
            if before == now {
                continue;
            }
            let center = |thing: &Thing| thing.ball.map_or(Vec3::ZERO, |ball| ball.center);
            let new = Mover { moved: 0, still: 0, told: before.ball, left: center(&before), stays: 0 };
            let mover = self.movers.entry(at).or_insert(new);
            (mover.moved, mover.still) = (mover.moved + 1, 0);
            if now.ball.is_some_and(|ball| ball.center.distance(mover.left) > ball.radius * GOES.0) {
                (mover.left, mover.stays) = (center(&now), 0);
            }
            let went_far = match (before.ball, now.ball) {
                (Some(before), Some(now)) => before.center.distance(now.center) > before.radius.min(now.radius),
                (before, now) => before.is_some() != now.is_some(),
            };
            if went_far && mover.moved <= FAR {
                self.jumped.extend([before.ball, now.ball].into_iter().flatten());
            }
            if mover.moved <= RESTLESS {
                mover.told = now.ball;
                balls.extend([before.ball, now.ball].into_iter().flatten());
            }
        }
        let things = &self.things;
        self.movers.retain(|at, mover| {
            let rests = mover.still >= REST;
            if rests && mover.moved > RESTLESS {
                balls.extend([mover.told, things[*at].ball].into_iter().flatten());
            }
            !rests
        });
        together(balls, BALLS)
    }
}

/// A thing as a file knows it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Known {
    center: [f32; 3],
    radius: f32,
    world: [[f32; 4]; 3],
    /// What its materials reflect and what they glow with, each as one sum with a weight for every number.
    colors: [f32; 2],
    /// The mesh. It is the same number in every run, and on every machine.
    mesh: u64,
    /// 1 for one that never stood still. Then it only counts that it is there.
    restless: u32,
    /// Its place in the world of this run, which means nothing in a file.
    instance: u32,
}

impl Known {
    fn ball(&self) -> Ball {
        Ball { center: self.center.into(), radius: self.radius }
    }

    /// Whether both are the same thing at the same place. A browser rounds a sine and a power otherwise than Windows does, so the
    /// numbers of a turned thing aren't the same there to the last bit.
    fn is(&self, other: &Self) -> bool {
        let numbers = |thing: &Self| thing.world.as_flattened().iter().chain(&thing.colors).copied().collect::<Vec<_>>();
        self.mesh == other.mesh && numbers(self).into_iter().zip(numbers(other)).all(|(a, b)| (a - b).abs() <= leeway(a))
    }
}

/// How far a number may be from this one and still be the same.
fn leeway(number: f32) -> f32 {
    number.abs().max(1.0) * 1.0e-4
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

/// Where the things are that only one of the lists has. The order in them doesn't matter, and those that never rest are left out.
pub fn differences(before: &[Known], now: &[Known]) -> Vec<Ball> {
    let rests = |list: &[Known]| list.iter().filter(|thing| thing.restless == 0).copied().collect::<Vec<_>>();
    let mut now = rests(now);
    now.sort_unstable_by(|a, b| a.mesh.cmp(&b.mesh).then(a.center[0].total_cmp(&b.center[0])));
    let mut found = vec![false; now.len()];
    let mut balls = vec![];
    for thing in rests(before) {
        let [low, high] = [-1.0, 1.0].map(|side| thing.center[0] + side * 2.0 * leeway(thing.center[0]));
        let first = now.partition_point(|other| (other.mesh, other.center[0]) < (thing.mesh, low));
        let near = now[first..].iter().take_while(|other| other.mesh == thing.mesh && other.center[0] <= high);
        match (first..).zip(near).find(|(at, other)| !found[*at] && thing.is(other)) {
            Some((at, _)) => found[at] = true,
            None => balls.push(thing.ball()),
        }
    }
    balls.extend(now.iter().zip(&found).filter(|(_, found)| !**found).map(|(thing, _)| thing.ball()));
    // What only looks different is in both lists.
    balls.sort_unstable_by_key(|ball| ball.center.extend(ball.radius).to_array().map(f32::to_bits));
    balls.dedup();
    together(balls, BALLS_OF_A_FILE)
}

/// The same balls, or at most so many that hold all of them. Two far from each other would make one that all probes see, so
/// those go together that are in the same cell of a grid, the finest one that has so few cells with something in them.
fn together(balls: Vec<Ball>, most: usize) -> Vec<Ball> {
    if balls.len() <= most {
        return balls;
    }
    let low = balls.iter().map(|ball| ball.center).fold(Vec3::INFINITY, Vec3::min);
    let high = balls.iter().map(|ball| ball.center).fold(Vec3::NEG_INFINITY, Vec3::max);
    let mut cell = (high - low).max_element().max(1.0e-3) / 1024.0;
    loop {
        let mut cells: BTreeMap<[u32; 3], Ball> = BTreeMap::new();
        for ball in &balls {
            let at = ((ball.center - low) / cell).to_array().map(|v| v as u32);
            cells.entry(at).and_modify(|all| *all = all.with(*ball)).or_insert(*ball);
            if cells.len() > most {
                break;
            }
        }
        if cells.len() <= most {
            return cells.into_values().collect();
        }
        cell *= 2.0;
    }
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
            (all(&world, &shapes)[0].colors, whole)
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
        let shapes = [Shape { name: 7, outline: 3, ball: Ball { center: Vec3::X, radius: 0.5 }, materials: 1 }];
        let mut stood = Stood::default();
        stood.learn(&world, &shapes);
        (world, shapes, stood)
    }

    fn all(world: &RenderWorld3D, shapes: &[Shape]) -> Vec<Known> {
        Stood::default().all(world, shapes)
    }

    #[test]
    fn only_what_is_another_counts() {
        let (mut world, shapes, mut stood) = stage();
        // The world joins ranges, so still things are in them as well.
        world.instances[1] = thing(12.0);
        world.moved = vec![0..3];
        assert_eq!(stood.changes(&world, &shapes, true), [ball(10.0), ball(12.0)]);
        assert_eq!(stood.changes(&world, &shapes, true), []);
        world.materials[0].base_color = [0.5; 4];
        let every = [0.0, 0.0, 12.0, 12.0, 20.0, 20.0].map(ball);
        assert_eq!(stood.changes(&world, &shapes, true), every);
        // What went in a world that nobody drew isn't named by the next one.
        world.instances[0] = bytemuck::Zeroable::zeroed();
        world.moved.clear();
        assert_eq!(stood.changes(&world, &shapes, false), [ball(0.0)]);
        assert_eq!(stood.changes(&world, &shapes, false), []);
    }

    #[test]
    fn plants_that_come_and_go_with_the_camera_are_nothing_to_the_probes() {
        let (mut world, shapes, mut stood) = stage();
        let plant = |x: f32, reach: f32| GpuInstance { flags: INSTANCE_VISIBLE | INSTANCE_PART | INSTANCE_WHOLE, user: reach.to_bits() & !1, ..thing(x) };
        let known = all(&world, &shapes);
        world.instances.push(plant(30.0, 40.0));
        world.moved = vec![3..4];
        assert_eq!((stood.changes(&world, &shapes, true), all(&world, &shapes)), (vec![], known));
        world.instances.pop();
        assert_eq!(stood.changes(&world, &shapes, true), []);
        // A bush that hides somebody is always there.
        world.instances.push(plant(30.0, f32::MAX));
        assert_eq!(stood.changes(&world, &shapes, true), [ball(30.0)]);
    }

    #[test]
    fn what_never_rests_is_left_alone_until_it_does() {
        let (mut world, shapes, mut stood) = stage();
        world.moved = vec![1..2];
        let mut told = 0;
        for frame in 0..1000u16 {
            world.instances[1] = thing(10.0 + f32::from(frame % 7 + 1));
            told += u32::from(!stood.changes(&world, &shapes, true).is_empty());
        }
        assert_eq!(told, RESTLESS);
        assert!(!stood.comes_to_rest());
        world.moved.clear();
        assert!(stood.changes(&world, &shapes, true).is_empty() && stood.comes_to_rest());
        let after: Vec<_> = (0..100).map(|_| stood.changes(&world, &shapes, true)).filter(|balls| !balls.is_empty()).collect();
        // It was at 11 m when they last heard of it, and stands at 16 m.
        assert_eq!(after, [[ball(11.0 + ((RESTLESS - 1) % 7) as f32), ball(10.0 + (999 % 7 + 1) as f32)]]);
        assert!(!stood.has_movers() && !stood.comes_to_rest());
        // A figure is nothing to them, wherever it goes.
        world.instances[1].pose = 2;
        stood.learn(&world, &shapes);
        world.instances[1].world[0][3] = 40.0;
        world.moved = vec![1..2];
        assert_eq!((stood.changes(&world, &shapes, true), all(&world, &shapes).len()), (vec![], 2));
    }

    #[test]
    fn what_never_rests_says_where_it_is_and_whether_it_goes_somewhere() {
        let (mut world, shapes, mut stood) = stage();
        world.moved = vec![1..2];
        let mut go = |x: f32| {
            world.instances[1] = thing(x);
            stood.changes(&world, &shapes, true);
            stood.restless()
        };
        // The probes hear of it until then, and look for themselves.
        let known = (0..RESTLESS).filter(|frame| !go(10.05 + *frame as f32 * 0.05).is_empty()).count();
        assert_eq!(known, 0);
        assert_eq!(go(20.0), [(ball(20.0), true)]);
        // It shakes, and after a while it is clear that it won't go away.
        let shakes = |frame: u32| 20.0 + 0.02 * (frame % 3) as f32;
        let goes: Vec<bool> = (0..GOES.1 + 10).map(|frame| go(shakes(frame))[0].1).collect();
        assert_eq!(goes.iter().filter(|goes| **goes).count() as u32, GOES.1 - 1);
        assert!(!goes[goes.len() - 1]);
        assert_eq!(go(25.0), [(ball(25.0), true)]);
    }

    #[test]
    fn what_goes_far_in_a_frame_is_told_apart_from_what_walks() {
        let (mut world, shapes, mut stood) = stage();
        world.moved = vec![1..2];
        let mut go = |stood: &mut Stood, x: f32| {
            world.instances[1] = thing(x);
            stood.changes(&world, &shapes, true);
            stood.jumped()
        };
        assert_eq!(go(&mut stood, 10.5), []);
        assert_eq!(go(&mut stood, 14.0), [ball(10.5), ball(14.0)]);
        assert_eq!(go(&mut stood, 14.0), []);
        // One that does nothing else is left alone after a while.
        let told = (0..100).filter(|turn| !go(&mut stood, 20.0 + 5.0 * (turn % 2) as f32).is_empty()).count();
        assert_eq!(told as u32, FAR - 2);
        world.instances.truncate(1);
        world.moved.clear();
        stood.changes(&world, &shapes, true);
        assert_eq!(stood.jumped().len(), 2);
    }

    #[test]
    fn what_comes_and_goes_counts_once() {
        let (mut world, shapes, mut stood) = stage();
        world.instances.truncate(2);
        assert_eq!(stood.changes(&world, &shapes, true), [ball(20.0)]);
        world.instances[0] = bytemuck::Zeroable::zeroed();
        world.instances.push(thing(30.0));
        world.moved = vec![0..1, 2..3];
        assert_eq!(stood.changes(&world, &shapes, true), [ball(0.0), ball(30.0)]);
        assert_eq!(stood.changes(&world, &shapes, true), []);
    }

    #[test]
    fn a_drinking_glass_is_nothing_to_a_probe_and_a_pane_is() {
        let (mut world, mut shapes, mut stood) = stage();
        let count = |world: &RenderWorld3D, shapes: &[Shape]| all(world, shapes).len();
        world.moved = vec![0..3];
        world.materials[0].shader_class = horizon_nanite::gpu::CLASS_GLASS;
        assert_eq!((count(&world, &shapes), stood.changes(&world, &shapes, true).len()), (3, 6));
        // They are drawn twice as wide.
        shapes[0].ball.radius = 0.1;
        stood.learn(&world, &shapes);
        world.instances[1] = thing(12.0);
        assert_eq!((count(&world, &shapes), stood.changes(&world, &shapes, true).len()), (0, 0));
        world.materials[0].shader_class = 0;
        assert_eq!(count(&world, &shapes), 3);
        // Of a pane only the shape counts.
        shapes[0].ball.radius = 0.5;
        let before = all(&world, &shapes);
        world.materials[0].shader_class = horizon_nanite::gpu::CLASS_GLASS;
        let pane = all(&world, &shapes);
        world.materials[0].base_color = [0.5; 4];
        shapes[0].name = 8;
        assert_eq!((differences(&before, &pane).len(), differences(&pane, &all(&world, &shapes)).len()), (3, 0));
        shapes[0].outline = 4;
        assert_eq!(differences(&pane, &all(&world, &shapes)).len(), 3);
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
        assert_eq!(differences(&all(&stage().0, &shapes), &all(&world, &shapes)).len(), 4);
        let other = [Shape { name: 8, ..shapes[0] }];
        assert_eq!(differences(&all(&world, &shapes), &all(&world, &other)).len(), 4);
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
        // A volume that came beside it since then, moved a little, and one that is still what it was.
        world.light_probes = vec![volume];
        let alone = seen_from(&volume, &all(&world, &shapes));
        let beside = LightProbeVolume { entity: 1, position: Vec3::X * 2.0, ..volume };
        world.light_probes.push(beside);
        let two = seen_from(&volume, &all(&world, &shapes));
        assert_eq!(differences(&two, &two), []);
        assert_eq!(differences(&alone, &two), [Ball { center: beside.position, radius: 1.0 }]);
        world.light_probes[1].spacing = 0.5;
        assert_eq!(differences(&two, &seen_from(&volume, &all(&world, &shapes))).len(), 1);
    }

    /// A browser gives the last bits of a turned thing's matrix and of a color otherwise than Windows.
    #[test]
    fn a_number_that_was_rounded_otherwise_is_the_same() {
        let (mut world, shapes, _) = stage();
        world.instances = (0..200u16).map(|at| thing(f32::from(at / 4) * 0.5 - 40.0)).collect();
        (0..200).for_each(|at| world.instances[at].world[1][3] = (at % 4) as f32);
        let before = all(&world, &shapes);
        for (at, instance) in world.instances.iter_mut().enumerate() {
            let off = if at % 3 == 0 { 7.6e-6 } else { -7.6e-6 };
            instance.world.as_flattened_mut().iter_mut().for_each(|number| *number += off);
        }
        world.materials[0].base_color = [1.0 - 6.0e-8; 4];
        assert_eq!(differences(&before, &all(&world, &shapes)), []);
        // A millimetre is another place, and a color a little darker is another one.
        world.instances[7].world[1][3] += 0.001;
        assert_eq!(differences(&before, &all(&world, &shapes)).len(), 2);
        world.materials[0].base_color[1] = 0.99;
        assert_eq!(differences(&before, &all(&world, &shapes)).len(), 400);
    }

    #[test]
    fn what_never_rested_is_left_alone_after_the_next_start() {
        let (mut world, shapes, mut stood) = stage();
        world.moved = vec![1..2];
        let last = RESTLESS + 1;
        for frame in 1..=last {
            world.instances[1] = thing(10.0 + (frame % 5) as f32 * 0.5);
            stood.changes(&world, &shapes, true);
        }
        let before = stood.all(&world, &shapes);
        assert_eq!(before.iter().map(|thing| thing.restless).collect::<Vec<_>>(), [0, 1, 0]);
        // At the next start it is somewhere else, and has another number.
        world.instances = [20.0, 0.0, 11.3].map(thing).to_vec();
        let mut next = Stood::default();
        next.learn(&world, &shapes);
        let mut now = next.all(&world, &shapes);
        next.leave_alone(&before, &mut now);
        assert_eq!(differences(&before, &now), []);
        world.moved = vec![2..3];
        world.instances[2] = thing(11.5);
        assert_eq!(next.changes(&world, &shapes, true), []);
        // Once it stands still it is looked at.
        world.moved.clear();
        let after: Vec<_> = (0..100).map(|_| next.changes(&world, &shapes, true)).filter(|balls| !balls.is_empty()).collect();
        assert_eq!(after, [[ball(10.0 + (last % 5) as f32 * 0.5), ball(11.5)]]);
    }

    #[test]
    fn many_balls_become_few_that_hold_them() {
        let balls: Vec<_> = (0..1000u16).map(|at| ball(f32::from(at))).collect();
        let few = together(balls.clone(), BALLS);
        assert!(few.len() <= BALLS);
        // Two heaps far apart, in turns and one larger than the other.
        let heaps = (0..999u16).map(|at| ball(f32::from(at % 2) * 1000.0 + f32::from(at % 10))).collect();
        assert!(together(heaps, BALLS).iter().all(|ball| ball.radius < 20.0));
        assert!(balls.iter().all(|b| few.iter().any(|f| f.center.distance(b.center) + b.radius <= f.radius + 1.0e-3)));
    }
}
