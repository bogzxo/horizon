//! Worlds that are kept tick after tick, for a game that can go back in time.
//!
//! From one tick to the next most of a world stays as it was. A [`KeptWorld`] is a snapshot in short pieces, and those that
//! the one before it has as well are shared with it. What a component refers to and seldom changes, such as the pixels of
//! a picture, isn't in the pieces at all but on a [`Shelf`].
use std::sync::Arc;

use horizon_core::shelf::Shelf;

use crate::{SnapshotCodecs, SnapshotError, World};
use crate::snapshot::{Writer, decode_and_validate};

/// How long a piece is at most. It is written anew as a whole when one byte of it changes.
const PIECE: usize = 4096;
/// How many entities begin anew with a piece, so that one that takes more room than before doesn't move all behind it.
pub(crate) const ENTITIES: usize = 8;

/// A world at the end of a tick, as [`World::keep`] makes it. It belongs to that world and this run of the program, for one
/// that can be sent or saved see [`World::snapshot`].
#[derive(Clone)]
pub struct KeptWorld {
    /// The entities, [`ENTITIES`] in each part after the first, which has what is there once.
    entities: Vec<Part>,
    /// The order of the entities, and then each resource.
    rest: Vec<Part>,
    shelf: Shelf,
    len: usize,
}

type Part = Vec<Arc<[u8]>>;

/// Where the parts of a snapshot begin while it is written.
#[derive(Default)]
pub(crate) struct Parts {
    starts: Vec<usize>,
    entities: usize,
}

impl Parts {
    pub fn begin(&mut self, at: usize) {
        self.starts.push(at);
    }

    /// Says that all parts that began so far are of the entities.
    pub fn end_entities(&mut self) {
        self.entities = self.starts.len();
    }
}

fn part(bytes: &[u8], before: Option<&Part>) -> Part {
    let pieces = bytes.chunks(PIECE).enumerate();
    pieces
        .map(|(n, piece)| match before.and_then(|before| before.get(n)) {
            Some(same) if **same == *piece => same.clone(),
            _ => Arc::from(piece),
        })
        .collect()
}

impl KeptWorld {
    fn pieces(&self) -> impl Iterator<Item = &Arc<[u8]>> {
        self.entities.iter().chain(&self.rest).flatten()
    }

    /// How many bytes it has that `before` doesn't have.
    pub fn own_bytes(&self, before: &Self) -> usize {
        let theirs: std::collections::HashSet<_> = before.pieces().map(Arc::as_ptr).collect();
        self.pieces().filter(|piece| !theirs.contains(&Arc::as_ptr(piece))).map(|piece| piece.len()).sum()
    }

    /// How many bytes it has, with those that it shares.
    pub fn bytes(&self) -> usize {
        self.len
    }

    /// How many things its components refer to instead of having them in their bytes.
    pub fn shelf(&self) -> &Shelf {
        &self.shelf
    }
}

/// The passes a world went through since somebody last took them, for a history that plays ticks again.
///
/// A tick is known by its input. What an engine does between two of them isn't, and pictures come as fast as the computer
/// makes them, so whoever wants the same world once more has to know how long each of them was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Passes {
    /// The seconds each [`World::update`] was given.
    pub updates: Vec<f32>,
    /// How often [`World::fixed_update`] was called.
    pub fixed: u32,
    /// Whether something came in that a snapshot doesn't have, such as the collision shape of a model that is loaded now.
    pub is_given: bool,
}

impl World {
    /// Whether the passes are noted from now on. Nothing is noted otherwise.
    pub fn note_passes(&mut self, on: bool) {
        self.passes = on.then(|| self.passes.take().unwrap_or_default());
    }

    /// What was noted since the last call.
    pub fn take_passes(&mut self) -> Passes {
        self.passes.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Says that something came in from outside, see [`Passes::is_given`].
    pub fn note_given(&mut self) {
        if let Some(passes) = &mut self.passes {
            passes.is_given = true;
        }
    }

    /// Puts back what was taken, in place of what was noted since.
    pub fn put_passes(&mut self, passes: Passes) {
        if let Some(noted) = &mut self.passes {
            *noted = passes;
        }
    }

    /// What [`take_passes`](Self::take_passes) would give.
    pub fn passes(&self) -> Option<&Passes> {
        self.passes.as_ref()
    }

    /// Keeps the world at a tick boundary, under the same conditions as [`snapshot`](Self::snapshot). What hasn't changed
    /// since `before` is shared with it. `room` is only memory to write in, for the next call to use again.
    pub fn keep(
        &self,
        codecs: &SnapshotCodecs,
        room: &mut Vec<u8>,
        before: Option<&KeptWorld>,
    ) -> Result<KeptWorld, SnapshotError> {
        room.clear();
        let mut writer = Writer { out: std::mem::take(room), parts: Some(Parts::default()) };
        let (written, shelf) = Shelf::fill(|| self.write(codecs, &mut writer));
        let Writer { out, parts } = writer;
        *room = out;
        written?;

        let Parts { starts, entities } = parts.unwrap_or_default();
        let ends = starts.iter().skip(1).copied().chain([room.len()]);
        let ranges: Vec<_> = starts.iter().zip(ends).map(|(&start, end)| start..end).collect();
        let (first, last) = ranges.split_at(entities);
        let parts = |ranges: &[std::ops::Range<usize>], before: Option<&Vec<Part>>| {
            let known = |n| before.and_then(|before: &Vec<Part>| before.get(n));
            ranges.iter().enumerate().map(|(n, range)| part(&room[range.clone()], known(n))).collect()
        };
        Ok(KeptWorld {
            entities: parts(first, before.map(|before| &before.entities)),
            rest: parts(last, before.map(|before| &before.rest)),
            shelf,
            len: room.len(),
        })
    }

    /// Makes the world what it was when it was kept, as [`restore`](Self::restore) does with a snapshot.
    pub fn go_back(&mut self, kept: &KeptWorld, codecs: &SnapshotCodecs) -> Result<(), SnapshotError> {
        self.ensure_quiescent()?;
        let mut bytes = Vec::with_capacity(kept.len);
        kept.pieces().for_each(|piece| bytes.extend_from_slice(piece));
        let decoded = kept.shelf.open(|| decode_and_validate(&bytes, self.identity.0, codecs, true))?;
        self.replace_with(decoded, codecs);
        Ok(())
    }
}
