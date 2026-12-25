//! States of a game that whoever makes it keeps under a name and goes back to, however long ago they were.
//!
//! They have nothing to do with what a game saves for its player, see [`saves`](super::saves). A state is a whole one as in
//! the history, and it stays when the history has forgotten that tick. It belongs to this run of the program and to the
//! scene that it was made in.
use super::*;
use crate::gameplay::ring::forget_happenings;
use crate::scene2d::EditedByHand;

/// What there is to know about a state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedState {
    pub name: String,
    /// The game is at the end of this tick after it is loaded.
    pub tick: u64,
    /// The file of its scene.
    pub scene: String,
    /// About how much memory it takes. It may share some of it with the history and with other states.
    pub bytes: usize,
    /// When it was made, in milliseconds since 1970.
    pub made: u64,
}

#[derive(Clone)]
struct Kept {
    told: SavedState,
    /// Whether the ticks of the history lead through it. They don't once the game went back to before it and on from there.
    is_on_the_way: bool,
    /// Which of the scenes of this run it belongs to. One that begins again is another one.
    visit: u64,
    whole: Rc<Whole>,
    /// What the ticks were given that lead from there to the state.
    ticks: Vec<Given>,
    /// Of the history when it was made, see [`doubts`](super::super::ring::Ring::doubts).
    doubts: u32,
    /// The pictures and the input of the tick that ran when it was made, which come once more after it is loaded. So the
    /// game stops at the same breakpoint again.
    next: Option<(Vec<f32>, TickInput)>,
}

#[derive(Default)]
pub(super) struct States {
    /// Whether anybody may make them.
    pub are_on: bool,
    kept: Vec<Kept>,
    /// The names of those that are made when the tick ends that a debugger holds.
    wanted: Vec<String>,
    /// Whether those were made since somebody last asked, or came to nothing.
    is_news: bool,
    visit: u64,
    /// What the next tick is given in place of what the player does.
    next: Option<TickInput>,
}

impl States {
    /// Another scene begins.
    pub fn next_scene(&mut self) {
        self.visit += 1;
        self.next = None;
        self.is_news |= !self.wanted.is_empty();
        self.wanted.clear();
    }

    /// The game has played `tick` now, whatever came there before.
    pub fn note_tick(&mut self, tick: u64) {
        for kept in self.kept.iter_mut().filter(|kept| kept.told.tick >= tick) {
            kept.is_on_the_way = false;
        }
    }
}

fn refused(why: impl Into<String>) -> GameplayError {
    GameplayError::Snapshot(why.into())
}

impl GameplayHost {
    /// Whether states can be kept with [`save_state`](Self::save_state). Without this they can't.
    pub fn allow_states(&mut self, on: bool) {
        self.states.are_on = on;
        if !on {
            self.states.kept.clear();
            self.states.wanted.clear();
        }
    }

    /// Keeps the game as it is now under `name`, in place of one that has the name already.
    ///
    /// While a debugger or a mistake holds the game in the middle of a tick, it is kept as it was before that tick, which
    /// needs the history. Without one, or with one that no longer leads there, a debugger's state is made when the tick is
    /// over, and this gives `None`.
    pub fn save_state(&mut self, world: &mut World, name: &str) -> Result<Option<SavedState>, GameplayError> {
        self.states_allowed()?;
        let name = name.trim();
        if name.is_empty() {
            return Err(refused("a state needs a name"));
        }
        if self.last.is_some() {
            return Err(refused("the scene is ending, and a state can't be made of that"));
        }
        self.ring.note_arrivals(world);
        let before = self.tick().saturating_sub(1);
        let is_known = self.reachable(before).is_ok() && self.ring.leads_to(before);
        if self.is_stopped() && !is_known {
            if !self.states.wanted.iter().any(|wanted| wanted == name) {
                self.states.wanted.push(name.to_owned());
            }
            return Ok(None);
        }
        let made = self.state_of_now(world, name)?;
        let told = made.told.clone();
        self.take_state(made);
        Ok(Some(told))
    }

    /// Makes the game what it was when the state was kept, and forgets the history, which leads elsewhere. Scripts that were
    /// saved since then take the place of those it ran, as they do in a game that goes on.
    ///
    /// If something is wrong with it the game stays as it is. What the game saves for its player stays in memory from now
    /// on, or trying out an old state would cost them what they have reached.
    pub fn load_state(&mut self, world: &mut World, name: &str) -> Result<SavedState, GameplayError> {
        self.exchange_state(world, name, None)
    }

    /// [`load_state`](Self::load_state) that keeps the game as it is now as the state `keep`, in place of one that is called
    /// that. If it can't be kept nothing is loaded.
    pub fn exchange_state(&mut self, world: &mut World, name: &str, keep: Option<&str>) -> Result<SavedState, GameplayError> {
        self.states_allowed()?;
        let kept = self.states.kept.iter().find(|kept| kept.told.name == name.trim()).cloned();
        let kept = kept.ok_or_else(|| refused(format!("there is no state \"{}\"", name.trim())))?;
        if self.last.is_some() {
            return Err(refused("the scene is ending, and no state can be loaded into that"));
        }
        if let Some(why) = self.why_not(&kept) {
            return Err(refused(why));
        }
        let keep = keep.map(str::trim);
        if keep == Some("") {
            return Err(refused("a state needs a name"));
        }
        self.ring.note_arrivals(world);
        let is_doubtful = !kept.ticks.is_empty() && kept.doubts != self.ring.doubts();
        let now = self.state_of_now(world, keep.unwrap_or_default());
        let kept_now = match (keep, &now) {
            (Some(_), Ok(now)) => Some(now.clone()),
            (Some(_), Err(why)) => return Err(refused(format!("the game as it is now can't be kept: {why}"))),
            (None, _) => None,
        };
        self.write_open_saves()?;
        let loaded = self.put_state(world, &kept).and_then(|()| self.run_newest(world));
        if let Err(why) = loaded {
            return Err(match now.and_then(|now| self.put_state(world, &now)) {
                Ok(()) => why,
                Err(worse) => refused(format!("{why}, and the game couldn't be put back either: {worse}")),
            });
        }
        if is_doubtful {
            self.say(format!(
                "the state \"{}\" was made in the middle of a second that is played again for it, and since then something was loaded or ticks came out another way. So the game may not be exactly what it was",
                kept.told.name
            ));
        }
        self.states.wanted.clear();
        if let Some(now) = kept_now {
            self.take_state(now);
        }
        if self.recording {
            self.ring.clear();
            world.note_passes(true);
            let input = self.last_input.clone();
            self.record(world, &input)?;
            // This is the first tick now, with all that has changed since.
            world.resources.remove::<EditedByHand>();
            for other in &mut self.states.kept {
                other.is_on_the_way = other.told == kept.told;
            }
        }
        if self.saves.hold() {
            self.say("A state was loaded, so the game writes no saves until it is started again.".into());
        }
        Ok(kept.told)
    }

    /// Whether there was one.
    pub fn delete_state(&mut self, name: &str) -> bool {
        let before = self.states.kept.len();
        self.states.kept.retain(|kept| kept.told.name != name.trim());
        self.states.kept.len() < before
    }

    /// All there are, the oldest first.
    pub fn states(&self) -> impl Iterator<Item = &SavedState> {
        self.states.kept.iter().map(|kept| &kept.told)
    }

    /// The names of the states that are made when the tick is over which a debugger holds.
    pub fn wanted_states(&self) -> impl Iterator<Item = &str> {
        self.states.wanted.iter().map(String::as_str)
    }

    /// Whether [`wanted_states`](Self::wanted_states) were made since the last call, or came to nothing.
    pub fn take_states_news(&mut self) -> bool {
        std::mem::take(&mut self.states.is_news)
    }

    /// Why the state can't be loaded into the scene that runs, if that is known. Whether the scripts as they are now can go on
    /// from it shows when it is loaded.
    pub fn refuses_state(&self, name: &str) -> Option<String> {
        self.why_not(self.states.kept.iter().find(|kept| kept.told.name == name)?)
    }

    fn why_not(&self, kept: &Kept) -> Option<String> {
        if kept.visit == self.states.visit {
            return None;
        }
        let (name, then, now) = (&kept.told.name, &kept.told.scene, self.scene_name());
        Some(match *then == now {
            true => format!("the scene {now} has begun anew since \"{name}\" was made, which belongs to the time before"),
            false => format!("\"{name}\" was made in {then}, and the game is in {now}"),
        })
    }

    /// Whether the history has the tick of the state, and leads through it.
    pub fn state_in_history(&self, name: &str) -> bool {
        let kept = self.states.kept.iter().find(|kept| kept.told.name == name);
        kept.is_some_and(|kept| {
            kept.is_on_the_way && kept.visit == self.states.visit && self.reachable(kept.told.tick).is_ok()
        })
    }

    /// Gives a state another name.
    pub fn rename_state(&mut self, name: &str, new: &str) -> Result<SavedState, GameplayError> {
        let (name, new) = (name.trim(), new.trim());
        if new.is_empty() {
            return Err(refused("a state needs a name"));
        }
        if name != new && self.states.kept.iter().any(|kept| kept.told.name == new) {
            return Err(refused(format!("there is a state \"{new}\" already")));
        }
        let kept = self.states.kept.iter_mut().find(|kept| kept.told.name == name);
        let kept = kept.ok_or_else(|| refused(format!("there is no state \"{name}\"")))?;
        kept.told.name = new.to_owned();
        Ok(kept.told.clone())
    }

    fn states_allowed(&self) -> Result<(), GameplayError> {
        match self.states.are_on {
            true => Ok(()),
            false => Err(refused("this game keeps no states, its settings say `states: false`")),
        }
    }

    fn scene_name(&self) -> String {
        self.assets.as_ref().map_or_else(String::new, |assets| assets.name().to_owned())
    }

    fn take_state(&mut self, made: Kept) {
        match self.states.kept.iter_mut().find(|kept| kept.told.name == made.told.name) {
            Some(kept) => *kept = made,
            None => self.states.kept.push(made),
        }
    }

    fn state_of_now(&mut self, world: &World, name: &str) -> Result<Kept, GameplayError> {
        let is_held = self.is_stopped() || self.fault.is_some();
        let (tick, whole, ticks, next) = if is_held {
            let tick = self.tick().saturating_sub(1);
            self.reachable(tick).map_err(|_| refused("the game stands in the middle of a tick, and without a history nobody knows how it began"))?;
            if !self.ring.leads_to(tick) {
                return Err(refused("the game stands in the middle of a tick, and its history can't be played again exactly, so nobody knows how it began"));
            }
            let missing = || refused(format!("nothing leads to tick {tick}"));
            let first = self.ring.last_whole(tick).ok_or_else(missing)?;
            let whole = first.whole.clone().ok_or_else(missing)?;
            let ticks = (first.tick + 1..=tick).filter_map(|tick| Some(self.ring.get(tick)?.given.clone())).collect();
            let pictures = world.passes().map_or_else(Vec::new, |passes| passes.updates.clone());
            (tick, whole, ticks, Some((pictures, self.last_input.clone())))
        } else {
            let next = self.states.next.clone().map(|input| (Vec::new(), input));
            (self.tick(), Rc::new(self.capture(world)?), Vec::new(), next)
        };
        let made = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
        let told = SavedState { name: name.to_owned(), tick, scene: self.scene_name(), bytes: whole.bytes(None), made };
        Ok(Kept { told, is_on_the_way: self.recording, visit: self.states.visit, whole, ticks, doubts: self.ring.doubts(), next })
    }

    fn put_state(&mut self, world: &mut World, kept: &Kept) -> Result<(), GameplayError> {
        world.resources.remove::<EditedByHand>();
        forget_happenings(world);
        self.restore_whole(world, &kept.whole)?;
        if kept.next.is_none() {
            // What was asked for and not heard yet.
            self.set_sounds(kept.whole.sounds.clone());
        }
        if !kept.ticks.is_empty() {
            self.unheard(world, |host, world| {
                host.set_sounds(kept.whole.sounds.clone());
                kept.ticks.iter().try_for_each(|given| host.play_tick(world, given))?;
                host.take_sounds();
                host.land(world)
            })?;
            self.look_again()?;
        }
        let (pictures, input) = kept.next.clone().unzip();
        for dt in pictures.unwrap_or_default() {
            world.update(dt);
        }
        self.states.next = input;
        Ok(())
    }

    /// What the next tick is given after a state was loaded that stood in the middle of it.
    pub(super) fn input_of_state(&mut self) -> Option<TickInput> {
        if self.is_quiet() { None } else { self.states.next.take() }
    }

    /// For somebody who only looks at what was.
    pub(in crate::gameplay) fn swap_input_of_state(&mut self, input: Option<TickInput>) -> Option<TickInput> {
        std::mem::replace(&mut self.states.next, input)
    }

    /// Makes the states that had to wait for the end of a tick.
    pub(super) fn make_wanted_states(&mut self, world: &World) {
        if self.states.wanted.is_empty() || self.is_quiet() {
            return;
        }
        self.states.is_news = true;
        for name in std::mem::take(&mut self.states.wanted) {
            match self.state_of_now(world, &name) {
                Ok(made) => self.take_state(made),
                Err(why) => self.say(format!("the state \"{name}\" could not be made: {why}")),
            }
        }
    }
}
