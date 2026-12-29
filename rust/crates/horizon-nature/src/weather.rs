//! The weather: what a scene asks for, and what is true in this tick.

use std::cell::OnceCell;
use std::collections::VecDeque;

use glam::Vec3;
use horizon_scene::{Component, Context, Entity, EntityId, World};
use serde::{Deserialize, Serialize};

use crate::gusts::{Gusts, Wind};
use crate::lightning::{Ground, Lightning};
use crate::{Clouds, Happenings, turns};

/// The weather of a scene. One entity has it, and everything outside answers to it: plants, smoke, rain, wet ground, sounds and
/// light things that the wind pushes.
///
/// Without one there is no wind and no rain, and nothing is worked out. Of several that are switched on the first counts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Weather {
    /// How strong the wind is, from 0 for none to 1 for a gale of 17 metres a second. It comes in gusts.
    pub wind: f32,
    /// Where it blows to, in degrees around the y axis. 0 is along x, 90 along z.
    pub wind_direction: f32,
    /// How much the wind comes and goes, from 0 for a steady one to 1.
    pub gusts: f32,
    /// How much it rains, from 0 for not at all to 1 for a cloudburst.
    pub rain: f32,
    /// How much it snows, from 0 for not at all to 1.
    pub snow: f32,
    /// How much of the sky clouds cover, from 0 to 1. They go with the wind, and their shadows with them. At 1 the sun is gone.
    /// Rain makes them darker, and under them everything dries more slowly.
    pub clouds: f32,
    /// Degrees Celsius. Warm air dries faster, and snow melts above 0.
    pub temperature: f32,
    /// Mist over the land, from 0 for none to 1, where nothing is seen beyond 40 metres. It comes on top of the haze of the scene,
    /// `fog.density`, and scripts can change it.
    pub fog: f32,
    /// How much lightning comes by itself, from 0 for none to 1, where it strikes about every 5 seconds somewhere around the camera.
    /// A script can call one down.
    pub thunder: f32,
    /// Seconds after which a soaked ground is dry again at 20 degrees, in the sun and without wind.
    pub dry_time: f32,
    /// How loud wind, rain and thunder are heard, from 0 for not at all to 1.
    pub volume: f32,
}

impl Default for Weather {
    fn default() -> Self {
        Self {
            wind: 0.0,
            wind_direction: 0.0,
            gusts: 1.0,
            rain: 0.0,
            snow: 0.0,
            clouds: 0.0,
            temperature: 15.0,
            fog: 0.0,
            thunder: 0.0,
            dry_time: 180.0,
            volume: 1.0,
        }
    }
}

/// How many values go from one weather over into the next, in the order of the fields.
const VALUES: usize = 9;
const DIRECTION: usize = 1;

impl Weather {
    /// What can go over into something else, each within what it can be.
    fn values(&self) -> [f32; VALUES] {
        let share = |value: f32| if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let number = |value: f32, usual: f32| if value.is_finite() { value } else { usual };
        [
            share(self.wind),
            number(self.wind_direction, 0.0),
            if self.gusts.is_finite() { self.gusts.clamp(0.0, 1.0) } else { 1.0 },
            share(self.rain),
            share(self.snow),
            share(self.clouds),
            number(self.temperature, 15.0).clamp(-90.0, 90.0),
            share(self.fog),
            share(self.thunder),
        ]
    }

    fn fields(&mut self) -> [&mut f32; VALUES] {
        [
            &mut self.wind,
            &mut self.wind_direction,
            &mut self.gusts,
            &mut self.rain,
            &mut self.snow,
            &mut self.clouds,
            &mut self.temperature,
            &mut self.fog,
            &mut self.thunder,
        ]
    }
}

impl Component for Weather {
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.commands.every_fixed::<WeatherNow>(turns::WEATHER, WeatherNow::tick);
        let now = match ctx.resources.get_mut::<WeatherNow>() {
            Some(now) => now,
            None => {
                // A scene that begins in the rain begins wet.
                ctx.resources.insert(WeatherNow::settled(self, 0.0));
                ctx.resources.get_or_default::<WeatherNow>()
            }
        };
        if now.wish.is_none() {
            now.wish = Some((ctx.entity, self.clone()));
        }
        // Snow keeps the prints of what the others tell.
        let sky = now.outside();
        if sky.snow + sky.snow_depth > 0.0 {
            Happenings::listen(ctx);
        }
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// What a change goes to. What isn't there stays as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Change {
    pub wind: Option<f32>,
    pub wind_direction: Option<f32>,
    pub gusts: Option<f32>,
    pub rain: Option<f32>,
    pub snow: Option<f32>,
    pub clouds: Option<f32>,
    pub temperature: Option<f32>,
    pub fog: Option<f32>,
    pub thunder: Option<f32>,
}

/// There is no [`Weather`] in the scene that is switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoWeather;

impl std::fmt::Display for NoWeather {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the scene has no weather. Add the component Weather to an entity")
    }
}
impl std::error::Error for NoWeather {}

/// The weather of the scene goes over into another one within so many seconds. With none it is there at once. The component
/// has the new values from now on. Gives the number of the change, for [`WeatherNow::state`].
pub fn change(world: &mut World, to: &Change, seconds: f32) -> Result<u64, NoWeather> {
    let entity = weather_owner(world).ok_or(NoWeather)?;
    let Some(own) = world.get_mut::<Weather>(entity) else { return Err(NoWeather) };
    let before = own.clone();
    let to = [to.wind, to.wind_direction, to.gusts, to.rain, to.snow, to.clouds, to.temperature, to.fog, to.thunder];
    for (field, to) in own.fields().into_iter().zip(to) {
        if let Some(to) = to {
            *field = to;
        }
    }
    let wish = own.clone();
    if !world.resources.contains::<WeatherNow>() {
        world.resources.insert(WeatherNow::settled(&before, 0.0));
    }
    let now = world.resources.get_or_default::<WeatherNow>();
    let length = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    // The component may have had its turn in this tick already.
    now.wish = Some((entity, wish.clone()));
    now.count += 1;
    let by = now.count;
    for (at, goal) in wish.values().into_iter().enumerate().filter(|(at, _)| to[*at].is_some()) {
        now.take_over(at);
        now.going[at] = (length > 0.0).then(|| Going { from: now.values[at], to: goal, passed: 0.0, length, by, held: false });
        if length == 0.0 {
            now.values[at] = goal;
        }
    }
    Ok(by)
}

/// Lightning strikes in this tick, at a place of the world or somewhere around whoever looks. It is light and sound alone: what it
/// hits doesn't burn.
pub fn strike(world: &mut World, at: Option<Vec3>) -> Result<(), NoWeather> {
    let entity = weather_owner(world).ok_or(NoWeather)?;
    if !world.resources.contains::<WeatherNow>() {
        let own = world.get::<Weather>(entity).cloned().unwrap_or_default();
        world.resources.insert(WeatherNow::settled(&own, 0.0));
    }
    let now = world.resources.get_or_default::<WeatherNow>();
    let seconds = now.winds[1].time;
    match at {
        Some(place) => now.lightning.strike(Ground::At(place), seconds),
        None => now.lightning.strike_somewhere(seconds),
    }
    Ok(())
}

/// How far a [`change`] has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeState {
    UnderWay,
    /// All its values are there.
    Arrived,
    /// Another change took one of its values before that, or somebody set the field.
    TakenOver,
}

/// Who has the weather of the scene. A `Weather` that is switched off is none.
pub fn weather_owner(world: &World) -> Option<EntityId> {
    let has = |entity: &Entity| entity.enabled_components::<Weather>().next().is_some();
    // Scripts ask in every tick, and the search goes through all entities.
    let known = world.resources.get::<WeatherNow>().and_then(|now| now.owner);
    let known = known.filter(|id| world.entity(*id).is_some_and(has));
    known.or_else(|| world.iter().find(|(_, entity)| has(entity)).map(|(id, _)| id))
}

/// A value on its way.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Going {
    from: f32,
    to: f32,
    passed: f32,
    length: f32,
    /// The number of its change.
    by: u64,
    /// See [`WeatherNow::hold`].
    held: bool,
}

/// So many changes that others took over are remembered. Whoever waits for one asks in every tick.
const REMEMBERED: usize = 64;

/// What everything outside sees of the weather.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outside {
    /// From 0 to 1, as in [`Weather`].
    pub rain: f32,
    pub snow: f32,
    pub clouds: f32,
    /// Degrees Celsius.
    pub temperature: f32,
    /// From 0 to 1, as in [`Weather`].
    pub fog: f32,
    pub thunder: f32,
    /// How wet what lies under the open sky is, from 0 for dry to 1 for soaked.
    pub wetness: f32,
    /// How full the puddles are, from 0 to 1.
    pub puddles: f32,
    /// Metres of snow that lie on the ground.
    pub snow_depth: f32,
    /// Seconds since there is weather.
    pub seconds: f64,
}

impl Outside {
    /// The share of a print in the snow that new snow fills in a second. One in snow that has melted is soon gone.
    pub fn fills(&self) -> f32 {
        match self.snow_depth {
            depth if depth < 0.01 => 0.5,
            depth => self.snow * FALLS / depth,
        }
    }
}

/// The weather of this tick. A resource that only the tick writes, and [`change`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WeatherNow {
    values: [f32; VALUES],
    going: [Option<Going>; VALUES],
    /// How many changes there were.
    count: u64,
    /// The last ones that didn't get to their end, the oldest first.
    taken: VecDeque<u64>,
    wetness: f32,
    puddles: f32,
    snow_depth: f32,
    /// How long it has rained, from 0 to 1.
    rained: f32,
    volume: f32,
    /// Those of the last tick and of this one.
    winds: [Wind; 2],
    /// How far the clouds had gone in the last tick and in this one, in metres along x and z.
    drifts: [[f64; 2]; 2],
    lightning: Lightning,
    #[serde(skip)]
    gusts: OnceCell<Box<Gusts>>,
    /// Who has it, and what is asked for since the last tick.
    #[serde(skip)]
    owner: Option<EntityId>,
    #[serde(skip)]
    wish: Option<(EntityId, Weather)>,
}

/// Seconds of the strongest rain after which the ground is soaked, and after which its puddles are full.
const SOAKED: f32 = 40.0;
const FILLED: f32 = 150.0;
/// Seconds of the strongest rain after which rivers are at their highest, and of none after which they are as before.
const RISES: f32 = 300.0;
/// Puddles take this many times as long to dry as the ground.
const DEEPER: f32 = 4.0;
/// Metres of snow that come down in a second of the strongest snowfall, and that melt in one for each degree above 0.
const FALLS: f32 = 0.05 / 60.0;
const MELTS: f32 = 0.0002;
/// The deepest snow in metres.
const DEEPEST: f32 = 1.0;

impl WeatherNow {
    /// As it is after this weather has been there for long. An editor shows it, where no time passes.
    pub fn settled(weather: &Weather, seconds: f64) -> Self {
        let values = weather.values();
        let [strength, direction, gusts, rain, snow, _, temperature, ..] = values;
        let wind = Wind { gusts, ..Wind::new(strength, direction, seconds) };
        let drift = drift_of(&wind).map(|speed| speed * seconds);
        Self {
            values,
            // The first drops of a slider already show what it does.
            wetness: (rain * 4.0).min(1.0),
            puddles: rain,
            rained: rain,
            snow_depth: if temperature < 1.0 { snow * 0.2 } else { 0.0 },
            winds: [wind; 2],
            drifts: [drift; 2],
            volume: weather.volume,
            ..Self::default()
        }
    }

    /// One step on, in the turn of the weather.
    pub fn tick(world: &mut World, dt: f32) {
        let Some(now) = world.resources.get_mut::<Self>() else { return };
        now.step(dt);
        // Nobody asks for weather any more, and nothing of it is left.
        if now.owner.is_none() && now.lightning.is_empty() && now.wetness + now.puddles + now.snow_depth + now.rained == 0.0 && !now.winds.iter().any(Wind::blows) {
            world.resources.remove::<Self>();
        }
    }

    fn step(&mut self, dt: f32) {
        let wish = self.wish.take();
        self.owner = wish.as_ref().map(|(owner, _)| *owner);
        if wish.is_none() {
            // The weather was taken out of the scene, and its changes end with it.
            (0..VALUES).for_each(|at| self.take_over(at));
        }
        let wish = wish.map(|(_, weather)| weather).unwrap_or_default();
        self.volume = wish.volume;
        self.winds[0] = self.winds[1];
        self.drifts[0] = self.drifts[1];
        if !(dt > 0.0 && dt.is_finite()) {
            return;
        }
        for (at, goal) in wish.values().into_iter().enumerate() {
            // Somebody set the field while it was on its way, and what is set is there at once.
            if self.going[at].is_some_and(|going| going.to != goal) {
                self.take_over(at);
            }
            let Some(going) = &mut self.going[at] else {
                self.values[at] = goal;
                continue;
            };
            if going.held {
                continue;
            }
            going.passed += dt;
            let part = going.passed / going.length;
            if part >= 1.0 {
                self.values[at] = goal;
                self.going[at] = None;
                continue;
            }
            let mut way = goal - going.from;
            if at == DIRECTION {
                // The shorter way round.
                way = (way + 180.0).rem_euclid(360.0) - 180.0;
            }
            self.values[at] = going.from + way * part * part * (3.0 - 2.0 * part);
        }
        let [strength, direction, gusts, rain, snow, clouds, temperature, _, thunder] = self.values;
        let wind = Wind { gusts, ..Wind::new(strength, direction, self.winds[0].time + f64::from(dt)) };
        self.winds[1] = wind.after(&self.winds[0]);
        let speed = drift_of(&self.winds[1]);
        self.drifts[1] = [0, 1].map(|axis| self.drifts[0][axis] + speed[axis] * f64::from(dt));
        self.gusts = OnceCell::new();

        // Rivers go after the rain slowly, and get there.
        self.rained += (rain - self.rained).clamp(-dt / RISES, dt / RISES);
        // Twice as fast 15 degrees warmer, three times as fast in a gale, and four times as fast in the sun as under clouds.
        let warmth = libm::exp2f((temperature - 20.0) / 15.0);
        let dries = dt / wish.dry_time.max(0.1) * warmth * (1.0 + 2.0 * strength) * (1.0 - 0.75 * clouds) * (1.0 - rain * 4.0).max(0.0);
        let melts = (temperature.max(0.0) * MELTS * dt).min(self.snow_depth);
        self.snow_depth = (self.snow_depth + snow * FALLS * dt - melts).min(DEEPEST);
        // Three centimetres of melting snow soak the ground.
        self.wetness = (self.wetness + rain * dt / SOAKED + melts / 0.03 - dries).clamp(0.0, 1.0);
        self.puddles = (self.puddles + rain * dt / FILLED + melts / 0.1 - dries / DEEPER).clamp(0.0, 1.0);
        self.lightning.step(self.winds[1].time, dt, thunder);
    }

    /// Ends the way of a value before it is there, if it is on one.
    fn take_over(&mut self, at: usize) {
        let Some(going) = self.going[at].take() else { return };
        if !self.taken.contains(&going.by) {
            self.taken.push_back(going.by);
            self.taken.drain(..self.taken.len().saturating_sub(REMEMBERED));
        }
    }

    /// How far the [`change`] with this number has come. One of no time has arrived, and so has one that names no value.
    /// A number that this weather doesn't know belongs to one that is gone, so nothing comes of it any more.
    pub fn state(&self, change: u64) -> ChangeState {
        if change > self.count || self.taken.contains(&change) {
            ChangeState::TakenOver
        } else if self.going.iter().flatten().any(|going| going.by == change) {
            ChangeState::UnderWay
        } else {
            ChangeState::Arrived
        }
    }

    /// Has the [`change`] with this number stand still, or go on from there with as much time left as it had.
    pub fn hold(&mut self, change: u64, held: bool) {
        for going in self.going.iter_mut().flatten().filter(|going| going.by == change) {
            going.held = held;
        }
    }

    pub fn outside(&self) -> Outside {
        let [_, _, _, rain, snow, clouds, temperature, fog, thunder] = self.values;
        let (wetness, puddles, snow_depth) = (self.wetness, self.puddles, self.snow_depth);
        Outside { rain, snow, clouds, temperature, fog, thunder, wetness, puddles, snow_depth, seconds: self.winds[1].time }
    }

    /// The lightning of the last seconds, whose thunder may still be on its way.
    pub fn lightning(&self) -> &Lightning {
        &self.lightning
    }

    /// The seconds since there is weather, of a frame that lies this far from the last tick to this one.
    pub fn seconds(&self, part: f32) -> f64 {
        let [from, to] = [&self.winds[0], &self.winds[1]].map(|wind| wind.time);
        from + (to - from) * f64::from(part.clamp(0.0, 1.0))
    }

    /// From 0 to 1, as in [`Weather`].
    pub fn wind(&self) -> f32 {
        self.values[0]
    }

    /// Degrees, as in [`Weather`].
    pub fn wind_direction(&self) -> f32 {
        self.values[DIRECTION]
    }

    /// How high rivers are, from 0 as without rain to 1 after minutes of the strongest.
    pub fn rained(&self) -> f32 {
        self.rained
    }

    /// As in [`Weather`].
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// The wind of this tick.
    pub fn blowing(&self) -> &Wind {
        &self.winds[1]
    }

    /// The wind of a frame that lies this far from the last tick to this one, from 0 to 1.
    pub fn in_frame(&self, part: f32) -> Wind {
        self.winds[0].until(&self.winds[1], part)
    }

    /// The clouds of a frame, as [`in_frame`](Self::in_frame) has its wind.
    pub fn clouds(&self, part: f32) -> Clouds {
        let [_, direction, _, rain, snow, cover, ..] = self.values;
        let (sin, cos) = direction.to_radians().sin_cos();
        let part = f64::from(part.clamp(0.0, 1.0));
        let [from, to] = self.drifts;
        // The first drops come out of dark clouds already, and snow out of paler ones.
        let heavy = cover * (rain * 1.5).min(1.0).max(snow * 0.4);
        Clouds { cover, heavy, gone: [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * part), from: [-cos, -sin] }
    }

    /// Metres a second of the air at a place in this tick, with the gust that is there.
    pub fn wind_at(&self, place: Vec3) -> Vec3 {
        if !self.winds[1].blows() {
            return Vec3::ZERO;
        }
        self.gusts.get_or_init(|| Box::new(self.winds[1].gusts())).air_at(place)
    }
}

/// Metres a second of the clouds along x and z. High up there is always a little wind.
fn drift_of(wind: &Wind) -> [f64; 2] {
    let speed = f64::from(Clouds::speed(if wind.blows() { wind.strength } else { 0.0 }));
    let way = wind.way();
    [libm::cos(way) * speed, libm::sin(way) * speed]
}

#[cfg(test)]
mod tests {
    use horizon_scene::{SnapshotCodecs, decode_snapshot_state, encode_snapshot_state};

    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn sky(weather: Weather) -> (World, EntityId) {
        let mut world = World::new();
        let id = world.spawn("Sky");
        world.add(id, weather);
        (world, id)
    }

    fn go_on(world: &mut World, seconds: f32) {
        for _ in 0..(seconds / DT).round() as u32 {
            world.fixed_update(DT);
        }
    }

    fn now(world: &World) -> &WeatherNow {
        world.resources.get::<WeatherNow>().expect("there is weather")
    }

    #[test]
    fn a_shower_comes_and_goes_and_the_ground_dries() {
        let (mut world, _) = sky(Weather { temperature: 20.0, ..Default::default() });
        go_on(&mut world, 1.0);
        assert_eq!(now(&world).outside().wetness, 0.0);
        change(&mut world, &Change { rain: Some(1.0), wind: Some(0.5), ..Default::default() }, 10.0).unwrap();
        let mut last = 0.0;
        for _ in 0..10 {
            go_on(&mut world, 1.0);
            let rain = now(&world).outside().rain;
            assert!(rain > last, "{rain} after {last}");
            last = rain;
        }
        assert!(last > 0.999 && now(&world).wind() > 0.499);
        go_on(&mut world, 45.0);
        assert_eq!(now(&world).outside().wetness, 1.0);
        change(&mut world, &Change { rain: Some(0.0), wind: Some(0.0), ..Default::default() }, 0.0).unwrap();
        assert_eq!(now(&world).outside().rain, 0.0, "it is there at once");
        go_on(&mut world, 90.0);
        let half = now(&world).outside();
        assert!((0.45..0.55).contains(&half.wetness) && half.puddles > 0.1, "{half:?}");
        go_on(&mut world, 95.0);
        assert_eq!(now(&world).outside().wetness, 0.0);
    }

    #[test]
    fn a_change_says_how_it_ended() {
        use ChangeState::*;
        let (mut world, id) = sky(Weather::default());
        let rain = Change { rain: Some(1.0), wind: Some(0.5), ..Default::default() };
        let first = change(&mut world, &rain, 2.0).unwrap();
        go_on(&mut world, 1.0);
        assert_eq!(now(&world).state(first), UnderWay);
        // Another value goes its own way beside it.
        let clouds = change(&mut world, &Change { clouds: Some(1.0), ..Default::default() }, 0.0).unwrap();
        assert_eq!((now(&world).state(first), now(&world).state(clouds)), (UnderWay, Arrived));
        go_on(&mut world, 1.1);
        assert_eq!(now(&world).state(first), Arrived);
        // It was there already when this one took its values.
        let second = change(&mut world, &Change { rain: Some(0.0), wind: Some(0.0), ..Default::default() }, 2.0).unwrap();
        go_on(&mut world, 0.5);
        let third = change(&mut world, &Change { rain: Some(0.7), ..Default::default() }, 2.0).unwrap();
        assert_eq!([first, second, third].map(|one| now(&world).state(one)), [Arrived, TakenOver, UnderWay]);
        go_on(&mut world, 1.6);
        assert_eq!((now(&world).state(second), now(&world).wind()), (TakenOver, 0.0), "the rest of it goes on");
        // A script sets the field.
        world.get_mut::<Weather>(id).unwrap().rain = 0.2;
        go_on(&mut world, DT);
        assert_eq!((now(&world).state(third), now(&world).outside().rain), (TakenOver, 0.2));
    }

    #[test]
    fn a_field_that_is_set_counts_at_once_and_without_weather_nothing_stays() {
        let (mut world, id) = sky(Weather { wind: 0.4, rain: 0.2, ..Default::default() });
        go_on(&mut world, DT);
        assert!(now(&world).outside().wetness > 0.7, "it begins wet");
        assert!(now(&world).wind_at(Vec3::ONE).length() > 1.0);
        world.get_mut::<Weather>(id).unwrap().rain = 0.7;
        go_on(&mut world, DT);
        assert_eq!(now(&world).outside().rain, 0.7);
        world.destroy(id);
        go_on(&mut world, 1.0);
        assert!(now(&world).outside().wetness > 0.0 && now(&world).wind() == 0.0);
        go_on(&mut world, 2_000.0);
        assert!(!world.resources.contains::<WeatherNow>());
        assert_eq!(change(&mut world, &Change::default(), 1.0), Err(NoWeather));
    }

    #[test]
    fn clouds_go_with_the_wind_and_never_jump() {
        let (mut world, _) = sky(Weather { wind: 0.2, clouds: 0.6, ..Default::default() });
        go_on(&mut world, 1.0);
        let mut last = now(&world).clouds(1.0).gone;
        change(&mut world, &Change { wind: Some(1.0), wind_direction: Some(90.0), ..Default::default() }, 2.0).unwrap();
        for _ in 0..240 {
            go_on(&mut world, DT);
            assert_eq!(now(&world).clouds(0.0).gone, last, "a frame between two ticks begins where the last one ended");
            let there = now(&world).clouds(1.0).gone;
            let way = (there[0] - last[0]).hypot(there[1] - last[1]);
            assert!((0.04..0.45).contains(&way), "{way} metres in a tick");
            last = there;
        }
        assert!(last[1] > 30.0, "{last:?}");
        let dark = |rain: f32| {
            let (mut world, _) = sky(Weather { rain, clouds: 1.0, ..Default::default() });
            go_on(&mut world, DT);
            now(&world).clouds(1.0).heavy
        };
        assert_eq!((dark(0.0), dark(1.0)), (0.0, 1.0));
    }

    #[test]
    fn lightning_needs_a_weather_and_goes_back_with_it() {
        let mut codecs = SnapshotCodecs::new();
        codecs.component("weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>).unwrap();
        codecs.resource("weather-now/1", encode_snapshot_state::<WeatherNow>, decode_snapshot_state::<WeatherNow>).unwrap();
        assert_eq!(strike(&mut World::new(), None), Err(NoWeather));
        let (mut world, id) = sky(Weather { thunder: 1.0, ..Default::default() });
        strike(&mut world, Some(Vec3::ONE)).unwrap();
        assert_eq!(now(&world).lightning().strikes().count(), 1, "also before the first tick");
        go_on(&mut world, 5.0);
        let there = world.snapshot(&codecs).unwrap();
        let ends = |world: &World| now(world).lightning().clone();
        go_on(&mut world, 30.0);
        strike(&mut world, None).unwrap();
        let first = ends(&world);
        assert!(first.strikes().count() > 1);
        world.restore(&there, &codecs).unwrap();
        go_on(&mut world, 30.0);
        strike(&mut world, None).unwrap();
        assert_eq!(ends(&world), first);
        // The thunder of the last one is still heard when the weather is gone.
        world.destroy(id);
        go_on(&mut world, 1.0);
        assert!(!ends(&world).is_empty());
        go_on(&mut world, 30.0);
        assert!(!world.resources.contains::<WeatherNow>());
    }

    #[test]
    fn snow_lies_in_the_cold_and_melts_to_water() {
        let (mut world, id) = sky(Weather { snow: 1.0, temperature: -5.0, ..Default::default() });
        go_on(&mut world, 60.0);
        let deep = now(&world).outside().snow_depth;
        assert!(deep > 0.2 && now(&world).outside().wetness == 0.0);
        let own = world.get_mut::<Weather>(id).unwrap();
        (own.snow, own.temperature) = (0.0, 10.0);
        go_on(&mut world, 60.0);
        let after = now(&world).outside();
        assert!(after.snow_depth < deep - 0.1 && after.wetness == 1.0, "{after:?}");
    }

    /// Two runs are the same to the last bit, and so is one that goes back and on again.
    #[test]
    fn a_world_that_goes_back_has_the_wind_it_had() {
        let mut codecs = SnapshotCodecs::new();
        codecs.component("weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>).unwrap();
        codecs.resource("weather-now/1", encode_snapshot_state::<WeatherNow>, decode_snapshot_state::<WeatherNow>).unwrap();
        let (mut world, _) = sky(Weather { wind: 0.3, ..Default::default() });
        go_on(&mut world, 2.0);
        change(&mut world, &Change { wind: Some(0.9), wind_direction: Some(-170.0), ..Default::default() }, 3.0).unwrap();
        go_on(&mut world, 1.0);
        let there = world.snapshot(&codecs).unwrap();
        let ends = |world: &World| [Vec3::ZERO, Vec3::new(40.0, 0.0, -13.0)].map(|at| now(world).wind_at(at).to_array().map(f32::to_bits));
        go_on(&mut world, 5.0);
        let first = ends(&world);
        world.restore(&there, &codecs).unwrap();
        go_on(&mut world, 5.0);
        assert_eq!(ends(&world), first);
    }
}
