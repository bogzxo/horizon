//! Why something in a game is as it is: which line gave a value what it holds, and how a script came to fail.
//!
//! Both look into the recorded history. The tick in question is played once more, with somebody who looks on, and afterwards the
//! game is exactly what it was. So nobody has to have expected the question, and a game that is never asked pays nothing for it.

use std::{
    collections::VecDeque,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

use hidl_debug::dap::Guest;
use hidl_runtime::vm::{Frame, debug::{Observer, Sight}};
use serde_json::{Value as Json, json};

use super::outside::NamesBegin;
use super::*;
use crate::gameplay::ring::Given;

/// So many writes of one tick are kept, the last ones.
const WRITES: usize = 8;
/// How many functions of a call are named, and how many values of each.
const DEEPEST: usize = 12;
const VALUES: usize = 24;

/// A place in the scripts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: String,
    /// Counted from 1.
    pub line: usize,
    pub function: String,
}

/// A line that gave the value something else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The line first, then who called its function.
    pub places: Vec<Place>,
    pub before: String,
    pub after: String,
}

/// The tick in which a value became what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub tick: u64,
    pub before: String,
    pub after: String,
    /// In the order in which they happened. Empty when no script did it but the engine, such as physics or an animation.
    pub writes: Vec<Write>,
}

/// A tick in which a script failed. It is kept when the game goes on without the fault.
#[derive(Clone)]
pub(super) struct Crash {
    pub fault: ScriptFault,
    given: Given,
}

/// A function that ran when a script failed, with its variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stood {
    pub place: Place,
    pub values: Vec<(String, String)>,
}

/// How it went when the ticks before a crash were played again.
#[derive(Clone, Debug)]
pub struct Again {
    pub from: u64,
    /// The tick that failed the first time.
    pub crashed: u64,
    /// The last tick that went well.
    pub to: u64,
    pub fault: Option<ScriptFault>,
}

fn history(why: impl Into<String>) -> GameplayError {
    GameplayError::Snapshot(why.into())
}

/// What an expression comes to, or why it can't be said. Something that isn't there yet is a change as well when it comes.
fn told(answer: Result<Answered, String>) -> String {
    answer.map_or_else(|why| format!("({why})"), |answered| answered.text)
}

/// Looks at a value after every instruction.
struct Watcher {
    names: NamesBegin,
    question: Rc<Question>,
    value: String,
    /// The calls at the last instruction, and their program.
    calls: Vec<Frame>,
    program: Option<Arc<Program>>,
    /// How many instructions had run when the last call into the machine began.
    began: Arc<AtomicU64>,
    writes: VecDeque<Write>,
}

impl Watcher {
    fn places(&self) -> Vec<Place> {
        let Some(program) = &self.program else { return Vec::new() };
        let mir = program.mir();
        let place = |frame: &Frame| {
            // What only leads to another function is no code of a script, and nor is the prelude.
            let function = mir.functions.get(frame.function).filter(|_| !mir.only_leads(frame.function))?;
            let file = mir.files.get(function.source).filter(|file| file.path != PRELUDE_PATH)?;
            let sites = program.debug_info(frame.function)?;
            let start = sites.get(frame.pc as usize)?.span.start;
            let line = 1 + file.text.get(..start)?.matches('\n').count();
            Some(Place { path: file.path.clone(), line, function: function.name.clone() })
        };
        self.calls.iter().rev().filter_map(place).take(DEEPEST).collect()
    }
}

impl Observer for Watcher {
    fn before(&mut self, vm: &Vm) -> bool {
        let value = told(self.names.ask(vm, &self.question));
        if value != self.value {
            let before = std::mem::replace(&mut self.value, value);
            // Between two calls the engine did it.
            if self.began.load(Ordering::Relaxed) != vm.steps() {
                let places = self.places();
                if self.writes.len() == WRITES {
                    self.writes.pop_front();
                }
                self.writes.push_back(Write { places, before, after: self.value.clone() });
            }
        }
        // Out of a call only what called it goes on. That comes after the write.
        self.calls.clear();
        self.calls.extend_from_slice(vm.frames());
        if self.program.as_ref().is_none_or(|program| !Arc::ptr_eq(program, vm.shared_program())) {
            self.program = Some(vm.shared_program().clone());
        }
        false
    }
}

impl GameplayHost {
    /// The last tick up to `until` in which `question` came to something else than before, with the lines that did it. `None`
    /// if it was the same as far back as the history goes.
    pub fn last_change(&mut self, world: &mut World, question: Question, until: u64) -> Result<Option<Change>, GameplayError> {
        self.between_ticks()?;
        let (first, newest) = self.ring().range().ok_or_else(|| history("the game keeps no history"))?;
        let until = until.min(newest);
        let question = Rc::new(question);
        self.aside(world, |host, world| {
            // Backwards from one whole state to the one before, as the last change is the one that is wanted.
            let mut to = until;
            let (tick, before, after) = loop {
                if to <= first {
                    return Ok(None);
                }
                let from = host.ring().last_whole(to - 1).map_or(first, |entry| entry.tick);
                let (mut last, mut found) = (None::<String>, None);
                host.play_ticks(world, from, to, &mut |host, tick, _| {
                    let value = told(host.ask(&question));
                    if let Some(before) = last.replace(value.clone()).filter(|before| *before != value) {
                        found = Some((tick, before, value));
                    }
                })?;
                if let Some(found) = found {
                    break found;
                }
                to = from;
            };
            host.play_ticks(world, tick - 1, tick - 1, &mut |_, _, _| ())?;
            let given = host.ring().get(tick).map(|entry| entry.given.clone()).ok_or_else(|| history(format!("tick {tick} was not recorded")))?;
            let began = Arc::new(AtomicU64::new(u64::MAX));
            let watcher = Watcher {
                names: host.names_begin(),
                question: question.clone(),
                value: told(host.ask(&question)),
                calls: Vec::new(),
                program: None,
                began: began.clone(),
                writes: VecDeque::new(),
            };
            let all = vec![true; host.vm.program().mir().functions.len()];
            let sight = Sight { functions: all.into(), depth: usize::MAX, until: u64::MAX, before: None };
            host.stops.watched = Some(began);
            host.vm.debug_observe(Box::new(watcher), sight);
            // One that fails wrote what it wrote before that.
            let _ = host.play_tick(world, &given);
            host.stops.watched = None;
            let watcher = host.vm.debug_detach().map(|observer| observer as Box<dyn std::any::Any>);
            let watcher = watcher.and_then(|observer| observer.downcast::<Watcher>().ok());
            let writes = watcher.map(|watcher| watcher.writes.into()).unwrap_or_default();
            Ok(Some(Change { tick, before, after, writes }))
        })
    }

    /// Remembers how the game failed, for whoever asks when it goes on already.
    pub(super) fn note_crash(&mut self, fault: &ScriptFault) {
        if self.is_quiet() {
            return;
        }
        // Every tick is as long as the one before.
        let dt = self.ring().entries().next_back().map_or(1.0 / 60.0, |entry| entry.given.dt);
        let given = Given { dt, input: Rc::new(self.last_input().clone()), updates: self.stops.frames.clone(), ends: Vec::new() };
        self.crash = Some(Box::new(Crash { fault: fault.clone(), given }));
    }

    /// The last fault, also if it was repaired since.
    pub fn crash(&self) -> Option<&ScriptFault> {
        self.crash.as_ref().map(|crash| &crash.fault)
    }

    /// What was pressed in the ticks from `from` on, up to the one that failed. Only of those that the history has.
    pub fn pressed_before_crash(&self, from: u64) -> Vec<(u64, Rc<TickInput>)> {
        let Some(crash) = &self.crash else { return Vec::new() };
        let ticks = from..crash.fault.tick;
        let ticks = ticks.filter_map(|tick| Some((tick, self.ring().get(tick)?.given.input.clone())));
        ticks.chain([(crash.fault.tick, crash.given.input.clone())]).collect()
    }

    /// The functions that ran when a script failed, the innermost first, with what their variables held. The tick is played
    /// once more for it, by the scripts of that time.
    pub fn look_at_crash(&mut self, world: &mut World) -> Result<Vec<Stood>, GameplayError> {
        self.between_ticks()?;
        let crash = self.crash.clone().ok_or_else(|| history("no script has failed"))?;
        let before = crash.fault.tick.saturating_sub(1);
        self.reachable(before)?;
        self.aside(world, |host, world| {
            host.play_ticks(world, before, before, &mut |_, _, _| ())?;
            host.with_symbols(true)?;
            let mut guest = Guest::new(&mut host.vm, None, &[PRELUDE_PATH]).map_err(GameplayError::Reload)?;
            for command in ["initialize", "attach", "configurationDone"] {
                guest.receive(&mut host.vm, &json!({ "command": command, "arguments": {} }));
            }
            let others = host.stops.guest.replace(guest);
            let quiet = std::mem::replace(&mut host.stops.quiet, false);
            for &picture in &crash.given.updates {
                world.update(picture);
            }
            let ran = host.step(world, crash.given.dt, &crash.given.input);
            let stood = match host.is_stopped() {
                true => host.stood(),
                false => Err(history(match ran {
                    Ok(()) => "the tick failed, but not when it was played again".to_owned(),
                    Err(fault) => format!("nobody could look at it: {fault}"),
                })),
            };
            host.give_up_tick();
            host.stops.aside(&mut host.vm);
            host.stops.quiet = quiet;
            host.stops.guest = others;
            stood
        })
    }

    /// The calls of the script that stands still.
    fn stood(&mut self) -> Result<Vec<Stood>, GameplayError> {
        let mut ask = |command: &str, arguments: Json| -> Result<Json, GameplayError> {
            let guest = self.stops.guest.as_mut().ok_or_else(|| history("nobody looks"))?;
            guest.take_messages();
            guest.receive(&mut self.vm, &json!({ "command": command, "arguments": arguments }));
            let answer = guest.take_messages().into_iter().find(|message| message["type"] == "response");
            let mut answer = answer.ok_or_else(|| history("no answer"))?;
            match answer["success"] == true {
                true => Ok(answer["body"].take()),
                false => Err(history(answer["message"].as_str().unwrap_or("it was refused"))),
            }
        };
        let stack = ask("stackTrace", json!({ "threadId": 1, "levels": DEEPEST }))?;
        let text = |value: &Json| value.as_str().unwrap_or_default().to_owned();
        let mut stood = Vec::new();
        for frame in stack["stackFrames"].as_array().into_iter().flatten() {
            let scopes = ask("scopes", json!({ "frameId": frame["id"] }))?;
            let locals = ask("variables", json!({ "variablesReference": scopes["scopes"][0]["variablesReference"], "count": VALUES }));
            let locals = locals.unwrap_or_default();
            let values = locals["variables"].as_array().into_iter().flatten().map(|value| (text(&value["name"]), text(&value["value"])));
            stood.push(Stood {
                place: Place {
                    path: text(&frame["source"]["path"]),
                    line: frame["line"].as_u64().unwrap_or(0) as usize,
                    function: text(&frame["name"]),
                },
                values: values.collect(),
            });
        }
        Ok(stood)
    }

    /// Plays the ticks before the last crash again from `from` on, with `scripts` in place of those that failed and with the
    /// same inputs, and then `after` more in which nothing is pressed. If that goes well and with `keeps` it is the game from
    /// now on, otherwise nothing in it changes.
    pub fn try_again(&mut self, world: &mut World, from: u64, after: u32, scripts: &[ScriptSource], keeps: bool) -> Result<Again, GameplayError> {
        self.between_ticks()?;
        let crash = self.crash.clone().ok_or_else(|| history("no script has failed"))?;
        let crashed = crash.fault.tick;
        let from = from.min(crashed.saturating_sub(1));
        let recorded = |tick| self.ring().get(tick).map(|entry| entry.given.clone()).ok_or_else(|| history(format!("tick {tick} was not recorded")));
        let mut ticks: Vec<Given> = (from + 1..crashed).map(recorded).collect::<Result<_, _>>()?;
        let still = Given { input: Rc::default(), updates: Vec::new(), ends: Vec::new(), dt: crash.given.dt };
        ticks.push(crash.given);
        ticks.extend(std::iter::repeat_n(still, after as usize));
        let run = |host: &mut Self, world: &mut World| -> Result<Again, GameplayError> {
            if !scripts.is_empty() {
                host.reload_scripts(world, scripts)?;
            }
            let mut fault = None;
            for given in &ticks {
                for &picture in &given.updates {
                    world.update(picture);
                }
                if let Err(why) = host.step(world, given.dt, &given.input) {
                    fault = Some(why);
                    break;
                }
            }
            let to = fault.as_ref().map_or(host.tick(), |fault| fault.tick.saturating_sub(1));
            Ok(Again { from, crashed, to, fault })
        };
        // Tried beside the game first, so that one that fails again still stands where it failed.
        let tried = self.aside(world, |host, world| {
            host.rewind_exactly(world, from)?;
            run(host, world)
        })?;
        if !keeps || tried.fault.is_some() {
            return Ok(tried);
        }
        self.rewind_exactly(world, from)?;
        self.forget_saved(scripts);
        let sounds = self.take_sounds();
        let again = self.quietly(|host| {
            host.ring_mut().truncate_after(from);
            run(host, world)
        });
        self.catch_up_sounds(world, sounds);
        self.take_wishes();
        if again.as_ref().is_ok_and(|again| again.fault.is_none()) {
            self.crash = None;
        }
        again
    }
}
