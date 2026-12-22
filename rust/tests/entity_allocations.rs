//! Native allocation regression for steady-state scene fixed updates with sibling Context lookup.
//! Uses the existing allocation-counts feature (see tests/ui_allocations.rs).
#![cfg(all(feature = "allocation-counts", not(target_arch = "wasm32")))]

use horizon::measure_thread_allocations;
use horizon::scene::{Component, Context, EntityId, Resources, World};

struct Dep {
    value: f32,
}
impl Component for Dep {}

struct Lookup {
    accum: f32,
}
impl Component for Lookup {
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        // Sibling lookup over an active entity during steady-state fixed updates.
        if let Some(dep) = ctx.get::<Dep>() {
            self.accum += dep.value;
        }
        // Also exercise infos path (iterator over sibling slice, no allocation expected).
        let mut count = 0usize;
        for _info in ctx.sibling_component_infos() {
            count += 1;
        }
        self.accum += count as f32 * 0.0;
    }
}

struct NoLookup {
    accum: f32,
    dep_value: f32,
}
impl Component for NoLookup {
    fn fixed_update(&mut self, _ctx: &mut Context<'_>, _dt: f32) {
        self.accum += self.dep_value;
    }
}

fn build_lookup_world(entity_count: usize) -> World {
    let mut world = World::new();
    for i in 0..entity_count {
        let e = world.spawn(format!("e{i}"));
        world.add(e, Dep { value: i as f32 * 0.001 });
        world.add(e, Lookup { accum: 0.0 });
        // Extra sibling so lookup scans past more than one component.
        world.add(e, Dep { value: 1.0 });
    }
    world.initialize_all();
    // Warm-up outside measurement: first fixed updates / any lazy state.
    for _ in 0..8 {
        world.fixed_update(1.0 / 60.0);
    }
    world
}

fn build_plain_world(entity_count: usize) -> World {
    let mut world = World::new();
    for i in 0..entity_count {
        let e = world.spawn(format!("e{i}"));
        world.add(e, NoLookup { accum: 0.0, dep_value: i as f32 * 0.001 });
        world.add(e, Dep { value: 1.0 });
    }
    world.initialize_all();
    for _ in 0..8 {
        world.fixed_update(1.0 / 60.0);
    }
    world
}

fn run_fixed_updates(world: &mut World, n: usize) {
    for _ in 0..n {
        world.fixed_update(1.0 / 60.0);
    }
}

#[test]
fn steady_state_fixed_update_with_sibling_lookup_has_no_persistent_allocations() {
    const ENTITIES: usize = 256;
    const ITERS: usize = 200;

    let mut with_lookup = build_lookup_world(ENTITIES);
    let mut without_lookup = build_plain_world(ENTITIES);

    let without = measure_thread_allocations(|| {
        run_fixed_updates(&mut without_lookup, ITERS);
    })
    .unwrap();
    let with = measure_thread_allocations(|| {
        run_fixed_updates(&mut with_lookup, ITERS);
    })
    .unwrap();

    // Sanity: both worlds actually progressed.
    let lookup_accum: f32 = with_lookup
        .query::<Lookup>()
        .map(|(_, c)| c.accum)
        .sum();
    let plain_accum: f32 = without_lookup
        .query::<NoLookup>()
        .map(|(_, c)| c.accum)
        .sum();
    assert!(lookup_accum > 0.0, "lookup world did not run");
    assert!(plain_accum > 0.0, "plain world did not run");

    // Regression contract: sibling lookup path should not introduce persistent allocations
    // relative to unchanged steady-state fixed updates.
    assert_eq!(
        (with.count, with.bytes),
        (without.count, without.bytes),
        "sibling lookup changed steady-state allocation behavior: with={:?} without={:?}",
        with,
        without
    );
    // And steady-state should remain allocation-free for this workload.
    assert_eq!(
        (with.count, with.bytes),
        (0, 0),
        "steady-state fixed updates allocated: with={:?} without={:?}",
        with,
        without
    );
}