use glam::Vec2;
use horizon_particles::{CpuParticleSimulator, Particle2D};

#[test]
fn dead_slots_are_reused_without_resurrecting_stale_state() {
    // Reproduces C# CpuParticleSimulator2D lifecycle: fixed-capacity pool, swap-remove
    // compaction on death, then spawn into freed room.
    let mut sim = CpuParticleSimulator::with_seed(2, 7);
    sim.set_max_age(1.0);

    sim.spawn_one(Particle2D::new(Vec2::X, Vec2::new(10.0, 0.0), 0.0, true));
    sim.spawn_one(Particle2D::new(Vec2::X, Vec2::new(20.0, 0.0), 0.0, true));
    sim.update(0.0);
    assert_eq!(sim.count(), 2);

    // Age past max_age / MIN_RATE so both are dead and compacted out.
    sim.update(2.1);
    assert_eq!(sim.count(), 0);

    // Spawn into freed capacity; this must occupy the reused pool slot, not append past it.
    sim.spawn_one(Particle2D::new(Vec2::Y, Vec2::new(99.0, 99.0), 5.0, true));
    sim.update(0.0);

    assert_eq!(sim.count(), 1);
    let p = sim.states()[0];
    assert_eq!(p.position, Vec2::new(99.0, 99.0));
    assert_eq!(p.velocity, Vec2::new(0.0, 5.0));
    assert!(p.life > 0.0, "respawned particle must be alive");
}
