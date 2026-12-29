//! Lakes, pools and the sea: where water is and how its surface moves.

use std::cell::OnceCell;
use std::sync::Arc;

use glam::{Affine3, DVec2, Vec2, Vec3};
use horizon_core::Color;
use horizon_scene::{Component, Context, EntityId, SnapshotCodecs, Spatial, Transform3D, World};
use serde::{Deserialize, Serialize};

use crate::river::River;
use crate::waves::{Shape, Swell, WaveTable};
use crate::path::Lines;
use crate::{Happenings, Hollow, Path3D, Ripples, River3D, WeatherNow, What, turns};

/// Still water with waves of the wind. The entity stands in the middle of the surface, which is level however it leans.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Water3D {
    /// Metres along x, down and along z.
    pub size: Vec3,
    /// A box as it stands, or round.
    pub shape: WaterShape3D,
    /// How high the waves are, 1 as the wind makes them on a water of this size.
    pub waves: f32,
    /// Metres one can see into it.
    pub visibility: f32,
    /// Of deep water.
    pub color: Color,
    /// How much foam there is at the shore and around what lies in it, from 0 to 1.
    pub foam: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WaterShape3D {
    #[default]
    Box,
    /// It fills the rectangle, so it is an oval where length and width differ.
    Disc,
}

impl Default for Water3D {
    fn default() -> Self {
        Self {
            size: Vec3::new(10.0, 2.0, 10.0),
            shape: WaterShape3D::Box,
            waves: 1.0,
            // The water of the valleys, which is dark by itself and gets its color from the sky and the ground.
            visibility: 1.25,
            color: Color::rgba(0.063, 0.103, 0.089, 1.0),
            foam: 1.0,
        }
    }
}

/// The entities whose water had its turn in this tick, so that nobody has to look for them in the whole world.
#[derive(Default)]
struct Asked(Vec<EntityId>);

/// What a snapshot of a world with water and paths leaves alone. The first two are empty between two ticks, but for what a frame
/// still wants to show, and the lines follow from the paths.
pub fn leave_alone(codecs: &mut SnapshotCodecs) {
    codecs.host_resource::<Asked>();
    codecs.host_resource::<Happenings>();
    codecs.host_resource::<Lines>();
}

/// For whoever has water and got it from code. Without a place in 3D it would be nowhere.
pub(crate) fn place(ctx: &mut Context<'_>) {
    if ctx.transform3d.is_none() {
        let id = ctx.entity;
        ctx.commands.defer(move |world| {
            if world.entity(id).is_some_and(|entity| entity.transform3d().is_none()) {
                world.set_spatial(id, Spatial::D3(Transform3D::default()));
            }
        });
    }
}

/// In the tick of whoever has water.
pub(crate) fn ask(ctx: &mut Context<'_>) {
    ctx.resources.get_or_default::<Asked>().0.push(ctx.entity);
    ctx.commands.every_fixed::<Waters>(turns::WATERS, Waters::tick);
    ctx.commands.every_fixed::<Ripples>(turns::RIPPLES, |world, _| Waters::stir(world));
    // Rings and spray are made of what the others tell.
    Happenings::listen(ctx);
}

impl Component for Water3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ask(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// One water of the world.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Basin {
    /// Who has the [`Water3D`] or the [`River3D`].
    pub entity: EntityId,
    /// The middle of the surface at rest. A river has the box around it here, with its highest place on top.
    pub middle: Vec3,
    /// Where its x axis points to, along x and z of the world. 1 long.
    pub along: Vec2,
    /// Metres along its own x, down and along its own z.
    pub size: Vec3,
    pub shape: WaterShape3D,
    waves: Option<Shape>,
    pub river: Option<River>,
}

impl Basin {
    fn of(entity: EntityId, water: &Water3D, place: Affine3) -> Option<Self> {
        let axes = place.matrix3;
        let scale = Vec3::new(axes.x_axis.length(), axes.y_axis.length(), axes.z_axis.length());
        let (middle, size) = (place.translation, water.size * scale);
        if !(middle.is_finite() && size.is_finite() && size.min_element() > 0.0) {
            return None;
        }
        let along = Vec2::new(axes.x_axis.x, axes.x_axis.z).try_normalize().unwrap_or(Vec2::X);
        let waves = Shape::new(size.x.max(size.z), water.waves, along);
        Some(Self { entity, middle, along, size, shape: water.shape, waves, river: None })
    }

    fn of_river(entity: EntityId, river: River) -> Self {
        let (low, high) = river.around();
        let size = (high - low).with_y(high.y - low.y + river.depth);
        let middle = low.midpoint(high).with_y(high.y);
        Self { entity, middle, along: Vec2::X, size, shape: WaterShape3D::Box, waves: None, river: Some(river) }
    }

    /// Height of its ground in the world, of the lowest one of a river.
    pub fn bottom(&self) -> f32 {
        self.middle.y - self.size.y
    }

    /// How far it is turned around the vertical, in radians.
    pub fn turn(&self) -> f32 {
        libm::atan2f(-self.along.y, self.along.x)
    }

    /// Metres from its surface at rest down to its ground at a place. `None` beside it.
    fn deep(&self, place: Vec2) -> Option<f32> {
        let place = Vec3::new(place.x, self.middle.y, place.y);
        let Some(river) = &self.river else { return self.holds(place).then_some(self.size.y) };
        // Its bed goes up to its banks.
        river.course.at(place).map(|spot| (river.depth * (1.0 - spot.across * spot.across)).max(0.02))
    }

    /// A place of the world from the middle of the water in its own axes, along x and z.
    pub fn own(&self, place: Vec3) -> Vec2 {
        let away = Vec2::new(place.x - self.middle.x, place.z - self.middle.z);
        Vec2::new(away.dot(self.along), away.dot(self.along.perp()))
    }

    /// Whether the place is over or under its surface.
    pub fn holds(&self, place: Vec3) -> bool {
        if let Some(river) = &self.river {
            return river.course.at(place).is_some();
        }
        let part = self.own(place) * 2.0 / Vec2::new(self.size.x, self.size.z);
        match self.shape {
            WaterShape3D::Box => part.abs().max_element() <= 1.0,
            WaterShape3D::Disc => part.length_squared() <= 1.0,
        }
    }

    /// The height in the world of its surface over or under a place, without waves. `None` beside it, and below its ground.
    pub fn over(&self, place: Vec3) -> Option<f32> {
        let Some(river) = &self.river else {
            return (self.holds(place) && place.y >= self.bottom()).then_some(self.middle.y);
        };
        let spot = river.course.at(place)?;
        (place.y >= spot.level - river.depth).then(|| river.flows(&spot).0)
    }
}

/// What the water is like at a place in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterAt {
    /// Who has the [`Water3D`] or the [`River3D`].
    pub entity: EntityId,
    /// Metres from the place up to the surface.
    pub depth: f32,
    /// Metres a second in which the water moves there, in the world.
    pub flow: Vec3,
}

/// What of all waters goes on from tick to tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Sea {
    seconds: f64,
    /// The wind that has made the waves as they are, in metres a second along x and z. The real one is always ahead of it.
    wind: Vec2,
    /// Metres the wind has gone since the beginning.
    gone: DVec2,
}

/// The seconds in which waves go most of the way to what a new wind makes of them.
const GROWS: f32 = 12.0;

impl Sea {
    fn after(&self, wind: Vec2, dt: f32) -> Self {
        let missing = wind - self.wind;
        let grown = self.wind + missing * (1.0 - libm::expf(-dt / GROWS));
        // Once it is that near it stays, and the waves need not be worked out anew.
        let grown = if missing.length_squared() < 1.0e-4 { wind } else { grown };
        Self { seconds: self.seconds + f64::from(dt), wind: grown, gone: self.gone + wind.as_dvec2() * f64::from(dt) }
    }
}

/// The waves of all waters with the same [`Shape`], made when somebody asks for them.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Moving {
    shape: Shape,
    #[serde(skip)]
    made: OnceCell<Made>,
    /// What there was in the tick before. It only saves work.
    #[serde(skip)]
    last: Option<Made>,
}

#[derive(Clone, Debug)]
struct Made {
    /// The wind that these waves are of.
    wind: Vec2,
    swell: Arc<Swell>,
    table: Option<Arc<WaveTable>>,
}

/// The waters of this tick. A resource that only the tick writes, and it is there as long as there is water.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Waters {
    /// Of the last tick and of this one.
    seas: [Sea; 2],
    basins: Vec<Basin>,
    moving: Vec<Moving>,
    ripples: Ripples,
}

impl Waters {
    /// One step on, in the turn of the waters.
    pub fn tick(world: &mut World, dt: f32) {
        let mut asked = world.resources.get_mut::<Asked>().map(|asked| std::mem::take(&mut asked.0)).unwrap_or_default();
        // An entity may have two, and the order must not depend on who had its turn first.
        asked.sort_unstable();
        asked.dedup();
        let weather = world.resources.get::<WeatherNow>();
        let before = world.resources.get::<Self>().map_or(&[][..], Self::basins);
        let basins = find(world, &asked, weather, before);
        asked.clear();
        if let Some(own) = world.resources.get_mut::<Asked>() {
            own.0 = asked;
        }
        if basins.is_empty() {
            world.resources.remove::<Self>();
            return;
        }
        let wind = air(world.resources.get::<WeatherNow>());
        match world.resources.get_mut::<Self>() {
            Some(waters) => {
                waters.seas[0] = waters.seas[1];
                if dt > 0.0 && dt.is_finite() {
                    waters.seas[1] = waters.seas[0].after(wind, dt);
                }
                waters.set(basins);
                let Self { basins, ripples, seas, .. } = waters;
                ripples.go_on(seas[1].seconds, |water, place| deep(basins, water, place));
            }
            // A scene that begins in the wind begins with its waves.
            None => {
                let sea = Sea { wind, ..Sea::default() };
                let mut waters = Self { seas: [sea; 2], ..Self::default() };
                waters.set(basins);
                world.resources.insert(waters);
            }
        }
    }

    /// What has come into the water in this tick pushes it aside, once physics has said so.
    fn stir(world: &mut World) {
        let hollows: Vec<_> = world.resources.get::<Happenings>().map_or_else(Vec::new, |all| {
            let splashes = all.iter().filter(|one| one.what == What::Splash);
            splashes.map(|one| (one.on, one.place, Hollow::of(one))).collect()
        });
        if hollows.is_empty() {
            return;
        }
        let Some(waters) = world.resources.get_mut::<Self>() else { return };
        for (on, place, hollow) in hollows {
            let Some(water) = on.or_else(|| waters.over(place).map(|basin| basin.entity)) else { continue };
            let Self { basins, ripples, .. } = waters;
            ripples.press(water, &hollow, |water, place| deep(basins, water, place));
        }
    }

    /// The waves that something has made on them.
    pub fn ripples(&self) -> &Ripples {
        &self.ripples
    }

    /// As the waters `of` these entities are after this weather has been there for long. An editor shows them, where the world has
    /// no ticks.
    pub fn settle(&mut self, world: &World, of: &[EntityId], weather: Option<&WeatherNow>) {
        let wind = air(weather);
        let seconds = weather.map_or(0.0, |weather| weather.outside().seconds);
        let (seas, basins) = ([Sea { seconds, wind, gone: wind.as_dvec2() * seconds }; 2], find(world, of, weather, &self.basins));
        if seas != self.seas || basins != self.basins {
            self.seas = seas;
            self.set(basins);
        }
    }

    fn set(&mut self, basins: Vec<Basin>) {
        let mut before = std::mem::take(&mut self.moving);
        for shape in basins.iter().filter_map(|basin| basin.waves) {
            if self.moving.iter().any(|moving| moving.shape == shape) {
                continue;
            }
            let at = before.iter().position(|moving| moving.shape == shape);
            let last = at.and_then(|at| before.swap_remove(at).made.into_inner());
            self.moving.push(Moving { shape, made: OnceCell::new(), last });
        }
        self.basins = basins;
    }

    /// Whether anything of their surfaces goes on.
    pub fn move_on(&self) -> bool {
        let flows = |basin: &Basin| basin.river.as_ref().is_some_and(River::moves);
        let blows = self.seas.iter().any(|sea| sea.wind != Vec2::ZERO);
        !self.ripples.is_calm() || self.basins.iter().any(|basin| flows(basin) || blows && basin.river.is_none())
    }

    pub fn basins(&self) -> &[Basin] {
        &self.basins
    }

    /// The waves of a water of this world in the last tick and in this one, `None` when it lies still.
    pub fn table(&self, basin: &Basin) -> Option<&Arc<WaveTable>> {
        let shape = basin.waves?;
        let moving = self.moving.iter().find(|moving| moving.shape == shape)?;
        moving.made.get_or_init(|| Self::make(&self.seas, moving)).table.as_ref()
    }

    fn make(seas: &[Sea; 2], moving: &Moving) -> Made {
        let [before, now] = seas;
        let last = moving.last.as_ref();
        let wind = now.wind;
        // As long as the wind is the same, so are the waves that it makes.
        let known = last.filter(|last| last.wind == wind).map(|last| last.swell.clone());
        let swell = known.unwrap_or_else(|| Arc::new(moving.shape.swell(wind)));
        // Without ticks, or in one of no time, there is only this moment, and what was made last may be of any other.
        let is_one = before == now;
        let was_calm = match last {
            _ if is_one => swell.is_calm(),
            Some(last) => last.swell.is_calm(),
            None => moving.shape.swell(before.wind).is_calm(),
        };
        if was_calm && swell.is_calm() {
            return Made { wind, swell, table: None };
        }
        let points = swell.points(now.seconds);
        let earlier = match last.and_then(|last| last.table.as_ref()) {
            _ if is_one => points.clone(),
            Some(table) => table.now.clone(),
            None => moving.shape.swell(before.wind).points(before.seconds),
        };
        let table = Some(Arc::new(swell.table(earlier, points)));
        Made { wind, swell, table }
    }

    /// How far the wind has gone since the beginning in a frame that lies this far from the last tick to this one.
    pub fn wind_gone(&self, share: f32) -> DVec2 {
        self.seas[0].gone.lerp(self.seas[1].gone, f64::from(share))
    }

    /// The height in the world of the surface of this water over or under a place, waves included.
    pub fn height(&self, basin: &Basin, place: Vec3) -> f32 {
        self.stream(basin, place).0
    }

    /// The water that a place lies in or over, the highest where there are several.
    fn over(&self, place: Vec3) -> Option<&Basin> {
        let there = self.basins.iter().filter_map(|basin| Some((basin.over(place)?, basin)));
        there.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, basin)| basin)
    }

    /// The height in the world of the surface over or under a place, waves included. `None` where there is no water.
    pub fn surface(&self, place: Vec3) -> Option<f32> {
        Some(self.height(self.over(place)?, place))
    }

    /// The water at a place, `None` when it isn't in any.
    pub fn at(&self, place: Vec3) -> Option<WaterAt> {
        // Nothing of the waves has to be worked out for what is far above.
        let basin = self.over(place).filter(|basin| place.y < basin.middle.y + basin.size.x.max(basin.size.z))?;
        let (height, flow) = self.stream(basin, place);
        let depth = height - place.y;
        (depth >= 0.0).then_some(WaterAt { entity: basin.entity, depth, flow })
    }

    /// The height in the world of the surface of this water over or under a place, and the metres a second in which the water
    /// moves there. Above the surface it is what moves right below. Beside a river nothing moves.
    pub fn stream(&self, basin: &Basin, place: Vec3) -> (f32, Vec3) {
        let made = self.ripples.felt(basin.entity, Vec2::new(place.x, place.z));
        if let Some(river) = &basin.river {
            let there = river.course.at(place).map(|spot| river.flows(&spot));
            return there.map_or((basin.middle.y, Vec3::ZERO), |(level, flow)| (level + made, flow));
        }
        let Some(table) = self.table(basin) else { return (basin.middle.y + made, Vec3::ZERO) };
        let (height, moved) = table.in_tick(basin.own(place));
        let height = basin.middle.y + height + made;
        let passed = (self.seas[1].seconds - self.seas[0].seconds) as f32;
        // Waves reach about half their length down.
        let least = libm::expf((place.y - height).min(0.0) * std::f32::consts::TAU * 8.0 / table.metres);
        let moved = if passed > 0.0 { moved / passed * least } else { Vec3::ZERO };
        let flat = basin.along * moved.x + basin.along.perp() * moved.z;
        (height, Vec3::new(flat.x, moved.y, flat.y))
    }
}

/// A shared spectrum for lakes in a streamed watershed, independent of which
/// cells are resident. Sample the same spectrum as authored water at fixed
/// intervals and interpolate displacement in the renderer.
#[derive(Default)]
pub struct LakeWaves {
    sea: Sea,
    previous: Option<Made>,
    shape: Option<Shape>,
}

impl LakeWaves {
    /// The two displacement fields, the fraction between them and wind travel.
    /// The fields remain valid for the entire interval, including repeated frames.
    pub fn sample(&mut self, seconds: f64, wind: Vec2, fetch: f32) -> (Option<Arc<WaveTable>>, f32, DVec2) {
        const HZ: f64 = 16.0;
        let Some(shape) = Shape::new(fetch, 1.0, Vec2::X) else { return (None, 1.0, DVec2::ZERO) };
        if !seconds.is_finite() || !wind.is_finite() {
            return (None, 1.0, DVec2::ZERO);
        }
        let tick = (seconds * HZ).floor() / HZ;
        let next = tick + HZ.recip();
        if next != self.sea.seconds || self.shape != Some(shape) {
            let continuous = self.shape == Some(shape) && self.sea.seconds == tick;
            let before = if continuous {
                self.sea
            } else {
                Sea { seconds: tick, wind, gone: wind.as_dvec2() * tick }
            };
            self.sea = before.after(wind, HZ.recip() as f32);
            self.shape = Some(shape);
            let last = if continuous { self.previous.take() } else { None };
            let movement = Moving { shape, made: OnceCell::new(), last };
            self.previous = Some(Waters::make(&[before, self.sea], &movement));
        }
        let share = ((seconds - tick) * HZ) as f32;
        let gone = self.sea.gone - wind.as_dvec2() * (next - seconds);
        (self.previous.as_ref().and_then(|m| m.table.clone()), share, gone)
    }
}

/// See [`Basin::deep`], for the water of an entity.
fn deep(basins: &[Basin], water: EntityId, place: Vec2) -> Option<f32> {
    basins.iter().find(|basin| basin.entity == water)?.deep(place)
}

/// The steady part of the wind, along x and z.
fn air(weather: Option<&WeatherNow>) -> Vec2 {
    let speed = weather.map(|now| now.blowing().speed()).unwrap_or_default();
    Vec2::new(speed.x, speed.z)
}

/// The waters of these entities, the lakes first. `before` are those there were until now.
fn find(world: &World, among: &[EntityId], weather: Option<&WeatherNow>, before: &[Basin]) -> Vec<Basin> {
    let on = || among.iter().copied().filter(|id| world.hierarchy_enabled(*id));
    let lakes = on().filter_map(|id| {
        let water = world.entity(id)?.enabled_components::<Water3D>().next()?;
        Basin::of(id, water, world.world_matrix(id)?)
    });
    let mut basins: Vec<Basin> = lakes.collect();
    let (lakes, rained) = (basins.len(), weather.map_or(0.0, WeatherNow::rained));
    let rivers = on().filter_map(|id| {
        let entity = world.entity(id)?;
        let (water, path) = (entity.enabled_components::<River3D>().next()?, entity.enabled_components::<Path3D>().next()?);
        let mut river = River::new(water, path, world.world_matrix(id)?, rained, before.iter().filter_map(|basin| basin.river.as_ref()))?;
        river.meet(|place| basins[..lakes].iter().find(|lake| lake.holds(place)).map(|lake| lake.middle.y));
        Some(Basin::of_river(id, river))
    });
    let rivers: Vec<Basin> = rivers.collect();
    basins.extend(rivers);
    basins
}

#[cfg(test)]
mod tests {
    use horizon_scene::{SnapshotCodecs, Spatial, Transform3D, decode_snapshot_state, encode_snapshot_state};

    use super::*;
    use crate::{Change, Weather, change};

    const DT: f32 = 1.0 / 60.0;

    #[test]
    fn streamed_lakes_share_the_same_wave_interval_across_frames() {
        let mut waves = LakeWaves::default();
        let wind = Vec2::new(3.0, -1.0);
        let (a, _, _) = waves.sample(1.0, wind, 512.0);
        let (b, share, travel) = waves.sample(1.03125, wind, 512.0);
        assert_eq!(share, 0.5);
        assert_eq!(travel, wind.as_dvec2() * 1.03125);
        let b = b.unwrap();
        assert!(Arc::ptr_eq(&a.unwrap(), &b));
        let (c, _, _) = waves.sample(1.0625, wind, 512.0);
        assert_eq!(b.now, c.unwrap().before);
        assert!(waves.sample(0.0, Vec2::ZERO, 512.0).0.is_none());
    }

    fn lake(water: Water3D, at: Vec3, wind: f32) -> World {
        let mut world = World::new();
        let id = world.spawn("Lake");
        world.set_spatial(id, Spatial::D3(Transform3D { position: at, ..Default::default() }));
        world.add(id, water);
        let sky = world.spawn("Sky");
        world.add(sky, Weather { wind, ..Default::default() });
        world
    }

    fn go_on(world: &mut World, ticks: u32) {
        for _ in 0..ticks {
            world.fixed_update(DT);
        }
    }

    fn waters(world: &World) -> &Waters {
        world.resources.get::<Waters>().expect("there is water")
    }

    #[test]
    fn a_place_is_in_the_water_or_not() {
        let pool = Water3D { size: Vec3::new(8.0, 2.0, 4.0), shape: WaterShape3D::Disc, ..Default::default() };
        let mut world = lake(pool, Vec3::new(10.0, 3.0, 0.0), 0.0);
        go_on(&mut world, 2);
        let waters = waters(&world);
        let depth = |x, y, z| waters.at(Vec3::new(x, y, z)).map(|at| at.depth);
        assert_eq!(depth(10.0, 2.5, 0.0), Some(0.5));
        assert_eq!(depth(10.0, 3.5, 0.0), None, "above it");
        assert_eq!(waters.surface(Vec3::new(10.0, 3.5, 0.0)), Some(3.0));
        assert_eq!(depth(10.0, 0.5, 0.0), None, "under its ground");
        assert_eq!(depth(13.9, 2.5, 0.0), Some(0.5));
        assert_eq!(depth(13.9, 2.5, 1.0), None, "beside the oval");
        assert_eq!(waters.surface(Vec3::ZERO), None);
        assert!(waters.table(&waters.basins()[0]).is_none(), "nothing moves without wind");
    }

    #[test]
    fn a_water_that_goes_takes_its_state_along() {
        let mut world = lake(Water3D::default(), Vec3::ZERO, 0.5);
        go_on(&mut world, 1);
        let id = waters(&world).basins()[0].entity;
        world.entity_mut(id).unwrap().enabled = false;
        go_on(&mut world, 1);
        assert!(!world.resources.contains::<Waters>());
        world.entity_mut(id).unwrap().enabled = true;
        go_on(&mut world, 1);
        assert_eq!(waters(&world).basins().len(), 1);
    }

    /// An editor that draws the same moment again must not work it out again, nor send it to the card.
    #[test]
    fn the_same_moment_has_the_same_table() {
        let world = lake(Water3D::default(), Vec3::ZERO, 0.6);
        let of = [world.find("Lake").unwrap()];
        let sky = Weather { wind: 0.6, ..Default::default() };
        let mut waters = Waters::default();
        let mut look = |weather: Option<&Weather>, seconds: f64| {
            waters.settle(&world, &of, weather.map(|weather| WeatherNow::settled(weather, seconds)).as_ref());
            (waters.table(&waters.basins()[0]).map(|table| table.version), waters.move_on())
        };
        let first = look(Some(&sky), 3.0);
        assert!(first.0.is_some() && first.1);
        assert_eq!(look(Some(&sky), 3.0), first);
        assert_ne!(look(Some(&sky), 3.1).0, first.0);
        assert_eq!(look(None, 3.1), (None, false), "it lies still without weather");
    }

    /// Whoever builds a scene has the lake first and turns the wind up then.
    #[test]
    fn without_ticks_the_waves_are_those_of_the_wind_that_is_set() {
        let world = lake(Water3D::default(), Vec3::ZERO, 0.0);
        let of = [world.find("Lake").unwrap()];
        let mut waters = Waters::default();
        let mut highest = |wind: f32| {
            let weather = Weather { wind, ..Default::default() };
            waters.settle(&world, &of, Some(&WeatherNow::settled(&weather, 3.0)));
            waters.table(&waters.basins()[0]).map(|table| {
                assert_eq!(table.before, table.now, "nothing passes between two ticks");
                table.highest
            })
        };
        let first = [0.0, 0.3, 0.9, 0.3, 0.0].map(&mut highest);
        assert!(first[0].is_none() && first[4].is_none());
        assert!(first[1] > Some(0.0) && first[2] > first[1] && first[3] == first[1], "{first:?}");
    }

    #[test]
    fn a_lake_rests_again_once_the_wind_is_gone() {
        let mut world = lake(Water3D::default(), Vec3::ZERO, 0.6);
        let mut tables = vec![];
        for tick in 0..480 {
            if tick == 4 {
                change(&mut world, &Change { wind: Some(0.0), ..Default::default() }, 0.0).unwrap();
            }
            world.fixed_update(0.25);
            let waters = waters(&world);
            tables.push(waters.table(&waters.basins()[0]).is_some());
        }
        assert!(tables[..20].iter().all(|there| *there), "waves don't stop at once");
        let end = tables.iter().rposition(|there| *there).unwrap();
        assert!(end + 1 < tables.len() && tables[..=end].iter().all(|there| *there), "it rests once and for all");
    }

    /// The wind can do what it likes, no point of the surface goes faster than waves do.
    #[test]
    fn nothing_jumps_when_the_wind_turns() {
        let sea = Water3D { size: Vec3::new(300.0, 20.0, 300.0), waves: 2.0, ..Default::default() };
        let mut world = lake(sea, Vec3::ZERO, 1.0);
        go_on(&mut world, 5);
        change(&mut world, &Change { wind_direction: Some(150.0), wind: Some(0.4), ..Default::default() }, 0.0).unwrap();
        for _ in 0..120 {
            go_on(&mut world, 1);
            let waters = waters(&world);
            let table = waters.table(&waters.basins()[0]).unwrap();
            let fastest = table.before.iter().zip(&table.now).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max) / DT;
            assert!(fastest < 3.0, "{fastest} m/s");
        }
        assert!(waters(&world).at(Vec3::new(3.0, -0.8, 1.0)).unwrap().flow.length() > 0.0);
    }

    /// Two runs are the same to the last bit, and so is one that goes back and on again.
    #[test]
    fn a_world_that_goes_back_has_the_waves_it_had() {
        let mut codecs = SnapshotCodecs::new();
        codecs.component("weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>).unwrap();
        codecs.component("water/1", encode_snapshot_state::<Water3D>, decode_snapshot_state::<Water3D>).unwrap();
        codecs.resource("weather-now/1", encode_snapshot_state::<WeatherNow>, decode_snapshot_state::<WeatherNow>).unwrap();
        codecs.resource("waters/1", encode_snapshot_state::<Waters>, decode_snapshot_state::<Waters>).unwrap();
        leave_alone(&mut codecs);
        let mut world = lake(Water3D { size: Vec3::splat(80.0), ..Default::default() }, Vec3::ZERO, 0.7);
        go_on(&mut world, 30);
        change(&mut world, &Change { wind: Some(0.2), wind_direction: Some(70.0), ..Default::default() }, 1.0).unwrap();
        go_on(&mut world, 30);
        let look = |world: &World| {
            let places = [Vec3::new(1.0, -1.0, 2.0), Vec3::new(-20.0, -0.5, 7.7)];
            places.map(|place| waters(world).at(place).map(|at| (at.depth.to_bits(), at.flow.to_array().map(f32::to_bits))))
        };
        let there = world.snapshot(&codecs).unwrap();
        let then = look(&world);
        go_on(&mut world, 200);
        let first = look(&world);
        assert!(first != then && first[0].is_some());
        world.restore(&there, &codecs).unwrap();
        assert_eq!(look(&world), then, "before the next tick too");
        go_on(&mut world, 200);
        assert_eq!(look(&world), first);
    }
}
