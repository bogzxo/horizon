//! Brushes for the heights. What they do goes by time and not by how often the mouse is heard of, so a slow computer digs as deep
//! as a quick one.

use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};
use glam::{IVec2, Vec2};

use crate::erode::{erode, thermal};
use crate::shape::terrace;
use crate::{Area, BLOCK, Heights, Patch};

/// What a brush does under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tool {
    #[default]
    Raise,
    Lower,
    /// Takes away what stands out from the ground around it.
    Smooth,
    /// Goes to the height where the stroke began, or to [`Brush::level`].
    Flatten,
    /// Makes rough ground, never the same twice.
    Noise,
    /// Goes to steps as high as [`Brush::step`].
    Terrace,
    /// Lets it rain, which cuts valleys and fills the hollows below them.
    Erode,
    /// Moves scree downhill where the slope is steeper than [`Brush::talus`].
    Thermal,
}

impl Tool {
    /// What it does with Ctrl. Flatten takes a height that one gives then, and stays what it is. Steps and valleys go away again.
    pub fn opposite(self) -> Self {
        match self {
            Self::Raise => Self::Lower,
            Self::Lower => Self::Raise,
            Self::Smooth => Self::Noise,
            Self::Noise | Self::Terrace | Self::Erode | Self::Thermal => Self::Smooth,
            Self::Flatten => Self::Flatten,
        }
    }
}

/// How a brush gets weaker from its middle to its edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Falloff {
    /// Like a hill, flat at the top and at the foot.
    #[default]
    Soft,
    /// Like a ball, with a steep edge.
    Round,
    /// The same almost everywhere.
    Hard,
}

impl Falloff {
    /// From 1 in the middle to 0 at the edge, where `at` is 1.
    pub fn weight(self, at: f32) -> f32 {
        let at = at.abs();
        if at >= 1.0 {
            return 0.0;
        }
        let rest = 1.0 - at * at;
        match self {
            Self::Soft => rest * rest,
            Self::Round => rest.sqrt(),
            Self::Hard => ((1.0 - at) * 8.0).min(1.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub tool: Tool,
    /// Metres from its middle to its edge.
    pub radius: f32,
    /// From 0 to 1.
    pub strength: f32,
    pub falloff: Falloff,
    /// The height that Flatten goes to. `None` for the one where the stroke begins.
    pub level: Option<f32>,
    /// Metres from one step of Terrace to the next.
    pub step: f32,
    /// The angle where scree settles, in degrees.
    pub talus: f32,
    /// Does the same on the other side of the middle of the terrain, along x and along z.
    pub mirror: [bool; 2],
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            tool: Tool::Raise,
            radius: 5.0,
            strength: 0.5,
            falloff: Falloff::Soft,
            level: None,
            step: 2.0,
            talus: 35.0,
            mirror: [false; 2],
        }
    }
}

/// The least radius in cells. A smaller brush could fall between the corners and do nothing.
const LEAST: f32 = 1.5;
/// Heights that no terrain has. A brush that is held for an hour stops there.
const HIGHEST: f32 = 9_000.0;
/// A stroke that waits longer than this in one step was held up by something else, and doesn't dig a well for it.
const LONGEST: f32 = 0.1;

/// One stroke, from the button down to the button up.
pub struct Stroke {
    brush: Brush,
    /// The terrain as it was, which shares all tiles that the stroke doesn't change.
    before: Heights,
    within: Area,
    level: f32,
    last: Vec2,
    touched: Area,
    noise: FastNoiseLite,
    /// Another number for each time that it rains.
    rain: u64,
    /// Distance to the next thermal dab. None puts the first dab at the start of the stroke.
    thermal_left: Option<f64>,
    around: Vec<f32>,
    smooth: Vec<f32>,
    sums: Vec<f32>,
}

impl Stroke {
    /// Begins at a place in metres. Only corners in `within` are changed. `seed` is another number for every stroke, so that
    /// Noise is never the same.
    pub fn begin(heights: &Heights, brush: Brush, within: Area, place: Vec2, seed: i32) -> Self {
        let mut noise = FastNoiseLite::with_seed(seed);
        noise.set_noise_type(Some(NoiseType::OpenSimplex2));
        noise.set_fractal_type(Some(FractalType::FBm));
        noise.set_fractal_octaves(Some(4));
        // The largest bumps are half as wide as the brush, the smallest never finer than the cells can show.
        noise.set_frequency(Some(1.0 / brush.radius.max(16.0 * heights.cell())));
        Self {
            brush,
            before: heights.clone(),
            within,
            level: brush.level.unwrap_or_else(|| heights.height_at(place)),
            last: place,
            touched: Area::EMPTY,
            noise,
            rain: (seed as u32 as u64) << 32,
            thermal_left: None,
            around: Vec::new(),
            smooth: Vec::new(),
            sums: Vec::new(),
        }
    }

    pub fn brush(&self) -> &Brush {
        &self.brush
    }

    /// Another strength or size while the button is held.
    pub fn change(&mut self, brush: Brush) {
        self.brush = Brush { level: self.brush.level, ..brush };
    }

    /// Goes on to `place` in so many seconds, and gives the corners that are other ones now. A brush that rests goes on working,
    /// so call it in every frame with the button down.
    pub fn go(&mut self, heights: &mut Heights, place: Vec2, seconds: f32) -> Area {
        let seconds = seconds.clamp(0.0, LONGEST);
        if !place.is_finite() || !(self.brush.radius.is_finite() && self.brush.strength.is_finite()) || seconds == 0.0 {
            return Area::EMPTY;
        }
        let radius = self.brush.radius.max(LEAST * heights.cell());
        if self.brush.tool == Tool::Thermal {
            return self.thermal_along(heights, place, radius);
        }
        // Close enough together that a quick stroke is a valley and no row of holes.
        let steps = ((place - self.last).length() / (radius * 0.25)).ceil().clamp(1.0, 256.0);
        let mut changed = Area::EMPTY;
        for step in 1..=steps as i32 {
            let at = self.last.lerp(place, step as f32 / steps);
            changed = changed.join(&self.dab(heights, at, radius, seconds / steps));
        }
        self.last = place;
        self.touched = self.touched.join(&changed);
        changed
    }

    fn thermal_along(&mut self, heights: &mut Heights, place: Vec2, radius: f32) -> Area {
        let from = self.last.as_dvec2();
        let to = place.as_dvec2();
        let length = from.distance(to);
        let step = f64::from(radius) * 0.25;
        let mut next = self.thermal_left.unwrap_or(0.0).min(step);
        let mut changed = Area::EMPTY;
        while next <= length + 1e-7 {
            let share = if length == 0.0 { 0.0 } else { (next / length).min(1.0) };
            let at = from.lerp(to, share).as_vec2();
            let at = Vec2::new(round(at.x), round(at.y));
            changed = changed.join(&self.dab(heights, at, radius, 1.0 / 12.0));
            next += step;
        }
        self.thermal_left = Some((next - length).max(1e-7));
        self.last = place;
        self.touched = self.touched.join(&changed);
        changed
    }

    /// Rounds the heights to a millimetre, so that the same terrain is the same file, and gives what undoes the stroke. `None` if
    /// nothing is another height.
    pub fn end(self, heights: &mut Heights) -> Option<Patch> {
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for block in self.touched.squares(BLOCK) {
            let area = Area::new(block * BLOCK, (block + 1) * BLOCK).overlap(&self.touched);
            self.before.read(area, &mut old);
            heights.read(area, &mut new);
            // The heights of a file from another program aren't round, and one that the stroke left alone stays what it is.
            for (new, _) in new.iter_mut().zip(&old).filter(|(new, old)| new != old) {
                *new = round(*new);
            }
            heights.write(area, &new);
        }
        heights.tidy(self.touched);
        heights.patch(&self.before, self.touched)
    }

    /// Puts everything back, for Escape. Gives the corners that are other ones now.
    pub fn cancel(self, heights: &mut Heights) -> Area {
        *heights = self.before;
        self.touched
    }

    fn dab(&mut self, heights: &mut Heights, at: Vec2, radius: f32, seconds: f32) -> Area {
        let [x, z] = self.brush.mirror;
        let mut changed = Area::EMPTY;
        for (mirrored, side) in
            [(true, Vec2::ONE), (x, Vec2::new(-1.0, 1.0)), (z, Vec2::new(1.0, -1.0)), (x && z, Vec2::NEG_ONE)]
        {
            if mirrored {
                changed = changed.join(&self.dab_on(heights, at * side, side, radius, seconds));
            }
        }
        changed
    }

    /// `side` turns a mirrored place back to where the mouse is, so that the noise there is mirrored too.
    fn dab_on(&mut self, heights: &mut Heights, at: Vec2, side: Vec2, radius: f32, seconds: f32) -> Area {
        let cell = heights.cell();
        let (middle, reach) = (at / cell, radius / cell);
        let area = Area::around(middle, reach).overlap(&self.within);
        if area.is_empty() {
            return Area::EMPTY;
        }
        let strength = self.brush.strength.clamp(0.0, 1.0);
        // In a second a brush at full strength raises as much as it is wide, whatever its size, so a large one feels like a small one.
        let rise = strength * radius * seconds;
        // How much of the way to where it goes is done in this time. The weight belongs into the power, so that two short steps do as
        // much as one long one near the edge too.
        let haste = -8.0 * strength * strength * seconds;
        let share = |weight: f32| -(haste * weight).exp_m1();

        let tool = self.brush.tool;
        // Smooth looks beyond its edge, or it would draw a line there.
        let blur = if tool == Tool::Smooth { ((reach / 8.0) as i32).clamp(1, 32) } else { 0 };
        let seen = area.grown(2 * blur);
        heights.read(seen, &mut self.around);
        if blur > 0 {
            self.blur(seen, blur);
        }
        let falloff = self.brush.falloff;
        let weight_of = |number: usize| {
            let corner = seen.min + IVec2::new(number as i32 % seen.size().x, number as i32 / seen.size().x);
            falloff.weight((corner.as_vec2() - middle).length() / reach)
        };
        if tool == Tool::Erode {
            self.rain += 1;
            self.smooth.clone_from(&self.around);
            erode(&mut self.smooth, seen.size(), cell, strength * seconds, self.rain, &weight_of);
        }
        if tool == Tool::Thermal {
            self.smooth.clone_from(&self.around);
            thermal(&mut self.smooth, seen.size(), cell, self.brush.talus, strength * seconds * 12.0, &mut self.sums, &weight_of);
        }
        if tool == Tool::Terrace {
            // By the ground before the stroke, or the steps would wander while the brush rests.
            self.before.read(seen, &mut self.smooth);
        }
        let step = self.brush.step.max(0.01);

        let (wide, size) = (seen.size().x as usize, area.size());
        for row in 0..size.y {
            let z = (area.min.y + row) as f32 - middle.y;
            // Only as far as the circle goes in this row.
            let half = (reach * reach - z * z).max(0.0).sqrt();
            let first = ((middle.x - half).ceil() as i32).max(area.min.x);
            let last = ((middle.x + half).floor() as i32 + 1).min(area.max.x);
            let start = (row + 2 * blur) as usize * wide + (2 * blur) as usize;
            for x in first..last {
                let away = Vec2::new(x as f32 - middle.x, z);
                let weight = self.brush.falloff.weight(away.length() / reach);
                let here = start + (x - area.min.x) as usize;
                let height = self.around[here];
                let new = match tool {
                    Tool::Raise => height + rise * weight,
                    Tool::Lower => height - rise * weight,
                    Tool::Smooth => height + (self.smooth[here] - height) * share(weight),
                    Tool::Flatten => height + (self.level - height) * share(weight),
                    Tool::Terrace => height + (terrace(self.smooth[here], step) - height) * share(weight),
                    Tool::Erode | Tool::Thermal => self.smooth[here],
                    Tool::Noise => {
                        let place = Vec2::new(x as f32, (area.min.y + row) as f32) * cell * side;
                        height + self.noise.get_noise_2d(place.x, place.y) * rise * 0.5 * weight
                    }
                };
                self.around[here] = new.clamp(-HIGHEST, HIGHEST);
            }
        }
        heights.write(seen, &self.around);
        area
    }

    /// The mean of the ground around every corner, taken twice, which is as good as round. It costs the same for any width. What
    /// is too near to the edge of `area` for that stays as it is, and nobody asks for it.
    fn blur(&mut self, area: Area, by: i32) {
        let (wide, deep) = (area.size().x as usize, area.size().y as usize);
        let (by, count) = (by as usize, (2 * by + 1) as f32);
        self.smooth.clone_from(&self.around);
        for _ in 0..2 {
            // Along x, row by row, from the sums up to each corner.
            for row in self.smooth.chunks_exact_mut(wide) {
                // Around the first height, so that a high mountain loses no digits.
                let base = row[0];
                self.sums.clear();
                self.sums.push(0.0);
                let mut sum = 0.0;
                self.sums.extend(row.iter().map(|height| {
                    sum += height - base;
                    sum
                }));
                for x in by..wide.saturating_sub(by) {
                    row[x] = base + (self.sums[x + by + 1] - self.sums[x - by]) / count;
                }
            }
            // Along z, column by column: a window goes down, one height comes in and one goes out.
            self.sums.clear();
            self.sums.extend_from_slice(&self.smooth);
            for x in 0..wide {
                let base = self.sums[x];
                let mut sum: f32 = (0..(2 * by).min(deep)).map(|z| self.sums[z * wide + x] - base).sum();
                for z in by..deep.saturating_sub(by) {
                    sum += self.sums[(z + by) * wide + x] - base;
                    self.smooth[z * wide + x] = base + sum / count;
                    sum -= self.sums[(z - by) * wide + x] - base;
                }
            }
        }
    }
}

/// To a millimetre, and never to a zero with a minus, which would be another file.
pub(crate) fn round(height: f32) -> f32 {
    ((f64::from(height) * 1000.0).round() / 1000.0) as f32 + 0.0
}
