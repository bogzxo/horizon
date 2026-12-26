//! Tests for deterministic, atomic same-world `World::snapshot` / `World::restore`.
use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use glam::Vec2;
use horizon_core::Origin;
use horizon_scene::{
    Component, Context, EntityId, MAX_TAG_BYTES, Resources, SnapshotCodecs, SnapshotError,
    Transform2D, World, WorldSnapshot,
};

#[derive(Default)]
struct Log(Rc<RefCell<Vec<String>>>);

impl Log {
    fn push(&self, entry: impl Into<String>) {
        self.0.borrow_mut().push(entry.into());
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Mover {
    label: String,
    vel: Vec2,
    ticks: u32,
}

impl Component for Mover {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        if let Some(log) = ctx.resources.get::<Log>() {
            log.push(format!("init:{}", self.label));
        }
    }
    fn active_changed(&mut self, _owner: EntityId, resources: &mut Resources, active: bool) {
        if let Some(log) = resources.get::<Log>() {
            log.push(format!("active:{}:{active}", self.label));
        }
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.ticks += 1;
        ctx.transform.position += self.vel * dt;
        if let Some(log) = ctx.resources.get::<Log>() {
            log.push(format!("fixed:{}:{}", self.label, self.ticks));
        }
    }
    fn removed(&mut self, _owner: EntityId, resources: &mut Resources) {
        if let Some(log) = resources.get::<Log>() {
            log.push(format!("removed:{}", self.label));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct CounterRes(u32);

#[derive(Clone, Debug, PartialEq)]
struct NoteRes(String);

struct UnknownComp;
impl Component for UnknownComp {}

struct UnknownRes;

fn encode_mover(m: &Mover) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.extend_from_slice(&(m.label.len() as u32).to_le_bytes());
    out.extend_from_slice(m.label.as_bytes());
    out.extend_from_slice(&m.vel.x.to_bits().to_le_bytes());
    out.extend_from_slice(&m.vel.y.to_bits().to_le_bytes());
    out.extend_from_slice(&m.ticks.to_le_bytes());
    Ok(out)
}

fn decode_mover(bytes: &[u8]) -> Result<Mover, String> {
    if bytes.len() < 16 {
        return Err("truncated mover".into());
    }
    let len = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    if bytes.len() != 4 + len + 12 {
        return Err("bad mover length".into());
    }
    let label = std::str::from_utf8(&bytes[4..4 + len])
        .map_err(|_| "bad utf8")?
        .to_owned();
    let base = 4 + len;
    let vx = f32::from_bits(u32::from_le_bytes(bytes[base..base + 4].try_into().unwrap()));
    let vy = f32::from_bits(u32::from_le_bytes(bytes[base + 4..base + 8].try_into().unwrap()));
    let ticks = u32::from_le_bytes(bytes[base + 8..base + 12].try_into().unwrap());
    Ok(Mover {
        label,
        vel: Vec2::new(vx, vy),
        ticks,
    })
}

fn base_codecs(log: &Rc<RefCell<Vec<String>>>) -> SnapshotCodecs {
    let log_enc = Rc::clone(log);
    let log_dec = Rc::clone(log);
    let mut codecs = SnapshotCodecs::new();
    codecs
        .component::<Mover>("test.mover", encode_mover, decode_mover)
        .unwrap()
        .resource::<CounterRes>(
            "test.counter",
            |c| Ok(c.0.to_le_bytes().to_vec()),
            |b| {
                let arr: [u8; 4] = b.try_into().map_err(|_| "bad counter bytes".to_owned())?;
                Ok(CounterRes(u32::from_le_bytes(arr)))
            },
        )
        .unwrap()
        .resource::<NoteRes>(
            "test.note",
            |n| Ok(n.0.as_bytes().to_vec()),
            |b| {
                Ok(NoteRes(
                    std::str::from_utf8(b)
                        .map_err(|_| "bad note utf8".to_owned())?
                        .to_owned(),
                ))
            },
        )
        .unwrap()
        .resource::<Log>(
            "test.log",
            move |_| {
                let _ = &log_enc;
                Ok(Vec::new())
            },
            move |_| Ok(Log(Rc::clone(&log_dec))),
        )
        .unwrap();
    codecs
}

fn build_world(log: &Rc<RefCell<Vec<String>>>) -> (World, EntityId, EntityId, EntityId) {
    let mut w = World::new();
    w.resources.insert(Log(Rc::clone(log)));
    w.resources.insert(NoteRes("hello".into()));
    w.resources.insert(CounterRes(7));
    let root = w.spawn("root");
    w.entity_mut(root).unwrap().tags = vec!["world".into(), "night".into()];
    *w.entity_mut(root).unwrap().transform_mut() = Transform2D {
        position: Vec2::new(10.0, 20.0),
        rotation: 15.0,
        scale: Vec2::new(2.0, 1.5),
        size: Vec2::new(32.0, 16.0),
        origin: Origin::BottomLeft,
        z_offset: 0.5,
        inherit_parent: false,
        epoch: 3,
    };
    let victim = w.spawn_child(root, "victim").unwrap();
    let child_a = w.spawn_child(root, "a").unwrap();
    let child_b = w.spawn_child(root, "b").unwrap();
    let ca = w
        .add(
            child_a,
            Mover {
                label: "a".into(),
                vel: Vec2::new(4.0, -2.0),
                ticks: 0,
            },
        )
        .unwrap();
    w.add(
        child_b,
        Mover {
            label: "b".into(),
            vel: Vec2::new(-1.0, 3.0),
            ticks: 0,
        },
    )
    .unwrap();
    w.destroy(victim); // leaves a free slot with bumped generation
    w.initialize_all();
    w.set_enabled(ca, true);
    w.entity_mut(child_b).unwrap().visible = false;
    w.fixed_update(0.25);
    w.capture_transforms();
    w.fixed_update(0.25);
    w.capture_transforms();
    (w, root, child_a, child_b)
}

#[test]
fn same_world_snapshot_is_deterministic_and_matches_straight_execution() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let (mut w, root, child_a, child_b) = build_world(&log);

    let snap1 = w.snapshot(&codecs).unwrap();
    let snap2 = w.snapshot(&codecs).unwrap();
    assert_eq!(snap1.as_bytes(), snap2.as_bytes());
    let roundtrip = WorldSnapshot::from_bytes(snap1.as_bytes().to_vec()).unwrap();
    assert_eq!(snap1, roundtrip);
    let saved_interp = w.interpolated_transform(child_a, 0.5);

    // Record straight-line execution from the checkpoint on the SAME world.
    log.borrow_mut().clear();
    let straight_new = w.spawn("reused");
    let straight_comp = w
        .add(
            straight_new,
            Mover {
                label: "new".into(),
                vel: Vec2::new(2.0, 2.0),
                ticks: 0,
            },
        )
        .unwrap();
    w.fixed_update(0.5);
    w.capture_transforms();
    let straight_log = Log(Rc::clone(&log)).take();
    let straight_pos_a = w.interpolated_transform(child_a, 0.25);
    let straight_after = w.snapshot(&codecs).unwrap();

    // Diverge further, then restore back to the checkpoint on the SAME world.
    w.resources.insert(CounterRes(999));
    w.entity_mut(child_b).unwrap().visible = true;
    w.destroy(child_b);
    log.borrow_mut().clear();

    w.restore(&roundtrip, &codecs).unwrap();
    assert!(
        log.borrow().is_empty(),
        "restore must not run init/active_changed/removed callbacks: {:?}",
        log.borrow()
    );
    assert_eq!(w.roots(), &[root]);
    assert_eq!(w.children_of(root).unwrap(), &[child_a, child_b]);
    assert_eq!(w.entity(root).unwrap().tags, ["world", "night"]);
    assert!(!w.entity(child_b).unwrap().visible);
    assert_eq!(w.interpolated_transform(child_a, 0.5), saved_interp);
    assert_eq!(w.resources.get::<CounterRes>(), Some(&CounterRes(7)));
    assert_eq!(w.resources.get::<NoteRes>(), Some(&NoteRes("hello".into())));

    // Future allocations (free-slot reuse + generation + ComponentId sequence) and ticks match.
    let restored_new = w.spawn("reused");
    let restored_comp = w
        .add(
            restored_new,
            Mover {
                label: "new".into(),
                vel: Vec2::new(2.0, 2.0),
                ticks: 0,
            },
        )
        .unwrap();
    assert_eq!(restored_new, straight_new);
    assert_eq!(restored_comp, straight_comp);

    w.fixed_update(0.5);
    w.capture_transforms();
    let restored_log = Log(Rc::clone(&log)).take();
    assert_eq!(restored_log, straight_log);
    assert_eq!(w.interpolated_transform(child_a, 0.25), straight_pos_a);
    assert_eq!(w.snapshot(&codecs).unwrap().as_bytes(), straight_after.as_bytes());
}

#[test]
fn two_live_worlds_reject_cross_world_restore_without_aliasing() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let (mut w1, root1, child_a1, _) = build_world(&log);
    let (mut w2, root2, child_a2, _) = build_world(&log);
    w2.resources.insert(CounterRes(55));
    w2.entity_mut(root2).unwrap().name = "world_two".into();

    let snap1 = w1.snapshot(&codecs).unwrap();
    log.borrow_mut().clear();

    // Cross-world restore is rejected early with WorldMismatch and leaves w2 untouched.
    let err = w2.restore(&snap1, &codecs).unwrap_err();
    assert!(matches!(err, SnapshotError::WorldMismatch { .. }), "{err:?}");
    assert!(log.borrow().is_empty());
    assert_eq!(w2.entity(root2).unwrap().name, "world_two");
    assert_eq!(w2.resources.get::<CounterRes>(), Some(&CounterRes(55)));
    assert!(!w2.contains(root1));
    assert!(!w1.contains(root2));

    // Both live worlds continue ticking independently with no identity aliasing.
    w1.fixed_update(0.25);
    w2.fixed_update(0.5);
    assert_ne!(
        w1.world_position(child_a1).unwrap(),
        w2.world_position(child_a2).unwrap()
    );
    // Same-world restore on w1 still works after the rejected cross-world call on w2.
    w1.restore(&snap1, &codecs).unwrap();
    assert_eq!(w1.resources.get::<CounterRes>(), Some(&CounterRes(7)));
}

#[test]
fn stale_waiting_entries_and_uninitialized_components_roundtrip_same_world() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let mut w = World::new();
    let e = w.spawn("e");
    let stale = w
        .add(
            e,
            Mover {
                label: "stale".into(),
                vel: Vec2::ZERO,
                ticks: 0,
            },
        )
        .unwrap();
    let waiting = w
        .add(
            e,
            Mover {
                label: "waiting".into(),
                vel: Vec2::ZERO,
                ticks: 0,
            },
        )
        .unwrap();
    w.remove(stale); // leaves stale id in `waiting`
    let snap = w.snapshot(&codecs).unwrap();

    // Advance so `waiting` initializes, then restore back to uninitialized state on same world.
    w.resources.insert(Log(Rc::clone(&log)));
    log.borrow_mut().clear();
    w.initialize_all();
    assert_eq!(w.component_info(waiting).unwrap().initialized, true);
    assert_eq!(log.borrow().as_slice(), &["init:waiting"]);

    w.restore(&snap, &codecs).unwrap();
    assert_eq!(w.component_info(waiting).unwrap().initialized, false);
    w.resources.insert(Log(Rc::clone(&log)));
    log.borrow_mut().clear();
    w.initialize_all();
    assert_eq!(log.borrow().as_slice(), &["init:waiting"]);
    assert_eq!(w.component_info(waiting).unwrap().initialized, true);
}

#[test]
fn rejects_active_pass_deferred_callbacks_and_recovers_after_panic() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);

    // Unknown component & resource.
    let mut w = World::new();
    let e = w.spawn("u");
    w.add(e, UnknownComp);
    assert!(matches!(
        w.snapshot(&codecs),
        Err(SnapshotError::UnknownComponent { .. })
    ));
    let mut w = World::new();
    w.resources.insert(UnknownRes);
    assert!(matches!(
        w.snapshot(&codecs),
        Err(SnapshotError::UnknownResource { .. })
    ));

    // One the host shares with the world is left out, and still there after a restore.
    let mut shared = base_codecs(&log);
    shared.host_resource::<UnknownRes>();
    let without = World::new().snapshot(&shared).unwrap().as_bytes().len();
    let snapshot = w.snapshot(&shared).unwrap();
    assert_eq!(snapshot.as_bytes().len(), without);
    w.restore(&snapshot, &shared).unwrap();
    assert!(w.resources.contains::<UnknownRes>());

    // Pending `after_fixed` command.
    let mut w = World::new();
    w.resources.insert(CounterRes(1));
    struct EnqueueAfterFixed;
    impl Component for EnqueueAfterFixed {
        fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
            ctx.commands.after_fixed::<CounterRes>(true, |world| {
                world.resources.insert(CounterRes(2));
            });
        }
    }
    let e = w.spawn("p");
    let cid = w.add(e, EnqueueAfterFixed).unwrap();
    w.update(0.1);
    assert!(matches!(
        w.snapshot(&codecs),
        Err(SnapshotError::PendingCommands {
            deferred: 0,
            after_fixed: 1
        })
    ));
    w.remove(cid);
    w.fixed_update(0.1);
    let baseline = w.snapshot(&codecs).unwrap();

    // Re-entrancy from `with_resource` and from `Commands::defer` during `update`.
    let seen_with_res = Rc::new(Cell::new(false));
    let seen_defer = Rc::new(Cell::new(false));
    let s1 = Rc::clone(&seen_with_res);
    let s2 = Rc::clone(&seen_defer);
    let b1 = baseline.clone();
    let b2 = baseline.clone();
    let c1 = base_codecs(&log);
    let c2 = base_codecs(&log);
    w.with_resource::<CounterRes, _>(move |world, _| {
        s1.set(
            matches!(world.snapshot(&c1), Err(SnapshotError::ActivePass))
                && matches!(world.restore(&b1, &c1), Err(SnapshotError::ActivePass)),
        );
    });
    assert!(seen_with_res.get());

    struct ReenterInDefer(Rc<Cell<bool>>, WorldSnapshot, Rc<RefCell<Vec<String>>>);
    impl Component for ReenterInDefer {
        fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
            let flag = Rc::clone(&self.0);
            let snap = self.1.clone();
            let log = Rc::clone(&self.2);
            ctx.commands.defer(move |world| {
                let c = base_codecs(&log);
                flag.set(
                    matches!(world.snapshot(&c), Err(SnapshotError::ActivePass))
                        && matches!(world.restore(&snap, &c), Err(SnapshotError::ActivePass)),
                );
            });
        }
    }
    let rd = w.add(e, ReenterInDefer(s2, b2, Rc::clone(&log))).unwrap();
    w.update(0.1);
    assert!(seen_defer.get());
    w.remove(rd);

    // Panic unwind recovery leaves `active_depth == 0` so snapshot/restore still work.
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let panicked = catch_unwind(AssertUnwindSafe(|| {
        w.with_resource::<CounterRes, _>(|_world, _| panic!("boom inside with_resource"));
    }));
    std::panic::set_hook(previous_hook);
    assert!(panicked.is_err());
    let after_panic = w.snapshot(&codecs).unwrap();
    assert!(w.restore(&after_panic, &codecs).is_ok());
    let _ = c2;
}

#[test]
fn rejects_codec_collisions_and_invalid_tags() {
    let mut codecs = SnapshotCodecs::new();
    assert!(matches!(
        codecs.component::<Mover>("", encode_mover, decode_mover),
        Err(SnapshotError::InvalidCodecTag { .. })
    ));
    let too_long = "x".repeat(MAX_TAG_BYTES + 1);
    assert!(matches!(
        codecs.resource::<CounterRes>(too_long, |_| Ok(vec![]), |_| Ok(CounterRes(0))),
        Err(SnapshotError::InvalidCodecTag { .. })
    ));
    codecs
        .component::<Mover>("dup", encode_mover, decode_mover)
        .unwrap();
    assert!(matches!(
        codecs.component::<UnknownComp>("dup", |_| Ok(vec![]), |_| Ok(UnknownComp)),
        Err(SnapshotError::DuplicateCodecTag { .. })
    ));
    assert!(matches!(
        codecs.component::<Mover>("other", encode_mover, decode_mover),
        Err(SnapshotError::DuplicateCodecType { .. })
    ));
}

#[test]
fn decode_failure_is_atomic_and_malformed_lengths_are_rejected_without_big_allocs() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let (mut w, root, child_a, _) = build_world(&log);
    let snap = w.snapshot(&codecs).unwrap();
    let original_bytes = snap.as_bytes().to_vec();
    let world_id = u64::from_le_bytes(original_bytes[12..20].try_into().unwrap());

    // Corrupt header, truncated, and trailing byte.
    let mut bad_magic = original_bytes.clone();
    bad_magic[0] ^= 0xFF;
    assert!(matches!(
        WorldSnapshot::from_bytes(bad_magic),
        Err(SnapshotError::CorruptData(_))
    ));
    let truncated = WorldSnapshot::from_bytes(original_bytes[..original_bytes.len() - 1].to_vec())
        .unwrap();
    let mut trailing = original_bytes.clone();
    trailing.push(0);
    let trailing = WorldSnapshot::from_bytes(trailing).unwrap();

    // Malformed huge slot count in a tiny buffer must fail immediately without huge allocation.
    let mut huge_slots = Vec::new();
    huge_slots.extend_from_slice(b"HZWSNAP2");
    huge_slots.extend_from_slice(&1u32.to_le_bytes()); // version
    huge_slots.extend_from_slice(&world_id.to_le_bytes());
    huge_slots.extend_from_slice(&0u32.to_le_bytes()); // pass
    huge_slots.extend_from_slice(&0u64.to_le_bytes()); // next
    huge_slots.push(0); // order_dirty
    huge_slots.extend_from_slice(&1_000_000u32.to_le_bytes()); // slot_count
    let huge_slots = WorldSnapshot::from_bytes(huge_slots).unwrap();

    // Mutate world, verify failed restores leave it completely untouched and still usable.
    w.resources.insert(CounterRes(42));
    log.borrow_mut().clear();

    for bad in [&truncated, &trailing, &huge_slots] {
        assert!(matches!(
            w.restore(bad, &codecs),
            Err(SnapshotError::CorruptData(_))
        ));
    }

    // Missing codec & codec decode error leave world intact.
    assert!(matches!(
        w.restore(&snap, &SnapshotCodecs::new()),
        Err(SnapshotError::MissingCodec { .. })
    ));
    let mut failing = SnapshotCodecs::new();
    failing
        .component::<Mover>("test.mover", encode_mover, |_| Err("boom".into()))
        .unwrap();
    assert!(matches!(
        w.restore(&snap, &failing),
        Err(SnapshotError::CodecDecode { .. })
    ));

    assert_eq!(w.roots(), &[root]);
    assert_eq!(w.resources.get::<CounterRes>(), Some(&CounterRes(42)));
    assert!(log.borrow().is_empty());

    // World remains fully usable and valid same-world restore still succeeds.
    w.fixed_update(0.25);
    assert!(w.contains(child_a));
    w.restore(&snap, &codecs).unwrap();
    assert_eq!(w.resources.get::<CounterRes>(), Some(&CounterRes(7)));
}

#[test]
fn rejects_invalid_internal_hierarchy_free_list_and_generation() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let mut w = World::new();
    let e = w.spawn("a");
    let snap = w.snapshot(&codecs).unwrap();
    let bytes = snap.as_bytes();
    let world_id = u64::from_le_bytes(bytes[12..20].try_into().unwrap());

    // Helper: write minimal valid/invalid HZWSNAP2 v1 frames for targeted corruption checks.
    fn write_sample(out: &mut Vec<u8>) {
        out.push(0); // valid
        out.extend_from_slice(&0u32.to_le_bytes()); // epoch
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes()); // pos.x
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes()); // pos.y
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes()); // rot
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes()); // scale.x
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes()); // scale.y
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes()); // size.x
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes()); // size.y
        out.push(4); // Origin::Center
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes()); // z_offset
        out.push(1); // inherit_parent
        out.extend_from_slice(&0u32.to_le_bytes()); // epoch
    }
    fn write_entity(
        out: &mut Vec<u8>,
        world: u64,
        slot: u32,
        generation: u32,
        parent: Option<(u32, u32)>,
        children: &[(u32, u32)],
        origin_byte: u8,
    ) {
        out.extend_from_slice(&generation.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // visited
        write_sample(out); // prev
        write_sample(out); // curr
        out.push(1); // occupied
        let name = b"n";
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&0u32.to_le_bytes()); // tags
        out.push(1); // enabled
        out.push(1); // visible
        out.push(1); // active
        out.push(1); // shown
        // transform
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        out.extend_from_slice(&1.0f32.to_bits().to_le_bytes());
        out.push(origin_byte);
        out.extend_from_slice(&0.0f32.to_bits().to_le_bytes());
        out.push(1);
        out.extend_from_slice(&0u32.to_le_bytes());
        // resolved (reuse sample layout minus valid+epoch)
        let mut res = Vec::new();
        write_sample(&mut res);
        out.extend_from_slice(&res[5..]);
        match parent {
            None => out.push(0),
            Some((ps, pg)) => {
                out.push(1);
                out.extend_from_slice(&world.to_le_bytes());
                out.extend_from_slice(&ps.to_le_bytes());
                out.extend_from_slice(&pg.to_le_bytes());
            }
        }
        out.extend_from_slice(&(children.len() as u32).to_le_bytes());
        for &(cs, cg) in children {
            out.extend_from_slice(&world.to_le_bytes());
            out.extend_from_slice(&cs.to_le_bytes());
            out.extend_from_slice(&cg.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // components
        let _ = slot;
    }
    fn build_frame(
        world: u64,
        build_slots: impl FnOnce(&mut Vec<u8>),
        free: &[u32],
        roots: &[(u32, u32)],
    ) -> WorldSnapshot {
        let mut out = Vec::new();
        out.extend_from_slice(b"HZWSNAP2");
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&world.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // pass
        out.extend_from_slice(&0u64.to_le_bytes()); // next
        out.push(0); // order_dirty
        build_slots(&mut out);
        out.extend_from_slice(&(free.len() as u32).to_le_bytes());
        for &f in free {
            out.extend_from_slice(&f.to_le_bytes());
        }
        out.extend_from_slice(&(roots.len() as u32).to_le_bytes());
        for &(rs, rg) in roots {
            out.extend_from_slice(&world.to_le_bytes());
            out.extend_from_slice(&rs.to_le_bytes());
            out.extend_from_slice(&rg.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // waiting
        out.extend_from_slice(&0u32.to_le_bytes()); // resources
        WorldSnapshot::from_bytes(out).unwrap()
    }

    // 1. Cycle (slot 0 <-> slot 1, slot 0 listed as root).
    let cycle = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&2u32.to_le_bytes());
            write_entity(out, world_id, 0, 0, Some((1, 0)), &[(1, 0)], 4);
            write_entity(out, world_id, 1, 0, Some((0, 0)), &[(0, 0)], 4);
        },
        &[],
        &[(0, 0)],
    );
    assert!(matches!(w.restore(&cycle, &codecs), Err(SnapshotError::CorruptData(_))));

    // 2. Duplicate root.
    let dup_root = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&1u32.to_le_bytes());
            write_entity(out, world_id, 0, 0, None, &[], 4);
        },
        &[],
        &[(0, 0), (0, 0)],
    );
    assert!(matches!(w.restore(&dup_root, &codecs), Err(SnapshotError::CorruptData(_))));

    // 3. Unreachable live entity (slot 0 occupied, roots empty).
    let unreachable = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&1u32.to_le_bytes());
            write_entity(out, world_id, 0, 0, None, &[], 4);
        },
        &[],
        &[],
    );
    assert!(matches!(
        w.restore(&unreachable, &codecs),
        Err(SnapshotError::CorruptData(_))
    ));

    // 4. Duplicate free slot.
    let dup_free = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // gen
            out.extend_from_slice(&0u32.to_le_bytes()); // visited
            write_sample(out);
            write_sample(out);
            out.push(0); // unoccupied
        },
        &[0, 0],
        &[],
    );
    assert!(matches!(w.restore(&dup_free, &codecs), Err(SnapshotError::CorruptData(_))));

    // 5. Stale generation in root handle.
    let bad_gen = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&1u32.to_le_bytes());
            write_entity(out, world_id, 0, 2, None, &[], 4);
        },
        &[],
        &[(0, 1)],
    );
    assert!(matches!(w.restore(&bad_gen, &codecs), Err(SnapshotError::CorruptData(_))));

    // 6. Invalid Origin discriminant.
    let bad_origin = build_frame(
        world_id,
        |out| {
            out.extend_from_slice(&1u32.to_le_bytes());
            write_entity(out, world_id, 0, 0, None, &[], 99);
        },
        &[],
        &[(0, 0)],
    );
    assert!(matches!(
        w.restore(&bad_origin, &codecs),
        Err(SnapshotError::CorruptData(_))
    ));

    // Original world untouched.
    assert_eq!(w.roots(), &[e]);
}

#[test]
fn nested_lifecycle_and_snap_break_interpolation_match_after_same_world_restore() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let (mut w, root, child_a, child_b) = build_world(&log);

    w.set_world_position(child_a, Vec2::new(50.0, -10.0));
    let expected_snapped = w.interpolated_transform(child_a, 0.5).unwrap();
    let snap = w.snapshot(&codecs).unwrap();

    log.borrow_mut().clear();
    w.set_entity_enabled(root, false);
    w.set_entity_enabled(child_b, true);
    let straight = Log(Rc::clone(&log)).take();

    w.restore(&snap, &codecs).unwrap();
    assert_eq!(w.interpolated_transform(child_a, 0.5), Some(expected_snapped));
    log.borrow_mut().clear();
    w.set_entity_enabled(root, false);
    w.set_entity_enabled(child_b, true);
    let restored = Log(Rc::clone(&log)).take();
    assert_eq!(straight, restored);
}

#[test]
fn resource_insertion_order_does_not_affect_snapshot_bytes() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let mut a = World::new();
    a.resources.insert(CounterRes(1));
    a.resources.insert(NoteRes("z".into()));
    let mut b = World::new();
    b.resources.insert(NoteRes("z".into()));
    b.resources.insert(CounterRes(1));
    let sa = a.snapshot(&codecs).unwrap().into_bytes();
    let sb = b.snapshot(&codecs).unwrap().into_bytes();
    // Skip bytes 12..20 (WorldIdentity), compare all remaining canonical bytes.
    assert_eq!(&sa[..12], &sb[..12]);
    assert_eq!(&sa[20..], &sb[20..]);
}

#[test]
fn a_kept_world_shares_what_stayed_as_it_was() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let codecs = base_codecs(&log);
    let (mut w, ..) = build_world(&log);
    let ids: Vec<_> = (0..800).map(|n| w.spawn(format!("thing {n}"))).collect();
    w.initialize_all();
    w.fixed_update(0.25);
    let mut room = Vec::new();
    let first = w.keep(&codecs, &mut room, None).unwrap();
    let all = room.len();
    let snapshot = w.snapshot(&codecs).unwrap();

    // Nothing but the count of passes and two entities that move.
    w.fixed_update(0.25);
    w.transform_mut(ids[400]).unwrap().position.x = 9.0;
    let second = w.keep(&codecs, &mut room, Some(&first)).unwrap();
    assert!(all > 100_000, "{all}");
    assert!(second.own_bytes(&first) < 20_000, "{} of {all}", second.own_bytes(&first));
    let moved = w.snapshot(&codecs).unwrap();

    // One name that is longer moves only what stands with it.
    w.entity_mut(ids[100]).unwrap().name = "a name that is longer than before".into();
    let third = w.keep(&codecs, &mut room, Some(&second)).unwrap();
    assert!(third.own_bytes(&second) < 12_000, "{}", third.own_bytes(&second));

    // Going back is what restoring a snapshot of that tick is.
    for (kept, snapshot) in [(&first, &snapshot), (&second, &moved)] {
        w.go_back(kept, &codecs).unwrap();
        let back = w.snapshot(&codecs).unwrap();
        w.restore(snapshot, &codecs).unwrap();
        assert_eq!(back, w.snapshot(&codecs).unwrap());
    }
}

#[test]
fn what_is_on_a_shelf_comes_back_as_itself() {
    use horizon_scene::shelf::Kept;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Cells(Kept<Vec<u32>>);
    impl Component for Cells {}

    let mut codecs = SnapshotCodecs::new();
    codecs.component("cells/1", horizon_scene::encode_snapshot_state::<Cells>, horizon_scene::decode_snapshot_state::<Cells>).unwrap();
    let mut w = World::new();
    let id = w.spawn("map");
    w.add(id, Cells(vec![1; 10_000].into())).unwrap();
    w.initialize_all();
    let cells = |w: &World| w.get::<Cells>(id).unwrap().0.clone();
    let mut room = Vec::new();
    let kept = w.keep(&codecs, &mut room, None).unwrap();
    assert!(room.len() < 1000, "the cells aren't in the bytes, which are {}", room.len());
    let before = cells(&w);
    w.get_mut::<Cells>(id).unwrap().0[5] = 7;
    // A snapshot by itself has them, and the world that was kept doesn't notice the write.
    assert!(w.snapshot(&codecs).unwrap().as_bytes().len() > 40_000);
    w.go_back(&kept, &codecs).unwrap();
    assert!(cells(&w).is_same(&before));
    assert_eq!(cells(&w)[5], 1);
}
