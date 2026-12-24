//! Going from one scene to the next, and the end of the game.
//!
//! The scripts only say what they want. Whoever runs the game asks after each tick, reads the next scene while the
//! picture of the old one stays, and then calls [`GameplayHost::leave_scene`] and [`GameplayHost::begin_scene`]. The
//! machine of the scripts goes on through all of it, so the variables of files stay, and with them what belongs to the
//! game: its score, its settings, the numbers of `random`. What belongs to entities ends.

use hidl_compiler::mir::Global;

use super::*;

/// How many instructions a second of `on quit` is worth. An interpreter does more than that on every computer, so a
/// loop without an end is over in time.
const STEPS_A_SECOND: f64 = 40_000_000.0;

/// Where the scripts want to go.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneChange {
    /// The scene's file, as the project has it.
    pub path: String,
    /// How long the change takes in seconds, none at all for 0, or as long as usual.
    pub fade: Option<f32>,
}

/// What the scripts asked for that nobody has taken yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::gameplay) struct Wishes {
    quit: bool,
    scene: Option<SceneChange>,
}

/// Where the prelude keeps what the scripts ask for.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    quit: Global,
    scene: Global,
    /// What `change_scene` gave along, for the behaviours of the next scene.
    values: Global,
    /// What the game keeps, and whether a script changed it.
    pub saves: Global,
    pub saves_changed: Global,
}

impl Asked {
    pub fn find(names: &BTreeMap<String, Global>) -> Option<Self> {
        let find = |name: &str| names.get(name).copied();
        Some(Self {
            quit: find("quit_wanted")?,
            scene: find("scene_wanted")?,
            values: find("scene_values")?,
            saves: find("saves")?,
            saves_changed: find("saves_changed")?,
        })
    }
}

/// `scenes`, as the scripts have it. It is part of the prelude, so that a variable of a file can name one.
pub(super) fn scenes_of(scenes: &[(String, String)]) -> String {
    let mut text = String::from("\nlet scenes = new {");
    for (name, path) in scenes {
        let path = path.replace('\\', "\\\\").replace('"', "\\\"");
        text.push_str(&format!(" {name}: \"{path}\","));
    }
    text.push_str(" };\n");
    text
}

impl GameplayHost {
    /// Takes what the scripts ask for out of them, so that no tick of the history has it in it.
    pub(super) fn hear_wishes(&mut self) -> Result<(), ScriptFault> {
        let tick = self.state.tick;
        self.hear_saves().map_err(|trap| self.host_fault(tick, trap))?;
        self.hear().map_err(|trap| self.host_fault(tick, trap))?.map_or(Ok(()), |unknown| {
            let mut fault = self.host_fault(tick, Trap::OutOfBounds);
            fault.message = unknown;
            self.failed(fault).map(drop)
        })
    }

    /// Gives what is wrong with the scene they asked for.
    fn hear(&mut self) -> Result<Option<String>, Trap> {
        let Asked { quit, scene, values, .. } = self.globals.asked;
        if self.state.begun && self.state.entered.take().is_some() {
            // Whoever comes into the scene later has nothing from the door.
            self.vm.set_global(values, Value::Null)?;
        }
        if *self.vm.global(quit)? == Value::Bool(true) {
            self.vm.set_global(quit, Value::Bool(false))?;
            self.wishes.quit = true;
        }
        let Value::Object(asked) = *self.vm.global(scene)? else { return Ok(None) };
        self.vm.set_global(scene, Value::Null)?;
        let asked = self.vm.heap().object(asked)?;
        let get = |name: &str| asked.get(name).cloned().unwrap_or(Value::Null);
        let (path, given, fade) = (get("scene"), get("values"), get("fade"));
        let known = |path: &str| self.rules.scenes.iter().any(|(_, known)| known == path);
        let Value::Text(path) = &path else {
            return Ok(Some(format!("change_scene needs a scene, {}", self.name_scenes())));
        };
        let path = path.as_str().to_owned();
        if !known(&path) {
            return Ok(Some(format!("change_scene knows no scene \"{path}\", {}", self.name_scenes())));
        }
        let fade = match fade {
            Value::Null => None,
            Value::Seconds(time) => Some(time as f32),
            Value::Milliseconds(time) => Some(time as f32 / 1000.0),
            Value::Frames(frames) => Some(frames as f32 / 60.0),
            _ => return Ok(Some("the fade of change_scene is a time, such as `0.5s`".into())),
        };
        self.vm.set_global(values, given)?;
        self.wishes.scene = Some(SceneChange { path, fade: fade.map(|time| time.max(0.0)) });
        Ok(None)
    }

    fn name_scenes(&self) -> String {
        let names: Vec<_> = self.rules.scenes.iter().map(|(name, _)| format!("scenes.{name}")).collect();
        match names.is_empty() {
            true => "and the project has none".into(),
            false => format!("such as {}", names.join(", ")),
        }
    }

    /// Whether a script called `quit()` since the last call. Whoever runs the game asks after a tick and ends the
    /// program then.
    pub fn take_quit(&mut self) -> bool {
        std::mem::take(&mut self.wishes.quit)
    }

    /// The scene a script wants to go to, if one said so since the last call. Of several the last one counts, and a game
    /// that ends goes nowhere.
    pub fn take_scene(&mut self) -> Option<SceneChange> {
        let change = self.wishes.scene.take().filter(|_| !self.wishes.quit)?;
        let scenes = self.rules.scenes.iter();
        self.destination = scenes.filter(|(_, path)| *path == change.path).map(|(name, _)| name.clone()).next();
        Some(change)
    }

    /// What `change_scene` gave along for the parameters of `behaviour`, if that is written for the scene that has just
    /// begun.
    pub(super) fn brought(&self, behaviour: &Behaviour) -> Vec<(String, Value)> {
        let target = behaviour.target.as_deref().and_then(|target| target.strip_prefix("scenes."));
        if target.is_none() || target != self.state.entered.as_deref() {
            return vec![];
        }
        let Ok(&Value::Object(values)) = self.vm.global(self.globals.asked.values) else { return vec![] };
        let values = self.vm.heap().object(values).map(|values| values.iter());
        values.map_or_else(|_| vec![], |values| values.map(|(name, value)| (name.as_str().to_owned(), value.clone())).collect())
    }

    pub(in crate::gameplay) fn take_wishes(&mut self) -> Wishes {
        std::mem::take(&mut self.wishes)
    }

    pub(in crate::gameplay) fn set_wishes(&mut self, wishes: Wishes) {
        self.wishes = wishes;
    }

    /// Ends everything the scripts have in `world`, which is thrown away then: `on disable` and `on destroy` run as for
    /// `destroy`, and what waits is over. No debugger stops in it, as there is no picture any more to look at.
    pub fn leave_scene(&mut self, world: &mut World) {
        self.give_up_tick();
        if self.fault.is_none() {
            let ids: Vec<u32> = self.state.instances.iter().map(|instance| instance.id).collect();
            self.quietly(|host| {
                host.with_physics(world, |host, _| {
                    for id in &ids {
                        for hook in [Lifecycle::Disable, Lifecycle::Destroy] {
                            host.last_call(*id, hook);
                        }
                    }
                });
            });
        }
        self.end_scripts_of_scene();
    }

    /// Calls a hook after which nobody goes back to the tick, so a fault is only said.
    fn last_call(&mut self, id: u32, hook: Lifecycle) {
        let index = self.state.instance_index(id).filter(|&index| self.state.instances[index].has(hook));
        if let Some(index) = index
            && let Err(Halt::Fault(fault)) = self.call_hook(index, hook, &[])
        {
            self.leave_out(&fault);
        }
    }

    fn end_scripts_of_scene(&mut self) {
        let ids: Vec<u32> = self.state.instances.iter().map(|instance| instance.id).collect();
        let _ = self.release_instances(&ids);
        for (handle, _) in std::mem::take(&mut self.state.suspended) {
            let _ = self.vm.cancel_suspension(handle);
        }
        self.collect_output();
    }

    /// Makes the host ready for the first tick of another scene, whose pictures and prefabs come from `assets`. The
    /// program, its machine code and the debugger stay, and so do the variables of files. The scene's own world can be
    /// filled before or after this, with the same [`registry`](Self::registry).
    pub fn begin_scene(&mut self, assets: Option<SceneAssets>) -> Result<(), GameplayError> {
        self.end_scripts_of_scene();
        self.vm.abandon();
        let heap = self.vm.heap_mut();
        for (_, view) in self.state.views.0.iter().flatten() {
            // A variable may still hold it, and an entity of the next scene may get its number.
            heap.set_field(view.handle, "enabled", Value::Bool(false))?;
            heap.set_field(view.handle, "id", Value::Int(-1))?;
        }
        heap.remove_field(self.globals.anchor, "views")?;
        // What the last scripts of the old scene asked for has nothing to come to.
        self.take_queues()?;
        self.vm.set_global(self.globals.asked.scene, Value::Null)?;
        self.vm.set_global(self.globals.asked.quit, Value::Bool(false))?;
        self.wishes = Wishes::default();
        self.codecs = Some(standard_snapshot_codecs(assets.clone()).map_err(|e| GameplayError::Snapshot(e.to_string()))?);
        self.assets = assets;
        self.state = State {
            // Ticks are counted through the whole game, so that a debugger never means two by one number.
            tick: self.state.tick,
            next_instance: self.state.next_instance,
            entered: self.destination.take(),
            ..State::default()
        };
        self.fault = None;
        self.ring.clear();
        self.sprite_frames.clear();
        self.scene_paths.clear();
        self.pipeline = None;
        self.touched = Touched::default();
        self.above = Above::default();
        self.changes = Changes::default();
        self.names = Names::default();
        self.other_entities = true;
        #[cfg(feature = "nanite")]
        {
            self.space.environment = None;
            self.space.contacts.clear();
            self.space.sounds.clear();
            self.space.capture_mouse = None;
            self.space.cut = true;
            self.note_entities();
        }
        self.vm.finish_tick()?;
        Ok(())
    }

    /// Runs `on quit` of every behaviour that is switched on, once, before the program ends. All of them together get no
    /// more than `limit`: a loop without an end is stopped, and who waits doesn't go on. A game that stands still, because
    /// a debugger or a fault stopped it, ends as it is.
    ///
    /// What they and the ticks before them saved is on the disk then, if it takes that long only.
    pub fn end_game(&mut self, world: &mut World, limit: Duration) {
        let end = web_time::Instant::now() + limit;
        if !self.is_stopped() && self.fault.is_none() && !std::mem::replace(&mut self.has_ended, true) {
            self.say_goodbye(world, limit, end);
        }
        self.finish_saves(end);
    }

    fn say_goodbye(&mut self, world: &mut World, limit: Duration, end: web_time::Instant) {
        self.vm.last_steps((limit.as_secs_f64() * STEPS_A_SECOND) as u64);
        self.quietly(|host| {
            host.with_physics(world, |host, world| {
                let instances = host.state.instances.iter();
                let on = instances.filter(|i| i.kind == Kind::Behaviour && i.ready && host.is_on(world, i.entity));
                for id in on.map(|i| i.id).collect::<Vec<_>>() {
                    if web_time::Instant::now() < end {
                        host.last_call(id, Lifecycle::Quit);
                    }
                }
            });
        });
        self.collect_output();
    }
}
