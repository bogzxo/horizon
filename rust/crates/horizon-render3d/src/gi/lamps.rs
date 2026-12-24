//! Lamps that stay as they are also shine on the probes, each on a second tile beside the light that is on its way between the
//! surfaces. Far from the camera a surface takes their light from there, and nothing has to be asked about lamps and their
//! shadows. Near ones, those that move and flames shine by themselves as always.
//!
//! So that no lamp counts twice and none is missing, a lamp is left out in a picture only if every volume that it reaches has it
//! just as it is now. While some probes still have the light of a lamp that is another one now, no picture takes any of it.

use bytemuck::bytes_of;
use horizon_nanite::gpu::GpuLight;

use super::{keep, sight::Ball};
use crate::resources::MAX_LIGHTS;

/// Frames after which a lamp that was changed is taken for a fixed one again. One that a script switches all the time never is.
const SETTLED: u32 = 600;
/// Frames in which the light of the probes takes the place of that of the lamps.
const COMES: f32 = 20.0;
/// Frames that new light of the probes takes until all of it is on show.
const EASES: u32 = 40;

#[derive(Default)]
pub struct Lamps {
    /// The lamps of the last frame, and for how many frames each has been as it is.
    last: Vec<GpuLight>,
    ages: Vec<u32>,
    /// A volume has other lamps than when `give` was called.
    look: bool,
    /// A bit for each lamp of the world that all probes have.
    given: [[u32; 4]; 8],
    /// How much of the light of the probes is in use, and the frames since the last probe that had old light.
    share: f32,
    rests: u32,
}

impl Lamps {
    /// The volumes have to be asked again which lamps they have.
    pub fn look(&mut self) {
        self.look = true;
    }

    /// Takes in the lamps of a frame. Says whether the volumes may have to learn about some of them.
    pub fn watch(&mut self, now: &[GpuLight]) -> bool {
        let mut look = std::mem::take(&mut self.look);
        if self.last.len() != now.len() {
            self.ages.clear();
            self.ages.resize(now.len(), 0);
            self.last.clear();
            self.last.extend_from_slice(now);
            return true;
        }
        for (at, ((old, now), age)) in self.last.iter_mut().zip(now).zip(&mut self.ages).enumerate() {
            if old == now {
                *age = age.saturating_add(1);
                look |= *age == SETTLED;
            } else {
                // A flame is given to nobody, and changes in every frame.
                look |= at / 32 < 32 && self.given[at / 128][at / 32 % 4] >> (at % 32) & 1 != 0;
                (*old, *age) = (*now, 0);
            }
        }
        look
    }

    /// Whether a lamp has been as it is for long enough.
    pub fn is_settled(&self, at: usize) -> bool {
        self.ages.get(at).is_some_and(|age| *age >= SETTLED)
    }

    /// Finds the lamps of the world that `has` says yes to.
    pub fn give(&mut self, now: &[GpuLight], has: impl Fn(&GpuLight) -> bool) {
        self.given = Default::default();
        for (at, _) in now.iter().take(MAX_LIGHTS as usize).enumerate().filter(|(_, lamp)| has(lamp)) {
            self.given[at / 128][at / 32 % 4] |= 1 << (at % 32);
        }
    }

    /// Goes one frame further. `stale` while some probes have light of lamps that are others now, or none yet.
    pub fn go_on(&mut self, stale: bool) {
        self.rests = if stale { 0 } else { self.rests.saturating_add(1) };
        let step = if self.rests > EASES { 1.0 } else { -1.0 } / COMES;
        self.share = (self.share + step).clamp(0.0, 1.0);
    }

    pub fn given(&self) -> ([[u32; 4]; 8], f32) {
        (self.given, self.share)
    }
}

/// What a lamp reaches. Nothing for one that shines everywhere, which no volume can hold.
pub fn ball(lamp: &GpuLight) -> Option<Ball> {
    lamp.range.is_finite().then(|| Ball { center: lamp.position.into(), radius: lamp.range.max(0.0) })
}

/// A list from a file has the lamps as another system worked them out, whose last bits may differ. They become those of now.
pub fn as_now(lamps: &mut [GpuLight], now: &[GpuLight]) {
    for lamp in lamps.iter_mut().filter(|lamp| !now.contains(lamp)) {
        if let Some(same) = now.iter().find(|now| keep::distance(bytes_of(*now), bytes_of(lamp)).is_some()) {
            *lamp = *same;
        }
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;

    fn lamp(x: f32, brightness: f32) -> GpuLight {
        GpuLight { position: [x, 2.0, 1.0], range: 5.0, color: [brightness; 3], ..Zeroable::zeroed() }
    }

    #[test]
    fn a_flame_asks_nobody_and_a_switched_lamp_comes_back() {
        let mut lamps = Lamps::default();
        let fixed = lamp(1.0, 5.0);
        assert!(lamps.watch(&[fixed, lamp(2.0, 1.0)]));
        lamps.give(&[fixed, lamp(2.0, 1.0)], |lamp| *lamp == fixed);
        assert_eq!(lamps.given().0[0], [1, 0, 0, 0]);
        for frame in 0..SETTLED {
            let look = lamps.watch(&[fixed, lamp(2.0, frame as f32 + 2.0)]);
            assert_eq!((look, lamps.is_settled(1)), (frame + 1 == SETTLED, false), "{frame}");
        }
        assert!(lamps.is_settled(0));
        // Nobody has asked for the flame. The fixed one is given, so its change counts.
        assert!(lamps.watch(&[lamp(1.0, 0.0), lamp(2.0, 0.5)]) && !lamps.is_settled(0));
        let looks = (0..SETTLED).filter(|_| lamps.watch(&[lamp(1.0, 0.0), lamp(2.0, 0.5)])).count();
        assert!(looks == 1 && lamps.is_settled(0) && lamps.is_settled(1));
    }

    #[test]
    fn the_last_lamp_has_a_bit_and_no_other_one() {
        let mut lamps = Lamps::default();
        let all: Vec<_> = (0..MAX_LIGHTS + 5).map(|at| lamp(at as f32, 1.0)).collect();
        lamps.watch(&all);
        lamps.give(&all, |lamp| lamp.position[0] >= 1023.0);
        assert_eq!(lamps.given().0, [[0; 4], [0; 4], [0; 4], [0; 4], [0; 4], [0; 4], [0; 4], [0, 0, 0, 1 << 31]]);
        // Also with more lamps than there are bits.
        let other: Vec<_> = (0..MAX_LIGHTS + 5).map(|at| lamp(at as f32, 2.0)).collect();
        assert!(lamps.watch(&other));
    }

    #[test]
    fn light_of_the_probes_waits_for_the_last_one() {
        let mut lamps = Lamps::default();
        (0..EASES).for_each(|_| lamps.go_on(false));
        assert_eq!(lamps.given().1, 0.0);
        (0..30).for_each(|_| lamps.go_on(false));
        assert_eq!(lamps.given().1, 1.0);
        let mut before = 1.0;
        for _ in 0..30 {
            lamps.go_on(true);
            assert!(before - lamps.given().1 < 0.051, "it goes gently");
            before = lamps.given().1;
        }
        assert_eq!(before, 0.0);
    }

    #[test]
    fn lamps_of_another_system_are_the_same_ones() {
        let mut lamps = [lamp(1.0 + 1.0e-6, 5.0), lamp(3.0, 1.0)];
        as_now(&mut lamps, &[lamp(1.0, 5.0), lamp(3.0, 2.0)]);
        assert_eq!(lamps, [lamp(1.0, 5.0), lamp(3.0, 1.0)]);
    }
}
