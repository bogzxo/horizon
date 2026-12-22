use glam::Vec2;

/// The slowest a particle can age, so no particle outlives `max_age / MIN_RATE`.
pub const MIN_RATE: f32 = 0.5;

/// Describes a particle to spawn.
///
/// Each particle travels at 50-100% of `speed` (picked at random when it spawns), and the faster
/// ones also burn out sooner.
#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Particle2D {
    /// The direction of travel. This is used as given; pass a unit vector for a speed of `speed`.
    pub direction: Vec2,
    /// The world position where the particle appears.
    pub initial_position: Vec2,
    /// The base speed in world units per second.
    pub speed: f32,
    /// When true, the particle sets off at exactly `direction * speed` instead of a random
    /// fraction of it. It still ages at its own rate.
    pub steady: bool,
}

impl Particle2D {
    /// Creates a spawn request.
    pub fn new(direction: Vec2, initial_position: Vec2, speed: f32, steady: bool) -> Self {
        Self {
            direction,
            initial_position,
            speed,
            steady,
        }
    }
}

impl Default for Particle2D {
    fn default() -> Self {
        Self {
            direction: Vec2::ZERO,
            initial_position: Vec2::ZERO,
            speed: 32.0,
            steady: false,
        }
    }
}

/// The simulated state of one particle.
#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleState {
    /// World position.
    pub position: Vec2,
    /// World velocity in units per second.
    pub velocity: Vec2,
    /// 1.0 at birth, falling to 0.0 at death.
    pub life: f32,
    /// Per-particle ageing multiplier, so particles spawned together don't all die together.
    pub rate: f32,
}

impl ParticleState {
    /// Whether this particle is still alive.
    pub fn is_alive(self) -> bool {
        self.life > 0.0
    }
}

/// A particle in the form a renderer draws it.
///
/// Layout matches the 24-byte particle instance expected by the particle shaders:
/// offset, alive, padding, velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleInstance {
    /// World position offset.
    pub offset: Vec2,
    /// Remaining life, 1.0 at birth down to 0.0 at death.
    pub alive: f32,
    /// Explicit padding to keep the layout stable at 24 bytes.
    pub padding: f32,
    /// Current velocity.
    pub velocity: Vec2,
}

impl ParticleInstance {
    /// A dead/empty instance.
    pub const ZERO: Self = Self {
        offset: Vec2::ZERO,
        alive: 0.0,
        padding: 0.0,
        velocity: Vec2::ZERO,
    };

    pub const SIZE_IN_BYTES: usize = std::mem::size_of::<Self>();

    /// Creates an instance from simulated state.
    pub fn from_state(state: ParticleState) -> Self {
        Self {
            offset: state.position,
            alive: state.life,
            padding: 0.0,
            velocity: state.velocity,
        }
    }
}

impl Default for ParticleInstance {
    fn default() -> Self {
        Self::ZERO
    }
}

/// A contiguous run of instances inside a simulator's instance buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleRange {
    /// The first instance index.
    pub first: u32,
    /// The number of instances.
    pub count: u32,
}

impl ParticleRange {
    pub const fn new(first: u32, count: u32) -> Self {
        Self { first, count }
    }

    pub const fn is_empty(self) -> bool {
        self.count == 0
    }
}

/// How a simulator's particles are to be drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParticleDraw {
    /// How many instances to draw.
    pub count: u32,
    /// The first instance in the bound buffer to draw.
    pub first: u32,
}

impl ParticleDraw {
    pub const fn new(count: u32, first: u32) -> Self {
        Self { count, first }
    }

    pub const fn is_empty(self) -> bool {
        self.count == 0
    }
}

/// Creates the initial simulated state for a spawn request using `rng` for the random rate/speed
/// variation, matching the C# particle simulator.
pub fn spawn_state(particle: Particle2D, rng: &mut crate::Rng) -> ParticleState {
    let rate = MIN_RATE + rng.next_f32() * (1.0 - MIN_RATE);
    let speed = if particle.steady {
        particle.speed
    } else {
        particle.speed * rate
    };
    ParticleState {
        position: particle.initial_position,
        velocity: particle.direction * speed,
        life: 1.0,
        rate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_size_is_24_bytes() {
        assert_eq!(ParticleInstance::SIZE_IN_BYTES, 24);
    }

    #[test]
    fn spawn_state_steady_keeps_speed() {
        let mut rng = crate::Rng::new(1);
        let p = Particle2D::new(Vec2::X, Vec2::new(3.0, 4.0), 10.0, true);
        let state = spawn_state(p, &mut rng);
        assert_eq!(state.position, Vec2::new(3.0, 4.0));
        assert_eq!(state.velocity, Vec2::new(10.0, 0.0));
        assert_eq!(state.life, 1.0);
        assert!(state.rate >= MIN_RATE && state.rate <= 1.0);
    }

    #[test]
    fn spawn_state_scales_speed_by_rate() {
        let mut rng = crate::Rng::new(1);
        let p = Particle2D::new(Vec2::Y, Vec2::ZERO, 20.0, false);
        let state = spawn_state(p, &mut rng);
        let expected_speed = 20.0 * state.rate;
        assert!((state.velocity.length() - expected_speed).abs() < 1e-5);
        assert!((state.velocity.normalize().y - 1.0).abs() < 1e-5);
    }

    #[test]
    fn spawn_state_is_deterministic() {
        let p = Particle2D::new(Vec2::new(1.0, 2.0), Vec2::new(5.0, 6.0), 7.0, false);
        let a = spawn_state(p, &mut crate::Rng::new(99));
        let b = spawn_state(p, &mut crate::Rng::new(99));
        assert_eq!(a, b);
    }
}
