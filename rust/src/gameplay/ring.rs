//! The lockstep time-travel ring: for every recorded tick the world as it was ([`KeptWorld`]), the
//! VM checkpoint (heap, behaviour instances, suspended coroutines), the host's own bookkeeping,
//! the input the tick consumed and the per-line execution counts so far. Restoring one entry
//! restores all of them, so a rewound run is byte-identical to the original at that tick.
//!
//! An entry shares with the one before it what the tick didn't change. That goes for the program, for pictures, fonts, maps
//! and sounds, and for the entities that nothing happened to.

use std::{collections::VecDeque, rc::Rc};

use std::time::Duration;

use glam::Vec2;
use web_time::Instant;
use hidl_runtime::vm::{Checkpoint, LineCount};
use horizon_hidl::Value;
use horizon_scene::{EntityId, KeptWorld, Transform3D, World};

use crate::{components2d::Hit2DEvent, scene2d::EditedByHand};

use super::binding::ScriptBinding;
use super::host::{GameplayError, GameplayHost, ScriptFault, ScriptSource, KeptState, TickInput, ReloadReport};

/// How long lines are counted after the last [`GameplayHost::heatmap`].
pub const WATCH: Duration = Duration::from_secs(5);

/// The fields that an editor has given other values and the scripts haven't taken yet, by instance.
pub(super) fn given_to(world: &World) -> Vec<(u32, Vec<(String, Value)>)> {
    let bindings = world.query::<ScriptBinding>().filter(|(_, binding)| !binding.given.borrow().is_empty());
    bindings.map(|(_, binding)| (binding.instance.get(), binding.given.borrow().clone())).collect()
}

pub(crate) struct RingEntry {
    pub tick: u64,
    pub world: KeptWorld,
    pub vm: Checkpoint,
    pub state: KeptState,
    /// The input the tick that *ended* here consumed (the next tick's is in the entry after).
    pub input: TickInput,
    /// Hits of the last step of the world that the scripts hear of in the next tick, by instance.
    pub(crate) hits: Vec<(u32, Vec<Hit2DEvent>)>,
    /// Fields that an editor has given other values, which the scripts take in the next tick, by instance.
    pub(crate) given: Vec<(u32, Vec<(String, Value)>)>,
    pub lines: Vec<LineCount>,
    /// Where every entity with a pose was, in world space, for trails. The last is of one in 3D.
    pub poses: Vec<Rc<[Pose]>>,
}

type Pose = (EntityId, Vec2, f32, Option<Transform3D>);

/// How many poses are shared or not together.
const POSES: usize = 32;

/// Puts the poses of a tick into pieces, and takes those that didn't change from `before`.
pub(super) fn in_pieces(poses: &[Pose], before: Option<&[Rc<[Pose]>]>) -> Vec<Rc<[Pose]>> {
    let known = |n: usize| before.and_then(|before| before.get(n));
    let pieces = poses.chunks(POSES).enumerate();
    pieces.map(|(n, piece)| known(n).filter(|same| ***same == *piece).cloned().unwrap_or_else(|| piece.into())).collect()
}

pub(crate) struct Ring {
    entries: VecDeque<RingEntry>,
    capacity: usize,
    /// Memory to write the world of a tick in, before it is put into pieces.
    pub room: Vec<u8>,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: 128,
            room: Vec::new(),
        }
    }
}

impl Ring {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn push(&mut self, entry: RingEntry) {
        // A tick recorded again (after a rewind) replaces the future it diverged from.
        while self.entries.back().is_some_and(|e| e.tick >= entry.tick) {
            self.entries.pop_back();
        }
        self.entries.push_back(entry);
        while self.entries.len() > self.capacity {
            self.entries.pop_front();
        }
    }

    pub fn get(&self, tick: u64) -> Option<&RingEntry> {
        self.entries.iter().find(|e| e.tick == tick)
    }

    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &RingEntry> {
        self.entries.iter()
    }

    pub fn range(&self) -> Option<(u64, u64)> {
        Some((self.entries.front()?.tick, self.entries.back()?.tick))
    }

    pub fn truncate_after(&mut self, tick: u64) {
        while self.entries.back().is_some_and(|e| e.tick > tick) {
            self.entries.pop_back();
        }
    }
}

/// What a debugger front end shows about the time-travel session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeTravelStatus {
    /// The tick the world is at.
    pub tick: u64,
    pub paused: bool,
    /// The oldest and newest ticks that can be rewound to.
    pub range: Option<(u64, u64)>,
    pub fault: Option<ScriptFault>,
}

/// One line of the execution heat map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeatLine {
    pub path: String,
    pub line: u32,
    pub executions: u64,
    pub allocations: u64,
}

impl GameplayHost {
    /// Starts recording one entry per tick, keeping the newest `capacity`. Call it before the first
    /// tick; the state at tick 0 is kept too. The lines the scripts run are not counted, because only
    /// the VM can: see [`heatmap`](Self::heatmap).
    pub fn record_history(&mut self, capacity: usize) {
        self.ring_mut().capacity = capacity.max(2);
        self.recording = true;
    }

    /// How many copies of the compiled scripts the history has. For tests, one for each time they were saved is right.
    #[doc(hidden)]
    pub fn programs_in_history(&self) -> usize {
        let programs = self.ring().entries().map(|entry| std::sync::Arc::as_ptr(entry.vm.program()));
        programs.collect::<std::collections::HashSet<_>>().len()
    }

    pub fn time_travel_status(&self) -> TimeTravelStatus {
        TimeTravelStatus {
            tick: self.tick(),
            paused: self.paused,
            range: self.ring().range(),
            fault: self.fault().cloned(),
        }
    }

    /// Stops ticks from being run by [`step_unpaused`](Self::step_unpaused).
    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// A tick the run loop wants: a no-op while paused.
    pub fn step_unpaused(
        &mut self,
        world: &mut World,
        dt: f32,
        input: &TickInput,
    ) -> Result<bool, ScriptFault> {
        if self.paused || self.fault().is_some() {
            return Ok(false);
        }
        self.step(world, dt, input).map(|()| !self.is_stopped())
    }

    /// Steps exactly one tick forward: into recorded history when the world is rewound, else
    /// by running `input` for real.
    ///
    /// Once an editor has changed something the history is that of another game. The tick runs anew then, with the input
    /// it had, and what came after it is gone.
    pub fn step_forward(
        &mut self,
        world: &mut World,
        dt: f32,
        input: &TickInput,
    ) -> Result<(), GameplayError> {
        self.between_ticks()?;
        let next = self.tick() + 1;
        let known = self.ring().get(next).map(|entry| entry.input.clone());
        if known.is_some() && !world.resources.contains::<EditedByHand>() {
            return self.rewind_to_tick(world, next);
        }
        self.step(world, dt, known.as_ref().unwrap_or(input))
            .map_err(|fault| GameplayError::Script(fault.to_string()))
    }

    /// Puts the world and the scripts exactly as they were at the end of `tick`, without what an editor has changed since.
    pub fn rewind_to_tick(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let Some(entry) = self.ring().get(tick) else {
            return Err(GameplayError::Snapshot(format!(
                "tick {tick} is not in the history {:?}",
                self.ring().range()
            )));
        };
        // Borrow the entry out of the ring for the restore.
        let entry = RingEntry {
            tick: entry.tick,
            world: entry.world.clone(),
            vm: entry.vm.clone(),
            state: entry.state.clone(),
            input: entry.input.clone(),
            hits: entry.hits.clone(),
            given: entry.given.clone(),
            lines: entry.lines.clone(),
            poses: Vec::new(),
        };
        world.resources.remove::<EditedByHand>();
        self.restore_entry(world, &entry)
    }

    /// Goes back to the end of `tick`, with what an editor has given the scripts since. A tick that failed begins there once
    /// more, and whoever put a value right that made it fail wants it with that.
    pub(super) fn rewind_with_edits(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let given = given_to(world);
        self.rewind_to_tick(world, tick)?;
        for (instance, fields) in &given {
            let ids = || world.iter().flat_map(|(_, entity)| entity.component_ids());
            let is_it = |id| world.component::<ScriptBinding>(id).is_some_and(|binding| binding.instance.get() == *instance);
            let id = ids().find(|&id| is_it(id));
            if let Some(binding) = id.and_then(|id| world.component_mut::<ScriptBinding>(id)) {
                binding.give(fields);
            }
        }
        if !given.is_empty() {
            world.resources.insert(EditedByHand);
        }
        Ok(())
    }

    /// Steps back `ticks` ticks.
    pub fn step_back(&mut self, world: &mut World, ticks: u64) -> Result<(), GameplayError> {
        let target = self.tick().saturating_sub(ticks);
        self.rewind_to_tick(world, target)
    }

    /// Counts the lines the scripts run until nobody asked for [`WATCH`].
    fn watch_lines(&mut self) {
        if self.lines_watched.is_some() || !self.vm().counters_enabled() {
            self.enable_counters();
            self.lines_watched = Some(Instant::now());
        }
    }
    /// Stops counting when nobody asked for a while.
    pub(super) fn forget_lines(&mut self) {
        if self.lines_watched.is_some_and(|asked| asked.elapsed() > WATCH) {
            self.lines_watched = None;
            self.vm_mut().disable_counters();
        }
    }

    /// Execution counts per source line up to the world's current tick, hottest first. Asking is what
    /// has the lines counted, so the first answer is empty. When nobody asked for [`WATCH`] the
    /// scripts run as compiled code again.
    pub fn heatmap(&mut self) -> Vec<HeatLine> {
        self.watch_lines();
        let lines = match self.ring().get(self.tick()) {
            Some(entry) => entry.lines.clone(),
            None => self.line_counts(),
        };
        let mut heat: Vec<HeatLine> = lines
            .into_iter()
            .filter(|l| l.path != super::host::PRELUDE_PATH)
            .map(|l| HeatLine {
                path: l.path,
                line: l.line,
                executions: l.executions,
                allocations: l.allocations,
            })
            .collect();
        heat.sort_by(|a, b| b.executions.cmp(&a.executions).then(a.line.cmp(&b.line)));
        heat
    }

    /// Fix & Resume. When a script faulted on tick `T`, put everything back at the start of that
    /// tick, swap in the corrected sources and run the tick again with the input it had.
    pub fn fix_and_resume(
        &mut self,
        world: &mut World,
        dt: f32,
        fixes: &[ScriptSource],
    ) -> Result<ReloadReport, GameplayError> {
        let fault = self
            .fault()
            .cloned()
            .ok_or_else(|| GameplayError::Reload("no script has faulted".into()))?;
        self.reloadable()?;
        let target = fault.tick.saturating_sub(1);
        if self.ring().get(target).is_none() {
            return Err(GameplayError::Snapshot(format!(
                "tick {target} is not in the history {:?}",
                self.ring().range()
            )));
        }
        let input = self.last_input().clone();
        self.rewind_with_edits(world, target)?;
        self.clear_fault();
        self.forget_saved(fixes);
        let report = self.reload_scripts(world, fixes)?;
        self.paused = false;
        self.step(world, dt, &input)
            .map_err(|fault| GameplayError::Script(fault.to_string()))?;
        Ok(report)
    }
}
