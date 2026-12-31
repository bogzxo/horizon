//! Fast hashing for 3D cell coordinates.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

use glam::IVec3;

/// Map keyed by 3D integer cell coordinates using a fast non-cryptographic hash.
pub(crate) type GridMap<V> = HashMap<IVec3, V, GridBuildHasher>;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct GridBuildHasher;

impl BuildHasher for GridBuildHasher {
    type Hasher = GridHasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        GridHasher(0)
    }
}

pub(crate) struct GridHasher(u64);

impl GridHasher {
    #[inline]
    fn mix(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for GridHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.mix(u64::from(u32::from_ne_bytes(word)));
        }
    }

    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.mix(u64::from(i as u32));
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix(u64::from(i));
    }
}
