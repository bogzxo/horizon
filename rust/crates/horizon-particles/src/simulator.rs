use std::sync::Mutex;

use glam::Vec2;

use crate::collision::BoxCollider;
use crate::rng::Rng;
use crate::types::{Particle2D, ParticleDraw, ParticleInstance, ParticleState, spawn_state};

/// CPU particle simulator.
///
/// Live particles are always packed in `0..count`, so only live particles are simulated and
/// emitted. Spawn requests are queued and drained on the next [`update`](Self::update).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CpuParticleSimulator {
    max_age: f32,
    gravity: Vec2,
    maximum: usize,

    particles: Vec<ParticleState>,
    count: usize,

    // Spawn queue. Protected so spawns can come from another thread.
    spawn_lock: Mutex<SpawnQueue>,

    // Prepared output for the renderer/consumer.
    frame_lock: Mutex<PreparedFrame>,
    back: Vec<ParticleInstance>,
    prepared: Vec<ParticleInstance>,
    prepared_time: f64,
    time: f64,

    colliders: Vec<BoxCollider>,
    restitution: f32,
    friction: f32,
    rng: Rng,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SpawnQueue {
    pending: Vec<ParticleState>,
    taken: Vec<ParticleState>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PreparedFrame {
    front: Vec<ParticleInstance>,
    front_count: usize,
    front_time: f64,
}

impl std::fmt::Debug for CpuParticleSimulator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpuParticleSimulator")
            .field("max_age", &self.max_age)
            .field("gravity", &self.gravity)
            .field("maximum", &self.maximum)
            .field("count", &self.count)
            .field("time", &self.time)
            .field("prepared_time", &self.prepared_time)
            .field("colliders", &self.colliders.len())
            .finish()
    }
}

impl CpuParticleSimulator {
    /// Creates a simulator with capacity for `maximum` live particles.
    pub fn new(maximum: usize) -> Self {
        Self::with_seed(maximum, 0)
    }

    /// Creates a simulator with a deterministic seed for spawn randomization.
    pub fn with_seed(maximum: usize, seed: u64) -> Self {
        Self {
            max_age: 2.5,
            gravity: Vec2::ZERO,
            maximum,
            particles: Vec::with_capacity(maximum),
            count: 0,
            spawn_lock: Mutex::new(SpawnQueue {
                pending: Vec::new(),
                taken: Vec::new(),
            }),
            frame_lock: Mutex::new(PreparedFrame {
                front: vec![ParticleInstance::ZERO; maximum],
                front_count: 0,
                front_time: 0.0,
            }),
            back: vec![ParticleInstance::ZERO; maximum],
            prepared: Vec::new(),
            prepared_time: f64::NAN,
            time: 0.0,
            colliders: Vec::new(),
            restitution: 0.35,
            friction: 0.1,
            rng: Rng::new(seed),
        }
    }

    /// The maximum number of particles that can exist.
    pub fn maximum(&self) -> usize {
        self.maximum
    }

    /// The number of live particles currently simulated.
    pub fn count(&self) -> usize {
        self.count
    }

    /// The maximum age a particle can reach before it is considered dead.
    pub fn max_age(&self) -> f32 {
        self.max_age
    }

    /// Sets the maximum age. Values <= 0 are clamped to a tiny positive number.
    pub fn set_max_age(&mut self, max_age: f32) {
        self.max_age = max_age.max(f32::MIN_POSITIVE);
    }

    /// Acceleration applied to every particle, in world units per second squared.
    pub fn gravity(&self) -> Vec2 {
        self.gravity
    }

    /// Sets gravity.
    pub fn set_gravity(&mut self, gravity: Vec2) {
        self.gravity = gravity;
    }

    /// The simulation time accumulated by updates.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The simulation time of the last prepared frame.
    pub fn prepared_time(&self) -> f64 {
        self.prepared_time
    }

    /// Current static colliders.
    pub fn colliders(&self) -> &[BoxCollider] {
        &self.colliders
    }

    /// Replaces the static colliders used for particle collision.
    pub fn set_colliders(&mut self, colliders: Vec<BoxCollider>) {
        self.colliders = colliders;
    }

    /// Sets collision response parameters.
    pub fn set_collision_response(&mut self, restitution: f32, friction: f32) {
        self.restitution = restitution.clamp(0.0, 1.0);
        self.friction = friction.clamp(0.0, 1.0);
    }

    /// Queues a particle to be spawned. Dropped if the pending queue is already at capacity.
    ///
    /// This method is thread-safe but uses a local deterministic seed derived from the request.
    /// For a stable sequence controlled by the simulator seed, use [`spawn_one`](Self::spawn_one).
    pub fn spawn(&self, particle: Particle2D) {
        self.spawn_many(std::slice::from_ref(&particle));
    }

    /// Queues particles to be spawned. Anything beyond available capacity is dropped.
    ///
    /// Thread-safe; uses a deterministic seed derived from the request and simulator state.
    pub fn spawn_many(&self, particles: &[Particle2D]) {
        if particles.is_empty() || self.maximum == 0 {
            return;
        }
        let mut queue = self
            .spawn_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let available = self.maximum.saturating_sub(queue.pending.len());
        let count = particles.len().min(available);
        if count == 0 {
            return;
        }
        let mut local = Rng::new(self.seed_from_pending(&queue, particles));
        queue.pending.reserve(count);
        for particle in &particles[..count] {
            queue.pending.push(spawn_state(*particle, &mut local));
        }
    }

    /// Queues particles using the simulator's deterministic RNG sequence.
    pub fn spawn_many_mut(&mut self, particles: &[Particle2D]) {
        if particles.is_empty() || self.maximum == 0 {
            return;
        }
        let mut queue = self
            .spawn_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let available = self.maximum.saturating_sub(queue.pending.len());
        let count = particles.len().min(available);
        queue.pending.reserve(count);
        for particle in &particles[..count] {
            queue.pending.push(spawn_state(*particle, &mut self.rng));
        }
    }

    /// Queues one particle using the simulator's deterministic RNG sequence.
    pub fn spawn_one(&mut self, particle: Particle2D) {
        self.spawn_many_mut(std::slice::from_ref(&particle));
    }

    /// Queues `count` particles flying out of `position` in every direction.
    pub fn add_burst(&mut self, position: Vec2, count: usize, speed: f32) {
        self.add_cone(position, Vec2::X, std::f32::consts::TAU, count, speed);
    }

    /// Queues `count` particles sprayed within `spread` radians centred on `direction`.
    pub fn add_cone(
        &mut self,
        position: Vec2,
        direction: Vec2,
        spread: f32,
        count: usize,
        speed: f32,
    ) {
        if count == 0 {
            return;
        }
        let centre = direction.y.atan2(direction.x);
        let mut remaining = count;
        let mut chunk: Vec<Particle2D> = Vec::with_capacity(256.min(remaining));
        while remaining > 0 {
            let n = remaining.min(256);
            chunk.clear();
            for _ in 0..n {
                let angle = centre + (self.rng.next_f32() - 0.5) * spread;
                let (sin, cos) = angle.sin_cos();
                chunk.push(Particle2D::new(Vec2::new(cos, sin), position, speed, false));
            }
            self.spawn_many_mut(&chunk);
            remaining -= n;
        }
    }

    /// Advances the simulation by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        if dt <= 0.0 {
            // Still drain spawns into the live set so a zero-step doesn't lose work.
            self.drain_spawns();
            self.publish_frame();
            return;
        }

        self.drain_spawns();

        let decay = dt / self.max_age.max(f32::MIN_POSITIVE);
        let gravity_step = self.gravity * dt;
        let mut i = 0usize;
        while i < self.count {
            let life = {
                let p = &mut self.particles[i];
                p.life -= decay * p.rate;
                p.life
            };
            if life <= 0.0 {
                self.count -= 1;
                if i != self.count {
                    self.particles.swap(i, self.count);
                }
                continue;
            }

            {
                let p = &mut self.particles[i];
                p.velocity += gravity_step;
                p.position += p.velocity * dt;
            }
            self.resolve_collisions(i);

            let p = self.particles[i];
            self.back[i] = ParticleInstance::from_state(p);
            i += 1;
        }

        self.time += dt as f64;
        self.publish_frame();
    }

    /// Prepares the latest simulated frame for rendering.
    ///
    /// Returns the draw range and a snapshot of the live instances.
    pub fn prepare(&mut self) -> (ParticleDraw, &[ParticleInstance]) {
        let frame = self
            .frame_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let count = frame.front_count.min(frame.front.len());
        self.prepared.clear();
        self.prepared.extend_from_slice(&frame.front[..count]);
        self.prepared_time = frame.front_time;
        (ParticleDraw::new(count as u32, 0), &self.prepared)
    }

    /// Returns the current live simulated states (packed in `0..count()`).
    pub fn states(&self) -> &[ParticleState] {
        &self.particles[..self.count]
    }

    /// Clears all live and pending particles.
    pub fn clear(&mut self) {
        self.count = 0;
        self.particles.clear();
        let mut queue = self
            .spawn_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.pending.clear();
        queue.taken.clear();
        let mut frame = self
            .frame_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        frame.front_count = 0;
        frame.front_time = self.time;
        self.prepared_time = self.time;
        self.prepared.clear();
    }

    fn drain_spawns(&mut self) {
        let mut queue = self
            .spawn_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.pending.is_empty() {
            return;
        }
        let q = &mut *queue;
        std::mem::swap(&mut q.pending, &mut q.taken);
        // 	aken now holds the newly spawned particles; pending is empty.
        let taken = &mut q.taken;
        let spawned_count = taken.len();
        let room = self.maximum.saturating_sub(self.count).min(spawned_count);
        for s in &taken[..room] {
            if self.count < self.particles.len() {
                self.particles[self.count] = *s;
            } else {
                self.particles.push(*s);
            }
            self.count += 1;
        }
        taken.clear();
        q.pending.clear();
    }

    fn publish_frame(&mut self) {
        // Ensure back has instances for all live particles (zero-step update may have spawned).
        for i in 0..self.count {
            self.back[i] = ParticleInstance::from_state(self.particles[i]);
        }
        let mut frame = self
            .frame_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::swap(&mut frame.front, &mut self.back);
        frame.front_count = self.count;
        frame.front_time = self.time;
    }

    fn resolve_collisions(&mut self, index: usize) {
        if self.colliders.is_empty() {
            return;
        }
        let mut state = self.particles[index];
        for collider in &self.colliders {
            if let Some(hit) = collider.collide_point(state.position, 0.0) {
                let (pos, vel) = hit.resolve(
                    state.position,
                    state.velocity,
                    self.restitution,
                    self.friction,
                );
                state.position = pos;
                state.velocity = vel;
            }
        }
        self.particles[index] = state;
    }

    fn seed_from_pending(&self, queue: &SpawnQueue, particles: &[Particle2D]) -> u64 {
        // Stable seed derivation for the &self spawn path.
        let mut x =
            self.time.to_bits() ^ ((self.maximum as u64) << 32) ^ (queue.pending.len() as u64);
        for p in particles.iter().take(4) {
            x ^= p.initial_position.x.to_bits() as u64;
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(p.speed.to_bits() as u64);
            x ^= (p.initial_position.y.to_bits() as u64).rotate_left(17);
            x ^= (p.direction.x.to_bits() as u64).rotate_left(7);
            x ^= (p.direction.y.to_bits() as u64).rotate_left(23);
        }
        x ^ 0xA076_1D64_78BD_642F
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::MIN_RATE;
    use glam::Vec2;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} != {b}");
    }

    #[test]
    fn spawn_and_update_produces_live_particles() {
        let mut sim = CpuParticleSimulator::with_seed(16, 1);
        sim.set_max_age(2.0);
        sim.spawn_one(Particle2D::new(Vec2::X, Vec2::ZERO, 10.0, true));
        assert_eq!(sim.count(), 0); // queued, not yet drained
        sim.update(0.1);
        assert_eq!(sim.count(), 1);
        let p = sim.states()[0];
        approx(p.position.x, 1.0);
        approx(p.position.y, 0.0);
        approx(p.velocity.x, 10.0);
        assert!(p.life > 0.0 && p.life <= 1.0);
    }

    #[test]
    fn steady_particle_keeps_exact_velocity() {
        let mut sim = CpuParticleSimulator::with_seed(8, 42);
        sim.set_max_age(1.0);
        sim.spawn_one(Particle2D::new(
            Vec2::new(0.0, 1.0),
            Vec2::new(5.0, 6.0),
            3.0,
            true,
        ));
        sim.update(0.0);
        // dt==0 drains spawns but doesn't integrate
        let p = sim.states()[0];
        assert_eq!(p.position, Vec2::new(5.0, 6.0));
        assert_eq!(p.velocity, Vec2::new(0.0, 3.0));
    }

    #[test]
    fn non_steady_particle_scales_speed_by_rate() {
        let mut sim = CpuParticleSimulator::with_seed(8, 42);
        sim.set_max_age(1.0);
        sim.spawn_one(Particle2D::new(Vec2::Y, Vec2::ZERO, 10.0, false));
        sim.update(0.0);
        let p = sim.states()[0];
        assert!(p.rate >= MIN_RATE && p.rate <= 1.0);
        approx(p.velocity.length(), 10.0 * p.rate);
    }

    #[test]
    fn gravity_and_integration_match_csharp_order() {
        let mut sim = CpuParticleSimulator::with_seed(8, 1);
        sim.set_max_age(10.0);
        sim.set_gravity(Vec2::new(0.0, -9.8));
        sim.spawn_one(Particle2D::new(Vec2::X, Vec2::ZERO, 2.0, true));
        sim.update(0.5);
        let p = sim.states()[0];
        // C#: velocity += gravity*dt; position += velocity*dt
        // velocity after = (2,0) + (0,-4.9) = (2,-4.9)
        // position after = (0,0) + (2,-4.9)*0.5 = (1,-2.45)
        approx(p.velocity.x, 2.0);
        approx(p.velocity.y, -4.9);
        approx(p.position.x, 1.0);
        approx(p.position.y, -2.45);
    }

    #[test]
    fn particles_die_and_are_compacted() {
        let mut sim = CpuParticleSimulator::with_seed(8, 7);
        sim.set_max_age(1.0);
        // Spawn 3 particles. With default rates (0.5..1.0) they live between 1.0 and 2.0 seconds.
        for i in 0..3 {
            sim.spawn_one(Particle2D::new(
                Vec2::X,
                Vec2::new(i as f32, 0.0),
                0.0,
                true,
            ));
        }
        sim.update(0.0);
        assert_eq!(sim.count(), 3);
        // Advance well past max_age / MIN_RATE = 2.0 seconds.
        for _ in 0..30 {
            sim.update(0.1);
        }
        assert_eq!(sim.count(), 0);
        let (draw, instances) = sim.prepare();
        assert!(draw.is_empty());
        assert!(instances.is_empty());
    }

    #[test]
    fn deterministic_for_same_seed_and_inputs() {
        let run = |seed| {
            let mut sim = CpuParticleSimulator::with_seed(32, seed);
            sim.set_max_age(2.0);
            sim.set_gravity(Vec2::new(0.0, -1.0));
            sim.add_burst(Vec2::new(1.0, 2.0), 10, 5.0);
            for _ in 0..10 {
                sim.update(0.1);
            }
            let (draw, instances) = sim.prepare();
            (draw, instances.to_vec(), sim.states().to_vec())
        };
        let a = run(123);
        let b = run(123);
        assert_eq!(a.0, b.0);
        assert_eq!(a.1, b.1);
        assert_eq!(a.2, b.2);

        let c = run(124);
        assert_ne!(a.1, c.1);
    }

    #[test]
    fn capacity_is_respected() {
        let mut sim = CpuParticleSimulator::with_seed(4, 1);
        sim.set_max_age(10.0);
        for _ in 0..10 {
            sim.spawn_one(Particle2D::new(Vec2::X, Vec2::ZERO, 1.0, true));
        }
        sim.update(0.0);
        assert_eq!(sim.count(), 4);
    }

    #[test]
    fn burst_spawns_requested_count() {
        let mut sim = CpuParticleSimulator::with_seed(64, 9);
        sim.set_max_age(10.0);
        sim.add_burst(Vec2::new(3.0, 4.0), 20, 8.0);
        sim.update(0.0);
        assert_eq!(sim.count(), 20);
        for p in sim.states() {
            assert_eq!(p.position, Vec2::new(3.0, 4.0));
            assert!(p.velocity.length() > 0.0);
        }
    }

    #[test]
    fn cone_respects_direction_and_spread() {
        let mut sim = CpuParticleSimulator::with_seed(128, 5);
        sim.set_max_age(10.0);
        sim.add_cone(Vec2::Y, Vec2::Y, 0.0, 16, 5.0);
        sim.update(0.0);
        assert_eq!(sim.count(), 16);
        for p in sim.states() {
            // spread 0 => all point straight up
            assert!(p.velocity.x.abs() < 1e-4);
            assert!(p.velocity.y > 0.0);
        }
    }

    #[test]
    fn prepare_returns_render_instances() {
        let mut sim = CpuParticleSimulator::with_seed(8, 2);
        sim.set_max_age(10.0);
        sim.spawn_one(Particle2D::new(Vec2::X, Vec2::new(1.0, 2.0), 3.0, true));
        sim.update(0.1);
        let (draw, instances) = sim.prepare();
        assert_eq!(draw.count, 1);
        assert_eq!(draw.first, 0);
        assert_eq!(instances.len(), 1);
        approx(instances[0].offset.x, 1.3);
        approx(instances[0].offset.y, 2.0);
        approx(instances[0].velocity.x, 3.0);
        assert!(instances[0].alive > 0.0);
    }

    #[test]
    fn collision_bounces_off_box() {
        let mut sim = CpuParticleSimulator::with_seed(8, 1);
        sim.set_max_age(10.0);
        sim.set_gravity(Vec2::new(0.0, -10.0));
        sim.set_colliders(vec![BoxCollider::new(
            Vec2::new(-10.0, -1.0),
            Vec2::new(10.0, 0.0),
        )]);
        sim.set_collision_response(1.0, 0.0);
        // Particle starts above floor moving down.
        sim.spawn_one(Particle2D::new(
            Vec2::new(0.0, -1.0),
            Vec2::new(0.0, 1.0),
            5.0,
            true,
        ));
        sim.update(0.0);
        let mut bounced_up = false;
        for _ in 0..20 {
            sim.update(0.05);
            let p = sim.states()[0];
            if p.velocity.y > 0.0 {
                bounced_up = true;
            }
            assert!(
                p.position.y >= -0.001,
                "particle should not remain inside floor, got {}",
                p.position.y
            );
        }
        let p = sim.states()[0];
        assert!(
            bounced_up,
            "particle should have bounced upward at some point, final vy={} y={}",
            p.velocity.y, p.position.y
        );
    }

    #[test]
    fn clear_removes_live_and_pending() {
        let mut sim = CpuParticleSimulator::with_seed(8, 1);
        sim.set_max_age(10.0);
        sim.spawn_one(Particle2D::new(Vec2::X, Vec2::ZERO, 1.0, true));
        sim.clear();
        sim.update(0.1);
        assert_eq!(sim.count(), 0);
    }
}
