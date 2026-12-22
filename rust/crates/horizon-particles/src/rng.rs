//! A small deterministic generator, so spawn randomness is reproducible.

use glam::Vec2;

/// A SplitMix64 generator. The same seed always produces the same sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Rng {
    state: u64,
}

impl Rng {
    /// Creates a generator that first produces the outputs of `seed`.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Produces the next 64-bit output.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Produces a random float in `[0, 1)`.
    pub fn next_f32(&mut self) -> f32 {
        let value = (self.next_u64() >> 11) as f64;
        (value / ((1u64 << 53) as f64)) as f32
    }

    /// Produces a random unit vector.
    pub fn next_unit_vec2(&mut self) -> Vec2 {
        let angle = self.next_f32() * std::f32::consts::TAU;
        Vec2::new(angle.cos(), angle.sin())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence() {
        let mut a = Rng::new(1234);
        let mut b = Rng::new(1234);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn different_seed_different_sequence() {
        let mut a = Rng::new(1);
        let mut b = Rng::new(2);
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn floats_are_in_unit_range() {
        let mut rng = Rng::new(99);
        for _ in 0..1000 {
            let value = rng.next_f32();
            assert!(value >= 0.0 && value < 1.0);
        }
    }

    #[test]
    fn unit_vectors_have_length_one() {
        let mut rng = Rng::new(7);
        for _ in 0..100 {
            let vector = rng.next_unit_vec2();
            assert!((vector.length() - 1.0).abs() < 1e-5);
        }
    }
}
