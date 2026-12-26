//! `cutscene.play`: a scene that plays by itself while the player looks on.
//!
//! The scene is a task of the scripts like any other. As long as it goes on the host keeps the input from the scripts, and it
//! notes through which camera the game was shown before. Once the task has ended, however it ended, all of that goes back.
//!
//! Skipping changes nothing for the scripts. Their ticks go on as always, so everybody ends where the scene leaves them, and
//! nobody has to write its end a second time. Only whoever runs the game draws none of those ticks and waits for none, as
//! long as [`GameplayHost::is_skipping`] says so.
use hidl_runtime::{PortableValue, TaskId, TaskStatus};
use horizon_camera::Letterbox;

use super::{cameras::shown_camera, *};
use crate::gameplay::input::POINTER;

/// Seconds of the game within which the rest of a scene has to be through once somebody skipped it.
const PATIENCE: f32 = 120.0;
/// Seconds in which the bars come and go.
const SLIDE: f32 = 0.4;

#[derive(Clone)]
pub(super) struct Cutscene {
    /// The task of the script. The prelude keeps it alive.
    scene: TaskId,
    /// What `play` gave.
    result: TaskId,
    /// The action that skips it.
    skip: Option<Text>,
    letterbox: bool,
    /// Whether the player keeps the controls.
    controls: bool,
    /// The camera that the game goes back to, if there was one. None until the host has looked.
    before: Option<Option<EntityId>>,
    /// Where the pointer was when it began. It stays there.
    pointer: Option<[f32; 2]>,
    /// For how many seconds it has gone on since somebody skipped it.
    skipped: Option<f32>,
}

impl GameplayHost {
    /// Takes the scene that a script wants to play, with the task of `play`, which would end when tasks are delivered.
    pub(super) fn hold_cutscene(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.cutscene;
        let Value::Object(request) = *self.vm.global(wanted)? else { return Ok(()) };
        self.vm.set_global(wanted, Value::Null)?;
        let heap = self.vm.heap();
        let fields = heap.object(request)?;
        let is_set = |name: &str| matches!(fields.get(name), Some(Value::Bool(true)));
        let (Some(Value::Task(scene)), Some(Value::Task(result))) = (fields.get("scene"), fields.get("task")) else {
            return Ok(());
        };
        let skip = match fields.get("skip") {
            Some(Value::Text(action)) => Some(action.clone()),
            _ => None,
        };
        let playing = Cutscene {
            scene: heap.task(*scene)?.id,
            result: heap.task(*result)?.id,
            skip,
            letterbox: is_set("letterbox"),
            controls: is_set("controls"),
            before: None,
            pointer: None,
            skipped: None,
        };
        self.vm.hold_task(playing.result);
        self.state.cutscene = Some(playing);
        Ok(())
    }

    /// Takes a new scene and notes through which camera the game is shown. That has to come before the cameras that the
    /// scene shows.
    pub(super) fn begin_cutscene(&mut self, world: &World) -> Result<(), Trap> {
        self.hold_cutscene()?;
        if let Some(playing) = &mut self.state.cutscene {
            playing.before.get_or_insert_with(|| shown_camera(world));
        }
        Ok(())
    }

    /// Puts everything back once the scene has ended. This comes behind the scripts and what they asked of the cameras.
    pub(super) fn end_cutscene(&mut self, world: &mut World) -> Result<(), Trap> {
        let Some(playing) = &mut self.state.cutscene else { return Ok(()) };
        if !self.vm.task_is_done(playing.scene) {
            // Whoever stops what `play` gave skips it too. A scene that is cut off in its middle would leave a door half open.
            if self.vm.task_is_done(playing.result) {
                playing.skipped.get_or_insert(0.0);
            }
            return Ok(());
        }
        let Some(playing) = self.state.cutscene.take() else { return Ok(()) };
        let is_through = matches!(self.vm.task_status(playing.scene), Some(TaskStatus::Completed(_)));
        if let Some(camera) = playing.before.flatten() {
            self.cut_to(world, camera);
        }
        if playing.skipped.is_some() {
            // Whoever waited for `play` goes on in the next tick, and may want another scene at once.
            self.state.was_skipped = true;
            // Nobody saw the bars go.
            self.state.bars = 0.0;
            world.resources.remove::<Letterbox>();
        }
        self.show_playing(false)?;
        self.vm.end_task(playing.result, PortableValue::Bool(is_through && playing.skipped.is_none()));
        Ok(())
    }

    /// Writes `cutscene.playing`. The prelude lets go of the task of a scene that is over.
    fn show_playing(&mut self, plays: bool) -> Result<(), Trap> {
        let view = self.globals.cutscene;
        let heap = self.vm.heap_mut();
        heap.set_field(view, "playing", Value::Bool(plays))?;
        if !plays {
            heap.set_field(view, "_scene", Value::Null)?;
        }
        Ok(())
    }

    /// Moves the bars, and stops a scene that doesn't come to its end although nobody looks on any more.
    pub(super) fn run_cutscene(&mut self, world: &mut World, dt: f32) {
        self.state.was_skipped = false;
        let playing = self.state.cutscene.as_mut();
        let has_bars = playing.as_ref().is_some_and(|playing| playing.letterbox);
        let before = self.state.bars;
        let way = if has_bars { dt } else { -dt };
        let now = (before + way / SLIDE).clamp(0.0, 1.0);
        self.state.bars = now;
        if before > 0.0 || now > 0.0 {
            world.resources.insert(Letterbox { share: [before, now] });
        } else if world.resources.contains::<Letterbox>() {
            world.resources.remove::<Letterbox>();
        }
        let Some((scene, skipped)) = playing.and_then(|playing| Some((playing.scene, playing.skipped.as_mut()?))) else { return };
        *skipped += dt;
        if *skipped >= PATIENCE {
            *skipped = 0.0;
            self.vm.cancel_task(scene);
            self.say(format!(
                "The cutscene went on for {PATIENCE} seconds of the game after it was skipped, so it was stopped in its middle. \
                 It waits for something that doesn't come. `within` ends such a wait, as in `await this.arrived() within 10s`."
            ));
        }
    }

    /// The input as the scripts get it while a scene plays: nothing is pressed, and the pointer stays where it is. The action
    /// that skips it is heard here and nowhere else, or the hero would jump with it.
    pub(super) fn input_of_cutscene(&mut self, input: &TickInput) -> Option<TickInput> {
        let playing = self.state.cutscene.as_mut()?;
        let is_pressed = |wanted: &Text| input.actions.iter().any(|(action, .., pressed)| *pressed && action == wanted.as_str());
        if playing.skip.as_ref().is_some_and(is_pressed) {
            playing.skipped.get_or_insert(0.0);
        }
        if playing.controls {
            return None;
        }
        let axis = |name: &str| input.actions.iter().find(|(action, ..)| action == name).map_or(0.0, |(_, axis, ..)| *axis);
        let pointer = *playing.pointer.get_or_insert_with(|| POINTER.map(axis));
        let mut input = input.clone();
        for (action, axis, held, pressed) in &mut input.actions {
            let at = POINTER.iter().position(|name| *name == action.as_str());
            (*axis, *held, *pressed) = (at.map_or(0.0, |at| pointer[at]), false, false);
        }
        Some(input)
    }

    /// Whether somebody skipped a scene that isn't through yet, or whose end the scripts haven't heard of. Whoever runs the
    /// game lets the ticks follow each other as fast as it can then, behind something that hides them. Nothing is wrong if
    /// it doesn't, it only takes longer.
    pub fn is_skipping(&self) -> bool {
        self.fault.is_none() && !self.is_stopped() && (self.is_unseen() || self.state.was_skipped)
    }

    /// Whether the scene that plays goes on without anybody who sees or hears it.
    pub(super) fn is_unseen(&self) -> bool {
        self.state.cutscene.as_ref().is_some_and(|playing| playing.skipped.is_some())
    }

    /// Forgets the scene that plays, because the world it plays in ends. Its last hooks may save then.
    pub(super) fn give_up_cutscene(&mut self) -> Result<(), Trap> {
        self.hold_cutscene()?;
        if let Some(playing) = self.state.cutscene.take() {
            self.vm.end_task(playing.result, PortableValue::Bool(false));
        }
        self.state.bars = 0.0;
        self.state.was_skipped = false;
        self.show_playing(false)
    }
}
