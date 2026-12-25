//! The history of a game that can go back in time.
//!
//! Every so many ticks it keeps the game as a whole ([`Whole`]): the world ([`KeptWorld`]), the VM checkpoint (heap,
//! behaviour instances, suspended coroutines) and the host's own bookkeeping. Of the ticks between it only knows what they
//! were given: the input, how long the pictures before them were, and which `thread func` ended in them. Whoever goes back
//! to one of those gets the whole state before it, and the ticks from there on are played again, unseen and unheard.
//!
//! What a tick can't be played again across is kept as a whole, wherever it comes: an editor's change, other scripts, or a
//! value set in the debugger.
//!
//! Whole states share with the one before what didn't change. That goes for the program, for pictures, fonts, maps and
//! sounds, and for the entities that nothing happened to.

use std::{collections::VecDeque, rc::Rc};

use std::time::Duration;

use hidl_runtime::TaskId;
use web_time::Instant;
use hidl_runtime::vm::{Checkpoint, LineCount};
use horizon_hidl::Value;
use horizon_scene::{EntityId, KeptWorld, Passes, World};

use crate::{components2d::Hit2DEvent, scene2d::EditedByHand};

use super::binding::ScriptBinding;
use super::host::{GameplayError, GameplayHost, ScriptFault, ScriptSource, KeptState, SoundRequest, TickInput, ReloadReport};
use super::replay::TrailPose;

/// How long lines are counted after the last [`GameplayHost::heatmap`], and the way of an entity is noted after the last
/// [`GameplayHost::entity_trail`].
pub const WATCH: Duration = Duration::from_secs(5);

/// How many ticks may follow a whole state at most until the next one.
const EVERY: u64 = 60;
/// How long the ticks between two whole states may take together, so that going back is over soon.
const LONGEST: Duration = Duration::from_millis(100);
/// But so many times longer than it takes to keep one, or a slow game would do little else.
const WORTH: u32 = 20;

/// The fields that an editor has given other values and the scripts haven't taken yet, by instance.
pub(super) fn given_to(world: &World) -> Vec<(u32, Vec<(String, Value)>)> {
    let bindings = world.query::<ScriptBinding>().filter(|(_, binding)| !binding.given.borrow().is_empty());
    bindings.map(|(_, binding)| (binding.instance.get(), binding.given.borrow().clone())).collect()
}

/// A game as it was at the end of a tick.
pub(crate) struct Whole {
    pub world: KeptWorld,
    pub vm: Checkpoint,
    pub state: KeptState,
    /// Hits of the last step of the world that the scripts hear of in the next tick, by instance.
    pub(crate) hits: Vec<(u32, Vec<Hit2DEvent>)>,
    /// Fields that an editor has given other values, which the scripts take in the next tick, by instance.
    pub(crate) given: Vec<(u32, Vec<(String, Value)>)>,
    /// What the scripts wanted to be heard. It begins after the tick, so the next one finds it playing.
    pub sounds: Vec<SoundRequest>,
}

impl Whole {
    /// About how much memory it takes that `before` doesn't take already.
    pub(super) fn bytes(&self, before: Option<&Self>) -> usize {
        let world = before.map_or_else(|| self.world.bytes(), |before| self.world.own_bytes(&before.world));
        world + self.vm.own_bytes(before.map(|before| &before.vm)) + self.state.own_bytes(before.map(|before| &before.state))
    }
}

/// What a tick was given.
#[derive(Clone)]
pub(crate) struct Given {
    pub dt: f32,
    pub input: Rc<TickInput>,
    /// The lengths of the pictures between the tick before and this one.
    pub updates: Vec<f32>,
    /// Each `thread func` that ended in it, and whether it had a result.
    pub ends: Vec<(TaskId, bool)>,
}

pub(crate) struct RingEntry {
    pub tick: u64,
    pub given: Given,
    pub whole: Option<Rc<Whole>>,
    /// Whether something came in that no tick was given, so that the ticks before don't lead here.
    pub is_new: bool,
    /// Its memory without what it shares with the whole state before, and with it.
    own: usize,
    all: usize,
    /// While somebody asks for them.
    pub lines: Vec<LineCount>,
    /// Where the entities are whose way somebody wants to see. None is for one that wasn't there.
    pub poses: Vec<(EntityId, Option<TrailPose>)>,
}

impl RingEntry {
    pub fn new(tick: u64, given: Given, lines: Vec<LineCount>) -> Self {
        Self { tick, given, whole: None, is_new: false, own: 0, all: 0, lines, poses: Vec::new() }
    }
}

pub(crate) struct Ring {
    /// The first one is always whole, and each one is of the tick after the one before.
    entries: VecDeque<RingEntry>,
    /// How many ticks one can go back.
    capacity: usize,
    /// The same as time, if that is what somebody asked for. The length of a tick is known once there was one.
    window: Option<Duration>,
    limit: usize,
    every: u64,
    /// When the tick began that runs now, how long those since the last whole state took, and how long that took to keep.
    pub began: Option<Instant>,
    played: Duration,
    cost: Duration,
    /// What it costs, see [`HistoryPace`]: of the last full second, and since when, how often and how much since then.
    pace: HistoryPace,
    counted: Option<Instant>,
    counts: (u32, Duration, Duration),
    /// Something was changed that no tick was given.
    pub is_touched: bool,
    /// The sounds of the tick that the game went back to, for the case that the one after it is played again.
    asked: Vec<SoundRequest>,
    /// The entities whose way somebody asked for, and when.
    pub followed: Vec<(EntityId, Instant)>,
    /// Memory to write the world of a tick in, before it is put into pieces.
    pub room: Vec<u8>,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: 128,
            window: None,
            limit: usize::MAX,
            every: EVERY,
            began: None,
            played: Duration::ZERO,
            cost: Duration::ZERO,
            pace: HistoryPace::default(),
            counted: None,
            counts: Default::default(),
            is_touched: false,
            asked: Vec::new(),
            followed: Vec::new(),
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
        self.followed.clear();
        self.is_touched = false;
    }

    /// Notes that a tick is over that began at [`began`](Self::began).
    pub fn note_time(&mut self) {
        self.played += self.began.take().map_or(Duration::ZERO, |began| began.elapsed());
    }

    /// Notes how long it took to keep a tick.
    pub fn note_cost(&mut self, took: Duration) {
        let since = self.counted.get_or_insert_with(Instant::now).elapsed();
        let (ticks, all, longest) = &mut self.counts;
        (*ticks, *all, *longest) = (*ticks + 1, *all + took, took.max(*longest));
        if since >= Duration::from_secs(1) {
            let ticks_a_second = f64::from(*ticks) / since.as_secs_f64();
            self.pace = HistoryPace { ticks_a_second: ticks_a_second.round() as u32, mean: *all / *ticks, longest: *longest };
            (self.counted, self.counts) = (None, Default::default());
        }
    }

    /// Whether the tick that ends now has to be kept as a whole.
    pub fn is_due(&self, tick: u64) -> bool {
        let Some(last) = self.last_whole(tick.saturating_sub(1)) else { return true };
        // Ticks that were left out can't be played again.
        self.get(tick - 1).is_none()
            || self.is_touched
            || tick - last.tick >= self.every
            || (self.played >= LONGEST && self.played >= self.cost * WORTH)
    }

    /// Makes a whole state of the last tick that was pushed.
    pub fn make_whole(&mut self, whole: Whole, took: Duration) {
        let Some(at) = self.entries.len().checked_sub(1) else { return };
        let before = self.entries.iter().take(at).rev().find_map(|entry| entry.whole.clone());
        let entry = &mut self.entries[at];
        (entry.all, entry.own) = (whole.bytes(None), whole.bytes(before.as_deref()));
        entry.whole = Some(Rc::new(whole));
        if let Some(window) = self.window
            && entry.given.dt > 0.0
        {
            self.capacity = ((window.as_secs_f64() / f64::from(entry.given.dt)).ceil() as usize).max(2);
        }
        (self.played, self.cost, self.is_touched) = (Duration::ZERO, took, false);
        self.forget_old();
    }

    pub fn push(&mut self, entry: RingEntry) {
        // A tick recorded again (after a rewind) replaces the future it diverged from.
        self.truncate_after(entry.tick.saturating_sub(1));
        // Without the tick before nothing leads here.
        if self.entries.back().is_some_and(|last| last.tick + 1 != entry.tick) {
            self.entries.clear();
        }
        self.entries.push_back(entry);
    }

    /// Lets go of what is too long ago or too much. What begins with the last whole state stays in any case.
    fn forget_old(&mut self) {
        let newest = self.entries.back().map_or(0, |entry| entry.tick);
        while let Some(second) = (1..self.entries.len()).find(|&at| self.entries[at].whole.is_some()) {
            let is_old = newest - self.entries[second].tick >= self.capacity as u64;
            if !is_old && self.bytes() <= self.limit {
                return;
            }
            self.entries.drain(..second);
        }
    }

    /// About how much memory the history takes.
    pub fn bytes(&self) -> usize {
        let first = self.entries.front().map_or(0, |entry| entry.all.saturating_sub(entry.own));
        let whole: usize = self.entries.iter().map(|entry| entry.own).sum();
        first + whole + self.entries.len() * size_of::<RingEntry>()
    }

    fn at(&self, tick: u64) -> Option<usize> {
        let at = usize::try_from(tick.checked_sub(self.entries.front()?.tick)?).ok()?;
        (at < self.entries.len()).then_some(at)
    }

    pub fn get(&self, tick: u64) -> Option<&RingEntry> {
        self.entries.get(self.at(tick)?)
    }

    pub fn get_mut(&mut self, tick: u64) -> Option<&mut RingEntry> {
        let at = self.at(tick)?;
        self.entries.get_mut(at)
    }

    /// The last whole state up to `tick`.
    pub fn last_whole(&self, tick: u64) -> Option<&RingEntry> {
        let end = self.at(tick)? + 1;
        self.entries.range(..end).rev().find(|entry| entry.whole.is_some())
    }

    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &RingEntry> {
        self.entries.iter()
    }

    /// The oldest and the newest tick one can go to. What there is before the oldest is only there to get to it.
    pub fn range(&self) -> Option<(u64, u64)> {
        let (first, last) = (self.entries.front()?.tick, self.entries.back()?.tick);
        Some((first.max((last + 1).saturating_sub(self.capacity as u64)), last))
    }

    pub fn truncate_after(&mut self, tick: u64) {
        while self.entries.back().is_some_and(|e| e.tick > tick) {
            self.entries.pop_back();
        }
    }
}

/// What the history costs, over about a second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryPace {
    /// How many ticks were played.
    pub ticks_a_second: u32,
    /// How long it took to keep a tick. Most take next to nothing, and one in sixty is kept as a whole.
    pub mean: Duration,
    pub longest: Duration,
}

/// What a debugger front end shows about the time-travel session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeTravelStatus {
    /// The tick the world is at.
    pub tick: u64,
    pub paused: bool,
    /// The oldest and newest ticks that can be rewound to.
    pub range: Option<(u64, u64)>,
    /// About how much memory the history takes, and how much it may.
    pub bytes: usize,
    pub limit: usize,
    /// How long ago the oldest tick may be, if that is what was asked for.
    pub window: Option<Duration>,
    /// Nothing until the first second is over.
    pub pace: HistoryPace,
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
    /// Starts recording, so that one can go back `capacity` ticks. Call it before the first
    /// tick; the state at tick 0 is kept too. The lines the scripts run are not counted, because only
    /// the VM can: see [`heatmap`](Self::heatmap).
    pub fn record_history(&mut self, capacity: usize) {
        (self.ring_mut().capacity, self.ring_mut().window) = (capacity.max(2), None);
        self.recording = true;
    }

    /// The same for a time, whatever the length of a tick is in each scene.
    pub fn record_time(&mut self, window: Duration) {
        self.record_history(2);
        self.ring_mut().window = Some(window);
    }

    /// The most memory that the history may take, about. The oldest ticks go when it is reached, and the last whole state
    /// stays with what follows it, however large it is.
    pub fn limit_history(&mut self, bytes: usize) {
        self.ring_mut().limit = bytes;
    }

    /// Keeps a whole state every so many ticks at the latest. For tests, which compare what is played again with it.
    #[doc(hidden)]
    pub fn keep_whole_every(&mut self, ticks: u64) {
        self.ring_mut().every = ticks.max(1);
    }

    /// The ticks that are kept as a whole. For tests.
    #[doc(hidden)]
    pub fn whole_ticks(&self) -> Vec<u64> {
        self.ring().entries().filter(|entry| entry.whole.is_some()).map(|entry| entry.tick).collect()
    }

    /// How many copies of the compiled scripts the history has. For tests, one for each time they were saved is right.
    #[doc(hidden)]
    pub fn programs_in_history(&self) -> usize {
        let whole = self.ring().entries().filter_map(|entry| entry.whole.as_ref());
        let programs = whole.map(|whole| std::sync::Arc::as_ptr(whole.vm.program()));
        programs.collect::<std::collections::HashSet<_>>().len()
    }

    pub fn time_travel_status(&self) -> TimeTravelStatus {
        TimeTravelStatus {
            tick: self.tick(),
            paused: self.paused,
            range: self.ring().range(),
            bytes: self.ring().bytes(),
            limit: self.ring().limit,
            window: self.ring().window,
            pace: self.ring().pace,
            fault: self.fault().cloned(),
        }
    }

    /// Whether [`pause`](Self::pause) was called last.
    pub fn is_paused(&self) -> bool {
        self.paused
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
        let known = self.ring().get(next).map(|entry| entry.given.input.clone());
        if known.is_some() && !world.resources.contains::<EditedByHand>() {
            return self.rewind_to_tick(world, next);
        }
        self.step(world, dt, known.as_deref().unwrap_or(input))
            .map_err(|fault| GameplayError::Script(fault.to_string()))
    }

    /// Puts the world and the scripts exactly as they were at the end of `tick`, without what an editor has changed since.
    ///
    /// If playing the ticks up to it again fails, the game is at the last whole state before it, and the error says so.
    pub fn rewind_to_tick(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        self.reachable(tick)?;
        let is_edited = world.resources.remove::<EditedByHand>().is_some();
        // One step forward in the history needs no way back first.
        let is_next = tick == self.tick() + 1
            && !(is_edited || self.is_stopped() || self.fault().is_some() || self.ring().is_touched)
            && world.passes() == Some(&Passes::default())
            && self.ring().get(self.tick()).is_some();
        if is_next && let Some(entry) = self.ring().get(tick).filter(|entry| entry.whole.is_none()) {
            let given = entry.given.clone();
            let ran = self.unheard(world, |host, world| {
                let asked = std::mem::take(&mut host.ring_mut().asked);
                host.set_sounds(asked);
                host.play_tick(world, &given)?;
                host.ring_mut().asked = host.take_sounds();
                host.land(world)
            });
            if ran.is_ok() {
                return self.look_again();
            }
        }
        self.ring_mut().is_touched = false;
        let Some((from, whole)) = self.ring().last_whole(tick).and_then(|entry| Some((entry.tick, entry.whole.clone()?)))
        else {
            return Err(GameplayError::Snapshot(format!("nothing leads to tick {tick}")));
        };
        if from == tick {
            self.ring_mut().asked = whole.sounds.clone();
            return self.restore_whole(world, &whole);
        }
        let ran = self.unheard(world, |host, world| {
            host.play(world, tick, tick, &mut |_, _| ())?;
            host.ring_mut().asked = host.take_sounds();
            host.land(world)
        });
        ran.and_then(|()| self.look_again()).map_err(|error| match self.restore_whole(world, &whole) {
            Ok(()) => GameplayError::Snapshot(format!("tick {tick} can't be played again, this is tick {from}: {error}")),
            Err(error) => error,
        })
    }

    pub(super) fn reachable(&self, tick: u64) -> Result<(), GameplayError> {
        match self.ring().range() {
            Some((first, last)) if (first..=last).contains(&tick) => Ok(()),
            range => Err(GameplayError::Snapshot(format!("tick {tick} is not in the history {range:?}"))),
        }
    }

    /// Goes to `from` and plays on to `to` with what the ticks were given, and shows each tick from `from` on to `seen`.
    /// Only for [`unheard`](Self::unheard).
    pub(super) fn play(
        &mut self,
        world: &mut World,
        from: u64,
        to: u64,
        seen: &mut dyn FnMut(u64, &World),
    ) -> Result<(), GameplayError> {
        let missing = || GameplayError::Snapshot(format!("nothing leads to tick {from}"));
        let first = self.ring().last_whole(from).ok_or_else(missing)?.tick;
        for tick in first..=to {
            let entry = self.ring().get(tick).ok_or_else(missing)?;
            match entry.whole.clone().filter(|_| tick == first || entry.is_new) {
                Some(whole) => {
                    self.restore_whole(world, &whole)?;
                    self.set_sounds(whole.sounds.clone());
                }
                None => {
                    let given = entry.given.clone();
                    self.play_tick(world, &given)?;
                }
            }
            if tick >= from {
                seen(tick, world);
            }
        }
        Ok(())
    }

    /// Does the tick after the one the game is at, as it was the first time.
    pub(super) fn play_tick(&mut self, world: &mut World, given: &Given) -> Result<(), GameplayError> {
        self.play_sounds(world);
        for &dt in &given.updates {
            world.update(dt);
        }
        let tick = self.tick() + 1;
        // One that isn't in here goes on, however fast it is this time.
        let ends = given.ends.iter().map(|&(task, computed)| (task, (tick, computed))).collect();
        let before = self.vm_mut().set_task_ends(Some(ends));
        let ran = self.step(world, given.dt, &given.input);
        self.vm_mut().set_task_ends(before);
        ran.map_err(|fault| GameplayError::Script(fault.to_string()))
    }

    /// Goes back to the end of `tick`, with what an editor has given the scripts since. A tick that failed begins there once
    /// more, and whoever put a value right that made it fail wants it with that.
    pub(super) fn rewind_with_edits(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let given = given_to(world);
        let pictures = world.take_passes().updates;
        self.rewind_to_tick(world, tick)?;
        for dt in pictures {
            world.update(dt);
        }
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
        self.reachable(target)?;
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
