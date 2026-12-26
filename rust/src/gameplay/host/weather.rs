//! `weather`: how scripts read the weather of a scene and make another one.
//!
//! Its object shows the weather as it is now. The host writes it before the scripts run and looks behind them which fields
//! have another value: a field that is set counts at once and ends a change that was on its way. What `change` asks for waits
//! in a list, each with what the fields held then, so that everything happens in the order the scripts said it.
use hidl_runtime::{PortableValue, TaskId};

use super::*;
use crate::components3d::Environment3D;
use crate::nature::{self, Change, ChangeState, Weather, WeatherNow, weather_owner};
use crate::gameplay::{convert::as_f64, plane2d::seconds};

/// What can be set. All but the last can go over slowly, in the order of [`Change`].
const FIELDS: [&str; 10] = ["wind", "wind_direction", "gusts", "rain", "snow", "clouds", "temperature", "fog", "thunder", "dry_time"];
const CHANGES: usize = 9;
const DIRECTION: usize = 1;
const DRY_TIME: usize = 9;
/// What can only be read.
const TRACES: [&str; 3] = ["wetness", "puddles", "snow_depth"];

const NO_WEATHER: &str = "This scene has no `Environment3D` that is switched on. Give one of its entities `Environment3D environment { },`.";

/// Gives the scene's `Environment3D` its weather, if scripts ask for it and the scene says nothing of it.
pub(super) fn ensure_weather(world: &mut World) {
    if weather_owner(world).is_some() {
        return;
    }
    let is_on = |entity: &crate::scene::Entity| entity.enabled_components::<Environment3D>().next().is_some();
    let found = world.iter().find(|(_, entity)| is_on(entity)).map(|(id, _)| id);
    // One that is there and switched off belongs to a component that is.
    if let Some(id) = found.filter(|id| world.get::<Weather>(*id).is_none()) {
        world.add(id, Weather::default());
    }
}

/// Whether a scene has a weather that could change, for whoever asks for a change.
pub(in crate::gameplay) fn has_weather(world: &World) -> Result<(), &'static str> {
    weather_owner(world).map(drop).ok_or(NO_WEATHER)
}

/// What the host knows of it. It belongs to the state of a game, so going back leads into the middle of a change.
#[derive(Clone, Default)]
pub(super) struct Weathering {
    /// The fields as the scripts found them. None in a new scene until they are shown, because the object has what the prelude
    /// or the scene before put there, and nobody has set that.
    shown: Option<[f32; FIELDS.len()]>,
    waiting: Vec<Waiting>,
}

/// A change whose task goes on.
#[derive(Clone)]
struct Waiting {
    /// What [`nature::change`] gave.
    number: u64,
    task: TaskId,
    named: [bool; CHANGES],
}

struct Request {
    to: [Option<f32>; FIELDS.len()],
    /// Without one it is there at once, and the object has it already.
    time: Option<f32>,
    had: [Option<f32>; FIELDS.len()],
    task: TaskId,
}

fn change_to(to: impl Fn(usize) -> Option<f32>) -> Change {
    Change {
        wind: to(0),
        wind_direction: to(1),
        gusts: to(2),
        rain: to(3),
        snow: to(4),
        clouds: to(5),
        temperature: to(6),
        fog: to(7),
        thunder: to(8),
    }
}

fn numbers(fields: &Fields) -> [Option<f32>; FIELDS.len()] {
    FIELDS.map(|name| fields.get(name).and_then(as_f64).map(|number| number as f32).filter(|number| number.is_finite()))
}

/// The weather as it is now, and what it has left on the ground.
fn weather_now(world: &World, owner: Option<EntityId>) -> ([f32; FIELDS.len()], [f32; TRACES.len()]) {
    let own = owner.and_then(|id| world.get::<Weather>(id));
    let first;
    let now = match world.resources.get::<WeatherNow>() {
        Some(now) => now,
        // Before its first turn it is what the scene says.
        None => {
            first = WeatherNow::settled(own.unwrap_or(&Weather::default()), 0.0);
            &first
        }
    };
    let there = now.outside();
    let dry_time = own.map_or(Weather::default().dry_time, |own| own.dry_time);
    let (wind, direction, gusts) = (now.wind(), now.wind_direction(), now.blowing().gusts);
    let fields = [wind, direction, gusts, there.rain, there.snow, there.clouds, there.temperature, there.fog, there.thunder, dry_time];
    (fields, [there.wetness, there.puddles, there.snow_depth])
}

/// The part of the day in the environment that counts, which is `known` as long as that is switched on. None without a time of day.
fn phase_now(world: &World, known: Option<EntityId>) -> Option<DayPhase> {
    let own = |id: EntityId| world.entity(id)?.enabled_components::<Environment3D>().next();
    let there = known.and_then(own).or_else(|| world.iter().find_map(|(id, _)| own(id)));
    there?.time_of_day.map(DayPhase::at)
}

impl GameplayHost {
    /// Shows the scripts what part of the day it is, `environment.day_phase`.
    pub(super) fn show_day(&mut self, world: &World) -> Result<(), Trap> {
        let Some(view) = self.globals.environment.filter(|_| self.named.space.environment) else { return Ok(()) };
        let now = phase_now(world, self.space.environment).map(DayPhase::name);
        let heap = self.vm.heap_mut();
        let is_there = match heap.object(view)?.get("day_phase") {
            Some(Value::Text(text)) => now.is_some_and(|now| text.as_str() == now),
            _ => now.is_none(),
        };
        if !is_there {
            heap.set_field(view, "day_phase", now.map_or(Value::Null, |now| Value::Text(now.into())))?;
        }
        Ok(())
    }

    /// The part of the day that has just begun. The one that a scene begins in is no news.
    pub(super) fn next_phase(&mut self, world: &World) -> Option<DayPhase> {
        let now = phase_now(world, self.space.environment)?;
        let before = self.space.day_phase.replace(now)?;
        (before != now).then_some(now)
    }

    /// Shows the scripts the weather as it is now.
    pub(super) fn show_weather(&mut self, world: &World) -> Result<(), Trap> {
        let Some(view) = self.globals.weather.filter(|_| self.named.space.weather) else { return Ok(()) };
        let (now, traces) = weather_now(world, weather_owner(world));
        let heap = self.vm.heap_mut();
        let before = numbers(heap.object(view)?);
        for (at, name) in FIELDS.into_iter().enumerate().filter(|(at, _)| before[*at] != Some(now[*at])) {
            let value = if at == DIRECTION { Value::Degrees(f64::from(now[at])) } else { Value::F32(now[at]) };
            heap.set_field(view, name, value)?;
        }
        for (name, now) in TRACES.into_iter().zip(traces) {
            if heap.object(view)?.get(name).and_then(read_f32) != Some(now) {
                heap.set_field(view, name, Value::F32(now))?;
            }
        }
        self.state.weather.shown = Some(now);
        Ok(())
    }

    /// The changes that scripts have asked for since the last one was carried out, the first one first.
    fn weather_asked(&self) -> Result<Vec<Request>, Trap> {
        let Some(view) = self.globals.weather.filter(|_| self.named.space.weather) else { return Ok(Vec::new()) };
        let heap = self.vm.heap();
        let mut asked = Vec::new();
        let mut next = heap.object(view)?.get("_asked").cloned();
        while let Some(Value::Object(request)) = next {
            let fields = heap.object(request)?;
            next = fields.get("before").cloned();
            let (Some(Value::Task(task)), Some(Value::Object(had))) = (fields.get("task"), fields.get("had")) else { continue };
            asked.push(Request {
                to: numbers(fields),
                time: fields.get("time").and_then(seconds),
                had: numbers(heap.object(*had)?),
                task: heap.task(*task)?.id,
            });
        }
        asked.reverse();
        Ok(asked)
    }

    /// Takes the tasks of new changes, which would end when tasks are delivered.
    pub(super) fn hold_weather(&mut self) -> Result<(), Trap> {
        for request in self.weather_asked()? {
            self.vm.hold_task(request.task);
        }
        Ok(())
    }

    /// Does what the scripts asked of the weather, in the order they asked.
    pub(super) fn carry_out_weather(&mut self, world: &mut World) -> Result<(), Trap> {
        let Some(view) = self.globals.weather.filter(|_| self.named.space.weather) else { return Ok(()) };
        let asked = self.weather_asked()?;
        let last = numbers(self.vm.heap().object(view)?);
        let shown = self.state.weather.shown;
        let mut known = shown.unwrap_or_else(|| asked.first().map_or(last, |first| first.had).map(Option::unwrap_or_default));
        for request in asked {
            self.set_weather(world, &mut known, request.had);
            let named: [bool; CHANGES] = std::array::from_fn(|at| request.to[at].is_some());
            if request.time.is_none() {
                for (known, to) in known.iter_mut().zip(request.to).take(CHANGES) {
                    *known = to.unwrap_or(*known);
                }
            }
            // One that was cancelled in the tick in which it was asked for never begins.
            if self.vm.task_is_done(request.task) {
                continue;
            }
            self.vm.hold_task(request.task);
            match nature::change(world, &change_to(|at| request.to[at]), request.time.unwrap_or(0.0)) {
                Ok(number) => self.state.weather.waiting.push(Waiting { number, task: request.task, named }),
                Err(_) => {
                    self.vm.end_task(request.task, PortableValue::Bool(false));
                    self.say(NO_WEATHER.into());
                }
            }
        }
        self.set_weather(world, &mut known, last);
        // One whose task is paused stands still, also if it belongs to something that is.
        if let Some(now) = world.resources.get_mut::<WeatherNow>() {
            for waiting in &self.state.weather.waiting {
                now.hold(waiting.number, self.vm.stands_still(waiting.task));
            }
        }
        self.carry_out_strikes(world)?;
        if !matches!(self.vm.heap().object(view)?.get("_asked"), None | Some(Value::Null)) {
            self.vm.heap_mut().set_field(view, "_asked", Value::Null)?;
        }
        self.state.weather.shown = shown.map(|_| known);
        Ok(())
    }

    /// Has lightning strike where scripts asked for it.
    fn carry_out_strikes(&mut self, world: &mut World) -> Result<(), Trap> {
        let Some(view) = self.globals.weather else { return Ok(()) };
        let heap = self.vm.heap();
        let mut places = Vec::new();
        let mut next = heap.object(view)?.get("_strikes").cloned();
        while let Some(Value::Object(strike)) = next {
            let fields = heap.object(strike)?;
            places.push(match fields.get("at") {
                Some(Value::Vec3(at)) => Some(Vec3::from_array(*at)),
                _ => None,
            });
            next = fields.get("before").cloned();
        }
        if places.is_empty() {
            return Ok(());
        }
        self.vm.heap_mut().set_field(view, "_strikes", Value::Null)?;
        for place in places.into_iter().rev() {
            if nature::strike(world, place).is_err() {
                self.say(NO_WEATHER.into());
            }
        }
        Ok(())
    }

    /// Ends what the scripts of a scene wanted of its weather, because the next one has another. Who waits is told that it
    /// didn't come.
    pub(super) fn give_up_weather(&mut self) -> Result<(), Trap> {
        let asked = self.weather_asked()?.into_iter().map(|request| request.task);
        let waiting = std::mem::take(&mut self.state.weather.waiting).into_iter().map(|waiting| waiting.task);
        for task in asked.chain(waiting) {
            self.vm.end_task(task, PortableValue::Bool(false));
        }
        if let Some(view) = self.globals.weather {
            self.vm.heap_mut().set_field(view, "_asked", Value::Null)?;
            self.vm.heap_mut().set_field(view, "_strikes", Value::Null)?;
        }
        Ok(())
    }

    /// The scripts name the weather from now on, and what the object holds is older than that.
    pub(super) fn forget_weather(&mut self) {
        self.state.weather.shown = None;
    }

    /// Takes over the fields that have another value than `known`.
    fn set_weather(&mut self, world: &mut World, known: &mut [f32; FIELDS.len()], now: [Option<f32>; FIELDS.len()]) {
        let set: [Option<f32>; FIELDS.len()] = std::array::from_fn(|at| now[at].filter(|now| *now != known[at]));
        if set.iter().all(Option::is_none) {
            return;
        }
        for (known, set) in known.iter_mut().zip(set) {
            *known = set.unwrap_or(*known);
        }
        let mut is_there = true;
        if set[..CHANGES].iter().any(Option::is_some) {
            is_there = nature::change(world, &change_to(|at| set[at]), 0.0).is_ok();
        }
        if let Some(dry_time) = set[DRY_TIME] {
            let own = weather_owner(world).and_then(|id| world.get_mut::<Weather>(id));
            is_there &= own.map(|own| own.dry_time = dry_time).is_some();
        }
        if !is_there {
            self.say(NO_WEATHER.into());
        }
    }

    /// Ends the tasks of changes that are over. A change whose task a script cancelled stops where it is.
    pub(super) fn run_weather(&mut self, world: &mut World) {
        if self.state.weather.waiting.is_empty() {
            return;
        }
        for waiting in std::mem::take(&mut self.state.weather.waiting) {
            let now = world.resources.get::<WeatherNow>();
            let state = now.map_or(ChangeState::TakenOver, |now| now.state(waiting.number));
            if self.vm.task_is_done(waiting.task) {
                if state == ChangeState::UnderWay {
                    let (now, _) = weather_now(world, None);
                    // The weather is there, as the change goes on.
                    let _ = nature::change(world, &change_to(|at| waiting.named[at].then_some(now[at])), 0.0);
                }
            } else if state == ChangeState::UnderWay {
                self.state.weather.waiting.push(waiting);
            } else {
                self.vm.end_task(waiting.task, PortableValue::Bool(state == ChangeState::Arrived));
            }
        }
    }
}
