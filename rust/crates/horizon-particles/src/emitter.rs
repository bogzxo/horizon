use glam::Vec2;

use crate::rng::Rng;
use crate::types::Particle2D;

/// A simple 2D particle emitter.
#[derive(Debug, Clone, Copy, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Emitter {
    /// World-space origin.
    pub position: Vec2,
    /// Base direction (does not need to be normalized for cone emission).
    pub direction: Vec2,
    /// Spread angle in radians around `direction`.
    pub spread: f32,
    /// Particles emitted per second.
    pub rate: f32,
    /// Base particle speed.
    pub speed: f32,
    /// When true, spawned particles use exact speed.
    pub steady: bool,
    /// Accumulator for fractional emission.
    acc: f32,
}

impl Emitter {
    pub fn new(position: Vec2, direction: Vec2) -> Self {
        Self {
            position,
            direction,
            spread: std::f32::consts::TAU,
            rate: 0.0,
            speed: 32.0,
            steady: false,
            acc: 0.0,
        }
    }

    pub fn with_rate(mut self, rate: f32) -> Self {
        self.rate = rate.max(0.0);
        self
    }

    pub fn with_spread(mut self, spread: f32) -> Self {
        self.spread = spread.max(0.0);
        self
    }

    pub fn with_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    pub fn with_steady(mut self, steady: bool) -> Self {
        self.steady = steady;
        self
    }

    /// Emits particles for a time step, appending spawn requests to `out`.
    pub fn emit(&mut self, dt: f32, rng: &mut Rng, out: &mut Vec<Particle2D>) {
        self.emit_bounded(dt, rng, out, usize::MAX);
    }

    /// Keep fractional emission between steps. Discard whole requests that
    /// cannot fit in the simulator before allocating or randomizing them.
    pub fn emit_bounded(
        &mut self,
        dt: f32,
        rng: &mut Rng,
        out: &mut Vec<Particle2D>,
        limit: usize,
    ) {
        if dt <= 0.0 || self.rate <= 0.0 || !(self.rate * dt).is_finite() {
            return;
        }
        self.acc += self.rate * dt;
        let count = (self.acc.floor() as usize).min(limit);
        self.acc = self.acc.fract();
        let centre = self.direction.y.atan2(self.direction.x);
        out.reserve(count);
        for _ in 0..count {
            let angle = centre + (rng.next_f32() - 0.5) * self.spread;
            let (sin, cos) = angle.sin_cos();
            out.push(Particle2D::new(
                Vec2::new(cos, sin),
                self.position,
                self.speed,
                self.steady,
            ));
        }
    }

    /// Creates a one-shot burst.
    pub fn burst(position: Vec2, count: usize, speed: f32, rng: &mut Rng) -> Vec<Particle2D> {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let dir = rng.next_unit_vec2();
            out.push(Particle2D::new(dir, position, speed, false));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitter_emits_by_rate() {
        let mut emitter = Emitter::new(Vec2::ZERO, Vec2::X)
            .with_rate(10.0)
            .with_spread(0.0);
        let mut rng = Rng::new(1);
        let mut out = Vec::new();
        emitter.emit(1.0, &mut rng, &mut out);
        assert_eq!(out.len(), 10);
        assert!(out.iter().all(|p| p.direction.x > 0.99));
    }

    #[test]
    fn emitter_accumulates_fractional_time() {
        let mut emitter = Emitter::new(Vec2::ZERO, Vec2::X).with_rate(10.0);
        let mut rng = Rng::new(1);
        let mut out = Vec::new();
        emitter.emit(0.05, &mut rng, &mut out);
        assert_eq!(out.len(), 0);
        emitter.emit(0.05, &mut rng, &mut out);
        assert_eq!(out.len(), 1);
    }
}
