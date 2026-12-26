//! `show` of a `Camera2D` and a `Camera3D`, and `look_at` of a `Camera3D`.
//!
//! What scripts ask for waits in a list of the prelude, the last one first, as orders to agents do. The way of the view from
//! one camera to the next is a resource of the world, which whoever draws it looks at. What stands here is how far it is and
//! who waits for its end.
use hidl_runtime::{PortableValue, TaskId};
use horizon_camera::{ActiveCamera2D, Camera2DControllerComponent, CameraFade2D, show_camera};
use horizon_tween::Easing;

use super::{
    tweens::{NEARLY, easing_of},
    *,
};
#[cfg(feature = "nanite")]
use crate::components3d::{Camera3D, CameraAim3D, CameraAims3D, CameraFade3D, SeenView3D, active_camera};
use crate::gameplay::plane2d::seconds;
#[cfg(feature = "nanite")]
use crate::gameplay::view3d::read_vec3;

/// What the host knows of where the view goes. It belongs to the state of a game, so going back leads into the middle of it.
#[derive(Clone, Default)]
pub(super) struct Cameras {
    asked: Vec<Asked>,
    fade: Option<Fade>,
}

#[derive(Clone)]
struct Asked {
    camera: EntityId,
    does: Does,
}

#[derive(Clone)]
enum Does {
    Show(Show),
    /// Lets go of what it looks at with `None`.
    #[cfg(feature = "nanite")]
    LookAt(Option<CameraAim3D>),
}

#[derive(Clone)]
struct Show {
    /// In seconds. A cut has none.
    fade: f64,
    easing: Easing,
    /// None for the host's own.
    task: Option<TaskId>,
}

/// A way that the view is on. At its end it stays for one more tick, because the picture is between the last two.
#[derive(Clone)]
struct Fade {
    to: EntityId,
    age: f64,
    /// In seconds.
    length: f64,
    easing: Easing,
    /// Who waits for its end. The last one can stop and pause it.
    tasks: Vec<TaskId>,
}

impl Fade {
    fn is_there(&self) -> bool {
        self.age >= self.length
    }
}

/// Whether the entity has a camera that is switched on, so that the game can be shown through it.
fn can_show(world: &World, id: EntityId) -> bool {
    let has = |entity: &horizon_scene::Entity| {
        #[cfg(feature = "nanite")]
        if entity.enabled_components::<Camera3D>().next().is_some() {
            return true;
        }
        entity.enabled_components::<Camera2DControllerComponent>().next().is_some()
    };
    world.entity(id).is_some_and(has) && world.hierarchy_enabled(id)
}

/// The entity through whose camera the game is shown.
pub(super) fn shown_camera(world: &World) -> Option<EntityId> {
    #[cfg(feature = "nanite")]
    if let Some(id) = active_camera(world) {
        return Some(id);
    }
    world.resources.get::<ActiveCamera2D>().map(|active| active.source.owner)
}

/// Makes this camera the only one that is `active`.
fn switch_to(world: &mut World, to: EntityId) {
    #[cfg(feature = "nanite")]
    if world.get::<Camera3D>(to).is_some() {
        let others = world.query::<Camera3D>().filter(|(id, camera)| camera.active != (*id == to));
        let others: Vec<EntityId> = others.map(|(id, _)| id).collect();
        for id in others {
            if let Some(camera) = world.get_mut::<Camera3D>(id) {
                camera.active = id == to;
            }
        }
        return;
    }
    show_camera(world, to);
}

/// Has the view set out for a camera from where it is now. `false` if it is nowhere yet.
fn set_out(world: &mut World, before: Option<EntityId>, to: EntityId) -> bool {
    let Some(before) = before else { return false };
    #[cfg(feature = "nanite")]
    if world.get::<Camera3D>(to).is_some() {
        let Some(view) = CameraFade3D::shown(world, before, 1.0) else { return false };
        // In the middle of another way there is no camera that it comes from.
        let from = (CameraFade3D::share_of(world, before, 1.0) == 1.0).then_some(before);
        world.resources.insert(CameraFade3D { from, view, to, share: [0.0; 2] });
        return true;
    }
    let Some(view) = ActiveCamera2D::shown(world) else { return false };
    let is_there = world.resources.get::<CameraFade2D>().is_none_or(|fade| fade.share == 1.0 || fade.to != before);
    world.resources.insert(CameraFade2D { from: is_there.then_some(before), view: view.camera, to, share: 0.0 });
    true
}

/// Moves the view on. What it comes from is noted anew, for the case that it is gone in the next tick.
fn go_on(world: &mut World, share: f32) {
    #[cfg(feature = "nanite")]
    if let Some(from) = world.resources.get::<CameraFade3D>().map(|fade| fade.from) {
        let view = from.and_then(|from| SeenView3D::of(world, from, 1.0));
        if let Some(fade) = world.resources.get_mut::<CameraFade3D>() {
            fade.share = [fade.share[1], share];
            if let Some(view) = view {
                fade.view = view;
            }
        }
    }
    if let Some(from) = world.resources.get::<CameraFade2D>().map(|fade| fade.from) {
        let view = from.and_then(|from| Some(world.get::<Camera2DControllerComponent>(from)?.camera));
        if let Some(fade) = world.resources.get_mut::<CameraFade2D>() {
            fade.share = share;
            fade.view = view.unwrap_or(fade.view);
        }
    }
}

/// From now on the view is that of the camera alone.
fn arrive(world: &mut World) {
    #[cfg(feature = "nanite")]
    world.resources.remove::<CameraFade3D>();
    world.resources.remove::<CameraFade2D>();
}

impl GameplayHost {
    /// The entity whose number the host wrote into a view.
    pub(super) fn entity_of(&self, key: Option<&Value>) -> Option<EntityId> {
        let Some(Value::Int(key)) = key else { return None };
        self.state.views.entity(*key as u64)
    }

    /// Takes what scripts asked for since the last time, with the tasks, which would end when tasks are delivered.
    pub(super) fn hold_cameras(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.cameras;
        let mut next = match self.vm.global(wanted)? {
            Value::Null => return Ok(()),
            next => next.clone(),
        };
        self.vm.set_global(wanted, Value::Null)?;
        let mut requests = Vec::new();
        while let Value::Object(request) = next {
            requests.push(request);
            next = self.vm.heap().object(request)?.get("before").cloned().unwrap_or(Value::Null);
        }
        for request in requests.into_iter().rev() {
            let heap = self.vm.heap();
            let fields = heap.object(request)?;
            let camera = self.entity_of(fields.get("entity"));
            let Some(Value::Task(task)) = fields.get("task") else {
                #[cfg(feature = "nanite")]
                if let Some(camera) = camera {
                    let at = match fields.get("place") {
                        Some(Value::Object(entity)) => self.entity_of(heap.object(*entity)?.get("id")).map(CameraAim3D::Entity),
                        Some(place) => read_vec3(heap, place).map(CameraAim3D::Place),
                        None => None,
                    };
                    self.state.cameras.asked.push(Asked { camera, does: Does::LookAt(at) });
                }
                continue;
            };
            let task = heap.task(*task)?.id;
            let fade = fields.get("fade").and_then(seconds).map_or(0.0, f64::from);
            let easing = easing_of(fields.get("ease").unwrap_or(&Value::Null));
            // One that was stopped in the tick in which it was asked for never begins.
            if !self.vm.hold_task(task) {
                continue;
            }
            match (camera, easing) {
                (Some(camera), Ok(easing)) => {
                    let show = Show { fade, easing, task: Some(task) };
                    self.state.cameras.asked.push(Asked { camera, does: Does::Show(show) });
                }
                (_, easing) => {
                    self.vm.end_task(task, PortableValue::Bool(false));
                    if let Err(problem) = easing {
                        self.say(format!("`show` of a camera: {problem}"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Does what the scripts asked of the cameras.
    pub(super) fn carry_out_cameras(&mut self, world: &mut World) -> Result<(), Trap> {
        self.hold_cameras()?;
        for Asked { camera, does } in std::mem::take(&mut self.state.cameras.asked) {
            match does {
                Does::Show(show) if show.task.is_some_and(|task| self.vm.task_is_done(task)) => {}
                Does::Show(show) => self.show(world, camera, show),
                #[cfg(feature = "nanite")]
                Does::LookAt(at) => world.resources.get_or_default::<CameraAims3D>().look_at(camera, at),
            }
        }
        Ok(())
    }

    /// Shows the game through this camera at once, unless it is already.
    pub(super) fn cut_to(&mut self, world: &mut World, camera: EntityId) {
        if can_show(world, camera) && shown_camera(world) != Some(camera) {
            self.show(world, camera, Show { fade: 0.0, easing: Easing::Linear, task: None });
        }
    }

    fn show(&mut self, world: &mut World, to: EntityId, Show { fade: length, easing, task }: Show) {
        if !can_show(world, to) {
            self.end_all(task, false);
            if let Some(entity) = world.entity(to) {
                self.say(format!("`show`: the camera of `{}` is switched off, so nothing can be seen through it.", entity.name));
            }
            return;
        }
        let before = shown_camera(world);
        let under_way = self.state.cameras.fade.take_if(|fade| !fade.is_there());
        let mut tasks = match under_way {
            // Who waits for the same camera is content with the later end.
            Some(fade) if fade.to == to => fade.tasks,
            None if before == Some(to) => return self.end_all(task, true),
            Some(fade) => {
                self.end_all(fade.tasks, false);
                Vec::new()
            }
            None => Vec::new(),
        };
        tasks.extend(task);
        let fades = length > 0.0 && set_out(world, before, to);
        switch_to(world, to);
        if fades {
            self.state.cameras.fade = Some(Fade { to, age: 0.0, length, easing, tasks });
            return;
        }
        self.state.cameras.fade = None;
        arrive(world);
        // It isn't seen on its way to where a script put it before the cut.
        world.snap(to);
        self.end_all(tasks, true);
    }

    fn end_all(&mut self, tasks: impl IntoIterator<Item = TaskId>, is_there: bool) {
        for task in tasks {
            self.vm.end_task(task, PortableValue::Bool(is_there));
        }
    }

    /// Moves the view on by one tick, and ends the tasks of those who wait for its end. One that a script stopped is there
    /// at once, because there is nothing to be seen halfway.
    pub(super) fn run_cameras(&mut self, world: &mut World, dt: f32) {
        let Some(mut fade) = self.state.cameras.fade.take() else { return };
        if fade.is_there() {
            return arrive(world);
        }
        if shown_camera(world) != Some(fade.to) {
            // A script made another one `active`, or this one is gone.
            arrive(world);
            return self.end_all(fade.tasks, false);
        }
        let last = fade.tasks.last().copied();
        let is_stopped = last.is_some_and(|task| self.vm.task_is_done(task));
        if is_stopped {
            fade.age = fade.length;
        } else if !last.is_some_and(|task| self.vm.stands_still(task)) {
            fade.age += f64::from(dt);
        }
        if fade.age + NEARLY >= fade.length {
            fade.age = fade.length;
            self.end_all(std::mem::take(&mut fade.tasks), true);
        }
        go_on(world, if fade.is_there() { 1.0 } else { fade.easing.apply((fade.age / fade.length) as f32) });
        self.state.cameras.fade = Some(fade);
    }

    /// Ends what the scripts of a scene wanted of its cameras, because the next one has others.
    pub(super) fn give_up_cameras(&mut self) -> Result<(), Trap> {
        self.hold_cameras()?;
        let Cameras { asked, fade } = std::mem::take(&mut self.state.cameras);
        let asked = asked.into_iter().filter_map(|asked| match asked.does {
            Does::Show(show) => show.task,
            #[cfg(feature = "nanite")]
            Does::LookAt(_) => None,
        });
        let waiting = fade.into_iter().flat_map(|fade| fade.tasks);
        self.end_all(asked.chain(waiting).collect::<Vec<_>>(), false);
        Ok(())
    }
}
