//! What has happened to the world in this tick, for all who answer to it: rings on water, spray, dust, sounds and fire.

use std::collections::VecDeque;

use glam::Vec3;
use horizon_scene::{Context, EntityId};

use crate::{SurfaceType, turns};

/// The most of them in a tick. Of more the strongest stay.
pub const MOST_HAPPENINGS: usize = 256;
/// How many are kept for a picture, which may come after several ticks.
const KEPT: usize = 2 * MOST_HAPPENINGS;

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
    pub made_of: SurfaceType,
    /// What was hit, and what hit it.
    pub on: Option<EntityId>,
    pub by: Option<EntityId>,
}

/// What has happened, a list that is new in each tick. It is a resource, and it is only there when somebody wants to know. It
/// isn't saved, because it is empty between two ticks.
#[derive(Clone, Debug, Default)]
pub struct Happenings {
    now: Vec<Happening>,
    /// Those of the last ticks, for whoever draws or sounds them.
    past: VecDeque<Happening>,
    /// How many there ever were in `past`.
    count: u64,
}

impl Happenings {
    /// Whoever wants to know calls it in a tick. From then on others tell what they do.
    pub fn listen(ctx: &mut Context<'_>) {
        ctx.resources.get_or_default::<Self>();
        ctx.commands.every_fixed::<Self>(turns::OVER, |world, _| {
            if let Some(all) = world.resources.get_mut::<Self>() {
                all.pass();
            }
        });
    }

    pub fn tell(&mut self, one: Happening) {
        if !(one.strength > 0.0 && one.place.is_finite()) {
            return;
        }
        if self.now.len() < MOST_HAPPENINGS {
            self.now.push(one);
            return;
        }
        let weakest = self.now.iter_mut().min_by(|a, b| a.strength.total_cmp(&b.strength));
        if let Some(weakest) = weakest.filter(|weakest| weakest.strength < one.strength) {
            *weakest = one;
        }
    }

    /// What only the end of a tick shows, after all that a game does in it. It is for the picture and the sound alone, and
    /// [`iter`](Self::iter) never has it.
    pub fn tell_late(&mut self, one: Happening) {
        if one.strength > 0.0 && one.place.is_finite() {
            self.count += 1;
            self.past.push_back(one);
            self.past.drain(..self.past.len().saturating_sub(KEPT));
        }
    }

    /// Those of this tick so far. What a game does goes by them.
    pub fn iter(&self) -> impl Iterator<Item = &Happening> {
        self.now.iter()
    }

    /// Those since the last time that the same `seen` was given, from all ticks that are over. Only for what is seen and heard,
    /// because it goes by the frames.
    pub fn since(&self, seen: &mut u64) -> impl Iterator<Item = &Happening> {
        let new = self.count.saturating_sub(std::mem::replace(seen, self.count));
        self.past.iter().skip(self.past.len().saturating_sub(usize::try_from(new).unwrap_or(usize::MAX)))
    }

    /// The game goes on from another time, and nothing of this one has happened there. Whoever looked at them before finds
    /// nothing twice afterwards.
    pub fn forget(&mut self) {
        self.now.clear();
        self.past.clear();
    }

    /// The tick is over.
    fn pass(&mut self) {
        self.count += self.now.len() as u64;
        self.past.extend(self.now.drain(..));
        self.past.drain(..self.past.len().saturating_sub(KEPT));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_stay() {
        let mut all = Happenings::default();
        let blow = |strength| Happening { what: What::Blow, place: Vec3::ZERO, size: 0.1, strength, made_of: SurfaceType::Wood, on: None, by: None };
        for strength in 0..=MOST_HAPPENINGS as u32 + 10 {
            all.tell(blow(strength as f32));
        }
        all.tell(blow(f32::NAN));
        assert_eq!(all.iter().count(), MOST_HAPPENINGS);
        assert_eq!(all.iter().map(|one| one.strength).fold(f32::MAX, f32::min), 11.0);
    }
    #[test]
    fn a_game_that_went_back_begins_with_nothing() {
        let mut all = Happenings::default();
        let blow = |strength| Happening { what: What::Blow, place: Vec3::ZERO, size: 0.1, strength, made_of: SurfaceType::Wood, on: None, by: None };
        let mut seen = 0;
        all.tell(blow(1.0));
        all.pass();
        assert_eq!(all.since(&mut seen).count(), 1);
        // One that no picture has shown yet, and one of a tick that failed on its way.
        all.tell(blow(2.0));
        all.pass();
        all.tell(blow(3.0));
        all.forget();
        assert!(all.iter().next().is_none() && all.since(&mut seen).next().is_none());
        all.tell(blow(4.0));
        all.pass();
        assert_eq!(all.since(&mut seen).map(|one| one.strength).collect::<Vec<_>>(), [4.0]);
    }

    #[test]
    fn a_picture_sees_what_several_ticks_told() {
        let mut all = Happenings::default();
        let blow = |strength| Happening { what: What::Blow, place: Vec3::ZERO, size: 0.1, strength, made_of: SurfaceType::Wood, on: None, by: None };
        let mut seen = 0;
        for tick in 1..=3 {
            all.tell(blow(tick as f32));
            assert_eq!(all.iter().count(), 1);
            all.pass();
        }
        assert_eq!(all.iter().count(), 0);
        assert_eq!(all.since(&mut seen).map(|one| one.strength).collect::<Vec<_>>(), [1.0, 2.0, 3.0]);
        assert_eq!(all.since(&mut seen).count(), 0);
        all.tell(blow(4.0));
        all.pass();
        assert_eq!(all.since(&mut seen).count(), 1);
        all.tell_late(blow(5.0));
        assert_eq!((all.iter().count(), all.since(&mut seen).count()), (0, 1), "the tick is over");
    }
}
