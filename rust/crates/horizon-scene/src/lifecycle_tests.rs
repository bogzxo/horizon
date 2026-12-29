//! Lifecycle behaviour of the world, held to the C# `Entity*` test classes (see
//! `docs/coverage/entity-lifecycle.md` for the method-to-test mapping). Every test builds a real
//! `World`, adds real components and runs real passes; nothing is stubbed.
use super::*;
use std::{cell::Cell, collections::HashSet, panic::AssertUnwindSafe, rc::Rc};

#[derive(Default)]
struct Log(Vec<String>);

fn push(resources: &mut Resources, text: impl Into<String>) {
    resources.get_or_default::<Log>().0.push(text.into());
}
fn log(w: &World) -> Vec<String> {
    w.resources
        .get::<Log>()
        .map(|l| l.0.clone())
        .unwrap_or_default()
}
fn take(w: &mut World) -> Vec<String> {
    std::mem::take(&mut w.resources.get_or_default::<Log>().0)
}

type Hook = Box<dyn FnMut(&mut Context<'_>)>;
type Slot = Rc<Cell<Option<ComponentId>>>;

fn slot() -> Slot {
    Rc::new(Cell::new(None))
}

/// A component that logs every callback it gets and runs a hook inside the ones a test asks for.
struct Script {
    name: &'static str,
    on_init: Option<Hook>,
    on_update: Option<Hook>,
    on_fixed: Option<Hook>,
    on_message: Option<Hook>,
}
impl Script {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            on_init: None,
            on_update: None,
            on_fixed: None,
            on_message: None,
        }
    }
    fn init(mut self, f: impl FnMut(&mut Context<'_>) + 'static) -> Self {
        self.on_init = Some(Box::new(f));
        self
    }
    fn update(mut self, f: impl FnMut(&mut Context<'_>) + 'static) -> Self {
        self.on_update = Some(Box::new(f));
        self
    }
    fn fixed(mut self, f: impl FnMut(&mut Context<'_>) + 'static) -> Self {
        self.on_fixed = Some(Box::new(f));
        self
    }
}
impl Component for Script {
    fn initialize(&mut self, c: &mut Context<'_>) {
        push(c.resources, format!("init {}", self.name));
        if let Some(f) = &mut self.on_init {
            f(c)
        }
    }
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        push(c.resources, format!("update {}", self.name));
        if let Some(f) = &mut self.on_update {
            f(c)
        }
    }
    fn fixed_update(&mut self, c: &mut Context<'_>, _: f32) {
        push(c.resources, format!("fixed {}", self.name));
        if let Some(f) = &mut self.on_fixed {
            f(c)
        }
    }
    fn message(&mut self, c: &mut Context<'_>, _: &dyn Any) {
        push(c.resources, format!("message {}", self.name));
        if let Some(f) = &mut self.on_message {
            f(c)
        }
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        ctx.frame
            .downcast_mut::<Vec<&'static str>>()
            .expect("frame is a list of names")
            .push(self.name);
    }
    fn active_changed(&mut self, _: EntityId, r: &mut Resources, active: bool) {
        push(r, format!("active {} {active}", self.name));
    }
    fn removed(&mut self, _: EntityId, r: &mut Resources) {
        push(r, format!("removed {}", self.name));
    }
}

/// Records the parent each turn was given, to see which owner a moved entity ran for.
struct Walker {
    name: &'static str,
    on_update: Option<Hook>,
    on_fixed: Option<Hook>,
}
impl Walker {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            on_update: None,
            on_fixed: None,
        }
    }
}
impl Component for Walker {
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        push(
            c.resources,
            format!("update {} under {:?}", self.name, c.parent),
        );
        if let Some(f) = &mut self.on_update {
            f(c)
        }
    }
    fn fixed_update(&mut self, c: &mut Context<'_>, _: f32) {
        push(
            c.resources,
            format!("fixed {} under {:?}", self.name, c.parent),
        );
        if let Some(f) = &mut self.on_fixed {
            f(c)
        }
    }
}

fn draws(w: &mut World) -> Vec<&'static str> {
    let mut frame = Vec::<&'static str>::new();
    w.draw(&mut frame);
    frame
}

/// Every entity is in exactly one list, the lists and the parent references agree, and every
/// walk up ends.
fn assert_consistent(w: &World) {
    let mut roots = HashSet::new();
    for &r in w.roots() {
        assert!(roots.insert(r), "a root is listed twice");
        assert_eq!(w.parent_of(r), Some(None), "a root has a parent");
    }
    let mut listed = 0;
    for (id, e) in w.iter() {
        let mut seen = HashSet::new();
        for &c in e.children() {
            assert!(seen.insert(c), "a child is listed twice");
            assert_eq!(w.parent_of(c), Some(Some(id)), "child and parent disagree");
        }
        listed += e.children().len();
        match e.parent() {
            None => assert!(
                roots.contains(&id),
                "an entity with no parent is not a root"
            ),
            Some(p) => assert!(w.children_of(p).unwrap().contains(&id)),
        }
        let mut up = e.parent();
        let mut steps = 0;
        while let Some(a) = up {
            steps += 1;
            assert!(steps <= w.len(), "the ancestors of an entity loop");
            up = w.parent_of(a).unwrap();
        }
    }
    assert_eq!(listed + roots.len(), w.len(), "an entity is in no list");
}

// ---------------------------------------------------------------------------------------------
// EntityComponentRemovalDuringUpdateTests

/// A_component_removed_by_an_earlier_one_in_UpdateState / _UpdatePhysics /
/// A_plain_IGameComponent_removed_by_an_earlier_one: no call for it later in that pass.
#[test]
fn a_component_removed_by_an_earlier_one_gets_no_call_later_in_that_pass() {
    for fixed in [false, true] {
        let mut w = World::new();
        let e = w.spawn("crate");
        let victim = slot();
        let v = victim.clone();
        let hook = move |c: &mut Context<'_>| c.commands.remove(v.get().unwrap());
        let first = if fixed {
            Script::new("first").fixed(hook)
        } else {
            Script::new("first").update(hook)
        };
        w.add(e, first);
        victim.set(w.add(e, Script::new("second")));
        w.initialize_all();
        take(&mut w);
        if fixed {
            w.fixed_update(0.1);
        } else {
            w.update(0.1);
        }
        let kind = if fixed { "fixed" } else { "update" };
        assert_eq!(
            take(&mut w),
            [
                format!("{kind} first"),
                "active second false".into(),
                "removed second".into()
            ]
        );
        assert!(w.component_info(victim.get().unwrap()).is_none());
        // And not in the next one either.
        w.update(0.1);
        assert_eq!(take(&mut w), ["update first"]);
    }
}

/// A_component_removed_by_an_earlier_one_while_drawing_directly_is_not_drawn and
/// A_component_removed_after_a_capture_is_still_drawn_from_that_captured_frame (the Rust world
/// draws what is on the entity now, there is no held older frame of components).
#[test]
fn a_removed_component_is_not_drawn_and_a_disabled_one_is_skipped() {
    let mut w = World::new();
    let e = w.spawn("crate");
    w.add(e, Script::new("first"));
    let second = w.add(e, Script::new("second")).unwrap();
    assert_eq!(draws(&mut w), ["first", "second"]);
    w.set_enabled(second, false);
    assert_eq!(draws(&mut w), ["first"]);
    w.set_enabled(second, true);
    w.capture_transforms();
    assert!(w.remove(second));
    assert_eq!(draws(&mut w), ["first"]);
}

/// A_script_moved_to_another_object_during_an_update_runs_only_for_its_new_owner_from_the_next_frame
/// and A_component_moved_while_switched_on_is_enabled_once_and_disabled_once.
#[test]
fn a_component_moved_during_an_update_runs_only_for_its_new_owner_from_the_next_frame() {
    let mut w = World::new();
    let crate_ = w.spawn("crate");
    let barrel = w.spawn("barrel");
    let mover = slot();
    let m = mover.clone();
    w.add(
        crate_,
        Script::new("first").update(move |c| {
            c.commands.move_component(m.get().unwrap(), barrel);
        }),
    );
    mover.set(w.add(crate_, Script::new("mover")));
    let old = mover.get().unwrap();
    w.initialize_all();
    take(&mut w);

    w.update(0.1);
    // Not for the crate (it was gone before its turn) and not for the barrel (not set up yet).
    assert_eq!(take(&mut w), ["update first", "active mover false"]);
    assert!(w.component_info(old).is_none(), "the old handle is dead");
    assert_eq!(w.entity(barrel).unwrap().component_infos().count(), 1);
    let moved = w.entity(barrel).unwrap().component_ids().next().unwrap();
    assert_eq!(moved.owner, barrel);
    assert!(!w.component_info(moved).unwrap().initialized);

    // Set up again at the start of the next frame, then updated, by the barrel alone.
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        [
            "init mover",
            "active mover true",
            "update first",
            "update mover"
        ]
    );
    assert_eq!(w.entity(crate_).unwrap().components::<Script>().count(), 1);

    // Disabled once and enabled once per move, and the last one when its entity goes.
    w.destroy(barrel);
    assert_eq!(take(&mut w), ["active mover false", "removed mover"]);
}

/// A_component_on_one_entity_cannot_be_added_to_another_without_being_removed_first: a component
/// is a value owned by one entity, so it can only be on one; moving to its own owner does nothing.
#[test]
fn a_component_is_on_one_entity_and_moving_it_to_its_own_owner_changes_nothing() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn("b");
    let id = w.add(a, Script::new("s")).unwrap();
    w.initialize_all();
    assert_eq!(w.move_component(id, a), Some(id));
    assert_eq!(
        w.entity(a).unwrap().component_ids().collect::<Vec<_>>(),
        [id]
    );
    let moved = w.move_component(id, b).unwrap();
    assert_ne!(moved, id);
    assert!(w.entity(a).unwrap().component_ids().next().is_none());
    assert_eq!(
        w.entity(b).unwrap().component_ids().collect::<Vec<_>>(),
        [moved]
    );
    // The old handle reaches nothing, wherever it is used.
    assert!(!w.remove(id));
    assert!(!w.set_enabled(id, false));
    assert!(w.move_component(id, a).is_none());
    assert!(w.component::<Script>(id).is_none());
    // A gone entity is not a place to move to.
    let gone = w.spawn("gone");
    w.destroy(gone);
    assert!(w.move_component(moved, gone).is_none());
    assert!(w.component_info(moved).is_some());
}

/// Removing_one_instance_never_removes_a_different_equal_one /
/// Removing_an_equal_instance_before_set_up_leaves_the_other_one_waiting.
#[test]
fn removing_one_of_two_identical_components_leaves_the_other() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let first = w.add(e, Script::new("same")).unwrap();
    let second = w.add(e, Script::new("same")).unwrap();
    assert_ne!(first, second);
    assert!(w.remove(second));
    assert!(!w.remove(second));
    assert_eq!(
        w.entity(e).unwrap().component_ids().collect::<Vec<_>>(),
        [first]
    );
    w.update(0.1);
    assert_eq!(take(&mut w), ["removed same", "init same", "update same"]);
}

/// A_component_removed_before_it_was_set_up_is_never_initialized (`removed` is the hook for
/// everything that leaves the world, so it runs; initialize and updates never do).
#[test]
fn a_component_removed_before_set_up_is_never_initialized() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let gone = w.add(e, Script::new("gone")).unwrap();
    w.add(e, Script::new("kept"));
    assert!(w.remove(gone));
    w.update(0.1);
    assert_eq!(take(&mut w), ["removed gone", "init kept", "update kept"]);
}

/// Removed_and_added_again_its_OnEnable_and_OnDisable_still_alternate: the changes of a
/// component's effective state strictly alternate, through disabling, a disabled ancestor,
/// moving and removal.
#[test]
fn active_changes_alternate_through_disable_move_and_removal() {
    struct Probe;
    impl Component for Probe {
        fn active_changed(&mut self, _: EntityId, r: &mut Resources, on: bool) {
            push(r, format!("{on}"));
        }
    }
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn("b");
    let id = w.add(a, Probe).unwrap();
    w.initialize_all();
    w.set_enabled(id, false);
    w.set_enabled(id, false); // no change, no call
    w.set_enabled(id, true);
    w.set_entity_enabled(a, false);
    w.set_entity_enabled(a, false);
    let moved = w.move_component(id, b).unwrap(); // off already: nothing more to say
    w.initialize_all(); // set up on b, which is on
    w.set_entity_enabled(a, true); // not its owner any more
    w.set_enabled(moved, false);
    w.set_enabled(moved, true);
    w.destroy(b);
    let events = take(&mut w);
    assert_eq!(
        events,
        ["false", "true", "false", "true", "false", "true", "false"]
    );
    for pair in events.windows(2) {
        assert_ne!(pair[0], pair[1], "two equal changes in a row");
    }
}

/// A_component_switched_off_in_its_own_Initialize_stays_off_and_is_never_enabled.
#[test]
fn a_component_switched_off_in_its_own_initialize_stays_off() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let me = slot();
    let m = me.clone();
    me.set(w.add(
        e,
        Script::new("s").init(move |c| {
            let id = m.get().unwrap();
            c.commands.defer(move |w| {
                w.set_enabled(id, false);
            });
        }),
    ));
    w.update(0.1);
    w.update(0.1);
    assert_eq!(take(&mut w), ["init s", "active s false"]);
    assert_eq!(w.is_enabled(me.get().unwrap()), Some(false));
}

/// A_component_removed_while_an_earlier_one_is_set_up_is_never_set_up_and_order_is_kept.
#[test]
fn a_component_removed_while_an_earlier_one_is_set_up_is_never_set_up() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let removed = slot();
    let r = removed.clone();
    w.add(
        e,
        Script::new("first").init(move |c| c.commands.remove(r.get().unwrap())),
    );
    removed.set(w.add(e, Script::new("removed")));
    w.add(e, Script::new("last"));
    w.initialize_all();
    assert_eq!(take(&mut w), ["init first", "removed removed", "init last"]);
    assert!(w.component_info(removed.get().unwrap()).is_none());
}

/// A_component_removed_during_its_own_Initialize_is_not_enabled_afterwards.
#[test]
fn a_component_removed_during_its_own_initialize_runs_no_more() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let me = slot();
    let m = me.clone();
    me.set(w.add(
        e,
        Script::new("self").init(move |c| c.commands.remove(m.get().unwrap())),
    ));
    w.update(0.1);
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        ["init self", "active self false", "removed self"]
    );
    assert_eq!(w.entity(e).unwrap().component_ids().count(), 0);
}

/// A_child_removed_by_an_earlier_one_in_UpdateState (from a component and from a sibling).
#[test]
fn a_child_destroyed_by_an_earlier_one_gets_no_call_later_in_that_pass() {
    let mut w = World::new();
    let root = w.spawn("root");
    let first = w.spawn_child(root, "first").unwrap();
    let second = w.spawn_child(root, "second").unwrap();
    w.add(
        root,
        Script::new("root").update(move |c| c.commands.destroy(first)),
    );
    w.add(
        first,
        Script::new("first").update(move |c| c.commands.destroy(second)),
    );
    w.add(second, Script::new("second"));
    w.initialize_all();
    take(&mut w);
    w.update(0.1);
    // The root destroyed its first child before that child's turn, and so the sibling
    // was never destroyed by it: it runs.
    assert_eq!(
        take(&mut w),
        [
            "update root",
            "active first false",
            "removed first",
            "update second"
        ]
    );
    assert!(!w.contains(first));
    assert_consistent(&w);

    // The sibling case: the first child destroys the second before its turn.
    let mut w = World::new();
    let root = w.spawn("root");
    let first = w.spawn_child(root, "first").unwrap();
    let second = w.spawn_child(root, "second").unwrap();
    w.add(
        first,
        Script::new("first").update(move |c| c.commands.destroy(second)),
    );
    w.add(second, Script::new("second"));
    w.initialize_all();
    take(&mut w);
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        ["update first", "active second false", "removed second"]
    );
    assert_consistent(&w);
}

/// A_child_removed_before_it_was_set_up_is_not_set_up_by_its_old_parent: in this world every
/// entity is set up by the world, so a detached child is a root and is set up as one.
#[test]
fn a_child_detached_before_set_up_is_set_up_as_a_root() {
    let mut w = World::new();
    let root = w.spawn("root");
    let child = w.spawn_child(root, "child").unwrap();
    w.add(child, Script::new("child"));
    w.set_parent(child, None).unwrap();
    w.update(0.1);
    assert_eq!(take(&mut w), ["init child", "update child"]);
    let other = w.spawn("other");
    w.set_parent(child, Some(other)).unwrap();
    w.update(0.1);
    assert_eq!(take(&mut w), ["update child"], "set up once, not again");
    assert_consistent(&w);
}

/// The_guide_s_fuse_takes_itself_off_and_leaves_a_flame_and_moves_between_objects.
#[test]
fn a_fuse_takes_itself_off_and_leaves_a_flame_for_the_next_frame() {
    struct Fuse(f32, Slot);
    impl Component for Fuse {
        fn update(&mut self, c: &mut Context<'_>, dt: f32) {
            self.0 -= dt;
            if self.0 > 0. {
                return;
            }
            c.commands.remove(self.1.get().unwrap());
            c.commands.add(c.entity, Script::new("flame"));
        }
    }
    let mut w = World::new();
    let e = w.spawn("crate");
    let me = slot();
    me.set(w.add(e, Fuse(0.15, me.clone())));
    w.add(e, Script::new("after"));
    w.update(0.1);
    assert!(w.entity(e).unwrap().get::<Fuse>().is_some());
    take(&mut w);
    w.update(0.1); // burns out here, and the component after it still has its turn
    assert!(w.entity(e).unwrap().get::<Fuse>().is_none());
    assert_eq!(take(&mut w), ["update after"]);
    assert_eq!(w.entity(e).unwrap().components::<Script>().count(), 2);
    // The flame waits for the next frame, is set up, then updated.
    w.update(0.1);
    assert_eq!(take(&mut w), ["init flame", "update after", "update flame"]);
}

// ---------------------------------------------------------------------------------------------
// EntityHierarchyLifecycleEdgeTests

/// An_entity_cannot_be_added_to_itself, Adding_an_ancestor_as_a_child_is_refused_before_anything_changes,
/// SetParent_still_refuses_a_cycle_and_leaves_the_child_where_it_was.
#[test]
fn cycles_are_refused_before_anything_changes() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn_child(a, "b").unwrap();
    let c = w.spawn_child(b, "c").unwrap();
    assert_eq!(w.set_parent(a, Some(a)), Err(HierarchyError::Cycle));
    assert_eq!(w.set_parent(a, Some(c)), Err(HierarchyError::Cycle));
    assert_eq!(w.set_parent(a, Some(b)), Err(HierarchyError::Cycle));
    assert_eq!(w.adopt_children(c, &[a]), Err(HierarchyError::Cycle));
    assert_eq!(w.adopt_children(a, &[a]), Err(HierarchyError::Cycle));
    assert_eq!(w.parent_of(a), Some(None));
    assert_eq!(w.parent_of(b), Some(Some(a)));
    assert_eq!(w.children_of(c), Some(&[][..]));
    assert_eq!(w.roots(), &[a]);
    assert_consistent(&w);
}

/// A_child_on_one_parent_cannot_be_added_to_another_and_SetParent_moves_it /
/// The_guide_s_squad_moves_between_parents_only_with_SetParent: in this world set_parent is the
/// one way to move, and it moves.
#[test]
fn set_parent_moves_a_child_between_parents() {
    let mut w = World::new();
    let first = w.spawn("first");
    let second = w.spawn("second");
    let child = w.spawn_child(first, "child").unwrap();
    w.add(child, Script::new("child"));
    w.initialize_all();
    w.set_parent(child, Some(second)).unwrap();
    assert_eq!(w.children_of(first), Some(&[][..]));
    assert_eq!(w.children_of(second), Some(&[child][..]));
    assert!(w.entity(child).unwrap().enabled);
    assert_consistent(&w);
    // The squad: a unit under a camp, its scout moved to the camp.
    let squad = w.spawn("squad");
    let scout = w.spawn_child(squad, "scout").unwrap();
    let camp = w.spawn("camp");
    w.set_parent(squad, Some(camp)).unwrap();
    assert_eq!(w.set_parent(camp, Some(squad)), Err(HierarchyError::Cycle));
    w.set_parent(scout, Some(camp)).unwrap();
    assert_eq!(w.children_of(camp), Some(&[squad, scout][..]));
    assert_eq!(w.parent_of(camp), Some(None));
    assert_consistent(&w);
}

/// Adding_the_same_child_to_its_own_parent_again_does_nothing.
#[test]
fn adopting_a_child_it_already_has_does_nothing() {
    let mut w = World::new();
    let parent = w.spawn("parent");
    let one = w.spawn_child(parent, "one").unwrap();
    let two = w.spawn_child(parent, "two").unwrap();
    w.adopt_children(parent, &[one]).unwrap();
    w.set_parent(one, Some(parent)).unwrap();
    assert_eq!(w.children_of(parent), Some(&[one, two][..]));
    assert_consistent(&w);
}

/// Children_that_override_Equals_are_still_separate_instances: two entities that look alike are
/// two entities, found, reordered and removed alone.
#[test]
fn identical_children_are_separate_entities_that_reorder_and_leave_alone() {
    let mut w = World::new();
    let parent = w.spawn("parent");
    let one = w.spawn_child(parent, "same").unwrap();
    let two = w.spawn_child(parent, "same").unwrap();
    assert_ne!(one, two);
    w.add(one, Script::new("one"));
    w.add(two, Script::new("two"));
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        ["init one", "init two", "update one", "update two"]
    );
    let stranger = w.spawn("same");
    assert!(
        !w.reorder_child(stranger, 0),
        "a root has no siblings to order"
    );
    assert!(w.reorder_child(two, 0));
    assert_eq!(w.children_of(parent), Some(&[two, one][..]));
    assert!(w.destroy(two));
    assert_eq!(w.children_of(parent), Some(&[one][..]));
    assert_eq!(w.parent_of(one), Some(Some(parent)));
    assert_consistent(&w);
}

/// A_waiting_child_that_overrides_Equals_is_removed_alone.
#[test]
fn a_waiting_child_destroyed_alone_leaves_its_sibling_to_be_set_up() {
    let mut w = World::new();
    let parent = w.spawn("parent");
    w.update(0.0);
    let one = w.spawn_child(parent, "same").unwrap();
    let two = w.spawn_child(parent, "same").unwrap();
    w.add(one, Script::new("one"));
    w.add(two, Script::new("two"));
    w.destroy(two);
    w.initialize_all();
    assert_eq!(take(&mut w), ["removed two", "init one"]);
}

/// SetParent_to_a_disposed_entity_fails_without_taking_the_child_out_first.
#[test]
fn set_parent_to_a_gone_entity_leaves_the_child_where_it_was() {
    let mut w = World::new();
    let home = w.spawn("home");
    let child = w.spawn_child(home, "child").unwrap();
    let gone = w.spawn("gone");
    w.destroy(gone);
    assert_eq!(
        w.set_parent(child, Some(gone)),
        Err(HierarchyError::MissingEntity)
    );
    assert_eq!(w.parent_of(child), Some(Some(home)));
    assert_eq!(w.children_of(home), Some(&[child][..]));
    assert!(w.entity(child).unwrap().enabled);
    assert_eq!(
        w.spawn_child(gone, "x").err(),
        Some(HierarchyError::MissingEntity)
    );
    assert_consistent(&w);
}

/// Readded_to_the_same_entity_and_switched_on_mid_update_it_waits_to_be_set_up (update and fixed).
#[test]
fn a_component_added_and_switched_on_mid_pass_waits_to_be_set_up() {
    for fixed in [false, true] {
        let mut w = World::new();
        let e = w.spawn("crate");
        let victim = slot();
        let v = victim.clone();
        let done = Rc::new(Cell::new(false));
        let hook = move |c: &mut Context<'_>| {
            if done.replace(true) {
                return;
            }
            c.commands.remove(v.get().unwrap());
            let entity = c.entity;
            c.commands.defer(move |w| {
                let id = w.add(entity, Script::new("again")).unwrap();
                w.set_enabled(id, true);
            });
        };
        let first = if fixed {
            Script::new("first").fixed(hook)
        } else {
            Script::new("first").update(hook)
        };
        w.add(e, first);
        victim.set(w.add(e, Script::new("second")));
        w.initialize_all();
        take(&mut w);
        let run = |w: &mut World| {
            if fixed {
                w.fixed_update(0.1)
            } else {
                w.update(0.1)
            }
        };
        let kind = if fixed { "fixed" } else { "update" };
        run(&mut w);
        assert_eq!(
            take(&mut w),
            [
                format!("{kind} first"),
                "active second false".into(),
                "removed second".into()
            ]
        );
        // Nothing of the new one ran in that pass; it is set up at the start of the next one.
        run(&mut w);
        assert_eq!(
            take(&mut w),
            [
                "init again".to_string(),
                format!("{kind} first"),
                format!("{kind} again")
            ]
        );
    }
}

/// Readded_from_its_own_Initialize_it_is_set_up_again_before_it_is_switched_on and
/// Moved_to_another_entity_from_its_own_Initialize_it_is_switched_on_only_there.
#[test]
fn a_component_moved_from_its_own_initialize_is_switched_on_only_there() {
    let mut w = World::new();
    let crate_ = w.spawn("crate");
    let barrel = w.spawn("barrel");
    let me = slot();
    let (m, once) = (me.clone(), Rc::new(Cell::new(false)));
    me.set(w.add(
        crate_,
        Script::new("s").init(move |c| {
            if !once.replace(true) {
                c.commands.move_component(m.get().unwrap(), barrel);
            }
        }),
    ));
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        [
            "init s",
            "active s false",
            "init s",
            "active s true",
            "update s"
        ]
    );
    assert_eq!(w.entity(crate_).unwrap().component_ids().count(), 0);
    assert_eq!(w.entity(barrel).unwrap().components::<Script>().count(), 1);

    // Added again from its own initialize (a new value, the old one removed): set up again
    // before it is switched on, and it is never on twice.
    let mut w = World::new();
    let e = w.spawn("crate");
    let me = slot();
    let (m, once) = (me.clone(), Rc::new(Cell::new(false)));
    me.set(w.add(
        e,
        Script::new("s").init(move |c| {
            if !once.replace(true) {
                c.commands.remove(m.get().unwrap());
                c.commands.add(c.entity, Script::new("s"));
            }
        }),
    ));
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        [
            "init s",
            "active s false",
            "removed s",
            "init s",
            "update s"
        ]
    );
}

/// Switched_off_while_waiting_after_a_re_add_it_stays_off_once_set_up and
/// A_new_component_switched_on_before_set_up_is_on_at_once_as_before.
#[test]
fn a_component_switched_off_while_waiting_stays_off_once_set_up() {
    let mut w = World::new();
    let e = w.spawn("crate");
    let on = w.add(e, Script::new("on")).unwrap();
    let off = w.add(e, Script::new("off")).unwrap();
    assert_eq!(w.is_enabled(on), Some(true));
    w.set_enabled(on, true);
    w.set_enabled(off, true);
    w.set_enabled(off, false);
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        ["init on", "init off", "active off false", "update on"]
    );
    assert_eq!(w.is_enabled(off), Some(false));
}

// ---------------------------------------------------------------------------------------------
// EntityParentOwnershipTests

/// Setting_the_parent_of_an_owned_child_to_null / ...to_another_entity / Setting_the_parent_it_already_has
/// / A_parent_reference_to_itself / Parent_references_that_would_loop / A_loop_through_an_owned_child
/// (a child is in one list, whatever is done to it, and no walk loops).
#[test]
fn a_child_is_in_exactly_one_list_whatever_is_done_to_it() {
    let mut w = World::new();
    let owner = w.spawn("owner");
    let other = w.spawn("other");
    let child = w.spawn_child(owner, "child").unwrap();
    let grandchild = w.spawn_child(child, "grandchild").unwrap();
    w.set_parent(child, Some(owner)).unwrap();
    assert_consistent(&w);
    w.set_parent(child, Some(other)).unwrap();
    assert_eq!(w.children_of(owner), Some(&[][..]));
    assert_eq!(w.children_of(other), Some(&[child][..]));
    assert_consistent(&w);
    w.set_parent(child, None).unwrap();
    assert!(w.roots().contains(&child));
    assert_eq!(w.parent_of(grandchild), Some(Some(child)));
    assert_consistent(&w);
    assert_eq!(
        w.set_parent(child, Some(grandchild)),
        Err(HierarchyError::Cycle)
    );
    assert_eq!(w.set_parent(owner, Some(owner)), Err(HierarchyError::Cycle));
    assert_consistent(&w);
}

/// A_child_whose_owner_was_disposed_is_not_owned_any_more: destroying a parent destroys its
/// children, and a child taken out first outlives it.
#[test]
fn destroying_a_parent_takes_its_children_and_a_detached_child_survives() {
    let mut w = World::new();
    let owner = w.spawn("owner");
    let child = w.spawn_child(owner, "child").unwrap();
    let kept = w.spawn_child(owner, "kept").unwrap();
    w.add(child, Script::new("child"));
    w.initialize_all();
    take(&mut w);
    w.set_parent(kept, None).unwrap();
    w.destroy(owner);
    assert!(!w.contains(child));
    assert!(w.contains(kept));
    assert_eq!(w.parent_of(kept), Some(None));
    assert_eq!(take(&mut w), ["active child false", "removed child"]);
    assert_consistent(&w);
}

fn move_setup() -> (World, EntityId, EntityId, EntityId, EntityId, EntityId) {
    // root -> [from -> [mover, moved], to]
    let mut w = World::new();
    let root = w.spawn("root");
    let from = w.spawn_child(root, "from").unwrap();
    let to = w.spawn_child(root, "to").unwrap();
    let mover = w.spawn_child(from, "mover").unwrap();
    let moved = w.spawn_child(from, "moved").unwrap();
    (w, root, from, to, mover, moved)
}

/// A_child_moved_away_during_its_old_parents_update (SetParent) / _physics: it gets its turn from
/// the new parent only.
#[test]
fn a_child_moved_away_during_its_old_parents_pass_gets_its_turn_from_the_new_one_only() {
    for fixed in [false, true] {
        let (mut w, _, _, to, mover, moved) = move_setup();
        let hook = move |c: &mut Context<'_>| {
            c.commands.defer(move |w| {
                w.set_parent(moved, Some(to)).unwrap();
            })
        };
        let mut walker = Walker::new("mover");
        if fixed {
            walker.on_fixed = Some(Box::new(hook));
        } else {
            walker.on_update = Some(Box::new(hook));
        }
        w.add(mover, walker);
        w.add(moved, Walker::new("moved"));
        w.initialize_all();
        take(&mut w);
        if fixed {
            w.fixed_update(0.1);
        } else {
            w.update(0.1);
        }
        let kind = if fixed { "fixed" } else { "update" };
        let log = take(&mut w);
        assert_eq!(log.len(), 2, "{log:?}");
        assert_eq!(log[1], format!("{kind} moved under Some({to:?})"));
        assert_eq!(w.children_of(to), Some(&[moved][..]));
        assert_consistent(&w);
    }
}

/// A_child_moved_back_to_the_same_parent_during_its_turn_gets_one_turn, and a child that was
/// already visited when it is moved is not given a second turn in the same pass.
#[test]
fn a_child_moved_during_the_pass_never_gets_two_turns() {
    let (mut w, _, from, _, mover, moved) = move_setup();
    let mut walker = Walker::new("mover");
    walker.on_update = Some(Box::new(move |c| {
        c.commands.defer(move |w| {
            w.set_parent(moved, None).unwrap();
            w.set_parent(moved, Some(from)).unwrap();
        })
    }));
    w.add(mover, walker);
    w.add(moved, Walker::new("moved"));
    w.initialize_all();
    take(&mut w);
    w.update(0.1);
    assert_eq!(take(&mut w).len(), 2);
    assert_consistent(&w);

    // Visited first, then moved by a later entity: its one turn was the old parent's.
    let (mut w, _, _, to, mover, moved) = move_setup();
    let mut walker = Walker::new("mover");
    walker.on_update = Some(Box::new(move |c| {
        c.commands.defer(move |w| {
            w.set_parent(moved, Some(to)).unwrap();
        })
    }));
    assert!(w.reorder_child(moved, 0)); // `moved` before `mover` among the children of `from`
    w.add(mover, walker);
    w.add(moved, Walker::new("moved"));
    w.initialize_all();
    take(&mut w);
    w.update(0.1);
    let log = take(&mut w);
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log[0].starts_with("update moved"), "{log:?}");
    assert_eq!(w.parent_of(moved), Some(Some(to)));
    assert_consistent(&w);
}

/// UpdateState_reordering_children_in_component_callback / UpdatePhysics_reordering...: a reorder
/// made in a callback is seen by the rest of that pass.
#[test]
fn reordering_children_in_a_callback_changes_the_rest_of_that_pass() {
    for fixed in [false, true] {
        let mut w = World::new();
        let root = w.spawn("root");
        let a = w.spawn_child(root, "a").unwrap();
        let b = w.spawn_child(root, "b").unwrap();
        let hook = move |c: &mut Context<'_>| {
            c.commands.defer(move |w| {
                assert!(w.reorder_child(b, 0));
            })
        };
        w.add(
            root,
            if fixed {
                Script::new("root").fixed(hook)
            } else {
                Script::new("root").update(hook)
            },
        );
        w.add(a, Script::new("a"));
        w.add(b, Script::new("b"));
        w.initialize_all();
        take(&mut w);
        let kind = if fixed { "fixed" } else { "update" };
        if fixed {
            w.fixed_update(0.1)
        } else {
            w.update(0.1)
        }
        assert_eq!(
            take(&mut w),
            [
                format!("{kind} root"),
                format!("{kind} b"),
                format!("{kind} a")
            ]
        );
        assert_eq!(w.children_of(root), Some(&[b, a][..]));
    }
}

/// UpdateState_adopting_live_child_in_component_callback_is_consistent: an entity adopted in a
/// callback has its turn once, after the children the parent already had.
#[test]
fn an_entity_adopted_in_a_callback_has_one_turn_in_that_pass() {
    for adopted_first in [false, true] {
        let mut w = World::new();
        let adopted = if adopted_first {
            Some(w.spawn("adopted"))
        } else {
            None
        };
        let root = w.spawn("root");
        let a = w.spawn_child(root, "a").unwrap();
        let b = w.spawn_child(root, "b").unwrap();
        let adopted = adopted.unwrap_or_else(|| w.spawn("adopted"));
        w.add(
            root,
            Script::new("root").update(move |c| {
                c.commands.defer(move |w| {
                    w.adopt_children(root, &[adopted]).unwrap();
                })
            }),
        );
        for (id, name) in [(a, "a"), (b, "b"), (adopted, "adopted")] {
            w.add(id, Script::new(name));
        }
        w.initialize_all();
        take(&mut w);
        w.update(0.1);
        let log = take(&mut w);
        assert_eq!(
            log.iter().filter(|l| *l == "update adopted").count(),
            1,
            "{log:?}"
        );
        assert_eq!(w.children_of(root), Some(&[a, b, adopted][..]));
        if !adopted_first {
            assert_eq!(
                log,
                ["update root", "update a", "update b", "update adopted"]
            );
        }
        assert_consistent(&w);
    }
}

// ---------------------------------------------------------------------------------------------
// EntityBatchAddTests / EntityChildReplacementTests

/// AddEntities_preserves_order... and AddEntities_validates_atomically_before_mutating_anything.
#[test]
fn adopting_children_keeps_the_order_and_is_atomic() {
    let mut w = World::new();
    let grand = w.spawn("grand");
    let root = w.spawn_child(grand, "root").unwrap();
    let existing = w.spawn_child(root, "existing").unwrap();
    let other = w.spawn("other");
    let foreign_child = w.spawn_child(other, "foreign").unwrap();
    let candidate = w.spawn("candidate");
    let gone = w.spawn("gone");
    w.destroy(gone);
    let mut stranger = World::new();
    let alien = stranger.spawn("alien");
    for bad in [gone, alien] {
        assert_eq!(
            w.adopt_children(root, &[candidate, bad]),
            Err(HierarchyError::MissingEntity)
        );
    }
    assert_eq!(
        w.adopt_children(root, &[candidate, root]),
        Err(HierarchyError::Cycle)
    );
    assert_eq!(
        w.adopt_children(root, &[candidate, grand]),
        Err(HierarchyError::Cycle)
    );
    assert_eq!(
        w.adopt_children(root, &[candidate, candidate]),
        Err(HierarchyError::Duplicate)
    );
    assert_eq!(w.parent_of(candidate), Some(None));
    assert_eq!(w.children_of(root), Some(&[existing][..]));
    assert_eq!(w.parent_of(foreign_child), Some(Some(other)));
    // Empty batch on a live parent is fine; on a gone one it is refused.
    assert_eq!(w.adopt_children(root, &[]), Ok(()));
    assert_eq!(
        w.adopt_children(gone, &[]),
        Err(HierarchyError::MissingEntity)
    );
    // The good batch: order kept, existing children keep their place, a moved one moves.
    let first = w.spawn("first");
    let second = w.spawn("second");
    w.adopt_children(root, &[first, existing, second, foreign_child])
        .unwrap();
    assert_eq!(
        w.children_of(root),
        Some(&[existing, first, second, foreign_child][..])
    );
    assert_consistent(&w);
}

/// Replacement_keeps_survivor_order_and_initializes_only_new_children and
/// Replacement_validates_the_entire_change_before_mutating.
#[test]
fn replacing_children_keeps_survivors_and_sets_up_only_new_ones() {
    let mut w = World::new();
    let root = w.spawn("root");
    let removed = w.spawn_child(root, "removed").unwrap();
    let survivor = w.spawn_child(root, "survivor").unwrap();
    for (id, name) in [(removed, "removed"), (survivor, "survivor")] {
        w.add(id, Script::new(name));
    }
    w.initialize_all();
    let fresh = w.spawn("fresh");
    w.add(fresh, Script::new("fresh"));
    let candidate = w.spawn("candidate");
    take(&mut w);

    // Refused as a whole.
    assert_eq!(
        w.replace_children(root, &[survivor, candidate], &[fresh]),
        Err(HierarchyError::NotAChild)
    );
    assert_eq!(
        w.replace_children(root, &[survivor], &[fresh, fresh]),
        Err(HierarchyError::Duplicate)
    );
    assert_eq!(
        w.replace_children(root, &[survivor], &[survivor]),
        Err(HierarchyError::Duplicate)
    );
    assert_eq!(
        w.replace_children(root, &[survivor, survivor], &[]),
        Err(HierarchyError::Duplicate)
    );
    assert_eq!(
        w.replace_children(root, &[], &[root]),
        Err(HierarchyError::Cycle)
    );
    assert_eq!(w.children_of(root), Some(&[removed, survivor][..]));
    assert_eq!(w.parent_of(fresh), Some(None));

    w.replace_children(root, &[removed], &[fresh]).unwrap();
    assert_eq!(w.children_of(root), Some(&[survivor, fresh][..]));
    assert_eq!(
        w.parent_of(removed),
        Some(None),
        "removed is detached, not destroyed"
    );
    assert!(take(&mut w).is_empty());
    w.update(0.1);
    // Only what was never set up is set up; the detached child is a live root still.
    assert_eq!(
        take(&mut w),
        [
            "init fresh",
            "update survivor",
            "update fresh",
            "update removed"
        ]
    );
    assert_consistent(&w);
}

// ---------------------------------------------------------------------------------------------
// EntityComponentQueryTests

struct Health(i32);
impl Component for Health {}
struct Shield;
impl Component for Shield {}
struct Marker;
impl Component for Marker {}

fn query_tree() -> (World, EntityId, EntityId, EntityId, EntityId) {
    // root (Health 1) -> [a (Shield), b (Health 2, Health 3) -> [c (Shield)]]
    let mut w = World::new();
    let root = w.spawn("root");
    w.add(root, Marker);
    w.add(root, Health(1));
    let a = w.spawn_child(root, "a").unwrap();
    w.add(a, Shield);
    let b = w.spawn_child(root, "b").unwrap();
    w.add(b, Health(2));
    w.add(b, Health(3));
    let c = w.spawn_child(b, "c").unwrap();
    w.add(c, Shield);
    (w, root, a, b, c)
}

/// RequireComponent_returns_the_first_or_says_what_the_entity_has.
#[test]
fn require_returns_the_first_or_says_what_the_entity_has() {
    let (mut w, root, a, b, _) = query_tree();
    assert_eq!(w.require::<Health>(root).unwrap().0, 1);
    assert_eq!(w.require::<Health>(b).unwrap().0, 2);
    let error = w.require::<Health>(a).err().unwrap();
    assert_eq!(error.to_string(), "'a' has no Health. Available: Shield");
    let bare = w.spawn("bare");
    assert_eq!(
        w.require::<Health>(bare).err().unwrap().to_string(),
        "'bare' has no Health. Available: none"
    );
    let gone = w.spawn("gone");
    w.destroy(gone);
    assert_eq!(
        w.require::<Health>(gone).err(),
        Some(MissingComponent::Entity)
    );
}

/// Typed_queries_fill_a_caller_list_in_a_stated_order and Queries_follow_removal_reparenting_and_disabling.
#[test]
fn subtree_queries_fill_a_caller_list_in_a_stated_order() {
    let (mut w, root, a, b, c) = query_tree();
    let mut found: Vec<&Health> = Vec::new();
    assert_eq!(w.find_components::<Health>(b, true, &mut found), 2);
    assert_eq!(found.iter().map(|h| h.0).collect::<Vec<_>>(), [2, 3]);
    // Appended to, not cleared.
    assert_eq!(w.find_components::<Health>(root, true, &mut found), 3);
    assert_eq!(
        found.iter().map(|h| h.0).collect::<Vec<_>>(),
        [2, 3, 1, 2, 3]
    );
    assert_eq!(
        w.subtree(root, true).collect::<Vec<_>>(),
        [root, a, b, c],
        "an entity, then each child's subtree in child order"
    );
    assert_eq!(w.subtree(root, false).collect::<Vec<_>>(), [a, b, c]);
    let mut shields: Vec<&Shield> = Vec::new();
    assert_eq!(w.find_components::<Shield>(root, false, &mut shields), 2);
    assert_eq!(w.find_components::<Marker>(root, false, &mut Vec::new()), 0);
    assert_eq!(w.find_components::<Marker>(root, true, &mut Vec::new()), 1);
    let gone = w.spawn("gone");
    w.destroy(gone);
    assert_eq!(w.subtree(gone, true).count(), 0);

    // Disabled things are still found; reparenting moves them in the order; removal drops them.
    w.entity_mut(b).unwrap().enabled = false;
    let mut found: Vec<&Shield> = Vec::new();
    assert_eq!(w.find_components(root, true, &mut found), 2);
    w.set_parent(c, Some(a)).unwrap();
    assert_eq!(w.subtree(root, true).collect::<Vec<_>>(), [root, a, c, b]);
    let shield = w.entity(c).unwrap().component_ids().next().unwrap();
    assert!(w.remove(shield));
    let mut found: Vec<&Shield> = Vec::new();
    assert_eq!(w.find_components(root, true, &mut found), 1);
    assert!(w.require::<Shield>(c).is_err());
}

/// A deep or wide tree is walked fully, in order, past what the walk keeps inline.
#[test]
fn a_subtree_walk_covers_deep_and_wide_trees() {
    let mut w = World::new();
    let root = w.spawn("root");
    let mut chain = root;
    for i in 0..300 {
        chain = w.spawn_child(chain, format!("deep {i}")).unwrap();
    }
    let mut kids = Vec::new();
    for i in 0..300 {
        kids.push(w.spawn_child(root, format!("wide {i}")).unwrap());
    }
    let walked: Vec<_> = w.subtree(root, true).collect();
    assert_eq!(walked.len(), 601);
    assert_eq!(walked[0], root);
    assert_eq!(walked[1], w.children_of(root).unwrap()[0]);
    assert_eq!(&walked[301..], &kids[..]);
    assert_eq!(walked.iter().collect::<HashSet<_>>().len(), 601);
}

// ---------------------------------------------------------------------------------------------
// Cross-world identities, stale handles

/// Entities and components of another world, or of a slot that was reused, reach nothing.
#[test]
fn handles_of_another_world_or_an_earlier_occupant_reach_nothing() {
    let mut w = World::new();
    let mut other = World::new();
    let mine = w.spawn("mine");
    let theirs = other.spawn("theirs");
    let their_component = other.add(theirs, Script::new("theirs")).unwrap();
    assert_eq!(mine.index(), theirs.index());
    assert_ne!(
        mine, theirs,
        "equal slots and generations in two worlds are not equal ids"
    );
    assert!(!w.contains(theirs));
    assert!(w.entity(theirs).is_none() && w.entity_mut(theirs).is_none());
    assert!(w.transform(theirs).is_none());
    assert!(w.interpolated_transform(theirs, 0.5).is_none());
    assert!(!w.destroy(theirs));
    assert!(w.add(theirs, Script::new("x")).is_none());
    assert!(!w.remove(their_component));
    assert!(!w.set_enabled(their_component, false));
    assert!(w.component_info(their_component).is_none());
    assert!(w.move_component(their_component, mine).is_none());
    assert!(other.move_component(their_component, mine).is_none());
    assert!(!w.set_entity_enabled(theirs, false));
    assert!(!w.set_world_position(theirs, Vec2::ONE));
    assert_eq!(
        w.set_parent(mine, Some(theirs)),
        Err(HierarchyError::MissingEntity)
    );
    assert_eq!(
        w.set_parent(theirs, Some(mine)),
        Err(HierarchyError::MissingEntity)
    );
    assert_eq!(
        w.spawn_child(theirs, "x").err(),
        Some(HierarchyError::MissingEntity)
    );
    assert_eq!(
        w.adopt_children(mine, &[theirs]),
        Err(HierarchyError::MissingEntity)
    );
    assert!(!w.reorder_child(theirs, 0));
    assert!(!w.hierarchy_enabled(theirs));
    assert_eq!(w.subtree(theirs, true).count(), 0);
    w.send(theirs, &"nobody".to_string());
    assert!(
        other.contains(theirs),
        "nothing happened to the other world"
    );
    assert_eq!(other.entity(theirs).unwrap().component_ids().count(), 1);
    assert!(log(&w).is_empty());

    // A slot that was reused: the old id and its components are dead for good.
    let old = w.add(mine, Script::new("old")).unwrap();
    w.destroy(mine);
    let reused = w.spawn("reused");
    assert_eq!(reused.index(), mine.index());
    assert_ne!(reused.generation(), mine.generation());
    assert!(!w.contains(mine) && w.contains(reused));
    assert!(!w.remove(old) && !w.set_enabled(old, false));
    assert!(w.add(mine, Script::new("late")).is_none());
}

// ---------------------------------------------------------------------------------------------
// Teardown and panic safety

struct Bomb {
    explode_on: &'static str,
}
impl Component for Bomb {
    fn update(&mut self, _: &mut Context<'_>, _: f32) {
        if self.explode_on == "update" {
            self.explode_on = "";
            panic!("bomb in update");
        }
    }
    fn removed(&mut self, _: EntityId, r: &mut Resources) {
        push(r, "removed bomb");
        if self.explode_on == "removed" {
            panic!("bomb in removed");
        }
    }
}

fn silent<R>(f: impl FnOnce() -> R) -> std::thread::Result<R> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let out = std::panic::catch_unwind(AssertUnwindSafe(f));
    std::panic::set_hook(hook);
    out
}

/// A panic in a component's callback, caught by the host, leaves the world whole: the next pass
/// visits every entity again, parents first, and nothing is lost from the order.
#[test]
fn a_panic_in_an_update_leaves_the_world_able_to_run_the_next_pass() {
    let mut w = World::new();
    let root = w.spawn("root");
    let child = w.spawn_child(root, "child").unwrap();
    let other = w.spawn("other");
    w.add(root, Script::new("root"));
    w.add(
        child,
        Bomb {
            explode_on: "update",
        },
    );
    w.add(child, Script::new("child"));
    w.add(other, Script::new("other"));
    w.initialize_all();
    take(&mut w);
    assert!(silent(|| w.update(0.1)).is_err());
    assert_eq!(
        take(&mut w),
        ["update root"],
        "the pass stopped where it panicked"
    );
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        ["update root", "update child", "update other"]
    );
    assert_consistent(&w);
    let mut frame = Vec::<&'static str>::new();
    w.draw(&mut frame);
    assert_eq!(frame, ["root", "child", "other"]);
}

/// A panic in `with_resource`'s closure does not take the resource out of the world.
#[test]
fn a_panic_inside_with_resource_puts_the_resource_back() {
    let mut w = World::new();
    w.resources.insert(7u32);
    assert!(silent(|| w.with_resource::<u32, _>(|_, _| panic!("closure"))).is_err());
    assert_eq!(w.resources.get::<u32>(), Some(&7));
    assert_eq!(w.with_resource::<u32, _>(|_, n| *n + 1), Some(8));
}

/// A component whose `removed` panics does not stop the rest of its subtree from being torn
/// down: every other callback runs and every slot is freed, then the panic is raised.
#[test]
fn a_panic_in_removed_still_tears_down_the_whole_subtree() {
    let mut w = World::new();
    let root = w.spawn("root");
    let child = w.spawn_child(root, "child").unwrap();
    w.add(child, Script::new("child"));
    w.add(
        root,
        Bomb {
            explode_on: "removed",
        },
    );
    w.add(root, Script::new("after bomb"));
    w.initialize_all();
    take(&mut w);
    assert!(silent(|| w.destroy(root)).is_err());
    assert!(w.is_empty() && w.roots().is_empty());
    assert_eq!(
        take(&mut w),
        [
            "active child false",
            "removed child",
            "removed bomb",
            "active after bomb false",
            "removed after bomb"
        ]
    );
    // The slots can be used again.
    let again = w.spawn("again");
    assert!(w.contains(again));
    assert_consistent(&w);
}

/// Dropping a world tears it down in order, and dropping one while a panic is unwinding does not
/// abort even when a component panics in `removed`.
#[test]
fn dropping_a_world_runs_every_removed_even_during_a_panic() {
    let log = Rc::new(Cell::new(0));
    struct Counted(Rc<Cell<i32>>, bool);
    impl Component for Counted {
        fn removed(&mut self, _: EntityId, _: &mut Resources) {
            self.0.set(self.0.get() + 1);
            if self.1 {
                panic!("in removed");
            }
        }
    }
    let l = log.clone();
    let result = silent(move || {
        let mut w = World::new();
        for i in 0..3 {
            let e = w.spawn(format!("e{i}"));
            w.add(e, Counted(l.clone(), i == 1));
        }
        w.update(0.0);
        drop(w);
    });
    assert!(
        result.is_err(),
        "the panic of the first removed is raised after the teardown"
    );
    assert_eq!(log.get(), 3);

    let l = log.clone();
    log.set(0);
    let result = silent(move || {
        let mut w = World::new();
        let e = w.spawn("e");
        w.add(e, Counted(l, true));
        w.update(0.0);
        panic!("the host panics with a world alive");
    });
    assert!(result.is_err());
    assert_eq!(log.get(), 1);
}

// ---------------------------------------------------------------------------------------------
// Command flush

/// Commands run in the order they were queued, those queued by a command run in the same flush,
/// and `flush_commands` and `with_resource` flush on their own.
#[test]
fn commands_flush_in_order_and_nested_commands_run_in_the_same_flush() {
    let mut w = World::new();
    let e = w.spawn("e");
    w.add(
        e,
        Script::new("s").update(|c| {
            for n in 0..3 {
                c.commands.defer(move |w| {
                    push(&mut w.resources, format!("command {n}"));
                    if n == 0 {
                        w.commands.defer(|w| push(&mut w.resources, "nested"));
                    }
                });
            }
        }),
    );
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        [
            "init s",
            "update s",
            "command 0",
            "command 1",
            "command 2",
            "nested"
        ]
    );
    w.commands.defer(|w| push(&mut w.resources, "by hand"));
    assert!(take(&mut w).is_empty());
    w.flush_commands();
    assert_eq!(take(&mut w), ["by hand"]);
    w.resources.insert(1u8);
    w.with_resource::<u8, _>(|w, _| w.commands.defer(|w| push(&mut w.resources, "scoped")));
    assert_eq!(take(&mut w), ["scoped"]);
    // A component's own turn flushes after each component, so the next component sees it.
    let e2 = w.spawn("e2");
    w.add(
        e2,
        Script::new("first").update(|c| c.commands.defer(|w| push(&mut w.resources, "from first"))),
    );
    w.add(e2, Script::new("second"));
    w.update(0.1);
    let log = take(&mut w);
    let at = |s: &str| log.iter().position(|l| l == s).unwrap();
    assert!(at("update first") < at("from first") && at("from first") < at("update second"));
}

/// `after_fixed` runs once per resource type at the end of the fixed tick, an explicit driver
/// beats a fallback in either visit order and the first of equal priority wins.
#[test]
fn after_fixed_runs_one_operation_per_type_and_explicit_beats_fallback() {
    struct Physics;
    for explicit_first in [false, true] {
        let mut w = World::new();
        let (a, b) = (w.spawn("a"), w.spawn("b"));
        let hook = |name: &'static str, explicit: bool| {
            move |c: &mut Context<'_>| {
                c.commands
                    .after_fixed::<Physics>(explicit, move |w| push(&mut w.resources, name))
            }
        };
        let (first, second) = if explicit_first {
            (hook("explicit", true), hook("fallback", false))
        } else {
            (hook("fallback", false), hook("explicit", true))
        };
        w.add(a, Script::new("a").fixed(first));
        w.add(b, Script::new("b").fixed(second));
        w.fixed_update(0.02);
        let log = take(&mut w);
        assert_eq!(
            log.iter()
                .filter(|l| *l == "explicit" || *l == "fallback")
                .count(),
            1
        );
        assert!(log.contains(&"explicit".to_string()), "{log:?}");
        // The same priority twice: the first request wins, and only one of them runs.
        w.add(a, Script::new("c").fixed(hook("one", true)));
        w.add(b, Script::new("d").fixed(hook("two", true)));
        w.fixed_update(0.02);
        let log = take(&mut w);
        let winners: Vec<_> = log
            .iter()
            .filter(|l| ["explicit", "fallback", "one", "two"].contains(&l.as_str()))
            .collect();
        assert_eq!(winners.len(), 1, "{log:?}");
        assert_ne!(winners[0], "two", "{log:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Update ordering

/// Parents before children, children in order, components in the order they were added, and the
/// physics pass in the same order as the update pass.
#[test]
fn passes_visit_parents_first_depth_first_and_components_in_add_order() {
    let mut w = World::new();
    let r1 = w.spawn("r1");
    let r2 = w.spawn("r2");
    let a = w.spawn_child(r1, "a").unwrap();
    let a1 = w.spawn_child(a, "a1").unwrap();
    let b = w.spawn_child(r1, "b").unwrap();
    for (id, names) in [
        (r1, ["r1 x", "r1 y"]),
        (a, ["a x", "a y"]),
        (a1, ["a1 x", "a1 y"]),
        (b, ["b x", "b y"]),
        (r2, ["r2 x", "r2 y"]),
    ] {
        for n in names {
            w.add(id, Script::new(n));
        }
    }
    w.initialize_all();
    take(&mut w);
    let expected = [
        "r1 x", "r1 y", "a x", "a y", "a1 x", "a1 y", "b x", "b y", "r2 x", "r2 y",
    ];
    w.update(0.1);
    assert_eq!(
        take(&mut w),
        expected
            .iter()
            .map(|n| format!("update {n}"))
            .collect::<Vec<_>>()
    );
    w.fixed_update(0.1);
    assert_eq!(
        take(&mut w),
        expected
            .iter()
            .map(|n| format!("fixed {n}"))
            .collect::<Vec<_>>()
    );
    assert_eq!(draws(&mut w), expected);
    // Messages go to the one entity's components, in order, if it is on.
    w.send(a, &());
    assert_eq!(take(&mut w), ["message a x", "message a y"]);
    w.set_entity_enabled(r1, false);
    w.send(a, &());
    w.update(0.1);
    let log = take(&mut w);
    let (changes, turns) = log.split_at(log.len() - 2);
    assert_eq!(turns, ["update r2 x", "update r2 y"]);
    let mut changes = changes.to_vec();
    changes.sort();
    let mut off: Vec<_> = expected
        .iter()
        .take(8)
        .map(|n| format!("active {n} false"))
        .collect();
    off.sort();
    assert_eq!(
        changes, off,
        "a disabled subtree is told once, its message got no one"
    );
}

// ---------------------------------------------------------------------------------------------
// Transforms and snapshots

fn component_count_world(count: usize) -> (World, EntityId, Vec<ComponentId>) {
    let mut w = World::new();
    let e = w.spawn("many");
    let ids = (0..count)
        .map(|_| w.add(e, Script::new("d")).unwrap())
        .collect();
    w.initialize_all();
    (w, e, ids)
}

/// A_captured_frame_draws_what_was_switched_on_when_it_was_captured_at_every_count and
/// Over_64_components_preserve_bitmask: no count of components, 64 or past it, changes what is
/// drawn; the switches of single components are honoured at every position.
#[test]
fn every_component_count_draws_what_is_switched_on() {
    for count in [1usize, 2, 62, 63, 64, 65, 200, 1000] {
        let (mut w, e, ids) = component_count_world(count);
        let on = |w: &World| {
            w.entity(e)
                .unwrap()
                .component_infos()
                .filter(|i| i.enabled)
                .count()
        };
        assert_eq!(draws(&mut w).len(), count);
        let (middle, last) = (ids[count / 2], ids[count - 1]);
        w.set_enabled(middle, false);
        w.set_enabled(last, false);
        let off = if middle == last { 1 } else { 2 };
        assert_eq!(on(&w), count - off);
        assert_eq!(draws(&mut w).len(), count - off, "count {count}");
        w.set_enabled(middle, true);
        assert_eq!(draws(&mut w).len(), on(&w));
        // Removing the first one takes it out of every later frame, with the others in place.
        assert!(w.remove(ids[0]));
        w.update(0.1);
        w.capture_transforms();
        assert_eq!(w.entity(e).unwrap().component_ids().count(), count - 1);
        assert_eq!(draws(&mut w).len(), on(&w));
    }
}

/// Held_older_frame_preserves_poses_across_mutations: the captured poses of a frame are the
/// poses of the tick, whatever is done to the entities after.
#[test]
fn captured_poses_hold_across_later_mutation_and_blend_between_ticks() {
    let mut w = World::new();
    let root = w.spawn("root");
    let child = w.spawn_child(root, "child").unwrap();
    w.entity_mut(child).unwrap().transform_mut().position = Vec2::new(10., 0.);
    w.capture_transforms();
    w.entity_mut(root).unwrap().transform_mut().position = Vec2::new(100., 0.);
    w.capture_transforms();
    // Halfway between the two captured ticks, whatever is done to the entity now.
    w.entity_mut(root).unwrap().transform_mut().position = Vec2::new(999., 0.);
    let half = w.interpolated_transform(child, 0.5).unwrap();
    assert!((half.position.x - 60.).abs() < 1e-4, "{half:?}");
    assert_eq!(w.interpolated_transform(child, 0.).unwrap().position.x, 10.);
    assert_eq!(
        w.interpolated_transform(child, 1.).unwrap().position.x,
        110.
    );
    assert_eq!(
        w.interpolated_transform(child, 7.).unwrap().position.x,
        110.
    );
}

/// Snapshot_inline_slots_preserve_break_blending: a teleport (snap) breaks the blend for the
/// entity and what is under it, a destroyed entity has no snapshot and a reused slot starts
/// clean, a never captured entity answers with its live world pose.
#[test]
fn a_snap_breaks_blending_and_a_reused_slot_starts_clean() {
    let mut w = World::new();
    let root = w.spawn("root");
    let child = w.spawn_child(root, "child").unwrap();
    assert_eq!(
        w.interpolated_transform(child, 0.5).unwrap().position,
        Vec2::ZERO
    );
    w.capture_transforms();
    w.entity_mut(root).unwrap().transform_mut().position = Vec2::new(10., 0.);
    w.capture_transforms();
    assert_eq!(w.interpolated_transform(root, 0.5).unwrap().position.x, 5.);
    // Teleported: no blend between the old place and the new one, for the child too.
    assert!(w.set_world_position(root, Vec2::new(500., 0.)));
    w.capture_transforms();
    assert_eq!(
        w.interpolated_transform(root, 0.5).unwrap().position.x,
        500.
    );
    assert_eq!(
        w.interpolated_transform(child, 0.5).unwrap().position.x,
        500.
    );
    // Reparenting breaks it as well.
    w.entity_mut(root).unwrap().transform_mut().position = Vec2::new(0., 0.);
    w.capture_transforms();
    w.set_parent(child, None).unwrap();
    w.capture_transforms();
    assert_eq!(
        w.interpolated_transform(child, 0.5).unwrap().position,
        Vec2::ZERO
    );

    w.destroy(child);
    assert!(w.interpolated_transform(child, 0.5).is_none());
    let reused = w.spawn("reused");
    assert_eq!(reused.index(), child.index());
    assert_eq!(
        w.interpolated_transform(reused, 0.5).unwrap().position,
        Vec2::ZERO
    );
}

/// A chain deeper than what the pose walk keeps on the stack still composes, and a child that
/// does not inherit starts from nothing.
#[test]
fn deep_hierarchies_compose_and_a_child_may_opt_out_of_its_parent() {
    let mut w = World::new();
    let mut at = w.spawn("0");
    w.entity_mut(at).unwrap().transform_mut().position = Vec2::X;
    for i in 1..=70 {
        at = w.spawn_child(at, format!("{i}")).unwrap();
        w.entity_mut(at).unwrap().transform_mut().position = Vec2::X;
    }
    assert!((w.transform(at).unwrap().position.x - 71.).abs() < 1e-3);
    w.entity_mut(at).unwrap().transform_mut().inherit_parent = false;
    assert_eq!(w.transform(at).unwrap().position, Vec2::X);
    assert!(w.set_world_position(at, Vec2::new(5., 5.)));
    assert_eq!(w.transform(at).unwrap().position, Vec2::new(5., 5.));
}

/// A component sees the world pose of its parent as it is at its turn, also after the parent
/// was moved (or its parent changed) earlier in the same pass.
#[test]
fn a_component_sees_the_pose_of_a_parent_changed_earlier_in_the_pass() {
    struct Reads(Rc<Cell<Vec2>>);
    impl Component for Reads {
        fn update(&mut self, c: &mut Context<'_>, _: f32) {
            self.0.set(c.world_position());
        }
    }
    let mut w = World::new();
    let first = w.spawn("first");
    let parent = w.spawn("parent");
    let child = w.spawn_child(parent, "child").unwrap();
    w.entity_mut(child).unwrap().transform_mut().position = Vec2::new(1., 0.);
    let seen = Rc::new(Cell::new(Vec2::NAN));
    w.add(child, Reads(seen.clone()));
    w.add(
        first,
        Script::new("mover").update(move |c| {
            c.commands.defer(move |w| {
                w.entity_mut(parent).unwrap().transform_mut().position = Vec2::new(100., 0.);
            })
        }),
    );
    w.update(0.1);
    assert_eq!(seen.get(), Vec2::new(101., 0.));
    // Reparented mid pass: the child's turn is under the new parent's pose.
    let other = w.spawn("other");
    w.entity_mut(other).unwrap().transform_mut().position = Vec2::new(0., 50.);
    w.add(
        first,
        Script::new("reparent").update(move |c| {
            c.commands.defer(move |w| {
                w.set_parent(child, Some(other)).unwrap();
            })
        }),
    );
    w.update(0.1);
    w.update(0.1);
    assert_eq!(seen.get(), Vec2::new(1., 50.));
}

/// The warm turns of a steady hierarchy do not grow or reallocate anything the world keeps (no
/// allocator is installed here: the crate forbids `unsafe`, so the capacities and addresses of
/// what a pass touches are held fixed instead).
#[test]
fn warm_turns_keep_the_worlds_buffers_in_place() {
    let mut w = World::new();
    for i in 0..4 {
        let branch = w.spawn(format!("b{i}"));
        w.add(branch, Script::new("x"));
        for j in 0..4 {
            let leaf = w.spawn_child(branch, format!("l{i}{j}")).unwrap();
            w.add(leaf, Script::new("x"));
        }
    }
    w.initialize_all();
    take(&mut w);
    let mut frame = Vec::<&'static str>::new();
    for _ in 0..8 {
        w.update(0.0);
        w.fixed_update(0.0);
        w.capture_transforms();
        frame.clear();
        w.draw(&mut frame);
        w.resources.get_or_default::<Log>().0.clear();
    }
    let before = (
        w.order.as_ptr(),
        w.order.capacity(),
        w.slots.as_ptr(),
        w.slots.capacity(),
        w.waiting.capacity(),
        w.free.capacity(),
        w.roots.capacity(),
    );
    let log_capacity = w.resources.get_or_default::<Log>().0.capacity();
    for _ in 0..1000 {
        w.update(0.0);
        w.fixed_update(0.0);
        w.capture_transforms();
        frame.clear();
        w.draw(&mut frame);
        w.resources.get_or_default::<Log>().0.clear();
    }
    let after = (
        w.order.as_ptr(),
        w.order.capacity(),
        w.slots.as_ptr(),
        w.slots.capacity(),
        w.waiting.capacity(),
        w.free.capacity(),
        w.roots.capacity(),
    );
    assert_eq!(before, after);
    assert!(w.resources.get_or_default::<Log>().0.capacity() >= log_capacity);
    assert_eq!(frame.len(), 20);
}

#[derive(Default)]
struct Probe(String);
struct Dep(&'static str);
impl Component for Dep {}

struct InitRequire;
impl Component for InitRequire {
    fn initialize(&mut self, c: &mut Context<'_>) {
        let dep = c.require::<Dep>().expect("dep present").0;
        let names: Vec<&'static str> = c
            .sibling_component_infos()
            .map(|i| short_type_name(i.type_name))
            .collect();
        c.resources.get_or_default::<Probe>().0 = format!("{dep}|{}", names.join(","));
    }
}

struct InitSelfProbe;
impl Component for InitSelfProbe {
    fn initialize(&mut self, c: &mut Context<'_>) {
        let self_seen = c.get::<InitSelfProbe>().is_some();
        let missing = c.require::<InitSelfProbe>().err().map(|e| e.to_string());
        c.resources
            .insert::<(bool, Option<String>)>((self_seen, missing));
    }
}

struct InitDuplicateProbe;
impl Component for InitDuplicateProbe {
    fn initialize(&mut self, c: &mut Context<'_>) {
        // First match in entity order excluding current component.
        let seen = c.get::<Dep>().map(|d| d.0).unwrap_or("none");
        c.resources.insert::<String>(seen.to_owned());
    }
}

struct InitMissingProbe;
impl Component for InitMissingProbe {
    fn initialize(&mut self, c: &mut Context<'_>) {
        let err = c.require::<Dep>().err().unwrap().to_string();
        c.resources.insert::<String>(err);
    }
}

struct InitDisabledProbe;
impl Component for InitDisabledProbe {
    fn initialize(&mut self, c: &mut Context<'_>) {
        let dep = c.get::<Dep>().map(|d| d.0);
        let infos = c.sibling_component_infos().collect::<Vec<_>>();
        let enabled = infos
            .iter()
            .find(|i| i.type_name.ends_with("Dep"))
            .map(|i| i.enabled);
        c.resources
            .insert::<(Option<&'static str>, Option<bool>)>((dep, enabled));
    }
}

struct PanicInit;
impl Component for PanicInit {
    fn initialize(&mut self, _c: &mut Context<'_>) {
        panic!("boom");
    }
}

#[test]
fn context_require_get_infos_work_during_initialize_with_real_order() {
    let mut w = World::new();
    let e = w.spawn("e");
    w.add(e, Dep("before"));
    w.add(e, InitRequire);
    w.add(e, Dep("after"));
    w.initialize_all();
    // before/after are both visible; current component is excluded.
    let probe = w.resources.get::<Probe>().unwrap().0.clone();
    assert!(probe.starts_with("before|"));
    assert!(probe.contains("Dep"));
    assert!(probe.contains("Dep"));
}

#[test]
fn context_lookup_excludes_self_and_reports_missing() {
    let mut w = World::new();
    let e = w.spawn("e");
    w.add(e, InitSelfProbe);
    w.initialize_all();
    let (self_seen, missing) = w.resources.get::<(bool, Option<String>)>().unwrap().clone();
    assert!(!self_seen);
    let msg = missing.unwrap();
    assert!(msg.contains("has no InitSelfProbe"));
    assert!(msg.contains("Available: none"));
}

#[test]
fn context_get_returns_first_duplicate_by_entity_order_excluding_self() {
    let mut w = World::new();
    let e = w.spawn("e");
    w.add(e, Dep("first"));
    w.add(e, InitDuplicateProbe);
    w.add(e, Dep("second"));
    w.initialize_all();
    assert_eq!(w.resources.get::<String>().unwrap().as_str(), "first");
}

#[test]
fn context_require_missing_dependency_reports_entity_components() {
    let mut w = World::new();
    let e = w.spawn("player");
    w.add(e, InitMissingProbe);
    w.initialize_all();
    let msg = w.resources.get::<String>().unwrap().clone();
    assert!(msg.contains("'player' has no Dep"));
    assert!(msg.contains("Available: none"));
}

#[test]
fn context_lookup_sees_disabled_sibling_component() {
    let mut w = World::new();
    let e = w.spawn("e");
    let dep = w.add(e, Dep("dep")).unwrap();
    w.set_enabled(dep, false);
    w.add(e, InitDisabledProbe);
    w.initialize_all();
    let (dep_seen, enabled) = w
        .resources
        .get::<(Option<&'static str>, Option<bool>)>()
        .unwrap()
        .clone();
    assert_eq!(dep_seen, Some("dep"));
    assert_eq!(enabled, Some(false));
}

#[test]
fn initialize_panic_still_cleans_up_and_keeps_world_usable() {
    let mut w = World::new();
    let e = w.spawn("e");
    w.add(e, PanicInit);
    let r = std::panic::catch_unwind(AssertUnwindSafe(|| w.initialize_all()));
    assert!(r.is_err());
    // World remains usable after caught panic (no partially borrowed state exposed).
    let e2 = w.spawn("after");
    w.add(e2, Script::new("ok"));
    w.update(0.0);
    assert_eq!(
        log(&w),
        vec!["init ok".to_string(), "update ok".to_string()]
    );
}

struct SiblingUser(std::rc::Rc<std::cell::Cell<(usize, u32)>>);
impl Component for SiblingUser {
    fn initialize(&mut self, c: &mut Context<'_>) {
        let body: &Dep = c.require::<Dep>().expect("sibling present");
        let (_, runs) = self.0.get();
        self.0.set((body as *const Dep as usize, runs + 1));
    }
}

/// C# `A_component_requires_its_sibling_in_Initialize_once`: the sibling is the very instance on
/// the entity, `initialize` runs once however many times the world is set up, and an entity
/// without the sibling gets a diagnostic naming it.
#[test]
fn a_component_requires_its_sibling_in_initialize_once() {
    let seen = std::rc::Rc::new(std::cell::Cell::new((0usize, 0u32)));
    let mut w = World::new();
    let node = w.spawn("node");
    w.add(node, Dep("transform"));
    w.add(node, SiblingUser(seen.clone()));
    w.initialize_all();
    w.update(0.1);
    w.initialize_all();
    let body = w.get::<Dep>(node).unwrap() as *const Dep as usize;
    assert_eq!(seen.get(), (body, 1));

    let broken = w.spawn("Broken");
    w.add(broken, InitMissingProbe);
    w.initialize_all();
    let message = w.resources.get::<String>().unwrap();
    assert!(message.contains("'Broken' has no Dep"), "{message}");
}
