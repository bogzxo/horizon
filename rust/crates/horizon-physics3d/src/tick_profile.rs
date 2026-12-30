//! Optional fixed-tick diagnostics. Rapier resets its counters on each substep.

use std::{cell::Cell, sync::OnceLock, time::Instant};

use rapier3d::counters::Counters;

#[derive(Clone, Copy, Default)]
struct Hulls {
    count: usize,
    milliseconds: f64,
}

thread_local! {
    static HULLS: Cell<Option<Hulls>> = const { Cell::new(None) };
}

/// Runs on either the simulation thread or a worker. Only misses during a measured tick count.
pub(super) fn hulls<T>(count: usize, build: impl FnOnce() -> T) -> T {
    HULLS.with(|hulls| {
        let Some(mut measured) = hulls.get() else { return build() };
        let start = Instant::now();
        let result = build();
        measured.count += count;
        measured.milliseconds += elapsed(start);
        hulls.set(Some(measured));
        result
    })
}

fn elapsed(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

pub(super) struct Tick {
    start: Instant,
    fracture_ms: f64,
    rapier: [f64; 5],
    contact_pairs: usize,
    ccd_substeps: usize,
}

impl Tick {
    pub(super) fn begin() -> Option<Self> {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !ENABLED.get_or_init(|| std::env::var_os("HORIZON_PHYSICS_TICK_LOG").is_some_and(|value| value == "1")) {
            return None;
        }
        HULLS.with(|hulls| hulls.set(Some(Hulls::default())));
        Some(Self { start: Instant::now(), fracture_ms: 0.0, rapier: [0.0; 5], contact_pairs: 0, ccd_substeps: 0 })
    }

    pub(super) fn fracture(&mut self, start: Instant) {
        self.fracture_ms += elapsed(start);
    }

    pub(super) fn substep(&mut self, counters: &Counters) {
        let times = [
            counters.step_time_ms(),
            counters.broad_phase_time_ms() + counters.cd.final_broad_phase_time.time_ms(),
            counters.narrow_phase_time_ms(),
            counters.solver_time_ms(),
            counters.ccd.toi_computation_time.time_ms(),
        ];
        self.rapier.iter_mut().zip(times).for_each(|(total, time)| *total += time);
        self.contact_pairs = self.contact_pairs.max(counters.cd.ncontact_pairs);
        self.ccd_substeps += counters.ccd.num_substeps;
    }

    pub(super) fn report(self) {
        static START: OnceLock<Instant> = OnceLock::new();
        let wall = elapsed(*START.get_or_init(|| self.start));
        let total = elapsed(self.start);
        let hulls = HULLS.with(Cell::take).unwrap_or_default();
        let [rapier, broad, narrow, solver, ccd_toi] = self.rapier;
        eprintln!(
            "physics_tick wall_ms={wall:.3} total_ms={total:.3} rapier_ms={rapier:.3} broad_ms={broad:.3} narrow_ms={narrow:.3} solver_ms={solver:.3} ccd_toi_ms={ccd_toi:.3} fracture_ms={:.3} hulls={} hull_ms={:.3} contact_pairs={} ccd_substeps={}",
            self.fracture_ms, hulls.count, hulls.milliseconds, self.contact_pairs, self.ccd_substeps,
        );
    }
}
