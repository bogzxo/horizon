//! Smoke, sparks, dust and rain. The card counts and moves the particles, see [`particles`](crate::render3d::particles). What an
//! emitter has thrown so far is known by [`Extractor3D`](crate::scene3d::Extractor3D), so nothing in a tick depends on it.

use super::*;
use crate::components2d::ParticleSpace;

/// Many small things that come from the place of the entity and fade.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParticleEmitter3D {
    /// Whether it makes particles by its rate. What is thrown at once does not depend on it.
    pub emitting: bool,
    /// How many are born in a second.
    pub rate: f32,
    /// How many it throws at once as its entity appears.
    pub burst_at_start: u32,
    /// How many [`burst`](Self::burst) has thrown so far. It belongs to the state of a running game and no scene says it.
    pub bursts: u32,
    /// Seconds for which it makes particles by its rate after it has appeared. With 0 it goes on for ever.
    pub duration: f32,
    /// Seconds that each lives.
    pub lifetime: f32,
    /// How much shorter or longer some of them live, as a part of the lifetime from 0 to 1.
    pub lifetime_spread: f32,
    /// Whether it begins as if it had been there for long, with all its particles in the air.
    pub prewarm: bool,
    /// Where they are born: at the place of the entity, or anywhere in a shape around it.
    pub shape: ParticleShape3D,
    /// Metres of the shape from side to side.
    pub size: Vec3,
    /// Where they fly, as seen from the entity.
    pub direction: Vec3,
    /// How wide they spread around the direction, in degrees. 360 is all around.
    pub spread: f32,
    /// Metres a second.
    pub speed: f32,
    /// How much slower or faster some of them are, as a part of the speed from 0 to 1.
    pub speed_spread: f32,
    /// What pulls them, in metres a second in every second. Down is (0, -9.81, 0), and warm smoke rises by a little.
    pub gravity: Vec3,
    /// How fast the air slows them down. 0 is not at all, 1 takes about two thirds of their speed in a second.
    pub drag: f32,
    /// How much of the wind of the scene they feel, from 0 to 1. It needs some drag.
    pub wind: f32,
    /// Metres a second in which the air turns around them. It needs some drag too.
    pub turbulence: f32,
    /// Metres from one turn of the air to the next.
    pub turbulence_size: f32,
    /// How each looks as long as it has no picture.
    pub sprite: ParticleLook3D,
    /// A picture for each.
    pub asset: AssetPath,
    /// Metres from side to side when they are born.
    pub start_size: f32,
    /// Metres from side to side when they fade.
    pub end_size: f32,
    /// How much smaller or larger some of them are, from 0 to 1.
    pub size_spread: f32,
    /// Draws them longer the faster they are, by this many seconds of their way. Smoke becomes tongues then, as of a fire.
    pub stretch: f32,
    /// Degrees a second by which they turn at most, one way or the other.
    pub max_spin_speed: f32,
    /// The colour when they are born. How solid it is counts too.
    pub start_color: Color,
    /// The colour when they fade.
    pub end_color: Color,
    /// How much light they give off when they are born. Flames that show by day need some thousand.
    pub start_emissive_strength: f32,
    /// How much light they give off when they fade.
    pub end_emissive_strength: f32,
    /// The part of their life in which they come out of nothing, from 0 to 1.
    pub fade_in: f32,
    /// The part of their life in which they fade, from 0 to 1.
    pub fade_out: f32,
    /// How much of the light around them falls on them, from 0 to 1. Fire and sparks take none.
    pub lit: f32,
    /// How they are put over what is behind them. Fire and sparks only add their light.
    pub blend_mode: ParticleBlend3D,
    /// Metres in front of a surface in which they get thinner, so that no edge shows where they touch it.
    pub softness: f32,
    /// What becomes of one that comes down on the ground. Only colliders that stand still count, seen from above. Those that come along
    /// with their entity, in the space `local`, fall through.
    pub collision: ParticleLands3D,
    /// How high they hop when they bounce, from 0 to 1.
    pub bounce: f32,
    /// The layers of the colliders they land on.
    pub layer: u32,
    /// In the world they stay behind when the entity moves, and in the local space they come along.
    pub space: ParticleSpace,
    /// Takes the shape along with the camera, for rain and dust that are everywhere. The place of the entity is counted from
    /// the camera then, so rain falls from above whoever looks.
    pub follows_camera: bool,
    /// How many there can be at once.
    pub max_particles: u32,
    /// The same number gives the same particles.
    pub seed: u32,
}

impl Default for ParticleEmitter3D {
    fn default() -> Self {
        Self {
            emitting: true,
            rate: 20.0,
            burst_at_start: 0,
            bursts: 0,
            duration: 0.0,
            lifetime: 2.0,
            lifetime_spread: 0.2,
            prewarm: false,
            shape: ParticleShape3D::Point,
            size: Vec3::ONE,
            direction: Vec3::Y,
            spread: 30.0,
            speed: 1.0,
            speed_spread: 0.3,
            gravity: Vec3::ZERO,
            drag: 0.0,
            wind: 0.0,
            turbulence: 0.0,
            turbulence_size: 1.0,
            sprite: ParticleLook3D::Dot,
            asset: AssetPath::default(),
            start_size: 0.1,
            end_size: 0.1,
            size_spread: 0.2,
            stretch: 0.0,
            max_spin_speed: 0.0,
            start_color: Color::WHITE,
            end_color: Color::WHITE,
            start_emissive_strength: 0.0,
            end_emissive_strength: 0.0,
            fade_in: 0.05,
            fade_out: 0.3,
            lit: 1.0,
            blend_mode: ParticleBlend3D::Alpha,
            softness: 0.2,
            collision: ParticleLands3D::Passes,
            bounce: 0.4,
            layer: crate::physics3d::ALL_LAYERS,
            space: ParticleSpace::World,
            follows_camera: false,
            max_particles: 1024,
            seed: 1,
        }
    }
}

impl ParticleEmitter3D {
    /// Throws so many at once.
    pub fn burst(&mut self, count: u32) {
        self.bursts = self.bursts.saturating_add(count);
    }

    /// How many were thrown at once since it appeared.
    pub fn thrown(&self) -> u32 {
        self.burst_at_start.saturating_add(self.bursts)
    }
}

/// Where the particles of a [`ParticleEmitter3D`] are born.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParticleShape3D {
    #[default]
    Point,
    Box,
    Ball,
    /// Flat, as seen from above.
    Disc,
}

/// How a particle without a picture looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParticleLook3D {
    #[default]
    Dot,
    Smoke,
    Spark,
    Drop,
}

/// What becomes of a particle that comes down on the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParticleLands3D {
    #[default]
    Passes,
    Ends,
    Bounces,
    Stays,
    Splashes,
}

/// How particles are put over what is behind them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ParticleBlend3D {
    #[default]
    Alpha,
    Additive,
}
