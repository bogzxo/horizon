use super::*;
#[derive(Default)]
struct Recorder(Vec<String>);
struct Note(&'static str);
impl Component for Note {
    fn initialize(&mut self, c: &mut Context<'_>) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(format!("init {}", self.0));
    }
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(self.0.into())
    }
    fn fixed_update(&mut self, c: &mut Context<'_>, _: f32) {
        c.resources
            .get_or_default::<Recorder>()
            .0
            .push(format!("physics {}", self.0))
    }
    fn removed(&mut self, _: EntityId, r: &mut Resources) {
        r.get_or_default::<Recorder>()
            .0
            .push(format!("removed {}", self.0))
    }
    fn message(&mut self, c: &mut Context<'_>, m: &dyn Any) {
        if let Some(text) = m.downcast_ref::<String>() {
            c.resources
                .get_or_default::<Recorder>()
                .0
                .push(text.clone());
        }
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        ctx.frame
            .downcast_mut::<Vec<Vec2>>()
            .unwrap()
            .push(ctx.transform.position)
    }
}
fn log(w: &World) -> &[String] {
    &w.resources.get::<Recorder>().unwrap().0
}
#[test]
fn disabled_ancestor_suppresses_descendants_but_initializes() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn_child(a, "b").unwrap();
    w.add(a, Note("root"));
    w.add(b, Note("kid"));
    w.entity_mut(a).unwrap().enabled = false;
    w.update(1.);
    assert_eq!(log(&w), ["init root", "init kid"]);
    w.entity_mut(a).unwrap().enabled = true;
    w.update(1.);
    w.fixed_update(1.);
    assert_eq!(
        &log(&w)[2..],
        ["root", "kid", "physics root", "physics kid"]
    );
    w.send(b, &"hello".to_string());
    assert_eq!(log(&w).last().unwrap(), "hello");
    w.destroy(a);
    assert_eq!(&log(&w)[7..], ["removed kid", "removed root"]);
    assert!(w.is_empty())
}
#[test]
fn old_handles_cannot_reach_recycled_slots() {
    let mut w = World::new();
    let a = w.spawn("a");
    let handle = w.add(a, Note("a")).unwrap();
    assert!(w.destroy(a));
    let b = w.spawn("b");
    assert_eq!(a.index(), b.index());
    assert_ne!(a, b);
    assert!(!w.remove(handle));
    assert!(!w.destroy(a));
    assert!(w.add(a, Note("bad")).is_none());
    let other = w.add(b, Note("b")).unwrap();
    w.update(1.);
    assert_eq!(w.component::<Note>(other).unwrap().0, "b");
    assert_eq!(w.query::<Note>().count(), 1);
    assert_eq!(log(&w), ["removed a", "init b", "b"])
}
struct RemoveOther(Option<ComponentId>);
impl Component for RemoveOther {
    fn update(&mut self, c: &mut Context<'_>, _: f32) {
        c.commands.remove(self.0.unwrap());
        c.remove_self();
        c.commands.add(c.entity, Note("new"));
    }
}
#[test]
fn queued_additions_and_removals_preserve_order() {
    let mut w = World::new();
    let a = w.spawn("a");
    let first = w.add(a, RemoveOther(None)).unwrap();
    let second = w.add(a, Note("cancelled")).unwrap();
    w.add(a, Note("third"));
    w.component_mut::<RemoveOther>(first).unwrap().0 = Some(second);
    w.update(1.);
    assert_eq!(
        log(&w),
        ["init cancelled", "init third", "removed cancelled", "third"]
    );
    w.update(1.);
    assert_eq!(&log(&w)[4..], ["init new", "third", "new"]);
}
struct AddAtInit;
impl Component for AddAtInit {
    fn initialize(&mut self, c: &mut Context<'_>) {
        c.commands.add(c.entity, Note("created"))
    }
}
#[test]
fn nested_setup_finishes_before_first_update() {
    let mut w = World::new();
    let id = w.spawn("root");
    w.add(id, AddAtInit);
    w.update(0.);
    assert_eq!(log(&w), ["init created", "created"]);
}
#[test]
fn hierarchy_composes_world_poses_and_refuses_cycles() {
    let mut w = World::new();
    let a = w.spawn("a");
    let b = w.spawn_child(a, "b").unwrap();
    let c = w.spawn_child(b, "c").unwrap();
    assert_eq!(w.set_parent(a, Some(c)), Err(HierarchyError::Cycle));
    w.entity_mut(a).unwrap().transform_mut().scale = Vec2::new(2., 3.);
    w.entity_mut(b).unwrap().transform_mut().rotation = 90.;
    w.entity_mut(c).unwrap().transform_mut().position = Vec2::X;
    w.add(c, Note("child"));
    let mut draws = Vec::<Vec2>::new();
    w.draw(&mut draws);
    assert!(draws[0].distance(Vec2::Y * 2.) < 1e-4);
    assert_eq!(draws[0], w.transform(c).unwrap().position);

    w.set_world_position(c, Vec2::splat(10.));
    assert!(w.transform(c).unwrap().position.distance(Vec2::splat(10.)) < 1e-4);
    w.set_parent(c, None).unwrap();
    w.destroy(a);
    assert!(w.contains(c));
    assert_eq!(w.roots(), &[c]);
}

#[test]
fn world_ownership_and_effective_activity_survive_reparenting() {
    struct Probe;
    impl Component for Probe {
        fn active_changed(&mut self, _: EntityId, r: &mut Resources, on: bool) {
            r.get_or_default::<Vec<bool>>().push(on);
        }
        fn removed(&mut self, _: EntityId, r: &mut Resources) {
            assert_eq!(r.get::<Vec<bool>>().unwrap().last(), Some(&false));
        }
    }
    let mut world = World::new();
    let mut other = World::new();
    let id = world.spawn("child");
    let foreign = other.spawn("parent");
    assert!(!world.destroy(foreign));
    assert_eq!(
        world.set_parent(id, Some(foreign)),
        Err(HierarchyError::MissingEntity)
    );
    let parent = world.spawn("parent");
    let component = world.add(id, Probe).unwrap();
    world.initialize_all();
    world.set_entity_enabled(parent, false);
    world.set_parent(id, Some(parent)).unwrap();
    world.set_enabled(component, false);
    world.set_entity_enabled(parent, true);
    world.set_enabled(component, true);
    world.destroy(parent);
    assert_eq!(
        world.resources.get::<Vec<bool>>().unwrap(),
        &[false, true, false]
    );
}

#[test]
fn typed_queries_keep_component_order_and_allow_disjoint_mutation() {
    struct A(i32);
    struct B(i32);
    struct C(i32);
    impl Component for A {}
    impl Component for B {}
    impl Component for C {}

    let mut world = World::new();
    let id = world.spawn("matching");
    world.add(id, A(1));
    world.add(id, A(2));
    world.add(id, B(10));
    world.add(id, B(20));
    world.add(id, C(100));
    let other = world.spawn("partial");
    world.add(other, A(3));

    let pairs: Vec<_> = world.query2::<A, B>().map(|(id, a, b)| (id, a.0, b.0)).collect();
    assert_eq!(pairs, [(id, 1, 10), (id, 1, 20), (id, 2, 10), (id, 2, 20)]);
    let triples: Vec<_> = world.query3::<A, B, C>().map(|(_, a, b, c)| a.0 + b.0 + c.0).collect();
    assert_eq!(triples, [111, 121, 112, 122]);
    world.visit_pairs_mut::<A, B>(|_, a, b| a.0 += b.0);
    assert_eq!(world.query::<A>().map(|(_, a)| a.0).collect::<Vec<_>>(), [11, 12, 3]);
}

#[test]
fn nonspatial_parent_slot_round_trips_without_disrupting_descendant_poses() {
    let mut world = World::new();
    let root = world.spawn("root");
    let group = world.spawn_child(root, "group").unwrap();
    let child = world.spawn_child(group, "child").unwrap();
    world.transform_mut(root).unwrap().position = Vec2::new(10.0, 20.0);
    world.transform_mut(child).unwrap().position = Vec2::new(3.0, 5.0);
    assert!(world.set_spatial(group, Spatial::None));
    assert_eq!(world.world_position(child), Some(Vec2::new(13.0, 25.0)));

    let codecs = SnapshotCodecs::new();
    let snapshot = world.snapshot(&codecs).unwrap();
    world.transform_mut(group).unwrap().position = Vec2::splat(100.0);
    world.restore(&snapshot, &codecs).unwrap();
    assert_eq!(world.spatial(group), Some(Spatial::None));
    assert_eq!(world.world_position(child), Some(Vec2::new(13.0, 25.0)));
    assert_eq!(world.snapshot(&codecs).unwrap(), snapshot);
}
