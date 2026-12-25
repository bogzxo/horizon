//! What has happened to the world in this tick, for all who answer to it: rings on water, spray, dust, sounds and fire.

use glam::Vec3;

use crate::MadeOf;

/// The most of them in a tick. Of more the strongest stay.
pub const MOST_HAPPENINGS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Step,
    /// Something that hits something else.
    Blow,
    /// Something that comes into water or leaves it.
    Splash,
    Break,
    Explosion,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Happening {
    pub what: What,
    pub place: Vec3,
    /// Metres from the middle to where it ends.
    pub size: f32,
    /// Newton seconds of a blow, and what comes closest to that for the others.
    pub strength: f32,
    /// Of what was hit.
    pub made_of: MadeOf,
}

/// A list that is new in each tick. It is a resource, and it isn't saved, because nothing in the next tick depends on it.
#[derive(Clone, Debug, Default)]
pub struct Happenings(Vec<Happening>);

impl Happenings {
    pub fn tell(&mut self, one: Happening) {
        if !(one.strength > 0.0 && one.place.is_finite()) {
            return;
        }
        if self.0.len() < MOST_HAPPENINGS {
            self.0.push(one);
            return;
        }
        let weakest = self.0.iter_mut().min_by(|a, b| a.strength.total_cmp(&b.strength));
        if let Some(weakest) = weakest.filter(|weakest| weakest.strength < one.strength) {
            *weakest = one;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Happening> {
        self.0.iter()
    }

    /// Before a new tick tells its own.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_stay() {
        let mut all = Happenings::default();
        let blow = |strength| Happening { what: What::Blow, place: Vec3::ZERO, size: 0.1, strength, made_of: MadeOf::Wood };
        for strength in 0..=MOST_HAPPENINGS as u32 + 10 {
            all.tell(blow(strength as f32));
        }
        all.tell(blow(f32::NAN));
        assert_eq!(all.iter().count(), MOST_HAPPENINGS);
        assert_eq!(all.iter().map(|one| one.strength).fold(f32::MAX, f32::min), 11.0);
    }
}
