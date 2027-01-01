//! What emitters throw. A component only says how it should be, and here is what has come of it: how many were born so far,
//! which picture they have, and how high the ground below them is.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3, IVec2, Vec2, Vec3};

use super::super::materials::{MaterialTable, RunId, textured};
use super::super::textures::{TextureTable, Used};
use super::super::uses::{UseTable, UsesId};
use crate::components2d::ParticleSpace;
use crate::components3d::{
    AssetPath, Material3D, MaterialMaps3D, ParticleBlend3D, ParticleEmitter3D, ParticleLands3D, ParticleLook3D, ParticleShape3D,
};
use crate::physics3d::Physics3D;
use crate::render3d::wind::IN_A_GUST;
use crate::render3d::particles::{Emitter, Floor, Lands, Look, NO_GROUND, Shape};
use crate::scene::{ComponentId, World};

/// Rays that all emitters together cast in a frame.
const RAYS: u32 = 512;
/// The most cells along each side of what is known of the ground, and metres of the smallest and the largest of them.
const MOST_CELLS: i32 = 64;
const CELL: [f32; 2] = [0.125, 4.0];
/// Metres from the top of an emitter down to the last ground that counts.
const DEEP: f32 = 200.0;
/// Metres that an emitter may go up or down before the ground is looked at from its new height.
const CLIMBS: f32 = 1.0;
/// Texels that a picture gets along its side.
const TEXELS: f32 = 256.0;
/// Seconds by which the time of a world may go back before everything begins anew.
const BACK: f64 = 1.0;

/// What is known of the ground below an emitter.
pub(super) struct Ground {
    pub floor: Arc<Floor>,
    /// The cell whose height is in each place, and whether it is still right.
    of: Vec<IVec2>,
    right: Vec<bool>,
    /// How many aren't, and where to go on.
    left: u32,
    next: usize,
    top: f32,
    layer: u32,
    version: u64,
}

impl Ground {
    pub fn new(cell: f32, side: i32, top: f32, layer: u32) -> Self {
        let count = (side * side) as usize;
        let floor = Floor { low: IVec2::ZERO, cell, side: side as u32, heights: vec![NO_GROUND; count] };
        // Nobody asks for this cell.
        let of = vec![IVec2::MAX; count];
        Self { floor: Arc::new(floor), of, right: vec![false; count], left: count as u32, next: 0, top, layer, version: 0 }
    }

    /// Looks down on the cells around `middle` that nobody knows yet, or where something has changed.
    pub fn look_down(&mut self, middle: Vec2, physics: &Physics3D, budget: &mut u32) {
        let (cell, side) = (self.floor.cell, self.floor.side as i32);
        let low = (middle / cell).floor().as_ivec2() - side / 2;
        let version = physics.ground_version();
        if version != self.version {
            match physics.ground_changes(self.version) {
                Some(boxes) if self.version != 0 => {
                    for (from, to) in boxes {
                        let (from, to) = ((Vec2::new(from.x, from.z) / cell).floor().as_ivec2(), (Vec2::new(to.x, to.z) / cell).floor().as_ivec2());
                        for (of, right) in self.of.iter().zip(&mut self.right) {
                            if *right && of.cmpge(from).all() && of.cmple(to).all() {
                                *right = false;
                                self.left += 1;
                            }
                        }
                    }
                }
                _ => {
                    self.right.fill(false);
                    self.left = self.right.len() as u32;
                }
            }
            self.version = version;
        }
        if low != self.floor.low || self.of[0] == IVec2::MAX {
            let floor = Arc::make_mut(&mut self.floor);
            floor.low = low;
            for z in 0..side {
                for x in 0..side {
                    let now = low + IVec2::new(x, z);
                    let place = place_of(now, side);
                    if self.of[place] != now {
                        self.of[place] = now;
                        floor.heights[place] = NO_GROUND;
                        self.left += u32::from(std::mem::replace(&mut self.right[place], false));
                    }
                }
            }
        }
        if self.left == 0 || *budget == 0 {
            return;
        }
        let floor = Arc::make_mut(&mut self.floor);
        for _ in 0..self.right.len() {
            if self.left == 0 || *budget == 0 {
                return;
            }
            let place = self.next;
            self.next = (place + 1) % self.right.len();
            if self.right[place] {
                continue;
            }
            let at = (self.of[place].as_vec2() + 0.5) * cell;
            let hit = physics.ground_below(Vec3::new(at.x, self.top, at.y), DEEP, self.layer);
            floor.heights[place] = hit.map_or(NO_GROUND, |hit| hit.point.y);
            self.right[place] = true;
            self.left -= 1;
            *budget -= 1;
        }
    }
}

fn place_of(cell: IVec2, side: i32) -> usize {
    (cell.y.rem_euclid(side) * side + cell.x.rem_euclid(side)) as usize
}

/// The picture of an emitter as a material of the scene, because that is where the renderer finds textures.
struct Picture {
    asset: AssetPath,
    run: RunId,
    uses: Option<UsesId>,
    /// Of the texture table when it was made.
    version: u32,
}

/// An emitter as long as its component is there.
struct Flow {
    id: u64,
    /// The world's seconds in the last frame that had it.
    time: f64,
    born: f64,
    /// For how long it has made particles by its rate without a stop.
    since: f64,
    /// Seconds since it has appeared.
    age: f64,
    /// [`ParticleEmitter3D::thrown`] as it was then.
    thrown: u32,
    /// Those that were thrown since a frame was last drawn.
    fresh: u32,
    /// When the last of them is gone.
    until: f64,
    /// The walk that last came by.
    walk: u32,
    ground: Option<Ground>,
    picture: Option<Picture>,
}

#[derive(Default)]
pub(super) struct Flows {
    by_component: HashMap<ComponentId, Flow>,
    /// Those that this frame has listed, and where they are.
    pub listed: Vec<(ComponentId, Affine3)>,
    /// What the renderer gets.
    pub out: Vec<Emitter>,
    ids: u64,
    walk: u32,
    /// There is one whose particles land on something.
    pub lands: bool,
}

/// What a frame has for all emitters.
pub(super) struct Around<'w> {
    pub world: &'w World,
    pub time: f64,
    /// Metres a second of the wind, on average.
    pub wind: Vec3,
    pub camera: Option<Vec3>,
    /// The camera's topmost surface, shared with rain and snow.
    pub roofs: Option<&'w Arc<Floor>>,
    /// The last frame is, or will be, on the screen.
    pub drawn: bool,
    /// Nothing of the last frame counts any more.
    pub cut: bool,
}

/// Outdoor, wind-driven precipitation can reuse the already populated
/// weather grid. A drip, an indoor fountain, a filtered collision layer or
/// an emitter beyond the map keeps its own collision height.
fn rain_sheet(from: &ParticleEmitter3D, origin: Vec3, half: Vec3, floor: &Floor) -> bool {
    if from.space != ParticleSpace::World || from.layer != crate::physics3d::ALL_LAYERS
        || from.sprite != ParticleLook3D::Drop || from.collision != ParticleLands3D::Splashes
        || from.shape != ParticleShape3D::Box || from.wind <= 0. || from.direction.y >= 0.
    {
        return false;
    }
    let cell = Vec2::new(origin.x, origin.z) / floor.cell - floor.low.as_vec2();
    let margin = Vec2::new(half.x, half.z) / floor.cell;
    (cell - margin).min_element() >= 0. && (cell + margin).max_element() < floor.side as f32
}

impl Flows {
    /// The textures are in another table now.
    pub fn forget_textures(&mut self) {
        for picture in self.by_component.values_mut().filter_map(|flow| flow.picture.as_mut()) {
            (picture.uses, picture.version) = (None, u32::MAX);
        }
    }

    pub fn go_on(&mut self, around: &Around<'_>, materials: &mut MaterialTable, textures: &mut TextureTable, uses: &mut UseTable, used: &mut Vec<Used>) {
        self.out.clear();
        self.lands = false;
        if self.listed.is_empty() && self.by_component.is_empty() {
            return;
        }
        self.walk = self.walk.wrapping_add(1);
        let physics = around.world.resources.get::<Physics3D>();
        // They may land where the strongest gust carries them.
        let wind = around.wind * IN_A_GUST;
        let mut budget = RAYS;
        for (component, place) in &self.listed {
            let Some(from) = around.world.component::<ParticleEmitter3D>(*component) else { continue };
            let flow = self.by_component.entry(*component).or_insert_with(|| {
                self.ids += 1;
                // Those of a world that has run for a while were thrown long ago, as after a saved game was loaded.
                let thrown = if around.cut && around.time > BACK { from.thrown() } else { 0 };
                Flow {
                    id: self.ids,
                    time: around.time,
                    born: 0.0,
                    since: if from.prewarm { f64::INFINITY } else { 0.0 },
                    age: 0.0,
                    thrown,
                    fresh: 0,
                    until: f64::MIN,
                    walk: self.walk.wrapping_sub(1),
                    ground: None,
                    picture: None,
                }
            });
            flow.count(from, around, self.walk);
            let half = shape_of(from, place);
            let mut place = *place;
            if from.follows_camera
                && let Some(camera) = around.camera
            {
                place.translation += camera;
            }
            let weather = around.roofs.filter(|floor| rain_sheet(from, place.translation.into(), half, floor));
            if weather.is_some() {
                // A prewarmed rain sheet may begin below a building's roof.
                // A fresh emitter-local downward search would see only its
                // floor, often several frames after the first drops appeared.
                self.lands = true;
                flow.ground = None;
            } else if from.collision != ParticleLands3D::Passes {
                self.lands = true;
                if let Some(physics) = physics {
                    flow.look_down(from, place.translation.into(), half, wind, physics, &mut budget);
                }
            } else {
                flow.ground = None;
            }
            flow.dress(from, materials, textures, uses, used);
            if around.time > flow.until {
                continue;
            }
            if let Some(set) = flow.picture.as_ref().and_then(|picture| picture.uses) {
                uses.see(set, TEXELS, true);
            }
            let picture = flow.picture.as_ref().and_then(|picture| materials.earth(picture.run, 0));
            let mut particles = emitter(from, flow, place, around.time, picture);
            if let Some(roofs) = weather {
                particles.outside = true;
                particles.floor = Some(roofs.clone());
            }
            self.out.push(particles);
        }
        self.listed.clear();
        self.by_component.retain(|component, flow| {
            let stays = around.world.component::<ParticleEmitter3D>(*component).is_some();
            if !stays && let Some(picture) = flow.picture.take() {
                drop_picture(picture, materials, textures, uses);
            }
            stays
        });
    }

    /// Whether the wind has a hold on any of them.
    pub fn feels_wind(&self) -> bool {
        self.out.iter().any(|emitter| emitter.wind > 0.0 && emitter.drag > 0.0)
    }

    /// Whether anything of it moves, so that the next frame looks different.
    pub fn flows(&self) -> bool {
        !self.out.is_empty()
    }
}

fn drop_picture(picture: Picture, materials: &mut MaterialTable, textures: &mut TextureTable, uses: &mut UseTable) {
    materials.release(picture.run);
    if let Some(set) = picture.uses {
        uses.release(set, textures);
    }
}

/// Half of the metres that the shape of an emitter covers in the world.
fn shape_of(from: &ParticleEmitter3D, place: &Affine3) -> Vec3 {
    if from.shape == ParticleShape3D::Point {
        return Vec3::ZERO;
    }
    let half = from.size.abs() * 0.5;
    if from.follows_camera {
        return half;
    }
    let axes = glam::Mat3::from(place.matrix3);
    axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y + axes.z_axis.abs() * half.z
}

/// The longest that one of them lives.
fn longest(from: &ParticleEmitter3D) -> f32 {
    from.lifetime.max(0.01) * (1.0 + from.lifetime_spread.clamp(0.0, 1.0))
}

impl Flow {
    /// Counts who has been born since the last frame.
    fn count(&mut self, from: &ParticleEmitter3D, around: &Around<'_>, walk: u32) {
        let gap = around.time - self.time;
        // One that was hidden in between has made none meanwhile.
        let went_on = std::mem::replace(&mut self.walk, walk) == walk.wrapping_sub(1);
        self.time = around.time;
        if gap < -BACK {
            (self.since, self.age, self.until) = (if from.prewarm { f64::INFINITY } else { 0.0 }, 0.0, f64::MIN);
        }
        let step = if went_on { gap.max(0.0) } else { 0.0 };
        let rate = f64::from(from.rate.max(0.0));
        let goes_on = from.emitting && rate > 0.0 && (from.duration <= 0.0 || self.age <= f64::from(from.duration));
        self.age += step;
        if goes_on {
            self.born += rate * step;
            self.since += step;
            self.until = around.time + f64::from(longest(from));
        } else {
            self.since = 0.0;
        }
        let new = from.thrown().saturating_sub(self.thrown);
        self.thrown = from.thrown();
        self.fresh = if around.drawn { new } else { self.fresh.saturating_add(new) };
        if new > 0 {
            self.born += f64::from(new);
            self.until = around.time + f64::from(longest(from));
        }
    }

    /// Brings what is known of the ground up to date.
    fn look_down(&mut self, from: &ParticleEmitter3D, middle: Vec3, half: Vec3, wind: Vec3, physics: &Physics3D, budget: &mut u32) {
        let life = longest(from);
        let pulled = Vec2::new(from.gravity.x, from.gravity.z).length() * 0.5 * life * life;
        // The air takes hold of them bit by bit.
        let blown = Vec2::new(wind.x, wind.z).length() * from.wind.clamp(0.0, 1.0) * life * (from.drag * life).clamp(0.0, 1.0);
        let flies = from.speed.abs() * (1.0 + from.speed_spread.clamp(0.0, 1.0)) * life / (1.0 + from.drag.max(0.0) * life);
        let reach = Vec2::new(half.x, half.z).max_element() + flies + blown + pulled + from.turbulence.max(0.0) * life * 0.5;
        let across = (reach * 2.0).clamp(CELL[0], CELL[1] * MOST_CELLS as f32);
        // Powers of two, so that a field that is turned a little finer doesn't start anew each time.
        let cell = 2.0f32.powf((across / MOST_CELLS as f32).log2().ceil()).clamp(CELL[0], CELL[1]);
        let side = ((across / cell).ceil() as u32 + 1).clamp(8, MOST_CELLS as u32).next_power_of_two();
        // What is thrown up may come down on something higher than the emitter.
        let up = from.speed.max(0.0) * (1.0 + from.speed_spread.clamp(0.0, 1.0));
        let rises = if from.gravity.y < -0.1 { (up * up / (-2.0 * from.gravity.y)).min(CLIMBS) } else { 0.0 };
        let top = middle.y + half.y + rises + 0.05;
        let layer = from.layer;
        let same = |ground: &Ground| ground.floor.cell == cell && ground.floor.side == side && ground.layer == layer;
        if !self.ground.as_ref().is_some_and(same) {
            self.ground = Some(Ground::new(cell, side as i32, top, layer));
        }
        let Some(ground) = &mut self.ground else { return };
        if (ground.top - top).abs() > CLIMBS {
            // The old heights stay until the new ones are known.
            ground.top = top;
            ground.right.fill(false);
            ground.left = ground.right.len() as u32;
        }
        ground.look_down(Vec2::new(middle.x, middle.z), physics, budget);
    }

    /// Finds the material for its picture.
    fn dress(&mut self, from: &ParticleEmitter3D, materials: &mut MaterialTable, textures: &mut TextureTable, uses: &mut UseTable, used: &mut Vec<Used>) {
        let known = self.picture.as_ref().is_some_and(|picture| {
            let same = |set| !uses.changed_since(set, textures, picture.version);
            picture.asset == from.asset && picture.version != u32::MAX && picture.uses.is_none_or(same)
        });
        if known || (from.asset.is_empty() && self.picture.is_none()) {
            return;
        }
        // The new one first, so that a texture in both stays where it is.
        let old = self.picture.take();
        if !from.asset.is_empty() {
            let material = Material3D { maps: MaterialMaps3D { base_color: from.asset.clone(), ..Default::default() }, ..Default::default() };
            let run = materials.acquire(std::iter::once(textured(&material, None, None, 1.0, textures, used)));
            self.picture = Some(Picture { asset: from.asset.clone(), run, uses: uses.acquire(used, textures), version: textures.version });
        }
        if let Some(old) = old {
            drop_picture(old, materials, textures, uses);
        }
    }
}

fn emitter(from: &ParticleEmitter3D, flow: &Flow, place: Affine3, time: f64, material: Option<u32>) -> Emitter {
    let linear = |color: crate::core::Color| -> [f32; 4] {
        let c = color.linear();
        [c.r, c.g, c.b, c.a]
    };
    Emitter {
        id: flow.id,
        place,
        time,
        born: flow.born,
        since: flow.since as f32,
        rate: from.rate,
        thrown: flow.fresh,
        maximum: from.max_particles,
        seed: from.seed,
        follows: from.follows_camera,
        local: from.space == ParticleSpace::Local,
        outside: false,
        shape: match from.shape {
            ParticleShape3D::Point => Shape::Point,
            ParticleShape3D::Box => Shape::Box,
            ParticleShape3D::Ball => Shape::Ball,
            ParticleShape3D::Disc => Shape::Disc,
        },
        size: from.size,
        direction: from.direction,
        spread: from.spread,
        speed: from.speed,
        speed_spread: from.speed_spread,
        lifetime: from.lifetime,
        lifetime_spread: from.lifetime_spread,
        pull: from.gravity,
        drag: from.drag,
        wind: from.wind,
        turbulence: from.turbulence,
        turbulence_size: from.turbulence_size,
        lands: match from.collision {
            ParticleLands3D::Passes => Lands::Passes,
            ParticleLands3D::Ends => Lands::Ends,
            ParticleLands3D::Bounces => Lands::Bounces,
            ParticleLands3D::Stays => Lands::Stays,
            ParticleLands3D::Splashes => Lands::Splashes,
        },
        bounce: from.bounce,
        floor: flow.ground.as_ref().map(|ground| ground.floor.clone()),
        look: match from.sprite {
            ParticleLook3D::Dot => Look::Dot,
            ParticleLook3D::Smoke => Look::Smoke,
            ParticleLook3D::Spark => Look::Spark,
            ParticleLook3D::Drop => Look::Drop,
        },
        material,
        // The renderer counts from the middle.
        start_size: from.start_size * 0.5,
        end_size: from.end_size * 0.5,
        size_spread: from.size_spread,
        stretch: from.stretch,
        turn: from.max_spin_speed,
        start_color: linear(from.start_color),
        end_color: linear(from.end_color),
        start_glow: from.start_emissive_strength,
        end_glow: from.end_emissive_strength,
        lit: from.lit,
        additive: from.blend_mode == ParticleBlend3D::Additive,
        fade_in: from.fade_in,
        fade_out: from.fade_out,
        softness: from.softness,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics3d::{Collider3D, ColliderShape3D};
    use crate::scene::{EntityId, Spatial, Transform3D};

    struct Scene {
        world: World,
        id: EntityId,
        flows: Flows,
        materials: MaterialTable,
        textures: TextureTable,
        uses: UseTable,
    }

    impl Scene {
        fn new(emitter: ParticleEmitter3D) -> Self {
            let mut world = World::new();
            let id = world.spawn("Emitter");
            world.set_spatial(id, Spatial::D3(Transform3D::default()));
            world.add(id, emitter);
            Self { world, id, flows: Flows::default(), materials: MaterialTable::default(), textures: TextureTable::default(), uses: UseTable::default() }
        }

        /// The emitter that the renderer gets in a frame.
        fn frame(&mut self, time: f64, place: Vec3) -> Option<Emitter> {
            self.weather(time, place, None)
        }

        fn weather(&mut self, time: f64, place: Vec3, roofs: Option<&Arc<Floor>>) -> Option<Emitter> {
            let entity = self.world.entity(self.id)?;
            let component = entity.component_infos().next()?.id;
            self.flows.listed.push((component, Affine3::from_translation(place)));
            let around = Around { world: &self.world, time, wind: Vec3::ZERO, camera: Some(Vec3::new(5.0, 2.0, 5.0)), drawn: true, cut: false, roofs };
            self.flows.go_on(&around, &mut self.materials, &mut self.textures, &mut self.uses, &mut vec![]);
            self.flows.out.first().cloned()
        }
    }

    #[test]
    fn prewarmed_weather_uses_the_roof_from_the_first_frame_only_where_covered() {
        let rain = ParticleEmitter3D {
            rate: 12000.0, prewarm: true, wind: 1.0, sprite: ParticleLook3D::Drop,
            shape: ParticleShape3D::Box, size: Vec3::new(12.0, 0.5, 12.0),
            direction: Vec3::new(2.1, -11.0, 3.7), collision: ParticleLands3D::Splashes,
            ..Default::default()
        };
        let roof = Arc::new(Floor { low: IVec2::splat(-16), cell: 1.0, side: 32, heights: vec![9.0; 32 * 32] });
        let position = Vec3::Y * 7.0;
        let mut scene = Scene::new(rain.clone());
        let first = scene.weather(0.0, position, Some(&roof)).unwrap();
        assert!(first.outside && first.since.is_infinite());
        assert!(Arc::ptr_eq(&first.floor.unwrap(), &roof));
        assert!(!scene.weather(0.1, position + Vec3::X * 20.0, Some(&roof)).unwrap().outside);
        for local in [
            ParticleEmitter3D { wind: 0.0, ..rain.clone() },
            ParticleEmitter3D { layer: 4, ..rain.clone() },
            ParticleEmitter3D { direction: Vec3::Y, ..rain },
        ] {
            let first = Scene::new(local).weather(0.0, position, Some(&roof)).unwrap();
            assert!(!first.outside && first.floor.is_none());
        }
    }

    #[test]
    fn an_emitter_counts_what_it_throws() {
        let mut scene = Scene::new(ParticleEmitter3D { rate: 10.0, burst_at_start: 3, lifetime: 1.0, lifetime_spread: 0.0, ..Default::default() });
        let first = scene.frame(4.0, Vec3::ZERO).unwrap();
        assert_eq!((first.born, first.thrown, first.since), (3.0, 3, 0.0));
        let second = scene.frame(4.5, Vec3::ZERO).unwrap();
        assert_eq!((second.born, second.thrown, second.since), (8.0, 0, 0.5));
        scene.world.get_mut::<ParticleEmitter3D>(scene.id).unwrap().burst(7);
        assert_eq!(scene.frame(4.5, Vec3::ZERO).unwrap().born, 15.0);
        // The ones in the air fly on after it has stopped, and then there is nothing left to draw.
        scene.world.get_mut::<ParticleEmitter3D>(scene.id).unwrap().emitting = false;
        assert_eq!(scene.frame(5.4, Vec3::ZERO).unwrap().born, 15.0);
        assert!(scene.frame(5.6, Vec3::ZERO).is_none());
        assert!(!scene.flows.flows());
    }

    #[test]
    fn a_warm_one_has_always_been_there_and_one_with_an_end_stops() {
        let mut scene = Scene::new(ParticleEmitter3D { prewarm: true, duration: 1.0, lifetime: 0.5, lifetime_spread: 0.0, ..Default::default() });
        assert_eq!(scene.frame(0.0, Vec3::ZERO).unwrap().since, f32::INFINITY);
        assert!(scene.frame(1.0, Vec3::ZERO).is_some());
        scene.frame(1.1, Vec3::ZERO);
        assert!(scene.frame(1.7, Vec3::ZERO).is_none());
    }

    /// Rain goes along with the camera, and the ground it knows goes along with it.
    #[test]
    fn particles_know_the_ground_below_them() {
        let rain = ParticleEmitter3D {
            shape: ParticleShape3D::Box,
            size: Vec3::new(8.0, 10.0, 8.0),
            speed: 0.0,
            lifetime: 1.0,
            collision: ParticleLands3D::Splashes,
            follows_camera: true,
            ..Default::default()
        };
        let mut scene = Scene::new(rain);
        let table = scene.world.spawn("Table");
        scene.world.set_spatial(table, Spatial::D3(Transform3D { position: Vec3::new(5.0, 1.0, 5.0), ..Default::default() }));
        scene.world.add(table, Collider3D { shape: ColliderShape3D::Box, size: Vec3::new(2.0, 0.5, 2.0), ..Default::default() });
        crate::components3d::Plants3D::find_ground(&mut scene.world);
        let mut last = None;
        for frame in 0..40 {
            last = scene.frame(f64::from(frame) / 60.0, Vec3::ZERO);
        }
        let last = last.unwrap();
        assert_eq!(Vec3::from(last.place.translation), Vec3::new(5.0, 2.0, 5.0));
        let floor = last.floor.unwrap();
        let height = |x: f32, z: f32| floor.heights[place_of((Vec2::new(x, z) / floor.cell).floor().as_ivec2(), floor.side as i32)];
        assert!((height(5.0, 5.0) - 1.25).abs() < 1e-3, "{}", height(5.0, 5.0));
        assert_eq!(height(7.5, 5.0), NO_GROUND);
    }
}
