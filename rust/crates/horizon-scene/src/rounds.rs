//! Who has a turn when a pass goes over a world. Nearly everything in a large world stands still and does nothing, and what
//! a pass worked out for it before still holds. So a pass only goes to
//!
//! - who has changed since the last one, and the children of who gives them something else than before,
//! - who has a component that does something in this pass,
//! - and for [`World::capture_transforms`](crate::World::capture_transforms), who was somewhere else at one of the last two.
//!
//! All of these come in the order of the hierarchy, as if the pass went over everything.

use std::ops::ControlFlow;

use crate::{Entity, EntityId, Transform2D};

/// Somebody may have changed the entity.
pub(crate) const CHANGED: u8 = 1;
/// Its parent may give it something else.
pub(crate) const PARENT: u8 = 2;
/// It has a component that does something in `update`, in `fixed_update`, when it is drawn or when its drawing is kept for
/// later, or nobody has asked yet.
pub(crate) const UPDATE: u8 = 4;
pub(crate) const FIXED: u8 = 8;
pub(crate) const DRAW: u8 = 16;
/// The next capture makes a difference.
pub(crate) const CAPTURE: u8 = 32;
pub(crate) const HOLD: u8 = 64;
/// What a component can do.
pub(crate) const WORK: u8 = UPDATE | FIXED | DRAW | HOLD;

/// The reasons that have a row of bits. Every pass goes to those with the first.
const ROWS: [u8; 6] = [CHANGED | PARENT, UPDATE, FIXED, DRAW, CAPTURE, HOLD];
const NOWHERE: u32 = u32::MAX;

#[derive(Default)]
pub(crate) struct Rounds {
    /// By slot of the world, why it has a turn.
    why: Vec<u8>,
    /// By slot of the world, its place in the order.
    place: Vec<u32>,
    /// By place in the order, a bit for each that has a turn, once for each of [`ROWS`]. 64 places are next to each other.
    bits: Vec<[u64; ROWS.len()]>,
}

impl Rounds {
    /// The world has a slot more.
    pub(crate) fn grow(&mut self) {
        self.why.push(0);
        self.place.push(NOWHERE);
    }

    /// Nobody is in the slot any more.
    pub(crate) fn leave(&mut self, slot: usize) {
        (self.why[slot], self.place[slot]) = (0, NOWHERE);
    }

    /// Everybody has a turn in every pass, as in a world that nobody knows anything of.
    pub(crate) fn start_again(&mut self, slots: usize) {
        self.why.clear();
        self.why.resize(slots, !0);
        self.place.clear();
        self.place.resize(slots, NOWHERE);
    }

    /// The order was made again.
    pub(crate) fn arrange(&mut self, order: &[EntityId]) {
        self.bits.clear();
        self.bits.resize(order.len().div_ceil(64), [0; ROWS.len()]);
        for (place, id) in order.iter().enumerate() {
            self.place[id.index()] = place as u32;
            let why = self.why[id.index()];
            if why != 0 {
                self.put(place, why);
            }
        }
    }

    #[inline]
    fn put(&mut self, place: usize, why: u8) {
        if let Some(rows) = self.bits.get_mut(place / 64) {
            rows.iter_mut().zip(ROWS).for_each(|(row, of)| *row |= u64::from(why & of != 0) << (place % 64));
        }
    }

    #[inline]
    pub(crate) fn has(&self, slot: usize, why: u8) -> bool {
        self.why[slot] & why != 0
    }

    #[inline]
    pub(crate) fn add(&mut self, slot: usize, why: u8) {
        if self.why[slot] & why != why {
            self.why[slot] |= why;
            // Before the order is made again the place is that in the old one, or there is none.
            self.put(self.place[slot] as usize, why);
        }
    }

    /// `why` holds all or none of the reasons of a row.
    #[inline]
    pub(crate) fn done(&mut self, slot: usize, why: u8) {
        if self.why[slot] & why == 0 {
            return;
        }
        self.why[slot] &= !why;
        let place = self.place[slot] as usize;
        if let Some(rows) = self.bits.get_mut(place / 64) {
            rows.iter_mut().zip(ROWS).for_each(|(row, of)| *row &= !(u64::from(why & of != 0) << (place % 64)));
        }
    }

    /// The first place from `from` on that has a turn in the pass for `why`.
    pub(crate) fn next(&self, from: usize, why: u8) -> Option<usize> {
        let own = ROWS.iter().position(|reasons| *reasons == why).unwrap_or(0);
        let mut skipped = !0 << (from % 64);
        let found = (from / 64..self.bits.len()).try_for_each(|word| {
            let rows = &self.bits[word];
            let bits = (rows[0] | rows[own]) & std::mem::replace(&mut skipped, !0);
            if bits == 0 {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(word * 64 + bits.trailing_zeros() as usize)
            }
        });
        found.break_value()
    }
}

/// What the children of an entity go by, to the bit: -0 isn't 0 here, and a number that is none is itself.
pub(crate) struct Given(Transform2D, bool, bool);

impl Given {
    pub(crate) fn by(entity: &Entity) -> Self {
        Self(entity.resolved, entity.active, entity.shown)
    }

    pub(crate) fn is(&self, entity: &Entity) -> bool {
        (self.1, self.2) == (entity.active, entity.shown) && same(&self.0, &entity.resolved)
    }
}

fn bits(pose: &Transform2D) -> ([u32; 8], u32) {
    let Transform2D { position, rotation, scale, size, z_offset, epoch, .. } = *pose;
    ([position.x, position.y, rotation, scale.x, scale.y, size.x, size.y, z_offset].map(f32::to_bits), epoch)
}

/// Whether two poses are the same to the bit.
pub(crate) fn same(a: &Transform2D, b: &Transform2D) -> bool {
    bits(a) == bits(b) && (a.origin, a.inherit_parent) == (b.origin, b.inherit_parent)
}
