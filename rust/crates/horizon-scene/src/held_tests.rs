//! Held frames against the C# `EntityTickCaptureTests` and the removal-after-capture cases of
//! `EntityHierarchyLifecycleEdgeTests`, `EntityParentOwnershipTests`, `EntityBatchAddTests` and
//! `EntityChildReplacementTests`. Every test goes through a real `World`, and most check a held
//! frame against what the same world drew live at the moment it was held.
use super::*;
use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

type Seen = Rc<RefCell<Vec<(EntityId, ComponentId, f32)>>>;

#[derive(Clone, Default)]
struct Probe {
    log: Rc<RefCell<Vec<String>>>,
    captures: Rc<Cell<u32>>,
    seen: Seen,
}

impl Probe {
    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }
}

/// Draws `name@x`, live and from a held frame alike.
struct Mark {
    name: String,
    probe: Probe,
    token: Rc<()>,
    share: bool,
    cache: RefCell<Option<Captured>>,
}

impl Mark {
    fn new(name: &str, probe: &Probe) -> Self {
        Self {
            name: name.into(),
            probe: probe.clone(),
            token: Rc::new(()),
            share: false,
            cache: RefCell::new(None),
        }
    }
    fn token(mut self, token: &Rc<()>) -> Self {
        self.token = token.clone();
        self
    }
    fn shared(mut self) -> Self {
        self.share = true;
        self
    }
}

fn line(name: &str, x: f32) -> String {
    format!("{name}@{x}")
}

impl Component for Mark {
    fn active_changed(&mut self, _: EntityId, _: &mut Resources, active: bool) {
        self.probe
            .log
            .borrow_mut()
            .push(format!("active {} {active}", self.name));
    }
    fn removed(&mut self, _: EntityId, _: &mut Resources) {
        self.probe
            .log
            .borrow_mut()
            .push(format!("removed {}", self.name));
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        ctx.frame
            .downcast_mut::<Vec<String>>()
            .unwrap()
            .push(line(&self.name, ctx.transform.position.x));
    }
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        self.probe.captures.set(self.probe.captures.get() + 1);
        self.probe
            .seen
            .borrow_mut()
            .push((ctx.entity, ctx.component, ctx.transform.position.x));
        if self.share {
            if let Some(cached) = self.cache.borrow().clone() {
                return Some(cached);
            }
        }
        let name = self.name.clone();
        let token = self.token.clone();
        let captured = Captured::new(move |d| {
            let _keep = &token;
            d.frame
                .downcast_mut::<Vec<String>>()
                .unwrap()
                .push(line(&name, d.transform.position.x));
        });
        if self.share {
            *self.cache.borrow_mut() = Some(captured.clone());
        }
        Some(captured)
    }
}

fn live(w: &mut World, alpha: f32) -> Vec<String> {
    let mut out = Vec::new();
    w.draw_interpolated(&mut out, alpha);
    out
}

fn shown(w: &World, held: &HeldFrame, alpha: f32) -> Vec<String> {
    let mut out = Vec::new();
    held.draw(&w.resources, &mut out, alpha);
    out
}

/// One tick: the entities move one unit and the poses are captured.
fn step(w: &mut World, movers: &[EntityId]) {
    for &e in movers {
        w.entity_mut(e).unwrap().transform_mut().position.x += 1.0;
    }
    w.capture_transforms();
}

/// C# `Held_older_frame_preserves_children_components_and_poses_across_mutations`: a frame held
/// at tick two, then twelve more ticks that disable an entity and a component and add a child.
#[test]
fn an_older_frame_keeps_children_components_and_poses_across_mutations() {
    let mut w = World::new();
    let p = Probe::default();
    let root = w.spawn("root");
    let a = w.spawn_child(root, "a").unwrap();
    let b = w.spawn_child(root, "b").unwrap();
    let comp_a = w.add(a, Mark::new("compA", &p)).unwrap();
    let comp_b = w.add(b, Mark::new("compB", &p)).unwrap();
    w.initialize_all();
    step(&mut w, &[a, b]);
    step(&mut w, &[a, b]);
    let held = w.hold_frame();
    assert_eq!(held.len(), 3);
    let at_two = live(&mut w, 0.5);
    assert_eq!(at_two, ["compA@1.5", "compB@1.5"]);

    w.set_entity_enabled(b, false);
    w.set_enabled(comp_a, false);
    let c = w.spawn_child(root, "c").unwrap();
    let comp_c = w.add(c, Mark::new("compC", &p)).unwrap();
    w.initialize_all();
    let mut later = Vec::new();
    for _ in 3..=14 {
        step(&mut w, &[a, b]);
        later.push(w.hold_frame());
    }

    assert!(held.was_captured(a) && held.was_captured(b) && !held.was_captured(c));
    assert!(held.was_component_captured(comp_a) && held.was_component_captured(comp_b));
    assert!(!held.was_component_captured(comp_c));
    assert_eq!(held.transform(a, 1.0).unwrap().position.x, 2.0);
    assert_eq!(held.transform(a, 0.0).unwrap().position.x, 1.0);
    assert_eq!(held.children_of(root).collect::<Vec<_>>(), [a, b]);
    for _ in 0..3 {
        assert_eq!(shown(&w, &held, 0.5), at_two, "drawing a held frame again");
    }
    assert_eq!(shown(&w, &held, 1.0), ["compA@2", "compB@2"]);

    let latest = later.last().unwrap();
    assert!(latest.was_captured(a) && !latest.was_captured(b) && latest.was_captured(c));
    assert!(!latest.was_component_captured(comp_a));
    assert!(latest.was_component_captured(comp_c));
    assert_eq!(shown(&w, latest, 1.0), ["compC@0"]);
    assert_eq!(latest.children_of(root).collect::<Vec<_>>(), [a, c]);
    // Each of the twelve keeps its own tick.
    for (i, frame) in later.iter().enumerate() {
        let tick = 3 + i as u32;
        assert_eq!(frame.transform(a, 1.0).unwrap().position.x, tick as f32);
        assert_eq!(
            frame.transform(a, 0.0).unwrap().position.x,
            tick as f32 - 1.0
        );
    }
    assert_eq!(held.len(), 3, "the older frame was not touched");
    assert!(
        p.log().iter().all(|l| l.starts_with("active")),
        "{:?}",
        p.log()
    );
}

/// C# `Over_64_components_preserve_bitmask_across_held_frames_and_capture_removal` and the
/// removal-after-capture cases at 64, 65 and 200 components: one component is removed after the
/// first frame, the first still draws it, the second does not.
#[test]
fn removal_after_a_hold_changes_no_older_frame_at_any_component_count() {
    for n in [1usize, 63, 64, 65, 72, 128, 129, 200] {
        let mut w = World::new();
        let p = Probe::default();
        let e = w.spawn("many");
        let ids: Vec<_> = (0..n)
            .map(|i| {
                let id = w.add(e, Mark::new(&format!("c{i}"), &p)).unwrap();
                w.set_enabled(id, i % 2 == 0);
                id
            })
            .collect();
        w.initialize_all();
        w.capture_transforms();
        let on: Vec<_> = (0..n).filter(|i| i % 2 == 0).collect();
        let frame1 = w.hold_frame();
        // The last component that is on: index 64 at 65 components, 198 at 200.
        let victim = (n - 1) / 2 * 2;
        assert!(w.remove(ids[victim]));
        w.capture_transforms();
        let frame2 = w.hold_frame();

        let expected1: Vec<_> = on.iter().map(|i| line(&format!("c{i}"), 0.0)).collect();
        assert_eq!(shown(&w, &frame1, 1.0), expected1, "n {n}");
        let expected2: Vec<_> = on
            .iter()
            .filter(|&&i| i != victim)
            .map(|i| line(&format!("c{i}"), 0.0))
            .collect();
        assert_eq!(shown(&w, &frame2, 1.0), expected2, "n {n}");
        assert_eq!(frame1.component_count(), on.len());
        assert_eq!(frame2.component_count(), on.len() - 1);
        for (i, &id) in ids.iter().enumerate() {
            assert_eq!(frame1.was_component_captured(id), i % 2 == 0, "n {n} c{i}");
            assert_eq!(
                frame2.was_component_captured(id),
                i % 2 == 0 && i != victim,
                "n {n} c{i}"
            );
        }
        let removed = format!("removed c{victim}");
        assert_eq!(
            p.log().iter().filter(|l| **l == removed).count(),
            1,
            "n {n}"
        );
    }
}

/// A held frame draws exactly what the world drew live when it was held, for every alpha, over
/// a hierarchy, switches, hidden entities and a snapped pose.
#[test]
fn a_held_frame_draws_what_the_world_drew_at_that_moment() {
    let mut w = World::new();
    let p = Probe::default();
    let root = w.spawn("root");
    let a = w.spawn_child(root, "a").unwrap();
    let a1 = w.spawn_child(a, "a1").unwrap();
    let b = w.spawn_child(root, "b").unwrap();
    let other = w.spawn("other");
    w.entity_mut(a).unwrap().transform_mut().position.x = 10.0;
    w.entity_mut(a1).unwrap().transform_mut().position.x = 1.0;
    let mut ids = Vec::new();
    for (e, name) in [
        (root, "root"),
        (a, "a"),
        (a1, "a1"),
        (b, "b"),
        (other, "other"),
    ] {
        ids.push(w.add(e, Mark::new(name, &p)).unwrap());
        ids.push(w.add(e, Mark::new(&format!("{name}2"), &p)).unwrap());
    }
    w.initialize_all();
    let mut frames = Vec::new();
    let mut expected = Vec::new();
    for tick in 0..12u32 {
        match tick {
            2 => {
                w.set_enabled(ids[3], false);
            }
            4 => w.entity_mut(b).unwrap().visible = false,
            5 => {
                w.set_entity_enabled(a, false);
            }
            6 => {
                w.set_entity_enabled(a, true);
                w.set_world_position(a1, glam::Vec2::new(99.0, 0.0));
            }
            8 => w.entity_mut(b).unwrap().visible = true,
            9 => {
                w.set_enabled(ids[3], true);
            }
            _ => {}
        }
        step(&mut w, &[root, a1, other]);
        expected.push([0.0, 0.25, 0.5, 1.0].map(|alpha| live(&mut w, alpha)));
        frames.push(w.hold_frame());
    }
    // Wreck the world, then compare.
    w.destroy(a);
    w.remove(ids[0]);
    w.set_entity_enabled(other, false);
    w.entity_mut(b).unwrap().transform_mut().position.x = -500.0;
    w.capture_transforms();
    for (frame, expected) in frames.iter().zip(&expected) {
        for (alpha, expected) in [0.0, 0.25, 0.5, 1.0].iter().zip(expected) {
            assert_eq!(&shown(&w, frame, *alpha), expected, "alpha {alpha}");
        }
    }
}

/// C# `A_component_removed_after_a_capture_is_still_drawn_from_that_captured_frame` and the
/// teardown rules: `removed` once, at removal, never from a frame; the payload outlives the
/// component and is released with the last frame that holds it.
#[test]
fn a_payload_outlives_its_component_and_is_released_with_its_last_frame() {
    let token = Rc::new(());
    let mut w = World::new();
    let p = Probe::default();
    let e = w.spawn("e");
    let id = w
        .add(e, Mark::new("m", &p).token(&token))
        .expect("component added");
    w.initialize_all();
    w.capture_transforms();
    assert_eq!(Rc::strong_count(&token), 2, "test and component");
    let first = w.hold_frame();
    let second = w.hold_frame();
    assert_eq!(Rc::strong_count(&token), 4, "one payload per frame");

    assert!(w.remove(id));
    assert_eq!(p.log(), ["active m false", "removed m"]);
    assert_eq!(
        Rc::strong_count(&token),
        3,
        "the component is gone, the frames keep theirs"
    );
    assert_eq!(shown(&w, &first, 1.0), ["m@0"]);
    assert_eq!(shown(&w, &second, 1.0), ["m@0"]);
    assert!(first.was_component_captured(id) && w.component_info(id).is_none());

    drop(first);
    assert_eq!(Rc::strong_count(&token), 2);
    assert_eq!(shown(&w, &second, 1.0), ["m@0"]);
    drop(second);
    assert_eq!(Rc::strong_count(&token), 1, "released with the last frame");
    assert_eq!(
        p.log(),
        ["active m false", "removed m"],
        "no callback from a frame"
    );
}

/// A payload a component returns again is shared by the frames that hold it, and lives until the
/// last of them and the component are gone.
#[test]
fn a_shared_payload_lives_until_the_last_frame_and_component_are_gone() {
    let token = Rc::new(());
    let mut w = World::new();
    let p = Probe::default();
    let e = w.spawn("e");
    let id = w.add(e, Mark::new("m", &p).token(&token).shared()).unwrap();
    w.initialize_all();
    let frames: Vec<_> = (0..5).map(|_| w.hold_frame()).collect();
    assert_eq!(p.captures.get(), 5);
    assert_eq!(
        Rc::strong_count(&token),
        3,
        "test, component, one payload for five frames"
    );
    w.remove(id);
    assert_eq!(Rc::strong_count(&token), 2, "the payload alone");
    for frame in &frames {
        assert_eq!(shown(&w, frame, 1.0), ["m@0"]);
    }
    drop(frames);
    assert_eq!(Rc::strong_count(&token), 1);
}

/// Destroying an entity, clearing the world and dropping it release nothing a frame still holds,
/// and run `removed` exactly once however many frames exist.
#[test]
fn destroy_clear_and_drop_leave_held_frames_alone_and_call_removed_once() {
    let token = Rc::new(());
    let p = Probe::default();
    let mut w = World::new();
    let parent = w.spawn("parent");
    let child = w.spawn_child(parent, "child").unwrap();
    let lone = w.spawn("lone");
    w.add(parent, Mark::new("parent", &p).token(&token));
    w.add(child, Mark::new("child", &p).token(&token));
    w.add(lone, Mark::new("lone", &p).token(&token));
    w.initialize_all();
    w.capture_transforms();
    let frames = [w.hold_frame(), w.hold_frame()];
    assert_eq!(Rc::strong_count(&token), 1 + 3 + 6);

    assert!(w.destroy(parent));
    assert!(!w.contains(parent) && !w.contains(child));
    for frame in &frames {
        assert!(frame.was_captured(parent) && frame.was_captured(child));
        assert_eq!(frame.children_of(parent).collect::<Vec<_>>(), [child]);
        assert_eq!(shown(&w, frame, 1.0), ["parent@0", "child@0", "lone@0"]);
    }
    assert_eq!(Rc::strong_count(&token), 1 + 1 + 6);
    w.clear();
    assert_eq!(Rc::strong_count(&token), 1 + 6);
    drop(w);
    let held: Vec<_> = frames
        .iter()
        .map(|f| {
            let mut out = Vec::<String>::new();
            f.draw(&Resources::default(), &mut out, 1.0);
            out
        })
        .collect();
    assert_eq!(held[0], held[1]);
    assert_eq!(
        held[0],
        ["parent@0", "child@0", "lone@0"],
        "after the world is gone"
    );
    let log = p.log();
    for name in ["parent", "child", "lone"] {
        assert_eq!(
            log.iter()
                .filter(|l| **l == format!("removed {name}"))
                .count(),
            1,
            "{log:?}"
        );
        assert_eq!(
            log.iter()
                .filter(|l| **l == format!("active {name} false"))
                .count(),
            1,
            "{log:?}"
        );
    }
    drop(frames);
    assert_eq!(Rc::strong_count(&token), 1);
    assert_eq!(p.log().len(), log.len());
}

/// C# `A_frame_captured_before_a_move_still_draws_the_child_where_it_was`.
#[test]
fn a_frame_held_before_a_move_keeps_the_child_where_it_was() {
    let mut w = World::new();
    let p = Probe::default();
    let left = w.spawn("left");
    let right = w.spawn("right");
    w.entity_mut(left).unwrap().transform_mut().position.x = 100.0;
    w.entity_mut(right).unwrap().transform_mut().position.x = 500.0;
    let kid = w.spawn_child(left, "kid").unwrap();
    w.entity_mut(kid).unwrap().transform_mut().position.x = 1.0;
    w.add(kid, Mark::new("kid", &p));
    w.initialize_all();
    w.capture_transforms();
    let before = w.hold_frame();
    w.set_parent(kid, Some(right)).unwrap();
    w.capture_transforms();
    let after = w.hold_frame();
    assert_eq!(shown(&w, &before, 1.0), ["kid@101"]);
    assert_eq!(before.parent_of(kid), Some(Some(left)));
    assert_eq!(before.children_of(left).collect::<Vec<_>>(), [kid]);
    assert_eq!(before.children_of(right).count(), 0);
    assert_eq!(shown(&w, &after, 1.0), ["kid@501"]);
    assert_eq!(after.parent_of(kid), Some(Some(right)));
    assert_eq!(after.children_of(left).count(), 0);
    assert_eq!(after.children_of(right).collect::<Vec<_>>(), [kid]);
}

/// A component switched off, on, or re-added after a hold changes nothing the frame has, and
/// the frames in between each keep their own moment. No frame runs `active_changed`.
#[test]
fn active_state_changes_and_re_addition_are_kept_per_frame() {
    let mut w = World::new();
    let p = Probe::default();
    let e = w.spawn("e");
    let first = w.add(e, Mark::new("m", &p)).unwrap();
    w.initialize_all();
    w.capture_transforms();
    let on = w.hold_frame();
    w.set_enabled(first, false);
    let off = w.hold_frame();
    w.set_enabled(first, true);
    let on_again = w.hold_frame();
    assert!(w.remove(first));
    let second = w.add(e, Mark::new("m", &p)).unwrap();
    assert_ne!(first, second);
    w.initialize_all();
    let readded = w.hold_frame();

    let seen: Vec<_> = [&on, &off, &on_again, &readded]
        .iter()
        .map(|f| shown(&w, f, 1.0))
        .collect();
    assert_eq!(seen, [vec!["m@0"], vec![], vec!["m@0"], vec!["m@0"]]);
    assert!(on.was_component_captured(first) && !on.was_component_captured(second));
    assert!(!off.was_component_captured(first));
    assert!(on_again.was_component_captured(first));
    assert!(!readded.was_component_captured(first) && readded.was_component_captured(second));
    assert_eq!(
        p.log(),
        [
            "active m false",
            "active m true",
            "active m false",
            "removed m"
        ],
        "alternation unchanged, nothing from holding or drawing frames"
    );
    assert!(
        off.was_captured(e),
        "the entity took part without a component"
    );
    assert_eq!(off.components_of(e).count(), 0);
}

/// Hidden entities take part without components; entities that are off are not held.
#[test]
fn hidden_entities_hold_no_components_and_disabled_ones_are_not_held() {
    let mut w = World::new();
    let p = Probe::default();
    let root = w.spawn("root");
    let hidden = w.spawn_child(root, "hidden").unwrap();
    let under_hidden = w.spawn_child(hidden, "under").unwrap();
    let off = w.spawn_child(root, "off").unwrap();
    let under_off = w.spawn_child(off, "under off").unwrap();
    for (e, n) in [
        (hidden, "hidden"),
        (under_hidden, "under"),
        (off, "off"),
        (under_off, "under off"),
    ] {
        w.add(e, Mark::new(n, &p));
    }
    w.entity_mut(hidden).unwrap().visible = false;
    w.entity_mut(off).unwrap().enabled = false;
    let held = w.hold_frame();
    assert!(held.was_captured(hidden) && held.was_captured(under_hidden));
    assert_eq!(
        held.components_of(hidden).count() + held.components_of(under_hidden).count(),
        0
    );
    assert!(!held.was_captured(off) && !held.was_captured(under_off));
    assert_eq!(shown(&w, &held, 1.0), live(&mut w, 1.0));
    assert!(shown(&w, &held, 1.0).is_empty());
    assert_eq!(held.children_of(root).collect::<Vec<_>>(), [hidden]);
}

/// Subtrees hop correctly in the held pre-order, including entities that are not held.
#[test]
fn held_children_follow_the_hierarchy_as_it_stood() {
    let mut w = World::new();
    let root = w.spawn("root");
    let a = w.spawn_child(root, "a").unwrap();
    let a1 = w.spawn_child(a, "a1").unwrap();
    let a2 = w.spawn_child(a, "a2").unwrap();
    let a3 = w.spawn_child(a, "a3").unwrap();
    let a1x = w.spawn_child(a1, "a1x").unwrap();
    let b = w.spawn_child(root, "b").unwrap();
    let b1 = w.spawn_child(b, "b1").unwrap();
    let lone = w.spawn("lone");
    w.entity_mut(a2).unwrap().enabled = false;
    let held = w.hold_frame();
    assert_eq!(
        held.entities().collect::<Vec<_>>(),
        [root, a, a1, a1x, a3, b, b1, lone]
    );
    assert_eq!(held.children_of(root).collect::<Vec<_>>(), [a, b]);
    assert_eq!(held.children_of(a).collect::<Vec<_>>(), [a1, a3]);
    assert_eq!(held.children_of(a1).collect::<Vec<_>>(), [a1x]);
    assert_eq!(held.children_of(b).collect::<Vec<_>>(), [b1]);
    assert_eq!(
        held.children_of(a1x).count() + held.children_of(lone).count(),
        0
    );
    assert_eq!(held.children_of(a2).count(), 0, "not held");
    assert_eq!(held.parent_of(a1x), Some(Some(a1)));
    assert_eq!(held.parent_of(lone), Some(None));
    assert_eq!(held.parent_of(a2), None);

    w.reorder_child(b, 0);
    w.reparent_for_test(a3);
    assert_eq!(
        held.children_of(root).collect::<Vec<_>>(),
        [a, b],
        "as it stood"
    );
    assert_eq!(held.children_of(a).collect::<Vec<_>>(), [a1, a3]);
    let now = w.hold_frame();
    assert_eq!(now.children_of(root).collect::<Vec<_>>(), [b, a, a3]);
    assert_eq!(now.children_of(a).collect::<Vec<_>>(), [a1]);
    assert_eq!(now.parent_of(a3), Some(Some(root)));
}

impl World {
    /// Moves `child` under the first root, for the hierarchy test.
    fn reparent_for_test(&mut self, child: EntityId) {
        let root = self.roots()[0];
        self.set_parent(child, Some(root)).unwrap();
    }
}

/// Snaps break blending in a held pose, as in the live one; unbroken pairs blend.
#[test]
fn held_poses_blend_between_ticks_and_not_across_a_snap() {
    let mut w = World::new();
    let p = Probe::default();
    let e = w.spawn("e");
    w.add(e, Mark::new("m", &p));
    w.initialize_all();
    step(&mut w, &[e]);
    step(&mut w, &[e]);
    let smooth = w.hold_frame();
    assert!(smooth.pose_of(e).unwrap().blends());
    assert_eq!(smooth.pose_of(e).unwrap().previous().position.x, 1.0);
    assert_eq!(smooth.pose_of(e).unwrap().current().position.x, 2.0);
    assert_eq!(shown(&w, &smooth, 0.5), ["m@1.5"]);
    assert_eq!(shown(&w, &smooth, 7.0), ["m@2"], "alpha is clamped");

    w.set_world_position(e, glam::Vec2::new(50.0, 0.0));
    let snapped = w.hold_frame();
    assert!(!snapped.pose_of(e).unwrap().blends());
    assert_eq!(
        shown(&w, &snapped, 0.5),
        ["m@50"],
        "the snap shows the new place at once"
    );
    assert_eq!(shown(&w, &snapped, 0.5), live(&mut w, 0.5));
    step(&mut w, &[e]);
    step(&mut w, &[e]);
    let resumed = w.hold_frame();
    assert!(resumed.pose_of(e).unwrap().blends());
    assert_eq!(shown(&w, &resumed, 0.5), ["m@51.5"]);
    assert_eq!(
        shown(&w, &smooth, 0.5),
        ["m@1.5"],
        "the older frame is where it was"
    );
    // Holding does not advance the samples the world interpolates from.
    let live_pose = w.interpolated_transform(e, 0.5).unwrap().position.x;
    let _ = w.hold_frame();
    assert_eq!(
        w.interpolated_transform(e, 0.5).unwrap().position.x,
        live_pose
    );
}

/// Each participant is asked once per hold, in order, with its own entity, id and pose; drawing
/// a frame asks nobody and nothing that does not take part is asked.
#[test]
fn capture_is_asked_once_per_participant_and_never_by_drawing() {
    let mut w = World::new();
    let p = Probe::default();
    let root = w.spawn("root");
    let kid = w.spawn_child(root, "kid").unwrap();
    let off_entity = w.spawn("off");
    w.entity_mut(kid).unwrap().transform_mut().position.x = 3.0;
    w.entity_mut(root).unwrap().transform_mut().position.x = 10.0;
    let r = w.add(root, Mark::new("r", &p)).unwrap();
    let k = w.add(kid, Mark::new("k", &p)).unwrap();
    let off_component = w.add(kid, Mark::new("k off", &p)).unwrap();
    w.add(off_entity, Mark::new("never", &p));
    w.entity_mut(off_entity).unwrap().enabled = false;
    w.set_enabled(off_component, false);
    w.capture_transforms();
    let held = w.hold_frame();
    assert_eq!(p.captures.get(), 2);
    assert_eq!(*p.seen.borrow(), [(root, r, 10.0), (kid, k, 13.0)]);
    for _ in 0..4 {
        let _ = shown(&w, &held, 0.3);
    }
    assert_eq!(p.captures.get(), 2, "drawing asks nobody");
    let again = w.hold_frame();
    assert_eq!(p.captures.get(), 4);
    assert_eq!(shown(&w, &held, 1.0), shown(&w, &again, 1.0));
}

/// Components with nothing to keep still count as having taken part.
#[test]
fn a_component_with_no_payload_takes_part_and_draws_nothing() {
    struct Plain;
    impl Component for Plain {}
    let mut w = World::new();
    let e = w.spawn("e");
    let plain = w.add(e, Plain).unwrap();
    let held = w.hold_frame();
    assert!(held.was_component_captured(plain));
    assert_eq!(held.component_count(), 1);
    assert!(shown(&w, &held, 1.0).is_empty());
    w.set_enabled(plain, false);
    assert!(!w.hold_frame().was_component_captured(plain));
    assert!(held.was_component_captured(plain));
}

/// A component moved to another entity after a hold is on the old one in the old frame.
#[test]
fn a_moved_component_stays_with_its_old_owner_in_an_older_frame() {
    let mut w = World::new();
    let p = Probe::default();
    let from = w.spawn("from");
    let to = w.spawn("to");
    w.entity_mut(to).unwrap().transform_mut().position.x = 7.0;
    let id = w.add(from, Mark::new("m", &p)).unwrap();
    w.initialize_all();
    w.capture_transforms();
    let before = w.hold_frame();
    let moved = w.move_component(id, to).unwrap();
    w.initialize_all();
    w.capture_transforms();
    let after = w.hold_frame();
    assert_eq!(shown(&w, &before, 1.0), ["m@0"]);
    assert_eq!(shown(&w, &after, 1.0), ["m@7"]);
    assert_eq!(before.components_of(from).collect::<Vec<_>>(), [id]);
    assert_eq!(after.components_of(to).collect::<Vec<_>>(), [moved]);
    assert_eq!(after.components_of(from).count(), 0);
}

/// A panic while a component keeps its payload leaves the world whole and the frame empty, and
/// the payloads that frame held before are released.
#[test]
fn a_panic_in_capture_leaves_the_world_usable_and_the_frame_empty() {
    struct Bomb(Rc<Cell<bool>>);
    impl Component for Bomb {
        fn capture(&self, _: &CaptureContext<'_>) -> Option<Captured> {
            assert!(!self.0.get(), "capture exploded");
            None
        }
    }
    let token = Rc::new(());
    let p = Probe::default();
    let armed = Rc::new(Cell::new(false));
    let mut w = World::new();
    let e = w.spawn("e");
    let e2 = w.spawn("e2");
    w.add(e, Mark::new("m", &p).token(&token));
    let bomb = w.add(e2, Bomb(armed.clone())).unwrap();
    w.initialize_all();
    let mut held = HeldFrame::new();
    w.hold_frame_into(&mut held);
    assert_eq!(Rc::strong_count(&token), 3);
    armed.set(true);
    let result = {
        let _quiet = silent();
        catch_unwind(AssertUnwindSafe(|| w.hold_frame_into(&mut held)))
    };
    assert!(result.is_err());
    assert!(held.is_empty());
    assert_eq!(
        Rc::strong_count(&token),
        2,
        "the frame's old payload was released"
    );
    assert_eq!(live(&mut w, 1.0), ["m@0"]);
    w.remove(bomb);
    w.hold_frame_into(&mut held);
    assert_eq!(shown(&w, &held, 1.0), ["m@0"]);
    assert!(p.log().is_empty());
}

struct Quiet(Option<Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Sync + Send + 'static>>);
fn silent() -> Quiet {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    Quiet(Some(previous))
}
impl Drop for Quiet {
    fn drop(&mut self) {
        if let Some(hook) = self.0.take() {
            std::panic::set_hook(hook);
        }
    }
}

/// A host keeping a ring of frames holds into them without growing anything once warm, and each
/// hold lets go of what that slot held before.
#[test]
fn holding_into_a_warm_frame_reuses_its_buffers_and_releases_what_it_held() {
    let token = Rc::new(());
    let p = Probe::default();
    let mut w = World::new();
    let root = w.spawn("root");
    for i in 0..20 {
        let e = w.spawn_child(root, format!("e{i}")).unwrap();
        w.add(e, Mark::new(&format!("m{i}"), &p).token(&token));
    }
    w.initialize_all();
    let mut ring: Vec<HeldFrame> = (0..4).map(|_| HeldFrame::new()).collect();
    for tick in 0..16 {
        w.capture_transforms();
        w.hold_frame_into(&mut ring[tick % 4]);
    }
    let buffers: Vec<_> = ring.iter().map(HeldFrame::buffers).collect();
    for tick in 16..48 {
        w.capture_transforms();
        w.hold_frame_into(&mut ring[tick % 4]);
        assert_eq!(Rc::strong_count(&token), 1 + 20 + 4 * 20, "tick {tick}");
    }
    assert_eq!(
        ring.iter().map(HeldFrame::buffers).collect::<Vec<_>>(),
        buffers
    );
    ring[0].clear();
    assert_eq!(Rc::strong_count(&token), 1 + 20 + 3 * 20);
    assert!(ring[0].is_empty());
}

/// Held frames made while a pass is not running see the world after `initialize_all`: a
/// component added and not yet set up is set up and held, as a live draw would.
#[test]
fn a_component_waiting_to_be_set_up_is_set_up_and_held_like_a_live_draw() {
    let mut w = World::new();
    let p = Probe::default();
    let e = w.spawn("e");
    let id = w.add(e, Mark::new("m", &p)).unwrap();
    assert!(!w.component_info(id).unwrap().initialized);
    let held = w.hold_frame();
    assert!(w.component_info(id).unwrap().initialized);
    assert_eq!(shown(&w, &held, 1.0), live(&mut w, 1.0));
    assert_eq!(shown(&w, &held, 1.0), ["m@0"]);
}
