//! The history of a game that can go back in time.
//!
//! Every so many ticks it keeps the game as a whole ([`Whole`]): the world ([`KeptWorld`]), the VM checkpoint (heap,
//! behaviour instances, suspended coroutines) and the host's own bookkeeping. Of the ticks between it only knows what they
//! were given: the input, how long the pictures before them were, and which `thread func` ended in them. Whoever goes back
//! to one of those gets the whole state before it, and the ticks from there on are played again, unseen and unheard.
//!
//! What a tick can't be played again across is kept as a whole, wherever it comes: an editor's change, other scripts, or a
//! value set in the debugger. A model that is loaded in the middle of the game is there for the ticks before it too when they
//! are played again, and was not when they ran. So of those only the whole states are shown.
//!
//! Whole states share with the one before what didn't change. That goes for the program, for pictures, fonts, maps and
//! sounds, and for the entities that nothing happened to.

use std::{collections::VecDeque, rc::Rc, time::Duration};

use hidl_runtime::{
    TaskId,
    vm::{Checkpoint, LineCount, Reach},
};
use horizon_hidl::Value;
use horizon_scene::{EntityId, KeptWorld, Passes, World, shelf::Shelf};
use web_time::Instant;

use crate::{components2d::Hit2DEvent, nature::Happenings, scene2d::EditedByHand};

use super::binding::ScriptBinding;
use super::host::{
    GameplayError, GameplayHost, KeptState, Named, PICTURES, ReloadReport, ScriptFault, ScriptSource, SoundRequest, TickInput,
};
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
/// What a tick may take longer when it is kept as a whole. When it takes more, whole states come less often, so that the
/// game doesn't stumble every second, and going back takes longer.
const SHORT: Duration = Duration::from_millis(2);
/// So many times less often at most.
const SELDOM: f64 = 5.0;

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
    pub(super) named: Named,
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
    /// Of a whole one, whether the ticks after it were played again once and led to the next one.
    is_checked: bool,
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
        Self { tick, given, whole: None, is_new: false, is_checked: false, own: 0, all: 0, lines, poses: Vec::new() }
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
    /// Whether whole states come at that distance however long anything takes.
    is_steady: bool,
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
    /// The game as it was when somebody first went back from the last tick, and the pictures since that tick.
    end: Option<(u64, Vec<f32>, Rc<Whole>)>,
    /// The first tick that was another one when it was played again. From then on only whole states are shown.
    differs: Option<u64>,
    /// Something was loaded after the ticks before this one, so of those only the whole ones are shown.
    exact_from: u64,
    /// How often one of the last two changed for the worse, over the whole run.
    doubts: u32,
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
            is_steady: false,
            began: None,
            played: Duration::ZERO,
            cost: Duration::ZERO,
            pace: HistoryPace::default(),
            counted: None,
            counts: Default::default(),
            is_touched: false,
            end: None,
            differs: None,
            exact_from: 0,
            doubts: 0,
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
        (self.end, self.differs, self.exact_from) = (None, None, 0);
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
        if self.get(tick - 1).is_none() || self.is_touched {
            return true;
        }
        let since = tick - last.tick;
        if self.is_steady {
            return since >= self.every;
        }
        let seldom = seldom(self.cost);
        since as f64 >= self.every as f64 * seldom
            || (self.played >= LONGEST.mul_f64(seldom) && self.played >= self.cost * WORTH)
    }

    /// Whether playing leads to `tick` as it was, as far as anybody knows.
    pub fn is_exact(&self, tick: u64) -> bool {
        self.differs.is_none() && tick >= self.exact_from
    }

    /// The tick that a jump to `tick` leads to.
    fn shown(&self, tick: u64) -> u64 {
        if self.is_exact(tick) || self.end_at(tick).is_some() {
            return tick;
        }
        self.last_whole(tick).map_or(tick, |entry| entry.tick)
    }

    /// The first tick from `tick` on that a jump can lead to.
    fn next_shown(&self, tick: u64) -> Option<u64> {
        (tick..=self.entries.back()?.tick).find(|&tick| self.shown(tick) == tick)
    }

    /// The game as it was left in the last tick, if that is `tick`.
    fn end_at(&self, tick: u64) -> Option<&Rc<Whole>> {
        self.end.as_ref().filter(|(at, ..)| *at == tick).map(|(.., whole)| whole)
    }

    /// Notes what was loaded since the last tick, and is there from now on whichever tick is played again.
    pub(super) fn note_arrivals(&mut self, world: &World) {
        if world.passes().is_some_and(|passes| passes.is_given)
            && let Some(from) = self.entries.back().map(|last| last.tick + 1)
            && self.exact_from != from
        {
            self.exact_from = from;
            self.doubts += 1;
        }
    }

    /// Notes that `tick` was another one when it was played again, or failed.
    fn note_difference(&mut self, tick: u64) {
        if self.differs.is_none() {
            self.differs = Some(tick);
            self.doubts += 1;
        }
    }

    /// Whether the whole state up to `tick` and the ticks after it lead there, as far as anybody knows.
    pub fn leads_to(&self, tick: u64) -> bool {
        self.is_exact(tick) || self.last_whole(tick).is_some_and(|entry| entry.tick == tick)
    }

    /// Ticks that somebody has put by lead where they did as long as this is the same.
    pub fn doubts(&self) -> u32 {
        self.doubts
    }

    /// Whether the ticks from the last whole state up to `tick` are known to come out the same again.
    fn is_checked(&self, tick: u64) -> bool {
        self.last_whole(tick).is_some_and(|entry| entry.is_checked)
    }

    fn set_checked(&mut self, tick: u64) {
        let whole = self.last_whole(tick).map(|entry| entry.tick);
        if let Some(entry) = whole.and_then(|tick| self.get_mut(tick)) {
            entry.is_checked = true;
        }
    }

    /// The first whole state from `tick` on.
    fn next_whole(&self, tick: u64) -> Option<&RingEntry> {
        self.entries.range(self.at(tick)?..).find(|entry| entry.whole.is_some())
    }

    /// Makes a whole state of the last tick that was pushed.
    pub fn make_whole(&mut self, whole: Whole, took: Duration) {
        let Some(at) = self.entries.len().checked_sub(1) else { return };
        let before = self.entries.iter().take(at).rev().find_map(|entry| entry.whole.clone());
        let entry = &mut self.entries[at];
        (entry.all, entry.own) = (whole.bytes(None), whole.bytes(before.as_deref()));
        entry.whole = Some(Rc::new(whole));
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
        if self.end.take().is_some() {
            // The ticks before this one may have been compared with that, and nobody has compared those that come now.
            self.uncheck_last();
        }
        // How long a tick is comes with the first one, and the next whole state may be a second away.
        if let Some(window) = self.window
            && entry.given.dt > 0.0
        {
            self.capacity = ((window.as_secs_f64() / f64::from(entry.given.dt)).ceil() as usize).max(2);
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

    /// How long the game was played from the oldest tick one can go to until the newest.
    fn held(&self) -> Duration {
        let ticks = self.range().map_or(0, |(first, last)| last - first);
        let length = self.entries.back().map_or(0.0, |entry| f64::from(entry.given.dt));
        Duration::try_from_secs_f64(ticks as f64 * length).unwrap_or_default()
    }

    pub fn truncate_after(&mut self, tick: u64) {
        // What comes next runs with all that is loaded, from a tick that is there.
        self.exact_from = self.exact_from.min(tick);
        if self.entries.back().is_none_or(|last| last.tick <= tick) {
            return;
        }
        while self.entries.back().is_some_and(|e| e.tick > tick) {
            self.entries.pop_back();
        }
        self.end = None;
        self.uncheck_last();
    }

    /// Others come after the last whole state now.
    fn uncheck_last(&mut self) {
        if let Some(last) = self.entries.iter_mut().rev().find(|entry| entry.whole.is_some()) {
            last.is_checked = false;
        }
    }
}

/// How many times less often whole states come than usual, if one takes `cost`.
fn seldom(cost: Duration) -> f64 {
    (cost.as_secs_f64() / SHORT.as_secs_f64()).clamp(1.0, SELDOM)
}

/// What the history costs, over about a second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryPace {
    /// How many ticks were played.
    pub ticks_a_second: u32,
    /// How long it took to keep a tick. Most take next to nothing, and about one in sixty is kept as a whole.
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
    /// Whether there is a history at all. Without one the rest says nothing.
    pub is_kept: bool,
    /// About how much memory the history takes, and how much it may.
    pub bytes: usize,
    pub limit: usize,
    /// How long ago the oldest tick may be, if that is what was asked for.
    pub window: Option<Duration>,
    /// How long ago it is.
    pub held: Duration,
    /// Nothing until the first second is over.
    pub pace: HistoryPace,
    /// The first tick that was another one when it was played again. One can only go to the whole states then.
    pub differs: Option<u64>,
    /// The first tick that nothing was loaded after. Of those before it one can only go to the whole states.
    pub exact_from: u64,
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

/// The game goes on from another time, where the steps and splashes of this one haven't happened.
pub(super) fn forget_happenings(world: &mut World) {
    if let Some(all) = world.resources.get_mut::<Happenings>() {
        all.forget();
    }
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

    /// Keeps a whole state every so many ticks, however long anything takes. For tests and for whoever compares two runs.
    #[doc(hidden)]
    pub fn keep_whole_every(&mut self, ticks: u64) {
        (self.ring_mut().every, self.ring_mut().is_steady) = (ticks.max(1), true);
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
            is_kept: self.recording,
            bytes: self.ring().bytes(),
            limit: self.ring().limit,
            window: self.ring().window,
            held: self.ring().held(),
            pace: self.ring().pace,
            differs: self.ring().differs,
            exact_from: self.ring().exact_from,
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
            // Where only whole states are shown, a step goes to the next one. Behind the last the tick runs anew.
            if let Some(shown) = self.ring().next_shown(next) {
                return self.rewind_to_tick(world, shown);
            }
        }
        self.step(world, dt, known.as_deref().unwrap_or(input))
            .map_err(|fault| GameplayError::Script(fault.to_string()))
    }

    /// Puts the world and the scripts exactly as they were at the end of `tick`, without what an editor has changed since.
    ///
    /// The first time that ticks are played again for it, they are played on to the next whole state and compared with it.
    /// If they lead elsewhere, nobody can know what the ticks between really were. The scripts' output says so, and from
    /// then on this goes to the last whole state up to `tick`. It does the same for the ticks before something was loaded.
    ///
    /// If playing the ticks up to it again fails, the game is at the last whole state before it, and the error says so.
    pub fn rewind_to_tick(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        self.reachable(tick)?;
        self.ring_mut().note_arrivals(world);
        let shown = self.ring().shown(tick);
        if shown != tick {
            self.tell_coarse(tick);
        }
        self.go_to(world, shown)?;
        // It may have turned out only now that nobody can know what it was.
        let is_known = shown != tick || self.ring().is_exact(tick);
        if is_known { Ok(()) } else { self.go_to(world, self.ring().shown(tick)) }
    }

    /// Says why a jump leads to another tick than the one asked for.
    fn tell_coarse(&mut self, tick: u64) {
        let from = self.ring().exact_from;
        if tick < from && !self.is_quiet() {
            self.say(format!(
                "a model was loaded while the game ran, and the ticks before {from} can't be played again without it. Of those only whole states can be shown, about one a second"
            ));
        }
    }

    /// [`rewind_to_tick`](Self::rewind_to_tick) for whoever has no use for another tick.
    pub(super) fn rewind_exactly(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        self.reachable(tick)?;
        self.ring_mut().note_arrivals(world);
        if self.ring().shown(tick) == tick {
            self.rewind_to_tick(world, tick)?;
            if self.tick() == tick {
                return Ok(());
            }
        }
        Err(GameplayError::Snapshot(format!("nobody knows exactly what tick {tick} was, and this is tick {}", self.tick())))
    }

    /// Goes to `tick`, by playing even if that is known to lead elsewhere. That is good enough to run a tick once more that
    /// failed.
    pub(super) fn go_to(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        self.reachable(tick).or_else(|error| match self.ring().get(tick) {
            Some(entry) if entry.whole.is_some() => Ok(()),
            _ => Err(error),
        })?;
        forget_happenings(world);
        self.ring_mut().note_arrivals(world);
        self.note_end(world);
        let is_edited = world.resources.remove::<EditedByHand>().is_some();
        // One step forward in the history needs no way back first.
        let is_next = tick == self.tick() + 1
            && !(is_edited || self.is_stopped() || self.fault().is_some() || self.ring().is_touched)
            && world.passes() == Some(&Passes::default())
            && self.ring().get(self.tick()).is_some()
            && (self.ring().is_checked(tick) || !self.ring().is_exact(tick));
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
        let left = self.ring().end_at(tick).filter(|_| !self.ring().is_exact(tick)).map(|whole| (tick, whole.clone()));
        let last = || self.ring().last_whole(tick).and_then(|entry| Some((entry.tick, entry.whole.clone()?)));
        let Some((from, whole)) = left.or_else(last) else {
            return Err(GameplayError::Snapshot(format!("nothing leads to tick {tick}")));
        };
        if from == tick {
            self.ring_mut().asked = whole.sounds.clone();
            return self.restore_whole(world, &whole);
        }
        let ran = self.unheard(world, |host, world| {
            host.play_ticks(world, tick, tick, &mut |_, _, _| ())?;
            let asked = host.take_sounds();
            host.land(world)?;
            host.check_from(world, tick)?;
            host.ring_mut().asked = asked;
            Ok(())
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
    pub(super) fn play_ticks(
        &mut self,
        world: &mut World,
        from: u64,
        to: u64,
        seen: &mut dyn FnMut(&Self, u64, &World),
    ) -> Result<(), GameplayError> {
        let missing = || GameplayError::Snapshot(format!("nothing leads to tick {from}"));
        let first = self.ring().last_whole(from).ok_or_else(missing)?.tick;
        for tick in first..=to {
            if tick == first {
                let whole = self.ring().get(first).and_then(|entry| entry.whole.clone()).ok_or_else(missing)?;
                self.restore_whole(world, &whole)?;
                self.set_sounds(whole.sounds.clone());
            } else {
                self.play_layer(world, tick)?;
            }
            if tick >= from {
                seen(self, tick, world);
            }
        }
        Ok(())
    }

    /// Plays `tick`, which is the next one. If it is kept as a whole the game is that afterwards.
    fn play_layer(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let ran = self.try_play_on(world, tick);
        if ran.is_err() && self.ring().is_exact(tick) {
            // It didn't fail the first time.
            self.ring_mut().note_difference(tick);
        }
        ran
    }

    fn try_play_on(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let missing = || GameplayError::Snapshot(format!("nothing leads to tick {tick}"));
        let entry = self.ring().get(tick).ok_or_else(missing)?;
        let (given, whole, is_new) = (entry.given.clone(), entry.whole.clone(), entry.is_new);
        let Some(whole) = whole else { return self.play_tick(world, &given) };
        // What came in from outside no tick leads to.
        if is_new || self.ring().is_checked(tick - 1) || !self.ring().is_exact(tick - 1) {
            self.restore_whole(world, &whole)?;
        } else {
            self.play_tick(world, &given)?;
            self.compare(world, &whole, tick)?;
        }
        self.set_sounds(whole.sounds.clone());
        Ok(())
    }

    /// Whether the game is now what it was in `tick`, which it is in any case afterwards.
    fn compare(&mut self, world: &mut World, was: &Whole, tick: u64) -> Result<(), GameplayError> {
        self.land(world)?;
        let played = self.capture(world)?;
        // With one shelf open for both, a picture, a font or a map that both of them have is a number and isn't written out.
        let mut is_same = Shelf::fill(|| self.becomes_the_same(world, was)).0?;
        if !is_same {
            // Something that was made anew has another number, such as a map that a script painted, and can still be the same.
            self.restore_whole(world, &played)?;
            is_same = self.becomes_the_same(world, was)?;
        }
        if is_same {
            self.ring_mut().set_checked(tick - 1);
        } else {
            self.ring_mut().note_difference(tick);
        }
        Ok(())
    }

    /// Goes back to `was` and gives whether the game was that already.
    fn becomes_the_same(&mut self, world: &mut World, was: &Whole) -> Result<bool, GameplayError> {
        let here = self.state_digest(world)?;
        self.restore_whole(world, was)?;
        Ok(here == self.state_digest(world)?)
    }

    /// Plays on from `tick`, where the game is, to the next whole state, unless that was done before, and comes back.
    /// Only for [`unheard`](Self::unheard).
    pub(super) fn check_from(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        if self.ring().is_checked(tick) || !self.ring().is_exact(tick) {
            return Ok(());
        }
        let next = self.ring().next_whole(tick + 1).map(|entry| (entry.tick, entry.is_new));
        let last = self.ring().range().map_or(tick, |(_, last)| last);
        let end = self.ring().end.clone().filter(|(at, ..)| *at == last && next.is_none());
        let to = match (next, &end) {
            (Some((at, false)), _) => at,
            // There is nothing to compare the ticks before a change from outside with, but they can still fail.
            (Some((at, true)), _) => at - 1,
            (None, Some(_)) => last,
            (None, None) => return Ok(()),
        };
        let here = self.capture(world)?;
        let ran = (tick + 1..=to).try_for_each(|tick| self.play_layer(world, tick));
        match (ran, end) {
            // That is noted already.
            (Err(_), _) => {}
            (Ok(()), Some((_, pictures, was))) => {
                pictures.iter().for_each(|&dt| world.update(dt));
                self.compare(world, &was, last)?;
            }
            (Ok(()), None) => self.ring_mut().set_checked(tick),
        }
        self.restore_whole(world, &here)
    }

    /// Whoever leaves the last tick keeps the game as it is, to compare the ticks up to it with that. When it is known that
    /// they lead elsewhere the tick becomes a whole state, or there would be no way back to it.
    pub(super) fn note_end(&mut self, world: &mut World) {
        if self.is_quiet() {
            return;
        }
        let tick = self.tick();
        let ring = self.ring();
        let is_last = ring.range().is_some_and(|(_, last)| last == tick) && ring.get(tick).is_some_and(|entry| entry.whole.is_none());
        let is_known = ring.end.as_ref().is_some_and(|(at, ..)| *at == tick);
        let is_changed = ring.is_touched
            || self.is_stopped()
            || self.fault().is_some()
            || world.resources.contains::<EditedByHand>()
            || world.passes().is_none_or(|passes| passes.fixed > 0);
        if !is_last || is_known || is_changed {
            return;
        }
        if !ring.is_exact(tick) || world.passes().is_some_and(|passes| passes.updates.len() > 10 * PICTURES) {
            // Without it the last whole state has to do, as before.
            let _ = self.keep_changed(world);
            return;
        }
        let pictures = world.passes().map_or_else(Vec::new, |passes| passes.updates.clone());
        if let Ok(whole) = self.capture(world) {
            self.ring_mut().end = Some((tick, pictures, Rc::new(whole)));
        }
    }

    /// Says once that the past can't be shown exactly.
    pub(super) fn tell_difference(&mut self) {
        if let Some(tick) = self.ring().differs.filter(|_| !self.is_quiet()) {
            self.say(format!(
                "tick {tick} was another one when it was played again, so nobody knows what the ticks before it really were. From now on only whole states can be shown, about one a second"
            ));
        }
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
        // What the scripts send has been sent the first time.
        let reach = self.vm_mut().set_reach(Reach::Machine);
        let ran = self.step(world, given.dt, &given.input);
        self.vm_mut().set_reach(reach);
        self.vm_mut().set_task_ends(before);
        ran.map_err(|fault| GameplayError::Script(fault.to_string()))
    }

    /// Goes back to the end of `tick`, with what an editor has given the scripts since. A tick that failed begins there once
    /// more, and whoever put a value right that made it fail wants it with that.
    pub(super) fn rewind_with_edits(&mut self, world: &mut World, tick: u64) -> Result<(), GameplayError> {
        let given = given_to(world);
        let pictures = world.take_passes().updates;
        self.go_to(world, tick)?;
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
    /// Stops counting when nobody asked for a while. A debugger that counts too has its numbers from the same place.
    pub(super) fn forget_lines(&mut self) {
        if self.lines_watched.is_some_and(|asked| asked.elapsed() > WATCH) && !self.is_counted() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_states_that_take_long_come_less_often() {
        let after = |milliseconds: f64| seldom(Duration::from_secs_f64(milliseconds / 1000.0));
        assert_eq!([after(0.0), after(2.0), after(4.0), after(500.0)], [1.0, 1.0, 2.0, 5.0]);
    }
}
