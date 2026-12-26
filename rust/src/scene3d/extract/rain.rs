//! Rain and snow. The weather makes them around the camera, so nobody puts an emitter for them into a scene. Drops fall with the
//! wind, and none begins under a roof.

use std::sync::Arc;

use glam::{Affine3, Vec3};

use crate::core::Color;
use crate::render3d::cover::{CELLS, Cover, SIDE};
use crate::render3d::particles::{Emitter, Floor, Lands, Look, Shape};
use crate::render3d::trial::{RAIN_BRIGHT, RAIN_DROPS, RAIN_LONG, RAIN_SIZE};

/// Nobody else has these numbers, because the emitters of a scene count from 1.
const FIRST_ID: u64 = u64::MAX - 2;
/// What pulls everything down, in metres a second in every second.
const PULL: f32 = 9.81;

/// How one of them falls.
struct Falls {
    /// How many a second at the most.
    rate: f32,
    /// Metres a second in calm air.
    speed: f32,
    /// How far above the camera they begin, how wide the box is and for how long they are there.
    above: f32,
    wide: f32,
    lifetime: f32,
    maximum: u32,
    size: f32,
    size_spread: f32,
    stretch: f32,
    turbulence: f32,
    color: [f32; 4],
    lands: Lands,
    look: Look,
    seed: u32,
}

/// Rain is two boxes, fine drops close by and larger ones around them, which would be thinner than a pixel otherwise. What is
/// farther away is in the fog.
const RAIN: Falls = Falls {
    rate: 4_000.0,
    speed: 11.0,
    above: 7.0,
    wide: 14.0,
    lifetime: 1.1,
    maximum: 8_192,
    size: 0.0025,
    size_spread: 0.0,
    stretch: 0.024,
    turbulence: 0.0,
    color: [0.75, 0.82, 0.88, 0.42],
    lands: Lands::Splashes,
    look: Look::Drop,
    seed: 11,
};
const FAR_RAIN: Falls = Falls {
    rate: 30_000.0,
    above: 14.0,
    wide: 48.0,
    lifetime: 1.9,
    maximum: 65_536,
    size: 0.005,
    color: [0.75, 0.82, 0.88, 0.34],
    seed: 13,
    ..RAIN
};
const SNOW: Falls = Falls {
    rate: 700.0,
    speed: 1.2,
    above: 5.0,
    wide: 26.0,
    lifetime: 8.0,
    maximum: 6_144,
    size: 0.025,
    size_spread: 0.5,
    stretch: 0.0,
    turbulence: 0.35,
    color: [0.96, 0.97, 1.0, 0.88],
    lands: Lands::Stays,
    look: Look::Dot,
    seed: 12,
};

/// What of it has come down so far.
#[derive(Default)]
pub(super) struct Rain {
    time: f64,
    born: [f64; 3],
    since: [f64; 3],
    /// The cover that the last floor was made of, and that floor.
    floor: Option<(Arc<Cover>, Arc<Floor>)>,
}

/// What a frame knows of the weather.
pub(super) struct Sky {
    /// From 0 to 1.
    pub rain: f32,
    pub snow: f32,
    /// Metres a second, with the gust that is at the camera. So all drops of a moment slant alike, and more in a gust.
    pub wind: Vec3,
    pub eye: Vec3,
    pub time: f64,
    /// Nothing of the last frame counts any more.
    pub cut: bool,
    /// The highest thing at each place around the camera.
    pub roofs: Option<Arc<Floor>>,
}

impl Rain {
    /// Where drops end: on the highest thing at each place, which may be water. The finer level of the cover is wide enough for them.
    pub fn roofs(&mut self, cover: Option<Arc<Cover>>) -> Option<Arc<Floor>> {
        let cover = cover?;
        if let Some((of, floor)) = &self.floor
            && Arc::ptr_eq(of, &cover)
        {
            return Some(floor.clone());
        }
        let floor = Floor {
            low: cover.lowest(0)?,
            cell: CELLS[0],
            side: SIDE as u32,
            heights: cover.heights()[..SIDE * SIDE].iter().map(|above| above.highest()).collect(),
        };
        let floor = Arc::new(floor);
        self.floor = Some((cover, floor.clone()));
        Some(floor)
    }

    /// Puts the emitters of this frame into `out`.
    pub fn fall(&mut self, sky: &Sky, out: &mut Vec<Emitter>) {
        let gap = sky.time - self.time;
        let step = if sky.cut || !(0.0..=1.0).contains(&gap) { None } else { Some(gap) };
        self.time = sky.time;
        for (at, (falls, share)) in [(&RAIN, sky.rain), (&SNOW, sky.snow), (&FAR_RAIN, sky.rain)].into_iter().enumerate() {
            let share = share.clamp(0.0, 1.0);
            // What falls falls on when nothing follows, so the emitter stays until its last one is down.
            let (since, born) = (&mut self.since[at], &mut self.born[at]);
            if share <= 0.0 {
                *since = if step.is_none() { f64::NEG_INFINITY } else { since.min(0.0) - gap.max(0.0) };
                if *since > -f64::from(falls.lifetime) {
                    out.push(falls.emitter(at, sky, 0.0, *born, 0.0));
                }
                continue;
            }
            match step {
                // A scene that begins in the rain, and one that is seen from somewhere else.
                None => *since = f64::INFINITY,
                Some(step) => *since = since.max(0.0) + step,
            }
            // The first drops of a shower are far from each other.
            let rate = falls.rate * share * falls.more();
            *born += f64::from(rate) * step.unwrap_or(0.0);
            out.push(falls.emitter(at, sky, rate, *born, *since as f32));
        }
    }
}

impl Falls {
    /// How many times as many of them as usual there are. Only rain has switches for how it looks.
    fn more(&self) -> f32 {
        if self.look == Look::Drop { RAIN_DROPS.get() } else { 1.0 }
    }

    fn emitter(&self, at: usize, sky: &Sky, rate: f32, born: f64, since: f32) -> Emitter {
        let way = sky.wind.with_y(0.0) - Vec3::Y * self.speed;
        // They come from where the wind does, so that they are around the camera when they are as low as that.
        let place = sky.eye + Vec3::Y * self.above - sky.wind.with_y(0.0) * (self.above / self.speed);
        let [size, long, seen] = match self.look {
            Look::Drop => [RAIN_SIZE.get(), RAIN_LONG.get(), RAIN_BRIGHT.get()],
            _ => [1.0; 3],
        };
        let [r, g, b, a] = self.color;
        let color = Color { r, g, b, a: (a * seen).min(1.0) }.linear();
        let color = [color.r, color.g, color.b, color.a];
        Emitter {
            id: FIRST_ID + at as u64,
            place: Affine3::from_translation(place),
            time: sky.time,
            born,
            since,
            rate,
            maximum: (self.maximum as f32 * self.more()) as u32,
            seed: self.seed,
            follows: true,
            outside: true,
            shape: Shape::Box,
            size: Vec3::new(self.wide, 2.0, self.wide),
            direction: way,
            spread: 3.0,
            speed: way.length(),
            speed_spread: 0.1,
            lifetime: self.lifetime,
            // At this drag the pull keeps them at their speed, and the gusts take them along.
            pull: Vec3::NEG_Y * PULL,
            drag: PULL / self.speed,
            wind: 1.0,
            turbulence: self.turbulence,
            turbulence_size: 2.0,
            lands: self.lands,
            floor: sky.roofs.clone(),
            look: self.look,
            // The renderer counts from the middle.
            start_size: self.size * size * 0.5,
            end_size: self.size * size * 0.5,
            size_spread: self.size_spread,
            stretch: self.stretch * long,
            start_color: color,
            end_color: color,
            fade_in: 0.05,
            fade_out: 0.05,
            softness: 0.2,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::{IVec2, Vec2};

    use super::*;

    fn sky(rain: f32, time: f64) -> Sky {
        Sky { rain, snow: 0.0, wind: Vec3::X * 6.0, eye: Vec3::new(3.0, 2.0, 1.0), time, cut: time == 0.0, roofs: None }
    }

    #[test]
    fn a_shower_begins_with_its_first_drops_and_ends_with_its_last() {
        let mut rain = Rain::default();
        let mut frame = |share: f32, time: f64| {
            let mut out = vec![];
            rain.fall(&sky(share, time), &mut out);
            out
        };
        assert!(frame(0.0, 0.0).is_empty());
        assert!(frame(0.0, 0.5).is_empty());
        let first = frame(0.5, 0.6);
        assert_eq!(first.len(), 2);
        assert!((first[0].born - 200.0).abs() < 0.1 && (first[0].since - 0.1).abs() < 1e-3, "{} {}", first[0].born, first[0].since);
        // Drops in the air still come down.
        let after = frame(0.0, 0.7);
        assert_eq!((after.len(), after[0].rate, after[0].born), (2, 0.0, first[0].born));
        // Those from farther up are the last.
        assert_eq!((frame(0.0, 1.5).len(), frame(0.0, 2.0).len(), frame(0.0, 2.7).len()), (2, 1, 0));
    }

    /// A drop that begins in the middle of the box is where the camera is when it is as low as that.
    #[test]
    fn the_rain_comes_from_where_the_wind_does() {
        let (mut rain, mut out) = (Rain::default(), vec![]);
        rain.fall(&sky(1.0, 0.0), &mut out);
        let drop = &out[0];
        assert_eq!(drop.since, f32::INFINITY);
        let way = drop.direction.normalize() * drop.speed;
        let place = Vec3::from(drop.place.translation) + way * (RAIN.above / RAIN.speed);
        assert!(place.abs_diff_eq(Vec3::new(3.0, 2.0, 1.0), 1e-3), "{place}");
    }

    #[test]
    fn drops_end_on_the_highest_thing() {
        let mut cover = Cover::default();
        assert!(Rain::default().roofs(Some(Arc::new(cover.shared()))).is_none(), "nobody has looked yet");
        cover.follow(Vec2::new(-7.0, 40.0));
        while let Some(cell) = cover.next_cell() {
            let on = cell.place();
            cover.tell(cell, Some(if on.x < -7.0 { 3.0 } else { 0.0 }));
        }
        let cover = Arc::new(cover.shared());
        let mut rain = Rain::default();
        let floor = rain.roofs(Some(cover.clone())).unwrap();
        let height = |x: f32, z: f32| {
            let cell = (Vec2::new(x, z) / floor.cell).floor().as_ivec2();
            assert!((cell - floor.low).cmpge(IVec2::ZERO).all() && (cell - floor.low).cmplt(IVec2::splat(floor.side as i32)).all());
            let at = cell.rem_euclid(IVec2::splat(floor.side as i32));
            floor.heights[(at.y * floor.side as i32 + at.x) as usize]
        };
        assert_eq!([height(-7.3, 40.0), height(-6.8, 40.0), height(-38.0, 70.0), height(24.0, 9.0)], [3.0, 0.0, 3.0, 0.0]);
        // The renderer sends a floor to the card again only when it is another one.
        assert!(Arc::ptr_eq(&floor, &rain.roofs(Some(cover)).unwrap()));
        assert!(rain.roofs(None).is_none());
    }

    /// The oldest would vanish in the air otherwise.
    #[test]
    fn all_that_falls_has_room() {
        for falls in [&RAIN, &SNOW, &FAR_RAIN] {
            assert!(falls.rate * falls.lifetime <= falls.maximum as f32);
            // And it gets down to the ground below a camera that stands high.
            assert!(falls.speed * falls.lifetime > falls.above + 3.0);
        }
    }
}
