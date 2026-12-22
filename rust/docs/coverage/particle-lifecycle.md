# Particle lifecycle coverage (CPU)

Scope: `horizon-particles` CPU path only (`CpuParticleSimulator`, `Particle2D/State/Instance`, `Emitter`, collision). No GPU/render/WGSL changes.

## C# source checked
- `Horizon/Rendering/2D/Particles/Particle2D.cs` (spawn request, steady/non-steady speed/rate)
- `Simulation/ParticleState2D.cs` (state layout/fields)
- `Simulation/ParticleSimulator2D.cs` (pending queue, spawn cap, MinRate 0.5)
- `Simulation/CpuParticleSimulator2D.cs` (drain spawns, decay `dt/maxAge*rate`, swap-remove compaction, gravity+integration order, packed live instances, prepared frame/time)

No C# Horizon.Tests particle lifecycle fixtures found (particle matches were physics-only).

## Rust evidence
- Existing inline tests cover: RNG determinism, spawn_state rate/speed, gravity/integration order, death/compaction, deterministic burst, capacity cap, cone direction, prepare instances, collision bounce, clear, emitter rate accumulation.
- New regression: `tests/particle_lifecycle.rs::dead_slots_are_reused_without_resurrecting_stale_state` (public API). Covers fixed-capacity pool death/compaction then partial refill below capacity; confirms respawned particle occupies reused slot with correct state (no stale resurrection).

## Fix (CPU only)
- `CpuParticleSimulator::drain_spawns` wrote respawns with `extend_from_slice` past compacted stale slots, which can break fixed-pool reuse after death/respawn (including partial refill below capacity). Fixed by writing into reused packed slots (`count..count+room`) / pushing only when needed.

## Real outcomes (scoped)
- `cargo test --locked -p horizon-particles --test particle_lifecycle` (`CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, jobs=3, incremental=0): PASS (1 passed, 0 failed).
- `cargo test --locked -p horizon-particles --lib`: PASS (27 passed, 0 failed, 1 ignored; ignored test is GPU opt-in).
- `cargo check --locked -p horizon-particles --tests --target wasm32-unknown-unknown`: PASS (Finished dev profile).

## Gaps / notes
- No 2D particle "trails" system exists in C# source; stretch is a renderer-side draw effect (out of CPU-sim scope).
- C# uses `Random.Shared` for spawn randomness; Rust exposes deterministic seeded path (`with_seed` + `*_mut`/burst/cone) and keeps `spawn(&self)` as thread-safe derived-seed convenience.
- No scene component changes needed; no GPU/render interfaces changed.
