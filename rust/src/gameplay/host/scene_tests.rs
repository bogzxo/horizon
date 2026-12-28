//! A test in a scene, `@scene(scenes.Level) test "the door opens" { … }`.
//!
//! To the compiler it is a behaviour whose only function has its name. Here it gets an entity of its own, which no scene has,
//! and its function is called at the end of the first tick, when the behaviours of the scene are there. The prelude notes when
//! it is through.

use std::collections::BTreeSet;

use hidl_compiler::tests;
use hidl_runtime::{TaskId, vm::Reason};

use super::*;

/// How long a tick waits for what a `thread func` works out. Ticks without a window go by so quickly that it would come much
/// later in the time of the game than it does for somebody who plays. One that takes longer listens to something for as long
/// as the game runs.
const WORK: Duration = Duration::from_secs(5);

/// How a test went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestEnd {
    Passed,
    Failed {
        why: String,
        /// The line of a script that is to blame, if there is one.
        at: Option<(String, usize)>,
    },
    /// Somebody ended it from outside, in this line.
    Stopped { at: Option<(String, usize)> },
}

pub(super) struct SceneTest {
    /// The behaviour that it is, and its function. That is its sentence as the script has it, with the quotes.
    name: String,
    /// Where the prelude notes that the test is through.
    is_over: Global,
    entity: Option<EntityId>,
    is_called: bool,
    /// Works that nobody waits for any more.
    left: BTreeSet<TaskId>,
    /// What went wrong in calls that no script waited for.
    unheard: Vec<String>,
}

impl SceneTest {
    pub(super) fn entity(&self) -> Option<EntityId> {
        self.entity
    }
}

impl GameplayHost {
    /// Runs the test with this sentence in the scene that begins next.
    pub fn run_test(&mut self, sentence: &str) -> Result<(), GameplayError> {
        let is_it = |behaviour: &&BehaviourDef| behaviour.def.test.is_some() && tests::sentence(&behaviour.name) == Some(sentence);
        let Some(name) = self.catalog.behaviours.iter().find(is_it).map(|behaviour| behaviour.name.clone()) else {
            return Err(GameplayError::Script(format!("there is no test in a scene that is called \"{sentence}\"")));
        };
        let is_over = prelude_globals(self.vm.program()).get("test_is_over").copied();
        let is_over = is_over.ok_or_else(|| GameplayError::Script("prelude lacks test_is_over".into()))?;
        self.test = Some(SceneTest { name, is_over, entity: None, is_called: false, left: BTreeSet::new(), unheard: Vec::new() });
        Ok(())
    }

    /// Gives the test its entity, in the first scene of the game.
    pub(super) fn place_test(&mut self, world: &mut World) {
        if let Some(test) = self.test.as_mut().filter(|test| test.entity.is_none()) {
            let entity = world.spawn(test.name.as_str());
            let _ = world.add(entity, ScriptBinding::new(test.name.as_str(), Vec::new()));
            test.entity = Some(entity);
        }
    }

    pub(super) fn call_test(&mut self) -> Result<(), Halt> {
        let Some(test) = self.test.as_ref().filter(|test| !test.is_called) else { return Ok(()) };
        let own = self.state.instances.iter().find(|instance| Some(instance.entity) == test.entity);
        let Some((instance, function)) = own.and_then(|own| Some((own, self.hears(own, &test.name)?))) else { return Ok(()) };
        let owner = (instance.id, instance.entity);
        let run = self.vm.program().lookup(PRELUDE_PATH, "run_test");
        let run = run.ok_or_else(|| self.host_fault(self.state.tick, Trap::OutOfBounds))?;
        if let Some(test) = &mut self.test {
            test.is_called = true;
        }
        self.enter("test", Some(owner), |vm| vm.call(run, &[Value::Closure(function)])).map(drop)
    }

    /// The input of a tick with what the test holds down. Before that it waits for the workers.
    pub(super) fn pressed_by_test(&mut self, input: &TickInput) -> Option<TickInput> {
        let test = self.test.as_mut()?;
        self.vm.wait_for_workers(WORK, &mut test.left);
        let heap = self.vm.heap_mut();
        let frame = heap.object(self.globals.input).ok()?;
        let table = |name: &str| match frame.get(name) {
            Some(&Value::Map(table)) => Some(table),
            _ => None,
        };
        let (pushed, tapped) = (table("_pushed")?, table("_tapped")?);
        let new: Vec<Text> = heap.map(tapped).ok()?.iter().map(|(action, _)| action.clone()).collect();
        let mut input = input.clone();
        for (action, value) in heap.map(pushed).ok()?.iter() {
            let Value::F32(axis) = *value else { continue };
            input.actions.retain(|(name, ..)| name != action.as_str());
            input.actions.push((action.as_str().to_owned(), axis, axis != 0.0, new.contains(action)));
        }
        for action in new {
            heap.map_remove(tapped, action.as_str()).ok()?;
        }
        Some(input)
    }

    /// A call failed that no script waited for. A game goes on without it, and a test failed.
    pub(super) fn tell_unheard(&mut self, failure: String) {
        match &mut self.test {
            Some(test) => test.unheard.push(failure),
            None => self.say(failure),
        }
    }

    /// How the test went, or nothing as long as it runs. Whoever runs the game asks after each tick.
    pub fn test_end(&mut self, world: &World) -> Option<TestEnd> {
        let (is_over, entity) = self.test.as_ref().map(|test| (test.is_over, test.entity))?;
        if let Some(fault) = &self.fault {
            let at = (!fault.path.is_empty()).then(|| (fault.path.clone(), fault.line));
            let why = match self.vm.fault().map(|fault| &fault.reason) {
                Some(Reason::Cancelled) => return Some(TestEnd::Stopped { at }),
                // What a script says itself needs no code, and neither does what an `assert` says.
                Some(Reason::Thrown(thrown)) if thrown.code.is_empty() || thrown.code == tests::NOT_SO => thrown.message.clone(),
                Some(reason) => fault.message.strip_prefix(reason.code()).unwrap_or(&fault.message).trim_start().to_owned(),
                None => fault.message.clone(),
            };
            return Some(TestEnd::Failed { why, at });
        }
        let is_over = matches!(self.vm.global(is_over), Ok(Value::Bool(true)));
        // One that ended just now may have started a call that failed in the same tick.
        let last = if is_over { self.vm.unheard_failures(true) } else { Vec::new() };
        let unheard = self.test.iter_mut().flat_map(|test| test.unheard.drain(..)).chain(last).next();
        let failed = |why: String| Some(TestEnd::Failed { why, at: None });
        match unheard {
            Some(why) => failed(why),
            None if is_over => Some(TestEnd::Passed),
            None if entity.is_none_or(|entity| world.contains(entity)) => None,
            None => failed("the game went to another scene before the test was over, and a test ends with its scene".into()),
        }
    }

    /// Where the test waits, for whoever ends it because its time is over.
    pub fn test_waits_at(&self) -> Option<(String, usize)> {
        let entity = self.test.as_ref()?.entity;
        let own = self.state.instances.iter().find(|instance| Some(instance.entity) == entity)?.id;
        let mut waits = self.state.suspended.iter().filter(|(_, owner)| *owner == own);
        waits.find_map(|&(handle, _)| {
            let site = self.vm.waits_at(handle)?;
            let file = self.vm.program().mir().files.values().nth(site.file)?;
            let line = 1 + file.text.get(..site.span.start)?.matches('\n').count();
            (file.path != PRELUDE_PATH).then(|| (file.path.clone(), line))
        })
    }
}
