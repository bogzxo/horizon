//! Entities and components with deterministic, parent-first callbacks.
//! A world owns components. Handles survive reallocation, and a destroyed
//! entity's handle can never address a replacement in the same slot.
mod changes;
mod held;
mod history;
mod rounds;
mod snapshot;
mod transform;
mod transform3d;
use changes::ChangeLog;
use rounds::{CAPTURE, CHANGED, DRAW, FIXED, Given, PARENT, Rounds, UPDATE, WORK, same};
use glam::{Affine3, Vec2};
pub use changes::{Holders, SeenChanges};
pub use held::{CaptureContext, Captured, HeldChildren, HeldFrame, HeldPose};
pub use history::{KeptWorld, Passes};
pub use horizon_core::shelf;
pub use snapshot::{decode_snapshot_state, encode_snapshot_state,
    MAX_COLLECTION_LEN, MAX_PAYLOAD_BYTES, MAX_SNAPSHOT_BYTES, MAX_TAG_BYTES, SnapshotCodecs,
    SnapshotError, WorldSnapshot,
};
use std::{
    any::{Any, TypeId},
    collections::{HashMap, VecDeque},
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
};
pub use transform::Transform2D;
pub use transform3d::{Resolved, Transform3D};
use transform3d::Pose;

/// The local spatial state of an entity. A nonspatial entity can still own components and children.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spatial {
    None,
    D2(Transform2D),
    D3(Transform3D),
}

static IDENTITY_2D: Transform2D = Transform2D {
    position: Vec2::ZERO, rotation: 0.0, scale: Vec2::ONE, size: Vec2::ONE,
    origin: horizon_core::Origin::Center, z_offset: 0.0, inherit_parent: true, epoch: 0,
};


#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct EntityId {
    world: u64,
    slot: u32,
    generation: u32,
}
impl EntityId {
    pub fn index(self) -> usize {
        self.slot as usize
    }
    pub fn generation(self) -> u32 {
        self.generation
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ComponentId {
    pub owner: EntityId,
    sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HierarchyError {
    MissingEntity,
    Cycle,
    /// The same entity was named twice in one batch.
    Duplicate,
    /// An entity that was to be removed from a parent is not its child.
    NotAChild,
}
impl std::fmt::Display for HierarchyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingEntity => "entity is no longer alive",
            Self::Cycle => "the new parent is a descendant of the entity",
            Self::Duplicate => "an entity is named twice",
            Self::NotAChild => "the entity isn't a child of this parent",
        })
    }
}
impl std::error::Error for HierarchyError {}

/// What [`World::require`] could not find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingComponent {
    /// The entity itself is gone.
    Entity,
    Component {
        entity: String,
        wanted: &'static str,
        /// The short type names of the entity's components, in order.
        has: Vec<&'static str>,
    },
}
impl std::fmt::Display for MissingComponent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity => f.write_str("entity is no longer alive"),
            Self::Component {
                entity,
                wanted,
                has,
            } => {
                write!(f, "'{entity}' has no {wanted}. Available: ")?;
                if has.is_empty() {
                    f.write_str("none")
                } else {
                    f.write_str(&has.join(", "))
                }
            }
        }
    }
}
impl std::error::Error for MissingComponent {}

/// `my_game::combat::Health` as `Health` (generic arguments are kept: `Wrapper<Health>`).
fn short_type_name(full: &'static str) -> &'static str {
    let head = full.split('<').next().unwrap_or(full);
    let start = head.rfind("::").map_or(0, |i| i + 2);
    &full[start..]
}

/// What [`World::subtree`] walks.
pub struct Subtree<'a> {
    world: &'a World,
    stack: IdStack,
}
impl Iterator for Subtree<'_> {
    type Item = EntityId;
    fn next(&mut self) -> Option<EntityId> {
        let id = self.stack.pop()?;
        if let Some(e) = self.world.entity(id) {
            for &child in e.children.iter().rev() {
                self.stack.push(child);
            }
        }
        Some(id)
    }
}
/// A stack that keeps its first entries inline and only allocates past them.
struct IdStack {
    inline: [EntityId; 32],
    len: usize,
    spill: Vec<EntityId>,
}
impl Default for IdStack {
    fn default() -> Self {
        Self {
            inline: [EntityId {
                world: 0,
                slot: 0,
                generation: 0,
            }; 32],
            len: 0,
            spill: Vec::new(),
        }
    }
}
impl IdStack {
    fn push(&mut self, id: EntityId) {
        if self.len < self.inline.len() && self.spill.is_empty() {
            self.inline[self.len] = id;
            self.len += 1;
        } else {
            self.spill.push(id);
        }
    }
    fn pop(&mut self) -> Option<EntityId> {
        if let Some(id) = self.spill.pop() {
            return Some(id);
        }
        self.len = self.len.checked_sub(1)?;
        Some(self.inline[self.len])
    }
}

/// Typed resources owned by a world or application, including non-Send web handles.
#[derive(Default)]
pub struct Resources(HashMap<TypeId, Kept>);

/// A resource with the name of its type, for messages about it.
struct Kept {
    name: &'static str,
    value: Box<dyn Any>,
}

impl Kept {
    fn new<T: Any>(value: T) -> Self {
        Self { name: std::any::type_name::<T>(), value: Box::new(value) }
    }
}

impl Resources {
    pub fn insert<T: Any>(&mut self, value: T) -> Option<T> {
        self.0
            .insert(TypeId::of::<T>(), Kept::new(value))
            .and_then(|v| v.value.downcast().ok().map(|v| *v))
    }
    pub fn get<T: Any>(&self) -> Option<&T> {
        self.0.get(&TypeId::of::<T>())?.value.downcast_ref()
    }
    pub fn get_mut<T: Any>(&mut self) -> Option<&mut T> {
        self.0.get_mut(&TypeId::of::<T>())?.value.downcast_mut()
    }
    pub fn get_or_default<T: Any + Default>(&mut self) -> &mut T {
        self.0
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Kept::new(T::default()))
            .value
            .downcast_mut()
            .expect("type id agrees with resource")
    }
    pub fn contains<T: Any>(&self) -> bool {
        self.0.contains_key(&TypeId::of::<T>())
    }
    pub fn remove<T: Any>(&mut self) -> Option<T> {
        self.0
            .remove(&TypeId::of::<T>())?
            .value
            .downcast()
            .ok()
            .map(|v| *v)
    }
}

type Command = Box<dyn FnOnce(&mut World)>;
/// Structural edits take effect at the end of the current callback. A new
/// component is initialized before its first turn, even when added by another
/// component's initializer.
#[derive(Default)]
pub struct Commands(VecDeque<Command>, VecDeque<FixedCommand>, Vec<Standing>);

/// What runs at the end of every fixed tick.
#[derive(Clone, Copy)]
struct Standing {
    key: TypeId,
    turn: u32,
    run: fn(&mut World, f32),
}

struct FixedCommand {
    key: TypeId,
    explicit: bool,
    observe: bool,
    run: Command,
}
impl Commands {
    /// Schedule one operation per resource type at the end of the fixed tick.
    /// An explicit driver takes precedence over a fallback in either visit order.
    /// The first request of equal priority wins.
    pub fn after_fixed<T: Any>(&mut self, explicit: bool, f: impl FnOnce(&mut World) + 'static) {
        self.schedule_fixed(TypeId::of::<T>(), explicit, false, Box::new(f));
    }

    /// From now on runs `f` at the end of every fixed tick, before what [`after_fixed`](Self::after_fixed) was asked for.
    /// Those with a lower `turn` run first, whoever asked first, and of the same one those that asked first.
    /// An explicit driver of the same type takes its place in the ticks it comes in. Nobody has to ask again, so a
    /// component that would do nothing else can [`rest`](Context::rest), until the world is emptied or goes back to a
    /// snapshot. Then every component has its turns again.
    pub fn every_fixed<T: Any>(&mut self, turn: u32, f: fn(&mut World, f32)) {
        let key = TypeId::of::<T>();
        if !self.2.iter().any(|standing| standing.key == key) {
            let place = self.2.partition_point(|standing| standing.turn <= turn);
            self.2.insert(place, Standing { key, turn, run: f });
        }
    }

    /// Runs once after fixed operations that modify simulation state, such as physics.
    pub fn observe_fixed<T: Any>(&mut self, f: impl FnOnce(&mut World) + 'static) {
        self.schedule_fixed(TypeId::of::<T>(), false, true, Box::new(f));
    }

    fn schedule_fixed(&mut self, key: TypeId, explicit: bool, observe: bool, run: Command) {
        if let Some(entry) = self.1.iter_mut().find(|entry| entry.key == key && entry.observe == observe) {
            if explicit && !entry.explicit {
                entry.explicit = true;
                entry.run = run;
            }
            return;
        }
        let entry = FixedCommand { key, explicit, observe, run };
        if observe {
            self.1.push_back(entry);
        } else {
            let index = self.1.iter().position(|entry| entry.observe).unwrap_or(self.1.len());
            self.1.insert(index, entry);
        }
    }

    pub fn defer(&mut self, f: impl FnOnce(&mut World) + 'static) {
        self.0.push_back(Box::new(f))
    }
    pub fn destroy(&mut self, id: EntityId) {
        self.defer(move |w| {
            w.destroy(id);
        })
    }
    pub fn remove(&mut self, id: ComponentId) {
        self.defer(move |w| {
            w.remove(id);
        })
    }
    pub fn add(&mut self, id: EntityId, component: impl Component) {
        self.defer(move |w| {
            w.add(id, component);
        })
    }
    /// Moves a component to another entity at the end of the callback, see
    /// [`World::move_component`].
    pub fn move_component(&mut self, id: ComponentId, new_owner: EntityId) {
        self.defer(move |w| {
            w.move_component(id, new_owner);
        })
    }
    pub fn send<T: Any>(&mut self, id: EntityId, message: T) {
        self.defer(move |w| w.send(id, &message))
    }
    /// Defers a world-scoped operation on resource `R` via [`World::with_resource`],
    /// avoiding resource aliasing when invoked from component callbacks.
    pub fn with_resource<R: Any>(&mut self, f: impl FnOnce(&mut World, &mut R) + 'static) {
        self.defer(move |w| {
            let _ = w.with_resource::<R, _>(f);
        });
    }
}

pub struct Context<'a> {
    pub entity: EntityId,
    pub component: ComponentId,
    pub parent: Option<EntityId>,
    /// The local 2D pose. For a 3D entity it is the identity, and what is written to it is dropped.
    pub transform: &'a mut Transform2D,
    /// The local 3D pose, of a 3D entity.
    pub transform3d: Option<&'a mut Transform3D>,
    pub resources: &'a mut Resources,
    pub commands: &'a mut Commands,
    parent_resolved: Option<Transform2D>,
    /// Worked out for a 3D entity only.
    parent_matrix: Affine3,
    before: &'a [Binding],
    after: &'a [Binding],
    entity_name: &'a str,
    /// The kind of the component, and whether it has said that it does nothing here.
    kind: TypeId,
    idle: bool,
}
impl Context<'_> {
    /// Says in `update` or `fixed_update` that the component does nothing in this callback from now on. It is called again
    /// after a component of the entity was added, moved here or switched on, and in a world that went back to a snapshot.
    /// As long as another component of the entity does something in the callback, this one is called as well.
    pub fn rest(&mut self) {
        self.idle = true;
    }
    pub fn destroy(&mut self) {
        self.commands.destroy(self.entity)
    }
    pub fn remove_self(&mut self) {
        self.commands.remove(self.component)
    }
    /// Returns this entity's resolved world transform, composing its current local
    /// `transform` onto its parent's resolved world transform without reallocating.
    pub fn world_transform(&self) -> Transform2D {
        match self.parent_resolved {
            Some(parent) => self.transform.under(parent),
            None => *self.transform,
        }
    }
    /// Returns this entity's resolved world-space position.
    pub fn world_position(&self) -> Vec2 {
        self.world_transform().position
    }
    /// Returns the resolved world transform of this entity's parent, if any.
    pub fn parent_transform(&self) -> Option<Transform2D> {
        self.parent_resolved
    }
    /// Where a 3D entity is in the world, by its `transform3d` as it is now. `None` for any other.
    pub fn world_matrix(&self) -> Option<Affine3> {
        let local = self.transform3d.as_ref()?;
        Some(self.parent_matrix * local.matrix())
    }
    /// Sets this entity's local `transform.position` so its resolved world position
    /// equals `position`, preserving `inherit_parent` and snapping interpolation.
    pub fn set_world_position(&mut self, position: Vec2) {
        let local = match self.parent_resolved {
            Some(parent) if self.transform.inherit_parent => {
                parent.inverse_transform_point(position)
            }
            _ => position,
        };
        self.transform.position = local;
        self.transform.snap();
    }

    /// Looks up another component of the same entity by type.
    ///
    /// The currently executing component is excluded to avoid aliasing. This makes it safe to
    /// call during initialize/update/ixed_update/message while &mut self is active.
    /// If multiple components of the same type exist, the first match in entity component order
    /// (excluding the current component) is returned.
    pub fn get<T: Component>(&self) -> Option<&T> {
        self.before
            .iter()
            .find_map(Binding::get)
            .or_else(|| self.after.iter().find_map(Binding::get))
    }

    /// Like [Self::get], but returns a C#-style diagnostic when missing.
    pub fn require<T: Component>(&self) -> Result<&T, MissingComponent> {
        self.get::<T>().ok_or_else(|| MissingComponent::Component {
            entity: self.entity_name.to_owned(),
            wanted: short_type_name(std::any::type_name::<T>()),
            has: self
                .before
                .iter()
                .chain(self.after.iter())
                .map(|b| short_type_name(b.type_name))
                .collect(),
        })
    }

    /// Component infos for other components on the same entity (excluding the currently executing
    /// component). Order is entity component order.
    pub fn sibling_component_infos(&self) -> impl Iterator<Item = ComponentInfo> + '_ {
        self.before
            .iter()
            .chain(self.after.iter())
            .map(Binding::info)
    }
}
pub struct DrawContext<'a> {
    pub entity: EntityId,
    pub transform: Transform2D,
    pub resources: &'a Resources,
    pub frame: &'a mut dyn Any,
    /// As in [`Context`].
    pub(crate) kind: TypeId,
    pub(crate) idle: bool,
}
pub trait Component: Any {
    /// Effective enabled state changed after initialization, including through an ancestor.
    /// Removal sends a final false before removed if still active.
    fn active_changed(&mut self, _owner: EntityId, _resources: &mut Resources, _active: bool) {}

    fn initialize(&mut self, _ctx: &mut Context<'_>) {}
    /// Once a frame. A component that leaves this, [`fixed_update`](Self::fixed_update) or [`draw`](Self::draw) as it is
    /// here costs nothing there, however many of them a world has.
    fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        // Not so when another component passes its own turn on to this one.
        ctx.idle = Any::type_id(self) == ctx.kind;
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        ctx.idle = Any::type_id(self) == ctx.kind;
    }
    /// Whether `update` and `fixed_update` change neither this component nor anything else on
    /// its entity. [`World::changed`] then does not count them as a change. The default is no.
    fn stays_as_it_is(&self) -> bool {
        false
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        ctx.idle = Any::type_id(self) == ctx.kind;
    }
    fn message(&mut self, _ctx: &mut Context<'_>, _message: &dyn Any) {}
    /// Keeps what this component draws for a held frame ([`World::hold_frame`]): an immutable
    /// payload that owns or shares everything it needs, so the frame can draw it after this
    /// component has been removed, switched off or changed. Called once per held frame for a
    /// component that is set up and on, on a shown entity. `None`, the default, keeps nothing:
    /// the component still counts as having taken part in the frame but draws nothing from it.
    /// A component that leaves this as it is here costs nothing in [`World::hold_drawn`].
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        ctx.idle.set(Any::type_id(self) == ctx.kind);
        None
    }
    fn removed(&mut self, _owner: EntityId, _resources: &mut Resources) {}
}
/// What a world knows about a component without asking for its type: which handle it is,
/// the concrete type it was added as, and whether it is switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentInfo {
    pub id: ComponentId,
    /// The `TypeId` of the concrete component, the `T` of `World::add::<T>`.
    pub type_id: TypeId,
    /// `std::any::type_name` of the concrete component, a full path such as
    /// `my_game::Walker`. It is for people to read, its form is not promised.
    pub type_name: &'static str,
    /// Whether the component takes part in updates and drawing (`World::set_enabled`).
    pub enabled: bool,
    /// Whether its `initialize` has run.
    pub initialized: bool,
}
struct Binding {
    active: bool,
    id: ComponentId,
    value: Box<dyn Component>,
    type_id: TypeId,
    type_name: &'static str,
    enabled: bool,
    initialized: bool,
}
impl Binding {
    fn sync_active(&mut self, resources: &mut Resources, owner_active: bool) {
        let active = self.enabled && owner_active;
        if self.initialized && self.active != active {
            self.active = active;
            self.value.active_changed(self.id.owner, resources, active);
        }
    }
    fn info(&self) -> ComponentInfo {
        ComponentInfo {
            id: self.id,
            type_id: self.type_id,
            type_name: self.type_name,
            enabled: self.enabled,
            initialized: self.initialized,
        }
    }
    fn get<T: Component>(&self) -> Option<&T> {
        (&*self.value as &dyn Any).downcast_ref()
    }
    fn get_mut<T: Component>(&mut self) -> Option<&mut T> {
        (&mut *self.value as &mut dyn Any).downcast_mut()
    }
}
pub struct Entity {
    pub name: String,
    /// What it can be told by, each once. None for most.
    pub tags: Vec<String>,
    pub enabled: bool,
    pub visible: bool,
    spatial: Pose,
    parent: Option<EntityId>,
    children: Vec<EntityId>,
    components: Vec<Binding>,
    resolved: Transform2D,
    active: bool,
    shown: bool,
}
impl Entity {
    fn new(name: String) -> Self {
        Self {
            name,
            tags: vec![],
            enabled: true,
            visible: true,
            spatial: Pose::D2(Transform2D::default()),
            parent: None,
            children: vec![],
            components: vec![],
            resolved: Transform2D::default(),
            active: true,
            shown: true,
        }
    }
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|own| own == tag)
    }
    pub fn spatial(&self) -> Spatial {
        self.spatial.get()
    }

    /// The local 2D pose, the identity for an entity that has none.
    pub fn transform(&self) -> &Transform2D {
        match &self.spatial {
            Pose::None | Pose::D3(_) => &IDENTITY_2D,
            Pose::D2(transform) => transform,
        }
    }

    /// Editing a local transform gives a nonspatial entity a 2D pose. A 3D entity keeps its 3D
    /// pose: it gives an identity to write to, and what is written is dropped.
    pub fn transform_mut(&mut self) -> &mut Transform2D {
        if matches!(self.spatial, Pose::None) {
            self.spatial = Pose::D2(Transform2D::default());
        }
        match &mut self.spatial {
            Pose::D2(transform) => transform,
            Pose::D3(pose) => {
                pose.flat = Transform2D::default();
                &mut pose.flat
            }
            Pose::None => unreachable!(),
        }
    }
    pub fn parent(&self) -> Option<EntityId> {
        self.parent
    }
    pub fn children(&self) -> &[EntityId] {
        &self.children
    }
    pub fn get<T: Component>(&self) -> Option<&T> {
        self.components.iter().find_map(Binding::get)
    }
    pub fn get_mut<T: Component>(&mut self) -> Option<&mut T> {
        self.components.iter_mut().find_map(Binding::get_mut)
    }
    pub fn components<T: Component>(&self) -> impl Iterator<Item = &T> {
        self.components.iter().filter_map(Binding::get)
    }
    /// The [`components`](Self::components) of a type that are switched on.
    pub fn enabled_components<T: Component>(&self) -> impl Iterator<Item = &T> {
        self.components.iter().filter(|b| b.enabled).filter_map(Binding::get)
    }
    pub fn component_ids(&self) -> impl Iterator<Item = ComponentId> + '_ {
        self.components.iter().map(|b| b.id)
    }
    /// Every component of this entity in the order they were added, with its type and
    /// whether it is on, for tools that look at components without knowing their types.
    pub fn component_infos(&self) -> impl Iterator<Item = ComponentInfo> + '_ {
        self.components.iter().map(Binding::info)
    }
}
#[derive(Clone, Copy, Debug, Default)]
struct TransformSample {
    value: Transform2D,
    epoch: u32,
    valid: bool,
}

struct Slot {
    generation: u32,
    /// The pass of [`World::advance`] that last gave this entity its turn.
    visited: u32,
    entity: Option<Entity>,
    prev: TransformSample,
    curr: TransformSample,
}
#[derive(Clone, Copy)]
enum Phase<'a> {
    Initialize,
    Update(f32),
    Fixed(f32),
    Message(&'a dyn Any),
}
struct WorldIdentity(u64);

/// See [`World::population`]. The default is that of no world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Population {
    world: u64,
    count: u64,
}

impl Default for WorldIdentity {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}
#[derive(Default)]
pub struct World {
    identity: WorldIdentity,
    slots: Vec<Slot>,
    free: Vec<u32>,
    roots: Vec<EntityId>,
    order: Vec<EntityId>,
    order_dirty: bool,
    /// Since the order was last asked for there was a capture. It used to have the order made again, and a snapshot still
    /// says so, for its bytes stay as they are.
    captured: bool,
    /// Something changed the order of the hierarchy while a pass was running.
    restructured: bool,
    pass: u32,
    active_depth: u32,
    commands_flushed_in_advance: bool,
    next: u64,
    /// The last number that [`World::changed`] gave, and what it gives for each slot. Not in the slots,
    /// because who asks goes over all of them.
    changes: u64,
    changed: Vec<u64>,
    /// For [`World::population`].
    population: u64,
    /// For [`World::changes_since`].
    log: ChangeLog,
    /// Only for a history that plays ticks again.
    passes: Option<Passes>,
    rounds: Rounds,
    /// Commands of a callback are running.
    flushing: bool,
    /// For tests, every pass goes over everything.
    #[cfg(test)]
    thorough: bool,
    waiting: VecDeque<ComponentId>,
    commands: Commands,
    pub resources: Resources,
}
impl World {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Another one after an entity came or went or the world went back to a snapshot, and never that of another world. As long
    /// as it stays the same, [`iter`](Self::iter) gives the same entities.
    pub fn population(&self) -> Population {
        Population { world: self.identity.0, count: self.population }
    }
    pub fn roots(&self) -> &[EntityId] {
        &self.roots
    }
    pub fn spawn(&mut self, name: impl Into<String>) -> EntityId {
        let slot = self.free.pop().unwrap_or_else(|| {
            let index = u32::try_from(self.slots.len()).expect("too many entities");
            self.slots.push(Slot {
                generation: 0,
                visited: 0,
                entity: None,
                prev: TransformSample::default(),
                curr: TransformSample::default(),
            });
            self.changed.push(0);
            self.log.grow();
            self.rounds.grow();
            index
        });
        let s = &mut self.slots[slot as usize];
        let id = EntityId {
            world: self.identity.0,
            slot,
            generation: s.generation,
        };
        s.entity = Some(Entity::new(name.into()));
        self.population += 1;
        s.prev = TransformSample::default();
        s.curr = TransformSample::default();
        self.note_change(id);
        self.roots.push(id);
        self.order_dirty = true;
        id
    }
    pub fn spawn_child(
        &mut self,
        parent: EntityId,
        name: impl Into<String>,
    ) -> Result<EntityId, HierarchyError> {
        if !self.contains(parent) {
            return Err(HierarchyError::MissingEntity);
        }
        let child = self.spawn(name);
        self.set_parent_inner(child, Some(parent), false)?;
        Ok(child)
    }
    pub fn entity(&self, id: EntityId) -> Option<&Entity> {
        self.slots
            .get(id.index())
            .filter(|s| id.world == self.identity.0 && s.generation == id.generation)?
            .entity
            .as_ref()
    }
    pub fn entity_mut(&mut self, id: EntityId) -> Option<&mut Entity> {
        if self.slots.get(id.index())?.generation != id.generation || id.world != self.identity.0 {
            return None;
        }
        self.changes += 1;
        self.changed[id.index()] = self.changes;
        self.log.note(id.index());
        self.rounds.add(id.index(), CHANGED);
        if self.flushing {
            self.wake_below(id);
        }
        self.slots[id.index()].entity.as_mut()
    }
    /// A number that is another one after anybody could have changed the entity itself, its own
    /// pose or one of its components, so who remembers it need not compare them. It says nothing
    /// about its parent, nor about what a component changes behind a shared reference. Going
    /// back to a snapshot counts as a change of every entity.
    pub fn changed(&self, id: EntityId) -> Option<u64> {
        let slot = self.slots.get(id.index())?;
        (id.world == self.identity.0 && slot.generation == id.generation && slot.entity.is_some())
            .then(|| self.changed[id.index()])
    }
    fn note_change(&mut self, id: EntityId) {
        self.changes += 1;
        self.changed[id.index()] = self.changes;
        self.log.note(id.index());
        self.rounds.add(id.index(), CHANGED);
        if self.flushing {
            self.wake_below(id);
        }
    }
    /// A callback has changed `id`, which may have had its turn. Who is below it and still has one sees that at once.
    fn wake_below(&mut self, id: EntityId) {
        let mut below = IdStack::default();
        below.push(id);
        while let Some(id) = below.pop() {
            let children = self.slots.get(id.index()).and_then(|slot| slot.entity.as_ref()).map(Entity::children);
            for &child in children.unwrap_or_default() {
                self.rounds.add(child.index(), PARENT);
                below.push(child);
            }
        }
    }
    pub fn contains(&self, id: EntityId) -> bool {
        self.entity(id).is_some()
    }
    pub fn iter(&self) -> impl Iterator<Item = (EntityId, &Entity)> {
        self.slots.iter().enumerate().filter_map(|(slot, s)| {
            Some((
                EntityId {
                    world: self.identity.0,
                    slot: slot as u32,
                    generation: s.generation,
                },
                s.entity.as_ref()?,
            ))
        })
    }
    pub fn find(&self, name: &str) -> Option<EntityId> {
        self.iter().find(|(_, e)| e.name == name).map(|(i, _)| i)
    }
    pub fn find_by_tag(&self, tag: &str) -> Option<EntityId> {
        self.iter().find(|(_, e)| e.has_tag(tag)).map(|(i, _)| i)
    }
    pub fn entities_with_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = EntityId> + 'a {
        self.iter()
            .filter(move |(_, e)| e.has_tag(tag))
            .map(|(i, _)| i)
    }
    pub fn parent_of(&self, id: EntityId) -> Option<Option<EntityId>> {
        self.entity(id).map(|e| e.parent)
    }
    pub fn children_of(&self, id: EntityId) -> Option<&[EntityId]> {
        self.entity(id).map(|e| e.children.as_slice())
    }
    pub fn add<T: Component>(&mut self, owner: EntityId, component: T) -> Option<ComponentId> {
        let id = ComponentId {
            owner,
            sequence: self.next,
        };
        self.entity_mut(owner)?.components.push(Binding {
            id,
            active: true,
            value: Box::new(component),
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            enabled: true,
            initialized: false,
        });
        self.next += 1;
        self.waiting.push_back(id);
        self.rounds.add(owner.index(), WORK);
        Some(id)
    }
    pub fn get<T: Component>(&self, id: EntityId) -> Option<&T> {
        self.entity(id)?.get()
    }
    pub fn get_mut<T: Component>(&mut self, id: EntityId) -> Option<&mut T> {
        self.entity_mut(id)?.get_mut()
    }
    pub fn component<T: Component>(&self, id: ComponentId) -> Option<&T> {
        self.entity(id.owner)?
            .components
            .iter()
            .find(|b| b.id == id)?
            .get()
    }
    pub fn component_mut<T: Component>(&mut self, id: ComponentId) -> Option<&mut T> {
        self.entity_mut(id.owner)?
            .components
            .iter_mut()
            .find(|b| b.id == id)?
            .get_mut()
    }
    /// What the world knows of a component, or `None` when it is gone.
    pub fn component_info(&self, id: ComponentId) -> Option<ComponentInfo> {
        self.entity(id.owner)?
            .components
            .iter()
            .find(|b| b.id == id)
            .map(Binding::info)
    }
    /// Whether a component is switched on, or `None` when it is gone. The counterpart of
    /// [`set_enabled`](Self::set_enabled).
    pub fn is_enabled(&self, id: ComponentId) -> Option<bool> {
        self.component_info(id).map(|info| info.enabled)
    }
    /// `root` (unless `include_self` is false) and everything under it: each entity before
    /// its children, children in their order. Nothing is allocated for trees up to a few
    /// dozen entities wide on the walk's frontier.
    pub fn subtree(&self, root: EntityId, include_self: bool) -> Subtree<'_> {
        let mut stack = IdStack::default();
        if let Some(e) = self.entity(root) {
            if include_self {
                stack.push(root);
            } else {
                for &child in e.children.iter().rev() {
                    stack.push(child);
                }
            }
        }
        Subtree { world: self, stack }
    }
    /// Every `T` on `root` and the entities under it, in the order of [`subtree`](Self::subtree)
    /// and, on one entity, the order the components were added. Appended to `out`, which is the
    /// caller's to clear and keep; the number found is returned. Disabled components and
    /// entities are included.
    pub fn find_components<'a, T: Component>(
        &'a self,
        root: EntityId,
        include_self: bool,
        out: &mut Vec<&'a T>,
    ) -> usize {
        let before = out.len();
        for id in self.subtree(root, include_self) {
            if let Some(e) = self.entity(id) {
                out.extend(e.components::<T>());
            }
        }
        out.len() - before
    }
    /// The first `T` of an entity, or an error that says what the entity has instead.
    pub fn require<T: Component>(&self, id: EntityId) -> Result<&T, MissingComponent> {
        let entity = self.entity(id).ok_or(MissingComponent::Entity)?;
        entity.get().ok_or_else(|| MissingComponent::Component {
            entity: entity.name.clone(),
            wanted: short_type_name(std::any::type_name::<T>()),
            has: entity
                .components
                .iter()
                .map(|b| short_type_name(b.type_name))
                .collect(),
        })
    }
    pub fn query<T: Component>(&self) -> impl Iterator<Item = (EntityId, &T)> {
        self.iter()
            .flat_map(|(id, e)| e.components::<T>().map(move |v| (id, v)))
    }
    /// All matching pairs on each entity, in slot and component insertion order.
    pub fn query2<A: Component, B: Component>(&self) -> impl Iterator<Item = (EntityId, &A, &B)> {
        self.iter().flat_map(|(id, entity)| {
            entity.components::<A>().flat_map(move |a| entity.components::<B>().map(move |b| (id, a, b)))
        })
    }

    /// All matching triples on each entity, in slot and component insertion order.
    pub fn query3<A: Component, B: Component, C: Component>(&self) -> impl Iterator<Item = (EntityId, &A, &B, &C)> {
        self.query2::<A, B>().flat_map(|(id, a, b)| {
            self.entity(id).into_iter().flat_map(move |entity| {
                entity.components::<C>().map(move |c| (id, a, b, c))
            })
        })
    }

    /// Visit a mutable A and an immutable B on the same entity. Never aliases a binding,
    /// even if A and B are the same type. Visits the first distinct B for each A.
    pub fn visit_pairs_mut<A: Component, B: Component>(&mut self, mut visit: impl FnMut(EntityId, &mut A, &B)) {
        let world = self.identity.0;
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let id = EntityId { world, slot: index as u32, generation: slot.generation };
            let Some(entity) = &mut slot.entity else { continue };
            for index in 0..entity.components.len() {
                let (before, rest) = entity.components.split_at_mut(index);
                let (current, after) = rest.split_first_mut().unwrap();
                if let Some(a) = current.get_mut::<A>()
                    && let Some(b) = before.iter().chain(after.iter()).find_map(Binding::get::<B>)
                {
                    self.changes += 1;
                    self.changed[id.index()] = self.changes;
                    self.log.note(id.index());
                    self.rounds.add(id.index(), CHANGED);
                    visit(id, a, b);
                }
            }
        }
    }

    pub fn set_enabled(&mut self, id: ComponentId, enabled: bool) -> bool {
        let Some(b) = self
            .entity_mut(id.owner)
            .and_then(|e| e.components.iter_mut().find(|b| b.id == id))
        else {
            return false;
        };
        b.enabled = enabled;
        self.rounds.add(id.owner.index(), WORK);
        let active = self.hierarchy_enabled(id.owner);
        let e = self.slots[id.owner.index()].entity.as_mut().unwrap();
        if let Some(b) = e.components.iter_mut().find(|b| b.id == id) {
            b.sync_active(&mut self.resources, active);
        }
        true
    }
    pub fn remove(&mut self, id: ComponentId) -> bool {
        let Some(e) = self.entity_mut(id.owner) else {
            return false;
        };
        let Some(i) = e.components.iter().position(|b| b.id == id) else {
            return false;
        };
        let mut b = e.components.remove(i);
        let mut panic = None;
        guarded(&mut panic, || b.sync_active(&mut self.resources, false));
        guarded(&mut panic, || {
            b.value.removed(id.owner, &mut self.resources)
        });
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        true
    }
    /// Takes a component off its entity and puts it on `new_owner`, as the same value with a
    /// new handle (which is returned). It leaves the old owner like a removed component
    /// would, without `removed` (it is not going away): if it was on it gets
    /// `active_changed(false)` first. On the new owner it is set up again before its first
    /// turn, `initialize` and then, if it is on there, `active_changed(true)`, so a listener
    /// sees the two alternate. It runs in no pass until then, and its turn in the order of
    /// the new owner's components is last. `None` when the component or the new owner is
    /// gone. Moving a component to the entity it is on changes nothing and returns its handle.
    pub fn move_component(&mut self, id: ComponentId, new_owner: EntityId) -> Option<ComponentId> {
        if !self.contains(new_owner) {
            return None;
        }
        let e = self.entity_mut(id.owner)?;
        let i = e.components.iter().position(|b| b.id == id)?;
        if id.owner == new_owner {
            return Some(id);
        }
        let mut b = e.components.remove(i);
        let mut panic = None;
        guarded(&mut panic, || b.sync_active(&mut self.resources, false));
        let new_id = ComponentId {
            owner: new_owner,
            sequence: self.next,
        };
        self.next += 1;
        b.id = new_id;
        // A component that was set up has just been told it is off (or already was), so it is
        // told "on" again where it is switched on. One that was not has not been told anything.
        b.initialized = false;
        self.entity_mut(new_owner)?.components.push(b);
        self.waiting.push_back(new_id);
        self.rounds.add(new_owner.index(), WORK);
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
        Some(new_id)
    }
    fn siblings(&mut self, parent: Option<EntityId>) -> &mut Vec<EntityId> {
        match parent {
            None => &mut self.roots,
            Some(id) => &mut self.entity_mut(id).expect("parent alive").children,
        }
    }
    pub fn set_parent(
        &mut self,
        id: EntityId,
        parent: Option<EntityId>,
    ) -> Result<(), HierarchyError> {
        self.set_parent_inner(id, parent, true)
    }
    /// `reorders` says whether a pass that is running should walk the new order, which a
    /// brand new entity (nothing in it has run) does not need.
    fn set_parent_inner(
        &mut self,
        id: EntityId,
        parent: Option<EntityId>,
        reorders: bool,
    ) -> Result<(), HierarchyError> {
        let old = self.entity(id).ok_or(HierarchyError::MissingEntity)?.parent;
        if old == parent {
            return Ok(());
        }
        let mut p = parent;
        while let Some(a) = p {
            if a == id {
                return Err(HierarchyError::Cycle);
            }
            p = self.entity(a).ok_or(HierarchyError::MissingEntity)?.parent;
        }
        self.siblings(old).retain(|&s| s != id);
        self.siblings(parent).push(id);
        let e = self.entity_mut(id).unwrap();
        e.parent = parent;
        if let Pose::D2(transform) = &mut e.spatial { transform.snap(); }
        self.invalidate_transform_samples(id);
        if self
            .entity(id)
            .is_some_and(|e| !e.components.is_empty() || !e.children.is_empty())
        {
            self.sync_subtree(id);
        }
        self.order_dirty = true;
        self.restructured |= reorders;
        Ok(())
    }
    /// Moves `child` to position `index` among its parent's children (the end when `index` is
    /// past it). The change is seen by a pass that is running. `false` when `child` is gone
    /// or has no parent, where the order of the roots is not something to change.
    pub fn reorder_child(&mut self, child: EntityId, index: usize) -> bool {
        let Some(parent) = self.entity(child).and_then(|e| e.parent) else {
            return false;
        };
        let siblings = &mut self.entity_mut(parent).expect("parent alive").children;
        let Some(at) = siblings.iter().position(|&s| s == child) else {
            return false;
        };
        siblings.remove(at);
        let index = index.min(siblings.len());
        siblings.insert(index, child);
        self.order_dirty = true;
        self.restructured = true;
        true
    }
    /// Makes every entity of `children` a child of `parent`, after the ones it has, in the
    /// order given. All of it is checked first and nothing changes when any of it is refused:
    /// a missing entity, an entity named twice, `parent` itself or one of its ancestors.
    /// Children it already has keep their place.
    pub fn adopt_children(
        &mut self,
        parent: EntityId,
        children: &[EntityId],
    ) -> Result<(), HierarchyError> {
        self.replace_children(parent, &[], children)
    }
    /// Takes `remove` out of `parent`'s children (they become roots, still alive) and makes
    /// `add` its last children, in the order given. All of it is checked first and nothing
    /// changes when any of it is refused: a missing entity, an entity named twice, an
    /// entity of `remove` that is not a child of `parent`, an entity of `add` that is also
    /// in `remove`, `parent` itself or one of its ancestors.
    pub fn replace_children(
        &mut self,
        parent: EntityId,
        remove: &[EntityId],
        add: &[EntityId],
    ) -> Result<(), HierarchyError> {
        if !self.contains(parent) {
            return Err(HierarchyError::MissingEntity);
        }
        for (i, &id) in remove.iter().enumerate() {
            let e = self.entity(id).ok_or(HierarchyError::MissingEntity)?;
            if e.parent != Some(parent) {
                return Err(HierarchyError::NotAChild);
            }
            if remove[..i].contains(&id) {
                return Err(HierarchyError::Duplicate);
            }
        }
        for (i, &id) in add.iter().enumerate() {
            if !self.contains(id) {
                return Err(HierarchyError::MissingEntity);
            }
            if add[..i].contains(&id) || remove.contains(&id) {
                return Err(HierarchyError::Duplicate);
            }
            let mut up = Some(parent);
            while let Some(a) = up {
                if a == id {
                    return Err(HierarchyError::Cycle);
                }
                up = self.entity(a).and_then(|e| e.parent);
            }
        }
        for &id in remove {
            self.set_parent(id, None)?;
        }
        for &id in add {
            self.set_parent(id, Some(parent))?;
        }
        Ok(())
    }
    pub fn destroy(&mut self, id: EntityId) -> bool {
        let Some(parent) = self.entity(id).map(|e| e.parent) else {
            return false;
        };
        self.siblings(parent).retain(|&s| s != id);
        let mut subtree = vec![id];
        let mut i = 0;
        while i < subtree.len() {
            let children = self.entity(subtree[i]).unwrap().children();
            subtree.extend_from_slice(children);
            i += 1;
        }
        let mut panic = None;
        for id in subtree.into_iter().rev() {
            let s = &mut self.slots[id.index()];
            let entity = s.entity.take().expect("no cycles");
            s.generation = s.generation.wrapping_add(1);
            s.prev = TransformSample::default();
            s.curr = TransformSample::default();
            self.free.push(id.slot);
            self.population += 1;
            self.log.note(id.index());
            self.rounds.leave(id.index());
            for mut b in entity.components {
                // One component's panic does not leave the others, or the rest of the
                // subtree, without their last callbacks. The first panic is raised at the end.
                guarded(&mut panic, || b.sync_active(&mut self.resources, false));
                guarded(&mut panic, || b.value.removed(id, &mut self.resources));
            }
        }
        if let Some(panic) = panic {
            self.order_dirty = true;
            resume_unwind(panic);
        }
        self.order_dirty = true;
        true
    }
    pub fn clear(&mut self) {
        let mut panic = None;
        while let Some(&id) = self.roots.last() {
            guarded(&mut panic, || {
                self.destroy(id);
            });
        }
        self.waiting.clear();
        self.commands.0.clear();
        self.commands.1.clear();
        self.commands.2.clear();
        self.order.clear();
        if let Some(panic) = panic {
            resume_unwind(panic);
        }
    }
    pub fn transform(&self, id: EntityId) -> Option<Transform2D> {
        // Most entities have nothing to compose, and need no path to be laid out for them.
        let entity = self.entity(id)?;
        let local = *entity.transform();
        if entity.parent.is_none() || !local.inherit_parent {
            return Some(local);
        }
        // Resolve root first. Combining world scale and rotation separately
        // (as in Horizon) is not associative for a nonuniform parent scale.
        let mut path: [Transform2D; 32] = [Transform2D::default(); 32];
        let mut len = 0usize;
        let mut spill: Vec<Transform2D> = Vec::new();
        let mut current = Some(id);
        while let Some(next) = current {
            let entity = self.entity(next)?;
            if len < path.len() {
                path[len] = *entity.transform();
            } else {
                if spill.is_empty() {
                    spill.extend_from_slice(&path[..len]);
                }
                spill.push(*entity.transform());
            }
            len += 1;
            current = entity.parent.filter(|_| entity.transform().inherit_parent);
        }
        if len == 0 {
            return None;
        }
        let slice: &[Transform2D] = if spill.is_empty() {
            &path[..len]
        } else {
            &spill[..]
        };
        let mut it = slice.iter().rev();
        let mut acc = *it.next()?;
        for t in it {
            acc = t.under(acc);
        }
        Some(acc)
    }
    pub fn spatial(&self, id: EntityId) -> Option<Spatial> {
        self.entity(id).map(Entity::spatial)
    }

    /// Gives an entity a pose, or takes it away. Frames don't blend from where it was.
    pub fn set_spatial(&mut self, id: EntityId, spatial: Spatial) -> bool {
        let Some(entity) = self.entity_mut(id) else { return false };
        entity.spatial.set(spatial);
        self.invalidate_transform_samples(id);
        true
    }

    /// The local 2D pose, creating it if the entity had no spatial slot.
    pub fn transform_mut(&mut self, id: EntityId) -> Option<&mut Transform2D> {
        self.entity_mut(id).map(Entity::transform_mut)
    }

    pub fn world_position(&self, id: EntityId) -> Option<Vec2> {
        self.transform(id).map(|t| t.position)
    }
    /// `false` for an entity that is gone or in 3D, see [`set_world_matrix`](Self::set_world_matrix).
    pub fn set_world_position(&mut self, id: EntityId, position: Vec2) -> bool {
        let Some(e) = self.entity(id).filter(|e| e.transform3d().is_none()) else {
            return false;
        };
        let parent = e
            .parent
            .filter(|_| e.transform().inherit_parent)
            .and_then(|id| self.transform(id));
        let e = self.entity_mut(id).unwrap();
        let transform = e.transform_mut();
        transform.position = parent.map_or(position, |p| p.inverse_transform_point(position));
        transform.snap();
        self.invalidate_transform_samples(id);
        true
    }

    fn invalidate_transform_samples(&mut self, id: EntityId) {
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            let Some(s) = self.slots.get_mut(next.index()) else {
                continue;
            };
            if s.generation != next.generation {
                continue;
            }
            let epoch = s.curr.epoch.wrapping_add(1);
            s.prev = TransformSample {
                value: s.curr.value,
                epoch,
                valid: false,
            };
            s.curr.epoch = epoch;
            s.curr.valid = false;
            self.rounds.add(next.index(), PARENT | CAPTURE);
            if let Some(e) = &mut s.entity {
                if let Pose::D3(pose) = &mut e.spatial {
                    pose.forget_captures();
                    self.log.note(next.index());
                }
                stack.extend_from_slice(&e.children);
            }
        }
    }
    fn prepare(&mut self) {
        self.captured = false;
        if !self.order_dirty {
            return;
        }
        self.order.clear();
        let mut stack: Vec<_> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            self.order.push(id);
            stack.extend(self.entity(id).unwrap().children.iter().rev().copied());
        }
        self.rounds.arrange(&self.order);
        self.order_dirty = false;
    }
    pub fn hierarchy_enabled(&self, id: EntityId) -> bool {
        let mut next = Some(id);
        while let Some(owner) = next {
            let Some(entity) = self.entity(owner) else {
                return false;
            };
            if !entity.enabled {
                return false;
            }
            next = entity.parent;
        }
        true
    }
    /// Unlike direct edits to Entity::enabled, notify initialized descendants immediately.
    pub fn set_entity_enabled(&mut self, id: EntityId, enabled: bool) -> bool {
        let Some(entity) = self.entity_mut(id) else {
            return false;
        };
        entity.enabled = enabled;
        self.sync_subtree(id);
        true
    }
    fn sync_subtree(&mut self, id: EntityId) {
        let mut pending = vec![(id, self.hierarchy_enabled(id))];
        while let Some((owner, active)) = pending.pop() {
            self.note_change(owner);
            let e = self.slots[owner.index()].entity.as_mut().unwrap();
            e.active = active;
            for b in &mut e.components {
                b.sync_active(&mut self.resources, active);
            }
            for &child in self.entity(owner).unwrap().children() {
                pending.push((child, active && self.entity(child).unwrap().enabled));
            }
        }
    }
    fn resolve(&mut self, id: EntityId) -> bool {
        let Some(e) = self.entity(id) else {
            return false;
        };
        let parent_id = e.parent;
        let parent_state = parent_id
            .and_then(|p| self.entity(p))
            .map(|p| (p.resolved, p.active, p.shown));
        let parent_world = if self.commands_flushed_in_advance {
            parent_id.and_then(|p| self.transform(p))
        } else {
            parent_state.map(|(t, _, _)| t)
        };
        let enabled = self
            .commands_flushed_in_advance
            .then(|| self.hierarchy_enabled(id));
        let e = self.slots[id.index()].entity.as_mut().unwrap();
        let previous = e.active;
        e.resolved = *e.transform();
        e.active = e.enabled;
        e.shown = e.visible;
        if let Some((_, a, s)) = parent_state {
            if let Some(t) = parent_world {
                e.resolved = e.transform().under(t);
            }
            e.active &= a;
            e.shown &= s;
        }
        e.active = enabled.unwrap_or(e.active);
        let active = e.active;
        if previous != active {
            for b in &mut e.components {
                b.sync_active(&mut self.resources, active);
            }
            self.note_change(id);
        }
        active
    }
    /// [`resolve`](Self::resolve) for an entity that has a turn. Its children get one if it gives them something else.
    fn settle(&mut self, id: EntityId) -> bool {
        let slot = id.index();
        let Some(entity) = self.entity(id) else {
            return false;
        };
        if !self.rounds.has(slot, CHANGED | PARENT) {
            return entity.active;
        }
        let before = Given::by(entity);
        let active = self.resolve(id);
        let entity = self.slots[slot].entity.as_ref().unwrap();
        if self.rounds.has(slot, CHANGED) || !before.is(entity) {
            self.rounds.add(slot, CAPTURE);
            for &child in &entity.children {
                self.rounds.add(child.index(), PARENT);
            }
        }
        self.rounds.done(slot, CHANGED | PARENT);
        active
    }
    /// The entity at a place in the order, unless it is gone.
    fn at_place(&self, place: usize) -> Option<EntityId> {
        self.order.get(place).copied().filter(|id| self.contains(*id))
    }
    /// Before a pass, and before anybody reads what one leaves behind.
    fn begin(&mut self) {
        self.prepare();
        #[cfg(test)]
        if self.thorough {
            (0..self.slots.len()).for_each(|slot| self.rounds.add(slot, CHANGED | WORK | CAPTURE));
        }
    }
    /// Everybody's state follows from what they and their parents are now.
    pub(crate) fn settle_all(&mut self) {
        self.begin();
        let mut next = 0;
        while let Some(place) = self.rounds.next(next, CHANGED | PARENT) {
            next = place + 1;
            if let Some(id) = self.at_place(place) {
                self.settle(id);
            }
        }
    }
    /// Returns whether the component does something in this phase.
    fn dispatch(&mut self, id: EntityId, i: usize, phase: Phase<'_>) -> bool {
        let parent_id = self.slots[id.index()].entity.as_ref().unwrap().parent;
        let parent_resolved = parent_id.and_then(|p| {
            if self.commands_flushed_in_advance
                || !matches!(phase, Phase::Update(_) | Phase::Fixed(_))
            {
                self.transform(p)
            } else {
                self.entity(p).map(|pe| pe.resolved)
            }
        });
        let in_3d = self.entity(id).is_some_and(|e| e.transform3d().is_some());
        let parent_matrix = parent_id
            .filter(|_| in_3d)
            .and_then(|p| self.world_matrix(p))
            .unwrap_or(Affine3::IDENTITY);
        let e = self.slots[id.index()].entity.as_mut().unwrap();
        let entity_name = e.name.as_str();
        let parent = e.parent;
        let (before, rest) = e.components.split_at_mut(i);
        let (b, after) = rest.split_first_mut().unwrap();
        // Preserve the legacy callback's editable local pose without promoting a
        // nonspatial entity when the callback only reads it.
        let mut local = Transform2D::default();
        let (transform, transform3d) = match &mut e.spatial {
            Pose::None => (&mut local, None),
            Pose::D2(transform) => (transform, None),
            Pose::D3(pose) => (&mut local, Some(&mut pose.local)),
        };
        let mut ctx = Context {
            entity: id,
            component: b.id,
            parent,
            transform,
            transform3d,
            resources: &mut self.resources,
            commands: &mut self.commands,
            parent_resolved,
            parent_matrix,
            before,
            after,
            entity_name,
            kind: b.type_id,
            idle: false,
        };
        let quiet = matches!(phase, Phase::Update(_) | Phase::Fixed(_)) && b.value.stays_as_it_is();
        if !quiet {
            // Now, because the callback may panic.
            self.rounds.add(id.index(), CHANGED);
        }
        match phase {
            Phase::Initialize => {
                b.initialized = true;
                b.value.initialize(&mut ctx)
            }
            Phase::Update(dt) => b.value.update(&mut ctx, dt),
            Phase::Fixed(dt) => b.value.fixed_update(&mut ctx, dt),
            Phase::Message(value) => b.value.message(&mut ctx, value),
        }
        let idle = ctx.idle;
        if matches!(e.spatial, Pose::None) && local != Transform2D::default() {
            e.spatial = Pose::D2(local);
        }
        if !quiet && !idle {
            self.note_change(id);
        }
        !idle
    }
    fn flush(&mut self) {
        if !self.commands.0.is_empty() {
            self.commands_flushed_in_advance = true;
        }
        let outer = std::mem::replace(&mut self.flushing, self.active_depth > 0);
        while let Some(f) = self.commands.0.pop_front() {
            f(self)
        }
        self.flushing = outer;
    }
    /// Flushes any deferred [`Commands`] currently pending on this world.
    pub fn flush_commands(&mut self) {
        self.flush();
    }
    /// Temporarily removes resource `R` from `self.resources` so `f` may mutably access both
    /// `World` and `R` without aliasing, then restores `R` (unless `f` inserted a replacement)
    /// and flushes any commands queued during the scope.
    fn with_pass<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.active_depth += 1;
        let out = catch_unwind(AssertUnwindSafe(|| f(self)));
        self.active_depth -= 1;
        match out {
            Ok(value) => value,
            Err(panic) => resume_unwind(panic),
        }
    }
    pub fn with_resource<R: Any, T>(
        &mut self,
        f: impl FnOnce(&mut Self, &mut R) -> T,
    ) -> Option<T> {
        let mut res = self.resources.remove::<R>()?;
        // `res` goes back whatever `f` does, so a panic in it (caught by the host) does not
        // leave the world without the resource.
        self.active_depth += 1;
        let out = catch_unwind(AssertUnwindSafe(|| f(self, &mut res)));
        if !self.resources.contains::<R>() {
            self.resources.insert(res);
        }
        match out {
            Ok(out) => {
                let flushed = catch_unwind(AssertUnwindSafe(|| self.flush()));
                self.active_depth -= 1;
                if let Err(panic) = flushed {
                    resume_unwind(panic);
                }
                Some(out)
            }
            Err(panic) => {
                self.active_depth -= 1;
                resume_unwind(panic);
            }
        }
    }
    pub fn initialize_all(&mut self) {
        self.with_pass(Self::initialize_all_inner);
    }
    fn initialize_all_inner(&mut self) {
        while let Some(id) = self.waiting.pop_front() {
            if let Some(i) = self.entity(id.owner).and_then(|e| {
                e.components
                    .iter()
                    .position(|b| b.id == id && !b.initialized)
            }) {
                self.dispatch(id.owner, i, Phase::Initialize);
                let active = self.hierarchy_enabled(id.owner);
                let owner = self.slots[id.owner.index()].entity.as_mut().unwrap();
                if owner.active != active {
                    owner.active = active;
                    for b in &mut owner.components {
                        b.sync_active(&mut self.resources, active);
                    }
                } else {
                    owner.components[i].sync_active(&mut self.resources, active);
                }
                self.note_change(id.owner);
                self.rounds.add(id.owner.index(), WORK);
                self.flush();
            }
        }
    }
    /// Returns whether it has anything to do in this phase as long as nobody changes its components.
    fn visit(&mut self, id: EntityId, phase: Phase<'_>) -> bool {
        let mut busy = false;
        let end = self.next;
        let mut i = 0;
        while let Some(e) = self.entity(id) {
            let Some(b) = e.components.get(i) else { break };
            let key = b.id.sequence;
            if key >= end || !e.enabled {
                return true;
            }
            i += 1;
            if !b.enabled || !b.initialized {
                continue;
            }
            busy |= self.dispatch(id, i - 1, phase);
            if !self.commands.0.is_empty() {
                // They may do anything to it.
                busy = true;
                self.flush();
                let Some(entity) = self.entity(id) else { break };
                if !self.hierarchy_enabled(id) {
                    break;
                }
                i = entity.components.partition_point(|b| b.id.sequence <= key);
            }
        }
        busy
    }
    /// One pass over the hierarchy, parents before children, each entity at most once. The
    /// order is read from the world as it goes (a panic in a callback leaves it whole), and
    /// when a callback reparents or reorders entities the rest of the pass follows the new
    /// order, skipping those that already had their turn. Entities spawned during the pass
    /// have nothing set up yet and so do nothing until the next one. It only goes to those who have a turn.
    fn advance(&mut self, phase: Phase<'_>, work: u8) {
        self.with_pass(|this| {
            this.initialize_all_inner();
            this.begin();
            this.commands_flushed_in_advance = false;
            this.restructured = false;
            this.pass = this.pass.wrapping_add(1);
            if this.pass == 0 {
                for slot in &mut this.slots {
                    slot.visited = 0;
                }
                this.pass = 1;
            }
            let pass = this.pass;
            let mut next = 0;
            while let Some(place) = this.rounds.next(next, work) {
                next = place + 1;
                let id = this.order[place];
                match this.slots.get_mut(id.index()) {
                    Some(s) if s.generation == id.generation && s.entity.is_some() => {
                        if s.visited == pass {
                            continue;
                        }
                        s.visited = pass;
                    }
                    _ => continue,
                }
                if this.settle(id) && this.rounds.has(id.index(), work) {
                    if !this.visit(id, phase) {
                        this.rounds.done(id.index(), work);
                    }
                    this.settle(id);
                }
                if this.restructured {
                    this.restructured = false;
                    // Those that had nothing to do have had their turn as well. It is the slot that had it, so whoever was
                    // just made in the slot of one of them waits for the next pass.
                    for id in &this.order[..next] {
                        this.slots[id.index()].visited = pass;
                    }
                    this.prepare();
                    next = 0;
                }
            }
            this.commands_flushed_in_advance = false;
        });
    }
    pub fn update(&mut self, dt: f32) {
        if let Some(passes) = &mut self.passes {
            passes.updates.push(dt);
        }
        self.advance(Phase::Update(dt), UPDATE)
    }
    pub fn fixed_update(&mut self, dt: f32) {
        if let Some(passes) = &mut self.passes {
            passes.fixed += 1;
        }
        self.with_pass(|this| {
            this.advance(Phase::Fixed(dt), FIXED);
            let mut next = 0;
            while let Some(Standing { key, run, .. }) = this.commands.2.get(next).copied() {
                if !this.commands.1.iter().any(|entry| entry.key == key && entry.explicit) {
                    run(this, dt);
                    this.flush();
                }
                // It may have woken somebody whose turn is before this one, who then begins with the next tick.
                next = this.commands.2.iter().position(|standing| standing.key == key).map_or(this.commands.2.len(), |place| place + 1);
            }
            let count = this.commands.1.len();
            for _ in 0..count {
                let Some(operation) = this.commands.1.pop_front() else {
                    break;
                };
                (operation.run)(this);
                this.flush();
            }
        });
    }
    pub fn send(&mut self, id: EntityId, message: &dyn Any) {
        self.with_pass(|this| {
            if this.hierarchy_enabled(id) {
                this.visit(id, Phase::Message(message));
            }
        });
    }
    pub fn draw<T: Any>(&mut self, frame: &mut T) {
        self.draw_interpolated(frame, 1.0);
    }

    /// Captures current resolved world transforms for interpolation.
    /// Call after simulation/update ticks. For [`changed`](Self::changed) this is no change of an entity.
    pub fn capture_transforms(&mut self) {
        self.initialize_all();
        self.begin();
        // Nothing here can put the entities into another order.
        let mut next = 0;
        while let Some(place) = self.rounds.next(next, CAPTURE) {
            next = place + 1;
            let Some(id) = self.at_place(place) else { continue };
            let active = self.settle(id);
            if !self.rounds.has(id.index(), CAPTURE) {
                continue;
            }
            if !active {
                self.rounds.done(id.index(), CAPTURE);
                continue;
            }
            let Some(e) = self.slots[id.index()].entity.as_mut() else {
                continue;
            };
            if let Pose::D3(pose) = &mut e.spatial {
                // Nearly everything in a world stands still.
                if pose.capture() {
                    self.log.note(id.index());
                }
                if pose.is_settled() {
                    self.rounds.done(id.index(), CAPTURE);
                }
                continue;
            }
            let world = e.resolved;
            let epoch = e.transform().epoch;
            let Some(s) = self.slots.get_mut(id.index()) else {
                continue;
            };
            if self.identity.0 != id.world || s.generation != id.generation {
                continue;
            }
            let prev = if s.curr.valid && s.curr.epoch == epoch {
                s.curr
            } else {
                TransformSample {
                    value: world,
                    epoch,
                    valid: true,
                }
            };
            s.prev = prev;
            s.curr = TransformSample {
                value: world,
                epoch,
                valid: true,
            };
            // Another capture of the same would leave the two as they are.
            if s.prev.epoch == s.curr.epoch && same(&s.prev.value, &s.curr.value) {
                self.rounds.done(id.index(), CAPTURE);
            }
        }
        self.captured = !self.order.is_empty();
    }

    pub fn interpolated_transform(&self, id: EntityId, alpha: f32) -> Option<Transform2D> {
        self.pose(id).map(|pose| pose.at(alpha))
    }

    pub fn draw_interpolated<T: Any>(&mut self, frame: &mut T, alpha: f32) {
        self.initialize_all();
        self.begin();
        let mut next = 0;
        while let Some(place) = self.rounds.next(next, DRAW) {
            next = place + 1;
            let Some(id) = self.at_place(place) else { continue };
            if !self.settle(id) || !self.rounds.has(id.index(), DRAW) {
                continue;
            }
            let e = self.entity(id).unwrap();
            if !e.shown {
                continue;
            }
            let transform = self.interpolated_transform(id, alpha).unwrap_or(e.resolved);
            let mut ctx = DrawContext {
                entity: id,
                transform,
                resources: &self.resources,
                frame,
                kind: TypeId::of::<()>(),
                idle: false,
            };
            let mut busy = false;
            for b in &e.components {
                if b.initialized && b.enabled {
                    (ctx.kind, ctx.idle) = (b.type_id, false);
                    b.value.draw(&mut ctx);
                    busy |= !ctx.idle;
                }
            }
            if !busy {
                self.rounds.done(id.index(), DRAW);
            }
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // A second panic while unwinding would abort the process.
            let _ = catch_unwind(AssertUnwindSafe(|| self.clear()));
        } else {
            self.clear()
        }
    }
}

/// Runs `f`, keeping the first panic in `first` instead of unwinding.
fn guarded(first: &mut Option<Box<dyn Any + Send>>, f: impl FnOnce()) {
    if let Err(panic) = catch_unwind(AssertUnwindSafe(f)) {
        first.get_or_insert(panic);
    }
}
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod rounds_tests;
#[cfg(test)]
mod tests;
