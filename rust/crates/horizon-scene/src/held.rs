//! Held frames: what a world drew at one moment, kept after the world moves on.
//!
//! [`World::hold_frame`] records, for every entity that took part at that moment, its place in
//! the hierarchy, its pose pair for interpolation and, for each component that took part, the
//! immutable payload the component chose to keep (see [`Component::capture`]). The frame does
//! not borrow the world and does not look anything up in it when it is drawn: components that are
//! removed, switched off or moved later, and entities that are destroyed, change nothing in a
//! frame already held, and holding or dropping a frame runs no callbacks on any component.
//!
//! Nothing here runs unless a host asks for a frame. A world that is never held pays nothing.
use crate::rounds::HOLD;
use crate::{Component, ComponentId, DrawContext, EntityId, Resources, Transform2D, World};
use horizon_core::threading::Blendable;
use std::{
    any::{Any, TypeId},
    cell::Cell,
    fmt,
    rc::Rc,
};

/// What a component sees while its drawing is being kept for a held frame.
pub struct CaptureContext<'a> {
    pub entity: EntityId,
    pub component: ComponentId,
    /// The entity's resolved world transform at this moment. The frame keeps the pose pair
    /// itself and passes the interpolated pose to [`Captured`] when it is drawn.
    pub transform: Transform2D,
    pub resources: &'a Resources,
    /// As in [`Context`](crate::Context).
    pub(crate) kind: TypeId,
    pub(crate) idle: Cell<bool>,
}

/// The immutable payload a component keeps for a held frame: what to draw, with everything it
/// needs copied or shared in at capture time. It is drawn with the pose the frame held, not the
/// entity's current one, and it outlives the component that made it.
///
/// A component whose state does not change between captures can return clones of one payload,
/// which share it. The payload lives until the last frame holding it is dropped.
#[derive(Clone)]
pub struct Captured(Rc<dyn Fn(&mut DrawContext<'_>)>);

impl Captured {
    pub fn new(draw: impl Fn(&mut DrawContext<'_>) + 'static) -> Self {
        Self(Rc::new(draw))
    }
    pub fn draw(&self, ctx: &mut DrawContext<'_>) {
        (self.0)(ctx)
    }
}

impl fmt::Debug for Captured {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Captured(..)")
    }
}

/// The pose of one entity at a held moment: the pair of transforms the previous and the latest
/// capture left, and whether they may be blended (they are not across a snap).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldPose {
    previous: Transform2D,
    current: Transform2D,
    blends: bool,
}

impl HeldPose {
    pub(crate) fn still(transform: Transform2D) -> Self {
        Self {
            previous: transform,
            current: transform,
            blends: false,
        }
    }
    pub(crate) fn pair(previous: Transform2D, current: Transform2D) -> Self {
        Self {
            previous,
            current,
            blends: true,
        }
    }
    pub fn previous(&self) -> Transform2D {
        self.previous
    }
    pub fn current(&self) -> Transform2D {
        self.current
    }
    pub fn blends(&self) -> bool {
        self.blends
    }
    /// The transform shown `alpha` of the way from the previous pose to the current one. Across
    /// a snap there is nothing to blend and the current pose is shown.
    pub fn at(&self, alpha: f32) -> Transform2D {
        if self.blends {
            Blendable::blend(self.previous, self.current, alpha.clamp(0.0, 1.0))
        } else {
            self.current
        }
    }
}

#[derive(Clone, Debug)]
struct HeldMember {
    id: EntityId,
    parent: Option<EntityId>,
    /// One past the last member of this entity's subtree, in the pre-order of `members`.
    end: u32,
    shown: bool,
    pose: HeldPose,
    parts: (u32, u32),
}

#[derive(Clone, Debug)]
struct HeldPart {
    component: ComponentId,
    draw: Option<Captured>,
}

/// A moment of a world, kept: hierarchy, poses and what each taking part component chose to
/// draw, in the order the world draws them. Made by [`World::hold_frame`], drawn by
/// [`HeldFrame::draw`] any number of times and independent of every other held frame and of the
/// world. A frame lives until it is dropped, which releases every payload only it still shared.
#[derive(Clone, Debug, Default)]
pub struct HeldFrame {
    members: Vec<HeldMember>,
    parts: Vec<HeldPart>,
    open: Vec<u32>,
}

impl HeldFrame {
    pub fn new() -> Self {
        Self::default()
    }
    /// The number of entities that took part.
    pub fn len(&self) -> usize {
        self.members.len()
    }
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }
    /// The number of components that took part, with or without a payload.
    pub fn component_count(&self) -> usize {
        self.parts.len()
    }
    /// Drops every payload and member. The buffers stay, for [`World::hold_frame_into`].
    pub fn clear(&mut self) {
        self.members.clear();
        self.parts.clear();
        self.open.clear();
    }
    /// Where the buffers live and how big they are, to see that a warm hold reuses them.
    #[cfg(test)]
    pub(crate) fn buffers(&self) -> [(usize, usize); 3] {
        [
            (self.members.as_ptr() as usize, self.members.capacity()),
            (self.parts.as_ptr() as usize, self.parts.capacity()),
            (self.open.as_ptr() as usize, self.open.capacity()),
        ]
    }
    fn position(&self, id: EntityId) -> Option<usize> {
        self.members.iter().position(|m| m.id == id)
    }
    /// Entities that took part, parents before children, in the order they are drawn.
    pub fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.members.iter().map(|m| m.id)
    }
    /// Whether the entity took part: it, and every ancestor, was enabled when the frame was held.
    pub fn was_captured(&self, id: EntityId) -> bool {
        self.position(id).is_some()
    }
    /// Whether the component took part: it was set up and switched on, on an entity that was
    /// shown, when the frame was held. It did so whether or not it kept a payload.
    pub fn was_component_captured(&self, id: ComponentId) -> bool {
        self.components_of(id.owner).any(|c| c == id)
    }
    /// The parent the entity had when the frame was held, `None` inside for a root, `None`
    /// outside when the entity did not take part.
    pub fn parent_of(&self, id: EntityId) -> Option<Option<EntityId>> {
        self.position(id).map(|i| self.members[i].parent)
    }
    /// The children that took part, in the order they had then.
    pub fn children_of(&self, id: EntityId) -> HeldChildren<'_> {
        match self.position(id) {
            Some(i) => HeldChildren {
                frame: self,
                next: i + 1,
                end: self.members[i].end as usize,
            },
            None => HeldChildren {
                frame: self,
                next: 0,
                end: 0,
            },
        }
    }
    /// The components that took part on the entity, in the order they were added then.
    pub fn components_of(&self, id: EntityId) -> impl Iterator<Item = ComponentId> + '_ {
        let range = self
            .position(id)
            .map(|i| self.members[i].parts)
            .map_or(0..0, |(a, b)| a as usize..b as usize);
        self.parts[range].iter().map(|p| p.component)
    }
    /// The pose pair the entity had when the frame was held.
    pub fn pose_of(&self, id: EntityId) -> Option<HeldPose> {
        self.position(id).map(|i| self.members[i].pose)
    }
    /// The transform the entity is drawn with at `alpha`.
    pub fn transform(&self, id: EntityId, alpha: f32) -> Option<Transform2D> {
        self.pose_of(id).map(|p| p.at(alpha))
    }
    /// Draws what was held, in the order the world draws, with the held poses blended at `alpha`.
    /// Each payload is called with the entity that owned it when the frame was held, an identity
    /// to read and not a handle to look up: it may be gone by now. `resources` are the host's, as
    /// for a live draw, and are not held. Nothing in the world is called or changed.
    pub fn draw<T: Any>(&self, resources: &Resources, frame: &mut T, alpha: f32) {
        for m in &self.members {
            if !m.shown {
                continue;
            }
            let mut ctx = DrawContext {
                entity: m.id,
                transform: m.pose.at(alpha),
                resources,
                frame,
                kind: std::any::TypeId::of::<()>(),
                idle: false,
            };
            let (start, end) = m.parts;
            for part in &self.parts[start as usize..end as usize] {
                if let Some(draw) = &part.draw {
                    draw.draw(&mut ctx);
                }
            }
        }
    }
}

/// The children of an entity in a [`HeldFrame`]: those that took part, as they stood then.
pub struct HeldChildren<'a> {
    frame: &'a HeldFrame,
    next: usize,
    end: usize,
}

impl Iterator for HeldChildren<'_> {
    type Item = EntityId;
    fn next(&mut self) -> Option<EntityId> {
        if self.next >= self.end {
            return None;
        }
        let member = &self.frame.members[self.next];
        self.next = member.end as usize;
        Some(member.id)
    }
}

fn index(n: usize) -> u32 {
    u32::try_from(n).expect("too many entities or components to hold")
}

impl World {
    /// Holds the world as it is now, for drawing later. Call it after [`World::capture_transforms`]
    /// to hold the pose pair of that tick. Entities that are not enabled in their hierarchy are
    /// not held, and neither are components that are switched off or not set up yet. Hidden
    /// entities are held without components. Each component is asked once for the payload it
    /// wants to keep ([`Component::capture`]), and none runs again for this frame.
    pub fn hold_frame(&mut self) -> HeldFrame {
        let mut held = HeldFrame::new();
        self.hold_frame_into(&mut held);
        held
    }

    /// Like [`World::hold_frame`], into a frame already made, replacing what it held and keeping
    /// its buffers. A host that keeps a ring of older frames holds without allocating once
    /// the ring is warm. If a component panics the frame is left empty.
    pub fn hold_frame_into(&mut self, held: &mut HeldFrame) {
        self.initialize_all();
        self.settle_all();
        let mut members = std::mem::take(&mut held.members);
        let mut parts = std::mem::take(&mut held.parts);
        let mut open = std::mem::take(&mut held.open);
        members.clear();
        parts.clear();
        open.clear();
        for i in 0..self.order.len() {
            let id = self.order[i];
            if !self.resolve(id) {
                continue;
            }
            let e = self.entity(id).unwrap();
            let pose = self.pose(id).unwrap_or(HeldPose::still(e.resolved));
            while let Some(&top) = open.last() {
                if e.parent == Some(members[top as usize].id) {
                    break;
                }
                members[top as usize].end = index(members.len());
                open.pop();
            }
            let start = index(parts.len());
            if e.shown {
                for b in &e.components {
                    if b.initialized && b.enabled {
                        let ctx = CaptureContext {
                            entity: id,
                            component: b.id,
                            transform: pose.current(),
                            resources: &self.resources,
                            kind: b.type_id,
                            idle: Cell::new(false),
                        };
                        parts.push(HeldPart {
                            component: b.id,
                            draw: Component::capture(&*b.value, &ctx),
                        });
                    }
                }
            }
            open.push(index(members.len()));
            members.push(HeldMember {
                id,
                parent: e.parent,
                end: 0,
                shown: e.shown,
                pose,
                parts: (start, index(parts.len())),
            });
        }
        let len = index(members.len());
        for top in open.drain(..) {
            members[top as usize].end = len;
        }
        held.members = members;
        held.parts = parts;
        held.open = open;
    }

    /// Like [`World::hold_frame`], for a host that only wants to draw it: the frame has in it those that keep something
    /// and nobody else, each as if it stood alone. It draws the same. What the world has besides them costs nothing here.
    pub fn hold_drawn(&mut self) -> HeldFrame {
        let mut held = HeldFrame::new();
        self.initialize_all();
        self.begin();
        let mut next = 0;
        while let Some(place) = self.rounds.next(next, HOLD) {
            next = place + 1;
            let Some(id) = self.at_place(place) else { continue };
            if !self.settle(id) || !self.rounds.has(id.index(), HOLD) {
                continue;
            }
            let e = self.entity(id).unwrap();
            if !e.shown {
                continue;
            }
            let pose = self.pose(id).unwrap_or(HeldPose::still(e.resolved));
            let start = index(held.parts.len());
            let mut busy = false;
            for b in e.components.iter().filter(|b| b.initialized && b.enabled) {
                let ctx = CaptureContext {
                    entity: id,
                    component: b.id,
                    transform: pose.current(),
                    resources: &self.resources,
                    kind: b.type_id,
                    idle: Cell::new(false),
                };
                let draw = Component::capture(&*b.value, &ctx);
                busy |= !ctx.idle.get();
                if draw.is_some() {
                    held.parts.push(HeldPart { component: b.id, draw });
                }
            }
            let parts = (start, index(held.parts.len()));
            if parts.0 != parts.1 {
                let end = index(held.members.len() + 1);
                held.members.push(HeldMember { id, parent: None, end, shown: true, pose, parts });
            }
            if !busy {
                self.rounds.done(id.index(), HOLD);
            }
        }
        held
    }

    /// The pose pair of a live entity: the last two captures when they may be blended, else the
    /// latest capture, else where the entity is now.
    pub(crate) fn pose(&self, id: EntityId) -> Option<HeldPose> {
        let s = self.slots.get(id.index())?;
        if self.identity.0 != id.world || s.generation != id.generation || s.entity.is_none() {
            return None;
        }
        if s.curr.valid && s.prev.valid && s.curr.epoch == s.prev.epoch {
            return Some(HeldPose::pair(s.prev.value, s.curr.value));
        }
        if s.curr.valid {
            return Some(HeldPose::still(s.curr.value));
        }
        self.transform(id).map(HeldPose::still)
    }
}
