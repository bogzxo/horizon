//! Particles that collide with one another and pile up, run off and fill whatever they are poured
//! into. C# `PhysicsFluidParticleGroup`.
//!
//! A step moves everybody to where they would end up with nothing in the way (nobody further
//! than their own size, or a particle could end up across another one, or across a tile, without
//! touching it), finds who is close to whom, puts apart what was overlapping before anything moved
//! (a little at a time, so none of it counts as speed), and then pushes the particles out of one
//! another, the bodies and the map over and over until nothing overlaps. How far everybody got is
//! how fast they are going. The map always wins: a particle that would end up inside of it, or
//! across a thin wall of it, stays where it was.

use std::collections::HashMap;

use glam::Vec2;

use crate::map_index::MapIndex;
use crate::particle::{ParticleState2D, shape_contains_point};
use crate::shape::ColliderShape;

/// The furthest a body moves a particle out of its way in a pass. The few passes of a step have to
/// stay under half a tile between them, or a fast body would plough particles through the map.
const BODY_STEP: f32 = 2.0;
/// How far apart (in diameters) two particles can be and still be worth keeping an eye on.
const CONTACT_RANGE: f32 = 1.25;
/// Close-pair partition threshold (diameter plus single-step separation slack).
const CLOSE_PAIR_RANGE: f32 = 1.15;
/// How far (in diameters) the particles of a pile keep nudging each other away.
const SPREAD_RANGE: f32 = 1.5;
/// How far they nudge at a spread of 1, in diameters a second.
const SPREAD_RATE: f32 = 80.0;
/// How much (in diameters) of an old overlap two particles are put apart by every step.
const SETTLE_RATE: f32 = 0.25;
/// Newest squeeze speed that is let through, in diameters a second.
const SQUEEZE_RATE: f32 = 80.0;
/// How long (in seconds) the speed of a particle is averaged over for `flow`.
const FLOW_TIME: f32 = 0.08;
/// Cap of the flat grid, particles spread over more cells than this go through a hash instead.
const MAX_DENSE_CELLS: i64 = 65536;
/// How far past the edge of the map a particle has to fall before it is given up on.
const LOST_MARGIN: f32 = 64.0;

/// How a step sorts its particles into cells to find who is close to whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum PairSearch {
    /// A flat grid when the particles are close enough together to fit one, the hash otherwise.
    #[default]
    Auto,
    /// A flat grid, or the hash when the particles do not fit one.
    DenseGrid,
    /// Always the hash. It finds the same pairs in the same order as the grid, so the two give
    /// the same result, which is what lets a run be checked against the other.
    Hash,
}

#[derive(Debug, Clone, Copy, Default)]
struct FluidPair {
    a: usize,
    b: usize,
    /// How far apart the pair is kept for the rest of the step.
    gap: f32,
    /// The way the pair was apart before moving, from `a` to `b`.
    normal: Vec2,
}

#[derive(Debug, Clone, Copy)]
struct SpreadPair {
    a: usize,
    b: usize,
}

/// Scratch space of a step, kept so a step does not ask for memory every time.
#[derive(Debug, Clone, Default)]
struct Scratch {
    pos: Vec<Vec2>,
    prev: Vec<Vec2>,
    origins: Vec<Vec2>,
    contacts: Vec<Vec2>,
    shoves: Vec<Vec2>,
    near_map: Vec<bool>,
    near_bodies: Vec<bool>,
    pairs: Vec<FluidPair>,
    spread_pairs: Vec<SpreadPair>,
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct FluidParticleGroup {
    particles: Vec<ParticleState2D>,
    flow: Vec<Vec2>,
    radius: f32,
    friction: f32,
    linear_drag: f32,
    gravity: Vec2,
    max_age: f32,
    max_life: f32,
    iterations: usize,
    spread: f32,
    body_push: f32,
    body_push_limit: f32,
    pair_search: PairSearch,
    used_dense_grid: bool,
    pair_count: usize,
    close_pair_count: usize,
    #[serde(skip)]
    scratch: Scratch,
}

impl FluidParticleGroup {
    pub(crate) fn capacity(&self) -> usize {
        self.particles.capacity()
    }

    pub(crate) fn restore_capacity(&mut self, capacity: usize) -> Result<(), String> {
        if self.particles.len() != self.flow.len()
            || capacity < self.particles.len() || capacity > 1_000_000
        {
            return Err("invalid physics particle group capacity".into());
        }
        self.particles.reserve_exact(capacity - self.particles.len());
        self.flow.reserve_exact(capacity - self.flow.len());
        Ok(())
    }

    pub fn new(capacity: usize) -> Self {
        Self {
            particles: Vec::with_capacity(capacity),
            flow: Vec::with_capacity(capacity),
            radius: 1.0,
            friction: 6.0,
            linear_drag: 0.0,
            gravity: Vec2::ZERO,
            max_age: 2.5,
            max_life: 0.0,
            iterations: 6,
            spread: 1.0,
            body_push: 0.3,
            body_push_limit: 120.0,
            pair_search: PairSearch::Auto,
            used_dense_grid: false,
            pair_count: 0,
            close_pair_count: 0,
            scratch: Scratch::default(),
        }
    }

    pub fn particles(&self) -> &[ParticleState2D] {
        &self.particles
    }
    pub fn len(&self) -> usize {
        self.particles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.particles.is_empty()
    }

    /// How fast every particle is going with the last few steps averaged out, in the order of
    /// [`particles`](Self::particles). This is the speed to draw them by (to stretch or blur them
    /// along the way they move). The one a particle has from one step to the next is no good for
    /// that, what is packed into a pile is forever being put a little this way and that by its
    /// neighbours, which is speed as far as the numbers go but none that anybody sees.
    pub fn flow(&self) -> &[Vec2] {
        &self.flow
    }

    pub fn set_radius(&mut self, v: f32) {
        self.radius = v.max(0.001);
    }
    pub fn set_friction(&mut self, v: f32) {
        self.friction = v;
    }
    pub fn set_linear_drag(&mut self, v: f32) {
        self.linear_drag = v;
    }
    pub fn set_gravity(&mut self, g: Vec2) {
        self.gravity = g;
    }
    pub fn set_max_age(&mut self, v: f32) {
        self.max_age = v;
    }
    /// The longest (in seconds) any particle is kept, 0 for no limit. `max_age` is what a particle
    /// fades over, and each one does so at its own rate, the slow ones take up to twice as long.
    /// This cuts them all off at the same age.
    pub fn set_max_life(&mut self, v: f32) {
        self.max_life = v;
    }
    /// How many times a step the particles are pushed apart. More of them make for a stiffer pile
    /// that sags less under its own weight, at the price of a pass over all of the particles each.
    pub fn set_iterations(&mut self, v: usize) {
        self.iterations = v.max(1);
    }
    /// How readily a pile flattens itself out. At 0 the particles heap up like sand, the higher
    /// this is the more they keep nudging each other apart until the surface is level (1 is about
    /// water).
    pub fn set_spread(&mut self, v: f32) {
        self.spread = v.max(0.0);
    }
    /// How much of the speed of a body a particle takes on when the body shoves it aside.
    pub fn set_body_push(&mut self, v: f32) {
        self.body_push = v;
    }
    /// The fastest (per second) a body can send a particle off at, however fast the body is.
    pub fn set_body_push_limit(&mut self, v: f32) {
        self.body_push_limit = v.max(0.0);
    }

    /// Picks how particles are sorted into cells. The result does not depend on it, only the
    /// time a step takes does, which is for a caller to measure on its own scene.
    pub fn set_pair_search(&mut self, search: PairSearch) {
        self.pair_search = search;
    }
    pub fn pair_search(&self) -> PairSearch {
        self.pair_search
    }

    /// Whether the last step sorted its particles into the flat grid (they were close enough
    /// together) and not the hash.
    pub fn last_step_used_dense_grid(&self) -> bool {
        self.used_dense_grid
    }
    /// How many pairs of particles the last step kept an eye on, close and spread-only together.
    pub fn last_pair_count(&self) -> usize {
        self.pair_count
    }
    /// How many of those were close enough to be pushed apart.
    pub fn last_close_pair_count(&self) -> usize {
        self.close_pair_count
    }

    pub fn clear(&mut self) {
        self.particles.clear();
        self.flow.clear();
    }

    pub fn add(&mut self, particles: &[ParticleState2D]) {
        for p in particles {
            if self.particles.len() == self.particles.capacity() && self.particles.capacity() != 0 {
                break;
            }
            self.particles.push(*p);
            // Until it has been around for a while, a particle goes as fast as it was let go
            self.flow.push(p.velocity);
        }
    }

    pub fn apply_radial(&mut self, centre: Vec2, radius: f32, impulse: f32) {
        if radius <= 0.0 {
            return;
        }
        let r2 = radius * radius;
        for p in &mut self.particles {
            let away = p.position - centre;
            let d2 = away.length_squared();
            if d2 >= r2 {
                continue;
            }
            let d = d2.sqrt();
            let dir = if d > 0.0001 { away / d } else { Vec2::Y };
            p.velocity += dir * (impulse * (1.0 - d / radius));
        }
    }

    /// Steps the group against a map given as a list of shapes. The world keeps the map sorted
    /// between steps and goes through [`step_indexed`](Self::step_indexed) instead.
    pub fn step(
        &mut self,
        statics: &[(ColliderShape, Vec2)],
        dynamics: &[(ColliderShape, Vec2, Vec2)],
        bodies_min: Vec2,
        bodies_max: Vec2,
        dt: f32,
        _world_gravity: Vec2,
    ) {
        let map = MapIndex::build(statics.to_vec());
        self.step_indexed(&map, dynamics, bodies_min, bodies_max, dt);
    }

    pub(crate) fn step_indexed(
        &mut self,
        map: &MapIndex,
        bodies: &[(ColliderShape, Vec2, Vec2)],
        bodies_min: Vec2,
        bodies_max: Vec2,
        dt: f32,
    ) {
        if dt <= 0.0 {
            return;
        }
        let live = self.remove_dead(map, dt);
        if live == 0 {
            self.pair_count = 0;
            self.close_pair_count = 0;
            return;
        }

        let radius = self.radius;
        // Nobody moves further than their own size in a step
        let diameter = (radius * 2.0).max(0.5);
        let safe_distance = diameter;
        let safe_distance_sq = safe_distance * safe_distance;
        let max_speed = safe_distance / dt;

        // Grown by how far a particle can reach in a step, so testing one against the box is just
        // testing its centre
        let bodies_min = bodies_min - Vec2::splat(radius + safe_distance);
        let bodies_max = bodies_max + Vec2::splat(radius + safe_distance);
        let has_bodies = !bodies.is_empty();

        let gravity_step = self.gravity * dt;
        let air_drag = (1.0 - self.linear_drag * dt).max(0.0);
        let slide = (1.0 - self.friction * dt).max(0.0);
        let range = diameter
            * if self.spread > 0.0 {
                SPREAD_RANGE
            } else {
                CONTACT_RANGE
            };
        let iterations = self.iterations.max(1);

        // How far a particle can end up from where it is headed, put there by its neighbours or by
        // a body (which gets to move it once every other pass)
        let map_reach = radius * 3.0
            + safe_distance
            + if has_bodies {
                BODY_STEP * iterations.div_ceil(2) as f32
            } else {
                0.0
            };

        // The nudge is measured against the size of the particles, so piles of big and of small
        // ones flatten out alike
        let spread = self.spread * SPREAD_RATE * diameter * dt;

        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.pos.clear();
        scratch.prev.clear();
        scratch.origins.clear();
        scratch.contacts.clear();
        scratch.contacts.resize(live, Vec2::ZERO);
        scratch.shoves.clear();
        scratch.shoves.resize(live, Vec2::ZERO);

        // 1. Move everyone to where they would end up if nothing was in their way
        for p in &mut self.particles[..live] {
            let velocity = (p.velocity + gravity_step) * air_drag;
            p.velocity = velocity;

            let mut movement = velocity * dt;
            let distance_sq = movement.length_squared();
            if distance_sq > safe_distance_sq {
                movement *= safe_distance / distance_sq.sqrt();
            }

            let origin = p.position;
            let predicted = origin + movement;
            p.position = predicted;
            scratch.prev.push(origin);
            scratch.origins.push(origin);
            scratch.pos.push(predicted);
        }

        // 2. Sort the particles into cells and list who is close to whom, once
        let close_threshold = diameter * CLOSE_PAIR_RANGE;
        self.used_dense_grid = find_pairs(
            &mut scratch,
            range,
            close_threshold * close_threshold,
            self.pair_search,
        );
        self.close_pair_count = scratch.pairs.len();
        self.pair_count = scratch.pairs.len() + scratch.spread_pairs.len();

        // What is near the map and the bodies, once per step
        scratch.near_map.clear();
        scratch.near_bodies.clear();
        for pos in &scratch.pos {
            scratch.near_map.push(map.is_near(*pos, map_reach));
            scratch.near_bodies.push(
                has_bodies
                    && pos.x >= bodies_min.x
                    && pos.x <= bodies_max.x
                    && pos.y >= bodies_min.y
                    && pos.y <= bodies_max.y,
            );
        }

        // 3. Whatever was overlapping before anyone moved is put apart a little at a time, and what
        // is merely close is nudged apart (the spread). Where it was is moved along with it, so
        // none of this is taken for speed. It is what keeps a deep pool from boiling, a crowded
        // spot from firing particles off and what is poured from spraying all over.
        settle(
            &mut scratch,
            diameter,
            range,
            spread,
            map_reach,
            radius,
            map,
        );

        // 4. Then push them out of each other, the map and the bodies. Getting out of one thing can
        // mean ending up in the next, so it is done over and over.
        let safe_reach = (map_reach - radius).max(0.0);
        let safe_reach_sq = safe_reach * safe_reach;
        for pass in 0..iterations {
            separate_pairs(&mut scratch, diameter, pass & 1 != 0);

            // The few that are near something solid only get out of it every other pass, which is
            // plenty as long as the last pass is one of them, nothing may be left inside the map
            if (iterations - 1 - pass) & 1 != 0 {
                continue;
            }

            let final_pass = pass == iterations - 1;
            for i in 0..live {
                if has_bodies && scratch.near_bodies[i] {
                    let (mut pos, mut prev, mut shove) =
                        (scratch.pos[i], scratch.prev[i], scratch.shoves[i]);
                    self.separate_from_bodies(&mut pos, &mut prev, &mut shove, bodies);
                    scratch.pos[i] = pos;
                    scratch.prev[i] = prev;
                    scratch.shoves[i] = shove;
                }

                if !scratch.near_map[i]
                    && final_pass
                    && (map.is_near(scratch.pos[i], radius)
                        || scratch.pos[i].distance_squared(scratch.origins[i]) > safe_reach_sq)
                {
                    scratch.near_map[i] = true;
                }

                // The map goes last as it is the one thing which never gives way
                if scratch.near_map[i] {
                    separate_from_map(
                        &mut scratch.pos[i],
                        scratch.origins[i],
                        &mut scratch.contacts[i],
                        radius,
                        map,
                    );
                }
            }
        }

        // 5. How far everyone got in the end is how fast they are going
        let flow_blend = 1.0 - (-dt / FLOW_TIME).exp();
        let inv_dt = 1.0 / dt;
        let body_limit = max_speed.min(self.body_push_limit);
        let squeeze_limit = max_speed.min(diameter * SQUEEZE_RATE);
        let friction_factor = 1.0 - slide;

        for i in 0..live {
            let position = scratch.pos[i];
            let origin = scratch.origins[i];
            let contact = scratch.contacts[i];
            let flow = &mut self.flow[i];
            let p = &mut self.particles[i];

            // The weight of a pile (or a body) can press a particle into or across a thin wall
            // harder than the map pushes back. The map always wins, rather than end up inside of it
            // or on the far side of a wall the particle stays where it was. Unless it was inside
            // already (spawned there), then it has to be let out.
            if (scratch.near_map[i] || contact != Vec2::ZERO)
                && (map.contains(position) || map.intersects_segment(origin, position))
                && !map.contains(origin)
            {
                p.position = origin;
                p.velocity = Vec2::ZERO;
                *flow -= *flow * flow_blend;
                continue;
            }

            p.position = position;
            let mut velocity = (position - scratch.prev[i]) * inv_dt;

            // Being squeezed out from between the others can be very sudden. Around a body more
            // so, everything it ploughs through is pressed into its neighbours at once, which
            // would spray the lot into the air. What is near a body comes away no faster than a
            // body could have sent it, unless it already was.
            let base_limit = if has_bodies && scratch.near_bodies[i] {
                body_limit
            } else {
                squeeze_limit
            };
            let speed_sq = velocity.length_squared();
            if speed_sq > base_limit * base_limit {
                let limit = max_speed.min(base_limit.max(p.velocity.length()));
                if speed_sq > limit * limit {
                    velocity *= limit / speed_sq.sqrt();
                }
            }

            // The shove of a body is a speed to be brought up to, not one to add to every step it
            // is leant on
            let shove = scratch.shoves[i];
            let shove_speed = shove.length();
            if shove_speed > 0.0 {
                let direction = shove / shove_speed;
                let along = velocity.dot(direction);
                if along < shove_speed {
                    velocity += direction * (shove_speed - along);
                }
            }

            // Whatever is going along the map is slowed by friction
            if contact != Vec2::ZERO {
                let tangent = velocity - contact * velocity.dot(contact);
                velocity -= tangent * friction_factor;
            }

            p.velocity = velocity;
            *flow += (velocity - *flow) * flow_blend;
        }

        self.scratch = scratch;
    }

    /// Ages every particle and takes out the ones that died or fell off the map.
    fn remove_dead(&mut self, map: &MapIndex, dt: f32) -> usize {
        let (mut lost_min, mut lost_max) = (Vec2::splat(f32::MIN), Vec2::splat(f32::MAX));
        if let Some((min, max)) = map.bounds() {
            if self.gravity.x < 0.0 {
                lost_min.x = min.x - LOST_MARGIN;
            }
            if self.gravity.x > 0.0 {
                lost_max.x = max.x + LOST_MARGIN;
            }
            if self.gravity.y < 0.0 {
                lost_min.y = min.y - LOST_MARGIN;
            }
            if self.gravity.y > 0.0 {
                lost_max.y = max.y + LOST_MARGIN;
            }
        }
        let decay = if self.max_age > 0.0 {
            dt / self.max_age
        } else {
            0.0
        };
        // How old a particle is isn't kept, but it follows from how much of its life it has used
        // up and how fast it does so. As a share of its life, one ageing at rate r has reached the
        // limit once it is down to 1 - r * limit
        let limit = if self.max_life > 0.0 && self.max_age > 0.0 {
            self.max_life / self.max_age
        } else {
            f32::MAX
        };

        let mut i = 0;
        while i < self.particles.len() {
            let p = &mut self.particles[i];
            p.life -= decay * p.rate;
            let lost = p.position.x < lost_min.x
                || p.position.x > lost_max.x
                || p.position.y < lost_min.y
                || p.position.y > lost_max.y;
            if p.life <= 0.0 || lost || 1.0 - p.life >= p.rate * limit {
                // The last one takes its place and is looked at next
                self.particles.swap_remove(i);
                self.flow.swap_remove(i);
                continue;
            }
            i += 1;
        }
        self.particles.len()
    }

    /// Gets a particle out of the bodies it is inside of. Where it was is moved along with it,
    /// being put out of the way of a body (which can cover a lot of ground in a step) is not to be
    /// taken for speed. `shove` is set to the speed the hardest pushing body sends it off at.
    fn separate_from_bodies(
        &self,
        position: &mut Vec2,
        previous: &mut Vec2,
        shove: &mut Vec2,
        bodies: &[(ColliderShape, Vec2, Vec2)],
    ) {
        for (shape, shape_pos, velocity) in bodies {
            let Some((normal, depth)) =
                shape_contains_point(shape, *shape_pos, *position, self.radius)
            else {
                continue;
            };
            // A body that covers more ground in a step than that goes through the particles more
            // than it moves them, the ones it leaves behind are let out over the next steps
            let depth = depth.min(BODY_STEP);
            *position += normal * depth;
            *previous += normal * depth;

            // Only a body coming at the particle shoves it, one that is leaving doesn't drag it
            let push = self.body_push_of(*velocity).dot(normal);
            if push * push > shove.length_squared() && push > 0.0 {
                *shove = normal * push;
            }
        }
    }

    /// How fast a body is going as far as a particle it runs into is concerned.
    fn body_push_of(&self, velocity: Vec2) -> Vec2 {
        let push = velocity * self.body_push;
        let speed_sq = push.length_squared();
        if speed_sq > self.body_push_limit * self.body_push_limit {
            push * (self.body_push_limit / speed_sq.sqrt())
        } else {
            push
        }
    }
}

/// Gives two particles in the very same spot (let go by the same emitter) a way to go apart,
/// whichever, as long as it is the same one every time.
fn any_direction(a: usize, b: usize) -> Vec2 {
    let (y, x) = (a as f32 * 12.9898 + b as f32 * 78.233).sin_cos();
    Vec2::new(x, y)
}

/// Sorts the particles of the scratch into a grid and lists the pairs that are close, the ones
/// that are merely near apart. Every cell is looked at against itself and the four cells ahead of
/// it (right, and the three of the row above in the grid), so a pair is found once. Cells are
/// visited row by row and particles in the order they have, so the same particles give the same
/// pairs in the same order. A flat grid is used while the particles fit in 65536 cells, a hash
/// after. Whether it was the flat grid is returned.
fn find_pairs(scratch: &mut Scratch, range: f32, close_sq: f32, search: PairSearch) -> bool {
    let range_sq = range * range;
    let scale = 1.0 / range;
    let count = scratch.pos.len();

    let cells: Vec<(i32, i32)> = scratch
        .pos
        .iter()
        .map(|p| ((p.x * scale).floor() as i32, (p.y * scale).floor() as i32))
        .collect();
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for &(x, y) in &cells {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = max_x as i64 - min_x as i64 + 1;
    let span_y = max_y as i64 - min_y as i64 + 1;
    let finite = scratch.pos.iter().all(|p| p.is_finite());
    let dense = finite && span_x * span_y <= MAX_DENSE_CELLS && search != PairSearch::Hash;

    // The particles in the order of their cells, and where every cell's run of them is
    let mut order: Vec<u32> = Vec::with_capacity(count);
    let mut occupied: Vec<((i32, i32), u32, u32)> = Vec::new();
    let mut dense_start: Vec<u32> = Vec::new();
    let mut hashed: HashMap<(i32, i32), (u32, u32)> = HashMap::new();
    let width = span_x as i32;
    let height = span_y as i32;

    if dense {
        let cell_count = (span_x * span_y) as usize;
        dense_start = vec![0u32; cell_count + 1];
        let cell_of = |(x, y): (i32, i32)| ((y - min_y) * width + (x - min_x)) as usize;
        for &cell in &cells {
            dense_start[cell_of(cell) + 1] += 1;
        }
        for c in 0..cell_count {
            dense_start[c + 1] += dense_start[c];
        }
        order.resize(count, 0);
        let mut fill = dense_start.clone();
        for (i, &cell) in cells.iter().enumerate() {
            let slot = &mut fill[cell_of(cell)];
            order[*slot as usize] = i as u32;
            *slot += 1;
        }
        for c in 0..cell_count {
            if dense_start[c] < dense_start[c + 1] {
                let (cx, cy) = ((c as i32) % width + min_x, (c as i32) / width + min_y);
                occupied.push(((cx, cy), dense_start[c], dense_start[c + 1]));
            }
        }
    } else {
        order.extend(0..count as u32);
        order.sort_by_key(|&i| {
            let (x, y) = cells[i as usize];
            (y, x, i)
        });
        let mut start = 0;
        while start < count {
            let cell = cells[order[start] as usize];
            let mut end = start + 1;
            while end < count && cells[order[end] as usize] == cell {
                end += 1;
            }
            occupied.push((cell, start as u32, end as u32));
            hashed.insert(cell, (start as u32, end as u32));
            start = end;
        }
    }

    let find = |(x, y): (i32, i32)| -> Option<(u32, u32)> {
        if dense {
            let (gx, gy) = (x as i64 - min_x as i64, y as i64 - min_y as i64);
            if gx < 0 || gy < 0 || gx >= width as i64 || gy >= height as i64 {
                return None;
            }
            let c = (gy * width as i64 + gx) as usize;
            let (s, e) = (dense_start[c], dense_start[c + 1]);
            (s < e).then_some((s, e))
        } else {
            hashed.get(&(x, y)).copied()
        }
    };

    scratch.pairs.clear();
    scratch.spread_pairs.clear();
    let pos = &scratch.pos;
    let emit = |a: usize, b: usize, pairs: &mut Vec<FluidPair>, spreads: &mut Vec<SpreadPair>| {
        let distance_sq = (pos[b] - pos[a]).length_squared();
        if distance_sq >= range_sq {
            return;
        }
        if distance_sq < close_sq {
            pairs.push(FluidPair {
                a,
                b,
                ..FluidPair::default()
            });
        } else {
            spreads.push(SpreadPair { a, b });
        }
    };
    for &((cx, cy), start, end) in &occupied {
        for ia in start..end {
            let a = order[ia as usize] as usize;
            for ib in ia + 1..end {
                emit(
                    a,
                    order[ib as usize] as usize,
                    &mut scratch.pairs,
                    &mut scratch.spread_pairs,
                );
            }
        }
        for (dx, dy) in [(1, 0), (-1, 1), (0, 1), (1, 1)] {
            let Some((s, e)) = find((cx + dx, cy + dy)) else {
                continue;
            };
            for ia in start..end {
                let a = order[ia as usize] as usize;
                for ib in s..e {
                    emit(
                        a,
                        order[ib as usize] as usize,
                        &mut scratch.pairs,
                        &mut scratch.spread_pairs,
                    );
                }
            }
        }
    }
    dense
}

/// Undoes some of the overlaps there were before this step moved anything, without anyone gaining
/// speed from it, and works out for every pair how far apart the two are to be kept for the rest
/// of the step: their full size if they were clear of each other, or only as far as they got here.
/// That way pushing them apart further is never left to the passes, where it would be taken for
/// speed. Which way each pair is to be pushed apart is settled here too, the way they were apart
/// before moving, as after it one may sit right on top of the other.
fn settle(
    scratch: &mut Scratch,
    diameter: f32,
    range: f32,
    spread: f32,
    map_reach: f32,
    radius: f32,
    map: &MapIndex,
) {
    let most = diameter * SETTLE_RATE;
    let inverse_range = 1.0 / range;

    // Only `prev` is moved in the pair loops, what it has moved by is applied to `pos` once below
    let nudge = |prev: &mut [Vec2], a: usize, b: usize| -> (f32, f32, Vec2) {
        let away = prev[b] - prev[a];
        let distance_sq = away.length_squared();
        let (distance, direction) = if distance_sq > 1e-8 {
            let distance = distance_sq.sqrt();
            (distance, away / distance)
        } else {
            (0.0, any_direction(a, b))
        };
        // In a slope there are more neighbours on the uphill side, so the nudges add up to one
        // going downhill. Being pressed into each other (at the bottom of a deep pile) doesn't
        // make the nudge any harder.
        let closeness = (1.0 - distance.max(diameter) * inverse_range).max(0.0);
        let amount =
            ((diameter - distance).max(0.0) * 0.5).min(most) + spread * closeness * closeness;
        if amount > 0.0 {
            prev[a] -= direction * amount;
            prev[b] += direction * amount;
        }
        (distance, amount, direction)
    };

    for i in 0..scratch.pairs.len() {
        let FluidPair { a, b, .. } = scratch.pairs[i];
        let (distance, amount, direction) = nudge(&mut scratch.prev, a, b);
        // However far they are apart after this is as far as the passes have to keep them
        scratch.pairs[i].gap = (distance + amount * 2.0).min(diameter);
        scratch.pairs[i].normal = direction;
    }
    for i in 0..scratch.spread_pairs.len() {
        let SpreadPair { a, b } = scratch.spread_pairs[i];
        nudge(&mut scratch.prev, a, b);
    }

    for i in 0..scratch.pos.len() {
        scratch.pos[i] += scratch.prev[i] - scratch.origins[i];
    }

    // Which must not end with anyone inside of the map or pushed across a thin wall
    for i in 0..scratch.pos.len() {
        if !scratch.near_map[i] {
            scratch.near_map[i] =
                map.is_near(scratch.prev[i], map_reach) || map.is_near(scratch.pos[i], map_reach);
            if !scratch.near_map[i] {
                continue;
            }
        }
        let origin = scratch.origins[i];
        let before = scratch.prev[i];
        let mut prev = before;
        let mut contact = Vec2::ZERO;
        separate_from_map(&mut prev, origin, &mut contact, radius, map);

        // Getting out of one tile can end inside of the one next to it (in a corner) or across a
        // thin wall. The map always wins, rather than that, the particle isn't put anywhere at all
        // this time
        if (map.contains(prev) || map.intersects_segment(origin, prev)) && !map.contains(origin) {
            prev = origin;
        }
        scratch.prev[i] = prev;
        scratch.pos[i] += prev - before;
    }
}

/// Pushes every two particles that are closer than they are to be kept apart, each going half of
/// the way. Sweeps forward and in reverse in turn, so pairs listed in the order of space introduce
/// no lean to a side.
fn separate_pairs(scratch: &mut Scratch, diameter: f32, reverse: bool) {
    let diameter_sq = diameter * diameter;
    let Scratch { pairs, pos, .. } = scratch;
    let mut apply = |pair: &FluidPair| {
        let away = pos[pair.b] - pos[pair.a];
        if away.length_squared() >= diameter_sq {
            return;
        }
        // How far apart they are is measured along the way they were apart to begin with, one
        // that has ended up on top of (or just past) the other is then still put back on the side
        // it came from
        let amount = (pair.gap - away.dot(pair.normal)) * 0.5;
        if amount <= 0.0 {
            return;
        }
        pos[pair.a] -= pair.normal * amount;
        pos[pair.b] += pair.normal * amount;
    };
    if reverse {
        pairs.iter().rev().for_each(&mut apply);
    } else {
        pairs.iter().for_each(&mut apply);
    }
}

/// Gets a particle out of the map. `contact` is set to the way the map pushed, if it did.
fn separate_from_map(
    position: &mut Vec2,
    reference: Vec2,
    contact: &mut Vec2,
    radius: f32,
    map: &MapIndex,
) {
    // If neighbours pushed the particle past the midpoint (or all the way across) a thin wall,
    // put it back at the face it came in by along the line from where it started, rather than
    // letting it be ejected out of the far side. A particle that has barely moved (a resting one)
    // cannot have gone through anything, it is spared the sweep.
    let threshold = radius * 0.5;
    if position.distance_squared(reference) >= threshold * threshold {
        for _ in 0..2 {
            let Some((t, normal)) = map.segment_hit(reference, *position) else {
                break;
            };
            let hit_point = reference + (*position - reference) * t;
            let signed_distance = (*position - hit_point).dot(normal);
            if signed_distance < radius {
                *position += normal * (radius - signed_distance);
            }
            *contact = normal;
        }
    }
    map.separate_circle(position, radius, contact);
}
