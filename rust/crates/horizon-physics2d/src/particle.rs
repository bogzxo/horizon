use glam::Vec2;

use crate::map_index::MapIndex;
use crate::shape::ColliderShape;

pub use crate::fluid::{FluidParticleGroup, PairSearch};

#[derive(Debug, Clone, Copy, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleState2D {
    pub position: Vec2,
    pub velocity: Vec2,
    /// Remaining life in [0, 1] like C#.
    pub life: f32,
    /// Age rate multiplier.
    pub rate: f32,
}

impl ParticleState2D {
    pub fn new(position: Vec2, velocity: Vec2) -> Self {
        Self {
            position,
            velocity,
            life: 1.0,
            rate: 1.0,
        }
    }
}

impl From<horizon_particles::ParticleState> for ParticleState2D {
    fn from(value: horizon_particles::ParticleState) -> Self {
        Self {
            position: value.position,
            velocity: value.velocity,
            life: value.life,
            rate: value.rate,
        }
    }
}
impl From<ParticleState2D> for horizon_particles::ParticleState {
    fn from(value: ParticleState2D) -> Self {
        Self {
            position: value.position,
            velocity: value.velocity,
            life: value.life,
            rate: value.rate,
        }
    }
}

pub(crate) fn shape_contains_point(
    shape: &ColliderShape,
    shape_pos: Vec2,
    point: Vec2,
    radius: f32,
) -> Option<(Vec2, f32)> {
    // returns (normal, depth)
    match shape {
        ColliderShape::Rectangle { min, max } => {
            let min = *min + shape_pos;
            let max = *max + shape_pos;
            if point.x + radius < min.x
                || point.x - radius > max.x
                || point.y + radius < min.y
                || point.y - radius > max.y
            {
                return None;
            }
            let closest = point.clamp(min, max);
            let offset = point - closest;
            let dist_sq = offset.length_squared();
            if dist_sq > radius * radius {
                return None;
            }
            if dist_sq > 1e-8 {
                let dist = dist_sq.sqrt();
                return Some((offset / dist, radius - dist));
            }
            // inside rect
            let left = point.x - min.x;
            let right = max.x - point.x;
            let down = point.y - min.y;
            let up = max.y - point.y;
            let nearest = left.min(right).min(down).min(up);
            let n = if nearest == up {
                Vec2::Y
            } else if nearest == down {
                -Vec2::Y
            } else if nearest == left {
                -Vec2::X
            } else {
                Vec2::X
            };
            Some((n, nearest + radius))
        }
        ColliderShape::Circle { center, radius: cr } => {
            let c = shape_pos + *center;
            let away = point - c;
            let d2 = away.length_squared();
            let reach = radius + *cr;
            if d2 >= reach * reach {
                return None;
            }
            let d = d2.sqrt();
            if d > 1e-6 {
                Some((away / d, reach - d))
            } else {
                Some((Vec2::Y, reach))
            }
        }
        ColliderShape::Outline { points } => {
            let count = points.len() & !1;
            if count == 0 {
                return None;
            }
            // AABB reject
            let mut min = Vec2::splat(f32::MAX);
            let mut max = Vec2::splat(f32::MIN);
            for p in &points[..count] {
                min = min.min(*p);
                max = max.max(*p);
            }
            min += shape_pos;
            max += shape_pos;
            if point.x + radius < min.x
                || point.x - radius > max.x
                || point.y + radius < min.y
                || point.y - radius > max.y
            {
                return None;
            }
            let local = point - shape_pos;
            let mut inside = false;
            let mut nearest = local;
            let mut best = f32::MAX;
            let mut i = 0;
            while i + 1 < count {
                let a = points[i];
                let b = points[i + 1];
                if (a.y > local.y) != (b.y > local.y)
                    && local.x < a.x + (local.y - a.y) / (b.y - a.y) * (b.x - a.x)
                {
                    inside = !inside;
                }
                let along = b - a;
                let len2 = along.length_squared();
                let t = if len2 > 0.0 {
                    ((local - a).dot(along) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let closest = a + along * t;
                let d2 = local.distance_squared(closest);
                if d2 < best {
                    best = d2;
                    nearest = closest;
                }
                i += 2;
            }
            if !inside && best >= radius * radius {
                return None;
            }
            let gap = best.sqrt();
            let towards = shape_pos + nearest - point;
            let n = if gap > 1e-4 {
                if inside {
                    towards / gap
                } else {
                    -towards / gap
                }
            } else {
                Vec2::Y
            };
            let depth = if inside { gap + radius } else { radius - gap };
            Some((n, depth))
        }
        ColliderShape::Polygon {
            vertices, normals, ..
        } => {
            let c = point;
            // containment test
            let mut inside = true;
            for i in 0..vertices.len() {
                if (c - (vertices[i] + shape_pos)).dot(normals[i]) > 1e-5 {
                    inside = false;
                    break;
                }
            }
            if inside {
                let mut best_d = f32::MIN;
                let mut best_n = Vec2::Y;
                for i in 0..vertices.len() {
                    let d = (c - (vertices[i] + shape_pos)).dot(normals[i]);
                    if d > best_d {
                        best_d = d;
                        best_n = normals[i];
                    }
                }
                return Some((best_n, radius - best_d));
            }
            let mut best2 = f32::MAX;
            let mut nearest = c;
            for i in 0..vertices.len() {
                let a = vertices[i] + shape_pos;
                let b = vertices[(i + 1) % vertices.len()] + shape_pos;
                let ab = b - a;
                let len2 = ab.length_squared();
                let t = if len2 > 0.0 {
                    ((c - a).dot(ab) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cl = a + ab * t;
                let d2 = c.distance_squared(cl);
                if d2 < best2 {
                    best2 = d2;
                    nearest = cl;
                }
            }
            if best2 > radius * radius {
                return None;
            }
            let gap = best2.sqrt();
            let n = if gap > 1e-6 {
                (c - nearest) / gap
            } else {
                Vec2::Y
            };
            Some((n, radius - gap))
        }
        ColliderShape::Capsule { a, b, radius: cr } => {
            let a = *a + shape_pos;
            let b = *b + shape_pos;
            let ab = b - a;
            let len2 = ab.length_squared();
            let t = if len2 > 0.0 {
                ((point - a).dot(ab) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let closest = a + ab * t;
            let away = point - closest;
            let d2 = away.length_squared();
            let reach = radius + *cr;
            if d2 >= reach * reach {
                return None;
            }
            let d = d2.sqrt();
            if d > 1e-6 {
                Some((away / d, reach - d))
            } else {
                Some((Vec2::Y, reach))
            }
        }
        ColliderShape::Edge {
            vertices,
            closed,
            half_thickness,
        } => {
            if vertices.is_empty() {
                return None;
            }
            let reach = radius + *half_thickness;
            if vertices.len() == 1 {
                let c = shape_pos + vertices[0];
                let away = point - c;
                let d2 = away.length_squared();
                if d2 >= reach * reach {
                    return None;
                }
                let d = d2.sqrt();
                let n = if d > 1e-6 { away / d } else { Vec2::Y };
                return Some((n, reach - d));
            }
            let mut best2 = f32::MAX;
            let mut nearest = point;
            let seg_count = if *closed {
                vertices.len()
            } else {
                vertices.len() - 1
            };
            for i in 0..seg_count {
                let a = vertices[i] + shape_pos;
                let b = vertices[(i + 1) % vertices.len()] + shape_pos;
                let ab = b - a;
                let len2 = ab.length_squared();
                let t = if len2 > 0.0 {
                    ((point - a).dot(ab) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cl = a + ab * t;
                let d2 = point.distance_squared(cl);
                if d2 < best2 {
                    best2 = d2;
                    nearest = cl;
                }
            }
            if best2 >= reach * reach {
                return None;
            }
            let d = best2.sqrt();
            let n = if d > 1e-6 {
                (point - nearest) / d
            } else {
                Vec2::Y
            };
            Some((n, reach - d))
        }
    }
}

pub(crate) fn shape_world_aabb(shape: &ColliderShape, shape_pos: Vec2) -> (Vec2, Vec2) {
    shape
        .local_bounds()
        .map(|(min, max)| (shape_pos + min, shape_pos + max))
        .unwrap_or((shape_pos, shape_pos))
}

#[allow(clippy::too_many_arguments)]
fn resolve_particle_substep(
    p: &mut ParticleState2D,
    sub_dt: f32,
    radius: f32,
    restitution: f32,
    rest_speed: f32,
    slide: f32,
    body_push: f32,
    body_push_limit: f32,
    gravity: Vec2,
    near_bodies: bool,
    map: &MapIndex,
    dynamics: &[(ColliderShape, Vec2, Vec2)],
    dynamic_bounds: &[(Vec2, Vec2)],
) -> (bool, bool, bool) {
    let before = p.position;
    p.position += p.velocity * sub_dt;
    let mut touched_any = false;
    let mut supported = false;
    let mut shoved = false;
    let body_push_limit_sq = body_push_limit * body_push_limit;

    for _pass in 0..2 {
        let mut touched = false;
        let reach = Vec2::splat(radius);
        map.for_each_near(p.position - reach, p.position + reach, |idx| {
            let (shape, spos) = &map.shapes()[idx];
            if let Some((normal, depth)) = shape_contains_point(shape, *spos, p.position, radius) {
                p.position += normal * depth;
                let into = p.velocity.dot(normal);
                if into < 0.0 {
                    let bounce = if -into > rest_speed { restitution } else { 0.0 };
                    let mut v = p.velocity - normal * (into * (1.0 + bounce));
                    let along = v.dot(normal);
                    let tangent = v - normal * along;
                    v -= tangent * (1.0 - slide);
                    p.velocity = v;
                }
                touched = true;
                if normal.dot(gravity) < 0.0 {
                    supported = true;
                }
            }
        });
        if near_bodies {
            let px = p.position.x;
            let py = p.position.y;
            for (idx, (shape, spos, svel)) in dynamics.iter().enumerate() {
                let (bmin, bmax) = dynamic_bounds[idx];
                if px + radius < bmin.x
                    || px - radius > bmax.x
                    || py + radius < bmin.y
                    || py - radius > bmax.y
                {
                    continue;
                }
                if let Some((normal, depth)) =
                    shape_contains_point(shape, *spos, p.position, radius)
                {
                    p.position += normal * depth;
                    let mut surface_vel = *svel * body_push;
                    let sv2 = surface_vel.length_squared();
                    if sv2 > body_push_limit_sq && sv2 > 1e-10 {
                        surface_vel = surface_vel / sv2.sqrt() * body_push_limit;
                    }
                    let mut v = p.velocity - surface_vel;
                    let into = v.dot(normal);
                    if into < 0.0 {
                        v -= normal * into;
                        let along = v.dot(normal);
                        let tangent = v - normal * along;
                        v -= tangent * (1.0 - slide);
                        p.velocity = v + surface_vel;
                    }
                    touched = true;
                    shoved = true;
                }
            }
        }
        if !touched {
            break;
        }
        touched_any = true;
    }

    if touched_any {
        if map.contains(p.position) {
            if !map.contains(before) {
                p.position = before;
                p.velocity = Vec2::ZERO;
                return (supported, shoved, true);
            }
        }
    }
    (supported, shoved, false)
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleGroup {
    particles: Vec<ParticleState2D>,
    asleep: Vec<bool>,
    radius: f32,
    mass: f32,
    restitution: f32,
    friction: f32,
    linear_drag: f32,
    body_push: f32,
    body_push_limit: f32,
    gravity: Vec2,
    max_age: f32,
}

impl ParticleGroup {
    pub(crate) fn restore_capacity(&mut self, capacity: usize) -> Result<(), String> {
        if self.particles.len() != self.asleep.len()
            || capacity < self.particles.len() || capacity > 1_000_000
        {
            return Err("invalid physics particle group capacity".into());
        }
        self.particles.reserve_exact(capacity - self.particles.len());
        self.asleep.reserve_exact(capacity - self.asleep.len());
        Ok(())
    }

    pub fn new(capacity: usize) -> Self {
        Self {
            particles: Vec::with_capacity(capacity),
            asleep: Vec::with_capacity(capacity),
            radius: 1.0,
            mass: 1.0,
            restitution: 0.3,
            friction: 6.0,
            linear_drag: 0.0,
            body_push: 0.3,
            body_push_limit: 120.0,
            gravity: Vec2::ZERO,
            max_age: 2.5,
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
    pub fn capacity(&self) -> usize {
        self.particles.capacity()
    }
    pub fn set_capacity(&mut self, cap: usize) {
        self.particles
            .reserve(cap.saturating_sub(self.particles.len()));
        self.particles.truncate(cap);
        self.asleep.truncate(cap);
    }
    pub fn set_radius(&mut self, v: f32) {
        self.radius = v.max(0.001);
    }
    pub fn set_mass(&mut self, v: f32) {
        self.mass = v.max(0.001);
    }
    pub fn set_restitution(&mut self, v: f32) {
        self.restitution = v;
    }
    pub fn set_friction(&mut self, v: f32) {
        self.friction = v;
    }
    pub fn set_linear_drag(&mut self, v: f32) {
        self.linear_drag = v;
    }
    pub fn set_gravity(&mut self, g: Vec2) {
        if g != self.gravity {
            self.gravity = g;
            for a in &mut self.asleep {
                *a = false;
            }
        }
    }
    pub fn set_max_age(&mut self, v: f32) {
        self.max_age = v;
    }
    pub fn clear(&mut self) {
        self.particles.clear();
        self.asleep.clear();
    }

    pub fn add(&mut self, particles: &[ParticleState2D]) {
        for p in particles {
            if self.particles.len() == self.particles.capacity() && self.particles.capacity() != 0 {
                break;
            }
            // if capacity was 0 treat as unlimited? match C# where Capacity set.
            self.particles.push(*p);
            self.asleep.push(false);
        }
    }

    pub fn apply_radial(&mut self, centre: Vec2, radius: f32, impulse: f32) {
        if self.mass <= 0.0 || radius <= 0.0 {
            return;
        }
        let r2 = radius * radius;
        for (i, p) in self.particles.iter_mut().enumerate() {
            let away = p.position - centre;
            let d2 = away.length_squared();
            if d2 >= r2 {
                continue;
            }
            let d = d2.sqrt();
            let dir = if d > 0.0001 { away / d } else { Vec2::Y };
            p.velocity += dir * (impulse * (1.0 - d / radius) / self.mass);
            self.asleep[i] = false;
        }
    }

    /// Steps the group against a map given as a list of shapes. The world keeps the map sorted
    /// between steps and goes through `step_indexed` instead.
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
        dynamics: &[(ColliderShape, Vec2, Vec2)],
        bodies_min: Vec2,
        bodies_max: Vec2,
        dt: f32,
    ) {
        if dt <= 0.0 {
            return;
        }
        let rest_speed = 45.0f32;
        let decay = if self.max_age > 0.0 {
            dt / self.max_age
        } else {
            0.0
        };
        let gravity_step = self.gravity * dt;
        let air_drag = (1.0 - self.linear_drag * dt).max(0.0);
        let slide = (1.0 - self.friction * dt).max(0.0);
        let safe = self.radius.max(4.0);
        let lost_margin = 64.0;
        // the box a particle has to stay in, the map's own grown by the margin along gravity
        let map_bounds = map.bounds();
        let (min, max) = map_bounds.unwrap_or((Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)));
        let has = map_bounds.is_some();
        let mut dynamic_bounds = Vec::with_capacity(dynamics.len());
        for (shape, pos, _) in dynamics {
            dynamic_bounds.push(shape_world_aabb(shape, *pos));
        }
        let (lost_min, lost_max) = if !has {
            (Vec2::splat(f32::MIN), Vec2::splat(f32::MAX))
        } else {
            let mut lmin = Vec2::splat(f32::MIN);
            let mut lmax = Vec2::splat(f32::MAX);
            if self.gravity.x < 0.0 {
                lmin.x = min.x - lost_margin;
            }
            if self.gravity.x > 0.0 {
                lmax.x = max.x + lost_margin;
            }
            if self.gravity.y < 0.0 {
                lmin.y = min.y - lost_margin;
            }
            if self.gravity.y > 0.0 {
                lmax.y = max.y + lost_margin;
            }
            (lmin, lmax)
        };
        let bmin = bodies_min - Vec2::splat(self.radius);
        let bmax = bodies_max + Vec2::splat(self.radius);
        let mut i = 0;
        while i < self.particles.len() {
            let mut p = self.particles[i];
            p.life -= decay * p.rate;
            let lost = p.position.x < lost_min.x
                || p.position.x > lost_max.x
                || p.position.y < lost_min.y
                || p.position.y > lost_max.y;
            if p.life <= 0.0 || lost {
                let _last = self.particles.len() - 1;
                self.particles.swap_remove(i);
                self.asleep.swap_remove(i);
                continue;
            }
            let near_bodies = p.position.x >= bmin.x
                && p.position.x <= bmax.x
                && p.position.y >= bmin.y
                && p.position.y <= bmax.y;
            if self.asleep[i] {
                // wake only if a body overlaps
                let mut touching = false;
                if near_bodies {
                    for (shape, spos, _) in dynamics {
                        if shape_contains_point(shape, *spos, p.position, self.radius).is_some() {
                            touching = true;
                            break;
                        }
                    }
                }
                if !touching {
                    self.particles[i] = p;
                    i += 1;
                    continue;
                }
                self.asleep[i] = false;
            }

            p.velocity = (p.velocity + gravity_step) * air_drag;
            let dist2 = p.velocity.length_squared() * dt * dt;
            let substeps = if dist2 > safe * safe {
                ((dist2.sqrt() / safe).ceil() as i32).clamp(1, 4)
            } else {
                1
            };
            let sub_dt = dt / substeps as f32;
            let mut supported = false;
            let mut shoved = false;
            for _ in 0..substeps {
                let (s, sh, reverted) = resolve_particle_substep(
                    &mut p,
                    sub_dt,
                    self.radius,
                    self.restitution,
                    rest_speed,
                    slide,
                    self.body_push,
                    self.body_push_limit,
                    self.gravity,
                    near_bodies,
                    map,
                    dynamics,
                    &dynamic_bounds,
                );
                supported |= s;
                shoved |= sh;
                if reverted {
                    break;
                }
            }
            self.asleep[i] = supported && !shoved && p.velocity.length_squared() < 3.0 * 3.0;
            self.particles[i] = p;
            i += 1;
        }
    }
}

/// Snapshot feed for particle simulation (C# `PhysicsParticleFeed` role).
#[derive(Debug, Clone, Default)]
pub struct PhysicsParticleFeed2D {
    static_map: MapIndex,
    dynamic_shapes: Vec<(ColliderShape, Vec2, Vec2)>,
    impulses: Vec<(Vec2, f32, f32)>, // centre, radius, impulse
    static_version: u64,
    static_bounds: Option<(Vec2, Vec2)>,
    dynamic_bounds: (Vec2, Vec2),
}

impl PhysicsParticleFeed2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.static_map = MapIndex::default();
        self.dynamic_shapes.clear();
        self.impulses.clear();
        self.static_version = self.static_version.wrapping_add(1);
        self.static_bounds = None;
        self.dynamic_bounds = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    }

    pub fn static_version(&self) -> u64 {
        self.static_version
    }

    pub fn set_static_version(&mut self, version: u64) {
        self.static_version = version;
    }

    pub fn static_bounds(&self) -> Option<(Vec2, Vec2)> {
        self.static_bounds
    }

    pub fn dynamic_bounds(&self) -> (Vec2, Vec2) {
        self.dynamic_bounds
    }

    pub fn publish_static_shapes(
        &mut self,
        shapes: impl IntoIterator<Item = (ColliderShape, Vec2)>,
    ) {
        self.static_map = MapIndex::build(shapes.into_iter().collect());
        self.static_version = self.static_version.wrapping_add(1);
        self.recompute_static_bounds();
    }

    pub(crate) fn publish_static_snapshot(
        &mut self,
        version: u64,
        shapes: &[(ColliderShape, Vec2)],
    ) {
        if self.static_version == version && (!self.static_map.is_empty() || shapes.is_empty()) {
            return;
        }
        self.static_map = MapIndex::build(shapes.to_vec());
        self.static_version = version;
        self.recompute_static_bounds();
    }

    pub fn publish_dynamic_shapes(
        &mut self,
        shapes: impl IntoIterator<Item = (ColliderShape, Vec2, Vec2)>,
    ) {
        self.dynamic_shapes.clear();
        self.dynamic_shapes.extend(shapes);
        self.recompute_dynamic_bounds();
    }

    pub fn add_impulse(&mut self, centre: Vec2, radius: f32, impulse: f32) {
        if radius > 0.0 && impulse != 0.0 {
            self.impulses.push((centre, radius, impulse));
        }
    }

    pub fn drain_impulses(&mut self) -> impl Iterator<Item = (Vec2, f32, f32)> + '_ {
        self.impulses.drain(..)
    }

    pub fn static_shapes(&self) -> &[(ColliderShape, Vec2)] {
        self.static_map.shapes()
    }
    pub fn dynamic_shapes(&self) -> &[(ColliderShape, Vec2, Vec2)] {
        &self.dynamic_shapes
    }

    /// Exports world-space AABB colliders for `horizon_particles::CpuParticleSimulator`.
    pub fn export_box_colliders(&self) -> Vec<horizon_particles::BoxCollider> {
        let mut out =
            Vec::with_capacity(self.static_map.shapes().len() + self.dynamic_shapes.len());
        for (shape, pos) in self.static_map.shapes() {
            let (min, max) = shape_world_aabb(shape, *pos);
            out.push(horizon_particles::BoxCollider::new(min, max));
        }
        for (shape, pos, _) in &self.dynamic_shapes {
            let (min, max) = shape_world_aabb(shape, *pos);
            out.push(horizon_particles::BoxCollider::new(min, max));
        }
        out
    }

    /// Updates a `CpuParticleSimulator`'s static colliders from this feed snapshot.
    pub fn sync_cpu_simulator(&self, sim: &mut horizon_particles::CpuParticleSimulator) {
        sim.set_colliders(self.export_box_colliders());
    }

    fn recompute_static_bounds(&mut self) {
        self.static_bounds = self.static_map.bounds();
    }

    fn recompute_dynamic_bounds(&mut self) {
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for (shape, pos, _) in &self.dynamic_shapes {
            let (smin, smax) = shape_world_aabb(shape, *pos);
            min = min.min(smin);
            max = max.max(smax);
        }
        self.dynamic_bounds = (min, max);
    }
}

/// CPU fallback for C# `PhysicsParticleSimulator2D` with collision against a feed.
/// Can emit horizon-particles instances for Canvas drawing.
#[derive(Debug, Clone)]
pub struct PhysicsParticleSimulator2D {
    particles: Vec<ParticleState2D>,
    radius: f32,
    mass: f32,
    restitution: f32,
    friction: f32,
    linear_drag: f32,
    gravity: Vec2,
    max_age: f32,
}

impl PhysicsParticleSimulator2D {
    pub fn new(capacity: usize) -> Self {
        Self {
            particles: Vec::with_capacity(capacity),
            radius: 1.0,
            mass: 1.0,
            restitution: 0.3,
            friction: 6.0,
            linear_drag: 0.0,
            gravity: Vec2::ZERO,
            max_age: 2.5,
        }
    }

    pub fn particles(&self) -> &[ParticleState2D] {
        &self.particles
    }
    pub fn instances(&self) -> Vec<horizon_particles::ParticleInstance> {
        let mut out = Vec::with_capacity(self.particles.len());
        self.fill_instances(&mut out);
        out
    }

    pub fn fill_instances(&self, out: &mut Vec<horizon_particles::ParticleInstance>) {
        out.clear();
        out.reserve(self.particles.len());
        for p in &self.particles {
            out.push(horizon_particles::ParticleInstance::from_state((*p).into()));
        }
    }
    pub fn set_radius(&mut self, v: f32) {
        self.radius = v.max(0.001);
    }
    pub fn set_mass(&mut self, v: f32) {
        self.mass = v.max(0.001);
    }
    pub fn set_restitution(&mut self, v: f32) {
        self.restitution = v;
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
        self.max_age = v.max(0.001);
    }
    pub fn clear(&mut self) {
        self.particles.clear();
    }

    pub fn spawn(&mut self, particles: &[ParticleState2D]) {
        self.particles.extend_from_slice(particles);
    }

    /// Tick simulation against feed shapes/impulses. CPU, deterministic, no GPU.
    pub fn tick(&mut self, dt: f32, feed: &mut PhysicsParticleFeed2D) {
        if dt <= 0.0 {
            return;
        }
        for (centre, radius, impulse) in feed.drain_impulses() {
            self.apply_radial(centre, radius, impulse);
        }
        let decay = dt / self.max_age;
        let gravity_step = self.gravity * dt;
        let air_drag = (1.0 - self.linear_drag * dt).max(0.0);
        let slide = (1.0 - self.friction * dt).max(0.0);
        let safe = self.radius.max(4.0);
        let map = &feed.static_map;
        let dynamics = &feed.dynamic_shapes;
        let dynamic_bounds: Vec<(Vec2, Vec2)> = dynamics
            .iter()
            .map(|(shape, pos, _)| shape_world_aabb(shape, *pos))
            .collect();
        let (bmin, bmax) = (
            feed.dynamic_bounds.0 - Vec2::splat(self.radius),
            feed.dynamic_bounds.1 + Vec2::splat(self.radius),
        );
        let has_dynamics = !dynamics.is_empty();

        let mut i = 0;
        while i < self.particles.len() {
            let mut p = self.particles[i];
            p.life -= decay * p.rate;
            if p.life <= 0.0 {
                self.particles.swap_remove(i);
                continue;
            }
            p.velocity = (p.velocity + gravity_step) * air_drag;
            let dist2 = p.velocity.length_squared() * dt * dt;
            let substeps = if dist2 > safe * safe {
                ((dist2.sqrt() / safe).ceil() as i32).clamp(1, 4)
            } else {
                1
            };
            let sub_dt = dt / substeps as f32;
            let near_bodies = has_dynamics
                && p.position.x >= bmin.x
                && p.position.x <= bmax.x
                && p.position.y >= bmin.y
                && p.position.y <= bmax.y;
            for _ in 0..substeps {
                let (_, _, reverted) = resolve_particle_substep(
                    &mut p,
                    sub_dt,
                    self.radius,
                    self.restitution,
                    45.0,
                    slide,
                    0.3,
                    120.0,
                    self.gravity,
                    near_bodies,
                    map,
                    dynamics,
                    &dynamic_bounds,
                );
                if reverted {
                    break;
                }
            }
            self.particles[i] = p;
            i += 1;
        }
    }

    fn apply_radial(&mut self, centre: Vec2, radius: f32, impulse: f32) {
        if self.mass <= 0.0 || radius <= 0.0 {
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
            p.velocity += dir * (impulse * (1.0 - d / radius) / self.mass);
        }
    }

    /// Draw instances to a Canvas (portable CPU path).
    #[cfg(any(feature = "scene", feature = "gpu-particles"))]
    pub fn draw(
        &self,
        canvas: &mut horizon_graphics::Canvas,
        radius: f32,
        color: horizon_graphics::Color,
    ) {
        for p in &self.particles {
            canvas.circle(p.position, radius.max(0.5), color);
        }
    }
}

/// Physics parameters for [`GpuPhysicsParticleBridge::simulate_feed`].
#[cfg(feature = "gpu-particles")]
#[derive(Debug, Clone, Copy)]
pub struct PhysicsParticleGpuConfig {
    pub radius: f32,
    pub mass: f32,
    pub restitution: f32,
    pub friction: f32,
    pub linear_drag: f32,
    pub body_push: f32,
    pub body_push_limit: f32,
}

#[cfg(feature = "gpu-particles")]
impl Default for PhysicsParticleGpuConfig {
    fn default() -> Self {
        Self {
            radius: 1.0,
            mass: 1.0,
            restitution: 0.3,
            friction: 6.0,
            linear_drag: 0.0,
            body_push: 0.3,
            body_push_limit: 120.0,
        }
    }
}

#[cfg(feature = "gpu-particles")]
const GPU_MAX_IMPULSES: usize = 8;

#[cfg(feature = "gpu-particles")]
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuPhysicsShape {
    min: [f32; 2],
    max: [f32; 2],
    velocity: [f32; 2],
    aux0: [f32; 2],
    aux1: [f32; 2],
    radius: f32,
    kind: u32, // 0=Rect, 1=Circle, 2=Capsule, 3=Outline, 4=Polygon, 5=Edge
    seg_start: u32,
    seg_count: u32,
    half_thickness: f32,
    closed: u32,
}

#[cfg(feature = "gpu-particles")]
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuPhysicsParams {
    count: u32,
    static_count: u32,
    total_shapes: u32,
    impulse_count: u32,
    dt: f32,
    inv_max_age: f32,
    gravity: [f32; 2],
    radius: f32,
    restitution: f32,
    friction: f32,
    linear_drag: f32,
    body_push: f32,
    body_push_limit: f32,
    _pad0: [f32; 2],
    bodies_min: [f32; 2],
    bodies_max: [f32; 2],
    impulses: [[f32; 4]; GPU_MAX_IMPULSES],
}

/// Optional GPU bridge using `horizon-particles::GpuParticleSimulator` / `ParticleRenderer2D`
/// plus a WebGPU physics-collision compute pass consuming [`PhysicsParticleFeed2D`].
#[cfg(feature = "gpu-particles")]
pub struct GpuPhysicsParticleBridge {
    gpu: std::sync::Arc<horizon_particles::GpuParticleSimulator>,
    renderer: Option<horizon_particles::ParticleRenderer2D>,
    physics_pipeline: horizon_graphics::wgpu::ComputePipeline,
    physics_bgl: horizon_graphics::wgpu::BindGroupLayout,
    physics_params: horizon_graphics::wgpu::Buffer,
    shapes_buf: horizon_graphics::wgpu::Buffer,
    shapes_cap: usize,
    segments_buf: horizon_graphics::wgpu::Buffer,
    segments_cap: usize,
    bind_group: Option<horizon_graphics::wgpu::BindGroup>,
    uploaded_static_version: Option<u64>,
    static_gpu_shapes: Vec<GpuPhysicsShape>,
    static_gpu_segments: Vec<[f32; 4]>,
    scratch_shapes: Vec<GpuPhysicsShape>,
    scratch_segments: Vec<[f32; 4]>,
}

#[cfg(feature = "gpu-particles")]
impl GpuPhysicsParticleBridge {
    pub fn new(
        device: horizon_graphics::GraphicsDevice,
        capacity: u32,
    ) -> Result<Self, horizon_graphics::GraphicsError> {
        use horizon_graphics::wgpu;

        let gpu = std::sync::Arc::new(horizon_particles::GpuParticleSimulator::new(
            device.clone(),
            capacity,
        )?);
        let shader = device
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("horizon-physics2d-particles"),
                source: wgpu::ShaderSource::Wgsl(PHYSICS_PARTICLE_WGSL.into()),
            });
        let bgl_entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let physics_bgl =
            device
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("horizon-physics2d-particles-bgl"),
                    entries: &[
                        bgl_entry(0, wgpu::BufferBindingType::Uniform),
                        bgl_entry(1, wgpu::BufferBindingType::Storage { read_only: false }),
                        bgl_entry(2, wgpu::BufferBindingType::Storage { read_only: false }),
                        bgl_entry(3, wgpu::BufferBindingType::Storage { read_only: true }),
                        bgl_entry(4, wgpu::BufferBindingType::Storage { read_only: true }),
                    ],
                });
        let layout = device
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("horizon-physics2d-particles-pl"),
                bind_group_layouts: &[Some(&physics_bgl)],
                immediate_size: 0,
            });
        let physics_pipeline =
            device
                .device
                .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("horizon-physics2d-particles-pipeline"),
                    layout: Some(&layout),
                    module: &shader,
                    entry_point: Some("main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: horizon_graphics::pipeline_store::of(&device.device).cache(),
                });

        let physics_params = device.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("horizon-physics2d-particles-params"),
            size: size_of::<GpuPhysicsParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shapes_cap = 16usize;
        let segments_cap = 64usize;
        let shapes_buf = create_storage_buf(
            &device,
            "horizon-physics2d-particles-shapes",
            shapes_cap * size_of::<GpuPhysicsShape>(),
        )?;
        let segments_buf = create_storage_buf(
            &device,
            "horizon-physics2d-particles-segments",
            segments_cap * size_of::<[f32; 4]>(),
        )?;

        Ok(Self {
            gpu,
            renderer: None,
            physics_pipeline,
            physics_bgl,
            physics_params,
            shapes_buf,
            shapes_cap,
            segments_buf,
            segments_cap,
            bind_group: None,
            uploaded_static_version: None,
            static_gpu_shapes: Vec::new(),
            static_gpu_segments: Vec::new(),
            scratch_shapes: Vec::new(),
            scratch_segments: Vec::new(),
        })
    }

    pub fn simulator(&self) -> &horizon_particles::GpuParticleSimulator {
        &self.gpu
    }

    /// The simulator the bridge runs, shared and not copied: the pool, the instance buffer and the
    /// `id` are the bridge's own. A renderer given this draws what the collision pass just moved
    /// (`ParticleRenderer2D::render_batch` keys its bind group on `id`), with no second
    /// simulation and no readback. Everything the simulator does takes `&self`, so a holder can
    /// upload, simulate or draw while the bridge steps. Keep it only as long as
    /// [`device_matches`](Self::device_matches) holds, see [`replace_device`](Self::replace_device).
    pub fn shared_simulator(&self) -> std::sync::Arc<horizon_particles::GpuParticleSimulator> {
        std::sync::Arc::clone(&self.gpu)
    }

    /// Whether `device` is the one this bridge, its simulator and its collision pass were made on.
    pub fn device_matches(&self, device: &horizon_graphics::GraphicsDevice) -> bool {
        self.gpu.device_matches(device)
    }

    /// Moves the bridge to a new device (the old one was lost or replaced), keeping the capacity.
    /// Everything on the GPU is new: a new simulator with a new `id`, new pool and instance
    /// buffers, the collision pipeline, no cached static shapes (the next `simulate_feed` uploads
    /// them again) and no renderer. The particles on the GPU are not carried over, upload them
    /// again from the CPU states with [`upload_states`](Self::upload_states). Handles from
    /// [`shared_simulator`](Self::shared_simulator) before the call go on pointing at the old
    /// simulator and its old device, so a holder that kept one swaps it for the one returned
    /// here (its `id` differs). If making the new one fails, the bridge is left as it was.
    pub fn replace_device(
        &mut self,
        device: horizon_graphics::GraphicsDevice,
    ) -> Result<
        std::sync::Arc<horizon_particles::GpuParticleSimulator>,
        horizon_graphics::GraphicsError,
    > {
        let capacity = self.gpu.capacity();
        *self = Self::new(device, capacity)?;
        Ok(self.shared_simulator())
    }

    /// Uploads initial particle states into the persistent GPU pool without heap allocation.
    pub fn upload_states(
        &self,
        states: &[ParticleState2D],
    ) -> Result<(), horizon_graphics::GraphicsError> {
        let count = states.len().min(self.gpu.capacity() as usize);
        if count == 0 {
            return Ok(());
        }
        const CHUNK: usize = 256;
        let mut buf = [horizon_particles::ParticleState {
            position: Vec2::ZERO,
            velocity: Vec2::ZERO,
            life: 0.0,
            rate: 1.0,
        }; CHUNK];
        // Upload directly when <= CHUNK, otherwise upload converted slice.
        if count <= CHUNK {
            for (dst, src) in buf[..count].iter_mut().zip(&states[..count]) {
                *dst = (*src).into();
            }
            return self.gpu.upload_states(&buf[..count]);
        }
        let converted: Vec<horizon_particles::ParticleState> =
            states[..count].iter().copied().map(Into::into).collect();
        self.gpu.upload_states(&converted)
    }

    /// Upload states and run GPU integration (gravity/age). No readback.
    pub fn simulate_states(
        &self,
        states: &[ParticleState2D],
        dt: f32,
        max_age: f32,
        gravity: Vec2,
    ) -> Result<(), horizon_graphics::GraphicsError> {
        self.upload_states(states)?;
        let count = states.len().min(self.gpu.capacity() as usize) as u32;
        self.gpu.simulate(count, dt, max_age, gravity)
    }

    /// Runs GPU physics simulation on the resident particle pool against `feed` shapes & impulses.
    /// No per-frame CPU readback. Static colliders are cached by `feed.static_version()`.
    pub fn simulate_feed(
        &mut self,
        feed: &mut PhysicsParticleFeed2D,
        count: u32,
        dt: f32,
        max_age: f32,
        gravity: Vec2,
        config: &PhysicsParticleGpuConfig,
    ) -> Result<(), horizon_graphics::GraphicsError> {
        let count = count.min(self.gpu.capacity());
        if count == 0 {
            for _ in feed.drain_impulses() {}
            return Ok(());
        }

        if self.uploaded_static_version != Some(feed.static_version()) {
            self.static_gpu_shapes.clear();
            self.static_gpu_segments.clear();
            for (shape, pos) in feed.static_shapes() {
                pack_gpu_shape(
                    shape,
                    *pos,
                    Vec2::ZERO,
                    &mut self.static_gpu_shapes,
                    &mut self.static_gpu_segments,
                );
            }
            self.uploaded_static_version = Some(feed.static_version());
        }

        self.scratch_shapes.clear();
        self.scratch_shapes
            .extend_from_slice(&self.static_gpu_shapes);
        self.scratch_segments.clear();
        self.scratch_segments
            .extend_from_slice(&self.static_gpu_segments);

        let static_count = self.scratch_shapes.len() as u32;
        for (shape, pos, vel) in feed.dynamic_shapes() {
            pack_gpu_shape(
                shape,
                *pos,
                *vel,
                &mut self.scratch_shapes,
                &mut self.scratch_segments,
            );
        }
        let total_shapes = self.scratch_shapes.len() as u32;

        let mut resized = false;
        let device = self.gpu.device();
        if self.scratch_shapes.len() > self.shapes_cap {
            self.shapes_cap = self.scratch_shapes.len().next_power_of_two();
            self.shapes_buf = create_storage_buf(
                device,
                "horizon-physics2d-particles-shapes",
                self.shapes_cap * size_of::<GpuPhysicsShape>(),
            )?;
            resized = true;
        }
        if self.scratch_segments.len() > self.segments_cap {
            self.segments_cap = self.scratch_segments.len().next_power_of_two();
            self.segments_buf = create_storage_buf(
                device,
                "horizon-physics2d-particles-segments",
                self.segments_cap * size_of::<[f32; 4]>(),
            )?;
            resized = true;
        }

        if !self.scratch_shapes.is_empty() {
            device.queue.write_buffer(
                &self.shapes_buf,
                0,
                bytemuck::cast_slice(&self.scratch_shapes),
            );
        }
        if !self.scratch_segments.is_empty() {
            device.queue.write_buffer(
                &self.segments_buf,
                0,
                bytemuck::cast_slice(&self.scratch_segments),
            );
        }

        let mass = config.mass.max(0.001);
        let mut impulses = [[0.0f32; 4]; GPU_MAX_IMPULSES];
        let mut impulse_count = 0u32;
        for (centre, radius, imp) in feed.drain_impulses() {
            if impulse_count as usize >= GPU_MAX_IMPULSES {
                break;
            }
            impulses[impulse_count as usize] = [centre.x, centre.y, radius, imp / mass];
            impulse_count += 1;
        }

        let radius = config.radius.max(0.001);
        let (bmin, bmax) = feed.dynamic_bounds();
        let params = GpuPhysicsParams {
            count,
            static_count,
            total_shapes,
            impulse_count,
            dt: dt.max(0.0),
            inv_max_age: 1.0 / max_age.max(f32::MIN_POSITIVE),
            gravity: gravity.to_array(),
            radius,
            restitution: config.restitution.clamp(0.0, 1.0),
            friction: config.friction.max(0.0),
            linear_drag: config.linear_drag.max(0.0),
            body_push: config.body_push,
            body_push_limit: config.body_push_limit.max(0.0),
            _pad0: [0.0; 2],
            bodies_min: (bmin - Vec2::splat(radius)).to_array(),
            bodies_max: (bmax + Vec2::splat(radius)).to_array(),
            impulses,
        };
        device
            .queue
            .write_buffer(&self.physics_params, 0, bytemuck::bytes_of(&params));

        if resized || self.bind_group.is_none() {
            use horizon_graphics::wgpu;
            self.bind_group = Some(device.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("horizon-physics2d-particles-bg"),
                layout: &self.physics_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.physics_params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: self.gpu.pool_buffer().as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.gpu.instances_buffer().as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: self.shapes_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: self.segments_buf.as_entire_binding(),
                    },
                ],
            }));
        }

        let mut encoder = device.encoder("horizon-physics2d-particles");
        {
            let mut pass =
                encoder.begin_compute_pass(&horizon_graphics::wgpu::ComputePassDescriptor {
                    label: Some("horizon-physics2d-particles-pass"),
                    timestamp_writes: None,
                });
            pass.set_pipeline(&self.physics_pipeline);
            pass.set_bind_group(0, Some(self.bind_group.as_ref().unwrap()), &[]);
            let wg = count.div_ceil(64);
            if wg > 0 {
                pass.dispatch_workgroups(wg, 1, 1);
            }
        }
        device.submit(encoder);
        Ok(())
    }

    /// Render directly from GPU instance buffer (no CPU readback).
    pub fn render(
        &mut self,
        device: &horizon_graphics::GraphicsDevice,
        target: &horizon_graphics::RenderTarget,
        count: u32,
        style: &horizon_particles::ParticleStyle,
        clear: Option<horizon_graphics::Color>,
    ) -> Result<(), horizon_graphics::GraphicsError> {
        let format = horizon_graphics::RenderTarget::FORMAT;
        let needs_new = self
            .renderer
            .as_ref()
            .map(|r| !r.matches_device(device, format))
            .unwrap_or(true);
        if needs_new {
            self.renderer = Some(horizon_particles::ParticleRenderer2D::new(device, format));
        }
        let renderer = self.renderer.as_mut().expect("renderer initialized");
        renderer.render(device, target, &self.gpu, count, style, clear)
    }

    /// Render directly from GPU instance buffer with world snapshot transform (no CPU readback).
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view(
        &mut self,
        device: &horizon_graphics::GraphicsDevice,
        view: &horizon_graphics::wgpu::TextureView,
        format: horizon_graphics::wgpu::TextureFormat,
        extent: [u32; 2],
        scale: f32,
        transform: glam::Affine2,
        blend: horizon_graphics::BlendMode,
        count: u32,
        style: &horizon_particles::ParticleStyle,
        clear: Option<horizon_graphics::Color>,
    ) -> Result<(), horizon_graphics::GraphicsError> {
        let needs_new = self
            .renderer
            .as_ref()
            .map(|r| !r.matches_device(device, format))
            .unwrap_or(true);
        if needs_new {
            self.renderer = Some(horizon_particles::ParticleRenderer2D::new(device, format));
        }
        let renderer = self.renderer.as_mut().expect("renderer initialized");
        renderer.render_to_view(
            device, view, extent, scale, transform, blend, &self.gpu, count, style, clear,
        )
    }

    /// Batch-render multiple GPU particle sources in one pass (no CPU readback).
    #[allow(clippy::too_many_arguments)]
    pub fn render_batch(
        &mut self,
        device: &horizon_graphics::GraphicsDevice,
        view: &horizon_graphics::wgpu::TextureView,
        format: horizon_graphics::wgpu::TextureFormat,
        extent: [u32; 2],
        scale: f32,
        sources: &[horizon_particles::ParticleBatchItem<'_>],
        clear: Option<horizon_graphics::Color>,
    ) -> Result<u32, horizon_graphics::GraphicsError> {
        let needs_new = self
            .renderer
            .as_ref()
            .map(|r| !r.matches_device(device, format))
            .unwrap_or(true);
        if needs_new {
            self.renderer = Some(horizon_particles::ParticleRenderer2D::new(device, format));
        }
        let renderer = self.renderer.as_mut().expect("renderer initialized");
        renderer.render_batch(device, view, extent, scale, sources, clear)
    }

    /// Optional debug/readback path (not for per-frame gameplay rendering).
    pub async fn read_instances(
        &self,
        count: u32,
    ) -> Result<Vec<horizon_particles::ParticleInstance>, horizon_graphics::GraphicsError> {
        self.gpu.read_instances(count).await
    }
}

#[cfg(feature = "gpu-particles")]
fn create_storage_buf(
    device: &horizon_graphics::GraphicsDevice,
    label: &str,
    bytes: usize,
) -> Result<horizon_graphics::wgpu::Buffer, horizon_graphics::GraphicsError> {
    let bytes = (bytes as u64).max(16);
    if bytes > device.device.limits().max_buffer_size {
        return Err(horizon_graphics::GraphicsError::BufferSize { bytes });
    }
    Ok(device
        .device
        .create_buffer(&horizon_graphics::wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage: horizon_graphics::wgpu::BufferUsages::STORAGE
                | horizon_graphics::wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }))
}

#[cfg(feature = "gpu-particles")]
fn pack_gpu_shape(
    shape: &ColliderShape,
    pos: Vec2,
    velocity: Vec2,
    shapes: &mut Vec<GpuPhysicsShape>,
    segments: &mut Vec<[f32; 4]>,
) {
    let (wmin, wmax) = shape_world_aabb(shape, pos);
    let base = GpuPhysicsShape {
        min: wmin.to_array(),
        max: wmax.to_array(),
        velocity: velocity.to_array(),
        aux0: [0.0; 2],
        aux1: [0.0; 2],
        radius: 0.0,
        kind: 0,
        seg_start: 0,
        seg_count: 0,
        half_thickness: 0.0,
        closed: 0,
    };
    match shape {
        ColliderShape::Rectangle { .. } => shapes.push(base),
        ColliderShape::Circle { center, radius } => {
            shapes.push(GpuPhysicsShape {
                kind: 1,
                aux0: (pos + *center).to_array(),
                radius: *radius,
                ..base
            });
        }
        ColliderShape::Capsule { a, b, radius } => {
            shapes.push(GpuPhysicsShape {
                kind: 2,
                aux0: (pos + *a).to_array(),
                aux1: (pos + *b).to_array(),
                radius: *radius,
                ..base
            });
        }
        ColliderShape::Outline { points } => {
            let count = points.len() & !1;
            let seg_start = segments.len() as u32;
            let mut i = 0;
            while i + 1 < count {
                let a = pos + points[i];
                let b = pos + points[i + 1];
                segments.push([a.x, a.y, b.x, b.y]);
                i += 2;
            }
            let seg_count = segments.len() as u32 - seg_start;
            shapes.push(GpuPhysicsShape {
                kind: 3,
                seg_start,
                seg_count,
                ..base
            });
        }
        ColliderShape::Polygon { vertices, .. } => {
            let seg_start = segments.len() as u32;
            for i in 0..vertices.len() {
                let a = pos + vertices[i];
                let b = pos + vertices[(i + 1) % vertices.len()];
                segments.push([a.x, a.y, b.x, b.y]);
            }
            let seg_count = segments.len() as u32 - seg_start;
            shapes.push(GpuPhysicsShape {
                kind: 4,
                seg_start,
                seg_count,
                ..base
            });
        }
        ColliderShape::Edge {
            vertices,
            closed,
            half_thickness,
        } => {
            let seg_start = segments.len() as u32;
            if vertices.len() == 1 {
                let p = pos + vertices[0];
                segments.push([p.x, p.y, p.x, p.y]);
            } else if vertices.len() >= 2 {
                let n = if *closed {
                    vertices.len()
                } else {
                    vertices.len() - 1
                };
                for i in 0..n {
                    let a = pos + vertices[i];
                    let b = pos + vertices[(i + 1) % vertices.len()];
                    segments.push([a.x, a.y, b.x, b.y]);
                }
            }
            let seg_count = segments.len() as u32 - seg_start;
            shapes.push(GpuPhysicsShape {
                kind: 5,
                seg_start,
                seg_count,
                half_thickness: *half_thickness,
                closed: u32::from(*closed),
                ..base
            });
        }
    }
}

#[cfg(feature = "gpu-particles")]
const PHYSICS_PARTICLE_WGSL: &str = r#"
struct Params {
    count: u32,
    static_count: u32,
    total_shapes: u32,
    impulse_count: u32,
    dt: f32,
    inv_max_age: f32,
    gravity: vec2<f32>,
    radius: f32,
    restitution: f32,
    friction: f32,
    linear_drag: f32,
    body_push: f32,
    body_push_limit: f32,
    _pad0: vec2<f32>,
    bodies_min: vec2<f32>,
    bodies_max: vec2<f32>,
    impulses: array<vec4<f32>, 8>,
};

struct Particle {
    position: vec2<f32>,
    velocity: vec2<f32>,
    life: f32,
    rate: f32,
};

struct Instance {
    offset: vec2<f32>,
    alive: f32,
    _pad: f32,
    velocity: vec2<f32>,
};

struct Shape {
    min_pt: vec2<f32>,
    max_pt: vec2<f32>,
    velocity: vec2<f32>,
    aux0: vec2<f32>,
    aux1: vec2<f32>,
    radius: f32,
    kind: u32,
    seg_start: u32,
    seg_count: u32,
    half_thickness: f32,
    closed: u32,
};

struct Hit {
    hit: bool,
    normal: vec2<f32>,
    depth: f32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> pool: array<Particle>;
@group(0) @binding(2) var<storage, read_write> out_instances: array<Instance>;
@group(0) @binding(3) var<storage, read> shapes: array<Shape>;
@group(0) @binding(4) var<storage, read> segments: array<vec4<f32>>;

fn collide_shape(s: Shape, point: vec2<f32>, radius: f32) -> Hit {
    var res = Hit(false, vec2<f32>(0.0, 1.0), 0.0);
    if point.x + radius < s.min_pt.x || point.x - radius > s.max_pt.x
        || point.y + radius < s.min_pt.y || point.y - radius > s.max_pt.y {
        return res;
    }

    if s.kind == 0u {
        let closest = clamp(point, s.min_pt, s.max_pt);
        let offset = point - closest;
        let d2 = dot(offset, offset);
        if d2 > radius * radius {
            return res;
        }
        if d2 > 1e-8 {
            let d = sqrt(d2);
            res.hit = true;
            res.normal = offset / d;
            res.depth = radius - d;
            return res;
        }
        let left = point.x - s.min_pt.x;
        let right = s.max_pt.x - point.x;
        let down = point.y - s.min_pt.y;
        let up = s.max_pt.y - point.y;
        let nearest = min(min(left, right), min(down, up));
        var n = vec2<f32>(1.0, 0.0);
        if nearest == up { n = vec2<f32>(0.0, 1.0); }
        else if nearest == down { n = vec2<f32>(0.0, -1.0); }
        else if nearest == left { n = vec2<f32>(-1.0, 0.0); }
        res.hit = true;
        res.normal = n;
        res.depth = nearest + radius;
        return res;
    }

    if s.kind == 1u {
        let away = point - s.aux0;
        let d2 = dot(away, away);
        let reach = radius + s.radius;
        if d2 >= reach * reach {
            return res;
        }
        let d = sqrt(d2);
        res.hit = true;
        res.normal = select(vec2<f32>(0.0, 1.0), away / d, d > 1e-6);
        res.depth = reach - d;
        return res;
    }

    if s.kind == 2u {
        let ab = s.aux1 - s.aux0;
        let len2 = dot(ab, ab);
        var t = 0.0;
        if len2 > 0.0 {
            t = clamp(dot(point - s.aux0, ab) / len2, 0.0, 1.0);
        }
        let away = point - (s.aux0 + ab * t);
        let d2 = dot(away, away);
        let reach = radius + s.radius;
        if d2 >= reach * reach {
            return res;
        }
        let d = sqrt(d2);
        res.hit = true;
        res.normal = select(vec2<f32>(0.0, 1.0), away / d, d > 1e-6);
        res.depth = reach - d;
        return res;
    }

    let first = s.seg_start;
    let last = first + s.seg_count;
    if s.kind == 5u {
        let reach = radius + s.half_thickness;
        var best2 = 1e30;
        var nearest = point;
        for (var idx = first; idx < last; idx = idx + 1u) {
            let seg = segments[idx];
            let a = seg.xy;
            let b = seg.zw;
            let ab = b - a;
            let len2 = dot(ab, ab);
            var t = 0.0;
            if len2 > 0.0 {
                t = clamp(dot(point - a, ab) / len2, 0.0, 1.0);
            }
            let cl = a + ab * t;
            let d2 = dot(point - cl, point - cl);
            if d2 < best2 {
                best2 = d2;
                nearest = cl;
            }
        }
        if best2 >= reach * reach {
            return res;
        }
        let d = sqrt(best2);
        res.hit = true;
        res.normal = select(vec2<f32>(0.0, 1.0), (point - nearest) / d, d > 1e-6);
        res.depth = reach - d;
        return res;
    }

    // Polygon (4) and Outline (3) via segment distance + odd-even ray test
    var inside = false;
    var best2 = 1e30;
    var nearest = point;
    for (var idx = first; idx < last; idx = idx + 1u) {
        let seg = segments[idx];
        let a = seg.xy;
        let b = seg.zw;
        if (a.y > point.y) != (b.y > point.y)
            && point.x < a.x + (point.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
        let ab = b - a;
        let len2 = dot(ab, ab);
        var t = 0.0;
        if len2 > 0.0 {
            t = clamp(dot(point - a, ab) / len2, 0.0, 1.0);
        }
        let cl = a + ab * t;
        let d2 = dot(point - cl, point - cl);
        if d2 < best2 {
            best2 = d2;
            nearest = cl;
        }
    }
    if !inside && best2 >= radius * radius {
        return res;
    }
    let gap = sqrt(best2);
    let away = point - nearest;
    var n = vec2<f32>(0.0, 1.0);
    if gap > 1e-4 {
        n = select(away / gap, -away / gap, inside);
    }
    res.hit = true;
    res.normal = n;
    res.depth = select(radius - gap, gap + radius, inside);
    return res;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x;
    if i >= params.count {
        return;
    }
    var p = pool[i];
    p.life = p.life - params.dt * params.inv_max_age * p.rate;
    if p.life <= 0.0 {
        p.life = 0.0;
        p.velocity = vec2<f32>(0.0, 0.0);
        pool[i] = p;
        out_instances[i] = Instance(p.position, 0.0, 0.0, p.velocity);
        return;
    }

    for (var imp = 0u; imp < params.impulse_count; imp = imp + 1u) {
        let entry = params.impulses[imp];
        let r = entry.z;
        if r > 0.0 {
            let away = p.position - entry.xy;
            let d2 = dot(away, away);
            if d2 < r * r {
                let d = sqrt(d2);
                let dir = select(vec2<f32>(0.0, 1.0), away / d, d > 1e-4);
                p.velocity = p.velocity + dir * (entry.w * (1.0 - d / r));
            }
        }
    }

    let air_drag = max(1.0 - params.linear_drag * params.dt, 0.0);
    let slide = max(1.0 - params.friction * params.dt, 0.0);
    p.velocity = (p.velocity + params.gravity * params.dt) * air_drag;

    let safe = max(params.radius, 4.0);
    let dist2 = dot(p.velocity, p.velocity) * params.dt * params.dt;
    var substeps = 1u;
    if dist2 > safe * safe {
        substeps = clamp(u32(ceil(sqrt(dist2) / safe)), 1u, 4u);
    }
    let sub_dt = params.dt / f32(substeps);
    let near_bodies = params.total_shapes > params.static_count
        && p.position.x >= params.bodies_min.x && p.position.x <= params.bodies_max.x
        && p.position.y >= params.bodies_min.y && p.position.y <= params.bodies_max.y;

    for (var sub_i = 0u; sub_i < substeps; sub_i = sub_i + 1u) {
        let before = p.position;
        p.position = p.position + p.velocity * sub_dt;
        var touched_any = false;
        for (var solver_pass = 0u; solver_pass < 2u; solver_pass = solver_pass + 1u) {
            var touched = false;
            for (var si = 0u; si < params.static_count; si = si + 1u) {
                let hit = collide_shape(shapes[si], p.position, params.radius);
                if hit.hit {
                    p.position = p.position + hit.normal * hit.depth;
                    let into = dot(p.velocity, hit.normal);
                    if into < 0.0 {
                        let bounce = select(0.0, params.restitution, -into > 45.0);
                        var v = p.velocity - hit.normal * (into * (1.0 + bounce));
                        let tangent = v - hit.normal * dot(v, hit.normal);
                        v = v - tangent * (1.0 - slide);
                        p.velocity = v;
                    }
                    touched = true;
                }
            }
            if near_bodies {
                for (var di = params.static_count; di < params.total_shapes; di = di + 1u) {
                    let s = shapes[di];
                    let hit = collide_shape(s, p.position, params.radius);
                    if hit.hit {
                        p.position = p.position + hit.normal * hit.depth;
                        var sv = s.velocity * params.body_push;
                        let sv2 = dot(sv, sv);
                        if sv2 > params.body_push_limit * params.body_push_limit && sv2 > 1e-10 {
                            sv = sv / sqrt(sv2) * params.body_push_limit;
                        }
                        var v = p.velocity - sv;
                        let into = dot(v, hit.normal);
                        if into < 0.0 {
                            v = v - hit.normal * into;
                            let tangent = v - hit.normal * dot(v, hit.normal);
                            v = v - tangent * (1.0 - slide);
                            p.velocity = v + sv;
                        }
                        touched = true;
                    }
                }
            }
            if !touched {
                break;
            }
            touched_any = true;
        }
        if touched_any {
            var inside = false;
            for (var si = 0u; si < params.static_count; si = si + 1u) {
                if collide_shape(shapes[si], p.position, 0.0).hit {
                    inside = true;
                    break;
                }
            }
            if inside {
                var before_inside = false;
                for (var si = 0u; si < params.static_count; si = si + 1u) {
                    if collide_shape(shapes[si], before, 0.0).hit {
                        before_inside = true;
                        break;
                    }
                }
                if !before_inside {
                    p.position = before;
                    p.velocity = vec2<f32>(0.0, 0.0);
                    break;
                }
            }
        }
    }

    pool[i] = p;
    out_instances[i] = Instance(p.position, p.life, 0.0, p.velocity);
}
"#;
