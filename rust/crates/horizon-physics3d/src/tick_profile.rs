//! Optional fixed-tick diagnostics. Rapier resets its counters on each substep.

use std::{cell::Cell, sync::OnceLock, time::Instant};

use rapier3d::counters::Counters;

use crate::solver::State;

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

fn is_on() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("HORIZON_PHYSICS_TICK_LOG").is_some_and(|value| value == "1"))
}

/// How long each part of a tick takes, the step itself and what is done before and after it.
pub(super) struct Parts {
    last: Instant,
    line: Option<String>,
}

impl Parts {
    pub(super) fn begin() -> Self {
        Self { last: Instant::now(), line: is_on().then(|| "physics_parts".into()) }
    }

    /// Since the last call or the beginning it was `name`.
    pub(super) fn was(&mut self, name: &str) {
        if let Some(line) = &mut self.line {
            line.push_str(&format!(" {name}={:.3}", elapsed(self.last)));
            self.last = Instant::now();
        }
    }

    pub(super) fn report(self) {
        if let Some(line) = self.line {
            eprintln!("{line}");
        }
    }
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
        if !is_on() {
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

    pub(super) fn report(self, state: &State) {
        static START: OnceLock<Instant> = OnceLock::new();
        let wall = elapsed(*START.get_or_init(|| self.start));
        let total = elapsed(self.start);
        let hulls = HULLS.with(Cell::take).unwrap_or_default();
        let [rapier, broad, narrow, solver, ccd_toi] = self.rapier;
        eprintln!(
            "physics_tick wall_ms={wall:.3} total_ms={total:.3} rapier_ms={rapier:.3} broad_ms={broad:.3} narrow_ms={narrow:.3} solver_ms={solver:.3} ccd_toi_ms={ccd_toi:.3} fracture_ms={:.3} hulls={} hull_ms={:.3} contact_pairs={} ccd_substeps={}",
            self.fracture_ms, hulls.count, hulls.milliseconds, self.contact_pairs, self.ccd_substeps,
        );
        who(state);
    }
}

/// What a collider belongs to: something that never moves by itself, a piece that still holds, a body, or a piece that is loose.
const KINDS: [&str; 4] = ["fixed", "held", "body", "loose"];

/// Says how many bodies are awake, between what the contact pairs are, and which things have most of them.
fn who(state: &State) {
    let sim = &state.sim;
    let kind = |handle| {
        let collider = sim.colliders.get(handle)?;
        let moves = collider.parent().and_then(|body| sim.bodies.get(body)).is_some_and(|body| body.is_dynamic());
        Some(usize::from(moves) * 2 + usize::from(crate::pieces::piece_of(collider).is_some()))
    };
    let mut pairs = [[[0; 2]; 4]; 4];
    let mut owners = std::collections::BTreeMap::<_, usize>::new();
    for pair in sim.narrow.contact_pairs() {
        let (Some(a), Some(b)) = (kind(pair.collider1), kind(pair.collider2)) else { continue };
        pairs[a.min(b)][a.max(b)][usize::from(pair.has_any_active_contact())] += 1;
        for owner in [pair.collider1, pair.collider2].into_iter().filter_map(|collider| state.owner(collider)) {
            *owners.entry(owner).or_default() += 1;
        }
    }
    let mut most: Vec<_> = owners.into_iter().map(|(owner, count)| (count, owner)).collect();
    most.sort_unstable_by(|a, b| b.cmp(a));
    let dynamic = || sim.bodies.iter().filter(|(_, body)| body.is_dynamic());
    let loose = dynamic().filter(|(_, body)| body.user_data == 0).count();
    eprint!(
        "physics_who bodies={} awake={} loose_bodies={loose} colliders={}",
        dynamic().count(),
        sim.islands.active_bodies().count(),
        sim.colliders.len(),
    );
    for (a, row) in pairs.iter().enumerate() {
        for (b, [apart, touching]) in row.iter().enumerate().filter(|(_, count)| **count != [0; 2]) {
            eprint!(" {}-{}={apart}+{touching}", KINDS[a], KINDS[b]);
        }
    }
    eprintln!(" most={:?}", &most[..most.len().min(6)]);
}
