//! Ticks that a debugger leaves in the middle.
//!
//! A script that stops at a breakpoint must not hold up the game, which goes on
//! drawing and answering its editor. So the call into the machine comes back
//! without a result, and everything around it returns as well. On the way out
//! each part notes what it had left to do as a [`Todo`], the innermost first.
//! Later [`GameplayHost::go_on`] finishes the call and then the rest, in that
//! order, so the tick does what it would have done.
use super::*;
use crate::scene2d::EditedByHand;
use hidl_debug::dap::Guest;
use serde_json::{Value as Json, json};

/// Why a part of a tick did not finish.
#[derive(Debug)]
pub(super) enum Halt {
    Fault(ScriptFault),
    /// A script stands still at a breakpoint.
    Stopped,
}
impl From<ScriptFault> for Halt {
    fn from(fault: ScriptFault) -> Self {
        Self::Fault(fault)
    }
}
impl fmt::Display for Halt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fault(fault) => fault.fmt(f),
            Self::Stopped => f.write_str("the script is stopped"),
        }
    }
}

type Waiting = Handle<hidl_runtime::Coroutine>;

/// So many pictures between two ticks are of a game that stood still.
pub(in crate::gameplay) const PICTURES: usize = 32;
/// What a debugger changes in a tick that it holds, so that the tick can't be played again.
const CHANGES: [&str; 4] = ["setVariable", "setExpression", "hidl/patch", "hidl/patchFault"];

/// What an interrupted tick still has to do.
pub(super) enum Todo {
    /// Take in an instance whose constructor stopped.
    Place(Box<Instance>),
    /// Its `on ready` is over.
    Ready(u32),
    Bind(VecDeque<(EntityId, String, Vec<(String, Doc)>)>),
    /// The parts of a fixed tick from this one on, with its length.
    Scripts(u8, f32),
    Hits(usize, VecDeque<Hit>),
    Said(usize, usize),
    #[cfg(feature = "nanite")]
    Contacts(usize, usize),
    #[cfg(feature = "nanite")]
    Water(usize, usize),
    Figures(usize, usize),
    Tasks,
    /// Calls to start, before whoever made the call that came back goes on with what it gave.
    Starts(Value),
    /// The round of the started calls that are through.
    Started,
    Timers(Vec<Waiting>),
    EnableChanges(usize),
    Hooks(Lifecycle, usize, f32),
    EndEntity(EntityId, Vec<u32>, usize),
    Destroy(VecDeque<u64>),
    Spawned,
    EndScripts,
    EndFixed,
    EndFrame,
    EndTick,
}

/// How far [`GameplayHost::go_on`] got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Went {
    /// A script is stopped, still or again.
    Stopped,
    /// [`GameplayHost::fixed_tick`] is over and the world has to step.
    ToWorld,
    /// [`GameplayHost::end_tick`] is over, and the tick with it.
    ToEnd,
}

/// The call that stopped.
struct Call {
    hook: &'static str,
    owner: Option<(u32, EntityId)>,
}

#[derive(Default)]
pub(super) struct Stops {
    pub(super) guest: Option<Guest>,
    /// The debugger the guest works for, by the number its messages have.
    guest_of: Option<u64>,
    /// The debugger that came last. The guest may still work for the one before.
    newest: Option<u64>,
    /// What the newest said before the one before it was gone, with the project's folder.
    early: VecDeque<(Option<String>, Json)>,
    call: Option<Call>,
    todo: VecDeque<Todo>,
    /// Whether the tick is in its part after the world's step.
    pub in_frame: bool,
    /// The scripts run for a question about the history, where nothing stops.
    quiet: bool,
    /// Scripts saved while one was stopped.
    edits: Vec<ScriptSource>,
    /// Messages for debuggers that are not the guest's any more.
    said: Vec<Json>,
    seq: u64,
    /// No tick runs before a debugger said where to stop.
    waits: bool,
    /// How much was printed and which sounds were asked for when the tick began.
    began: (usize, usize),
    /// A tick runs once more to have its variables, see [`GameplayHost::show_variables`].
    again: bool,
    /// The scripts have their symbols only for a fault, not because the debugger looks at lines.
    for_fault: bool,
}
impl Stops {
    /// The machine for calls no debugger looks at.
    pub fn aside<'a>(&mut self, vm: &'a mut Vm) -> &'a mut Vm {
        if let Some(guest) = &mut self.guest {
            guest.step_aside(vm);
        }
        vm
    }
    /// Whether the debugger that is there doesn't want to stop at faults.
    pub fn lets_faults_pass(&self) -> bool {
        self.guest.as_ref().is_some_and(Guest::lets_faults_pass)
    }
    pub fn resumes(&mut self, vm: &mut Vm, handle: Waiting) {
        if let Some(guest) = self.guest.as_mut().filter(|_| !self.quiet) {
            guest.resumes(vm, handle);
        }
    }
    pub fn finish_tick(&mut self, vm: &mut Vm, tick: u64) {
        if let Some(guest) = &mut self.guest {
            guest.finish_tick(vm, tick);
        }
    }
    pub fn relink(&mut self, vm: &mut Vm, before: Option<Arc<Program>>) {
        if let Some(guest) = &mut self.guest {
            guest.relink(vm, before);
        }
    }
    /// Whether every call has to be made on its own, because a script may stop at any line.
    pub fn looks_at_lines(&mut self, vm: &mut Vm) -> bool {
        self.guest.as_mut().is_some_and(|guest| self.quiet || !guest.looks_at_faults(vm))
    }
    fn answer(&mut self, request: &Json, refused: Option<&str>) {
        let mut answer = json!({
            "type": "response", "request_seq": request["seq"], "command": request["command"],
            "success": refused.is_none(),
        });
        if let Some(why) = refused {
            answer["message"] = json!(why);
        }
        self.say(request["session"].as_u64(), answer);
    }
    /// Answers a debugger that has nothing to say any more. Leaving is always fine.
    fn dismiss(&mut self, request: &Json) {
        self.answer(request, (!leaves(request)).then_some("another debugger came"));
    }
    fn say(&mut self, to: Option<u64>, mut message: Json) {
        if let Some(to) = to {
            message["session"] = json!(to);
        }
        self.said.push(message);
    }
    /// Takes what the guest has to say.
    fn hear(&mut self) {
        let messages = self.guest.as_mut().map(Guest::take_messages);
        // Nobody asked for the answer to a goodbye that the next debugger made for it.
        let asked = |m: &Json| m["type"] != "response" || !m["request_seq"].is_null();
        for message in messages.into_iter().flatten().filter(asked) {
            self.say(self.guest_of, message);
        }
    }
}

fn leaves(message: &Json) -> bool {
    matches!(message["command"].as_str(), Some("disconnect" | "terminate"))
}

impl GameplayHost {
    /// Whether a debugger has stopped a script in the middle of a tick. The world must not step and nothing
    /// else of the game may move until [`go_on`](Self::go_on) says how far the tick got.
    pub fn is_stopped(&self) -> bool {
        self.stops.call.is_some()
    }

    /// Whether [`go_on`](Self::go_on) has something to do.
    pub fn may_go_on(&self) -> bool {
        self.is_stopped() && self.stops.guest.as_ref().is_some_and(Guest::may_go_on)
    }

    /// Goes on with the tick that a debugger stopped in, if it lets it. While a scene is left or the game ends, the
    /// function that does so goes on itself.
    pub fn go_on(&mut self, world: &mut World) -> Result<Went, ScriptFault> {
        if self.last.is_none()
            && self.may_go_on()
            && let Some(call) = self.stops.call.take()
        {
            let start = web_time::Instant::now();
            let returned = self.with_physics(world, |host, world| host.seeing(world, |host| host.finish_call(call)));
            self.script_time += start.elapsed();
            let Some(returned) = returned else { return Ok(Went::Stopped) };
            let ran = returned.and_then(|value| self.do_the_rest(world, value));
            self.concluded(ran)?;
        }
        Ok(match (self.is_stopped(), self.stops.in_frame) {
            (true, _) => Went::Stopped,
            (false, false) => Went::ToWorld,
            (false, true) => Went::ToEnd,
        })
    }

    /// Goes on in the call that stopped. Nothing if it stopped again.
    fn finish_call(&mut self, call: Call) -> Option<Result<Value, Halt>> {
        self.run_as(call.owner);
        let result = self.stops.guest.as_mut().and_then(|guest| guest.go_on(&mut self.vm));
        self.run_as(None);
        let Some(result) = result else {
            self.stops.call = Some(call);
            return None;
        };
        Some(self.returned(result, &call))
    }

    /// [`Self::go_on`] for a call that nothing follows. Whether it is over now.
    pub(super) fn finish_last(&mut self) -> bool {
        if !self.may_go_on() {
            return !self.is_stopped();
        }
        let returned = self.stops.call.take().map(|call| self.finish_call(call));
        if let Some(Some(Err(Halt::Fault(fault)))) = &returned {
            self.leave_out(fault);
        }
        !matches!(returned, Some(None))
    }

    fn returned(&mut self, result: Result<Value, Trap>, call: &Call) -> Result<Value, Halt> {
        let index = call.owner.and_then(|(id, _)| self.state.instance_index(id));
        let returned = self.after_call(result, call.hook, index);
        let returned = returned.map_err(|mut fault| {
            // One that is being made is not among the instances.
            if let Some(Todo::Place(instance)) = self.stops.todo.front() {
                fault.entity = Some(instance.entity);
                fault.type_name = instance.type_name.to_string();
            }
            fault
        })?;
        // What stops in there is noted before the rest of the tick.
        let later = std::mem::take(&mut self.stops.todo);
        let started = self.start_calls(returned);
        self.stops.todo.extend(later);
        started
    }

    /// Starts the calls that stand in a `race`, an `all` or before a `within` of what ran just now, each for the entity it
    /// belongs to, and gives `value` back. What comes of them is for their tasks.
    fn start_calls(&mut self, value: Value) -> Result<Value, Halt> {
        while let Some((task, owner)) = self.vm.next_start() {
            let index = owner.and_then(|id| self.state.instance_index(u32::try_from(id).ok()?));
            let owner = index.map(|index| (self.state.instances[index].id, self.state.instances[index].entity));
            let ran = self.enter_once("await", owner, |vm| vm.start_task(task));
            self.or_later(ran, || Todo::Starts(value.clone()))?;
        }
        Ok(value)
    }

    fn do_the_rest(&mut self, world: &mut World, value: Value) -> Result<(), Halt> {
        let mut value = Some(value);
        while let Some(todo) = self.stops.todo.pop_front() {
            // Where this stops it notes its own rest, which comes before what is here already.
            let later = std::mem::take(&mut self.stops.todo);
            let done = self.carry_on(world, todo, &mut value);
            self.stops.todo.extend(later);
            done?;
        }
        Ok(())
    }

    fn carry_on(&mut self, world: &mut World, todo: Todo, value: &mut Option<Value>) -> Result<(), Halt> {
        match todo {
            Todo::EndEntity(entity, doomed, from) => return self.end_entity(world, entity, doomed, from),
            Todo::Destroy(keys) => return self.destroy_all(world, keys),
            Todo::Spawned => return self.spawned(world),
            Todo::EndScripts => return self.end_scripts(world),
            Todo::EndFixed => return self.end_fixed(world),
            Todo::EndFrame => return self.end_frame(world),
            Todo::EndTick => return Ok(self.keep_tick(world)?),
            Todo::Ready(id) => {
                self.now_ready(id);
                return Ok(());
            }
            _ => {}
        }
        let start = web_time::Instant::now();
        let ran = self.with_physics(world, |host, world| match todo {
            Todo::Place(instance) => {
                let made = value.take().unwrap_or(Value::Null);
                host.place_instance(world, *instance, made)
            }
            Todo::Bind(pending) => host.bind_all(world, pending),
            Todo::Scripts(from, dt) => host.run_scripts(world, from, dt),
            todo => host.seeing(world, |host| match todo {
                Todo::Hits(index, hits) => host.deliver_hits(world, index, Some(hits)),
                Todo::Said(at, from) => host.tell_said(world, at, from),
                #[cfg(feature = "nanite")]
                Todo::Contacts(at, from) => host.tell_contacts(world, at, from),
                #[cfg(feature = "nanite")]
                Todo::Water(at, from) => host.tell_water(world, at, from),
                Todo::Figures(at, from) => host.tell_figures(world, at, from),
                Todo::Tasks => host.resume_tasks(),
                Todo::Starts(given) => {
                    *value = Some(given.clone());
                    host.start_calls(given).map(drop)
                }
                Todo::Started => {
                    // What stopped went on by now and may have ended others.
                    host.forget_ended();
                    host.deliver_started()
                }
                Todo::Timers(ready) => host.resume_timers(world, &ready),
                Todo::EnableChanges(from) => host.run_enable_changes(world, from),
                Todo::Hooks(hook, from, dt) => host.run_hook_all(world, hook, from, dt),
                _ => Ok(()),
            }),
        });
        self.script_time += start.elapsed();
        ran
    }

    /// Calls the machine for `owner`, under the eyes of the debugger if there is one, and starts what the call left to be
    /// started.
    pub(super) fn enter(
        &mut self,
        hook: &'static str,
        owner: Option<(u32, EntityId)>,
        run: impl FnOnce(&mut Vm) -> Result<Value, Trap>,
    ) -> Result<Value, Halt> {
        let value = self.enter_once(hook, owner, run)?;
        self.start_calls(value)
    }

    fn enter_once(
        &mut self,
        hook: &'static str,
        owner: Option<(u32, EntityId)>,
        run: impl FnOnce(&mut Vm) -> Result<Value, Trap>,
    ) -> Result<Value, Halt> {
        self.run_as(owner);
        let result = match &mut self.stops.guest {
            Some(guest) if !self.stops.quiet => guest.call(&mut self.vm, run),
            Some(guest) => {
                guest.step_aside(&mut self.vm);
                Some(run(&mut self.vm))
            }
            None => Some(run(&mut self.vm)),
        };
        self.run_as(None);
        let Some(result) = result else {
            self.stops.call = Some(Call { hook, owner });
            return Err(Halt::Stopped);
        };
        let index = owner.and_then(|(id, _)| self.state.instance_index(id));
        Ok(self.after_call(result, hook, index)?)
    }

    /// How the last of many calls ended that were made at once, see [`Stops::looks_at_lines`].
    pub(super) fn came_back(
        &mut self,
        result: Result<Value, Trap>,
        hook: &'static str,
        index: usize,
    ) -> Result<Value, Halt> {
        let result = match &mut self.stops.guest {
            Some(guest) => guest.returned(&mut self.vm, result),
            None => Some(result),
        };
        let Some(result) = result else {
            let instance = &self.state.instances[index];
            self.stops.call = Some(Call { hook, owner: Some((instance.id, instance.entity)) });
            return Err(Halt::Stopped);
        };
        let value = self.after_call(result, hook, Some(index))?;
        self.start_calls(value)
    }

    /// Notes what is left to do if `ran` stopped.
    pub(super) fn or_later<T>(&mut self, ran: Result<T, Halt>, rest: impl FnOnce() -> Todo) -> Result<T, Halt> {
        if matches!(ran, Err(Halt::Stopped)) {
            self.stops.todo.push_back(rest());
        }
        ran
    }

    /// Remembers the fault that ended a tick. One that stopped has not ended.
    pub(super) fn concluded(&mut self, ran: Result<(), Halt>) -> Result<(), ScriptFault> {
        match ran {
            Ok(()) | Err(Halt::Stopped) => Ok(()),
            Err(Halt::Fault(fault)) if self.goes_on => {
                self.give_up_tick();
                self.leave_out(&fault);
                Ok(())
            }
            Err(Halt::Fault(fault)) => {
                self.fault = Some(fault.clone());
                self.give_up_tick();
                self.vm.abandon();
                Err(fault)
            }
        }
    }

    /// The game goes somewhere else, and what is left of the tick will not happen.
    pub(super) fn give_up_tick(&mut self) {
        self.stops.call = None;
        self.stops.todo.clear();
        if let Some(guest) = &mut self.stops.guest {
            guest.abandon(&mut self.vm);
        }
    }

    pub(crate) fn between_ticks(&self) -> Result<(), GameplayError> {
        match self.is_stopped() {
            true => Err(GameplayError::Snapshot("a script is stopped in the middle of a tick".into())),
            false => Ok(()),
        }
    }

    /// Whether nobody stops at a breakpoint now.
    pub(in crate::gameplay) fn is_quiet(&self) -> bool {
        self.stops.quiet
    }

    /// Whether other scripts may take the place of those that run. Not in the middle of a tick, and not while the game
    /// only tries out what would have been.
    pub(super) fn may_swap(&self) -> bool {
        !self.is_stopped() && !self.stops.quiet && !self.stops.again
    }

    /// Runs scripts that no debugger is to stop in.
    pub(crate) fn quietly<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.stops.quiet, true);
        let out = run(self);
        self.stops.quiet = before;
        out
    }

    // ---- the debugger's messages -------------------------------------------------------------

    /// Hands over a message of the Debug Adapter Protocol. The first one begins a session: the scripts get
    /// their debug symbols, while they run, and lose them when it ends. The answer is among
    /// [`take_debug_messages`](Self::take_debug_messages). `root` is the folder of the project, for the paths
    /// a debugger opens.
    ///
    /// Debuggers that follow each other on one line are told apart by the number in `session`, which the
    /// answers have as well. The goodbye of one can come after the first words of the next. So `initialize`
    /// with a new number ends what was there before, and what an older one still says changes nothing. One
    /// that comes while a script stands still for the last is heard when that tick is over.
    pub fn debug_message(&mut self, root: Option<&str>, message: &Json) {
        let session = message["session"].as_u64();
        if session.is_some() && session != self.stops.newest {
            if message["command"] != "initialize" {
                return self.stops.dismiss(message);
            }
            for (_, early) in std::mem::take(&mut self.stops.early) {
                self.stops.dismiss(&early);
            }
            if let Some(guest) = self.stops.guest.as_mut().filter(|guest| !guest.is_over()) {
                guest.receive(&mut self.vm, &json!({"command": "disconnect"}));
            }
            self.stops.newest = session;
        }
        self.stops.early.push_back((root.map(str::to_owned), message.clone()));
        self.hear_debugger();
    }

    /// Handles what the debugger said, unless the one before it still has to go.
    fn hear_debugger(&mut self) {
        loop {
            self.end_debugging();
            if self.stops.guest.as_ref().is_some_and(Guest::is_over) {
                return;
            }
            let Some((root, message)) = self.stops.early.pop_front() else { return };
            self.answer_debugger(root, message);
        }
    }

    fn answer_debugger(&mut self, root: Option<String>, mut message: Json) {
        if leaves(&message) {
            self.stops.waits = false;
        }
        if self.stops.guest.is_none() {
            if leaves(&message) {
                return self.stops.answer(&message, None);
            }
            if let Err(why) = self.begin_debugging() {
                return self.stops.answer(&message, Some(&why.to_string()));
            }
            self.stops.guest_of = message["session"].as_u64();
        }
        if let Err(why) = self.give_symbols(Some(&message)) {
            return self.stops.answer(&message, Some(&why.to_string()));
        }
        if message["command"].as_str().is_some_and(|command| CHANGES.contains(&command)) {
            self.ring_mut().is_touched = true;
        }
        let Some(guest) = &mut self.stops.guest else { return };
        if let Some(root) = root
            && matches!(message["command"].as_str(), Some("attach" | "launch"))
            && message["arguments"]["cwd"].is_null()
        {
            message["arguments"]["cwd"] = json!(root);
        }
        guest.receive(&mut self.vm, &message);
        self.stops.waits &= !guest.is_ready();
    }

    /// The entity whose script a debugger has stopped, and what it's called. One that has no name goes by the type of
    /// the script.
    pub fn stopped_in(&self) -> Option<(EntityId, String)> {
        let (id, entity) = self.stops.call.as_ref()?.owner?;
        let script = || {
            let made = self.stops.todo.iter().find_map(|todo| match todo {
                Todo::Place(instance) if instance.id == id => Some(&**instance),
                _ => None,
            });
            let instance = self.state.instance_index(id).map(|index| &self.state.instances[index]).or(made);
            instance.map_or_else(|| "entity".to_owned(), |instance| instance.type_name.to_string())
        };
        Some((entity, self.names.name(entity).map_or_else(script, str::to_owned)))
    }

    /// Several entities run the same script. So a message that one stopped says whose it is, and the thread has its
    /// name as long as it stands still.
    fn say_whose(&self, messages: &mut [Json]) {
        let Some((entity, name)) = self.stopped_in() else { return };
        for message in messages {
            if message["event"] == "stopped" {
                let body = &mut message["body"];
                body["entity"] = json!({
                    "id": (u64::from(entity.generation()) << 32) | entity.index() as u64,
                    "name": name,
                });
                if body["text"].is_null() {
                    body["text"] = json!(format!("in {name}"));
                }
            } else if message["command"] == "threads" && message["success"] == true {
                message["body"]["threads"][0]["name"] = json!(name);
            }
        }
    }

    /// What the debugger has to hear, in order: answers, and what happened meanwhile.
    pub fn take_debug_messages(&mut self) -> Vec<Json> {
        self.hear_debugger();
        self.stops.hear();
        let mut messages = std::mem::take(&mut self.stops.said);
        self.say_whose(&mut messages);
        for message in &mut messages {
            self.stops.seq += 1;
            message["seq"] = json!(self.stops.seq);
        }
        messages
    }

    /// Whether a debugger looks into the scripts.
    pub fn is_debugged(&self) -> bool {
        self.stops.guest.is_some()
    }

    /// Lets no tick begin until a debugger has said where to stop, so that it sees the first lines too. The run
    /// loop asks [`awaits_debugger`](Self::awaits_debugger).
    pub fn await_debugger(&mut self, on: bool) {
        self.stops.waits = on;
    }

    pub fn awaits_debugger(&self) -> bool {
        self.stops.waits
    }

    fn begin_debugging(&mut self) -> Result<(), GameplayError> {
        self.reloadable()?;
        let guest = Guest::new(&mut self.vm, None, &[PRELUDE_PATH]);
        self.stops.guest = Some(guest.map_err(GameplayError::Reload)?);
        Ok(())
    }

    /// Gives the scripts their debug symbols when the debugger wants to stop somewhere else than at faults, which
    /// `message` may ask for. Compiled code runs without them, many times as fast. They stay until it leaves.
    fn give_symbols(&mut self, message: Option<&Json>) -> Result<(), GameplayError> {
        let wanted = self.stops.guest.as_ref().is_some_and(|guest| guest.wants_symbols(message));
        if !wanted || self.is_stopped() || self.vm.program().symbols().is_some() {
            return Ok(());
        }
        self.reloadable()?;
        self.stops.aside(&mut self.vm);
        let before = self.with_symbols(true)?;
        self.stops.relink(&mut self.vm, Some(before));
        Ok(())
    }

    /// The game was changed between two ticks. The one that is over ends with that from now on.
    pub(in crate::gameplay) fn keep_changed(&mut self, world: &mut World) -> Result<(), GameplayError> {
        world.take_passes();
        let tick = self.tick();
        self.ring_mut().truncate_after(tick);
        let is_known = match self.ring_mut().get_mut(tick) {
            Some(entry) => {
                entry.is_new = true;
                true
            }
            None => false,
        };
        if is_known {
            return self.keep_whole(world);
        }
        self.ring_mut().is_touched = true;
        let input = self.last_input().clone();
        self.record(world, &input)
    }

    /// Where a tick begins, so that it can run once more. What an editor changed since the last one belongs to that.
    pub(super) fn note_tick(&mut self, world: &mut World) -> Result<(), ScriptFault> {
        if !self.is_quiet() && let Err(why) = self.run_newest(world) {
            self.say(format!("the scripts that were saved last can't go on from here, so the older ones do: {why}"));
        }
        // While nothing is recorded, as in a preview, the mark stays for the tick that is.
        if self.recording {
            let is_edited = world.resources.remove::<EditedByHand>().is_some();
            // A game that stands still draws on, and a step of the world without the scripts is none of their ticks.
            // A model that is loaded now was not there for the ticks before.
            let is_odd =
                world.passes().is_some_and(|passes| passes.is_given || passes.fixed > 0 || passes.updates.len() > PICTURES);
            self.ring_mut().note_arrivals(world);
            if is_edited || is_odd || self.ring().is_touched {
                self.keep_changed(world).map_err(|e| self.host_error(e))?;
            }
        }
        if self.recording && self.stops.guest.is_some() {
            self.stops.began = (self.printed(), self.sounds.count());
        }
        Ok(())
    }

    /// Scripts run without debug symbols as long as nobody wants to stop at a line, so one that fails then has no
    /// variables to show. The game goes back to before this tick, gives the scripts their symbols and runs the
    /// tick once more with the same input, which fails in the same place. What the first run printed and wanted to
    /// play is forgotten. `whole` is for a tick whose world has stepped already.
    ///
    /// Without the tick before in the history the stop stays as it is.
    pub(super) fn show_variables(&mut self, world: &mut World, dt: f32, whole: bool) -> Result<(), ScriptFault> {
        let before = self.tick().saturating_sub(1);
        if !self.is_stopped()
            || self.stops.again
            // Not those of the routine it stopped in, which may have begun before the debugger came. It has none then, and
            // would have none the second time either.
            || self.vm.newest_program().symbols().is_some()
            || self.reloadable().is_err()
            || self.reachable(before).is_err()
        {
            return Ok(());
        }
        // Nobody hears of the stop of the first run.
        let heard = self.stops.said.len();
        self.stops.hear();
        let stopped = self.stops.said[heard..].iter().rposition(|message| message["event"] == "stopped");
        self.stops.said.truncate(heard + stopped.unwrap_or(self.stops.said.len() - heard));

        self.stops.again = true;
        let ran = self.run_again(world, dt, whole, before);
        self.stops.again = false;
        self.stops.for_fault = self.vm.newest_program().symbols().is_some();
        if ran.is_ok() && !self.is_stopped() {
            self.say(format!("tick {} failed, but not when it ran once more, so the game goes on", before + 1));
        }
        ran
    }

    fn run_again(&mut self, world: &mut World, dt: f32, whole: bool, before: u64) -> Result<(), ScriptFault> {
        let input = self.last_input().clone();
        let (printed, sounds) = self.stops.began;
        // Its sounds weren't to be heard yet, and those of the ticks before play on.
        let voices = Voices::take(world);
        let pictures = world.take_passes().updates;
        let rewound = self.go_to(world, before);
        voices.give_back(world);
        rewound.map_err(|e| self.host_error(e))?;
        for dt in pictures {
            world.update(dt);
        }
        // That it went on belongs to the first run too.
        if let Some(guest) = &mut self.stops.guest {
            guest.take_messages();
        }
        self.forget_output(printed);
        self.sounds.keep(sounds);
        // Scripts that were saved after the tick before.
        self.run_newest(world).map_err(|e| self.host_error(e))?;
        if self.vm.program().symbols().is_none() {
            self.stops.aside(&mut self.vm);
            match self.with_symbols(true) {
                Ok(without) => self.stops.relink(&mut self.vm, Some(without)),
                Err(why) => self.say(format!("the variables can't be shown: {why}")),
            }
        }
        match whole {
            true => self.step(world, dt, &input),
            false => {
                self.begin_tick(world, &input)?;
                self.fixed_tick(world, dt, &input)
            }
        }
    }

    /// Lets go of a debugger that left, once no script is stopped any more.
    fn end_debugging(&mut self) {
        if self.is_stopped() || !self.stops.guest.as_ref().is_some_and(Guest::is_over) {
            return;
        }
        self.stops.aside(&mut self.vm);
        self.stops.hear();
        self.stops.guest = None;
        if self.vm.program().symbols().is_some()
            && let Err(why) = self.with_symbols(false)
        {
            self.say(format!("the scripts stay as a debugger needs them: {why}"));
        }
    }

    /// Gives the scripts that run their debug symbols or takes them away. Returns the program there was.
    fn with_symbols(&mut self, symbols: bool) -> Result<Arc<Program>, GameplayError> {
        let before = self.vm.shared_program().clone();
        let files = before.mir().files.values();
        let modules: Vec<Module<'_>> =
            files.map(|file| Module { path: &file.path, source: &file.text }).collect();
        let resolution = hidl_compiler::resolve_with_effects(&modules, &host_names(self.is_3d));
        let prepared = self.vm.prepare_symbols(&resolution, symbols);
        let prepared = prepared.map_err(|e| GameplayError::Reload(hidl_debug::describe_reload_error(&e)))?;
        let applied = self.vm.apply_reload(prepared);
        applied.map_err(|e| GameplayError::Reload(e.to_string()))?;
        install_math_effects(&mut self.vm);
        self.catalog = catalog_of(self.vm.program());
        self.refresh_hooks();
        Ok(before)
    }

    /// The machine was put back to a program from before the debugger came.
    pub(crate) fn look_again(&mut self) -> Result<(), GameplayError> {
        if self.stops.guest.is_none() || self.stops.quiet {
            return Ok(());
        }
        self.stops.relink(&mut self.vm, None);
        self.give_symbols(None)
    }

    /// Keeps scripts that were saved while one was stopped for the end of its tick.
    pub(super) fn reload_later(&mut self, edits: &[ScriptSource]) {
        for edit in edits {
            self.stops.edits.retain(|s| s.path != edit.path);
            self.stops.edits.push(edit.clone());
        }
    }

    /// Before a tick: what the editor asked for while a script was stopped.
    pub(super) fn catch_up_with_editor(&mut self, world: &mut World) {
        self.hear_debugger();
        if std::mem::take(&mut self.stops.for_fault)
            && self.stops.guest.as_ref().is_some_and(|guest| !guest.wants_symbols(None))
            && self.vm.program().symbols().is_some()
        {
            self.stops.aside(&mut self.vm);
            match self.with_symbols(false) {
                Ok(before) => self.stops.relink(&mut self.vm, Some(before)),
                Err(why) => self.say(format!("the scripts stay as a debugger needs them: {why}")),
            }
        }
        // Breakpoints that came while a script stood still at a fault.
        if let Err(why) = self.give_symbols(None) {
            self.output.push_str(&format!("no script stops at its breakpoints: {why}\n"));
        }
        let edits = std::mem::take(&mut self.stops.edits);
        if !edits.is_empty()
            && let Err(why) = self.reload_scripts(world, &edits)
        {
            self.output.push_str(&format!("the saved scripts are not used: {why}\n"));
        }
        self.finish_reloads(world);
    }
}
