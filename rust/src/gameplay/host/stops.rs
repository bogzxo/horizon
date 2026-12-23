//! Ticks that a debugger leaves in the middle.
//!
//! A script that stops at a breakpoint must not hold up the game, which goes on
//! drawing and answering its editor. So the call into the machine comes back
//! without a result, and everything around it returns as well. On the way out
//! each part notes what it had left to do as a [`Todo`], the innermost first.
//! Later [`GameplayHost::go_on`] finishes the call and then the rest, in that
//! order, so the tick does what it would have done.
use super::*;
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
    #[cfg(feature = "nanite")]
    Contacts(usize, usize),
    Tasks,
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
    call: Option<Call>,
    todo: VecDeque<Todo>,
    /// Whether the tick is in its part after the world's step.
    pub in_frame: bool,
    /// The scripts run for a question about the history, where nothing stops.
    quiet: bool,
    /// Scripts saved while one was stopped.
    edits: Vec<ScriptSource>,
    /// Messages for the debugger from before it had a session, or after.
    said: Vec<Json>,
    seq: u64,
    /// No tick runs before a debugger said where to stop.
    waits: bool,
}
impl Stops {
    /// The machine for calls no debugger looks at.
    pub fn aside<'a>(&mut self, vm: &'a mut Vm) -> &'a mut Vm {
        if let Some(guest) = &mut self.guest {
            guest.step_aside(vm);
        }
        vm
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
    fn refuse(&mut self, request: &Json, why: &str) {
        self.said.push(json!({
            "type": "response", "request_seq": request["seq"], "command": request["command"],
            "success": false, "message": why,
        }));
    }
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

    /// Goes on with the tick that a debugger stopped in, if it lets it.
    pub fn go_on(&mut self, world: &mut World) -> Result<Went, ScriptFault> {
        if self.may_go_on()
            && let Some(call) = self.stops.call.take()
        {
            let start = web_time::Instant::now();
            self.run_as(call.owner);
            let result = self.with_physics(world, |host, _| {
                host.stops.guest.as_mut().and_then(|guest| guest.go_on(&mut host.vm))
            });
            self.run_as(None);
            self.script_time += start.elapsed();
            let Some(result) = result else {
                self.stops.call = Some(call);
                return Ok(Went::Stopped);
            };
            let ran = self.returned(result, &call).and_then(|value| self.do_the_rest(world, value));
            self.concluded(ran)?;
        }
        Ok(match (self.is_stopped(), self.stops.in_frame) {
            (true, _) => Went::Stopped,
            (false, false) => Went::ToWorld,
            (false, true) => Went::ToEnd,
        })
    }

    fn returned(&mut self, result: Result<Value, Trap>, call: &Call) -> Result<Value, Halt> {
        let index = call.owner.and_then(|(id, _)| self.state.instance_index(id));
        let returned = self.after_call(result, call.hook, index);
        Ok(returned.map_err(|mut fault| {
            // One that is being made is not among the instances.
            if let Some(Todo::Place(instance)) = self.stops.todo.front() {
                fault.entity = Some(instance.entity);
                fault.type_name.clone_from(&instance.type_name);
            }
            fault
        })?)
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
            Todo::Hits(index, hits) => host.deliver_hits(world, index, Some(hits)),
            #[cfg(feature = "nanite")]
            Todo::Contacts(at, from) => host.tell_contacts(world, at, from),
            Todo::Tasks => host.resume_tasks(),
            Todo::Timers(ready) => host.resume_timers(world, &ready),
            Todo::EnableChanges(from) => host.run_enable_changes(world, from),
            Todo::Hooks(hook, from, dt) => host.run_hook_all(world, hook, from, dt),
            _ => Ok(()),
        });
        self.script_time += start.elapsed();
        ran
    }

    /// Calls the machine for `owner`, under the eyes of the debugger if there is one.
    pub(super) fn enter(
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
    pub fn debug_message(&mut self, root: Option<&str>, message: &Json) {
        let command = message["command"].as_str().unwrap_or_default();
        if self.stops.guest.is_none() {
            if matches!(command, "disconnect" | "terminate") {
                self.stops.waits = false;
                self.stops.said.push(json!({
                    "type": "response", "request_seq": message["seq"], "command": command, "success": true,
                }));
                return;
            }
            if let Err(why) = self.begin_debugging() {
                self.stops.refuse(message, &why.to_string());
                return;
            }
        }
        let Some(guest) = &mut self.stops.guest else { return };
        match root.filter(|_| command == "attach" && message["arguments"]["cwd"].is_null()) {
            Some(root) => {
                let mut message = message.clone();
                message["arguments"]["cwd"] = json!(root);
                guest.receive(&mut self.vm, &message);
            }
            None => guest.receive(&mut self.vm, message),
        }
        self.stops.waits &= !guest.is_ready();
        self.end_debugging();
    }

    /// What the debugger has to hear, in order: answers, and what happened meanwhile.
    pub fn take_debug_messages(&mut self) -> Vec<Json> {
        let mut messages = std::mem::take(&mut self.stops.said);
        if let Some(guest) = &mut self.stops.guest {
            messages.extend(guest.take_messages());
        }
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
        let before = self.with_symbols(true)?;
        let guest = Guest::new(&mut self.vm, Some(before), &[PRELUDE_PATH]);
        self.stops.guest = Some(guest.map_err(GameplayError::Reload)?);
        Ok(())
    }

    /// Lets go of a debugger that left, once no script is stopped any more.
    fn end_debugging(&mut self) {
        if self.is_stopped() || !self.stops.guest.as_ref().is_some_and(Guest::is_over) {
            return;
        }
        if let Some(mut guest) = self.stops.guest.take() {
            guest.step_aside(&mut self.vm);
            self.stops.said.extend(guest.take_messages());
        }
        if let Err(why) = self.with_symbols(false) {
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
        let prepared = prepared.map_err(|e| GameplayError::Reload(format!("{e:?}")))?;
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
        let before = match self.vm.program().symbols().is_some() {
            true => None,
            false => Some(self.with_symbols(true)?),
        };
        self.stops.relink(&mut self.vm, before);
        Ok(())
    }

    /// Keeps scripts that were saved while one was stopped for the end of its tick.
    pub(super) fn reload_later(&mut self, edits: &[ScriptSource]) -> Result<(), GameplayError> {
        for edit in edits {
            if !self.sources.iter().any(|s| s.path == edit.path) {
                return Err(GameplayError::Reload(format!("{} is not a loaded script", edit.path)));
            }
            self.stops.edits.retain(|s| s.path != edit.path);
            self.stops.edits.push(edit.clone());
        }
        Ok(())
    }

    /// Before a tick: what the editor asked for while a script was stopped.
    pub(super) fn catch_up_with_editor(&mut self, world: &mut World) {
        self.end_debugging();
        let edits = std::mem::take(&mut self.stops.edits);
        if !edits.is_empty()
            && let Err(why) = self.reload_scripts(world, &edits)
        {
            self.output.push_str(&format!("the saved scripts are not used: {why}\n"));
        }
    }
}
