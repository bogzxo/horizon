//! The pieces of one thing without a game, for an editor. Nothing breaks there and no tick runs, so it is said from outside how
//! far apart the pieces are.

use super::*;

/// What there is to know about the pieces of a thing before it breaks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look3D {
    pub pieces: usize,
    /// Metres across the shortest and the longest piece.
    pub shortest: f32,
    pub longest: f32,
    /// How many are so small that they fly off as splinters and don't lie around.
    pub splinters: usize,
    /// How much of the whole the largest piece is, from 0 to 1.
    pub largest: f32,
}

impl Pieces3D {
    /// Cuts this thing alone from now on, for a world without ticks, and puts the one before it together again. With `None`
    /// nothing is cut any more. The cooker does the work when it is asked for what the world collides with.
    pub fn look_at(world: &mut World, id: Option<EntityId>) {
        let before = world.resources.get::<Self>().and_then(|all| all.only);
        if before == id {
            return;
        }
        world.resources.remove::<Self>();
        if let Some(before) = before {
            // Also one that wasn't apart is drawn anew, as the picture has the mesh of its pieces.
            if let Some(breaks) = world.get_mut::<Breakable3D>(before) {
                breaks.broken = None;
            }
        }
        if id.is_some() {
            world.resources.insert(Self { only: id, ..Self::default() });
        }
    }

    /// Lays the pieces of the thing that is looked at apart, by this share of how far each one is from the middle. With 0 it is
    /// whole. Whether its pieces are there.
    pub fn lay_apart(world: &mut World, share: f32) -> bool {
        let Some((all, id)) = world.resources.get::<Self>().and_then(|all| Some((all, all.only?))) else { return false };
        let fragments = all.fragments(id).and_then(Result::ok);
        let Some((fragments, pose)) = fragments.zip(world_pose(world, id)).filter(|_| share > 0.0) else {
            let known = fragments.is_some();
            if world.get::<Breakable3D>(id).is_some_and(Breakable3D::is_broken)
                && let Some(breaks) = world.get_mut::<Breakable3D>(id)
            {
                breaks.broken = None;
            }
            return known;
        };
        let (low, high) = fragments.pieces.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), piece| {
            (low.min(piece.middle), high.max(piece.middle))
        });
        let middle = (low + high) * 0.5;
        let places = fragments.pieces.iter().map(|piece| PiecePlace3D {
            position: pose.position + pose.rotation * ((piece.middle - middle) * pose.scale * share),
            rotation: pose.rotation,
            size: 1.0,
        });
        let now: Vec<_> = places.collect();
        let apart = Broken { scale: pose.scale, share: 1.0, before: now.clone(), now };
        // Asking for it to change it counts as a change, and what is still doesn't have to be drawn again.
        let same = world.get::<Breakable3D>(id).is_none_or(|breaks| breaks.broken.as_deref() == Some(&apart));
        if !same && let Some(breaks) = world.get_mut::<Breakable3D>(id) {
            breaks.broken = Some(Box::new(apart));
        }
        true
    }

    /// What the thing that is looked at breaks into, or why it can't. `None` as long as nobody knows.
    pub fn looks(world: &World) -> Option<Result<Look3D, &str>> {
        let all = world.resources.get::<Self>()?;
        let id = all.only?;
        if all.nothing {
            return Some(Err("there is no block and no model beside it"));
        }
        let fragments = match all.fragments(id)? {
            Ok(fragments) => fragments,
            Err(why) => return Some(Err(why)),
        };
        let scale = world_pose(world, id)?.scale;
        let (longer, dust) = (fragments.longer(scale), fragments.dust(scale));
        let lengths = || fragments.pieces.iter().map(|piece| piece.length * longer);
        let volume: f32 = fragments.pieces.iter().map(|piece| piece.volume).sum();
        Some(Ok(Look3D {
            pieces: fragments.pieces.len(),
            shortest: lengths().fold(f32::INFINITY, f32::min),
            longest: lengths().fold(0.0, f32::max),
            splinters: lengths().filter(|length| *length <= dust).count(),
            largest: fragments.pieces.iter().map(|piece| piece.volume).fold(0.0, f32::max) / volume.max(f32::MIN_POSITIVE),
        }))
    }

    /// The cooked pieces of a thing, or why there are none. `None` as long as the cooker hasn't answered.
    fn fragments(&self, id: EntityId) -> Option<Result<&Fragments3D, &str>> {
        let thing = self.things.get(&id)?;
        let made = self.made.iter().find(|made| Arc::ptr_eq(&made.pieces, &thing.pieces))?;
        match made.cooked.as_ref()? {
            Ok(cooked) => cooked.shape.fragments().map(Ok),
            Err(why) => Some(Err(why.as_str())),
        }
    }

    /// The picture gets the pieces from here, and only looks at what has changed.
    pub(super) fn tell_the_picture(&mut self, world: &mut World) {
        self.dropped.clear();
        self.nothing = self.things.is_empty();
        for (id, thing) in &mut self.things {
            if !std::mem::replace(&mut thing.told, true) {
                world.get_mut::<Breakable3D>(*id);
            }
        }
    }
}
