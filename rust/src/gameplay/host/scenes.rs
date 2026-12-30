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
    ahead: Option<bool>,
    fullscreen: Option<bool>,
    scene: Option<SceneChange>,
}

/// What a scene or the game ends with.
pub(super) struct Last {
    calls: VecDeque<(u32, Lifecycle)>,
    /// How much time is left for them, if there is a limit.
    left: Option<Duration>,
}

/// Where the prelude keeps what the scripts ask for.
#[derive(Clone, Copy)]
pub(super) struct Asked {
    quit: Global,
    ahead: Global,
    fullscreen: Global,
    pub fullscreen_now: Global,
    scene: Global,
    /// What `change_scene` gave along, for the behaviours of the next scene.
    values: Global,
    /// What the game keeps, and whether a script changed it.
    pub sounds: Global,
    pub rumble: Global,
    pub drawings: Global,
    pub tweens: Global,
    pub tweens_running: Global,
    pub cameras: Global,
    pub cutscene: Global,
    /// What the host set in scripts that have a hook for it.
    pub changes: Global,
    pub saves: Global,
    pub saves_changed: Global,
    pub buttons: Global,
    pub button_wanted: Global,
    pub button_heard: Global,
    /// Only in 3D.
    pub locomotion: Option<Global>,
    #[cfg(feature = "nanite")]
    pub navigation: Option<Global>,
    #[cfg(feature = "nanite")]
    pub cells: Global,
    #[cfg(feature = "nanite")]
    pub animation_events: Option<Global>,
}

impl Asked {
    pub fn find(names: &BTreeMap<String, Global>) -> Option<Self> {
        let find = |name: &str| names.get(name).copied();
        Some(Self {
            quit: find("quit_wanted")?,
            ahead: find("ahead_wanted")?,
            fullscreen: find("fullscreen_wanted")?,
            fullscreen_now: find("fullscreen_now")?,
            scene: find("scene_wanted")?,
            values: find("scene_values")?,
            sounds: find("sounds_wanted")?,
            rumble: find("rumble_wanted")?,
            drawings: find("drawings_wanted")?,
            tweens: find("tweens_wanted")?,
            tweens_running: find("tweens_running")?,
            cameras: find("cameras_wanted")?,
            cutscene: find("cutscene_wanted")?,
            changes: find("changes_wanted")?,
            saves: find("saves")?,
            saves_changed: find("saves_changed")?,
            buttons: find("buttons")?,
            button_wanted: find("button_wanted")?,
            button_heard: find("button_heard")?,
            locomotion: find("locomotion_wanted"),
            #[cfg(feature = "nanite")]
            navigation: find("navigation_wanted"),
            #[cfg(feature = "nanite")]
            cells: find("cells_wanted")?,
            #[cfg(feature = "nanite")]
            animation_events: find("animation_events_wanted"),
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
        self.hear_sounds()?;
        self.hear_rumble()?;
        let Asked { quit, ahead, fullscreen, scene, values, .. } = self.globals.asked;
        if self.state.begun && self.state.entered.take().is_some() {
            // Whoever comes into the scene later has nothing from the door.
            self.vm.set_global(values, Value::Null)?;
        }
        if *self.vm.global(quit)? == Value::Bool(true) {
            self.vm.set_global(quit, Value::Bool(false))?;
            self.wishes.quit = true;
        }
        if let Value::Bool(on) = *self.vm.global(ahead)? {
            self.vm.set_global(ahead, Value::Null)?;
            self.wishes.ahead = Some(on);
        }
        if let Value::Bool(on) = *self.vm.global(fullscreen)? {
            self.vm.set_global(fullscreen, Value::Null)?;
            self.wishes.fullscreen = Some(on);
        }
        let Value::Object(asked) = *self.vm.global(scene)? else { return Ok(None) };
        self.vm.set_global(scene, Value::Null)?;
        let asked = self.vm.heap().object(asked)?;
        let get = |name: &str| asked.get(name).cloned().unwrap_or(Value::Null);
        let (path, given, fade) = (get("scene"), get("values"), get("fade"));
        let known = |path: &str| self.rules.scenes.iter().any(|(_, known)| known == path);
        let Value::Text(path) = &path else {
            return Ok(Some(format!("change_scene requires a scene, {}", self.name_scenes())));
        };
        let path = path.as_str().to_owned();
        if !known(&path) {
            return Ok(Some(format!("change_scene: scene \"{path}\" not found, {}", self.name_scenes())));
        }
        let fade = match fade {
            Value::Null => None,
            Value::Seconds(time) => Some(time as f32),
            Value::Milliseconds(time) => Some(time as f32 / 1000.0),
            Value::Frames(frames) => Some(frames as f32 / 60.0),
            _ => return Ok(Some("the fade of change_scene must be a duration such as `0.5s`".into())),
        };
        self.vm.set_global(values, given)?;
        self.wishes.scene = Some(SceneChange { path, fade: fade.map(|time| time.max(0.0)) });
        Ok(None)
    }

    fn name_scenes(&self) -> String {
        let names: Vec<_> = self.rules.scenes.iter().map(|(name, _)| format!("scenes.{name}")).collect();
        match names.is_empty() {
            true => "but the project has none".into(),
            false => format!("for example {}", names.join(", ")),
        }
    }

    /// Whether a script called `quit()` since the last call. Whoever runs the game asks after a tick and ends the
    /// program then.
    pub fn take_quit(&mut self) -> bool {
        std::mem::take(&mut self.wishes.quit)
    }

    /// What a script last said with `simulate_ahead` since the last call.
    pub fn take_simulate_ahead(&mut self) -> Option<bool> {
        self.wishes.ahead.take()
    }

    /// What a script last said with `set_fullscreen` since the last call.
    pub fn take_fullscreen(&mut self) -> Option<bool> {
        self.wishes.fullscreen.take()
    }

    /// The scene a script wants to go to, if one said so since the last call. Of several the last one counts, and a game
    /// that ends goes nowhere.
    pub fn take_scene(&mut self) -> Option<SceneChange> {
        let change = self.wishes.scene.take().filter(|_| !self.wishes.quit)?;
        let scenes = self.rules.scenes.iter();
        self.destination = scenes.filter(|(_, path)| *path == change.path).map(|(name, _)| name.clone()).next();
        Some(change)
    }

    /// What was given along for the parameters of `behaviour` on `entity`: by `change_scene`, if that is written for the
    /// scene that has just begun, and by `spawn`, if it is written for the prefab of the copy that the entity is in.
    pub(super) fn brought(&self, world: &World, entity: EntityId, behaviour: &Behaviour) -> Vec<(String, Value)> {
        let Some((root, name)) = behaviour.target.as_deref().and_then(|target| target.split_once('.')) else {
            return vec![];
        };
        let values = match root {
            "scenes" if Some(name) == self.state.entered.as_deref() => match self.vm.global(self.globals.asked.values) {
                Ok(&Value::Object(values)) => Some(values),
                _ => None,
            },
            "prefabs" if !self.state.given.is_empty() => self.given(world, entity, name),
            _ => None,
        };
        let Some(values) = values else { return vec![] };
        let values = self.vm.heap().object(values).map(|values| values.iter());
        values.map_or_else(|_| vec![], |values| values.map(|(name, value)| (name.as_str().to_owned(), value.clone())).collect())
    }

    /// What `spawn` gave along to the copy of the prefab `name` that `entity` is in.
    fn given(&self, world: &World, entity: EntityId, name: &str) -> Option<Handle<Object>> {
        let heap = self.vm.heap();
        let Some(Value::Object(prefabs)) = heap.object(self.globals.anchor).ok()?.get("prefabs") else { return None };
        let prefabs = heap.object(*prefabs).ok()?;
        let found = prefabs.get(name).or_else(|| prefabs.get(&name.to_ascii_lowercase()));
        let Some(Value::Text(file)) = found else { return None };
        let mut within = Some(entity);
        while let Some(at) = within {
            let mut given = self.state.given.iter();
            if let Some((.., values)) = given.find(|(copy, path, _)| *copy == at && path == file.as_str()) {
                return Some(*values);
            }
            within = world.parent_of(at).flatten();
        }
        None
    }

    pub(in crate::gameplay) fn take_wishes(&mut self) -> Wishes {
        std::mem::take(&mut self.wishes)
    }

    pub(in crate::gameplay) fn set_wishes(&mut self, wishes: Wishes) {
        self.wishes = wishes;
    }

    /// Ends everything the scripts have in `world`, which is thrown away then: `on disable` and `on destroy` run as for
    /// `destroy`, and what waits is over.
    ///
    /// Gives `false` while a debugger holds one of them. Then the world has to stay as it is, and whoever runs the game
    /// goes on drawing it, hands over what the debugger says and calls this again with every picture until it gives
    /// `true`. Whoever goes on to [`begin_scene`](Self::begin_scene) before leaves out the rest.
    pub fn leave_scene(&mut self, world: &mut World) -> bool {
        if self.last.is_none() {
            self.give_up_tick();
            let instances = self.state.instances.iter().filter(|_| self.fault.is_none());
            let calls = instances.flat_map(|i| [(i.id, Lifecycle::Disable), (i.id, Lifecycle::Destroy)]).collect();
            self.last = Some(Last { calls, left: None });
            let _ = self.give_up_cutscene();
        }
        let is_over = self.run_last(world);
        if is_over {
            self.last = None;
            self.end_scripts_of_scene();
        }
        is_over
    }

    /// Goes on with the calls that the scene or the game ends with. Whether all are over.
    fn run_last(&mut self, world: &mut World) -> bool {
        let Some(mut last) = self.last.take() else { return true };
        let start = web_time::Instant::now();
        let is_over = self.with_physics(world, |host, world| {
            host.seeing(world, |host| {
                while host.finish_last() {
                    let in_time = last.left.is_none_or(|left| start.elapsed() < left);
                    let Some((id, hook)) = last.calls.pop_front().filter(|_| in_time) else { return true };
                    host.last_call(id, hook);
                }
                false
            })
        });
        // The time in which a debugger holds a script isn't the game's.
        last.left = last.left.map(|left| left.saturating_sub(start.elapsed()));
        self.last = Some(last);
        self.collect_output();
        is_over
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
        if self.last.take().is_some() {
            self.give_up_tick();
        }
        self.end_scripts_of_scene();
        self.vm.abandon();
        let heap = self.vm.heap_mut();
        for (_, view) in self.state.views.0.iter().flatten() {
            // A variable may still hold it, and an entity of the next scene may get its number.
            heap.set_field(view.handle, "enabled", Value::Bool(false))?;
            heap.set_field(view.handle, "id", Value::Int(-1))?;
        }
        heap.remove_field(self.globals.anchor, "views")?;
        let _ = heap.remove_field(self.globals.anchor, GIVEN);
        // What the last scripts of the old scene asked for has nothing to come to.
        self.take_queues()?;
        let Asked { scene, sounds, rumble, drawings, tweens, tweens_running, changes, .. } = self.globals.asked;
        for asked in [scene, sounds, rumble, drawings, tweens, tweens_running, changes] {
            self.vm.set_global(asked, Value::Null)?;
        }
        self.vm.set_global(self.globals.asked.quit, Value::Bool(false))?;
        for tween in &self.state.tweens {
            self.vm.end_task(tween.task, hidl_runtime::PortableValue::Bool(false));
        }
        self.give_up_cutscene()?;
        self.give_up_cameras()?;
        #[cfg(feature = "nanite")]
        {
            self.give_up_weather()?;
            self.give_up_blends()?;
            self.give_up_orders()?;
            self.give_up_navigation()?;
            self.give_up_cells()?;
            self.give_up_animation_events()?;
            self.give_up_explosions()?;
        }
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
        self.states.next_scene();
        self.sprite_frames.clear();
        self.scene_paths.clear();
        self.pipeline = None;
        self.touched = Touched::default();
        self.above = Above::default();
        self.changes = Changes::default();
        self.names = Names::default();
        self.other_entities = true;
        self.sounds.start_again();
        #[cfg(feature = "nanite")]
        {
            (self.space.environment, self.space.day_phase) = (None, None);
            self.space.contacts.clear();
            self.space.touches.clear();
            self.space.breaks.clear();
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
    ///
    /// Gives `false` while a debugger holds one of them, as [`leave_scene`](Self::leave_scene) does, and has to be called
    /// again then. The time stands still meanwhile, and `limit` counts from the first call only.
    pub fn end_game(&mut self, world: &mut World, limit: Duration) -> bool {
        if self.last.take_if(|last| last.left.is_none()).is_some() {
            // In the middle of leaving a scene.
            self.give_up_tick();
            self.end_scripts_of_scene();
        }
        if self.last.is_none()
            && !self.is_stopped()
            && self.fault.is_none()
            && !std::mem::replace(&mut self.has_ended, true)
        {
            self.vm.last_steps((limit.as_secs_f64() * STEPS_A_SECOND) as u64);
            let instances = self.state.instances.iter();
            let on = instances.filter(|i| i.kind == Kind::Behaviour && i.ready && self.is_on(world, i.entity));
            let calls = on.map(|i| (i.id, Lifecycle::Quit)).collect();
            self.last = Some(Last { calls, left: Some(limit) });
            let _ = self.give_up_cutscene();
        }
        if !self.run_last(world) {
            return false;
        }
        let left = self.last.take().and_then(|last| last.left).unwrap_or(limit);
        self.finish_saves(web_time::Instant::now() + left);
        true
    }
}
