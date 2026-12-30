//! `environment.blend_to`: how a scene goes over to a preset of its environment.
//!
//! The prelude leaves what scripts ask for in a list, and the host begins it after them. From then on each tick sets the
//! fields between where they were and what the preset says, through the registry, as a scene would. A field that has another
//! value than the last tick left was set by somebody else, a script or whoever plays with it in Hex, and keeps that.
//! The weather has a change of its own in the engine, which gets the fields of `weather` and `wind`. A day that goes on by
//! itself is nobody else: it goes on from where the preset has brought it.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::{AssetPath, Environment3D, FieldSet3D, EnvironmentPresets3D, Garments3D, Materials3D, between, eased, wrong_value};
use crate::gameplay::plane2d::seconds;
use crate::hidl::documents::PresetKind;
use crate::nature::{self, Change, ChangeState, WeatherNow};

const TYPE: &str = "Horizon.Rendering.Environment3D";

/// A preset that the scene goes over to, and the task of who asked for it.
#[derive(Clone)]
pub(super) struct Blend {
    task: TaskId,
    time: f32,
    passed: f32,
    fields: Vec<Going>,
    lut: Option<GoingLut>,
    /// The number of the change that the weather goes through.
    weather: Option<u64>,
}

#[derive(Clone)]
struct Going {
    name: String,
    from: Doc,
    to: Doc,
    /// What the last tick left.
    last: Doc,
}

/// Two tables for the colors count at once, one less and one more.
#[derive(Clone)]
struct GoingLut {
    from: (AssetPath, f32),
    to: (AssetPath, f32),
    last: f32,
}

struct Request {
    preset: String,
    time: f32,
    task: TaskId,
}

/// The field of a change of the weather that a field of the environment is.
fn weather_field<'a>(change: &'a mut Change, name: &str) -> Option<&'a mut Option<f32>> {
    Some(match name {
        "wind.strength" => &mut change.wind,
        "wind.direction" => &mut change.wind_direction,
        "wind.gusts" => &mut change.gusts,
        "weather.rain" => &mut change.rain,
        "weather.snow" => &mut change.snow,
        "weather.clouds" => &mut change.clouds,
        "weather.temperature" => &mut change.temperature,
        "weather.fog" => &mut change.fog,
        "weather.thunder" => &mut change.thunder,
        _ => return None,
    })
}

fn number(value: &Doc) -> Option<f32> {
    match value {
        Doc::Number(number) | Doc::Measure(number, _) => Some(*number as f32),
        _ => None,
    }
}

impl GoingLut {
    /// From what the scene has now to what the preset says of it. None if that is the same table.
    fn new(now: &Environment3D, preset: &FieldSet3D) -> Option<Self> {
        let grading = &now.grading;
        let Some(Doc::String(to)) = preset.get("grading.lut") else { return None };
        if grading.lut.as_str() == to {
            return None;
        }
        let share = preset.get("grading.lut_intensity").and_then(number).unwrap_or(grading.lut_intensity);
        let own = (grading.lut.clone(), if grading.lut.is_empty() { 0.0 } else { grading.lut_intensity });
        // In the middle of another blend the table goes on from which there is more.
        let from = grading.lut_before.clone().filter(|before| before.1 > own.1).unwrap_or(own);
        Some(Self { from, to: (AssetPath::new(to), if to.is_empty() { 0.0 } else { share }), last: f32::NAN })
    }

    /// Whether it is still this blend that sets the table.
    fn go(&mut self, now: &mut Environment3D, share: f32) -> bool {
        let grading = &mut now.grading;
        if !self.last.is_nan() && (grading.lut != self.to.0 || grading.lut_intensity != self.last) {
            grading.lut_before = None;
            return false;
        }
        self.last = self.to.1 * share;
        (grading.lut, grading.lut_intensity) = (self.to.0.clone(), self.last);
        let left = self.from.1 * (1.0 - share);
        grading.lut_before = (left > 0.0 && !self.from.0.is_empty()).then(|| (self.from.0.clone(), left));
        true
    }
}

impl Blend {
    fn takes_over(&mut self, other: &Self) {
        self.fields.retain(|going| other.fields.iter().all(|new| new.name != going.name));
        self.lut = self.lut.take().filter(|_| other.lut.is_none());
    }

    /// Sets the fields for a part of the way, `dt` seconds after the last ones.
    fn go(&mut self, registry: &Registry, world: &mut World, id: EntityId, share: f32, dt: f32) -> Result<(), String> {
        let read = |world: &World| FieldSet3D::new(&registry.read_component(world, id, TYPE).unwrap_or_default());
        let now = read(world);
        let day = world.get::<Environment3D>(id).map_or(0.0, |own| f64::from(own.hours_in(dt)));
        self.fields.retain(|going| match (now.get(&going.name), &going.last) {
            (Some(Doc::Number(now)), Doc::Number(last)) if day > 0.0 && going.name == "time_of_day" => {
                (now - last).rem_euclid(24.0) <= day * 1.01 + 1e-5
            }
            (now, last) => now == Some(last),
        });
        for going in &self.fields {
            registry.set_property(world, id, TYPE, &going.name, &between(&going.name, &going.from, &going.to, share))?;
        }
        if let (Some(lut), Some(own)) = (&mut self.lut, world.get_mut::<Environment3D>(id))
            && !lut.go(own, share)
        {
            self.lut = None;
        }
        // A component keeps a number in its own way, so what it has now counts and not what it was given.
        let now = read(world);
        for going in &mut self.fields {
            going.last = now.get(&going.name).cloned().unwrap_or(Doc::Null);
        }
        Ok(())
    }

    fn has_fields(&self) -> bool {
        !self.fields.is_empty() || self.lut.is_some()
    }
}

impl GameplayHost {
    /// What scripts have asked for since it was carried out last, the first one first.
    fn blends_asked(&self) -> Result<Vec<Request>, Trap> {
        let Some(view) = self.globals.environment.filter(|_| self.named.space.environment) else { return Ok(Vec::new()) };
        let heap = self.vm.heap();
        let mut asked = Vec::new();
        let mut next = heap.object(view)?.get("_blends").cloned();
        while let Some(Value::Object(request)) = next {
            let fields = heap.object(request)?;
            next = fields.get("before").cloned();
            let Some(Value::Task(task)) = fields.get("task") else { continue };
            let preset = match fields.get("preset") {
                Some(Value::Text(path)) => path.as_str().to_owned(),
                _ => String::new(),
            };
            let time = fields.get("time").and_then(seconds).unwrap_or(0.0);
            asked.push(Request { preset, time, task: heap.task(*task)?.id });
        }
        asked.reverse();
        Ok(asked)
    }

    /// Takes the tasks of new blends, which would end when tasks are delivered.
    pub(super) fn hold_blends(&mut self) -> Result<(), Trap> {
        for request in self.blends_asked()? {
            self.vm.hold_task(request.task);
        }
        Ok(())
    }

    /// Begins the blends that scripts asked for, in the order they asked.
    pub(super) fn carry_out_blends(&mut self, world: &mut World) -> Result<(), Trap> {
        let asked = self.blends_asked()?;
        if !asked.is_empty() {
            for request in asked {
                self.begin_blend(world, request);
            }
            if let Some(view) = self.globals.environment {
                self.vm.heap_mut().set_field(view, "_blends", Value::Null)?;
            }
        }
        // The weather of one whose task is paused stands still too.
        if let Some(now) = world.resources.get_mut::<WeatherNow>() {
            for blend in &self.state.blends {
                if let Some(number) = blend.weather {
                    now.hold(number, self.vm.stands_still(blend.task));
                }
            }
        }
        Ok(())
    }

    /// The preset in a file of the project, as the file is now.
    fn preset(&self, path: &str) -> Result<FieldSet3D, String> {
        let files = &self.environments;
        if !files.iter().any(|file| file.1 == path) {
            return Err(format!("preset `{path}` not found. Presets are listed under `environments.`"));
        }
        let assets = self.assets.as_ref().ok_or("the game has no files")?;
        let named = |name: &str| files.iter().find(|file| file.0 == name).map(|file| file.1.clone());
        let preset = FieldSet3D::load(PresetKind::Environment, path, |path| assets.text(path).map_err(|why| why.to_string()), named)?;
        match preset.fields.iter().find(|(name, _)| !self.registry.component_knows(TYPE, name)) {
            Some((name, _)) => Err(format!("{path}: the environment has no field `{name}`")),
            None => Ok(preset),
        }
    }

    /// Gives the world the presets of the project, which its volumes name, and says which of them are wrong.
    pub(super) fn provide_presets(&mut self, world: &mut World) {
        if self.environments.is_empty() && world.resources.get::<EnvironmentPresets3D>().is_none() {
            return;
        }
        let files: Vec<String> = self.environments.iter().map(|(_, path)| path.clone()).collect();
        let mut presets = Vec::with_capacity(files.len());
        for path in files {
            match self.preset(&path).and_then(|preset| match wrong_value(&preset) {
                Some(why) => Err(format!("{path}: {why}")),
                None => Ok(preset),
            }) {
                Ok(preset) => presets.push((AssetPath::new(&path), preset)),
                Err(why) => self.say(format!("Can't apply the environment preset. {why}")),
            }
        }
        world.resources.insert(EnvironmentPresets3D::new(presets));
        world.note_given();
    }

    /// Gives the world the material files of the project, and says what is wrong in them.
    pub(super) fn provide_materials(&mut self, world: &mut World) {
        let Some(assets) = &self.assets else { return };
        if self.materials.is_empty() && world.resources.get::<Materials3D>().is_none() {
            return;
        }
        let paths: Vec<String> = self.materials.iter().map(|(_, path)| path.clone()).collect();
        let (files, wrong) = Materials3D::load(&paths, |path| assets.text(path).map_err(|why| why.to_string()));
        files.provide(world);
        wrong.into_iter().for_each(|why| self.say(format!("Error in a material file. {why}")));
    }

    /// The same for the clothes.
    pub(super) fn provide_garments(&mut self, world: &mut World) {
        let Some(assets) = &self.assets else { return };
        if self.garments.is_empty() && world.resources.get::<Garments3D>().is_none() {
            return;
        }
        let paths: Vec<String> = self.garments.iter().map(|(_, path)| path.clone()).collect();
        let (files, wrong) = Garments3D::load(&paths, |path| assets.text(path).map_err(|why| why.to_string()));
        files.provide(world);
        wrong.into_iter().for_each(|why| self.say(format!("Error in a garment file. {why}")));
    }

    fn begin_blend(&mut self, world: &mut World, request: Request) {
        // One that was cancelled in the tick in which it was asked for never begins.
        if self.vm.task_is_done(request.task) {
            return;
        }
        self.vm.hold_task(request.task);
        let id = self.space.environment.filter(|id| world.get::<Environment3D>(*id).is_some());
        let read = id.ok_or_else(|| "the scene has no Environment3D".to_owned()).and_then(|id| Ok((id, self.preset(&request.preset)?)));
        let (id, preset) = match read {
            Ok(read) => read,
            Err(why) => {
                self.vm.end_task(request.task, PortableValue::Bool(false));
                self.say(format!("`environment.blend_to` has no effect: {why}"));
                return;
            }
        };
        let now = FieldSet3D::new(&self.registry.read_component(world, id, TYPE).unwrap_or_default());
        let lut = world.get::<Environment3D>(id).and_then(|own| GoingLut::new(own, &preset));
        let (mut change, mut has_weather, mut fields) = (Change::default(), false, Vec::new());
        for (name, to) in &preset.fields {
            if let Some(field) = weather_field(&mut change, name) {
                (*field, has_weather) = (number(to), true);
            } else if lut.is_none() || !name.starts_with("grading.lut") {
                let from = now.get(name).cloned().unwrap_or(Doc::Null);
                fields.push(Going { name: name.clone(), last: from.clone(), from, to: to.clone() });
            }
        }
        let weather = if has_weather {
            weather::ensure_weather(world);
            nature::change(world, &change, request.time).ok()
        } else {
            None
        };
        if fields.is_empty() && lut.is_none() && weather.is_none() {
            // A preset that says nothing is there as soon as it is asked for.
            self.vm.end_task(request.task, PortableValue::Bool(true));
            return;
        }
        let blend = Blend { task: request.task, time: request.time.max(0.0), passed: 0.0, fields, lut, weather };
        self.state.blends.iter_mut().for_each(|other| other.takes_over(&blend));
        // One without a time is there at once.
        self.step_blend(world, id, blend, 0.0);
    }

    /// Sets the fields of all blends for this tick, and ends the tasks of those that are over.
    pub(super) fn run_blends(&mut self, world: &mut World, dt: f32) {
        for blend in std::mem::take(&mut self.state.blends) {
            let id = self.space.environment.filter(|id| world.get::<Environment3D>(*id).is_some());
            let Some(id) = id else {
                self.vm.end_task(blend.task, PortableValue::Bool(false));
                continue;
            };
            if self.vm.task_is_done(blend.task) {
                self.stop_weather(world, &blend);
            } else if self.vm.stands_still(blend.task) {
                self.state.blends.push(blend);
            } else {
                self.step_blend(world, id, blend, dt);
            }
        }
    }

    fn step_blend(&mut self, world: &mut World, id: EntityId, mut blend: Blend, dt: f32) {
        blend.passed += dt;
        let is_over = blend.passed >= blend.time;
        let share = if is_over { 1.0 } else { eased(blend.passed / blend.time) };
        if blend.has_fields()
            && let Err(problem) = blend.go(&self.registry, world, id, share, dt)
        {
            self.say(format!("`environment.blend_to` can't set what the preset says: {problem}"));
        }
        let weather = blend.weather.map(|number| {
            world.resources.get::<WeatherNow>().map_or(ChangeState::TakenOver, |now| now.state(number))
        });
        let goes_on = weather == Some(ChangeState::UnderWay) || !is_over && blend.has_fields();
        if goes_on {
            self.state.blends.push(blend);
        } else {
            let arrived = blend.has_fields() || weather == Some(ChangeState::Arrived);
            self.vm.end_task(blend.task, PortableValue::Bool(arrived));
        }
    }

    /// The weather of a blend that a script cancelled stays as it is.
    fn stop_weather(&mut self, world: &mut World, blend: &Blend) {
        let under_way = |now: &WeatherNow| blend.weather.is_some_and(|number| now.state(number) == ChangeState::UnderWay);
        if let Some(now) = world.resources.get_mut::<WeatherNow>().filter(|now| under_way(now)) {
            now.hold(blend.weather.unwrap_or_default(), true);
        }
    }

    /// Ends what the scripts of a scene wanted of its environment, because the next one has another.
    pub(super) fn give_up_blends(&mut self) -> Result<(), Trap> {
        let asked = self.blends_asked()?.into_iter().map(|request| request.task);
        let running = std::mem::take(&mut self.state.blends).into_iter().map(|blend| blend.task);
        for task in asked.chain(running) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        if let Some(view) = self.globals.environment {
            self.vm.heap_mut().set_field(view, "_blends", Value::Null)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(fields: &[(&str, Doc)]) -> FieldSet3D {
        FieldSet3D { fields: fields.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect() }
    }

    fn going(registry: &Registry, world: &World, id: EntityId, to: &FieldSet3D) -> Blend {
        let now = FieldSet3D::new(&registry.read_component(world, id, TYPE).unwrap());
        let lut = GoingLut::new(world.get(id).unwrap(), to);
        let fields = to.fields.iter().filter(|(name, _)| !name.starts_with("grading.lut"));
        let fields = fields.map(|(name, to)| {
            let from = now.get(name).cloned().unwrap();
            Going { name: name.clone(), last: from.clone(), from, to: to.clone() }
        });
        Blend { task: TaskId::default(), time: 2.0, passed: 0.0, fields: fields.collect(), lut, weather: None }
    }

    #[test]
    fn a_scene_goes_over_to_a_preset_and_what_somebody_sets_stays() {
        let registry = Registry::standard();
        let mut world = World::new();
        let id = world.spawn("Sky");
        world.add(id, Environment3D::default());
        let own = |world: &World| world.get::<Environment3D>(id).unwrap().clone();
        let before = own(&world);
        let to = preset(&[
            ("fog.density", Doc::Number(0.4)),
            ("fog.color", Doc::Vector(vec![1.0, 0.0, 0.0, 1.0])),
            ("exposure.bias", Doc::Number(-2.0)),
            ("grading.tonemap", Doc::String("agx".into())),
        ]);
        let mut blend = going(&registry, &world, id, &to);
        blend.go(&registry, &mut world, id, 0.5, 0.0).unwrap();
        let half = own(&world);
        assert!((half.fog.density - (before.fog.density + 0.4) * 0.5).abs() < 1e-6, "{}", half.fog.density);
        assert_eq!(half.exposure.bias, -1.0);
        // A script looks away from the fog in the middle of it, and the rest goes on.
        world.get_mut::<Environment3D>(id).unwrap().fog.density = 0.05;
        blend.go(&registry, &mut world, id, 1.0, 0.0).unwrap();
        let after = own(&world);
        assert_eq!((after.fog.density, after.exposure.bias), (0.05, -2.0));
        assert_eq!((after.fog.color.r, after.fog.color.g), (1.0, 0.0));
        assert_eq!(after.grading.tonemap, crate::components3d::ToneMap3D::Agx);
        assert!(blend.has_fields() && blend.fields.iter().all(|going| going.name != "fog.density"));
        // Another preset takes over what both of them name.
        let other = going(&registry, &world, id, &preset(&[("exposure.bias", Doc::Number(1.0))]));
        blend.takes_over(&other);
        assert_eq!(blend.fields.len(), 2);
    }

    #[test]
    fn two_tables_for_the_colors_change_places() {
        let registry = Registry::standard();
        let mut world = World::new();
        let id = world.spawn("Sky");
        let mut own = Environment3D::default();
        (own.grading.lut, own.grading.lut_intensity) = (AssetPath::new("day.cube"), 0.8);
        world.add(id, own);
        let to = preset(&[("grading.lut", Doc::String("night.cube".into())), ("grading.lut_intensity", Doc::Number(0.6))]);
        let mut blend = going(&registry, &world, id, &to);
        blend.go(&registry, &mut world, id, 0.25, 0.0).unwrap();
        let grading = |world: &World| world.get::<Environment3D>(id).unwrap().grading.clone();
        let now = grading(&world);
        let (path, left) = now.lut_before.unwrap();
        assert_eq!((now.lut.as_str(), path.as_str()), ("night.cube", "day.cube"));
        assert!((now.lut_intensity - 0.15).abs() < 1e-6 && (left - 0.6).abs() < 1e-6, "{} {left}", now.lut_intensity);
        blend.go(&registry, &mut world, id, 1.0, 0.0).unwrap();
        let now = grading(&world);
        assert_eq!((now.lut_intensity, now.lut_before), (0.6, None));
        // One that the scene has already needs no way there.
        assert!(GoingLut::new(world.get(id).unwrap(), &to).is_none());
    }
}
