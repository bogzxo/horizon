//! The gameplay host: compiles a project's HIDL v1 scripts, binds `component` and `behaviour`
//! declarations onto the entities of a [`World`], and runs their lifecycle once per tick.
//!
//! A script sees the world through plain heap objects the host keeps in step with it. `me` is
//! the owner's entity view, `nodes` its named descendants, `scene` every named entity. A view
//! carries `position`, `world_position`, `rotation`, `scale`, `enabled`, `tags`, and a field for
//! each sibling component, by instance name. Before the hooks of a tick the host copies what the
//! world changed into the views, after them it copies what the scripts changed back. Everything
//! a script owns lives in the VM heap, which is what makes a `(World, Vm)` pair checkpointable.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet, VecDeque, hash_map::Entry},
    fmt,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use glam::{Vec2, Vec3};
use hidl_compiler::bytecode::CompileError;
use hidl_compiler::phases::Step;
use hidl_compiler::{
    Module, Profile, Program,
    build::{Recipe, Target, choose},
    gameplay::{AuthoredField, Behaviour, Lifecycle, WorldSchema, drawings::undrawn, schema},
    mir::{FnId, Global},
    types::TypingMode,
};
use hidl_runtime::vm::reload::Error as Refused;
use hidl_runtime::{
    Closure, Fields, Handle, Heap, List, Object, Text, Trap, Value, Vm,
    vm::{Limits, LineCount, closed::close},
};
use horizon_hidl::{Unit, Value as Doc};
use horizon_scene::{EntityId, Holders, SnapshotCodecs, World};
use horizon_ui::layout_script::Said;

use super::{
    binding::{ScriptBinding, register_script_types},
    convert::{from_vm, has_unit_of, shortest, to_typed, to_vm},
    native::{self, NativeImage, ScriptTier, fetch},
    plane2d::{self, Kind2D},
    project::ScriptProject,
    ring::{Given, Ring, RingEntry, Whole},
    view3d::{self, View3D, Wrote},
};
#[cfg(feature = "nanite")]
use super::{
    physics3d::{self, Hands, Kind3D},
    pipeline3d,
};
#[cfg(feature = "nanite")]
use crate::components3d::{AnimationEnds3D, AnimationEvents3D, Animator3D, Breakable3D, DayPhase, Locomotion3D, LocomotionChanges3D, Ragdoll3D, RagdollChanges3D, NavigationChanges3D, NavMeshAgent3D};
#[cfg(feature = "nanite")]
use crate::physics3d::{Break3D, CharacterState3D, Contact3D, ContactPhase3D, Physics3D, WaterTouch3D};
use crate::{
    assets2d::{
        ComponentNames, Part, PrefabOverrides, PropertyKind, RawFields, Registry, SceneAssets, SpawnReport, group_of,
        project_layers, standard_snapshot_codecs,
    },
    components2d::{AnimationEnds2D, Animator2D, SheetClips2D},
};

mod hud;
mod buttons;
mod saves;
pub(in crate::gameplay) use buttons::read as buttons_of;
pub use saves::save_file;
use saves::Saves;
mod scenes;
pub use scenes::SceneChange;
pub(super) use scenes::Wishes;
use scenes::{Asked, scenes_of};
mod drawings;
mod scene_tests;
pub use causes::{Again, Change, Place, Stood, Write};
pub use outside::{Answered, Question};
pub use scene_tests::TestEnd;
use scene_tests::SceneTest;
mod reloads;
pub use reloads::Reloaded;
use reloads::{Made, Reloads};
mod states;
pub use states::SavedState;
use states::States;
mod sounds;
pub use sounds::{SoundBus, SoundRequest};
pub(super) use sounds::{Sounds, Voices};
mod changes;
mod tweens;
use tweens::Tween;
#[cfg(feature = "nanite")]
mod animation_events;
mod cameras;
use cameras::Cameras;
mod cutscenes;
use cutscenes::Cutscene;
mod stops;
pub use stops::Went;
pub(super) use stops::PICTURES;
use stops::{Halt, Stops, Todo};
mod touched;
pub(super) use touched::Shelter;
use touched::{Above, Changes, Touched};
mod names;
mod outside;
/// Why a value is what it is, and how a script came to fail.
mod causes;
mod kinds;
use names::Names;
use kinds::Kinds;
#[cfg(feature = "nanite")]
mod blends;
#[cfg(feature = "nanite")]
mod breaking;
#[cfg(feature = "nanite")]
mod outfits;
#[cfg(feature = "nanite")]
mod locomotion;
#[cfg(feature = "nanite")]
mod weather;
#[cfg(feature = "nanite")]
pub(super) use weather::has_weather;
#[cfg(feature = "nanite")]
mod navigation;
#[cfg(feature = "nanite")]
mod cells;
use crate::components2d::Hit2DEvent as Hit;
use crate::layouts::SceneLayouts;

/// The prelude's path. Every user module imports `spawn` and `destroy` from it.
pub const PRELUDE_PATH: &str = "horizon.hor";
const PRELUDE_2D: &str = concat!(include_str!("prelude.hor"), include_str!("prelude2d.hor"));
const PRELUDE_3D: &str = concat!(include_str!("prelude.hor"), include_str!("prelude3d.hor"));

/// The prelude of a 3D project, or of a 2D one.
pub(super) fn prelude(is_3d: bool) -> &'static str {
    if is_3d { PRELUDE_3D } else { PRELUDE_2D }
}

/// The names the host gives scripts without an import, [`schema::host_names`] and what they lead to that the
/// compiler can call directly.
pub(super) fn host_names(is_3d: bool, may_connect: bool) -> Vec<&'static str> {
    // Without this one the compiler refuses `ws.connect` and says how to allow it.
    let network: &[&str] = if may_connect { &[hidl_compiler::packages::sockets::NETWORK] } else { &[] };
    #[cfg(feature = "nanite")]
    if is_3d {
        return [schema::host_names(true), &physics3d::QUERIES, &saves::NAMES, &buttons::NAMES, network].concat();
    }
    [schema::host_names(is_3d), &plane2d::QUERIES, &saves::NAMES, &buttons::NAMES, network].concat()
}

/// One script file of a project: its project-relative path and text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptSource {
    pub path: String,
    pub text: String,
}

impl ScriptSource {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            text: text.into(),
        }
    }
}

/// What the input devices did during one tick, as scripts see it through `input`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TickInput {
    /// `(action, axis value, held, pressed this tick)`.
    pub actions: Vec<(String, f32, bool, bool)>,
    /// What was pressed and changed in the layouts over the scene.
    pub said: Vec<Said>,
    /// The button that went down while a script waited for one, called as in a `project.hor`.
    pub button: Option<String>,
    /// Whether the window is in full screen.
    pub fullscreen: bool,
}

impl TickInput {
    pub fn with(mut self, action: &str, axis: f32, held: bool, pressed: bool) -> Self {
        self.actions.push((action.to_owned(), axis, held, pressed));
        self
    }
}

#[derive(Clone, Debug)]
pub enum GameplayError {
    /// The scripts did not compile: `path:line: code message` per problem.
    Compile(Vec<String>),
    Vm(Trap),
    /// A script failed while the host was building or reloading it.
    Script(String),
    Snapshot(String),
    Reload(String),
    /// A NativeAOT image could not be made.
    Native(String),
}

impl fmt::Display for GameplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compile(problems) => write!(f, "script compilation failed:\n{}", problems.join("\n")),
            Self::Vm(trap) => write!(f, "script runtime: {trap}"),
            Self::Script(message) => write!(f, "script failed: {message}"),
            Self::Snapshot(message) => write!(f, "snapshot: {message}"),
            Self::Reload(message) => write!(f, "reload: {message}"),
            Self::Native(message) => write!(f, "native image: {message}"),
        }
    }
}

impl std::error::Error for GameplayError {}

impl From<Trap> for GameplayError {
    fn from(trap: Trap) -> Self {
        Self::Vm(trap)
    }
}

/// A script fault: which hook of which instance failed, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptFault {
    pub tick: u64,
    pub entity: Option<EntityId>,
    pub type_name: String,
    pub hook: &'static str,
    pub path: String,
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ScriptFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { tick, type_name, hook, path, line, message, .. } = self;
        // What the engine refuses has no line of its own.
        if path.is_empty() {
            return write!(f, "tick {tick}: {type_name}.{hook} faulted: {message}");
        }
        write!(f, "tick {tick}: {type_name}.{hook} faulted at {path}:{line}: {message}")
    }
}

impl std::error::Error for ScriptFault {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Behaviour,
    Component,
}

#[derive(Clone)]
struct Instance {
    id: u32,
    entity: EntityId,
    kind: Kind,
    type_name: Rc<str>,
    /// The behaviour object, or the component record.
    object: Value,
    field: Rc<str>,
    nodes: Option<Handle<Object>>,
    ready: bool,
    was_enabled: bool,
    /// Bit `Lifecycle as usize` for each hook its behaviour defines, none for a component record.
    hooks: u8,
    /// Shared with the history, as the names are.
    authored: Rc<Vec<(String, Doc)>>,
}

impl Instance {
    fn has(&self, hook: Lifecycle) -> bool {
        self.hooks & (1 << hook as usize) != 0
    }
}

#[derive(Clone, Default)]
struct Shadow {
    position: Vec2,
    world_position: Vec2,
    rotation: f32,
    scale: Vec2,
    enabled: bool,
    tags: Vec<String>,
}

/// What the host knows of a mirrored component type, worked out the first time one is viewed.
struct CompType {
    name: String,
    /// Where the registry keeps the type.
    slot: usize,
    /// Which of its properties these are.
    part: Part,
    /// One for each group of its properties, by the name of the group. Scripts have an object for each.
    groups: Vec<(&'static str, Rc<CompType>)>,
    is_body: bool,
    is_sprite: bool,
    is_pipeline: bool,
    /// Whether `Enabled` is the world's switch for the component, and no property of its own.
    has_switch: bool,
    #[cfg(feature = "nanite")]
    kind3d: Option<Kind3D>,
    /// What it is in a 2D project.
    kind2d: Option<Kind2D>,
    properties: Vec<PropertyNames>,
}

/// A property as the registry has it, and in `snake_case` as scripts do.
struct PropertyNames {
    name: String,
    kind: Option<PropertyKind>,
    shown: String,
    list_type: Option<&'static str>,
}

impl PropertyNames {
    fn new(name: &str, kind: Option<PropertyKind>, component: Option<&schema::Component>) -> Self {
        let group = group_of(name);
        let shown = crate::assets2d::snake(group.map_or(name, |(_, field)| field));
        let list_type = component.filter(|_| kind == Some(PropertyKind::Array)).and_then(|component| {
            let members = match group {
                Some((group, _)) => component.members.iter().find(|member| member.name == group)?.members,
                None => component.members,
            };
            members.iter().find(|member| member.name == shown).map(|member| member.ty).filter(|ty| ty.starts_with("list<"))
        });
        Self { name: name.to_owned(), kind, shown, list_type }
    }
}

impl CompType {
    /// Of a property by the name that scripts use.
    fn kind_of(&self, shown: &str) -> Option<PropertyKind> {
        self.properties.iter().find(|p| p.shown == shown)?.kind
    }

    /// Runs `f` with the names of `property`. One a component writes without listing it (such as
    /// `Enabled`) has its names worked out there and then.
    fn names<R>(&self, property: &str, f: impl FnOnce(&PropertyNames) -> R) -> R {
        match self.properties.iter().find(|p| p.name == property) {
            Some(names) => f(names),
            None => f(&PropertyNames::new(property, None, None)),
        }
    }
}

#[derive(Clone)]
struct CompView {
    field: String,
    ty: Rc<CompType>,
    /// Which of the components of this type on the entity it is, from 0.
    nth: usize,
    handle: Handle<Object>,
    shadow: Vec<(String, Doc)>,
    /// For each field of the heap object, in its order, the shadow property it stands for.
    /// Checked against the object as it is read, and made again when the two do not line up.
    fields: Rc<Vec<(Text, Option<usize>)>>,
    /// Up to where `shadow` says what the heap object holds.
    seen: Seen,
    /// Whether one of the properties may be a list. No is right for as long as the object is as it was `seen`, which
    /// is asked in every tick, so that its fields needn't be looked through for them.
    lists: bool,
    /// Whether the component alone says what its properties are, as far as is known.
    own_values: bool,
    /// Of a `CharacterBody3D`, where it stood when its view was last refreshed.
    #[cfg(feature = "nanite")]
    character: Option<CharacterState3D>,
    /// Of an animator, the time its view showed last.
    time: Option<f32>,
}

impl CompView {
    fn new(field: String, ty: Rc<CompType>, nth: usize, handle: Handle<Object>, shadow: Vec<(String, Doc)>) -> Self {
        Self {
            field,
            ty,
            nth,
            handle,
            shadow,
            fields: Rc::default(),
            seen: Seen::default(),
            lists: true,
            own_values: false,
            #[cfg(feature = "nanite")]
            character: None,
            time: None,
        }
    }
}

/// Where the fixed fields of a view sit in its heap objects, as last seen. A guess: [`peek`] and
/// [`put`] check the name in the slot, so a script that adds or drops fields costs a search.
#[derive(Clone, Copy, Default)]
struct Slots {
    position: usize,
    world_position: usize,
    rotation: usize,
    scale: usize,
    enabled: usize,
    tags: usize,
    pose_position: usize,
    pose_rotation: usize,
    pose_scale: usize,
}

/// Which write to an object the host looked at last. Most objects no script wrote to since, and then there is
/// nothing to compare. Instances of classes are always looked at, see [`Heap::written`].
#[derive(Clone, Copy, Default)]
pub(super) struct Seen(Option<u64>);

impl Seen {
    pub fn is_current(self, heap: &mut Heap, object: Handle<Object>) -> bool {
        self.0.is_some() && heap.written(object) == self.0
    }

    /// Remembers that the host knows what is in the object now.
    pub fn note(&mut self, heap: &mut Heap, object: Handle<Object>) {
        self.0 = heap.watch(object);
    }

    /// Forgets it, because something the object refers to can change without it.
    pub fn forget(&mut self) {
        self.0 = None;
    }
}

#[derive(Clone)]
struct View {
    handle: Handle<Object>,
    pose: Handle<Object>,
    /// Up to where the host knows what is in `handle`, `pose` and the `transform` of an entity in 3D.
    seen: [Seen; 3],
    /// Up to where the host knows what the entity is in the world, see [`World::changed`].
    known: Option<u64>,
    slots: Slots,
    shadow: Shadow,
    /// The pose of an entity in 3D. `shadow` has none then.
    spatial: Option<Box<View3D>>,
    comps: Vec<CompView>,
    /// The tick and hook in which a script last moved or turned the entity, or set its body going.
    moved: Option<(u64, Lifecycle)>,
}

impl View {
    fn objects(&self) -> [Option<Handle<Object>>; 3] {
        [Some(self.handle), Some(self.pose), self.spatial.as_ref().map(|spatial| spatial.transform())]
    }

    /// Whether no script changed the pose or `enabled` since the host last looked.
    fn is_known(&self, heap: &mut Heap) -> bool {
        let mut objects = self.seen.iter().zip(self.objects());
        objects.all(|(seen, object)| object.is_none_or(|object| seen.is_current(heap, object)))
    }

    /// Whether the host hears of the next change to anything it shows here.
    fn is_watched(&self, heap: &Heap) -> bool {
        self.objects().into_iter().flatten().all(|object| heap.is_watched(object))
            && self.comps.iter().all(|comp| comp.is_watched(heap))
    }

    fn note(&mut self, heap: &mut Heap) {
        let objects = self.objects();
        for (seen, object) in self.seen.iter_mut().zip(objects) {
            // A pose can be given as a list, which can change on its own.
            match object {
                Some(object) if !holds_list(heap, object) => seen.note(heap, object),
                _ => seen.forget(),
            }
        }
    }

    /// [`Self::note`] of a pose that is known to have no list in it.
    fn note_plain(&mut self, heap: &mut Heap) {
        let objects = self.objects();
        for (seen, object) in self.seen.iter_mut().zip(objects) {
            match object {
                Some(object) => seen.note(heap, object),
                None => seen.forget(),
            }
        }
    }
}

/// Whether one of the first fields of a view is a list, as a vector may be written. The tags are one that nobody can
/// change.
fn holds_list(heap: &Heap, object: Handle<Object>) -> bool {
    let is_list = |value: &Value| matches!(value, Value::List(_) | Value::Tuple(_));
    heap.object(object).is_ok_and(|fields| fields.iter().any(|(name, value)| is_list(value) && name.as_str() != "tags"))
}

/// The tags of an entity as a script sees them, a list that it can't change.
fn shown_tags(heap: &mut Heap, tags: &[String]) -> Result<Value, Trap> {
    Ok(Value::Tuple(heap.list_from(tags.iter().map(|tag| Value::Text(tag.as_str().into())).collect())?))
}

/// Asks for the lines that these values are in, a few hundred bytes at most.
fn fetch_all<T>(values: &[T]) {
    let bytes = std::mem::size_of_val(values).min(512);
    for at in (0..bytes).step_by(64) {
        fetch(values.as_ptr().cast::<u8>().wrapping_add(at));
    }
}

/// The views by the slot of their entity, which finds one without hashing. Behind them is the copy of each that the
/// history has, as long as the view is as it was then.
#[derive(Clone, Default)]
struct Views(Vec<Option<(EntityId, View)>>, Vec<KeptView>);

type KeptView = Option<Rc<(EntityId, View)>>;

impl Views {
    fn get(&self, id: &EntityId) -> Option<&View> {
        match self.0.get(id.index()) {
            Some(Some((owner, view))) if owner == id => Some(view),
            _ => None,
        }
    }

    /// Asks for the memory of the views behind the `n`th of `ids`, before their turn comes. Each says where more of it
    /// is, so the one that is four further gets its own lines, and the next but one what it refers to.
    fn fetch_ahead(&self, ids: &[EntityId], n: usize, heap: &Heap) {
        if let Some(slot) = ids.get(n + 4).and_then(|id| self.0.get(id.index())) {
            fetch_all(std::slice::from_ref(slot));
        }
        let Some(view) = ids.get(n + 2).and_then(|id| self.get(id)) else { return };
        fetch_all(&view.comps);
        if let Some(spatial) = &view.spatial {
            fetch_all(std::slice::from_ref(&**spatial));
        }
        for object in [view.handle, view.pose] {
            heap.write_mark(object).into_iter().for_each(|mark| fetch(mark));
        }
    }

    fn get_mut(&mut self, id: &EntityId) -> Option<&mut View> {
        self.is_new(id.index());
        match self.0.get_mut(id.index()) {
            Some(Some((owner, view))) if owner == id => Some(view),
            _ => None,
        }
    }

    /// The entity a script means by the `id` field of its view.
    fn entity(&self, key: u64) -> Option<EntityId> {
        let (id, _) = self.0.get((key & u64::from(u32::MAX)) as usize)?.as_ref()?;
        (entity_key(*id) == key).then_some(*id)
    }

    fn insert(&mut self, id: EntityId, view: View) {
        if self.0.len() <= id.index() {
            self.0.resize_with(id.index() + 1, || None);
        }
        self.is_new(id.index());
        self.0[id.index()] = Some((id, view));
    }

    /// Notes that the view in this slot may become another one than the history has. Without a history that is one
    /// comparison.
    fn is_new(&mut self, slot: usize) {
        if let Some(kept) = self.1.get_mut(slot) {
            *kept = None;
        }
    }

    fn all_mut(&mut self) -> impl Iterator<Item = &mut View> {
        self.1.clear();
        self.0.iter_mut().flatten().map(|(_, view)| view)
    }

    /// The views as they are now. Only those that somebody may have written to since the last call are copied.
    fn keep(&mut self) -> Vec<KeptView> {
        self.1.resize(self.0.len(), None);
        for (view, kept) in self.0.iter().zip(&mut self.1) {
            if kept.is_none() {
                *kept = view.clone().map(Rc::new);
            }
        }
        self.1.clone()
    }

    fn from_kept(kept: &[KeptView]) -> Self {
        Self(kept.iter().map(|view| view.as_deref().cloned()).collect(), kept.to_vec())
    }

    /// Takes out the views of entities that are gone.
    fn take_gone(&mut self, world: &World) -> Vec<(EntityId, View)> {
        let Self(views, kept) = self;
        let is_gone = |slot: &Option<(EntityId, View)>| slot.as_ref().is_some_and(|(id, _)| !world.contains(*id));
        let gone = views.iter_mut().enumerate().filter(|(_, slot)| is_gone(slot));
        gone.filter_map(|(at, slot)| {
            if let Some(kept) = kept.get_mut(at) {
                *kept = None;
            }
            slot.take()
        })
        .collect()
    }
}

impl std::ops::Index<&EntityId> for Views {
    type Output = View;
    fn index(&self, id: &EntityId) -> &View {
        self.get(id).expect("the entity has a view")
    }
}

/// Everything about the host that changes while it runs and is not in the VM heap or the world.
/// It is saved and restored together with them.
#[derive(Clone, Default)]
pub(crate) struct State {
    pub tick: u64,
    /// Whether a tick of this scene has begun.
    begun: bool,
    /// The scene that `change_scene` led to, until its first scripts have what it gave along.
    entered: Option<String>,
    /// What `spawn` gave along since the last tick: the copy, the file of its prefab and the values.
    given: Vec<(EntityId, String, Handle<Object>)>,
    next_instance: u32,
    instances: Vec<Instance>,
    suspended: Vec<(Handle<hidl_runtime::Coroutine>, u32)>,
    views: Views,
    tweens: Vec<Tween>,
    cameras: Cameras,
    /// The scene that plays by itself.
    cutscene: Option<Cutscene>,
    /// How far its bars are in the view, from 0 to 1.
    bars: f32,
    /// Whether one that somebody skipped has ended in the last tick.
    was_skipped: bool,
    #[cfg(feature = "nanite")]
    weather: weather::Weathering,
    /// The presets that the environment goes over to, the one that was asked for last at the end.
    #[cfg(feature = "nanite")]
    blends: Vec<blends::Blend>,
    /// The orders for figures whose tasks go on.
    #[cfg(feature = "nanite")]
    orders: Vec<locomotion::Ordered>,
    /// Who waits for a moment of a clip.
    #[cfg(feature = "nanite")]
    awaited: Vec<animation_events::Awaited>,
    #[cfg(feature = "nanite")]
    navigation: navigation::Navigation,
    #[cfg(feature = "nanite")]
    loading: cells::Loading,
    order: Vec<EntityId>,
    /// Those of `order` that have a body for scripts to steer.
    #[cfg(feature = "gameplay")]
    bodies: Vec<EntityId>,
}

/// A [`State`] in the history. The views in it are shared from tick to tick, there are more of them than of all else.
#[derive(Clone)]
pub(crate) struct KeptState {
    views: Vec<KeptView>,
    /// Without views.
    rest: State,
}

impl KeptState {
    pub fn state(&self) -> State {
        State { views: Views::from_kept(&self.views), ..self.rest.clone() }
    }

    /// About how much memory it takes that `before` doesn't take already.
    pub fn own_bytes(&self, before: Option<&Self>) -> usize {
        let known = |at: usize| before.and_then(|before| before.views.get(at)?.as_ref());
        let is_new = |(at, view): &(usize, &Rc<(EntityId, View)>)| known(*at).is_none_or(|known| !Rc::ptr_eq(known, view));
        let views = self.views.iter().enumerate().filter_map(|(at, view)| Some((at, view.as_ref()?)));
        let of = |(_, view): (usize, &Rc<(EntityId, View)>)| {
            let spatial = view.1.spatial.as_ref().map_or(0, |_| size_of::<View3D>());
            size_of_val(&**view) + spatial + view.1.comps.len() * size_of::<CompView>()
        };
        let lists = size_of_val(self.views.as_slice()) + size_of_val(self.rest.instances.as_slice());
        lists + views.filter(is_new).map(of).sum::<usize>()
    }
}

impl State {
    fn keep(&mut self) -> KeptState {
        let kept = self.views.keep();
        let views = std::mem::take(&mut self.views);
        let rest = self.clone();
        self.views = views;
        KeptState { views: kept, rest }
    }

    /// Where the instance `id` is. Ids only grow and instances are added at the end, so the list
    /// is sorted by them.
    fn instance_index(&self, id: u32) -> Option<usize> {
        self.instances.binary_search_by_key(&id, |i| i.id).ok()
    }
}

pub(super) struct BehaviourDef {
    pub name: String,
    pub def: Behaviour,
}

pub(super) struct ComponentDef {
    pub name: String,
    pub factory: FnId,
    pub fields: Vec<(String, Option<String>)>,
}

pub(super) struct Catalog {
    pub behaviours: Vec<BehaviourDef>,
    pub components: Vec<ComponentDef>,
}

/// What a reload changes for every instance of a behaviour or component.
struct News {
    /// Whether an instance lacks something that a new one has.
    outgrown: bool,
    /// Whether it may have fields that are no longer there.
    drops: bool,
    /// The fields of a component before and now, with their types.
    had: Vec<(String, Option<String>)>,
    has: Vec<(String, Option<String>)>,
    /// The fields whose default is another one, with the one before and the one of now.
    defaults: Vec<(String, Doc, Doc)>,
}

struct Globals {
    anchor: Handle<Object>,
    spawn_queue: Global,
    destroy_queue: Global,
    asked: Asked,
    input: Handle<Object>,
    world_view: Handle<Object>,
    /// `pipeline`, the view of the scene's `RenderPipeline2D`.
    pipeline: Handle<Object>,
    /// `cutscene`, whose `playing` the host writes.
    cutscene: Handle<Object>,
    /// `pipeline3d`, how the scene is rendered, in a 3D project.
    #[cfg(feature = "nanite")]
    pipeline3d: Option<Handle<Object>>,
    /// `environment`, the view of the scene's `Environment3D`, in a 3D project.
    #[cfg(feature = "nanite")]
    environment: Option<Handle<Object>>,
    /// `weather`, the weather of the scene as it is now, in a 3D project.
    #[cfg(feature = "nanite")]
    weather: Option<Handle<Object>>,
    /// Where `physics3d.explode` leaves what it was asked for, in a 3D project.
    #[cfg(feature = "nanite")]
    explosions: Option<Handle<Object>>,
}

/// Hook identity for fault reports.
pub(super) fn hook_name(hook: Lifecycle) -> &'static str {
    match hook {
        Lifecycle::Ready => "on ready",
        Lifecycle::Tick => "on tick",
        Lifecycle::FixedTick => "on fixed_tick",
        Lifecycle::Enable => "on enable",
        Lifecycle::Disable => "on disable",
        Lifecycle::Destroy => "on destroy",
        Lifecycle::Reload => "on reload",
        Lifecycle::Quit => "on quit",
    }
}

/// What a hot reload did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReloadReport {
    pub migrated: usize,
    pub retained: usize,
    pub reload_hooks: usize,
    pub behaviours: usize,
}

pub struct GameplayHost {
    vm: Vm,
    sources: Vec<ScriptSource>,
    catalog: Catalog,
    registry: Registry,
    /// The presets of the project for its environment.
    #[cfg(feature = "nanite")]
    environments: Vec<(String, String)>,
    /// The material files of the project.
    #[cfg(feature = "nanite")]
    materials: Vec<(String, String)>,
    /// The clothes of the project.
    #[cfg(feature = "nanite")]
    garments: Vec<(String, String)>,
    assets: Option<SceneAssets>,
    codecs: Option<SnapshotCodecs>,
    globals: Globals,
    state: State,
    /// Who has a script, so that a tick needn't look for new ones in the whole world.
    scripted: Holders<ScriptBinding>,
    fault: Option<ScriptFault>,
    /// The last one, also when it was repaired, see `causes.rs`.
    crash: Option<Box<causes::Crash>>,
    goes_on: bool,
    ring: Ring,
    pub(crate) recording: bool,
    /// When somebody last asked for the line counts, if they are why lines are counted.
    pub(super) lines_watched: Option<web_time::Instant>,
    pub(crate) paused: bool,
    last_input: TickInput,
    sprite_frames: HashMap<String, crate::components2d::SpriteFrame>,
    comp_types: HashMap<String, Rc<CompType>>,
    /// What the scripts that run name.
    named: Named,
    /// The entity that is `pipeline`, as last seen.
    pipeline: Option<EntityId>,
    tier: ScriptTier,
    /// What `print` and `println` wrote and the host has not taken yet.
    output: String,
    /// What the scripts asked for of the program and it has not taken yet.
    wishes: Wishes,
    saves: Saves,
    rebound: buttons::Rebound,
    /// The name of the scene that was taken last to go to.
    destination: Option<String>,
    /// Whether `on quit` has run.
    has_ended: bool,
    /// What runs before the scene or the game is over.
    last: Option<scenes::Last>,
    /// The hook whose changes the next writeback copies to the world.
    wrote_in: Lifecycle,
    /// Whether scripts have become live since the last writeback, at the end of a tick.
    has_spawned: bool,
    /// How long scripts ran since somebody asked.
    script_time: Duration,
    /// Entities the scene had before the first tick, with their names from the root.
    scene_paths: HashMap<EntityId, String>,
    is_3d: bool,
    rules: Rules,
    /// Why the image was made again, and the new one.
    rebuilt: Option<(String, Vec<u8>)>,
    /// What went wrong and was printed, so that it isn't printed in every tick.
    said: HashSet<String>,
    touched: Touched,
    above: Above,
    changes: Changes,
    names: Names,
    kinds: Kinds,
    /// See [`Self::look_at_everything`].
    everything: bool,
    /// Whether entities came or went since the layouts were last shown.
    other_entities: bool,
    /// The sounds the scripts asked for and the engine has not taken yet.
    sounds: Sounds,
    /// What figures did in the last step, with the entity of their model: the function that is told of it, and what it is told.
    figures: Vec<(EntityId, &'static str, String)>,
    /// Whether anything is to be seen that scripts drew with `debug`.
    has_drawn: bool,
    /// Whether whoever looks at the game doesn't want to see that. It holds in every scene.
    hides_drawings: bool,
    /// In seconds, of the last tick.
    tick_length: f32,
    /// What the questions of a 2D project are about.
    plane: plane2d::Hands,
    /// What a debugger needs to stop in the middle of a tick.
    stops: Stops,
    reloads: Reloads,
    states: States,
    /// The test that runs in the scene.
    test: Option<SceneTest>,
    /// Whether a line from outside runs, and the value that it had, see `outside.rs`.
    outside: bool,
    outside_said: Option<String>,
    #[cfg(feature = "nanite")]
    space: Space,
}

/// What the host of a 3D project has besides.
#[cfg(feature = "nanite")]
#[derive(Default)]
struct Space {
    hands: Hands,
    /// The entity whose environment is the root `environment`, as last seen.
    environment: Option<EntityId>,
    /// The part of the day that behaviours were told of last, or that there was when the scene began.
    day_phase: Option<DayPhase>,
    /// What the scripts asked of the engine and it has not taken yet.
    capture_mouse: Option<bool>,
    cut: bool,
    contacts: Vec<Contact3D>,
    touches: Vec<WaterTouch3D>,
    breaks: Vec<Break3D>,
}

/// Which words of the engine the scripts name, so that what nobody asks for costs nothing. A whole state keeps it, because
/// the scripts of an earlier tick may have been others.
#[derive(Clone, Copy, Default)]
pub(in crate::gameplay) struct Named {
    pipeline: bool,
    /// Whether any of them asks something of the scene of a 2D project.
    plane: bool,
    #[cfg(feature = "nanite")]
    space: Named3D,
}

impl Named {
    fn of(sources: &[ScriptSource], is_3d: bool) -> Self {
        Self {
            pipeline: sources.iter().any(|source| mentions(&source.text, "pipeline", '.')),
            plane: !is_3d && plane2d::asks(sources),
            #[cfg(feature = "nanite")]
            space: if is_3d { Named3D::of(sources) } else { Named3D::default() },
        }
    }
}

#[cfg(feature = "nanite")]
#[derive(Clone, Copy, Default)]
struct Named3D {
    environment: bool,
    /// `on_day_phase` of a behaviour.
    day_phase: bool,
    weather: bool,
    /// `total_mass` of a body.
    total_mass: bool,
    surface: bool,
}

#[cfg(feature = "nanite")]
impl Named3D {
    fn of(sources: &[ScriptSource]) -> Self {
        let used = |name| sources.iter().any(|source| mentions(&source.text, name, '.'));
        let named = |name| sources.iter().any(|source| source.text.contains(name));
        Self {
            environment: used("environment"),
            day_phase: named("on_day_phase"),
            weather: used("weather"),
            total_mass: named("total_mass"),
            surface: named("surface"),
        }
    }
}

/// Where the header of a script ends, which is what stands before the first `using`, `import` or declaration, and
/// the namespace it says.
fn header(text: &str) -> (usize, Option<&str>) {
    let (mut end, mut offset, mut named) = (0, 0, None);
    for line in text.split_inclusive('\n') {
        let words = line.trim();
        let word = words.split([' ', ';']).next().unwrap_or_default();
        if ["layout", "loose", "namespace"].contains(&word) {
            end = offset + line.find(';').map_or(line.trim_end().len(), |semi| semi + 1);
            if word == "namespace" {
                named = words[word.len()..].split(';').next().map(str::trim);
            }
        } else if !words.is_empty() && !words.starts_with("//") {
            break;
        }
        offset += line.len();
    }
    (end, named)
}

/// Whether a script means the engine's `name`: it names one that it does not declare itself. `debug: true` in a list of
/// values or parameters says nothing about `debug.line(…)` elsewhere.
pub(super) fn mentions(text: &str, name: &str, then: char) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut named = false;
    for line in text.lines() {
        let code = line.split("//").next().unwrap_or_default();
        for (at, name) in code.match_indices(name) {
            let (before, after) = (&code[..at], &code[at + name.len()..]);
            if before.ends_with(|c| word(c) || c == '.') || after.starts_with(word) {
                continue;
            }
            let declares = ["let", "var", "for", "func"];
            let last = before.split_whitespace().next_back();
            // `for scenes.cave` behind the head of a behaviour declares nothing.
            let declared = last.is_some_and(|last| declares.contains(&last)) && !after.starts_with('.');
            if declared {
                return false;
            }
            named |= after.trim_start().starts_with(then);
        }
    }
    named
}

/// The sprite properties that name a file, in the order [`GameplayHost::swap_sprite_assets`]
/// takes them.
const SPRITE_ASSETS: [&str; 4] = ["Asset", "NormalMap", "OrmMap", "EmissiveMap"];

/// The properties of a component as its view shows them. A sprite has all of its map paths, empty
/// for a map it does not have, so that a script can set one.
fn read_props(
    registry: &Registry,
    world: &World,
    id: EntityId,
    ty: &CompType,
    nth: usize,
) -> Option<Vec<(String, Doc)>> {
    let mut props = registry.read_component_at(world, id, ty.slot, nth, ty.part)?;
    // A scene only names the switch of a component that is off. A script can always ask, and set it.
    let on = !ty.has_switch || props.pop_if(|(name, _)| name == "Enabled").is_none();
    if ty.is_sprite {
        for name in SPRITE_ASSETS {
            if !props.iter().any(|(k, _)| k == name) {
                props.push((name.to_owned(), Doc::String(String::new())));
            }
        }
    }
    if ty.has_switch {
        props.push(("Enabled".to_owned(), Doc::Bool(on)));
    }
    Some(props)
}

fn sprite_filter(smooth: bool) -> horizon_graphics::Filter {
    if smooth {
        horizon_graphics::Filter::Linear
    } else {
        horizon_graphics::Filter::Nearest
    }
}

/// The map that is to `path` what `map` is to `was`, when `map` is named after `was`:
/// `run_n.png` for `run.png` when `idle_n.png` went with `idle.png`.
fn map_named_after(was: &str, path: &str, map: &str) -> Option<String> {
    let (stem, _) = was.rsplit_once('.')?;
    let suffix = map.strip_prefix(stem)?;
    (suffix.starts_with('_')).then(|| format!("{}{suffix}", path.rsplit_once('.').map_or(path, |p| p.0)))
}

/// Tells the prelude what each preset of the pipeline sets.
#[cfg(feature = "effects")]
fn fill_presets(heap: &mut Heap, table: Handle<hidl_runtime::Map>) -> Result<(), Trap> {
    use crate::components2d::{PipelinePreset2D as Preset, PipelineSettings2D};
    for (name, preset) in Preset::NAMES.iter().copied().zip(Preset::ALL) {
        let p = PipelineSettings2D::preset(preset);
        let object = heap.alloc_object()?;
        for (field, value) in [
            ("preset", Value::Text(preset.name().into())),
            (
                "lighting_mode",
                Value::Text(
                    crate::components2d::LightingMode2D::NAMES[p.lighting_mode as usize].into(),
                ),
            ),
            ("shadows", Value::Bool(p.shadows)),
            ("gi_rays", Value::Int(i64::from(p.gi_rays))),
            ("gi_bounces", Value::Int(i64::from(p.gi_bounces))),
            ("gi_intensity", Value::F32(p.gi_intensity)),
            ("gi_scale", Value::F32(p.gi_scale)),
            ("bloom", Value::Bool(p.bloom)),
            ("bloom_intensity", Value::F32(p.bloom_intensity)),
            ("bloom_threshold", Value::F32(p.bloom_threshold)),
            ("tonemap", Value::Text(p.tone_map.name().into())),
        ] {
            heap.set_field(object, field, value)?;
        }
        heap.map_insert(table, name, Value::Object(object))?;
    }
    Ok(())
}

/// What the scripts of a project have in common, as [`transform_sources`] and [`compile_texts`] need it.
#[derive(Clone, Default)]
pub(super) struct Rules {
    pub is_3d: bool,
    /// Whether the scripts may connect to servers, `uses: [net]` in `project.hor`.
    pub may_connect: bool,
    starts_without_soft_motion: bool,
    /// The namespace of a script that names none. `None` without a `project.hor`, and then such a script is on
    /// its own.
    namespace: Option<String>,
    typing: TypingMode,
    /// What `@if(…)` asks about.
    target: Target,
    /// Name and file of the scenes a script can go to.
    scenes: Vec<(String, String)>,
}

/// Adds the documents that aren't known yet. One that was deleted keeps its name until the game starts again, as the
/// scripts that run may still use it.
fn add_named(known: &mut Vec<(String, String)>, found: Vec<(String, String)>) {
    for (name, path) in found {
        if known.iter().all(|(known, _)| *known != name) {
            known.push((name, path));
        }
    }
}

/// `prefabs.guest` is the file of the prefab, `environments.storm` that of a preset, `materials.brick` that of a material and
/// `garments.jacket` that of something to wear. A name with capitals has a second one without.
fn name_files(heap: &mut Heap, table: Handle<Object>, files: &[(String, String)]) -> Result<(), Trap> {
    let small = files.iter().map(|(name, path)| (name.to_ascii_lowercase(), path));
    for (name, path) in files.iter().map(|(name, path)| (name.clone(), path)).chain(small) {
        if heap.object(table)?.get(&name).is_none() {
            heap.set_field(table, &name, Value::Text(path.as_str().into()))?;
        }
    }
    Ok(())
}

impl Rules {
    /// What is wrong in `project.hor` is told as a mistake in a script is. Otherwise the game would run without its
    /// namespace and its typing, and nobody would know why.
    pub fn of(project: &ScriptProject) -> Result<Self, GameplayError> {
        let target = Target { debug: project.settings().debug, ..Target::default() };
        let (is_3d, scenes) = (project.is_3d, project.scenes.clone());
        // Scripts without a project have the usual typing, as in the editor.
        if project.manifest.trim().is_empty() {
            return Ok(Self { is_3d, target, scenes, ..Self::default() });
        }
        let input = Module { path: "project.hor", source: &project.manifest };
        let manifest = hidl_compiler::packages::parse_manifest(input).map_err(|wrong| {
            let before = project.manifest.get(..wrong.start).unwrap_or_default();
            let line = 1 + before.matches('\n').count();
            GameplayError::Compile(vec![format!("{}:{line}: {} {}", wrong.path, wrong.code, wrong.message)])
        })?;
        let target = Recipe::read(input).and_then(|recipe| recipe.target(project.purpose(), &[], target));
        let target = target.map_err(|why| GameplayError::Compile(vec![why]))?;
        let typing = manifest.typing.unwrap_or_default();
        let may_connect = manifest.uses.iter().flatten().any(|name| name == "net");
        // One that names no namespace is played as scripts without a project are.
        let namespace = Some(manifest.namespace).filter(|namespace| !namespace.is_empty());
        Ok(Self { is_3d, may_connect, starts_without_soft_motion: !manifest.soft_motion, typing, namespace, target, scenes })
    }
}

/// What a script gets from the prelude when it names it, and what stands behind the name then. The table of the engine says
/// it, except for what depends on the project. Without the import the compiler takes such a name for something of the host.
fn by_name(is_3d: bool) -> Vec<(&'static str, char)> {
    let fixed = [("quit", '('), ("save", '('), ("load", '('), ("change_scene", '('), ("scenes", '.'), ("pipeline", '.')];
    let table = if is_3d { &schema::D3 } else { &schema::D2 };
    let functions = table.functions.iter().map(|function| (function.name, '('));
    // The host has the others itself.
    let names = schema::host_names(is_3d).iter().filter(|name| declares(prelude(is_3d), name));
    fixed.into_iter().chain(functions).chain(names.map(|name| (*name, '.'))).collect()
}

/// Whether a line of the script begins with a declaration of `name` that other files can see. One further in belongs to a
/// class or a function, and a private one to its file.
fn declares(text: &str, name: &str) -> bool {
    text.lines().any(|line| {
        let words = line.split(|c: char| !(c.is_alphanumeric() || c == '_'));
        let mut words = words.skip_while(|word| ["public", "internal", "thread"].contains(word));
        matches!(words.next(), Some("func" | "let" | "var" | "const" | "class")) && words.next() == Some(name)
    })
}

/// What a script brings in at its top: the names it asks for, by `import` or `using`, and the namespaces it has whole.
fn brought_in(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut names, mut spaces) = (Vec::new(), Vec::new());
    let code: Vec<_> = text.lines().map(|line| line.split("//").next().unwrap_or_default()).collect();
    for statement in code.join(" ").split(';') {
        let statement = statement.trim();
        let (word, rest) = statement.split_once(|c: char| c.is_whitespace() || c == '{').unwrap_or((statement, ""));
        match (word, statement.split_once('{')) {
            ("import" | "using", Some((_, list))) => {
                let list = list.split('}').next().unwrap_or_default();
                // The last word of `total as sum` is what the file calls it.
                names.extend(list.split(',').filter_map(|name| Some(name.split_whitespace().next_back()?.to_owned())));
            }
            ("using", None) => spaces.push(rest.trim().to_owned()),
            ("import" | "layout" | "loose" | "namespace", _) => {}
            _ => break,
        }
    }
    (names, spaces)
}

/// For each script what of the prelude it gets by name. What it brings in itself or sees of another file wins, and what
/// it declares itself does so anyway.
fn offered_to(texts: &[Cow<'_, str>], rules: &Rules) -> Vec<Vec<(&'static str, char)>> {
    let all = by_name(rules.is_3d);
    let space = |text: &str| header(text).1.map(str::to_owned).or_else(|| rules.namespace.clone());
    let files: Vec<_> = texts
        .iter()
        .map(|text| (space(text), all.iter().filter(|(name, _)| declares(text, name)).collect::<Vec<_>>()))
        .collect();
    let offered = |(at, text): (usize, &Cow<'_, str>)| {
        let (names, used) = brought_in(text);
        // Without a namespace a file is on its own.
        let sees = |other: &Option<String>| other.as_ref().is_some_and(|o| files[at].0 == *other || used.contains(o));
        let hides = |one: &(&str, char)| files.iter().any(|(other, has)| has.contains(&one) && sees(other));
        all.iter().filter(|one| !hides(one) && names.iter().all(|name| name != one.0)).copied().collect()
    };
    texts.iter().enumerate().map(offered).collect()
}

/// A source file as it is compiled: its namespace, if it has none, and the import of the prelude on its first
/// line (so no line moves), and a `__make_X` factory for each `component X` behind its last line. `offered` is
/// what the prelude has [`by_name`].
fn transform(source: &ScriptSource, rules: &Rules, offered: &[(&str, char)]) -> String {
    let mut text = String::with_capacity(source.text.len() + 256);
    let (cut, named) = header(&source.text);
    let namespace = match &rules.namespace {
        Some(namespace) if named.is_none() => format!("namespace {namespace}; "),
        _ => String::new(),
    };
    // An import names a module relative to the importing file's folder.
    let up = "../".repeat(source.path.matches('/').count());
    let prelude_import = if !source.text.contains(&format!("from \"{up}horizon.hor\"")) {
        let named = offered.iter().filter(|(name, then)| mentions(&source.text, name, *then));
        let named: String = named.map(|(name, _)| format!(", {name}")).collect();
        format!("{namespace}import {{ spawn, destroy{named} }} from \"{up}horizon.hor\"; ")
    } else {
        namespace
    };
    if !prelude_import.is_empty() {
        // Behind what a file may begin with, on the same line, so that no line moves.
        text.push_str(&source.text[..cut]);
        if cut > 0 {
            text.push(' ');
        }
        text.push_str(&prelude_import);
        text.push_str(&source.text[cut..]);
    } else {
        text.push_str(&source.text);
    }
    let mut factories = String::new();
    for line in source.text.lines() {
        let words: Vec<&str> = line
            .trim_start()
            .split(|c: char| c.is_whitespace() || c == '{')
            .filter(|w| !w.is_empty())
            .collect();
        let position = words.iter().position(|w| *w == "component");
        if let Some(i) = position
            && i <= 1
            && let Some(name) = words.get(i + 1)
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            factories.push_str(&format!(
                "\nfunc __make_{name}(o: dynamic): {name} => o as {name};"
            ));
        }
    }
    if !factories.is_empty() {
        let last = source
            .text
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .unwrap_or("");
        if !last.is_empty() && !last.ends_with(';') && !last.ends_with('}') && last.contains("=>") {
            text.push(';');
        }
        text.push('\n');
        text.push_str(&factories);
        text.push('\n');
    }
    text
}

/// What didn't come out of a scene or prefab as it is written, a sentence for each.
pub fn scene_problems(report: &SpawnReport) -> Vec<String> {
    let failures = report.failures.iter().map(|(entity, _, why)| format!("{entity}: {}", why.trim_end_matches('.')));
    let components = report.unknown_components.iter().map(|name| format!("Unknown component '{name}'"));
    let fields = report.unknown_properties.iter().map(|field| format!("Field '{field}' not found"));
    let mut said = std::collections::HashSet::new();
    failures.chain(components).chain(fields).filter(|problem| said.insert(problem.clone())).collect()
}

/// Lets scenes and prefabs name what the scripts declare.
fn register_scripts(registry: &mut Registry, catalog: &Catalog, program: &Program) {
    let enums = program.enums();
    let takes_names = |ty: &Option<String>| {
        let ty = ty.as_deref().unwrap_or_default().trim().trim_end_matches('?');
        matches!(ty, "tag" | "tags" | "layer" | "layers") || enums.iter().any(|e| e.name == ty)
    };
    let behaviours = catalog.behaviours.iter().map(|behaviour| {
        let fields = &behaviour.def.parameters;
        let all = fields.iter().map(|field| field.name.clone()).collect();
        let named = fields.iter().filter(|field| takes_names(&field.ty)).map(|field| field.name.clone());
        (behaviour.name.as_str(), RawFields { all: Some(all), named: named.collect() })
    });
    // What a component has from its base isn't listed here.
    let components = catalog.components.iter().map(|component| {
        let named = component.fields.iter().filter(|(_, ty)| takes_names(ty)).map(|(name, _)| name.clone());
        (component.name.as_str(), RawFields { all: None, named: named.collect() })
    });
    register_script_types(registry, behaviours.chain(components));
}

pub(super) fn transform_sources(
    sources: &[ScriptSource],
    rules: &Rules,
) -> Result<Vec<(String, String)>, GameplayError> {
    let prelude = prelude(rules.is_3d);
    let mut engine = if rules.is_3d && rules.starts_without_soft_motion {
        prelude.replace("var soft_motion: bool = true;", "var soft_motion: bool = false;")
    } else {
        prelude.to_owned()
    };
    engine.push_str(&scenes_of(&rules.scenes));
    let mut texts = vec![(PRELUDE_PATH.to_owned(), engine)];
    let mut problems = Vec::new();
    let mut chosen: Vec<Cow<'_, str>> = Vec::with_capacity(sources.len());
    for source in sources {
        // What stands behind an `@if(…)` that isn't so becomes blank, and nothing else moves.
        match choose(&source.text, &rules.target) {
            Ok(None) => chosen.push(Cow::Borrowed(&source.text)),
            Ok(Some(text)) => chosen.push(Cow::Owned(text)),
            Err(wrong) => problems.extend(wrong.iter().map(|wrong| {
                let line = 1 + source.text[..wrong.span.start].matches('\n').count();
                format!("{}:{line}: C005 {}", source.path, wrong.message)
            })),
        }
    }
    if !problems.is_empty() {
        return Err(GameplayError::Compile(problems));
    }
    // So does what a script draws for its author, once the game is published.
    if !rules.target.debug {
        let files: Vec<_> = chosen.iter().map(|text| (rules.namespace.as_deref(), &**text)).collect();
        for (at, text) in undrawn(&files).into_iter().enumerate() {
            if let Some(text) = text {
                chosen[at] = Cow::Owned(text);
            }
        }
    }
    let offered = offered_to(&chosen, rules);
    let whole = |((source, text), offered): ((&ScriptSource, Cow<'_, str>), Vec<_>)| {
        let text = transform(&ScriptSource::new(source.path.as_str(), text), rules, &offered);
        (source.path.clone(), text)
    };
    texts.extend(sources.iter().zip(chosen).zip(offered).map(whole));
    Ok(texts)
}

fn compile(sources: &[ScriptSource], rules: &Rules) -> Result<Program, GameplayError> {
    compile_texts(&transform_sources(sources, rules)?, Profile::Dev, rules)
}

/// Compiles what [`transform_sources`] made.
pub(super) fn compile_texts(
    texts: &[(String, String)],
    profile: Profile,
    rules: &Rules,
) -> Result<Program, GameplayError> {
    let modules: Vec<Module<'_>> = texts
        .iter()
        .map(|(path, source)| Module { path, source })
        .collect();
    let resolution = hidl_compiler::resolve_with_effects(&modules, &host_names(rules.is_3d, rules.may_connect));
    if !resolution.errors.is_empty() {
        let errors = CompileError::Type(resolution.errors.clone());
        return Err(GameplayError::Compile(errors.lines(&resolution)));
    }
    let world = WorldSchema { is_published: !rules.target.debug, ..WorldSchema::default() };
    hidl_compiler::bytecode::compile_gameplay_with(&resolution, profile, &world, rules.typing)
        .map_err(|error| GameplayError::Compile(error.lines(&resolution)))
}

/// The variables of the prelude. Its file is not always the first, as they are in the order of their names.
pub(super) fn prelude_globals(program: &Program) -> BTreeMap<String, Global> {
    let of_prelude = program.mir().files.values().position(|file| file.path == PRELUDE_PATH);
    let names = program.global_names().iter().filter(|(_, (file, _))| Some(*file) == of_prelude);
    names.map(|(id, (_, name))| (name.clone(), *id)).collect()
}

/// What the host has to know of a program.
pub(super) struct Declared {
    catalog: Catalog,
    /// The variables of the prelude.
    globals: BTreeMap<String, Global>,
}

impl Declared {
    fn of(program: &Program) -> Self {
        Self { catalog: catalog_of(program), globals: prelude_globals(program) }
    }
}

/// What the host has to know of scripts and the program that was made from them. To find it goes through all of them,
/// so who compiles beside the game does that too.
pub(super) struct Noted {
    declared: Declared,
    named: Named,
    /// The sounds they name.
    sounds: Vec<String>,
}

impl Noted {
    pub fn of(sources: &[ScriptSource], program: &Program, is_3d: bool) -> Self {
        Self {
            declared: Declared::of(program),
            named: Named::of(sources, is_3d),
            sounds: sounds::files(sources, program),
        }
    }
}

pub(super) fn catalog_of(program: &Program) -> Catalog {
    let gameplay = program.gameplay();
    let files: Vec<&str> = program
        .mir()
        .files
        .values()
        .map(|f| f.path.as_str())
        .collect();
    Catalog {
        behaviours: gameplay
            .behaviours
            .iter()
            .map(|b| BehaviourDef {
                name: b.name.clone(),
                def: b.clone(),
            })
            .collect(),
        components: gameplay
            .components
            .iter()
            .filter_map(|c| {
                let path = files.get(c.site.file)?;
                Some(ComponentDef {
                    name: c.name.clone(),
                    factory: program.lookup(path, &format!("__make_{}", c.name))?,
                    fields: c
                        .fields
                        .iter()
                        .map(|f| (f.name.clone(), f.ty.clone()))
                        .collect(),
                })
            })
            .collect(),
    }
}

pub(super) fn entity_key(id: EntityId) -> u64 {
    (u64::from(id.generation()) << 32) | id.index() as u64
}

impl GameplayHost {
    /// Compiles `sources` and builds a host. `prefabs` are `(name, project path)` pairs a script
    /// reaches as `prefabs.name`; `assets` loads the prefabs `spawn` instantiates.
    pub fn new(
        sources: Vec<ScriptSource>,
        assets: Option<SceneAssets>,
        prefabs: Vec<(String, String)>,
    ) -> Result<Self, GameplayError> {
        Self::for_project(ScriptProject { scripts: sources, prefabs, ..Default::default() }, assets)
    }

    /// [`new`](Self::new) with everything a project has: its scripts know its layers, tags and actions by name,
    /// and those of a 3D project what 3D has.
    pub fn for_project(
        project: ScriptProject,
        assets: Option<SceneAssets>,
    ) -> Result<Self, GameplayError> {
        if !project.unreadable.is_empty() {
            let told = project.unreadable.iter().map(|path| format!("{path}: not UTF-8"));
            return Err(GameplayError::Compile(told.collect()));
        }
        let program = compile(&project.scripts, &Rules::of(&project)?)?;
        let catalog = catalog_of(&program);
        let globals = prelude_globals(&program);
        let vm = Vm::load(program)?;
        let mut host = Self::boot(project, assets, vm, catalog, &globals, ScriptTier::Vm)?;
        native::compile_meanwhile(&mut host.vm);
        Ok(host)
    }

    /// [`new`](Self::new) from a NativeAOT image of `sources` that
    /// [`build_native_image`](super::build_native_image) made: nothing is compiled, and the
    /// functions the image has machine code for run as such. The scripts run on the VM as from
    /// `new` when the image cannot be used, and [`tier`](Self::tier) says why.
    ///
    /// The program is a Release one. It cannot be hot reloaded, and while lines are counted the VM
    /// runs everything.
    pub fn with_native_image(
        sources: Vec<ScriptSource>,
        assets: Option<SceneAssets>,
        prefabs: Vec<(String, String)>,
        image: &[u8],
    ) -> Result<Self, GameplayError> {
        let project = ScriptProject { scripts: sources, prefabs, ..Default::default() };
        match NativeImage::load(image, &project) {
            Ok(image) => Self::boot_native(project, assets, image),
            Err(why) => {
                let mut host = Self::for_project(project, assets)?;
                host.tier = ScriptTier::Declined(why);
                Ok(host)
            }
        }
    }

    /// [`for_project`](Self::for_project) from an image that
    /// [`build_native_image_for`](super::build_native_image_for) made. One that cannot be used, because it is of
    /// another version of the engine or of other sources, is made again, and
    /// [`rebuilt_image`](Self::rebuilt_image) has the new one to keep.
    pub fn for_project_with_image(
        project: ScriptProject,
        assets: Option<SceneAssets>,
        image: &[u8],
    ) -> Result<Self, GameplayError> {
        let why = match NativeImage::load(image, &project) {
            Ok(image) => return Self::boot_native(project, assets, image),
            Err(why) => why,
        };
        match native::rebuild(image, &project) {
            Ok((image, bytes)) => {
                let mut host = Self::boot_native(project, assets, image)?;
                host.rebuilt = Some((why, bytes));
                Ok(host)
            }
            Err(error) => {
                let mut host = Self::for_project(project, assets)?;
                host.tier = ScriptTier::Declined(format!("{why}, and it could not be made again: {error}"));
                Ok(host)
            }
        }
    }

    /// Why the image this host was given was made again, and the bytes of the new one.
    pub fn rebuilt_image(&self) -> Option<(&str, &[u8])> {
        self.rebuilt.as_ref().map(|(why, bytes)| (why.as_str(), bytes.as_slice()))
    }

    fn boot_native(
        project: ScriptProject,
        assets: Option<SceneAssets>,
        image: NativeImage,
    ) -> Result<Self, GameplayError> {
        let NativeImage { program, catalog, globals, code } = image;
        let functions = program.bytecode().len();
        let mut vm = Vm::from_shared(program, Limits::default())?;
        let native = code.install(&mut vm);
        let tier = ScriptTier::Native { native, functions };
        Self::boot(project, assets, vm, catalog, &globals, tier)
    }

    /// The host around a VM that has not run anything. `globals` are the prelude's, by name.
    fn boot(
        project: ScriptProject,
        assets: Option<SceneAssets>,
        mut vm: Vm,
        catalog: Catalog,
        globals: &BTreeMap<String, Global>,
        tier: ScriptTier,
    ) -> Result<Self, GameplayError> {
        let rules = Rules::of(&project)?;
        #[cfg(feature = "nanite")]
        let (environments, materials, garments) = (project.environments.clone(), project.materials.clone(), project.garments.clone());
        let ScriptProject { scripts: sources, prefabs, is_3d, layers, tags, actions, saves, manifest, seed, .. } = project;
        if is_3d && cfg!(not(feature = "nanite")) {
            return Err(GameplayError::Script("a 3D project requires an engine with the feature `nanite`".into()));
        }
        let mut registry = Registry::standard();
        if !layers.is_empty() {
            registry.set_layers(layers.iter().cloned());
        } else if let Some(manifest) = assets.as_ref().and_then(|assets| assets.text("project.hor").ok()) {
            // `new` isn't told the names, but the project's own files have them.
            registry.set_layers(project_layers(&manifest));
        }
        register_scripts(&mut registry, &catalog, vm.program());
        // Every new game throws its dice differently. The row of numbers belongs to the state of the scripts, so
        // checkpoints, rewinding and a replay give the same ones, and `random.seed` starts one that is known.
        vm.heap_mut().seed_random(seed.unwrap_or_else(hidl_std::math::any_seed));
        install_math_effects(&mut vm);
        install_standard_library(&mut vm, rules.may_connect)?;
        let named = Named::of(&sources, is_3d);
        #[cfg(feature = "nanite")]
        let space = Space::default();
        #[cfg(feature = "nanite")]
        if is_3d {
            space.hands.borrow_mut().tells_kinds = named.space.surface;
            space.hands.borrow_mut().set_layers(layers.as_slice().into());
            physics3d::install(&mut vm)?;
        }
        let plane = plane2d::Hands::default();
        if !is_3d {
            plane.borrow_mut().set_layers(layers.as_slice().into());
            plane2d::install(&mut vm)?;
        }
        let mut sounds = Sounds::default();
        sounds.take_files(sounds::files(&sources, vm.program()));
        let options = saves::read_beside(saves.as_ref(), buttons::FILE);
        let (rebound, no_options) = buttons::Rebound::open(&mut vm, &manifest, is_3d, options)?;
        let (saves, kept, problem) = Saves::open(saves);
        saves::install(&mut vm, kept)?;
        vm.initialize()?;
        if let Some(fault) = vm.fault() {
            return Err(GameplayError::Script(format!(
                "a variable of a script can not be made: {}",
                hidl_debug::describe_reason(&fault.reason)
            )));
        }
        let mut actions = actions;
        for (name, _) in schema::actions(is_3d) {
            if !actions.iter().any(|own| own == name) {
                actions.push(name.to_owned());
            }
        }
        let names = [("layers", &layers[..]), ("tags", &tags[..]), ("actions", &actions[..])];
        let globals = Self::globals(&mut vm, globals, &prefabs, names, is_3d)?;
        #[cfg(feature = "nanite")]
        if is_3d {
            let heap = vm.heap_mut();
            for (word, files) in [("environments", &environments), ("materials", &materials), ("garments", &garments)] {
                let table = heap.alloc_object()?;
                name_files(heap, table, files)?;
                close(heap, table, word)?;
                heap.set_field(globals.anchor, word, Value::Object(table))?;
            }
        }
        #[cfg(feature = "nanite")]
        {
            space.hands.borrow_mut().explosions = globals.explosions;
        }
        // Put the VM at a clean tick boundary so `record_history()` can checkpoint tick 0.
        vm.finish_tick()?;
        let codecs = standard_snapshot_codecs(assets.clone())
            .map_err(|e| GameplayError::Snapshot(e.to_string()))?;
        let reloads = Reloads::of(vm.shared_program().clone());
        Ok(Self {
            vm,
            sources,
            catalog,
            registry,
            #[cfg(feature = "nanite")]
            environments,
            #[cfg(feature = "nanite")]
            materials,
            #[cfg(feature = "nanite")]
            garments,
            assets,
            codecs: Some(codecs),
            globals,
            state: State::default(),
            scripted: Holders::default(),
            fault: None,
            crash: None,
            goes_on: false,
            ring: Ring::default(),
            recording: false,
            lines_watched: None,
            paused: false,
            last_input: TickInput::default(),
            sprite_frames: HashMap::new(),
            comp_types: HashMap::new(),
            named,
            pipeline: None,
            tier,
            output: problem.into_iter().chain(no_options).map(|problem| problem + "\n").collect(),
            saves,
            rebound,
            wishes: Wishes::default(),
            destination: None,
            has_ended: false,
            last: None,
            wrote_in: Lifecycle::Ready,
            has_spawned: false,
            script_time: Duration::ZERO,
            scene_paths: HashMap::new(),
            is_3d,
            rules,
            rebuilt: None,
            said: HashSet::new(),
            touched: Touched::default(),
            above: Above::default(),
            changes: Changes::default(),
            names: Names::default(),
            kinds: Kinds::default(),
            everything: false,
            other_entities: true,
            sounds,
            figures: Vec::new(),
            has_drawn: false,
            hides_drawings: false,
            tick_length: 0.0,
            plane,
            stops: Stops::default(),
            reloads,
            states: States::default(),
            test: None,
            outside: false,
            outside_said: None,
            #[cfg(feature = "nanite")]
            space,
        })
    }

    fn globals(
        vm: &mut Vm,
        names: &BTreeMap<String, Global>,
        prefabs: &[(String, String)],
        names_of: [(&str, &[String]); 3],
        is_3d: bool,
    ) -> Result<Globals, GameplayError> {
        let find = |name: &str| -> Result<Global, GameplayError> {
            names
                .get(name)
                .copied()
                .ok_or_else(|| GameplayError::Script(format!("the prelude has no {name}")))
        };
        let object = |vm: &Vm, name: &str| -> Result<Handle<Object>, GameplayError> {
            match vm.global(find(name)?)? {
                Value::Object(h) => Ok(*h),
                _ => Err(GameplayError::Script(format!("{name} in the prelude isn't an object"))),
            }
        };
        let anchor = object(vm, "anchor")?;
        let input = object(vm, "input_frame")?;
        #[cfg(feature = "nanite")]
        let pipeline3d = is_3d.then(|| object(vm, "pipeline3d")).transpose()?;
        #[cfg(feature = "nanite")]
        let environment = is_3d.then(|| object(vm, "environment")).transpose()?;
        #[cfg(feature = "nanite")]
        let weather = is_3d.then(|| object(vm, "weather")).transpose()?;
        #[cfg(feature = "nanite")]
        let explosions = is_3d.then(|| object(vm, "explosions_wanted")).transpose()?;
        let world_view = object(vm, "world_view")?;
        let pipeline = object(vm, "pipeline")?;
        let cutscene = object(vm, "cutscene")?;
        let presets = object(vm, "pipeline_presets")?;
        let spawn_queue = find("spawn_queue")?;
        let destroy_queue = find("destroy_queue")?;
        let asked = Asked::find(names).ok_or_else(|| GameplayError::Script("the prelude has no change_scene".into()))?;
        let scenes = object(vm, "scenes")?;
        let heap = vm.heap_mut();
        heap.set_field(anchor, "pipeline", Value::Object(pipeline))?;
        heap.set_field(anchor, "cutscene", Value::Object(cutscene))?;
        #[cfg(feature = "nanite")]
        for (name, object) in [("pipeline3d", pipeline3d), ("environment", environment), ("weather", weather)] {
            if let Some(object) = object {
                heap.set_field(anchor, name, Value::Object(object))?;
            }
        }
        #[cfg(feature = "effects")]
        {
            let by_name = heap.alloc_map()?;
            heap.set_field(presets, "by_name", Value::Map(by_name))?;
            fill_presets(heap, by_name)?;
        }
        #[cfg(not(feature = "effects"))]
        let _ = presets;
        let table = heap.alloc_object()?;
        name_files(heap, table, prefabs)?;
        close(heap, table, "prefabs")?;
        close(heap, scenes, "scenes")?;
        heap.set_field(anchor, "prefabs", Value::Object(table))?;
        // The indices are real maps whatever their declared element types compile to.
        for index in ["by_tag", "by_kind"] {
            let map = heap.alloc_map()?;
            heap.set_field(world_view, index, Value::Map(map))?;
        }
        let scene = heap.alloc_object()?;
        close(heap, scene, "scene")?;
        heap.set_field(anchor, "scene", Value::Object(scene))?;
        close(heap, world_view, "world")?;
        close(heap, input, "input")?;
        close(heap, pipeline, "pipeline")?;
        close(heap, cutscene, "cutscene")?;
        #[cfg(feature = "nanite")]
        for (name, object) in [("pipeline3d", pipeline3d), ("environment", environment), ("weather", weather)] {
            if let Some(object) = object {
                close(heap, object, name)?;
            }
        }
        for (name, entries) in names_of {
            // `layers.actors` is the text "actors", and so on.
            let object = heap.alloc_object()?;
            for entry in entries {
                heap.set_field(object, entry, Value::Text(entry.as_str().into()))?;
            }
            close(heap, object, name)?;
            heap.set_field(anchor, name, Value::Object(object))?;
        }
        Ok(Globals {
            anchor,
            spawn_queue,
            destroy_queue,
            asked,
            input,
            world_view,
            pipeline,
            cutscene,
            #[cfg(feature = "nanite")]
            pipeline3d,
            #[cfg(feature = "nanite")]
            environment,
            #[cfg(feature = "nanite")]
            weather,
            #[cfg(feature = "nanite")]
            explosions,
        })
    }

    /// The registry scenes and prefabs must be applied with: the standard component types plus
    /// every script `behaviour` and `component`.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn vm(&self) -> &Vm {
        &self.vm
    }

    pub fn vm_mut(&mut self) -> &mut Vm {
        &mut self.vm
    }

    /// What runs the scripts, and why not the image when one was given and is not used.
    pub fn tier(&self) -> &ScriptTier {
        &self.tier
    }

    pub fn tick(&self) -> u64 {
        self.state.tick
    }

    pub(crate) fn anchor_handle(&self) -> Handle<Object> {
        self.globals.anchor
    }

    /// The coroutines parked on a timer or a host awaitable, with how long each still waits,
    /// in the order they were suspended.
    pub(crate) fn suspended_image(&self) -> String {
        let mut text = String::new();
        for (handle, owner) in &self.state.suspended {
            text.push_str(&format!("owner {owner}: {:?}\n", self.vm.timer_delay(*handle)));
        }
        text
    }

    pub fn fault(&self) -> Option<&ScriptFault> {
        self.fault.as_ref()
    }

    pub fn sources(&self) -> &[ScriptSource] {
        &self.sources
    }

    pub fn codecs(&self) -> &SnapshotCodecs {
        self.codecs.as_ref().expect("codecs exist for the host's lifetime")
    }

    /// How many script instances are live.
    pub fn instance_count(&self) -> usize {
        self.state.instances.len()
    }

    /// `behaviour` and `component` declarations of the compiled scripts.
    pub fn declarations(&self) -> (Vec<String>, Vec<String>) {
        (
            self.catalog.behaviours.iter().map(|b| b.name.clone()).collect(),
            self.catalog.components.iter().map(|c| c.name.clone()).collect(),
        )
    }

    /// Reads a field of a live behaviour instance or component record, as a document value.
    /// `field` is the instance name on the entity (`controller`, `health`).
    pub fn script_field(&self, entity: EntityId, instance: &str, field: &str) -> Option<Doc> {
        let view = self.state.views.get(&entity)?;
        let heap = self.vm.heap();
        let Value::Object(object) = heap.object(view.handle).ok()?.get(instance)?.clone() else {
            return None;
        };
        Some(from_vm(heap, heap.object(object).ok()?.get(field)?))
    }

    /// The ticks after `after` in the recording on which an action or a button of a layout was pressed, oldest first.
    pub fn pressed_ticks(&self, after: u64) -> Vec<u64> {
        let Some((oldest, newest)) = self.ring.range() else {
            return Vec::new();
        };
        (oldest.max(after.saturating_add(1))..=newest)
            .filter(|&tick| {
                self.ring
                    .get(tick)
                    .is_some_and(|entry| {
                        let input = &entry.given.input;
                        !input.said.is_empty() || input.button.is_some() || input.actions.iter().any(|action| action.3)
                    })
            })
            .collect()
    }

    /// The value `name` stands for in the running game, as text: `instance.field` or a bare
    /// `field` of the first entity that has it, with `.x` to `.w` reaching into a vector.
    pub fn named_value(&self, name: &str) -> Option<String> {
        let path: Vec<&str> = name.split('.').collect();
        let heap = self.vm.heap();
        self.state.order.iter().find_map(|entity| {
            let view = self.state.views.get(entity)?;
            let instances = heap.object(view.handle).ok()?;
            let from = |mut doc: Doc, rest: &[&str]| {
                for part in rest {
                    doc = match doc {
                        Doc::Object(fields) => {
                            fields.into_iter().find(|(key, _)| key == part)?.1
                        }
                        Doc::Vector(values) => {
                            let at = ["x", "y", "z", "w"].iter().position(|axis| axis == part)?;
                            Doc::Number(f64::from(*values.get(at)?))
                        }
                        _ => return None,
                    };
                }
                match doc {
                    Doc::Bool(value) => Some(value.to_string()),
                    Doc::Number(value) => Some(value.to_string()),
                    Doc::Measure(..) => Some(horizon_hidl::write_value(&doc)),
                    Doc::String(value) => Some(value),
                    _ => None,
                }
            };
            let qualified = instances
                .get(path[0])
                .and_then(|value| from(from_vm(heap, value), &path[1..]));
            qualified.or_else(|| {
                instances.iter().find_map(|(_, instance)| {
                    let Value::Object(object) = instance else {
                        return None;
                    };
                    let value = heap.object(*object).ok()?.get(path[0])?;
                    from(from_vm(heap, value), &path[1..])
                })
            })
        })
    }

    // ---- ticks ------------------------------------------------------------------------------

    /// Runs every behaviour's `on ready` (once), `on enable` / `on disable` and `on fixed_tick`
    /// for one simulation tick, resumes `await`s that came due, and applies spawn and destroy
    /// requests. Call it before the world's own `fixed_update`.
    pub fn fixed_tick(
        &mut self,
        world: &mut World,
        dt: f32,
        input: &TickInput,
    ) -> Result<(), ScriptFault> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        self.note_tick(world)?;
        let held = self.input_of_state();
        let input = held.as_ref().unwrap_or(input);
        let pressed = self.pressed_by_test(input);
        let input = pressed.as_ref().unwrap_or(input);
        remember_input(&mut self.last_input, input);
        // The history keeps what was really pressed, and a replay comes to the same.
        let quiet = self.input_of_cutscene(input);
        let input = quiet.as_ref().unwrap_or(input);
        self.state.tick += 1;
        let result = self.run_tick(world, dt, input);
        self.concluded(result)?;
        self.show_variables(world, dt, false)
    }

    /// How long the scripts ran since this was asked last, without the copying of the world into their views and
    /// back.
    pub fn take_script_time(&mut self) -> Duration {
        std::mem::take(&mut self.script_time)
    }

    /// Runs every `on tick(dt)`. Windowed engines call it once per rendered frame.
    pub fn frame_tick(&mut self, world: &mut World, dt: f32) -> Result<(), ScriptFault> {
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let result = self.run_frame(world, dt);
        self.concluded(result)
    }

    fn run_frame(&mut self, world: &mut World, dt: f32) -> Result<(), Halt> {
        self.stops.in_frame = true;
        self.carry_out(world)?;
        self.sync_structure(world)?;
        self.refresh_views(world)?;
        let start = web_time::Instant::now();
        let ran = self.with_physics(world, |host, world| {
            host.seeing(world, |host| host.run_hook_all(world, Lifecycle::Tick, 0, dt))
        });
        self.script_time += start.elapsed();
        self.or_later(ran, || Todo::EndFrame)?;
        self.end_frame(world)
    }

    fn end_frame(&mut self, world: &mut World) -> Result<(), Halt> {
        self.wrote_in = Lifecycle::Tick;
        self.writeback(world)?;
        self.carry_out(world)?;
        Ok(self.finish()?)
    }

    fn run_tick(&mut self, world: &mut World, dt: f32, input: &TickInput) -> Result<(), Halt> {
        self.stops.in_frame = false;
        self.age_drawings(world);
        self.tick_length = dt;
        // Tasks are stamped with, and held to `within` by, the host's ticks.
        self.vm.set_current_tick(self.state.tick);
        let advanced = self.vm.advance_timers(1, Duration::from_secs_f32(dt));
        self.trap(advanced, "host", None)?;
        self.ensure_pipeline(world);
        self.sync_structure(world)?;
        self.apply_input(input)?;
        // A script that was made at the end of the last tick may have asked for something.
        self.carry_out(world)?;
        #[cfg(feature = "nanite")]
        {
            self.run_weather(world);
            self.run_blends(world, dt);
            self.run_orders(world);
            self.run_animation_events(world);
            self.run_navigation(world);
            self.run_cells(world);
        }
        self.run_cameras(world, dt);
        self.run_cutscene(world, dt);
        self.refresh_views(world)?;
        let moved = self.run_tweens(world, dt);
        self.trap(moved, "tween", None)?;
        let start = web_time::Instant::now();
        let ran = self.with_physics(world, |host, world| host.run_scripts(world, 0, dt));
        self.script_time += start.elapsed();
        self.or_later(ran, || Todo::EndScripts)?;
        self.end_scripts(world)
    }

    /// Everything of a fixed tick that runs scripts, from its part `from` on.
    fn run_scripts(&mut self, world: &mut World, from: u8, dt: f32) -> Result<(), Halt> {
        for part in from..10 {
            let ran = match part {
                0 => self.bind_new(world),
                _ => self.seeing(world, |host| host.run_part(world, part, dt)),
            };
            self.or_later(ran, || Todo::Scripts(part + 1, dt))?;
        }
        Ok(())
    }

    fn run_part(&mut self, world: &World, part: u8, dt: f32) -> Result<(), Halt> {
        match part {
            1 => self.tell_changes(),
            2 => {
                let hits = self.deliver_hits(world, 0, None);
                // A stop in here still leaves the parts after this one to do.
                let hits = self.or_later(hits, || Todo::Said(0, 0));
                hits.and_then(|()| self.tell_said(world, 0, 0))
            }
            #[cfg(feature = "nanite")]
            3 => {
                let contacts = self.deliver_contacts(world);
                let contacts = self.or_later(contacts, || Todo::Water(0, 0));
                let water = contacts.and_then(|()| self.tell_water(world, 0, 0));
                let water = self.or_later(water, || Todo::Breaks(0, 0));
                water.and_then(|()| self.tell_breaks(world, 0, 0))
            }
            4 => self.deliver_figures(world),
            5 => {
                let tasks = self.deliver_tasks(world);
                self.or_later(tasks, || Todo::Outside).and_then(|()| self.deliver_outside(world, true)).map(drop)
            }
            6 => {
                let ready = self.resume_ready(world);
                // A stop among the timers still leaves the started calls to do.
                self.or_later(ready, || Todo::Started).and_then(|()| self.deliver_started(world))
            }
            7 => self.run_enable_changes(world, 0),
            8 => self.run_hook_all(world, Lifecycle::FixedTick, 0, dt),
            9 => self.call_test(),
            _ => Ok(()),
        }
    }

    /// Carries out what the scripts asked of the weather, of the agents, of figures that walk by themselves and of the cameras,
    /// and their explosions.
    fn carry_out(&mut self, world: &mut World) -> Result<(), ScriptFault> {
        #[cfg(feature = "nanite")]
        {
            self.apply_soft_motion(world);
            let done = self.carry_out_weather(world);
            self.trap(done, "weather", None)?;
            let done = self.carry_out_blends(world);
            self.trap(done, "environment", None)?;
            let done = self.carry_out_orders(world);
            self.trap(done, "locomotion", None)?;
            let done = self.carry_out_navigation(world);
            self.trap(done, "navigation", None)?;
            let done = self.hold_cells();
            self.trap(done, "loading", None)?;
            let done = self.carry_out_explosions(world);
            self.trap(done, "explosions", None)?;
        }
        let done = self.begin_cutscene(world).and_then(|()| self.carry_out_cameras(world)).and_then(|()| self.end_cutscene(world));
        self.trap(done, "cameras", None)
    }

    /// Takes the tasks of what the scripts asked for, which would end when tasks are delivered.
    fn hold_requests(&mut self) -> Result<(), ScriptFault> {
        #[cfg(feature = "nanite")]
        {
            let held = self.hold_weather().and_then(|()| self.hold_blends()).and_then(|()| self.hold_navigation()).and_then(|()| self.hold_cells()).and_then(|()| self.hold_orders());
            let held = held.and_then(|()| self.hold_animation_events());
            self.trap(held, "requests", None)?;
        }
        let held = self.hold_cameras().and_then(|()| self.hold_cutscene());
        self.trap(held, "requests", None)
    }

    /// Runs `scripts`, whose questions about the world are answered by this one.
    fn seeing<R>(&mut self, _world: &World, scripts: impl FnOnce(&mut Self) -> R) -> R {
        #[cfg(feature = "nanite")]
        if self.is_3d {
            return physics3d::see(_world, || scripts(self));
        }
        scripts(self)
    }

    fn end_scripts(&mut self, world: &mut World) -> Result<(), Halt> {
        self.wrote_in = Lifecycle::FixedTick;
        self.writeback(world)?;
        self.carry_out(world)?;
        let ran = self.drain_queues(world);
        self.or_later(ran, || Todo::EndFixed)?;
        self.end_fixed(world)
    }

    fn end_fixed(&mut self, world: &mut World) -> Result<(), Halt> {
        if std::mem::take(&mut self.has_spawned) {
            // What `on ready` of the new ones wrote and asked for. Physics makes their bodies in the step that comes now, and the views
            // show what became of those in the next tick, so it would be lost.
            self.writeback(world)?;
            self.carry_out(world)?;
        }
        self.drive_bodies(world);
        let drawn = self.hand_drawings(world);
        self.trap(drawn, "debug", None)?;
        Ok(self.finish()?)
    }

    /// Runs `scripts` with the world's physics in the hands of `physics3d`, where scripts reach it.
    fn with_physics<R>(&mut self, world: &mut World, scripts: impl FnOnce(&mut Self, &mut World) -> R) -> R {
        #[cfg(feature = "nanite")]
        if self.is_3d {
            let hands = self.space.hands.clone();
            hands.borrow_mut().take(world);
            let out = physics3d::lend(&hands, || scripts(self, world));
            hands.borrow_mut().give(world);
            return out;
        }
        if self.named.plane {
            let hands = self.plane.clone();
            hands.borrow_mut().take(world);
            let out = plane2d::lend(&hands, || scripts(self, world));
            hands.borrow_mut().give(world);
            return out;
        }
        scripts(self, world)
    }

    /// The scripts that run next belong to `instance`, and so do the tasks they start.
    fn run_as(&mut self, instance: Option<(u32, EntityId)>) {
        self.vm.set_current_owner(instance.map(|(id, _)| u64::from(id)));
        #[cfg(feature = "nanite")]
        if self.is_3d {
            self.space.hands.borrow_mut().asker = instance.map(|(_, entity)| entity);
        }
        if self.named.plane {
            self.plane.borrow_mut().asker = instance.map(|(_, entity)| entity);
        }
    }

    /// Prints what is wrong, once.
    pub(super) fn say(&mut self, problem: String) {
        say(&mut self.output, &mut self.said, problem);
    }

    /// What the scripts printed since the last call. Only the newest 64 KiB are kept until then.
    pub fn take_output(&mut self) -> String {
        self.collect_output();
        self.hear_outside();
        std::mem::take(&mut self.output)
    }

    /// How much the scripts printed that nobody has taken yet.
    fn printed(&mut self) -> usize {
        self.collect_output();
        self.output.len()
    }

    /// Forgets what was printed since [`Self::printed`] gave this.
    fn forget_output(&mut self, since: usize) {
        self.collect_output();
        if self.output.is_char_boundary(since) {
            self.output.truncate(since);
        }
    }

    fn collect_output(&mut self) {
        const KEPT: usize = 64 * 1024;
        let text = self.vm.take_output();
        if text.is_empty() {
            return;
        }
        self.output.push_str(&text);
        if self.output.len() > KEPT {
            let mut cut = self.output.len() - KEPT;
            while !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            self.output.drain(..cut);
        }
    }

    fn finish(&mut self) -> Result<(), ScriptFault> {
        self.collect_output();
        let tick = self.state.tick;
        self.stops.finish_tick(&mut self.vm, tick);
        self.hear_wishes()?;
        let ended = self.vm.finish_tick();
        // Routines from before a reload made things that lack what their class has gained since.
        for missed in self.vm.take_missed() {
            let said = hidl_debug::describe_missed(self.vm.program(), &missed);
            self.output.push_str(&said);
            self.output.push('\n');
        }
        ended.map_err(|trap| self.host_fault(tick, trap))
    }

    fn host_fault(&self, tick: u64, trap: Trap) -> ScriptFault {
        ScriptFault {
            tick,
            entity: None,
            type_name: "host".into(),
            hook: "tick",
            path: String::new(),
            line: 0,
            message: trap.to_string(),
        }
    }

    fn trap<T>(
        &self,
        result: Result<T, Trap>,
        hook: &'static str,
        instance: Option<&Instance>,
    ) -> Result<T, ScriptFault> {
        result.map_err(|trap| {
            let mut fault = self.fault_of(hook, instance);
            fault.message = trap.to_string();
            fault
        })
    }

    /// The fault the VM is holding, attributed to `instance`'s `hook`.
    fn fault_of(&self, hook: &'static str, instance: Option<&Instance>) -> ScriptFault {
        let tick = self.state.tick;
        let (path, line) = self.vm.fault_place(PRELUDE_PATH).unwrap_or_default();
        let path = path.to_owned();
        let message = match self.vm.fault() {
            Some(f) => {
                let several = self.several(&f.reason, instance);
                format!("{} {}", f.reason.code(), several.unwrap_or_else(|| hidl_debug::describe_reason(&f.reason)))
            }
            None => "script error".into(),
        };
        ScriptFault {
            tick,
            entity: instance.map(|i| i.entity),
            type_name: instance.map_or_else(|| "host".into(), |i| i.type_name.to_string()),
            hook,
            path,
            line,
            message,
        }
    }

    /// What to say when a script asked for a name that several entities below its own have.
    fn several(&self, reason: &hidl_runtime::vm::Reason, instance: Option<&Instance>) -> Option<String> {
        let hidl_runtime::vm::Reason::Missing { name, .. } = reason else { return None };
        let ways = self.names.ways(instance?.entity, name);
        (ways.len() > 1).then(|| hidl_compiler::gameplay::several(name, &ways))
    }

    /// Checks the VM after a script entry: a fault, or a suspension to remember for `owner`. Calls that began in it as
    /// tasks and wait now belong to the entity whose script made them.
    fn after_call(
        &mut self,
        result: Result<Value, Trap>,
        hook: &'static str,
        owner: Option<usize>,
    ) -> Result<Value, ScriptFault> {
        for (handle, owner) in self.vm.take_begun() {
            self.state.suspended.extend(owner.and_then(|id| Some((handle, u32::try_from(id).ok()?))));
        }
        match result {
            Err(Trap::Suspended(handle)) => {
                if let Some(owner) = owner {
                    let id = self.state.instances[owner].id;
                    self.state.suspended.push((handle, id));
                }
                Ok(Value::Null)
            }
            // A mistake in a started call is one of its task. Whoever waits for it hears of it.
            Err(_) if self.vm.fail_started() => Ok(Value::Null),
            Err(trap) => {
                let mut fault = self.fault_of(hook, owner.map(|i| &self.state.instances[i]));
                if self.vm.fault().is_none() {
                    fault.message = trap.to_string();
                }
                self.failed(fault)
            }
            Ok(value) => {
                if self.vm.fault().is_some() {
                    let fault = self.fault_of(hook, owner.map(|i| &self.state.instances[i]));
                    return self.failed(fault);
                }
                Ok(value)
            }
        }
    }

    /// Lets the game go on without a call that fails, and say so once in its output. Without this the scripts of
    /// the whole game stand still after it, which is right where somebody can look at it, go back and mend it. It
    /// also goes on while a debugger is there that doesn't want to stop at faults.
    pub fn go_on_after_faults(&mut self) {
        self.goes_on = true;
    }

    fn failed(&mut self, fault: ScriptFault) -> Result<Value, ScriptFault> {
        // Without its object a behaviour can't come into the game, see `bind_all`.
        if !(self.goes_on || self.stops.lets_faults_pass()) || fault.hook == CONSTRUCT {
            return Err(fault);
        }
        self.leave_out(&fault);
        Ok(Value::Null)
    }

    fn leave_out(&mut self, fault: &ScriptFault) {
        let ScriptFault { type_name, hook, path, line, message, .. } = fault;
        let (place, told) = match path.is_empty() {
            true => (message.clone(), message.clone()),
            false => (format!("{path}:{line}"), format!("{path}:{line}: {message} ({type_name}, {hook})")),
        };
        self.collect_output();
        // Once for each place, whatever the numbers in the message are.
        if self.said.len() < 1000 && self.said.insert(place) {
            self.output.push_str(&told);
            self.output.push('\n');
        }
        self.vm.abandon();
        // Else a tick could not be kept for going back, because the last call in it failed.
        self.vm.forget_fault();
    }

    // ---- views ------------------------------------------------------------------------------

    fn sync_structure(&mut self, world: &World) -> Result<(), ScriptFault> {
        let population = world.population();
        if self.changes.population == population {
            return Ok(());
        }
        if world.iter().map(|(id, _)| id).eq(self.state.order.iter().copied()) {
            self.changes.population = population;
            return Ok(());
        }
        let order: Vec<EntityId> = world.iter().map(|(id, _)| id).collect();
        let result = self.rebuild_structure(world, order);
        self.trap(result, "sync structure", None)?;
        self.changes.population = population;
        Ok(())
    }

    fn rebuild_structure(&mut self, world: &World, order: Vec<EntityId>) -> Result<(), Trap> {
        let anchor = self.globals.anchor;
        let heap = self.vm.heap_mut();
        // What keeps the views alive, by the index of the entity. A field for each would have to be looked for.
        let alive = match heap.object(anchor)?.get("views") {
            Some(Value::List(list)) => *list,
            _ => {
                let list = heap.alloc_list()?;
                heap.set_field(anchor, "views", Value::List(list))?;
                list
            }
        };
        for (id, view) in self.state.views.take_gone(world) {
            heap.list_set(alive, id.index(), Value::Null)?;
            // A script may still hold it, and can ask.
            heap.set_field(view.handle, "enabled", Value::Bool(false))?;
            self.names.gone(id);
        }
        for _ in heap.list(alive)?.len()..=order.last().map_or(0, |last| last.index()) {
            heap.push(alive, Value::Null)?;
        }
        let mut untagged: Option<Value> = None;
        for &id in &order {
            if self.state.views.get(&id).is_some() {
                continue;
            }
            let heap = self.vm.heap_mut();
            let handle = heap.alloc_object()?;
            let pose = heap.alloc_object()?;
            heap.list_set(alive, id.index(), Value::Object(handle))?;
            heap.set_field(handle, "id", Value::Int(entity_key(id) as i64))?;
            let name = world.entity(id).map(|e| e.name.clone()).unwrap_or_default();
            heap.set_field(handle, "name", Value::Text(name.as_str().into()))?;
            heap.set_field(handle, "enabled", Value::Bool(true))?;
            // Most have none, and those that come together share the list that says so.
            let none = match &untagged {
                Some(none) => none.clone(),
                None => untagged.insert(shown_tags(heap, &[])?).clone(),
            };
            heap.set_field(handle, "tags", none)?;
            heap.set_field(handle, "pose", Value::Object(pose))?;
            close(heap, handle, if self.is_3d { "Entity" } else { "me" })?;
            close(heap, pose, if self.is_3d { "Pose3D" } else { "Pose" })?;
            self.state.views.insert(
                id,
                View {
                    handle,
                    pose,
                    seen: Default::default(),
                    known: None,
                    slots: Slots::default(),
                    spatial: None,
                    shadow: Shadow {
                        // A value no entity has, so the first refresh writes every field.
                        position: Vec2::splat(f32::NAN),
                        world_position: Vec2::splat(f32::NAN),
                        scale: Vec2::splat(f32::NAN),
                        rotation: f32::NAN,
                        enabled: true,
                        ..Shadow::default()
                    },
                    comps: Vec::new(),
                    moved: None,
                },
            );
            self.build_component_views(world, id)?;
            if let Some(view) = self.state.views.get(&id) {
                self.touched.adopt(id, view);
            }
        }
        self.state.order = order;
        self.note_bodies();
        self.other_entities = true;
        self.note_entities();
        let count = Value::Int(self.state.order.len() as i64);
        self.vm.heap_mut().set_field(self.globals.world_view, "count", count)
    }

    /// Tells `physics2d` or `physics3d` the views of the entities, which their answers name.
    fn note_entities(&mut self) {
        if self.named.plane {
            let views = self.state.views.0.iter().flatten();
            let mut plane = self.plane.borrow_mut();
            plane.set_entities(views.clone().map(|(id, view)| (*id, view.handle)));
            let is_camera = |view: &View| view.comps.iter().any(|comp| comp.ty.kind2d == Some(Kind2D::Camera));
            plane.set_cameras(views.filter(|(_, view)| is_camera(view)).map(|(id, _)| *id));
        }
        #[cfg(feature = "nanite")]
        if self.is_3d {
            let views = self.state.views.0.iter().flatten();
            let mut hands = self.space.hands.borrow_mut();
            hands.set_entities(views.clone().map(|(id, view)| (*id, view.handle)));
            let has = |view: &View, kind| view.comps.iter().any(|comp| comp.ty.kind3d == Some(kind));
            hands.set_grounds(views.clone().filter(|(_, view)| has(view, Kind3D::Ground)).map(|(id, _)| *id));
            hands.set_cameras(views.filter(|(_, view)| has(view, Kind3D::Camera)).map(|(id, _)| *id));
        }
    }

    /// Gives the view of `id` a field for each named built-in component.
    fn build_component_views(&mut self, world: &World, id: EntityId) -> Result<(), Trap> {
        let entries = world
            .get::<ComponentNames>(id)
            .map(|names| names.entries.clone())
            .unwrap_or_default();
        for (field, type_name) in entries {
            if self.catalog_has(&type_name) {
                continue;
            }
            self.add_component_view(world, id, &field, &type_name)?;
        }
        // The settings of the pipeline are viewed whether or not the scene names them.
        #[cfg(feature = "effects")]
        if world.get::<crate::components2d::PipelineSettings2D>(id).is_some()
            && let Some(view) = self.state.views.get(&id)
            && !view.comps.iter().any(|comp| comp.ty.is_pipeline)
        {
            self.add_component_view(world, id, "pipeline", crate::assets2d::RENDER_PIPELINE)?;
        }
        #[cfg(feature = "nanite")]
        if self.named.space.environment
            && pipeline3d::is_environment(world, id)
            && let Some(view) = self.state.views.get(&id)
            && !view.comps.iter().any(|comp| comp.ty.kind3d == Some(Kind3D::Environment))
        {
            self.add_component_view(world, id, "environment", "Horizon.Rendering.Environment3D")?;
        }
        Ok(())
    }

    fn catalog_has(&self, name: &str) -> bool {
        self.catalog.behaviours.iter().any(|b| b.name == name)
            || self.catalog.components.iter().any(|c| c.name == name)
    }

    fn add_component_view(
        &mut self,
        world: &World,
        id: EntityId,
        field: &str,
        type_name: &str,
    ) -> Result<(), Trap> {
        let Some(view) = self.state.views.get(&id) else {
            return Ok(());
        };
        if view.comps.iter().any(|c| c.field == field) {
            return Ok(());
        }
        let view_handle = view.handle;
        let Some(ty) = self.comp_type(type_name) else {
            return Ok(());
        };
        let comps = self.state.views.get(&id).map_or(&[][..], |view| &view.comps);
        let nth = comps.iter().filter(|comp| Rc::ptr_eq(&comp.ty, &ty)).count();
        let Some(props) = read_props(&self.registry, world, id, &ty, nth) else {
            return Ok(());
        };
        let taken = |views: &Views, pipeline: Handle<Object>| {
            let mut comps = views.0.iter().flatten().flat_map(|(_, view)| &view.comps);
            comps.any(|comp| comp.handle == pipeline)
        };
        #[cfg(feature = "nanite")]
        let (environment, maker) = match ty.kind3d.filter(|_| self.is_3d) {
            Some(Kind3D::Environment) => (self.globals.environment, None),
            Some(kind) => (None, kind.maker()),
            None => (None, None),
        };
        #[cfg(not(feature = "nanite"))]
        let (environment, maker) = (None, None::<&str>);
        let maker = if ty.is_body { Some("make_body_view") } else { ty.kind2d.map(Kind2D::maker).or(maker) };
        let body_handle = if ty.is_pipeline && !taken(&self.state.views, self.globals.pipeline) {
            Some(self.globals.pipeline)
        } else if let Some(environment) = environment
            && !taken(&self.state.views, environment)
        {
            Some(environment)
        } else if let Some(maker) = maker {
            let make = self.vm.program().lookup(PRELUDE_PATH, maker);
            if let Some(fn_id) = make {
                match self.stops.aside(&mut self.vm).call(fn_id, &[]) {
                    Ok(Value::Object(h)) if self.vm.fault().is_none() => Some(h),
                    _ => None,
                }
            } else {
                None
            }
        } else {
            None
        };
        let heap = self.vm.heap_mut();
        let handle = match body_handle {
            Some(h) => h,
            None => heap.alloc_object()?,
        };
        for (name, value) in &props {
            ty.names(name, |names| mirror(heap, handle, names, value))?;
        }
        #[cfg(feature = "nanite")]
        let asks = ty.kind3d.is_some_and(Kind3D::asks);
        #[cfg(not(feature = "nanite"))]
        let asks = false;
        if asks || ty.kind2d == Some(Kind2D::Camera) {
            heap.set_field(handle, "_entity", Value::Int(entity_key(id) as i64))?;
        }
        heap.set_field(view_handle, field, Value::Object(handle))?;
        let mut groups = Vec::with_capacity(ty.groups.len());
        for (name, group) in &ty.groups {
            let Some(props) = read_props(&self.registry, world, id, group, nth) else { continue };
            // The roots of the prelude have theirs already, and a script may keep one.
            let own = match heap.object(handle)?.get(name) {
                Some(Value::Object(own)) => *own,
                _ => heap.alloc_object()?,
            };
            for (name, value) in &props {
                group.names(name, |names| mirror(heap, own, names, value))?;
            }
            heap.set_field(handle, name, Value::Object(own))?;
            close(heap, own, name)?;
            groups.push(CompView::new(format!("{field}.{name}"), group.clone(), nth, own, props));
        }
        // The view of the pipeline is a part and a name of its own.
        close(heap, handle, self.registry.written_name(type_name))?;
        let body = ty.is_body;
        if let Some(view) = self.state.views.get_mut(&id) {
            view.comps.push(CompView::new(field.to_owned(), ty, nth, handle, props));
            view.comps.extend(groups);
        }
        if body {
            self.note_bodies();
        }
        Ok(())
    }

    /// Nearly no entity has a body, and each step asks for them twice.
    fn note_bodies(&mut self) {
        #[cfg(feature = "gameplay")]
        {
            let State { bodies, order, views, .. } = &mut self.state;
            let has = |id: &&EntityId| views.get(id).is_some_and(|view| view.comps.iter().any(|c| c.ty.is_body));
            bodies.clear();
            bodies.extend(order.iter().filter(has));
        }
    }

    /// What is known of the registered component type `type_name`.
    fn comp_type(&mut self, type_name: &str) -> Option<Rc<CompType>> {
        if let Some(ty) = self.comp_types.get(type_name) {
            return Some(ty.clone());
        }
        let slot = self.registry.component_slot(type_name)?;
        let properties = self.registry.properties(type_name).unwrap_or_default();
        let table = if self.is_3d { &schema::D3 } else { &schema::D2 };
        let component = table.component(type_name);
        let names = |part: Part| {
            let of = properties.iter().filter(move |property| part.names(property.name));
            of.map(|property| PropertyNames::new(property.name, Some(property.kind), component)).collect()
        };
        let group = |name: &'static str| {
            let ty = CompType {
                name: type_name.to_owned(),
                slot,
                part: Part::Group(name),
                groups: Vec::new(),
                is_body: false,
                is_sprite: false,
                is_pipeline: false,
                has_switch: false,
                #[cfg(feature = "nanite")]
                kind3d: None,
                kind2d: None,
                properties: names(Part::Group(name)),
            };
            (name, Rc::new(ty))
        };
        let ty = Rc::new(CompType {
            name: type_name.to_owned(),
            slot,
            part: Part::Own,
            groups: self.registry.groups(type_name).into_iter().map(group).collect(),
            is_body: type_name == BODY,
            is_sprite: type_name == crate::assets2d::SPRITE_RENDERER,
            is_pipeline: type_name == crate::assets2d::RENDER_PIPELINE,
            has_switch: !self.registry.component_knows(type_name, "Enabled"),
            #[cfg(feature = "nanite")]
            kind3d: Kind3D::of(type_name),
            kind2d: Kind2D::of(type_name).filter(|_| !self.is_3d),
            properties: names(Part::Own),
        });
        self.comp_types.insert(type_name.to_owned(), ty.clone());
        Some(ty)
    }

    /// Puts the entities that came, went or have another name or other tags now where scripts look for them.
    fn show_names(&mut self) -> Result<(), Trap> {
        let heap = self.vm.heap_mut();
        let Some(Value::Object(scene)) = heap.object(self.globals.anchor)?.get("scene").cloned() else {
            return Err(Trap::ExpectedReference);
        };
        let by_tag = match heap.object(self.globals.world_view)?.get("by_tag") {
            Some(Value::Map(h)) => *h,
            _ => return Err(Trap::OutOfBounds),
        };
        let scripts = self.state.instances.iter().filter_map(|instance| match &instance.object {
            Value::Object(object) => Some(object.to_bits()),
            _ => None,
        });
        self.names.show(heap, &self.state.views, scene, by_tag, scripts)?;
        self.show_kinds()
    }

    /// Brings the `nodes` of those instances up to date below whose entity something came, went or was renamed.
    fn show_nodes(&mut self, world: &World) -> Result<(), Trap> {
        let owners = std::mem::take(&mut self.names.stale_owners);
        if !owners.is_empty() {
            for index in 0..self.state.instances.len() {
                if owners.contains(&self.state.instances[index].entity) {
                    self.rebuild_nodes(world, index)?;
                }
            }
        }
        Ok(())
    }

    /// The entities below that of an instance by their names, as far as one name is one entity.
    fn rebuild_nodes(&mut self, world: &World, index: usize) -> Result<(), Trap> {
        let instance = &self.state.instances[index];
        let Some(nodes) = instance.nodes else { return Ok(()) };
        let mut found: Vec<(&str, Option<Handle<Object>>)> = vec![];
        let mut places: HashMap<&str, usize> = HashMap::new();
        let mut queue: VecDeque<EntityId> = world.children_of(instance.entity).unwrap_or(&[]).iter().copied().collect();
        while let Some(id) = queue.pop_front() {
            let Some(entity) = world.entity(id) else { continue };
            queue.extend(entity.children());
            if entity.name.is_empty() {
                continue;
            }
            match places.entry(entity.name.as_str()) {
                Entry::Occupied(place) => found[*place.get()].1 = None,
                Entry::Vacant(place) => {
                    place.insert(found.len());
                    found.push((&entity.name, self.state.views.get(&id).map(|view| view.handle)));
                }
            }
        }
        let heap = self.vm.heap_mut();
        let there: Vec<_> = heap.object(nodes)?.iter().map(|(name, _)| name.clone()).collect();
        for name in there {
            if places.get(name.as_str()).is_none_or(|&place| found[place].1.is_none()) {
                heap.remove_field(nodes, name.as_str())?;
            }
        }
        for (name, view) in found {
            let Some(view) = view.map(Value::Object) else { continue };
            if heap.object(nodes)?.get(name) != Some(&view) {
                heap.set_field(nodes, name, view)?;
            }
        }
        Ok(())
    }

    fn apply_input(&mut self, input: &TickInput) -> Result<(), ScriptFault> {
        let result = (|| {
            let heap = self.vm.heap_mut();
            let frame = self.globals.input;
            for field in ["axes", "_held", "edges"] {
                let Some(Value::Map(table)) = heap.object(frame)?.get(field).cloned() else {
                    return Err(Trap::ExpectedReference);
                };
                // The same actions as last tick, as nearly always, only get their new values.
                let keys = heap.map(table)?.iter().map(|(k, _)| k.as_str());
                if !keys.eq(input.actions.iter().map(|(action, ..)| action.as_str())) {
                    let stale: Vec<Text> =
                        heap.map(table)?.iter().map(|(k, _)| k.clone()).collect();
                    for name in stale {
                        heap.map_remove(table, name.as_str())?;
                    }
                }
                for (action, axis, held, pressed) in &input.actions {
                    let value = match field {
                        "axes" => Value::F32(*axis),
                        "_held" => Value::Bool(*held),
                        _ => Value::Bool(*pressed),
                    };
                    heap.map_insert(table, action, value)?;
                }
            }
            let is_full = self.globals.asked.fullscreen_now;
            if *self.vm.global(is_full)? != Value::Bool(input.fullscreen) {
                self.vm.set_global(is_full, Value::Bool(input.fullscreen))?;
            }
            self.tell_button(input.button.as_deref())
        })();
        self.trap(result, "apply input", None)
    }

    /// Copies what the world changed since the last tick into the views. An entity nothing
    /// happened to costs a comparison: no heap write and no allocation.
    ///
    /// `position`, `rotation` and `scale` are the entity's own, relative to its parent, because
    /// that is what [`writeback`](Self::writeback) sets. `world_position` is the resolved one.
    fn refresh_views(&mut self, world: &World) -> Result<(), ScriptFault> {
        if self.everything {
            self.forget_what_is_known();
        }
        self.find_changed(world);
        let changed = std::mem::take(&mut self.changes.ids);
        let shown = self.refresh_inner(world, &changed).and_then(|()| self.show_names());
        let result = shown.and_then(|()| self.show_nodes(world));
        #[cfg(feature = "nanite")]
        let result = result.and_then(|()| self.show_weather(world)).and_then(|()| self.show_day(world));
        self.changes.ids = changed;
        #[cfg(debug_assertions)]
        if result.is_ok() {
            self.nothing_is_stale(world);
        }
        self.trap(result, "refresh views", None)
    }

    fn refresh_inner(&mut self, world: &World, changed: &[EntityId]) -> Result<(), Trap> {
        let heap = self.vm.heap_mut();
        for (n, &id) in changed.iter().enumerate() {
            self.state.views.fetch_ahead(changed, n, heap);
            let Some(entity) = world.entity(id) else { continue };
            let Some(view) = self.state.views.get_mut(&id) else {
                self.names.note(id, entity);
                continue;
            };
            let above = entity.parent().map(|parent| self.above.get(world, parent));
            let now = world.changed(id);
            let same = now.is_some() && now == view.known;
            view.known = now;
            // What only moves along with its parent has the name it had.
            if !same {
                self.names.note(id, entity);
            }
            let enabled = entity.enabled && above.is_none_or(|above| above.enabled);
            debug_assert_eq!(enabled, world.hierarchy_enabled(id));
            let local3d = entity
                .transform3d()
                .map(|local| (*local, view3d::world_position_below(world, id, *local, above)));
            let still = match (&view.spatial, local3d) {
                (Some(spatial), Some((local, world_position))) => spatial.shows(local, world_position),
                _ => false,
            };
            let known = !still && view.is_known(heap);
            let View { handle, pose, slots, shadow, spatial, .. } = view;
            let (handle, pose) = (*handle, *pose);
            if still {
                // Nothing to show.
            } else if let Some((local, world_position)) = local3d {
                if spatial.is_none() {
                    let new = View3D::new(heap, handle, pose)?;
                    self.touched.own(id, new.transform().to_bits());
                    self.touched.mark(id);
                    *spatial = Some(Box::new(new));
                    // Nothing in 2D has changed, now or later.
                    let Shadow { position, world_position, rotation, scale, .. } = shadow;
                    (*position, *world_position, *rotation, *scale) = Default::default();
                }
                if let Some(spatial) = spatial {
                    spatial.refresh(heap, local, world_position)?;
                }
            } else {
                let local = entity.transform();
                let world_position = if entity.parent().is_some() {
                    world.world_position(id).unwrap_or(local.position)
                } else {
                    local.position
                };
                if !same_vec(shadow.position, local.position) {
                    let v = vec2(local.position);
                    put(heap, handle, &mut slots.position, "position", v.clone())?;
                    put(heap, pose, &mut slots.pose_position, "position", v)?;
                    shadow.position = local.position;
                }
                if !same_vec(shadow.world_position, world_position) {
                    put(heap, handle, &mut slots.world_position, "world_position", vec2(world_position))?;
                    shadow.world_position = world_position;
                }
                if shadow.rotation != local.rotation {
                    let r = degrees(local.rotation);
                    put(heap, handle, &mut slots.rotation, "rotation", r.clone())?;
                    put(heap, pose, &mut slots.pose_rotation, "rotation", r)?;
                    shadow.rotation = local.rotation;
                }
                if !same_vec(shadow.scale, local.scale) {
                    let s = vec2(local.scale);
                    put(heap, handle, &mut slots.scale, "scale", s.clone())?;
                    put(heap, pose, &mut slots.pose_scale, "scale", s)?;
                    shadow.scale = local.scale;
                }
            }
            if shadow.enabled != enabled {
                put(heap, handle, &mut slots.enabled, "enabled", Value::Bool(enabled))?;
                shadow.enabled = enabled;
            }
            debug_assert!(!same || shadow.tags == entity.tags);
            if !same && shadow.tags != entity.tags {
                let tags = shown_tags(heap, &entity.tags)?;
                put(heap, handle, &mut slots.tags, "tags", tags)?;
                shadow.tags.clone_from(&entity.tags);
            }
            if known {
                // It had no list in it, and the host wrote none.
                view.note_plain(heap);
                if view.seen.iter().zip(view.objects()).any(|(seen, object)| object.is_some() && seen.0.is_none()) {
                    self.touched.mark(id);
                }
            }
            // Nobody tells when what the physics of a character or an arm says changes.
            let mut restless = above.is_some_and(|above| above.arm);
            for comp in &mut view.comps {
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::Character)
                    && let Some(physics) = world.resources.get::<Physics3D>()
                {
                    restless = true;
                    let now = physics.character(id).unwrap_or_default();
                    physics3d::show_character(heap, comp.handle, &mut comp.character, now)?;
                }
                #[cfg(feature = "nanite")]
                if self.named.space.total_mass
                    && comp.ty.kind3d == Some(Kind3D::Rigid)
                    && let Some(physics) = world.resources.get::<Physics3D>()
                {
                    restless = true;
                    let now = physics.weight(id).unwrap_or(0.0);
                    if heap.object(comp.handle)?.get("total_mass").and_then(read_f32) != Some(now) {
                        heap.set_field(comp.handle, "total_mass", Value::F32(now))?;
                    }
                }
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::Animator)
                    && let Some(animator) = world.get::<Animator3D>(id)
                {
                    physics3d::show_animation(heap, comp.handle, &mut comp.time, animator)?;
                    physics3d::show_shapes(heap, comp.handle, world, id, animator)?;
                }
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::Breakable)
                    && let Some(breaks) = world.get::<Breakable3D>(id)
                {
                    physics3d::show_breakable(heap, comp.handle, breaks)?;
                }
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::Ragdoll)
                    && let Some(ragdoll) = world.get::<Ragdoll3D>(id)
                {
                    physics3d::show_ragdoll(heap, comp.handle, ragdoll)?;
                }
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::Locomotion)
                    && let Some(walks) = world.get::<Locomotion3D>(id)
                {
                    restless = true;
                    physics3d::show_locomotion(heap, comp.handle, walks)?;
                }
                #[cfg(feature = "nanite")]
                if self.is_3d
                    && comp.ty.kind3d == Some(Kind3D::NavMeshAgent)
                    && let Some(agent) = world.get::<NavMeshAgent3D>(id)
                {
                    physics3d::show_nav_mesh_agent(heap, comp.handle, agent)?;
                }
                #[cfg(feature = "nanite")]
                if self.is_3d && comp.ty.kind3d == Some(Kind3D::Path) {
                    // It gets longer with the scale of its parents too.
                    restless = true;
                    physics3d::show_path(heap, comp.handle, world, id)?;
                }
                if comp.ty.kind2d == Some(Kind2D::Animator)
                    && let Some(animator) = world.get::<Animator2D>(id)
                {
                    plane2d::show_animation(heap, comp.handle, &mut comp.time, animator)?;
                }
                let (slot, part) = (comp.ty.slot, comp.ty.part);
                if same && comp.own_values {
                    debug_assert_ne!(self.registry.component_unchanged(world, id, slot, comp.nth, part, &comp.shadow), Some(false));
                    continue;
                }
                let (ty, object) = (&comp.ty, comp.handle);
                let (mut shown, mut known) = (Ok(()), None);
                let mut show = |name: &str, value: &Doc| {
                    known.get_or_insert_with(|| is_current(comp.seen, comp.lists, &comp.fields, heap, object));
                    let done = ty.names(name, |names| mirror(heap, object, names, value));
                    if shown.is_ok() {
                        shown = done;
                    }
                };
                comp.own_values = self.registry.reread_component(world, id, slot, comp.nth, part, &mut comp.shadow, &mut show);
                if comp.own_values {
                    shown?;
                    if known == Some(true) {
                        comp.note(heap);
                        if comp.seen.0.is_none() {
                            self.touched.mark(id);
                        }
                        self.touched.own_lists(id, comp, heap);
                    }
                    continue;
                }
                // It says more than what is in the component.
                restless = true;
                if self.registry.component_unchanged(world, id, slot, comp.nth, part, &comp.shadow) != Some(false) {
                    continue;
                }
                let Some(props) = read_props(&self.registry, world, id, &comp.ty, comp.nth) else {
                    continue;
                };
                for (name, value) in &props {
                    if comp.shadow.iter().any(|(k, v)| k == name && v == value) {
                        continue;
                    }
                    comp.ty.names(name, |names| mirror(heap, comp.handle, names, value))?;
                }
                comp.set_shadow(props);
            }
            self.changes.set_restless(id, restless);
        }
        Ok(())
    }

    /// Copies what the scripts changed in the views (including `me.pose.*` and `me.sprite.*`)
    /// back into the world.
    fn writeback(&mut self, world: &mut World) -> Result<(), ScriptFault> {
        if self.everything {
            self.forget_what_is_known();
        }
        let changed = self.find_touched(world);
        for (n, &id) in changed.iter().enumerate() {
            self.state.views.fetch_ahead(&changed, n, self.vm.heap());
            if !world.contains(id) {
                continue;
            }
            let Some(view) = self.state.views.get(&id) else { continue };
            let posed = !view.is_known(self.vm.heap_mut());
            let plain = posed && self.writeback_3d(world, id);
            #[cfg(feature = "nanite")]
            if self.is_3d {
                let result = self.animate(world, id);
                self.trap(result, "Animator3D", None)?;
            }
            if !self.is_3d {
                let result = self.carry_out_2d(world, id);
                self.trap(result, "requests", None)?;
            }
            self.writeback_one(world, id, posed);
            if posed && let Some(view) = self.state.views.get_mut(&id) {
                let heap = self.vm.heap_mut();
                if plain { view.note_plain(heap) } else { view.note(heap) }
            }
            self.touched.settle(id, &self.state.views, self.vm.heap());
        }
        #[cfg(feature = "nanite")]
        if self.is_3d {
            let result = self.carry_out_3d(world, &changed);
            self.trap(result, "requests", None)?;
        }
        self.touched.changed = changed;
        Ok(())
    }

    /// Does what the scripts asked for through the functions of the views of this entity in 2D.
    fn carry_out_2d(&mut self, world: &mut World, id: EntityId) -> Result<(), Trap> {
        let Some(view) = self.state.views.get_mut(&id) else { return Ok(()) };
        for comp in &mut view.comps {
            let heap = self.vm.heap_mut();
            match comp.ty.kind2d {
                None => {}
                Some(Kind2D::Audio) => self.sounds.take_from(heap, comp.handle, id)?,
                Some(kind @ (Kind2D::Camera | Kind2D::Rigid | Kind2D::Particles)) => {
                    plane2d::carry_out(kind, heap, comp.handle, world, id)?;
                }
                Some(Kind2D::Animator) => {
                    let started = plane2d::animate(heap, comp.handle, &mut comp.time, world, id)?;
                    let Some(clip) = started else { continue };
                    // The component has these now, and a script may have written others after it.
                    for (name, value) in &mut comp.shadow {
                        match name.as_str() {
                            "Clip" => *value = Doc::String(clip.clone()),
                            "Playing" => *value = Doc::Bool(true),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Starts the animations the scripts asked for on this entity.
    #[cfg(feature = "nanite")]
    fn animate(&mut self, world: &mut World, id: EntityId) -> Result<(), Trap> {
        let Some(view) = self.state.views.get_mut(&id) else { return Ok(()) };
        for comp in view.comps.iter_mut().filter(|comp| comp.ty.kind3d == Some(Kind3D::Animator)) {
            let started = physics3d::animate(self.vm.heap_mut(), comp.handle, &mut comp.time, world, id)?;
            let Some(clip) = started else { continue };
            // The component has these now. Written once more they would start the clip without its fade.
            for (name, value) in &mut comp.shadow {
                match name.as_str() {
                    "clip" => *value = Doc::String(clip.clone()),
                    "playing" => *value = Doc::Bool(true),
                    "blend" => *value = Doc::String(String::new()),
                    "blend_weight" => *value = Doc::Number(0.0),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Moves an entity in 3D to where the scripts put it. Returns whether its pose is known to have no list in it.
    fn writeback_3d(&mut self, world: &mut World, id: EntityId) -> bool {
        let Some(view) = self.state.views.get_mut(&id) else { return false };
        let Some(spatial) = &mut view.spatial else { return false };
        match spatial.write_back(self.vm.heap_mut(), world, id) {
            Ok(Wrote { moved, plain }) => {
                if moved {
                    view.moved = Some((self.state.tick, self.wrote_in));
                }
                plain
            }
            Err(problem) => {
                let name = world.entity(id).map_or("", |entity| entity.name.as_str());
                self.say(format!("'{name}': {problem}"));
                false
            }
        }
    }

    /// Does what the scripts asked for through the functions of the views of these entities.
    #[cfg(feature = "nanite")]
    fn carry_out_3d(&mut self, world: &mut World, changed: &[EntityId]) -> Result<(), Trap> {
        let heap = self.vm.heap_mut();
        if let Some(asked) = heap.object(self.globals.input)?.get("_capture")
            && let Value::Bool(on) = *asked
        {
            heap.set_field(self.globals.input, "_capture", Value::Null)?;
            self.space.capture_mouse = Some(on);
        }
        let mut wrong = vec![];
        for &id in changed {
            let Some(view) = self.state.views.get(&id) else { continue };
            for comp in &view.comps {
                if let Some(kind) = comp.ty.kind3d
                    && world.contains(id)
                {
                    if kind == Kind3D::Outfit {
                        outfits::change(heap, comp.handle, world, id, &mut wrong)?;
                    }
                    physics3d::carry_out(kind, heap, comp.handle, world, id, &mut self.sounds)?;
                }
            }
        }
        wrong.into_iter().for_each(|why| self.say(why));
        Ok(())
    }

    /// `posed` is whether a script may have changed the pose or `enabled`.
    fn writeback_one(&mut self, world: &mut World, id: EntityId, posed: bool) {
        let Some(view) = self.state.views.get_mut(&id) else { return };
        let heap = &*self.vm.heap_mut();
        let Ok(fields) = heap.object(view.handle) else { return };
        let enabled = if posed { peek(fields, &mut view.slots.enabled, "enabled") } else { None };
        // The pose of an entity in 3D was written back already.
        let flat = posed && view.spatial.is_none();
        let peek = |fields, slot, name| if flat { peek(fields, slot, name) } else { None };
        let pose = if flat { heap.object(view.pose).ok() } else { None };
        let (slots, shadow) = (&mut view.slots, &view.shadow);

        // What the script left in the view. Each axis counts that was set in `pose` or beside it, and the one in `pose`
        // where it was set in both.
        let mut next_position = shadow.position;
        let mut next_rotation = shadow.rotation;
        let mut next_scale = shadow.scale;
        let changed_vec = |names: [Option<&Value>; 2], was: Vec2| {
            let mut now = was;
            for read in names.into_iter().rev().flatten().filter_map(|v| read_vec2(heap, v)) {
                now = Vec2::from_array(std::array::from_fn(|axis| {
                    if read[axis].to_bits() == was[axis].to_bits() { now[axis] } else { read[axis] }
                }));
            }
            Some(now).filter(|now| !same_vec(*now, was))
        };
        let at = pose.and_then(|p| peek(p, &mut slots.pose_position, "position"));
        let position = peek(fields, &mut slots.position, "position");
        if let Some(v) = changed_vec([at, position], shadow.position) {
            next_position = v;
        }
        let next_world_position = peek(fields, &mut slots.world_position, "world_position")
            .and_then(|v| read_vec2(heap, v))
            .unwrap_or(shadow.world_position);
        let turned = |value: Option<&Value>| match value {
            Some(Value::Degrees(n)) => Some(*n as f32).filter(|r| *r != shadow.rotation),
            _ => None,
        };
        let pose_rotation = pose.and_then(|p| peek(p, &mut slots.pose_rotation, "rotation"));
        let rotation = peek(fields, &mut slots.rotation, "rotation");
        if let Some(r) = turned(pose_rotation).or_else(|| turned(rotation)) {
            next_rotation = r;
        }
        // What is no angle comes to nothing, but not without a word.
        let no_angle = [pose_rotation, rotation]
            .into_iter()
            .flatten()
            .find(|value| !matches!(value, Value::Degrees(_)))
            .map(|value| crate::assets2d::props::read_angle(&from_vm(heap, value)).err().unwrap_or_default());
        let pose_scale = pose.and_then(|p| peek(p, &mut slots.pose_scale, "scale"));
        let scale = peek(fields, &mut slots.scale, "scale");
        if let Some(v) = changed_vec([pose_scale, scale], shadow.scale) {
            next_scale = v;
        }
        let next_enabled = match enabled {
            Some(Value::Bool(b)) => *b,
            _ => shadow.enabled,
        };

        let pos_changed = !same_vec(next_position, shadow.position);
        let wpos_changed = !same_vec(next_world_position, shadow.world_position);
        let rot_changed = next_rotation != shadow.rotation;
        let scale_changed = !same_vec(next_scale, shadow.scale);
        let enabled_changed = next_enabled != shadow.enabled;

        // Whether nothing but the scripts' views says anything new of the entity.
        let untouched = world.changed(id) == view.known;
        // `(component, shadow property, value)` of each component field a script set.
        let mut comp_writes: Vec<(usize, usize, Doc)> = Vec::new();
        let heap = self.vm.heap_mut();
        for (index, comp) in view.comps.iter_mut().enumerate() {
            if comp.is_current(heap) {
                continue;
            }
            let Ok(fields) = heap.object(comp.handle) else { continue };
            comp.line_up(fields);
            let before = comp_writes.len();
            for ((_, property), (_, value)) in comp.fields.iter().zip(fields.iter()) {
                let Some(property) = *property else { continue };
                if let Some(doc) = changed_doc(heap, value, &comp.shadow[property].1) {
                    comp_writes.push((index, property, doc));
                }
            }
            // A preset stands for the settings after it. The ones a script saw or set with it
            // are written over it, or one that is as it was would be lost to the preset.
            if comp.ty.is_pipeline
                && comp_writes[before..].iter().any(|(_, property, _)| *property != 0)
            {
                let mut all: Vec<(usize, usize, Doc)> = comp
                    .shadow
                    .iter()
                    .enumerate()
                    .map(|(property, (_, doc))| (index, property, doc.clone()))
                    .collect();
                for (_, property, doc) in comp_writes.drain(before..) {
                    all[property].2 = doc;
                }
                comp_writes.append(&mut all);
            }
            if comp_writes.len() == before {
                comp.note(heap);
            }
        }
        if !(pos_changed || wpos_changed || rot_changed || scale_changed || enabled_changed)
            && comp_writes.is_empty()
            && no_angle.is_none()
        {
            return;
        }
        if pos_changed
            || rot_changed
            || comp_writes.iter().any(|(comp, _, _)| view.comps[*comp].ty.is_body)
        {
            view.moved = Some((self.state.tick, self.wrote_in));
        }

        if (pos_changed || rot_changed || scale_changed)
            && let Some(t) = world.transform_mut(id)
        {
            if pos_changed {
                t.position = next_position;
            }
            if rot_changed {
                t.rotation = next_rotation;
            }
            if scale_changed {
                t.scale = next_scale;
            }
        }
        if wpos_changed {
            world.set_world_position(id, next_world_position);
        }
        if enabled_changed {
            world.set_entity_enabled(id, next_enabled);
        }
        // Keep the active Camera2D in step when a script moves the camera entity directly.
        if (pos_changed || wpos_changed || rot_changed)
            && world.get::<horizon_camera::Camera2DControllerComponent>(id).is_some()
        {
            let world_pos = world.world_position(id).unwrap_or(next_position);
            if let Some(cam_comp) = world.get_mut::<horizon_camera::Camera2DControllerComponent>(id)
            {
                cam_comp.camera.position = world_pos;
                if rot_changed {
                    cam_comp.camera.rotation = next_rotation;
                }
            }
            let active_source = world
                .resources
                .get::<horizon_camera::ActiveCamera2D>()
                .map(|a| a.source);
            let owns_active = active_source.is_some_and(|src| {
                world
                    .entity(id)
                    .is_some_and(|e| e.component_infos().any(|info| info.id == src))
            });
            if owns_active
                && let Some(active) = world.resources.get_mut::<horizon_camera::ActiveCamera2D>()
            {
                active.camera.position = world_pos;
                if rot_changed {
                    active.camera.rotation = next_rotation;
                }
            }
        }
        let mut assets: [Option<String>; 4] = Default::default();
        let mut refused = Vec::new();
        let turn_again = rot_changed || no_angle.is_some();
        if let Some(why) = no_angle {
            let name = world.entity(id).map_or("", |entity| entity.name.as_str());
            refused.push(format!("'{name}' keeps its rotation: {why}"));
        }
        for (index, property, doc) in &comp_writes {
            let comp = &self.state.views[&id].comps[*index];
            let property = &comp.shadow[*property].0;
            let asset = SPRITE_ASSETS.iter().position(|name| name == property);
            if comp.ty.is_sprite && let Some(asset) = asset {
                if let Doc::String(path) = doc {
                    assets[asset] = Some(path.clone());
                }
            } else if let Err(why) = self.registry.set_property_of(world, id, &comp.ty.name, comp.nth, property, doc) {
                let name = world.entity(id).map_or("", |entity| entity.name.as_str());
                refused.push(format!("'{name}' keeps its {}.{property}: {why}", comp.field));
            }
        }
        for problem in refused {
            self.say(problem);
        }
        if assets.iter().any(Option::is_some) {
            self.swap_sprite_assets(world, id, assets);
        }

        let Some(view) = self.state.views.get_mut(&id) else { return };
        let heap = self.vm.heap_mut();
        let View { handle, pose, slots, shadow, comps, known, .. } = view;
        let (handle, pose) = (*handle, *pose);
        shadow.position = next_position;
        shadow.rotation = next_rotation;
        shadow.scale = next_scale;
        if pos_changed {
            let v = vec2(next_position);
            let _ = put(heap, handle, &mut slots.position, "position", v.clone());
            let _ = put(heap, pose, &mut slots.pose_position, "position", v);
        }
        if pos_changed || wpos_changed {
            shadow.world_position = world.world_position(id).unwrap_or(next_world_position);
            let v = vec2(shadow.world_position);
            let _ = put(heap, handle, &mut slots.world_position, "world_position", v);
        }
        if scale_changed {
            let s = vec2(next_scale);
            let _ = put(heap, handle, &mut slots.scale, "scale", s.clone());
            let _ = put(heap, pose, &mut slots.pose_scale, "scale", s);
        }
        if enabled_changed {
            shadow.enabled = world.hierarchy_enabled(id);
            let _ = put(heap, handle, &mut slots.enabled, "enabled", Value::Bool(shadow.enabled));
        }
        if turn_again {
            let r = degrees(next_rotation);
            let _ = put(heap, handle, &mut slots.rotation, "rotation", r.clone());
            let _ = put(heap, pose, &mut slots.pose_rotation, "rotation", r);
        }
        if comp_writes.is_empty() {
            return;
        }
        let mut all_shown = true;
        for (index, comp) in comps.iter_mut().enumerate() {
            let mut written = comp_writes.iter().filter(|write| write.0 == index).map(|write| write.1).peekable();
            // Setting a component changes no other one.
            if untouched && comp.own_values && written.peek().is_none() {
                debug_assert_ne!(self.registry.component_unchanged(world, id, comp.ty.slot, comp.nth, comp.ty.part, &comp.shadow), Some(false));
                continue;
            }
            if comp.show_again(heap, &self.registry, world, id, written) {
                continue;
            }
            all_shown = false;
            let Some(props) = read_props(&self.registry, world, id, &comp.ty, comp.nth) else {
                continue;
            };
            for (name, value) in &props {
                comp.ty.names(name, |names| {
                    let Ok(value) = convert_prop(heap, value, names) else { return };
                    let _ = heap.set_field(comp.handle, &names.shown, value);
                });
            }
            comp.set_shadow(props);
        }
        if all_shown && let Some(entity) = world.entity(id) {
            // Whoever changed the world while the scripts were stopped may have given it another name or other tags, and
            // nobody looks at those again once this is known.
            self.names.note(id, entity);
            if shadow.tags == entity.tags {
                *known = world.changed(id);
            }
        }
    }

    /// Shows what a script set of `asset`, `normal_map`, `orm_map` and `emissive_map`,
    /// `None` for one it left alone, from cached assets. Maps that are named after the picture
    /// (`hero.png`, `hero_n.png`) go along with it when the script names another picture alone.
    fn swap_sprite_assets(&mut self, world: &mut World, id: EntityId, set: [Option<String>; 4]) {
        use crate::assets2d::{SpriteSource, load_sprite_maps};
        if world.get::<SpriteSource>(id).is_none() {
            world.add(id, SpriteSource::default());
        }
        let Some(source) = world.get_mut::<SpriteSource>(id) else { return };
        let [picture, maps @ ..] = set;
        let picture = picture
            .map(|path| path.trim().to_owned())
            .filter(|path| !path.is_empty() && *path != source.asset_path);
        let had_maps = source.has_maps();
        if let Some(path) = &picture
            && had_maps
            && let Some(assets) = &self.assets
        {
            let filter = sprite_filter(source.smooth);
            let was = std::mem::take(&mut source.asset_path);
            for map in [&mut source.normal_path, &mut source.orm_path, &mut source.emissive_path] {
                let Some(named) = map_named_after(&was, path, map) else { continue };
                *map = if assets.image(&named, filter).is_ok() { named } else { String::new() };
            }
        }
        let fields = [&mut source.normal_path, &mut source.orm_path, &mut source.emissive_path];
        for (field, map) in fields.into_iter().zip(maps) {
            if let Some(map) = map {
                *field = map.trim().to_owned();
            }
        }
        if let Some(path) = &picture {
            source.asset_path.clone_from(path);
            source.sprite_name.clear();
        }
        let (has_maps, smooth) = (source.has_maps(), source.smooth);
        let sheet = picture.is_some().then(|| source.clone()).filter(SpriteSource::is_sheet);
        let Some(assets) = &self.assets else { return };
        if let Some(sheet) = sheet {
            let frame = SheetClips2D::first_picture(&mut world.resources, &sheet);
            if let Some(renderer) = world.get_mut::<crate::components2d::SpriteRenderer>(id)
                && frame.is_some()
            {
                renderer.frame = frame;
            }
        } else if let Some(path) = &picture {
            let key = format!("{path}|{smooth}");
            let frame = match self.sprite_frames.get(&key) {
                Some(cached) => Some(cached.clone()),
                None => assets.image(path, sprite_filter(smooth)).ok().map(|image| {
                    let frame = crate::components2d::SpriteFrame::whole(image.into());
                    self.sprite_frames.insert(key, frame.clone());
                    frame
                }),
            };
            if let Some(frame) = frame
                && let Some(renderer) = world.get_mut::<crate::components2d::SpriteRenderer>(id)
            {
                renderer.frame = Some(frame);
            }
        }
        if has_maps {
            let _ = load_sprite_maps(world, id, assets);
        } else if had_maps
            && let Some(renderer) = world.get_mut::<crate::components2d::SpriteRenderer>(id)
        {
            renderer.pbr_map = None;
        }
    }

    /// Scripts that name `pipeline` have one: when no entity is a `RenderPipeline2D` yet, one is
    /// made that renders the scene as it was rendered without.
    fn ensure_pipeline(&mut self, world: &mut World) {
        self.ensure_pipeline2d(world);
        #[cfg(feature = "nanite")]
        if self.named.space.environment
            && !self.space.environment.is_some_and(|id| pipeline3d::is_environment(world, id))
        {
            self.space.environment = Some(pipeline3d::environment(world));
        }
        #[cfg(feature = "nanite")]
        {
            if self.named.space.weather {
                weather::ensure_weather(world);
            }
            self.ensure_looks(world);
        }
    }

    #[cfg(feature = "effects")]
    fn ensure_pipeline2d(&mut self, world: &mut World) {
        use crate::components2d::{PipelinePreset2D, PipelineSettings2D, SceneLight2D};
        let is_there = |world: &World, id| world.get::<PipelineSettings2D>(id).is_some();
        if !self.named.pipeline || self.pipeline.is_some_and(|id| is_there(world, id)) {
            return;
        }
        self.pipeline = world.iter().map(|(id, _)| id).find(|id| is_there(world, *id));
        if self.pipeline.is_some() {
            return;
        }
        let lit = world.iter().any(|(id, _)| world.get::<SceneLight2D>(id).is_some());
        let mut settings = PipelineSettings2D::preset(if lit {
            PipelinePreset2D::Direct
        } else {
            PipelinePreset2D::Unlit
        });
        settings.ambient_intensity = 0.1;
        let id = world.spawn("RenderPipeline2D");
        world.add(id, settings);
        self.pipeline = Some(id);
    }

    #[cfg(not(feature = "effects"))]
    fn ensure_pipeline2d(&mut self, _world: &mut World) {}

    /// Tells the physics world how fast the scripts want every `CharacterBody2D` (`me.body`) they know. The world's
    /// step moves it, with gravity and everything that is in its way, and [`read_bodies`](Self::read_bodies) tells
    /// the scripts what came of it.
    #[cfg(feature = "gameplay")]
    fn drive_bodies(&mut self, world: &mut World) {
        use horizon_physics2d::{CharacterControllerComponent2D, PhysicsWorld2D};
        if self.state.bodies.is_empty() {
            return;
        }
        let (state, vm) = (&self.state, &self.vm);
        world.with_resource::<PhysicsWorld2D, _>(|world, physics| {
            for &id in &state.bodies {
                let Some(comp) = state.views.get(&id).and_then(|v| v.comps.iter().find(|c| c.ty.is_body)) else { continue };
                if !world.contains(id) || !world.hierarchy_enabled(id) {
                    continue;
                }
                let heap = vm.heap();
                let Ok(fields) = heap.object(comp.handle) else { continue };
                let Some(velocity) = fields.get("velocity").and_then(|v| read_vec2(heap, v)).filter(|v| v.is_finite()) else {
                    continue;
                };
                let transform = world.transform(id).unwrap_or_default();
                let collider = world.get::<crate::components2d::Collider2D>(id).filter(|c| c.size.min_element() > 1.0);
                let Some(body) = world.get::<CharacterControllerComponent2D>(id) else { continue };
                let hull = if let Some(own) = collider {
                    // A sensor stops nothing, but says how big the character is.
                    own.sensor.then(|| (own.offset * transform.scale, own.size * transform.scale.abs()))
                } else if body.size.min_element() > 1.0 {
                    Some((Vec2::ZERO, body.size))
                } else if transform.size.min_element() > 1.0 {
                    Some((Vec2::ZERO, transform.size * transform.scale.abs()))
                } else {
                    Some((Vec2::ZERO, Vec2::new(16.0, 24.0)))
                };
                let hull = hull.map(|(middle, size)| (middle - size * 0.5, size));
                if let Some(body) = world.get_mut::<CharacterControllerComponent2D>(id) {
                    body.drive(physics, transform.position, velocity, hull);
                }
            }
        });
    }

    #[cfg(not(feature = "gameplay"))]
    fn drive_bodies(&mut self, _world: &mut World) {}

    /// Shows the scripts where the step has taken the bodies they know, how fast they go, and what they touch.
    #[cfg(feature = "gameplay")]
    fn read_bodies(&mut self, world: &mut World) {
        use horizon_physics2d::{CharacterControllerComponent2D, PhysicsWorld2D};
        if self.state.bodies.is_empty() {
            return;
        }
        let (state, vm) = (&mut self.state, &mut self.vm);
        world.with_resource::<PhysicsWorld2D, _>(|world, physics| {
            for &id in &state.bodies {
                let Some(view) = state.views.get_mut(&id) else { continue };
                let Some(body) = view.comps.iter().find(|c| c.ty.is_body).map(|c| c.handle) else { continue };
                if !world.contains(id) || !world.hierarchy_enabled(id) {
                    continue;
                }
                let place = world.world_position(id).unwrap_or_default();
                let local = world.entity(id).map_or(place, |e| e.transform().position);
                let Some((velocity, floor, wall)) =
                    world.get_mut::<CharacterControllerComponent2D>(id).and_then(|c| c.driven(physics, place))
                else {
                    continue;
                };
                view.shadow.position = local;
                view.shadow.world_position = place;
                let View { handle, pose, slots, .. } = view;
                let heap = vm.heap_mut();
                let at = vec2(local);
                let _ = put(heap, *handle, &mut slots.position, "position", at.clone());
                let _ = put(heap, *pose, &mut slots.pose_position, "position", at);
                let _ = put(heap, *handle, &mut slots.world_position, "world_position", vec2(place));
                let _ = heap.set_field(body, "velocity", vec2(velocity));
                let _ = heap.set_field(body, "_grounded", Value::Bool(floor));
                let _ = heap.set_field(body, "_walled", Value::Bool(wall));
            }
        });
    }

    #[cfg(not(feature = "gameplay"))]
    fn read_bodies(&mut self, _world: &mut World) {}

    // ---- instances --------------------------------------------------------------------------

    fn bind_new(&mut self, world: &mut World) -> Result<(), Halt> {
        let mut pending: Vec<(EntityId, String, Vec<(String, Doc)>, u32)> = Vec::new();
        let mut ordinal = 0u32;
        let (mut alive, mut given) = (0, Vec::new());
        let holders = self.scripted.find(world);
        for (entity, binding) in holders.flat_map(|(id, entity)| entity.components::<ScriptBinding>().map(move |one| (id, one))) {
            ordinal += 1;
            if binding.instance.get() == 0 {
                pending.push((entity, binding.type_name.clone(), binding.authored.clone(), ordinal));
                continue;
            }
            alive += 1;
            if !binding.given.borrow().is_empty() {
                given.push((binding.instance.get(), binding.given.take()));
            }
        }
        // An editor took a script from an entity that stays.
        if alive < self.state.instances.len() {
            let ids: HashSet<u32> = world.query::<ScriptBinding>().map(|(_, binding)| binding.instance.get()).collect();
            let gone = self.state.instances.iter().map(|instance| instance.id).filter(|id| !ids.contains(id));
            let gone: Vec<u32> = gone.collect();
            self.release_instances(&gone)?;
        }
        for (id, fields) in given {
            self.take_given(id, &fields);
        }
        // The components first, so that every `on ready` finds all of them.
        pending.sort_by_key(|(_, name, ..)| self.catalog.behaviours.iter().any(|behaviour| behaviour.name == *name));
        let pending = pending.into_iter().map(|(entity, name, authored, _)| (entity, name, authored));
        self.bind_all(world, pending.collect())
    }

    /// Gives a script that runs the values an editor has for it now. One it can't take is told, and the game goes on.
    fn take_given(&mut self, id: u32, fields: &[(String, Doc)]) {
        let Some(index) = self.state.instance_index(id) else { return };
        let Value::Object(object) = self.state.instances[index].object else { return };
        for (name, value) in fields {
            let authored = Rc::make_mut(&mut self.state.instances[index].authored);
            match authored.iter_mut().find(|(known, _)| known == name) {
                Some((_, old)) => old.clone_from(value),
                None => authored.push((name.clone(), value.clone())),
            }
            if let Err(problem) = self.give_field(index, object, name, value) {
                let type_name = &self.state.instances[index].type_name;
                let problem = format!("{type_name}.{name}: {problem}");
                self.say(problem);
            }
        }
    }

    fn give_field(&mut self, index: usize, object: Handle<Object>, name: &str, value: &Doc) -> Result<(), String> {
        let ty = self.type_of_field(index, name).ok_or("field not found")?;
        has_unit_of(value, ty.as_deref())?;
        self.set_field_of(object, name, value, ty.as_deref())
    }

    /// What an instance declares its field `name` as, or `None` if it has no such field.
    fn type_of_field(&self, index: usize, name: &str) -> Option<Option<String>> {
        let type_name = &*self.state.instances[index].type_name;
        let of_behaviour = self.catalog.behaviours.iter().find(|b| b.name == *type_name).and_then(|behaviour| {
            let mut parameters = behaviour.def.parameters.iter();
            Some(parameters.find(|parameter| parameter.name == name)?.ty.clone())
        });
        let of_component = || {
            let component = self.catalog.components.iter().find(|c| c.name == *type_name)?;
            Some(component.fields.iter().find(|(field, _)| field == name)?.1.clone())
        };
        of_behaviour.or_else(of_component)
    }

    /// Sets a field of a script to what a document says. Without a type it keeps the one its value has. A hook for the field
    /// runs with the scripts of the next tick.
    fn set_field_of(&mut self, object: Handle<Object>, name: &str, value: &Doc, ty: Option<&str>) -> Result<(), String> {
        let trap = |trap: Trap| trap.to_string();
        let fields = self.vm.heap().object(object).map_err(trap)?;
        let before = fields.get(name).filter(|_| fields.get(changes::hook_of(name).as_str()).is_some()).cloned();
        let value = match (fields.get(name), value) {
            (Some(Value::F32(_)), Doc::Number(n)) => Value::F32(*n as f32),
            (Some(Value::F64(_)), Doc::Number(n)) => Value::F64(*n),
            (Some(Value::Int(_)), Doc::Number(n)) => Value::Int(n.round_ties_even() as i64),
            // Hex sends the number alone.
            (Some(Value::Degrees(_)), Doc::Number(n)) => Value::Degrees(*n),
            _ => {
                let program = self.vm.shared_program().clone();
                to_typed(self.vm.heap_mut(), value, ty, program.enums())?
            }
        };
        self.vm.heap_mut().set_field(object, name, value).map_err(trap)?;
        let changed = before.map(|before| (object, name.into(), before));
        self.note_changes(changed.into_iter().collect()).map_err(trap)
    }

    fn bind_all(
        &mut self,
        world: &mut World,
        mut pending: VecDeque<(EntityId, String, Vec<(String, Doc)>)>,
    ) -> Result<(), Halt> {
        while let Some((entity, type_name, authored)) = pending.pop_front() {
            let bound = match self.bind_one(world, entity, &type_name, &authored) {
                Err(Halt::Fault(fault)) if self.goes_on => {
                    self.leave_out(&fault);
                    Ok(())
                }
                bound => bound,
            };
            self.or_later(bound, || Todo::Bind(pending.clone()))?;
        }
        Ok(())
    }

    fn bind_one(
        &mut self,
        world: &mut World,
        entity: EntityId,
        type_name: &str,
        authored: &[(String, Doc)],
    ) -> Result<(), Halt> {
        let field = world
            .get::<ComponentNames>(entity)
            .and_then(|names| names.name_of(type_name).map(str::to_owned))
            .unwrap_or_else(|| crate::assets2d::snake(type_name));
        if self.catalog.behaviours.iter().any(|behaviour| behaviour.name == type_name) {
            let shown = self.show_kinds();
            self.trap(shown, "host", None)?;
        }
        self.state.next_instance += 1;
        let id = self.state.next_instance;
        if let Some(binding) = world
            .entity(entity)
            .and_then(|e| e.components::<ScriptBinding>().find(|b| b.type_name == type_name && b.instance.get() == 0))
        {
            binding.instance.set(id);
        }
        let (instance, constructor, given) = self
            .prepare_instance(world, entity, id, type_name, &field, authored)
            .map_err(|mut fault| {
                fault.entity = Some(entity);
                fault.type_name = type_name.to_owned();
                fault
            })?;
        let owner = (id, entity);
        let made = self.seeing(world, |host| host.enter(CONSTRUCT, Some(owner), |vm| vm.call(constructor, &given)));
        let made = self.or_later(made, || Todo::Place(Box::new(instance.clone())))?;
        self.place_instance(world, instance, made)
    }

    /// Takes a new instance into the game, with what its constructor returned.
    fn place_instance(
        &mut self,
        world: &mut World,
        mut instance: Instance,
        made: Value,
    ) -> Result<(), Halt> {
        instance.object = self.made(&instance, made)?;
        let id = instance.id;
        let view_handle = self.state.views[&instance.entity].handle;
        let anchor = self.globals.anchor;
        let object = instance.object.clone();
        let set = (|| {
            let heap = self.vm.heap_mut();
            heap.set_field(view_handle, &instance.field, object.clone())?;
            heap.set_field(anchor, &format!("i{id}"), object)?;
            Ok::<(), Trap>(())
        })();
        self.trap(set, "host", Some(&instance))?;
        let entity = instance.entity;
        if instance.kind == Kind::Component {
            self.kinds.changed(&instance.type_name);
        }
        self.state.instances.push(instance);
        let index = self.state.instances.len() - 1;
        if self.state.instances[index].kind == Kind::Behaviour {
            self.state.instances[index].was_enabled = world.hierarchy_enabled(entity);
            self.rebuild_nodes(world, index)
                .map_err(|t| self.host_fault(self.state.tick, t))?;
            let ran = self.seeing(world, |host| host.call_hook(index, Lifecycle::Ready, &[]));
            self.or_later(ran, || Todo::Ready(id))?;
            self.now_ready(id);
        }
        Ok(())
    }

    /// The instance `id` has run its `on ready`.
    fn now_ready(&mut self, id: u32) {
        if let Some(index) = self.state.instance_index(id) {
            self.state.instances[index].ready = true;
        }
    }

    /// What the instance is, by what its constructor returned.
    fn made(&mut self, instance: &Instance, made: Value) -> Result<Value, ScriptFault> {
        let Value::Object(made) = made else {
            return Err(self.fault_of("construct", Some(instance)));
        };
        if instance.kind == Kind::Behaviour {
            return Ok(Value::Object(made));
        }
        // Component records hold live mutable gameplay state (unlike immutable `shape` records), so copy the
        // validated and defaulted fields from the factory's sealed record into a mutable heap object.
        let mutable = (|| {
            let fields = self.vm.heap().object(made)?.iter();
            let fields: Vec<(String, Value)> =
                fields.map(|(k, v)| (k.as_str().to_owned(), v.clone())).collect();
            let heap = self.vm.heap_mut();
            let mutable = heap.alloc_object()?;
            for (k, v) in fields {
                heap.set_field(mutable, &k, v)?;
            }
            // `world.all(SpawnPoint)` gives components alone, and most scripts want to know where one is.
            if heap.object(mutable)?.get("entity").is_none()
                && let Some(view) = self.state.views.get(&instance.entity)
            {
                heap.set_field(mutable, "entity", Value::Object(view.handle))?;
            }
            // From here on its rules hold for this object.
            self.vm.close_component(mutable, made)?;
            Ok(Value::Object(mutable))
        })();
        self.trap(mutable, "construct", Some(instance))
    }

    /// An instance without its object, and the call that makes this one.
    fn prepare_instance(
        &mut self,
        world: &World,
        entity: EntityId,
        id: u32,
        type_name: &str,
        field: &str,
        authored: &[(String, Doc)],
    ) -> Result<(Instance, FnId, Vec<Value>), ScriptFault> {
        let tick = self.state.tick;
        let fail = |message: String| ScriptFault {
            tick,
            entity: Some(entity),
            type_name: type_name.to_owned(),
            hook: "construct",
            path: String::new(),
            line: 0,
            message,
        };
        let anchor = self.globals.anchor;
        if let Some(def) = self.catalog.behaviours.iter().find(|b| b.name == type_name) {
            let behaviour = def.def.clone();
            // Instance-name fields the behaviour expects of its siblings.
            for expected in &behaviour.expects {
                if let Some(ty) = &expected.ty {
                    let full = self.registry.resolve_component(ty).ok().map(str::to_owned);
                    if let Some(full) = full {
                        self.add_component_view(world, entity, &expected.name, &full)
                            .map_err(|t| fail(t.to_string()))?;
                    }
                }
            }
            let brought = self.brought(world, entity, &behaviour);
            let program = self.vm.shared_program().clone();
            let heap = self.vm.heap_mut();
            let mut params = Vec::new();
            let mut supplied = Vec::new();
            for parameter in &behaviour.parameters {
                if let Some((_, value)) = brought.iter().find(|(name, _)| *name == parameter.name) {
                    params.push(value.clone());
                    supplied.push(true);
                    continue;
                }
                let given = authored.iter().find(|(k, _)| *k == parameter.name);
                match given {
                    Some((_, value)) => {
                        let value = to_typed(heap, value, parameter.ty.as_deref(), program.enums());
                        params.push(value.map_err(|why| fail(format!("{}: {why}", parameter.name)))?);
                        supplied.push(true);
                    }
                    None if parameter.default.is_some() => {
                        params.push(Value::Null);
                        supplied.push(false);
                    }
                    None => {
                        return Err(fail(format!("missing value for parameter '{}'", parameter.name)));
                    }
                }
            }
            for (parameter, given) in behaviour.parameters.iter().zip(&supplied) {
                if parameter.default.is_some() {
                    params.push(Value::Bool(*given));
                }
            }
            let view_handle = self.state.views[&entity].handle;
            let world_object = {
                let nodes = heap.alloc_object().map_err(|t| fail(t.to_string()))?;
                let bindings = heap.alloc_object().map_err(|t| fail(t.to_string()))?;
                let scene = heap.object(anchor).ok().and_then(|a| a.get("scene").cloned());
                let get = |name: &str| heap.object(anchor).ok().and_then(|a| a.get(name).cloned());
                let entries = [
                    ("me", Some(Value::Object(view_handle))),
                    ("nodes", Some(Value::Object(nodes))),
                    ("scene", scene),
                    ("world", Some(Value::Object(self.globals.world_view))),
                    ("prefabs", get("prefabs")),
                    ("environments", get("environments")),
                    ("materials", get("materials")),
                    ("garments", get("garments")),
                    ("layers", get("layers")),
                    ("tags", get("tags")),
                    ("actions", get("actions")),
                    ("input", Some(Value::Object(self.globals.input))),
                ];
                for (name, value) in entries {
                    if let Some(value) = value {
                        heap.set_field(bindings, name, value).map_err(|t| fail(t.to_string()))?;
                    }
                }
                (bindings, nodes)
            };
            close(heap, world_object.1, "nodes").map_err(|t| fail(t.to_string()))?;
            heap.set_field(anchor, &format!("n{id}"), Value::Object(world_object.1))
                .map_err(|t| fail(t.to_string()))?;
            params.push(Value::Object(world_object.0));
            let instance = Instance {
                id,
                entity,
                kind: Kind::Behaviour,
                type_name: type_name.into(),
                object: Value::Null,
                field: field.into(),
                nodes: Some(world_object.1),
                ready: false,
                was_enabled: true,
                hooks: self.hooks_of(type_name),
                authored: Rc::new(authored.to_vec()),
            };
            return Ok((instance, behaviour.constructor, params));
        }
        if let Some(comp_def) = self.catalog.components.iter().find(|c| c.name == type_name) {
            let make = comp_def.factory;
            let field_types = comp_def.fields.clone();
            let program = self.vm.shared_program().clone();
            let heap = self.vm.heap_mut();
            let object_handle = heap.alloc_object().map_err(|t| fail(t.to_string()))?;
            for (name, value) in authored {
                let ty = field_types
                    .iter()
                    .find(|(k, _)| k == name)
                    .and_then(|(_, ty)| ty.as_deref());
                let converted = to_typed(heap, value, ty, program.enums());
                let converted = converted.map_err(|why| fail(format!("{name}: {why}")))?;
                heap.set_field(object_handle, name, converted)
                    .map_err(|t| fail(t.to_string()))?;
            }
            let arg = Value::Object(object_handle);
            let instance = Instance {
                id,
                entity,
                kind: Kind::Component,
                type_name: type_name.into(),
                object: Value::Null,
                field: field.into(),
                nodes: None,
                ready: true,
                was_enabled: true,
                hooks: self.hooks_of(type_name),
                authored: Rc::new(authored.to_vec()),
            };
            return Ok((instance, make, vec![arg]));
        }
        Err(fail(format!("'{type_name}' isn't a behaviour or component of the scripts")))
    }

    /// The hooks the behaviour `type_name` defines, as [`Instance::hooks`] keeps them.
    fn hooks_of(&self, type_name: &str) -> u8 {
        let Some(behaviour) = self.catalog.behaviours.iter().find(|b| b.name == type_name) else {
            return 0;
        };
        let hooks = behaviour.def.hooks.iter().enumerate();
        hooks.fold(0, |bits, (i, hook)| bits | u8::from(hook.is_some()) << i)
    }

    /// Looks the hooks up again, for instances that lived under other sources than the current.
    fn refresh_hooks(&mut self) {
        let mut known: HashMap<Rc<str>, u8> = HashMap::new();
        for index in 0..self.state.instances.len() {
            let name = &self.state.instances[index].type_name;
            let hooks = known.get(name).copied().unwrap_or_else(|| {
                let hooks = self.hooks_of(name);
                known.insert(name.clone(), hooks);
                hooks
            });
            // Writing copies them, as the history has them too.
            if self.state.instances[index].hooks != hooks {
                self.state.instances[index].hooks = hooks;
            }
        }
    }

    /// [`World::hierarchy_enabled`] as of the last refresh. The world does not change between
    /// that and the end of the hooks: what they do waits in the views and the queues.
    fn is_on(&self, world: &World, entity: EntityId) -> bool {
        match self.state.views.get(&entity) {
            Some(view) => view.shadow.enabled,
            None => world.hierarchy_enabled(entity),
        }
    }

    fn call_hook(&mut self, index: usize, hook: Lifecycle, args: &[Value]) -> Result<(), Halt> {
        let instance = &self.state.instances[index];
        if instance.kind != Kind::Behaviour {
            return Ok(());
        }
        let Value::Object(object) = instance.object else { return Ok(()) };
        // Tasks the hook starts belong to the instance, and end with it.
        let owner = (instance.id, instance.entity);
        self.enter(hook_name(hook), Some(owner), |vm| vm.call_lifecycle(object, hook, args)).map(drop)
    }

    /// Runs `hook` of the instances from `from` on.
    fn run_hook_all(
        &mut self,
        world: &World,
        hook: Lifecycle,
        from: usize,
        dt: f32,
    ) -> Result<(), Halt> {
        let calls = |host: &Self, index: usize| {
            let instance = &host.state.instances[index];
            instance.kind == Kind::Behaviour
                && instance.ready
                && instance.has(hook)
                && host.is_on(world, instance.entity)
        };
        // A debugger wants to stop in the middle of any call.
        if self.stops.looks_at_lines(&mut self.vm) {
            for index in from..self.state.instances.len() {
                if calls(self, index) {
                    let ran = self.call_hook(index, hook, &[Value::F32(dt)]);
                    self.or_later(ran, || Todo::Hooks(hook, index + 1, dt))?;
                }
            }
            return Ok(());
        }
        let mut called = Vec::new();
        let mut objects = Vec::new();
        for index in from..self.state.instances.len() {
            if let Value::Object(object) = self.state.instances[index].object
                && calls(self, index)
            {
                called.push(index);
                objects.push(object);
            }
        }
        let mut done = 0;
        while done < called.len() {
            let instances = &self.state.instances;
            let left = &called[done..];
            #[cfg(feature = "nanite")]
            let hands = self.is_3d.then_some(&self.space.hands);
            let plane = self.named.plane.then_some(&self.plane);
            // As in `run_as`.
            let mut owner = |next: usize| {
                let instance = &instances[left[next]];
                #[cfg(feature = "nanite")]
                if let Some(hands) = hands {
                    hands.borrow_mut().asker = Some(instance.entity);
                }
                if let Some(plane) = plane {
                    plane.borrow_mut().asker = Some(instance.entity);
                }
                Some(u64::from(instance.id))
            };
            let args = [Value::F32(dt)];
            let (count, last) = self.vm.call_lifecycle_each(&objects[done..], hook, &args, &mut owner);
            self.run_as(None);
            done += count;
            // All before the last one simply returned.
            let index = called[done - 1];
            let ran = self.came_back(last, hook_name(hook), index);
            self.or_later(ran, || Todo::Hooks(hook, index + 1, dt))?;
        }
        Ok(())
    }

    fn run_enable_changes(&mut self, world: &World, from: usize) -> Result<(), Halt> {
        for index in from..self.state.instances.len() {
            let instance = &self.state.instances[index];
            if instance.kind != Kind::Behaviour || !world.contains(instance.entity) {
                continue;
            }
            let now = self.is_on(world, instance.entity);
            if now == instance.was_enabled {
                continue;
            }
            self.state.instances[index].was_enabled = now;
            let hook = if now { Lifecycle::Enable } else { Lifecycle::Disable };
            if self.state.instances[index].has(hook) {
                let ran = self.call_hook(index, hook, &[]);
                self.or_later(ran, || Todo::EnableChanges(index + 1))?;
            }
        }
        Ok(())
    }

    /// Hands each hit an entity took since the last tick to its behaviours' `on_hit`, from the instance `from`
    /// on. `left` are those of the first that were taken already.
    fn deliver_hits(
        &mut self,
        world: &World,
        from: usize,
        mut left: Option<VecDeque<Hit>>,
    ) -> Result<(), Halt> {
        for index in from..self.state.instances.len() {
            let left = left.take();
            let instance = &self.state.instances[index];
            if instance.kind != Kind::Behaviour {
                continue;
            }
            let Value::Object(object) = instance.object else { continue };
            let taken = || world
                .entity(instance.entity)
                .into_iter()
                .flat_map(|e| e.components::<ScriptBinding>())
                .filter(|b| b.instance.get() == instance.id)
                .flat_map(|b| b.inbox.take())
                .collect();
            let mut hits: VecDeque<Hit> = left.unwrap_or_else(taken);
            while let Some(hit) = hits.pop_front() {
                let callable = self.vm.heap().object(object).ok().and_then(|f| f.get("on_hit").cloned());
                let Some(Value::Closure(closure)) = callable else { continue };
                let event = (|| {
                    let heap = self.vm.heap_mut();
                    let event = heap.alloc_object()?;
                    heap.set_field(event, "damage", Value::Int(i64::from(hit.damage)))?;
                    heap.set_field(event, "knockback", vec2(hit.knockback))?;
                    let source = self.state.views.get(&hit.source).map(|view| Value::Object(view.handle));
                    heap.set_field(event, "source", source.unwrap_or(Value::Null))?;
                    close(heap, event, "HitInfo2D")?;
                    Ok::<_, Trap>(Value::Object(event))
                })();
                let event = self.trap(event, "on_hit", self.state.instances.get(index))?;
                let instance = &self.state.instances[index];
                let owner = (instance.id, instance.entity);
                let ran = self.enter("on_hit", Some(owner), |vm| vm.call_closure(closure, &[event]));
                self.or_later(ran, || Todo::Hits(index, hits.clone()))?;
            }
        }
        Ok(())
    }

    /// Tells every behaviour of the scene what was pressed and changed in its layouts, in their `on_pressed` and
    /// `on_changed`. It goes on with the one at `at`, and there with the instance `from`.
    fn tell_said(&mut self, world: &World, at: usize, mut from: usize) -> Result<(), Halt> {
        for at in at..self.last_input.said.len() {
            let said = self.last_input.said[at].clone();
            let function = if said.value.is_some() { "on_changed" } else { "on_pressed" };
            for index in std::mem::take(&mut from)..self.state.instances.len() {
                let instance = &self.state.instances[index];
                if instance.kind != Kind::Behaviour || !instance.ready || !self.is_on(world, instance.entity) {
                    continue;
                }
                let Value::Object(object) = instance.object else { continue };
                let callable = self.vm.heap().object(object).ok().and_then(|f| f.get(function).cloned());
                let Some(Value::Closure(closure)) = callable else { continue };
                let owner = (instance.id, instance.entity);
                let mut args = vec![Value::Text(said.name.as_str().into())];
                if let Some(value) = &said.value {
                    let value = to_vm(self.vm.heap_mut(), value, None);
                    args.push(self.trap(value, function, self.state.instances.get(index))?);
                }
                let ran = self.enter(function, Some(owner), |vm| vm.call_closure(closure, &args));
                self.or_later(ran.map(drop), || Todo::Said(at, index + 1))?;
            }
        }
        Ok(())
    }

    /// Tells the behaviours of both entities of each contact of the last physics step, in their `on_contact`.
    #[cfg(feature = "nanite")]
    fn deliver_contacts(&mut self, world: &World) -> Result<(), Halt> {
        if !self.is_3d {
            return Ok(());
        }
        self.space.contacts.clear();
        self.space.touches.clear();
        self.space.breaks.clear();
        {
            let hands = self.space.hands.borrow();
            self.space.contacts.extend_from_slice(hands.physics().contacts());
            self.space.touches.extend_from_slice(hands.physics().water_touches());
            self.space.breaks.extend_from_slice(hands.physics().breaks());
        }
        self.tell_contacts(world, 0, 0)
    }

    /// Goes on with the contacts from `at` on, which counts both sides of each, and there with the instance
    /// `from`.
    #[cfg(feature = "nanite")]
    fn tell_contacts(&mut self, world: &World, at: usize, mut from: usize) -> Result<(), Halt> {
        for at in at..self.space.contacts.len() * 2 {
            let contact = self.space.contacts[at / 2].clone();
            let (own, other, side) = match at % 2 {
                0 => (contact.a, contact.b, 1.0),
                _ => (contact.b, contact.a, -1.0),
            };
            for index in std::mem::take(&mut from)..self.state.instances.len() {
                let instance = &self.state.instances[index];
                if instance.entity != own || instance.kind != Kind::Behaviour || !self.is_on(world, own) {
                    continue;
                }
                let told = self.tell_contact(world, index, &contact, other, side);
                self.or_later(told, || Todo::Contacts(at, index + 1))?;
            }
        }
        Ok(())
    }

    /// `other` touched the entity of the instance `index`, or let go of it. `side` turns the normal so that it
    /// points away from `other`.
    #[cfg(feature = "nanite")]
    fn tell_contact(
        &mut self,
        world: &World,
        index: usize,
        contact: &Contact3D,
        other: EntityId,
        side: f32,
    ) -> Result<(), Halt> {
        let fields = |host: &Self| [
            ("surface", host.space.hands.borrow().made_of(world, other, contact.point)),
            ("began", Value::Bool(contact.phase == ContactPhase3D::Began)),
            ("sensor", Value::Bool(contact.sensor)),
            ("point", view3d::vec3(contact.point)),
            ("normal", view3d::vec3(contact.normal * -side)),
        ];
        self.tell_touch(index, ("on_contact", "Contact3D"), Some(other), fields)
    }

    /// Tells the behaviours of whatever came into the water in the last physics step or left it, in their `on_water`. It goes on
    /// with the touch `at`, and there with the instance `from`.
    #[cfg(feature = "nanite")]
    fn tell_water(&mut self, world: &World, at: usize, mut from: usize) -> Result<(), Halt> {
        for at in at..self.space.touches.len() {
            let touch = self.space.touches[at];
            for index in std::mem::take(&mut from)..self.state.instances.len() {
                let instance = &self.state.instances[index];
                if instance.entity != touch.entity || instance.kind != Kind::Behaviour || !self.is_on(world, touch.entity) {
                    continue;
                }
                let fields = |_: &Self| [
                    ("began", Value::Bool(touch.began)),
                    ("point", view3d::vec3(touch.point)),
                    ("speed", Value::F32(touch.speed)),
                ];
                let told = self.tell_touch(index, ("on_water", "WaterTouch3D"), Some(touch.water), fields);
                self.or_later(told, || Todo::Water(at, index + 1))?;
            }
        }
        Ok(())
    }

    /// Calls a function of the instance `index`, if it has it, with an object of this kind that says what it touches.
    #[cfg(feature = "nanite")]
    fn tell_touch<const N: usize>(
        &mut self,
        index: usize,
        (function, kind): (&'static str, &'static str),
        other: Option<EntityId>,
        fields: impl FnOnce(&Self) -> [(&'static str, Value); N],
    ) -> Result<(), Halt> {
        let instance = &self.state.instances[index];
        let owner = (instance.id, instance.entity);
        let Value::Object(object) = instance.object else { return Ok(()) };
        let callable = self.vm.heap().object(object).ok().and_then(|f| f.get(function).cloned());
        let Some(Value::Closure(closure)) = callable else { return Ok(()) };
        let entity = other.and_then(|other| self.state.views.get(&other)).map_or(Value::Null, |view| Value::Object(view.handle));
        let fields = fields(self);
        let event = (|| {
            let heap = self.vm.heap_mut();
            let event = heap.alloc_object()?;
            heap.set_field(event, "entity", entity)?;
            for (name, value) in fields {
                heap.set_field(event, name, value)?;
            }
            close(heap, event, kind)?;
            Ok::<_, Trap>(Value::Object(event))
        })();
        let event = self.trap(event, function, self.state.instances.get(index))?;
        self.enter(function, Some(owner), |vm| vm.call_closure(closure, &[event])).map(drop)
    }

    /// Tells the behaviours whose animation came past an event or reached its end in the last step, in their `on_animation_event`
    /// and `on_finished`, and those whose figure
    /// fell or got up, in their `on_ragdoll`, stands, moves or stumbles now, in their `on_locomotion`, or began to move, stopped
    /// or got stuck, in their `on_navigation`. All of them are told of another part of the day, in their `on_day_phase`.
    fn deliver_figures(&mut self, world: &World) -> Result<(), Halt> {
        let mut figures = std::mem::take(&mut self.figures);
        figures.clear();
        let ended = |(id, clip): &(EntityId, String)| (*id, "on_finished", clip.clone());
        // The last event of a clip comes before its end.
        #[cfg(feature = "nanite")]
        if self.is_3d && let Some(events) = world.resources.get::<AnimationEvents3D>() {
            figures.extend(events.0.iter().map(|(id, name)| (*id, "on_animation_event", name.clone())));
        }
        #[cfg(feature = "nanite")]
        if self.is_3d && let Some(ends) = world.resources.get::<AnimationEnds3D>() {
            figures.extend(ends.0.iter().map(ended));
        }
        if !self.is_3d && let Some(ends) = world.resources.get::<AnimationEnds2D>() {
            figures.extend(ends.0.iter().map(ended));
        }
        #[cfg(feature = "nanite")]
        if self.is_3d && let Some(changes) = world.resources.get::<RagdollChanges3D>() {
            figures.extend(changes.0.iter().map(|(id, state)| (*id, "on_ragdoll", state.name().to_owned())));
        }
        #[cfg(feature = "nanite")]
        if self.is_3d && let Some(changes) = world.resources.get::<LocomotionChanges3D>() {
            figures.extend(changes.0.iter().map(|(id, state)| (*id, "on_locomotion", state.name().to_owned())));
        }
        #[cfg(feature = "nanite")]
        if self.is_3d && let Some(changes) = world.resources.get::<NavigationChanges3D>() {
            figures.extend(changes.0.iter().map(|(id, state)| (*id, "on_navigation", state.name().to_owned())));
        }
        #[cfg(feature = "nanite")]
        if self.named.space.day_phase && let Some(phase) = self.next_phase(world) {
            let mut told: Vec<_> = self.state.instances.iter().filter(|it| self.hears(it, "on_day_phase").is_some()).map(|it| it.entity).collect();
            told.sort_unstable();
            told.dedup();
            figures.extend(told.into_iter().map(|id| (id, "on_day_phase", phase.name().to_owned())));
        }
        self.figures = figures;
        self.tell_figures(world, 0, 0)
    }

    /// Goes on with the figures from `at` on, and there with the instance `from`.
    fn tell_figures(&mut self, world: &World, at: usize, mut from: usize) -> Result<(), Halt> {
        for at in at..self.figures.len() {
            let (entity, function, what) = self.figures[at].clone();
            let from = std::mem::take(&mut from);
            // The model or the sprite is often an entity below the one with the script.
            let mut above = std::iter::successors(Some(entity), |&id| world.entity(id)?.parent());
            let told = above.find(|&id| self.state.instances.iter().any(|it| it.entity == id && self.hears(it, function).is_some()));
            let Some(own) = told.filter(|&own| self.is_on(world, own)) else { continue };
            for index in from..self.state.instances.len() {
                let instance = &self.state.instances[index];
                let Some(closure) = self.hears(instance, function).filter(|_| instance.entity == own) else { continue };
                let owner = (instance.id, own);
                let what = Value::Text(what.as_str().into());
                let ran = self.enter(function, Some(owner), |vm| vm.call_closure(closure, &[what]));
                self.or_later(ran.map(drop), || Todo::Figures(at, index + 1))?;
            }
        }
        Ok(())
    }

    /// The function of a behaviour with this name, if it has one.
    fn hears(&self, instance: &Instance, function: &str) -> Option<Handle<Closure>> {
        let Value::Object(object) = instance.object else { return None };
        match self.vm.heap().object(object).ok()?.get(function) {
            Some(Value::Closure(closure)) if instance.kind == Kind::Behaviour => Some(*closure),
            _ => None,
        }
    }

    /// Resumes the `await`s of `thread func` tasks that have finished, without waiting for the
    /// ones still running. Coroutines of destroyed entities are cancelled instead.
    fn deliver_tasks(&mut self, world: &World) -> Result<(), Halt> {
        let mut position = 0;
        while position < self.state.suspended.len() {
            let (handle, owner) = self.state.suspended[position];
            if self.owner_index(world, owner).is_some() || !self.vm.awaits_task(handle) {
                position += 1;
                continue;
            }
            self.vm.cancel_owner(u64::from(owner));
            let _ = self.vm.cancel_suspension(handle);
            self.state.suspended.remove(position);
        }
        let begun = self.begin_tweens();
        self.trap(begun, "tween", None)?;
        self.hold_requests()?;
        // This also lets tasks nobody awaits time out and finish.
        self.vm.deliver_completed_tasks(self.state.tick);
        for failure in self.vm.unheard_failures(false) {
            self.tell_unheard(failure);
        }
        self.resume_tasks()
    }

    /// Tells of the calls that `race`, `all` and `within` started and that are through, or late, and goes on with who waits
    /// for them, until a tick has nothing left for them. This comes behind the timers, so whoever is through in the tick in
    /// which its time ends was in time. Who asks the network for more meanwhile gets what is there already.
    fn deliver_started(&mut self, world: &World) -> Result<(), Halt> {
        loop {
            let came = self.deliver_outside(world, false);
            let came = self.or_later(came, || Todo::Started)?;
            if !self.vm.deliver_started() && !came {
                return Ok(());
            }
            let ran = self.resume_tasks();
            self.or_later(ran, || Todo::Started)?;
            self.forget_ended();
        }
    }

    /// Goes on with the scripts for which something came over the network, and gives whether there was one. With `begins` at the
    /// start of a tick. What comes later waits for the next one, so nothing changes in the middle of a tick, and a tick that is
    /// played again hears the same.
    fn deliver_outside(&mut self, world: &World, mut begins: bool) -> Result<bool, Halt> {
        let mut any = false;
        while let Some(came) = self.vm.next_from_outside(std::mem::take(&mut begins)) {
            any = true;
            let handle = came.0;
            let position = self.state.suspended.iter().position(|(waiting, _)| *waiting == handle);
            let owner = position.map(|position| self.state.suspended.remove(position).1);
            if owner.is_some_and(|owner| self.owner_index(world, owner).is_none()) {
                let _ = self.vm.cancel_suspension(handle);
                continue;
            }
            // What is left is asked for once more where a tick looks after its started calls.
            self.resume_one(owner, handle, |vm| vm.give(came))?;
        }
        Ok(any)
    }

    /// Takes out what waits for nothing more, as it lost in a `race` or was late.
    pub(super) fn forget_ended(&mut self) {
        let vm = &self.vm;
        self.state.suspended.retain(|&(handle, _)| vm.waiting_on(handle).is_some());
    }

    /// Resumes what waited for the tasks that were delivered, in the order of the tasks.
    fn resume_tasks(&mut self) -> Result<(), Halt> {
        while let Some(handle) = self.vm.due_task() {
            let suspended = &mut self.state.suspended;
            let position = suspended.iter().position(|(waiting, _)| *waiting == handle);
            let owner = position.map(|position| suspended.remove(position).1);
            let ran = self.resume_one(owner, handle, |vm| vm.resume_task(handle));
            self.or_later(ran, || Todo::Tasks)?;
        }
        Ok(())
    }

    /// Where the instance `id` is, if its entity is still there.
    fn owner_index(&self, world: &World, id: u32) -> Option<usize> {
        let index = self.state.instance_index(id)?;
        world.contains(self.state.instances[index].entity).then_some(index)
    }

    fn resume_one(
        &mut self,
        owner: Option<u32>,
        handle: Handle<hidl_runtime::Coroutine>,
        run: impl FnOnce(&mut Vm) -> Result<Value, Trap>,
    ) -> Result<(), Halt> {
        let index = owner.and_then(|id| self.state.instance_index(id));
        let owner = index.map(|i| (self.state.instances[i].id, self.state.instances[i].entity));
        self.stops.resumes(&mut self.vm, handle);
        let outdated = self.vm.is_outdated(handle);
        let ran = self.enter("await", owner, run).map(drop);
        // What it goes on with may have changed since, and that is not the fault of the game.
        if let Err(Halt::Fault(fault)) = &ran
            && outdated
            && self.vm.fault().is_some_and(|fault| fault.reason.is_from_a_change())
        {
            let ended = format!("a routine that waited while its script was changed has ended: {fault}\n");
            self.output.push_str(&ended);
            self.vm.forget_fault();
            return Ok(());
        }
        ran
    }

    /// Resumes every `await 2s` / `await next_tick` whose time has come, in the order
    /// the waits were made. Coroutines of destroyed entities are cancelled instead.
    ///
    /// One of them may let a paused task go on whose time had come when it was paused. That one is due now and not a tick
    /// later, so this looks again until there is none.
    fn resume_ready(&mut self, world: &World) -> Result<(), Halt> {
        let mut before: Vec<Handle<hidl_runtime::Coroutine>> = vec![];
        loop {
            let ready: Vec<_> = self.vm.ready_timers().filter(|handle| !before.contains(handle)).collect();
            if ready.is_empty() {
                return Ok(());
            }
            self.resume_timers(world, &ready)?;
            before.extend(ready);
        }
    }

    fn resume_timers(
        &mut self,
        world: &World,
        ready: &[Handle<hidl_runtime::Coroutine>],
    ) -> Result<(), Halt> {
        if ready.is_empty() {
            return Ok(());
        }
        // Both lists are in the order the waits were made, give or take, so the search for the
        // next one starts behind the last. The waits that were taken go out together at the end.
        let mut taken = vec![false; self.state.suspended.len()];
        let mut from = 0;
        let mut result = Ok(());
        for (at, &handle) in ready.iter().enumerate() {
            // One that ran before it in this tick may have ended it. Its place goes at the end, as the places are counted.
            if self.vm.waiting_on(handle).is_none() {
                continue;
            }
            // What a resumed coroutine waits for next is added behind `taken`.
            let suspended = &self.state.suspended;
            let is = |i: &usize| !taken.get(*i).is_some_and(|t| *t) && suspended[*i].0 == handle;
            let position = (from..suspended.len()).find(is).or_else(|| (0..from).find(is));
            let owner = position.map(|position| suspended[position].1);
            if let Some(position) = position {
                from = position + 1;
                if taken.len() < from {
                    taken.resize(from, false);
                }
                taken[position] = true;
            }
            if owner.is_some_and(|owner| self.owner_index(world, owner).is_none()) {
                let _ = self.vm.cancel_suspension(handle);
                continue;
            }
            let ran = self.resume_one(owner, handle, |vm| vm.resume(handle, Value::Null));
            result = self.or_later(ran, || Todo::Timers(ready[at + 1..].to_vec()));
            if result.is_err() {
                break;
            }
        }
        let (vm, mut position) = (&self.vm, 0);
        self.state.suspended.retain(|&(handle, _)| {
            position += 1;
            !taken.get(position - 1).is_some_and(|t| *t) && vm.waiting_on(handle).is_some()
        });
        result
    }

    // ---- spawn and destroy ------------------------------------------------------------------

    fn drain_queues(&mut self, world: &mut World) -> Result<(), Halt> {
        if !self.state.given.is_empty() {
            // The scripts of those copies have it by now.
            self.state.given.clear();
            let _ = self.vm.heap_mut().remove_field(self.globals.anchor, GIVEN);
        }
        let (spawns, destroys) = self.take_queues().map_err(|t| self.host_fault(self.state.tick, t))?;
        if spawns.is_empty() && destroys.is_empty() {
            return Ok(());
        }
        for Spawn { path, at, values } in spawns {
            let Some(assets) = self.assets.clone() else { continue };
            let spec = match assets.prefab_spec(&path) {
                Ok(spec) => spec,
                Err(error) => {
                    let mut fault = self.host_fault(self.state.tick, Trap::OutOfBounds);
                    fault.message = format!("spawn {path}: {error}");
                    self.failed(fault)?;
                    continue;
                }
            };
            let (position, position3d) = match at {
                Some(At::Flat(at)) => (Some(at), None),
                Some(At::Space(at)) => (None, Some(at)),
                None => (None, None),
            };
            let overrides = PrefabOverrides { position, position3d, ..PrefabOverrides::default() };
            let (copy, report) = spec.instantiate_with(world, None, &self.registry, &overrides, Some(&assets));
            if !report.is_clean() {
                let mut fault = self.host_fault(self.state.tick, Trap::OutOfBounds);
                fault.message = format!("spawn {path}: {}", scene_problems(&report).join("; "));
                self.failed(fault)?;
            }
            self.state.given.extend(values.map(|values| (copy, path, values)));
        }
        let ran = self.destroy_all(world, destroys.into());
        self.or_later(ran, || Todo::Spawned)?;
        self.spawned(world)
    }

    /// New entities may carry scripts of their own; they become live now so their `on ready`
    /// runs in the tick that spawned them.
    fn spawned(&mut self, world: &mut World) -> Result<(), Halt> {
        // The last hooks of what was destroyed may have asked for something, and the views are shown anew here.
        self.carry_out(world)?;
        self.sync_structure(world)?;
        self.refresh_views(world)?;
        self.has_spawned = true;
        self.with_physics(world, Self::bind_new)
    }

    fn destroy_all(&mut self, world: &mut World, mut keys: VecDeque<u64>) -> Result<(), Halt> {
        while let Some(key) = keys.pop_front() {
            let Some(entity) = self.state.views.entity(key) else {
                continue;
            };
            let destroyed = self.destroy_entity(world, entity);
            self.or_later(destroyed, || Todo::Destroy(keys.clone()))?;
        }
        Ok(())
    }

    fn take_queues(&mut self) -> Result<(Vec<Spawn>, Vec<u64>), Trap> {
        let mut spawns = Vec::new();
        let mut destroys = Vec::new();
        {
            let heap = self.vm.heap();
            let push_spawn = |request: &Value, spawns: &mut Vec<Spawn>| -> Result<(), Trap> {
                let Value::Object(fields) = request else { return Ok(()) };
                let fields = heap.object(*fields)?;
                let path = match fields.get("prefab") {
                    Some(Value::Text(t)) => t.as_str().to_owned(),
                    _ => return Ok(()),
                };
                let at = fields.get("at").and_then(|v| match v {
                    Value::Vec3(at) => Some(At::Space((*at).into())),
                    v => read_vec2(heap, v).map(At::Flat),
                });
                let values = match fields.get("values") {
                    Some(Value::Object(values)) => Some(*values),
                    _ => None,
                };
                spawns.push(Spawn { path, at, values });
                Ok(())
            };
            match self.vm.global(self.globals.spawn_queue)? {
                Value::Map(queue) => {
                    let mut entries: Vec<(u64, &Value)> = heap
                        .map(*queue)?
                        .iter()
                        .map(|(k, v)| {
                            let seq = k.as_str().trim_start_matches('s').parse::<u64>().unwrap_or(u64::MAX);
                            (seq, v)
                        })
                        .collect();
                    entries.sort_by_key(|(seq, _)| *seq);
                    for (_, request) in entries {
                        push_spawn(request, &mut spawns)?;
                    }
                }
                Value::List(queue) => {
                    for request in heap.list(*queue)? {
                        push_spawn(request, &mut spawns)?;
                    }
                }
                _ => {}
            }
            let push_destroy = |target: &Value, destroys: &mut Vec<u64>| -> Result<(), Trap> {
                if let Value::Object(view) = target
                    && let Some(Value::Int(key)) = heap.object(*view)?.get("id")
                {
                    destroys.push(*key as u64);
                }
                Ok(())
            };
            match self.vm.global(self.globals.destroy_queue)? {
                Value::Map(queue) => {
                    let mut entries: Vec<(u64, &Value)> = heap
                        .map(*queue)?
                        .iter()
                        .map(|(k, v)| {
                            let seq = k.as_str().trim_start_matches('d').parse::<u64>().unwrap_or(u64::MAX);
                            (seq, v)
                        })
                        .collect();
                    entries.sort_by_key(|(seq, _)| *seq);
                    for (_, target) in entries {
                        push_destroy(target, &mut destroys)?;
                    }
                }
                Value::List(queue) => {
                    for target in heap.list(*queue)? {
                        push_destroy(target, &mut destroys)?;
                    }
                }
                _ => {}
            }
        }
        if spawns.iter().any(|spawn| spawn.values.is_some()) {
            // Nothing else holds the values between here and the constructors that take them.
            let queue = self.vm.global(self.globals.spawn_queue)?.clone();
            self.vm.heap_mut().set_field(self.globals.anchor, GIVEN, queue)?;
        }
        for global in [self.globals.spawn_queue, self.globals.destroy_queue] {
            let idle = match self.vm.global(global)? {
                Value::Map(queue) => self.vm.heap().map(*queue)?.iter().len() == 0,
                _ => false,
            };
            if idle {
                continue;
            }
            let empty = self.vm.heap_mut().alloc_map()?;
            self.vm.set_global(global, Value::Map(empty))?;
        }
        Ok((spawns, destroys))
    }

    /// Runs `on disable` and `on destroy`, cancels the entity's coroutines and removes it.
    fn destroy_entity(&mut self, world: &mut World, entity: EntityId) -> Result<(), Halt> {
        let below = |of: EntityId| {
            let mut up = Some(of);
            while let Some(at) = up.filter(|&at| at != entity) {
                up = world.parent_of(at).flatten();
            }
            up.is_some()
        };
        let doomed = self.state.instances.iter().filter(|i| below(i.entity)).map(|i| i.id).collect();
        self.end_entity(world, entity, doomed, 0)
    }

    /// Goes on with the hooks of the instances `doomed`, two of each, from `from` on.
    fn end_entity(
        &mut self,
        world: &mut World,
        entity: EntityId,
        doomed: Vec<u32>,
        from: usize,
    ) -> Result<(), Halt> {
        self.with_physics(world, |host, world| {
            host.seeing(world, |host| {
                for at in from..doomed.len() * 2 {
                    let hook = [Lifecycle::Disable, Lifecycle::Destroy][at % 2];
                    let index = host.state.instance_index(doomed[at / 2]);
                    if let Some(index) = index.filter(|&i| host.state.instances[i].has(hook)) {
                        let ran = host.call_hook(index, hook, &[]);
                        host.or_later(ran, || Todo::EndEntity(entity, doomed.clone(), at + 1))?;
                    }
                }
                Ok::<_, Halt>(())
            })
        })?;
        self.writeback(world)?;
        self.release_instances(&doomed)?;
        world.destroy(entity);
        Ok(())
    }

    /// Forgets instances: their coroutines are cancelled and their heap anchors dropped.
    fn release_instances(&mut self, ids: &[u32]) -> Result<(), ScriptFault> {
        // A change of the weather doesn't end with who asked for it, also when that was their last hook.
        self.hold_requests()?;
        let mut cancelled = Vec::new();
        self.state.suspended.retain(|(handle, owner)| {
            let doomed = ids.contains(owner);
            if doomed {
                cancelled.push(*handle);
            }
            !doomed
        });
        for handle in cancelled {
            let _ = self.vm.cancel_suspension(handle);
        }
        for &id in ids {
            self.vm.cancel_owner(u64::from(id));
        }
        let anchor = self.globals.anchor;
        for id in ids {
            let heap = self.vm.heap_mut();
            let _ = heap.remove_field(anchor, &format!("i{id}"));
            let _ = heap.remove_field(anchor, &format!("n{id}"));
        }
        let kinds = &mut self.kinds;
        self.state.instances.retain(|instance| {
            let stays = !ids.contains(&instance.id);
            if !stays && instance.kind == Kind::Component {
                kinds.changed(&instance.type_name);
            }
            stays
        });
        Ok(())
    }

    /// Drops the instances of entities something other than a script removed.
    pub(crate) fn reap(&mut self, world: &World) {
        let gone: Vec<u32> = self
            .state
            .instances
            .iter()
            .filter(|i| !world.contains(i.entity))
            .map(|i| i.id)
            .collect();
        if !gone.is_empty() {
            let _ = self.release_instances(&gone);
        }
    }

    // ---- whole ticks, history and reload -----------------------------------------------------

    /// One complete simulation tick: the scripts, the world's own `fixed_update`, the frame
    /// `on tick` hooks. With recording on, the state before the tick is kept for rewinding.
    pub fn step(&mut self, world: &mut World, dt: f32, input: &TickInput) -> Result<(), ScriptFault> {
        // A tick that a debugger stopped in goes on first.
        match self.is_stopped() {
            true => match self.go_on(world)? {
                Went::Stopped | Went::ToEnd => return Ok(()),
                Went::ToWorld => {}
            },
            false => {
                self.begin_tick(world, input)?;
                self.fixed_tick(world, dt, input)?;
                if self.is_stopped() {
                    return Ok(());
                }
            }
        }
        world.fixed_update(dt);
        world.capture_transforms();
        self.end_tick(world, dt)
    }

    /// Before a tick: collects finished entities and keeps the starting state when recording.
    /// An engine that owns the loop calls it, then [`fixed_tick`](Self::fixed_tick), lets the
    /// world step, and finishes with [`end_tick`](Self::end_tick).
    pub fn begin_tick(&mut self, world: &mut World, input: &TickInput) -> Result<(), ScriptFault> {
        self.forget_lines();
        self.catch_up_with_editor(world);
        self.reap(world);
        if !std::mem::replace(&mut self.state.begun, true) {
            self.note_scene_paths(world);
            self.place_test(world);
            SceneLayouts::play(world);
            // The first scripts can ask about the world as it was loaded.
            #[cfg(feature = "nanite")]
            if self.is_3d {
                Physics3D::tick(world, 0.0);
            }
        }
        if self.recording {
            self.ring.began = Some(web_time::Instant::now());
            if self.ring.is_empty() {
                world.note_passes(true);
                self.record(world, input).map_err(|e| self.host_error(e))?;
            }
        }
        Ok(())
    }

    /// After the world stepped: shows the scripts what became of their `CharacterBody2D`s, runs every `on tick`,
    /// then stores the tick's state in the history ring.
    pub fn end_tick(&mut self, world: &mut World, dt: f32) -> Result<(), ScriptFault> {
        self.read_bodies(world);
        #[cfg(feature = "nanite")]
        self.say_problems(world);
        if let Some(fault) = &self.fault {
            return Err(fault.clone());
        }
        let ran = self.run_frame(world, dt);
        let ran = self.or_later(ran, || Todo::EndTick);
        self.concluded(ran)?;
        if self.is_stopped() {
            return self.show_variables(world, dt, true);
        }
        self.show_layouts(world);
        self.keep_tick(world)
    }

    /// Stores the tick's state in the history.
    fn keep_tick(&mut self, world: &mut World) -> Result<(), ScriptFault> {
        if self.recording {
            let input = self.last_input.clone();
            self.record(world, &input).map_err(|e| self.host_error(e))?;
        }
        self.make_wanted_states(world);
        Ok(())
    }

    /// Prints what physics found wrong with the scene.
    #[cfg(feature = "nanite")]
    fn say_problems(&mut self, world: &mut World) {
        let Some(physics) = world.resources.get_mut::<Physics3D>() else { return };
        if !physics.problems().is_empty() {
            for problem in physics.take_problems() {
                self.say(problem.message);
            }
        }
    }

    /// Whether the scripts want the pointer locked and hidden, if they said so since the last call.
    #[cfg(feature = "nanite")]
    pub fn take_mouse_capture(&mut self) -> Option<bool> {
        self.space.capture_mouse.take()
    }

    /// Puts back what was not taken yet, in the place of what a preview asked for.
    #[cfg(feature = "nanite")]
    pub(super) fn set_mouse_capture(&mut self, capture: Option<bool>) {
        self.space.capture_mouse = capture;
    }

    /// Whether the world was put back to another tick since the last call, so that nothing in the picture may
    /// be carried over from the frame before.
    #[cfg(feature = "nanite")]
    pub fn take_cut(&mut self) -> bool {
        std::mem::take(&mut self.space.cut)
    }

    /// Whether this is the host of a 3D project.
    pub fn is_3d(&self) -> bool {
        self.is_3d
    }

    #[cfg(feature = "nanite")]
    pub(super) fn pipeline3d_view(&self) -> Option<Handle<Object>> {
        self.globals.pipeline3d
    }

    fn host_error(&self, error: GameplayError) -> ScriptFault {
        let mut fault = self.host_fault(self.state.tick, Trap::Fault);
        fault.message = error.to_string();
        fault
    }

    /// Notes what the tick that is over was given, and every so often the game as it is now.
    pub(crate) fn record(&mut self, world: &mut World, input: &TickInput) -> Result<(), GameplayError> {
        let start = web_time::Instant::now();
        let tick = self.state.tick;
        let updates = world.take_passes().updates;
        let log = self.vm.task_replay_log().iter().rev();
        let ends = log.take_while(|end| end.completion_tick >= tick).filter(|end| end.completion_tick == tick);
        let ends = ends.map(|end| (end.task_id, !(end.cancelled || end.timed_out))).collect();
        let last = self.ring.get(tick.wrapping_sub(1)).map(|entry| &entry.given.input);
        let input = last.filter(|last| ***last == *input).cloned().unwrap_or_else(|| Rc::new(input.clone()));
        let lines = self.vm.line_execution_counts();
        let is_due = self.ring.is_due(tick);
        let is_new = self.ring.is_touched;
        self.ring.note_time();
        let mut entry = RingEntry::new(tick, Given { dt: self.tick_length, input, updates, ends }, lines);
        entry.is_new = is_new;
        self.follow(world, &mut entry);
        self.ring.push(entry);
        self.states.note_tick(tick);
        let kept = if is_due { self.keep_whole(world) } else { Ok(()) };
        self.ring.note_cost(start.elapsed());
        kept
    }

    /// Makes a whole state of the last tick, as the game is now.
    pub(super) fn keep_whole(&mut self, world: &World) -> Result<(), GameplayError> {
        let start = web_time::Instant::now();
        let whole = self.capture(world)?;
        self.ring.make_whole(whole, start.elapsed());
        Ok(())
    }

    /// Everything [`restore_whole`](Self::restore_whole) needs to come back to this moment.
    pub(crate) fn capture(&mut self, world: &World) -> Result<Whole, GameplayError> {
        self.between_ticks()?;
        let mut room = std::mem::take(&mut self.ring.room);
        let before = self.ring.entries().rev().find_map(|entry| entry.whole.as_ref());
        let snapshot = world
            .keep(self.codecs(), &mut room, before.map(|before| &before.world))
            .map_err(|e| GameplayError::Snapshot(e.to_string()));
        self.ring.room = room;
        Ok(Whole {
            world: snapshot?,
            vm: self.vm.checkpoint()?,
            state: self.state.keep(),
            named: self.named,
            hits: world
                .query::<ScriptBinding>()
                .filter(|(_, binding)| !binding.inbox.borrow().is_empty())
                .map(|(_, binding)| (binding.instance.get(), binding.inbox.borrow().clone()))
                .collect(),
            given: super::ring::given_to(world),
            sounds: self.sounds.asked().to_vec(),
        })
    }

    pub(crate) fn ring(&self) -> &Ring {
        &self.ring
    }

    pub(crate) fn ring_mut(&mut self) -> &mut Ring {
        &mut self.ring
    }

    pub(crate) fn restore_whole(&mut self, world: &mut World, entry: &Whole) -> Result<(), GameplayError> {
        self.give_up_tick();
        self.vm.abandon();
        world
            .go_back(&entry.world, self.codecs())
            .map_err(|e| GameplayError::Snapshot(e.to_string()))?;
        world.take_passes();
        for (instance, hits) in &entry.hits {
            let mut bindings = world.query::<ScriptBinding>();
            if let Some((_, binding)) = bindings.find(|(_, binding)| binding.instance.get() == *instance) {
                binding.inbox.replace(hits.clone());
            }
        }
        for (instance, fields) in &entry.given {
            let mut bindings = world.query::<ScriptBinding>();
            if let Some((_, binding)) = bindings.find(|(_, binding)| binding.instance.get() == *instance) {
                binding.given.replace(fields.clone());
            }
        }
        let program = self.vm.shared_program().clone();
        self.vm.restore(&entry.vm)?;
        self.state = entry.state.state();
        self.touched.forget();
        self.changes = Changes::default();
        self.names = Names::default();
        self.look_again()?;
        // The scripts may have been others then. `sources` stay what was saved last, as the next save is on
        // top of that.
        if !Arc::ptr_eq(&program, self.vm.shared_program()) {
            self.take_declared(Declared::of(self.vm.program()));
            self.look_at_program();
        }
        self.take_named(entry.named);
        self.refresh_hooks();
        self.fault = None;
        self.wishes = Wishes::default();
        self.forget_drawings(world);
        self.note_entities();
        #[cfg(feature = "nanite")]
        {
            self.space.cut = true;
            self.state.loading.ask_again();
        }
        self.other_entities = true;
        self.show_layouts(world);
        Ok(())
    }

    pub(crate) fn last_input(&self) -> &TickInput {
        &self.last_input
    }

    pub(crate) fn clear_fault(&mut self) {
        self.fault = None;
    }

    pub(super) fn set_fault(&mut self, fault: Option<ScriptFault>) {
        self.fault = fault;
    }

    pub(super) fn set_last_input(&mut self, input: TickInput) {
        self.last_input = input;
    }

    /// Puts back the sources that go with a restored program.
    pub(super) fn set_sources(&mut self, sources: Vec<ScriptSource>) {
        self.take_sources(sources);
    }

    fn take_sources(&mut self, sources: Vec<ScriptSource>) {
        let noted = Noted::of(&sources, self.vm.program(), self.is_3d);
        self.take_noted(sources, noted);
    }

    /// For the scripts that run from now on.
    pub(super) fn take_named(&mut self, named: Named) {
        self.named = named;
        #[cfg(feature = "nanite")]
        {
            self.space.hands.borrow_mut().tells_kinds = named.space.surface;
        }
    }

    /// `noted` is what the scripts are and what they became.
    fn take_noted(&mut self, sources: Vec<ScriptSource>, noted: Noted) {
        #[cfg(feature = "nanite")]
        if !self.named.space.weather {
            self.forget_weather();
        }
        self.take_named(noted.named);
        self.note_entities();
        self.sources = sources;
        self.take_declared(noted.declared);
        self.sounds.take_files(noted.sounds);
    }

    /// Takes what the program that runs now declares.
    fn take_declared(&mut self, Declared { catalog, globals }: Declared) {
        self.catalog = catalog;
        register_scripts(&mut self.registry, &self.catalog, self.vm.program());
        self.globals.spawn_queue = globals["spawn_queue"];
        self.globals.destroy_queue = globals["destroy_queue"];
        self.globals.asked = Asked::find(&globals).expect("the prelude has them");
        if let Some(Ok(Value::Object(scenes))) = globals.get("scenes").map(|&scenes| self.vm.global(scenes).cloned()) {
            let _ = close(self.vm.heap_mut(), scenes, "scenes");
        }
    }

    /// Replaces what has been printed and not taken yet.
    pub(super) fn set_output(&mut self, output: String) {
        self.vm.take_output();
        self.output = output;
    }

    /// When and in which hook a script last moved `entity`.
    pub(super) fn moved(&self, entity: EntityId) -> Option<(u64, Lifecycle)> {
        self.state.views.get(&entity)?.moved
    }

    /// The behaviour types on `entity`.
    pub(super) fn behaviour_names(&self, entity: EntityId) -> impl Iterator<Item = &str> {
        self.state
            .instances
            .iter()
            .filter(move |i| i.entity == entity && i.kind == Kind::Behaviour)
            .map(|i| &*i.type_name)
    }

    /// The behaviour types on `entity` that have `hook`.
    pub(super) fn behaviours_with(
        &self,
        entity: EntityId,
        hook: Lifecycle,
    ) -> impl Iterator<Item = &str> {
        self.state
            .instances
            .iter()
            .filter(move |i| i.entity == entity && i.kind == Kind::Behaviour && i.has(hook))
            .map(|i| &*i.type_name)
    }

    /// The names from the root of the scene to `entity`, joined by `/`, for an entity the scene had before
    /// the first tick; `None` for one made while the game ran.
    pub fn scene_path(&self, entity: EntityId) -> Option<&str> {
        self.scene_paths.get(&entity).map(String::as_str)
    }

    fn note_scene_paths(&mut self, world: &World) {
        for (id, entity) in world.iter() {
            let mut path = entity.name.clone();
            let mut parent = entity.parent();
            while let Some(above) = parent.and_then(|id| world.entity(id)) {
                path.insert(0, '/');
                path.insert_str(0, &above.name);
                parent = above.parent();
            }
            self.scene_paths.insert(id, path);
        }
    }

    /// Sets one field of a live behaviour instance or component record, keeping the width of a number.
    /// `instance` is the instance name on the entity (`controller`, `health`, `body`).
    pub fn set_script_field(
        &mut self,
        entity: EntityId,
        instance: &str,
        field: &str,
        value: &Doc,
    ) -> Result<(), GameplayError> {
        let missing = || GameplayError::Reload(format!("this entity has no field {instance}.{field}"));
        let view = self.state.views.get(&entity).ok_or_else(missing)?;
        let heap = self.vm.heap();
        let Some(&Value::Object(object)) = heap.object(view.handle)?.get(instance) else {
            return Err(missing());
        };
        heap.object(object)?.get(field).ok_or_else(missing)?;
        let index = self.state.instances.iter().position(|instance| instance.object == Value::Object(object));
        let ty = index.and_then(|index| self.type_of_field(index, field)).flatten();
        let set = self.set_field_of(object, field, value, ty.as_deref());
        set.map_err(|why| GameplayError::Reload(format!("{instance}.{field}: {why}")))?;
        self.ring.is_touched = true;
        Ok(())
    }

    /// Per-line execution counts of everything run so far.
    pub fn line_counts(&self) -> Vec<LineCount> {
        self.vm.line_execution_counts()
    }

    pub fn enable_counters(&mut self) {
        self.vm.enable_counters();
    }

    /// An error when the scripts run from an image, which is a Release program and has no links
    /// to replace its functions by.
    pub(crate) fn reloadable(&self) -> Result<(), GameplayError> {
        match self.tier {
            ScriptTier::Native { .. } => Err(GameplayError::Reload(
                "scripts in a NativeAOT image can't be reloaded".into(),
            )),
            _ => Ok(()),
        }
    }

    /// Recompiles the edited files and swaps them into the running VM at a tick boundary,
    /// keeping every live instance and component record: fields are matched by name, new
    /// fields take their defaults, removed ones are dropped, and a behaviour's `on reload(old)`
    /// runs with a copy of what it held. The world is untouched.
    ///
    /// After a fault the game goes back to where the tick that failed began, and does it once more with the new
    /// scripts, and with what an editor has changed since. Without a history it goes on from where it is.
    ///
    /// The game stands still while the scripts compile. [`save_scripts`](Self::save_scripts) lets it go on.
    pub fn reload_scripts(
        &mut self,
        world: &mut World,
        edits: &[ScriptSource],
    ) -> Result<ReloadReport, GameplayError> {
        self.reload_with(world, edits, None)
    }

    /// `made` is what `edits` were compiled to, if they are.
    fn reload_with(
        &mut self,
        world: &mut World,
        edits: &[ScriptSource],
        made: Option<Made>,
    ) -> Result<ReloadReport, GameplayError> {
        let Some(fault) = self.fault.clone() else {
            return self.swap_scripts(world, edits, made);
        };
        self.reloadable()?;
        let before = fault.tick.saturating_sub(1);
        if self.reachable(before).is_ok() {
            let voices = Voices::take(world);
            let rewound = self.rewind_with_edits(world, before);
            voices.give_back(world);
            rewound?;
        }
        self.fault = None;
        let done = self.swap_scripts(world, edits, made);
        if done.is_err() {
            self.fault = Some(fault);
        }
        done
    }

    fn swap_scripts(
        &mut self,
        world: &mut World,
        edits: &[ScriptSource],
        made: Option<Made>,
    ) -> Result<ReloadReport, GameplayError> {
        self.reloadable()?;
        if self.is_stopped() {
            self.reload_later(edits);
            return Ok(ReloadReport::default());
        }
        let mut step = Step::new("old values");
        // Going back to before a fault may have brought back other scripts than those it was compiled for.
        let Made { prepared, sources, noted, scenes, prefabs, environments, materials, garments, .. } = match made.filter(|made| made.prepared.follows(&self.vm)) {
            Some(made) => made,
            None => self.order(edits).make()?,
        };
        let refused = |e: Refused| GameplayError::Reload(hidl_debug::describe_reload_error(&e));
        // Detached copies of what the behaviours with an `on reload(old)` hold.
        let mut olds: Vec<(usize, Value)> = Vec::new();
        let behaviours = prepared.program().gameplay().behaviours.iter();
        let asks = behaviours.filter(|b| b.hooks[Lifecycle::Reload as usize].is_some());
        let asks: HashSet<&str> = asks.map(|b| b.name.as_str()).collect();
        for (index, instance) in self.state.instances.iter().enumerate() {
            let Value::Object(object) = instance.object else { continue };
            if !asks.contains(&*instance.type_name) {
                continue;
            }
            let heap = self.vm.heap();
            let copy: Vec<(String, Doc)> = heap
                .object(object)?
                .iter()
                .filter(|(k, _)| !k.as_str().starts_with('$'))
                .filter_map(|(k, v)| {
                    let doc = from_vm(heap, v);
                    (!matches!(doc, Doc::Null) || matches!(v, Value::Null)).then(|| (k.as_str().to_owned(), doc))
                })
                .collect();
            let value = to_vm(self.vm.heap_mut(), &Doc::Object(copy), None)?;
            self.vm.heap_mut().set_field(self.globals.anchor, &format!("o{}", instance.id), value.clone())?;
            olds.push((index, value));
        }
        step.next("machine");
        let before = self.vm.shared_program().clone();
        let applied = match self.vm.apply_reload(prepared) {
            Ok(applied) => applied,
            Err(e) => {
                self.forget_olds();
                return Err(refused(e));
            }
        };
        self.reloads.replaced.push(before.clone());
        step.next("host");
        install_math_effects(&mut self.vm);
        self.stops.relink(&mut self.vm, None);
        let nothing = Catalog { behaviours: Vec::new(), components: Vec::new() };
        let catalog = std::mem::replace(&mut self.catalog, nothing);
        self.rules.scenes = scenes;
        self.take_noted(sources, noted);
        self.runs_newest();
        // The history has this tick with the scripts before.
        world.resources.insert(crate::scene2d::EditedByHand);
        let heap = self.vm.heap_mut();
        for (word, files) in [("prefabs", &prefabs), ("environments", &environments), ("materials", &materials), ("garments", &garments)] {
            if let Some(Value::Object(table)) = heap.object(self.globals.anchor)?.get(word).cloned() {
                name_files(heap, table, files)?;
            }
        }
        #[cfg(feature = "nanite")]
        {
            (self.environments, self.materials, self.garments) = (environments, materials, garments);
            self.provide_looks(world);
        }
        self.refresh_hooks();
        step.next("objects");
        for missed in self.stops.aside(&mut self.vm).catch_up_all(&before)? {
            let said = hidl_debug::describe_missed(self.vm.program(), &missed);
            self.output.push_str(&said);
            self.output.push('\n');
        }
        step.next("behaviours");
        let mut news: HashMap<(Kind, Rc<str>), Rc<News>> = HashMap::new();
        for index in 0..self.state.instances.len() {
            let Instance { kind, type_name, .. } = &self.state.instances[index];
            let of = (*kind, type_name.clone());
            let new = match news.get(&of) {
                Some(new) => new.clone(),
                None => {
                    let new = Rc::new(self.news(of.0, &of.1, &before, &catalog));
                    news.insert(of, new.clone());
                    new
                }
            };
            if let Err(fault) = self.catch_up(world, index, &before, &new) {
                self.vm.forget_fault();
                self.output.push_str(&format!("what is new in a script can not be made: {fault}\n"));
                // Until that is corrected the new fields are empty.
                if let Value::Object(object) = self.state.instances[index].object {
                    self.vm.fill_in(object)?;
                }
            }
            self.take_new_defaults(index, &new);
        }
        step.next("on reload");
        let mut report = ReloadReport {
            migrated: applied.migrated,
            retained: applied.retained,
            behaviours: self.catalog.behaviours.len(),
            ..ReloadReport::default()
        };
        for (index, old) in olds {
            let ran = self.quietly(|host| host.call_hook(index, Lifecycle::Reload, &[old]));
            ran.map_err(|halt| GameplayError::Script(halt.to_string()))?;
            report.reload_hooks += 1;
        }
        self.forget_olds();
        self.touched.forget();
        self.vm.finish_tick()?;
        Ok(report)
    }

    fn forget_olds(&mut self) {
        for instance in &self.state.instances {
            let _ = self.vm.heap_mut().remove_field(self.globals.anchor, &format!("o{}", instance.id));
        }
    }

    /// What a reload changes for every instance of a behaviour or component. `before` and `catalog` are of the scripts
    /// that ran until now.
    fn news(&self, kind: Kind, name: &str, before: &Program, catalog: &Catalog) -> News {
        let program = self.vm.program();
        let fields = |program: &Program| {
            let gameplay = program.gameplay();
            match kind {
                Kind::Behaviour => gameplay.behaviours.iter().find(|b| b.name == name).map(|b| b.parameters.clone()),
                Kind::Component => gameplay.components.iter().find(|c| c.name == name).map(|c| c.fields.clone()),
            }
        };
        let written = |field: &AuthoredField| {
            let fields = crate::assets2d::parse_fields(&format!("{}: {}", field.name, field.default.as_ref()?)).ok()?;
            Some(fields.into_iter().next()?.1)
        };
        let old = fields(before).unwrap_or_default();
        let new = fields(program).unwrap_or_default();
        let changed = new.iter().filter_map(|field| {
            let old = old.iter().find(|old| old.name == field.name && old.ty == field.ty)?;
            (old.default != field.default).then(|| Some((field.name.clone(), written(old)?, written(field)?)))?
        });
        let defaults = changed.collect();
        if kind == Kind::Behaviour {
            let now = self.catalog.behaviours.iter().find(|b| b.name == name);
            let had = before.class(name).map_or(&[][..], |class| &class.fields);
            let has = program.class(name).map_or(&[][..], |class| &class.fields);
            return News {
                outgrown: now.is_some_and(|b| self.vm.outgrown(before, name, b.def.constructor)),
                drops: had.iter().any(|(old, _)| has.iter().all(|(now, _)| now != old)),
                had: vec![],
                has: vec![],
                defaults,
            };
        }
        let declared = |catalog: &Catalog| {
            let mut components = catalog.components.iter();
            components.find(|c| c.name == name).map_or(vec![], |c| c.fields.clone())
        };
        let (had, has) = (declared(catalog), declared(&self.catalog));
        News { outgrown: had != has, drops: false, had, has, defaults }
    }

    /// Gives an instance what a reload added to its behaviour or component. What it has already is not made
    /// again. The instance stays the same object, because other scripts and the routines that wait have it.
    fn catch_up(
        &mut self,
        world: &World,
        index: usize,
        before: &Program,
        news: &News,
    ) -> Result<(), ScriptFault> {
        let instance = &self.state.instances[index];
        let Value::Object(object) = instance.object else { return Ok(()) };
        let News { had, has, .. } = news;
        // A component may have lost one before, when the game went back.
        let lacks = |fields: &hidl_runtime::Fields| has.iter().any(|(name, _)| fields.get(name).is_none());
        let outgrown = news.outgrown || !has.is_empty() && self.vm.heap().object(object).is_ok_and(lacks);
        if !outgrown && !news.drops {
            return Ok(());
        }
        let instance = instance.clone();
        if news.drops {
            let dropped = self.vm.drop_fields(before, &instance.type_name, object);
            self.trap(dropped, "construct", Some(&instance))?;
        }
        if !outgrown {
            return Ok(());
        }
        let made = self.renewed(world, &instance, object, before, had, has);
        // It came with an own `nodes`, and the instance keeps the one it has.
        if let Some(nodes) = instance.nodes {
            let kept = Value::Object(nodes);
            let _ = self.vm.heap_mut().set_field(self.globals.anchor, &format!("n{}", instance.id), kept);
        }
        let Value::Object(fresh) = made? else { return Ok(()) };
        let done = match instance.kind {
            Kind::Behaviour => self.vm.catch_up(before, object, fresh),
            Kind::Component => self.catch_up_component(object, fresh, had, has),
        };
        self.trap(done, "construct", Some(&instance))
    }

    /// Fields whose default is another one in the new text take it, if no document sets them and the game hasn't changed
    /// them. So a number behind `=` can be tried while the game runs. What isn't written out as a value stays.
    fn take_new_defaults(&mut self, index: usize, news: &News) {
        let instance = &self.state.instances[index];
        let Value::Object(object) = instance.object else { return };
        let mut new = vec![];
        for (name, was, is) in &news.defaults {
            if instance.authored.iter().any(|(authored, _)| authored == name) {
                continue;
            }
            let heap = self.vm.heap();
            let Some(value) = heap.object(object).ok().and_then(|held| held.get(name)) else { continue };
            if from_vm(heap, value) == *was {
                new.push((name.clone(), is.clone()));
            }
        }
        for (name, value) in new {
            if let Err(problem) = self.give_field(index, object, &name, &value) {
                let problem = format!("{}.{name}: {problem}", self.state.instances[index].type_name);
                self.say(problem);
            }
        }
    }

    /// An object with all that the behaviour or component of `instance` has now. It has the values of
    /// `object`, and only the rest is calculated.
    fn renewed(
        &mut self,
        world: &World,
        instance: &Instance,
        object: Handle<Object>,
        before: &Program,
        had: &[(String, Option<String>)],
        has: &[(String, Option<String>)],
    ) -> Result<Value, ScriptFault> {
        let (entity, id, name) = (instance.entity, instance.id, &*instance.type_name);
        let (_, mut make, mut given) =
            self.prepare_instance(world, entity, id, name, &instance.field, &instance.authored)?;
        let constructor = make;
        let ready = match (instance.kind, given.first()) {
            (Kind::Behaviour, _) => self.vm.renewal(before, object, make, &given).map(|renewal| {
                if let Some(renewal) = renewal {
                    (make, given) = renewal;
                }
            }),
            (Kind::Component, Some(&Value::Object(input))) => {
                let heap = self.vm.heap_mut();
                has.iter().filter(|field| had.contains(field)).try_for_each(|(name, _)| {
                    let held = heap.object(object)?.get(name).cloned();
                    held.map_or(Ok(()), |held| heap.set_field(input, name, held))
                })
            }
            _ => Ok(()),
        };
        self.trap(ready, "construct", Some(instance))?;
        match self.stops.aside(&mut self.vm).call(make, &given) {
            Ok(made) if self.vm.fault().is_none() => self.made(instance, made),
            _ => {
                self.vm.forget_fields(constructor);
                Err(self.fault_of("construct", Some(instance)))
            }
        }
    }

    fn catch_up_component(
        &mut self,
        object: Handle<Object>,
        fresh: Handle<Object>,
        had: &[(String, Option<String>)],
        has: &[(String, Option<String>)],
    ) -> Result<(), Trap> {
        let heap = self.vm.heap_mut();
        for (name, _) in had.iter().filter(|(old, _)| !has.iter().any(|(now, _)| now == old)) {
            heap.remove_field(object, name)?;
        }
        for field in has.iter().filter(|field| !had.contains(field)) {
            let Some(new) = heap.object(fresh)?.get(&field.0).cloned() else { continue };
            let value = match (heap.object(object)?.get(&field.0), new) {
                (Some(Value::Int(n)), Value::F32(_)) => Value::F32(*n as f32),
                (Some(Value::Int(n)), Value::F64(_)) => Value::F64(*n as f64),
                (Some(Value::F32(n)), Value::F64(_)) => Value::F64(f64::from(*n)),
                (Some(Value::F64(n)), Value::F32(_)) => Value::F32(*n as f32),
                (_, new) => new,
            };
            heap.set_field(object, &field.0, value)?;
        }
        Ok(())
    }
}

/// Where a prefab is to be spawned.
#[derive(Clone, Copy)]
enum At {
    Flat(Vec2),
    Space(Vec3),
}

/// A copy of a prefab that a script asked for.
struct Spawn {
    path: String,
    at: Option<At>,
    /// What goes along, by the names of the parameters.
    values: Option<Handle<Object>>,
}

/// Where the anchor holds the values of [`State::given`].
const GIVEN: &str = "given";

/// Prints what is wrong, unless it was `said` before.
fn say(output: &mut String, said: &mut HashSet<String>, problem: String) {
    // A game that goes wrong in ever new ways can't fill the memory with it.
    if said.len() < 1000 && !said.contains(&problem) {
        output.push_str(&problem);
        output.push('\n');
        said.insert(problem);
    }
}

/// The call that makes the object of a behaviour or a component.
const CONSTRUCT: &str = "construct";

/// The component behind `me.body`.
const BODY: &str = "Horizon.Physics.CharacterBody2D";

impl CompView {
    /// Takes new property values. The names nearly always stay the same, and then so do the
    /// fields that stand for them.
    fn set_shadow(&mut self, props: Vec<(String, Doc)>) {
        if !props.iter().map(|(k, _)| k).eq(self.shadow.iter().map(|(k, _)| k)) {
            self.fields = Rc::default();
        }
        self.shadow = props;
    }

    /// Remembers that `shadow` is what the object holds.
    fn note(&mut self, heap: &mut Heap) {
        self.seen.forget();
        self.lists = true;
        let Ok(fields) = heap.object(self.handle) else { return };
        if self.fields.len() != fields.supplied() {
            return;
        }
        // What a value refers to changes without a write to the object. Lists tell of it, for what is in them.
        let (mut lists, mut refers) = (false, false);
        for ((_, property), (_, value)) in self.fields.iter().zip(fields.iter()) {
            match value {
                _ if property.is_none() => {}
                Value::List(list) => {
                    lists = true;
                    refers |= heap.list(*list).is_ok_and(|items| items.iter().any(Value::is_reference));
                }
                value => refers |= value.is_reference(),
            }
        }
        self.lists = lists;
        if refers {
            return;
        }
        self.seen.note(heap, self.handle);
        if lists {
            for slot in 0..self.fields.len() {
                if let Some(list) = list_in(&self.fields, heap, self.handle, slot) {
                    let _ = heap.watch_list(list);
                }
            }
        }
    }

    /// Whether `shadow` is still what the object holds.
    fn is_current(&self, heap: &mut Heap) -> bool {
        is_current(self.seen, self.lists, &self.fields, heap, self.handle)
    }

    /// Whether the host hears of the next change to it.
    fn is_watched(&self, heap: &Heap) -> bool {
        heap.is_watched(self.handle) && self.lists(heap).all(|list| heap.is_list_watched(list))
    }

    /// The lists among its properties, as far as the host has seen the object.
    fn lists(&self, heap: &Heap) -> impl Iterator<Item = Handle<List>> {
        let fields = if self.lists { self.fields.len() } else { 0 };
        (0..fields).filter_map(|slot| list_in(&self.fields, heap, self.handle, slot))
    }

    /// Shows what the component made of the properties a script has `written`, and what else is another value now.
    /// `false` when all of it has to be read again.
    fn show_again(
        &mut self,
        heap: &mut Heap,
        registry: &Registry,
        world: &World,
        id: EntityId,
        written: impl Iterator<Item = usize>,
    ) -> bool {
        let (ty, object) = (&self.ty, self.handle);
        let mut show = |name: &str, value: &Doc| {
            let _ = ty.names(name, |names| mirror(heap, object, names, value));
        };
        if !registry.reread_component(world, id, ty.slot, self.nth, ty.part, &mut self.shadow, &mut show) {
            return false;
        }
        for property in written {
            // Often it is what the script wrote.
            let (name, value) = &self.shadow[property];
            let Ok(value) = ty.names(name, |names| convert_prop(heap, value, names)) else { continue };
            for (slot, _) in self.fields.iter().enumerate().filter(|(_, field)| field.1 == Some(property)) {
                let is = heap.get_slot(object, slot);
                let same = |is: &Value| std::mem::discriminant(is) == std::mem::discriminant(&value) && *is == value;
                if !is.is_some_and(same) {
                    let _ = heap.set_slot(object, slot, value.clone());
                }
            }
        }
        self.note(heap);
        true
    }

    /// Makes `self.fields` match the heap object again if it does not.
    fn line_up(&mut self, object: &Fields) {
        let same = |((a, _), (b, _)): (&(Text, Option<usize>), (&Text, &Value))| a.shares_storage(b) || a == b;
        if self.fields.len() == object.iter().len() && self.fields.iter().zip(object.iter()).all(same) {
            return;
        }
        let property = |field: &str| {
            let stands_for = |k: &str| self.ty.names(k, |names| names.shown == field);
            self.shadow.iter().position(|(k, _)| stands_for(k))
        };
        self.fields = Rc::new(object.iter().map(|(name, _)| (name.clone(), property(name.as_str()))).collect());
    }
}

/// The field `name` of an object, looked for in `slot` first and remembered there.
pub(super) fn peek<'a>(fields: &'a Fields, slot: &mut usize, name: &str) -> Option<&'a Value> {
    if let Some((key, value)) = fields.iter().nth(*slot)
        && key.as_str() == name
    {
        return Some(value);
    }
    let (index, (_, value)) =
        fields.iter().enumerate().find(|(_, (key, _))| key.as_str() == name)?;
    *slot = index;
    Some(value)
}

/// Sets the field `name` of an object, adding it when there is none. As [`peek`], the slot is
/// where to look first.
pub(super) fn put(
    heap: &mut Heap,
    object: Handle<Object>,
    slot: &mut usize,
    name: &str,
    value: Value,
) -> Result<(), Trap> {
    let Some(value) = heap.set_slot_named(object, *slot, name, value)? else { return Ok(()) };
    heap.set_field(object, name, value)?;
    *slot = heap.resolve_slot(object, name).unwrap_or_default();
    Ok(())
}

/// The list in field `slot` of a component's view, if the field stands for a property.
fn list_in(fields: &[(Text, Option<usize>)], heap: &Heap, object: Handle<Object>, slot: usize) -> Option<Handle<List>> {
    fields[slot].1?;
    match heap.get_slot(object, slot) {
        Some(Value::List(list)) => Some(*list),
        _ => None,
    }
}

/// `lists` and `fields` are those of a [`CompView`].
fn is_current(
    seen: Seen,
    lists: bool,
    fields: &[(Text, Option<usize>)],
    heap: &mut Heap,
    object: Handle<Object>,
) -> bool {
    if !seen.is_current(heap, object) {
        return false;
    }
    let mut slots = 0..if lists { fields.len() } else { 0 };
    slots.all(|slot| list_in(fields, heap, object, slot).is_none_or(|list| heap.is_list_watched(list)))
}

/// Writes a component property into its view.
fn mirror(
    heap: &mut Heap,
    object: Handle<Object>,
    names: &PropertyNames,
    value: &Doc,
) -> Result<(), Trap> {
    let value = convert_prop(heap, value, names)?;
    heap.set_field(object, &names.shown, value)
}

/// `value` as a document value if a script changed it from `was`. A value it left alone, which
/// is nearly every one, is recognised without converting it.
fn changed_doc(heap: &Heap, value: &Value, was: &Doc) -> Option<Doc> {
    let same = match (value, was) {
        (Value::Bool(b), Doc::Bool(a)) => a == b,
        (Value::Int(b), Doc::Number(a)) => *a == *b as f64,
        (Value::F32(b), Doc::Number(a)) => *a as f32 == *b,
        (Value::F64(b), Doc::Number(a)) => a == b,
        (Value::Degrees(b), Doc::Measure(a, Unit::Degrees)) => *a as f32 == *b as f32,
        (Value::Text(b), Doc::String(a)) => a == b.as_str(),
        (Value::Vec2(b), Doc::Vector(a)) => a[..] == b[..],
        (Value::Vec3(b), Doc::Vector(a)) => a[..] == b[..],
        (Value::Vec4(b), Doc::Vector(a)) => a[..] == b[..],
        (Value::List(b), Doc::Array(a)) => heap.list(*b).is_ok_and(|b| {
            a.len() == b.len() && b.iter().zip(a).all(|(b, a)| changed_doc(heap, b, a).is_none())
        }),
        _ => false,
    };
    if same {
        return None;
    }
    let now = from_vm(heap, value);
    (!doc_close(was, &now)).then_some(now)
}

/// `input.clone()` into a kept one, which for the same actions allocates nothing.
fn remember_input(kept: &mut TickInput, input: &TickInput) {
    let actions = &mut kept.actions;
    actions.truncate(input.actions.len());
    let known = actions.len();
    for (kept, (action, axis, held, pressed)) in actions.iter_mut().zip(&input.actions) {
        kept.0.clone_from(action);
        (kept.1, kept.2, kept.3) = (*axis, *held, *pressed);
    }
    actions.extend_from_slice(&input.actions[known..]);
    kept.said.clone_from(&input.said);
    kept.button.clone_from(&input.button);
    kept.fullscreen = input.fullscreen;
}

/// An angle as the script has it. `0.1` stays `0.1deg` there.
fn degrees(n: f32) -> Value {
    Value::Degrees(shortest(n))
}

fn vec2(v: Vec2) -> Value {
    Value::Vec2([v.x, v.y])
}

pub(super) fn read_f32(v: &Value) -> Option<f32> {
    match v {
        Value::F32(n) => Some(*n),
        Value::F64(n) => Some(*n as f32),
        Value::Int(n) => Some(*n as f32),
        _ => None,
    }
}

pub(super) fn read_vec2(heap: &hidl_runtime::Heap, v: &Value) -> Option<Vec2> {
    match v {
        Value::Vec2(xy) => Some(Vec2::from(*xy)),
        Value::Tuple(h) | Value::List(h) => {
            let items = heap.list(*h).ok()?;
            if items.len() < 2 {
                return None;
            }
            Some(Vec2::new(read_f32(&items[0])?, read_f32(&items[1])?))
        }
        _ => None,
    }
}

fn same_vec(a: Vec2, b: Vec2) -> bool {
    a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits()
}

fn doc_close(a: &Doc, b: &Doc) -> bool {
    match (a, b) {
        (Doc::Number(x), Doc::Number(y)) => (x - y).abs() <= 1e-6 * x.abs().max(1.0),
        (Doc::Measure(x, of), Doc::Measure(y, unit)) => of == unit && (x - y).abs() <= 1e-6 * x.abs().max(1.0),
        (Doc::Vector(x), Doc::Vector(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| (p - q).abs() <= 1e-6 * p.abs().max(1.0))
        }
        _ => a == b,
    }
}

fn install_math_effects(vm: &mut Vm) {
    use super::convert::as_f64;
    let b = vm.bindings_mut();
    // HIDL has the rules of `sqrt`, `clamp` and the like, so compiled scripts calculate them
    // without a call.
    let _ = b.install_math();
    let _ = b.install_stateless_effect("vec2", &[("x", "f32"), ("y", "f32")], "vec2", |_, _, args| {
        let x = args.first().and_then(as_f64).unwrap_or(0.0) as f32;
        let y = args.get(1).and_then(as_f64).unwrap_or(0.0) as f32;
        Ok(Value::Vec2([x, y]))
    });
    let _ = b.install_stateless_effect(
        "vec3",
        &[("x", "f32"), ("y", "f32"), ("z", "f32")],
        "vec3",
        |_, _, args| {
            let x = args.first().and_then(as_f64).unwrap_or(0.0) as f32;
            let y = args.get(1).and_then(as_f64).unwrap_or(0.0) as f32;
            let z = args.get(2).and_then(as_f64).unwrap_or(0.0) as f32;
            Ok(Value::Vec3([x, y, z]))
        },
    );
    let _ = b.install_stateless_effect("ivec2", &[("x", "int"), ("y", "int")], "vec2", |_, _, args| {
        let x = args.first().and_then(as_f64).unwrap_or(0.0) as f32;
        let y = args.get(1).and_then(as_f64).unwrap_or(0.0) as f32;
        Ok(Value::Vec2([x, y]))
    });
}

/// Installs `core`: the pure part of the standard library (`math.*`, `print`, `println` and the other
/// modules that reach neither the clock nor the machine, so a replay gives the same bytes). A game that may use the network gets
/// `ws` too, which keeps what came for the same reason.
fn install_standard_library(vm: &mut Vm, may_connect: bool) -> Result<(), GameplayError> {
    let failed = |error| GameplayError::Script(format!("standard library: {error:?}"));
    if may_connect {
        #[cfg(feature = "network")]
        return hidl_std::install_with_links(vm).map_err(failed);
        #[cfg(not(feature = "network"))]
        return Err(GameplayError::Script("`uses: [net]` requires an engine with the feature `network`".into()));
    }
    let exports: Vec<_> = hidl_std::exports().collect();
    vm.install_core(&exports).map_err(failed)
}

/// A registered property's value as the heap holds it, by what the property is.
fn convert_prop(
    heap: &mut hidl_runtime::Heap,
    value: &Doc,
    names: &PropertyNames,
) -> Result<Value, Trap> {
    #[cfg(feature = "nanite")]
    if names.list_type == Some("list<WearEffect3D>") && let Doc::Array(effects) = value {
        return convert_wear_effects(heap, effects);
    }
    Ok(match (value, names.kind) {
        (Doc::Number(n), Some(PropertyKind::Float | PropertyKind::MaybeFloat)) => Value::F32(*n as f32),
        (Doc::Number(n), Some(PropertyKind::Int | PropertyKind::MaybeInt)) => Value::Int(n.round_ties_even() as i64),
        _ => to_vm(heap, value, names.list_type)?,
    })
}

/// The types of the fields inside the list are given by the HIDL shape.
#[cfg(feature = "nanite")]
fn convert_wear_effects(heap: &mut Heap, effects: &[Doc]) -> Result<Value, Trap> {
    let shape = schema::D3.shapes.iter().find(|shape| shape.name == "WearEffect3D").expect("the wear effect shape is registered");
    let effects = effects.iter().map(|effect| {
        let Doc::Object(fields) = crate::components3d::WearEffect3D::for_script(effect) else {
            return to_vm(heap, effect, None);
        };
        let object = heap.alloc_object()?;
        for (name, field) in fields {
            let ty = shape.members.iter().find(|member| member.name == name).map(|member| member.ty);
            let value = to_vm(heap, &field, ty)?;
            heap.set_field(object, &name, value)?;
        }
        Ok(Value::Object(object))
    }).collect::<Result<Vec<_>, _>>()?;
    heap.list_from(effects).map(Value::List)
}
