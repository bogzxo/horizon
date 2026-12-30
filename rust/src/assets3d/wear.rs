//! Scratches, cracks, rust and other wear, put together into three textures that repeat. A shader reads them once, however many effects
//! are in them. `kernels.wgsl` in horizon-render3d has the other side.
//!
//! | Texture  | Red              | Green      | Blue               | Alpha              |
//! |----------|------------------|------------|--------------------|--------------------|
//! | `Look`   | color            | color      | color              | roughness          |
//! | `Order`  | everywhere       | edges      | joints             | low                |
//! | `Shape`  | normal to the right | normal up | opacity and metal | high               |
//!
//! The order of a texel says when it shows: 1 as soon as anything is worn, close to 0 only at full wear, and 0 never. So scratches come
//! one after the other, and each gets wider from its middle. `Order.r` has two halves: from 0.5 on what shows everywhere, below what
//! shows only where somebody paints.
//!
//! Blue of `Shape` has the opacity in its lower half and how much of a metal it is in the upper one. Metal is always opaque, so all that
//! lies between two texels makes sense.

use super::AssetPath;

/// Pixels along one side of the textures.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SIDE: usize = 1024;

/// Goes up when the same recipe gives other textures.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const VERSION: u32 = 1;

/// What an effect draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum WearKind {
    #[default]
    Scratches,
    Scuffs,
    WornEdges,
    Creases,
    Cracks,
    Stains,
    Dust,
    Rust,
    PeelingPaint,
}

/// Where on an object an effect shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum WearPlace {
    #[default]
    Everywhere,
    /// Where the surface bends outwards.
    Edges,
    /// Where bones meet, such as elbows and knees.
    Joints,
    /// From the foot of the object upwards.
    Low,
    /// What faces up.
    High,
    /// Where it is painted.
    Paint,
}

/// One effect with a number for everything.
#[derive(Clone, Debug, PartialEq)]
pub struct WearLook {
    pub kind: WearKind,
    pub place: WearPlace,
    /// The part of its place that it takes at full wear, from 0 to 1.
    pub amount: f32,
    /// Meters: the width of a scratch, or the distance between two cracks, folds or spots.
    pub size: f32,
    /// Meters, of a scratch or a fold.
    pub length: f32,
    /// Radians from the horizontal direction of the texture coordinates, and how far from it, from 0 for none to 1 for every direction.
    pub direction: f32,
    pub spread: f32,
    /// Meters between the surface and the deepest spot.
    pub depth: f32,
    /// Linear.
    pub color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub opacity: f32,
    pub seed: u32,
    /// Shows only where this picture is white. It covers one tile.
    pub mask: AssetPath,
}

/// All effects of a material, the lowest one first.
#[derive(Clone, Debug)]
pub struct WearRecipe {
    /// Meters of one repeat.
    pub tile: f32,
    pub effects: Vec<WearLook>,
}

/// One of the three textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WearPart {
    Look,
    Order,
    Shape,
}

impl WearRecipe {
    /// Everything but the paths, as numbers. Equal ones give equal textures if their masks are equal.
    pub(crate) fn words(&self) -> impl Iterator<Item = u32> + '_ {
        let bits = |number: f32| if number == 0.0 { 0 } else { number.to_bits() };
        std::iter::once(bits(self.tile)).chain(self.effects.iter().flat_map(move |look| {
            let WearLook { kind, place, amount, size, length, direction, spread, depth, color, roughness, metallic, opacity, seed, mask: _ } = look;
            let numbers = [*amount, *size, *length, *direction, *spread, *depth, color[0], color[1], color[2], *roughness, *metallic, *opacity];
            [*kind as u32, *place as u32, *seed].into_iter().chain(numbers.map(bits))
        }))
    }

    /// The masks, one for each effect. The path is empty where there is none.
    pub(crate) fn masks(&self) -> impl Iterator<Item = &AssetPath> {
        self.effects.iter().map(|look| &look.mask)
    }

    /// Meters across the finest thing in it, which tells from where on nobody sees it any more.
    pub(crate) fn finest(&self) -> f32 {
        let of = |look: &WearLook| match look.kind {
            WearKind::Scratches | WearKind::Scuffs => look.size,
            WearKind::Cracks | WearKind::Creases => look.size * 0.1,
            _ => look.size * 0.25,
        };
        self.effects.iter().map(of).fold(f32::INFINITY, f32::min).clamp(1e-5, 1.0)
    }
}

impl PartialEq for WearRecipe {
    fn eq(&self, other: &Self) -> bool {
        self.words().eq(other.words()) && self.masks().eq(other.masks())
    }
}

impl Eq for WearRecipe {}
impl std::hash::Hash for WearRecipe {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.words().for_each(|word| word.hash(state));
        self.masks().for_each(|mask| mask.hash(state));
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use baking::bake;

#[cfg(not(target_arch = "wasm32"))]
mod baking {
    use glam::{Vec2, Vec3};
    use rayon::prelude::*;

    use super::*;
    use crate::render3d::nanite::mesh3d::import::ImportedImage;

    const ALL: usize = SIDE * SIDE;

    /// What one effect puts on the tile.
    struct Marks {
        /// See the head of the file. 0 where there is nothing.
        order: Vec<f32>,
        /// Meters above the surface.
        height: Vec<f32>,
        /// How much lighter the color is.
        tone: Vec<f32>,
    }

    impl Marks {
        fn new() -> Self {
            Self { order: vec![0.0; ALL], height: vec![0.0; ALL], tone: vec![1.0; ALL] }
        }
    }

    fn hash(x: i32, y: i32, seed: u32) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
        h = (h ^ h >> 15).wrapping_mul(0x2c1b_3c6d);
        h = (h ^ h >> 12).wrapping_mul(0x297a_2d39);
        h ^ h >> 15
    }

    /// From 0 to 1.
    fn chance(x: i32, y: i32, seed: u32) -> f32 {
        (hash(x, y, seed) >> 8) as f32 / 16_777_215.0
    }

    /// Smooth noise from 0 to 1 that repeats after `cells`.
    fn noise(at: Vec2, cells: [i32; 2], seed: u32) -> f32 {
        let whole = at.floor();
        let part = at - whole;
        let part = part * part * (Vec2::splat(3.0) - 2.0 * part);
        let (x, y) = (whole.x as i32, whole.y as i32);
        let corner = |dx: i32, dy: i32| chance((x + dx).rem_euclid(cells[0]), (y + dy).rem_euclid(cells[1]), seed);
        let mix = |a: f32, b: f32, share: f32| a + (b - a) * share;
        mix(mix(corner(0, 0), corner(1, 0), part.x), mix(corner(0, 1), corner(1, 1), part.x), part.y)
    }

    /// Several sizes of noise. `at` is from 0 to 1 on the tile, and the largest has `cells` on it.
    fn clouds(at: Vec2, cells: [i32; 2], octaves: u32, seed: u32) -> f32 {
        let (mut sum, mut all, mut share, mut cells) = (0.0, 0.0, 1.0, cells);
        for octave in 0..octaves {
            sum += share * noise(at * Vec2::new(cells[0] as f32, cells[1] as f32), cells, seed.wrapping_add(octave * 101));
            all += share;
            share *= 0.55;
            cells = cells.map(|count| count * 2);
        }
        sum / all
    }

    /// How far the nearest border between two cells is and which cell it is in, in cells of Worley's noise that repeats after `cells`.
    fn cracked(at: Vec2, cells: i32, seed: u32) -> (f32, u32) {
        let whole = at.floor();
        let (x, y) = (whole.x as i32, whole.y as i32);
        let point = |dx: i32, dy: i32| {
            let (cx, cy) = ((x + dx).rem_euclid(cells), (y + dy).rem_euclid(cells));
            let inside = Vec2::new(chance(cx, cy, seed), chance(cx, cy, seed ^ 0x55));
            whole + Vec2::new(dx as f32, dy as f32) + 0.1 + 0.8 * inside - at
        };
        let around = || (-2..=2).flat_map(|dy| (-2..=2).map(move |dx| (dx, dy)));
        let nearest = around().map(|(dx, dy)| (point(dx, dy), (dx, dy))).min_by(|a, b| a.0.length_squared().total_cmp(&b.0.length_squared()));
        let (own, (ox, oy)) = nearest.unwrap_or_default();
        let border = around().filter(|other| *other != (ox, oy)).map(|(dx, dy)| {
            let other = point(dx, dy);
            (0.5 * (own + other)).dot((other - own).normalize_or_zero())
        });
        (border.fold(f32::INFINITY, f32::min).max(0.0), hash((x + ox).rem_euclid(cells), (y + oy).rem_euclid(cells), seed ^ 0xaa))
    }

    /// `each` for every texel, by its place from 0 to 1.
    fn fill(to: &mut [f32], each: impl Fn(Vec2) -> f32 + Sync) {
        to.par_chunks_exact_mut(SIDE).enumerate().for_each(|(y, row)| {
            for (x, texel) in row.iter_mut().enumerate() {
                *texel = each(Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / SIDE as f32);
            }
        });
    }

    /// Spreads values evenly from 0 to 1, so that a share of 0.3 is above 0.7. The highest stay the highest.
    fn spread_evenly(values: &mut [f32]) {
        const STEPS: usize = 4096;
        let place = |value: f32| (value.clamp(0.0, 1.0) * (STEPS - 1) as f32) as usize;
        let mut counts = vec![0u32; STEPS];
        values.iter().for_each(|value| counts[place(*value)] += 1);
        let mut below = 0;
        let shares: Vec<f32> = counts
            .iter()
            .map(|count| {
                below += count;
                (below as f32 - 0.5 * *count as f32) / values.len() as f32
            })
            .collect();
        values.par_iter_mut().for_each(|value| *value = shares[place(*value)]);
    }

    /// So many cells of this size go on the tile.
    fn cells(tile: f32, size: f32) -> i32 {
        (tile / size.max(1e-5)).round().clamp(1.0, 256.0) as i32
    }

    /// Lines from random places. `rank` says from the middle of a line, from 0 to 1, and its number when it shows.
    fn lines(marks: &mut Marks, look: &WearLook, tile: f32, count: usize, rank: impl Fn(Vec2, usize) -> f32) {
        let pixel = tile / SIDE as f32;
        for line in 0..count {
            let random = |what: u32| chance(line as i32, what as i32, look.seed ^ 0x5c7a);
            let middle = Vec2::new(random(0), random(1)) * SIDE as f32;
            // Turning to both sides alike, and more often a little than a lot.
            let turn = 2.0 * random(2) - 1.0;
            let angle = look.direction + std::f32::consts::FRAC_PI_2 * look.spread * turn * (0.5 + 0.5 * turn.abs());
            let long = look.length * (0.25 + 1.25 * random(3) * random(3)) / pixel;
            let long = long.min(SIDE as f32 * 0.45);
            let bend = (random(4) - 0.5) * 0.6 / long.max(1.0);
            // No line is thinner than what the texture can hold, or it would be dashes.
            let radius = (0.5 * look.size * (0.6 + 0.9 * random(5)) / pixel).max(0.75);
            let order = rank(middle / SIDE as f32, line);
            let tone = 0.85 + 0.3 * random(6);
            let wide = radius.ceil() as i32 + 1;
            let steps = (long * 2.0).ceil() as i32;
            let mut at = middle - Vec2::from_angle(angle) * long * 0.5;
            for step in 0..=steps {
                let along = step as f32 / steps.max(1) as f32;
                at += Vec2::from_angle(angle + bend * (along - 0.5) * long) * 0.5;
                // It begins suddenly and runs out slowly.
                let press = (along * 12.0).min((1.0 - along) * 2.5).clamp(0.0, 1.0);
                let press = press * (0.7 + 0.3 * chance(step / 9, line as i32, look.seed));
                let center = at.floor();
                for dy in -wide..=wide {
                    for dx in -wide..=wide {
                        let texel = center + Vec2::new(dx as f32, dy as f32);
                        let away = (texel + 0.5 - at).length() / radius;
                        if away >= 1.6 {
                            continue;
                        }
                        let place = (texel.y as i32).rem_euclid(SIDE as i32) as usize * SIDE + (texel.x as i32).rem_euclid(SIDE as i32) as usize;
                        let inside = (1.0 - away * away).max(0.0);
                        let own = order * (press * (0.35 + 0.65 * inside)) * f32::from(u8::from(away < 1.0));
                        // What was pushed aside lies on both sides of it.
                        let rim = 0.25 * (1.0 - ((away - 1.2) / 0.4).powi(2)).max(0.0);
                        let height = look.depth * press * (rim - inside);
                        if own > marks.order[place] {
                            (marks.order[place], marks.tone[place]) = (own, tone);
                        }
                        if height.abs() > marks.height[place].abs() {
                            marks.height[place] = height;
                        }
                    }
                }
            }
        }
    }

    /// Lines for each square meter that are as many as fit on it before they are more scratch than surface.
    fn count_of(look: &WearLook, tile: f32, share: f32) -> usize {
        // The mean of the lengths in `lines` is about half of `length`.
        let each = (0.55 * look.length * look.size.max(tile / SIDE as f32 * 1.5)).max(1e-9);
        ((tile * tile * share / each) as usize).clamp(4, 6000)
    }

    fn draw(look: &WearLook, tile: f32) -> Marks {
        let mut marks = Marks::new();
        let Marks { order, height, tone } = &mut marks;
        let (size, seed) = (cells(tile, look.size), look.seed);
        let along = Vec2::from_angle(look.direction);
        match look.kind {
            WearKind::Scratches => {
                let count = count_of(look, tile, 0.14);
                lines(&mut marks, look, tile, count, |_, line| 1.0 - (line as f32 + 0.5) / count as f32);
            }
            WearKind::Scuffs => {
                // Fine scratches side by side, in patches.
                let patches = cells(tile, look.length * 2.0);
                let count = count_of(look, tile, 0.8);
                lines(&mut marks, look, tile, count, |at, line| {
                    let patch = clouds(at, [patches; 2], 2, seed ^ 0x31);
                    ((patch - 0.35) * 2.2).clamp(0.02, 1.0) * (0.6 + 0.4 * chance(line as i32, 9, seed))
                });
            }
            WearKind::WornEdges => {
                fill(order, |at| clouds(at, [size; 2], 5, seed));
                spread_evenly(order);
                fill(tone, |at| 0.85 + 0.3 * clouds(at, [size * 4; 2], 3, seed ^ 0x77));
                sink(height, order, look, 0.12);
            }
            WearKind::Creases => {
                // Folds of leather: ridges that are longer than wide and not quite straight.
                let across = cells(tile, look.size);
                let lengthwise = cells(tile, look.length.max(look.size));
                // Only a grid along the sides of the tile repeats, so a fold goes along the nearer one and swings by the rest.
                let is_steep = along.y.abs() > along.x.abs();
                let slant = if is_steep { along.x / along.y } else { along.y / along.x };
                let counts = if is_steep { [across, lengthwise] } else { [lengthwise, across] };
                let slant = (slant * across as f32 / lengthwise as f32).round() * lengthwise as f32 / across as f32;
                let ridge = |at: Vec2| {
                    let swing = 0.35 * look.size / tile * (clouds(at, [lengthwise * 2; 2], 3, seed ^ 0x13) - 0.5) * 2.0;
                    let at = if is_steep { Vec2::new(at.x - at.y * slant + swing, at.y) } else { Vec2::new(at.x, at.y - at.x * slant + swing) };
                    let fold = |counts: [i32; 2], seed| 1.0 - (2.0 * noise(at * Vec2::new(counts[0] as f32, counts[1] as f32), counts, seed) - 1.0).abs();
                    let large = fold(counts, seed);
                    let small = fold(counts.map(|count| count * 2), seed ^ 0x29);
                    (0.7 * large.powi(6) + 0.3 * small.powi(8)).min(1.0)
                };
                fill(order, ridge);
                height.par_iter_mut().zip(&*order).for_each(|(height, fold)| *height = -look.depth * fold);
                // The bottom of a fold is the first to crack, so what is flat never counts.
                order.par_iter_mut().for_each(|fold| *fold = ((*fold - 0.25) / 0.75).max(0.0));
            }
            WearKind::Cracks => {
                let wide = 0.045;
                let bent = |at: Vec2| at + 0.35 / size as f32 * (Vec2::new(clouds(at, [size * 2; 2], 3, seed ^ 1), clouds(at, [size * 2; 2], 3, seed ^ 2)) - 0.5);
                let near = |at: Vec2| (1.0 - cracked(bent(at) * size as f32, size, seed).0 / wide).max(0.0);
                // Whole nets of cracks come one after the other.
                fill(order, |at| {
                    let near = near(at);
                    if near > 0.0 { near.sqrt() * (0.15 + 0.85 * ((clouds(at, [(size / 4).max(1); 2], 3, seed ^ 3) - 0.25) * 2.0).clamp(0.0, 1.0)) } else { 0.0 }
                });
                fill(height, |at| -look.depth * near(at));
            }
            WearKind::Stains => {
                let blot = |at: Vec2| clouds(at, [size; 2], 5, seed);
                fill(order, |at| blot(at));
                spread_evenly(order);
                // What dries leaves the most at its edge.
                tone.par_iter_mut().zip(&*order).for_each(|(tone, order)| *tone = 1.0 - 0.25 * (1.0 - (order * 6.0).fract()).powi(6));
            }
            WearKind::Dust => {
                fill(order, |at| 0.75 * clouds(at, [size; 2], 5, seed) + 0.25 * clouds(at, [size * 16; 2], 2, seed ^ 0x3));
                spread_evenly(order);
                fill(tone, |at| 0.9 + 0.2 * clouds(at, [size * 8; 2], 3, seed ^ 0x9));
            }
            WearKind::Rust => {
                fill(order, |at| 0.8 * clouds(at, [size; 2], 6, seed) + 0.2 * clouds(at, [size * 12; 2], 2, seed ^ 0x5));
                spread_evenly(order);
                fill(tone, |at| 0.45 + 1.1 * clouds(at, [size * 3; 2], 4, seed ^ 0x8));
                fill(height, |at| look.depth * (clouds(at, [size * 10; 2], 3, seed ^ 0x6) - 0.3));
                // It stands on the metal only where there is any.
                height.par_iter_mut().zip(&*order).for_each(|(height, order)| *height *= (4.0 * (order + look.amount - 1.0)).clamp(0.0, 1.0));
            }
            WearKind::PeelingPaint => {
                // Whole flakes come off, and next to a hole the paint is loose already.
                let flakes = size * 4;
                let bent = |at: Vec2| at + 0.5 / flakes as f32 * (Vec2::new(clouds(at, [flakes; 2], 3, seed ^ 1), clouds(at, [flakes; 2], 3, seed ^ 2)) - 0.5);
                fill(order, |at| {
                    let (_, flake) = cracked(bent(at) * flakes as f32, flakes, seed);
                    0.7 * clouds(at, [size; 2], 3, seed ^ 4) + 0.3 * ((flake >> 8) as f32 / 16_777_215.0)
                });
                spread_evenly(order);
                fill(tone, |at| 0.85 + 0.3 * clouds(at, [size * 6; 2], 3, seed ^ 0x7));
                sink(height, order, look, 0.04);
            }
        }
        marks
    }

    /// Takes away what an effect wears off, with an edge that is `soft` of its range wide.
    fn sink(height: &mut [f32], order: &[f32], look: &WearLook, soft: f32) {
        height.par_iter_mut().zip(order).for_each(|(height, order)| {
            *height = -look.depth * ((order + look.amount - 1.0) / soft).clamp(0.0, 1.0);
        });
    }

    /// The effects on top of each other.
    struct Tile {
        color: Vec<[f32; 3]>,
        roughness: Vec<f32>,
        /// Blue of `Shape`.
        solid: Vec<f32>,
        height: Vec<f32>,
        order: [Vec<f32>; 5],
    }

    fn put_together(recipe: &WearRecipe, masks: &[Option<ImportedImage>]) -> Tile {
        // Where nothing is, it has the mean of all, because a texel is seen together with its neighbors.
        let all = recipe.effects.iter().map(|look| look.amount).sum::<f32>().max(1e-6);
        let mean = |of: fn(&WearLook) -> f32| recipe.effects.iter().map(|look| of(look) * look.amount).sum::<f32>() / all;
        let color = [mean(|look| look.color[0]), mean(|look| look.color[1]), mean(|look| look.color[2])];
        let solid = |look: &WearLook| 0.5 * look.opacity.max(look.metallic) + 0.5 * look.metallic;
        let mut tile = Tile {
            color: vec![color; ALL],
            roughness: vec![mean(|look| look.roughness); ALL],
            solid: vec![recipe.effects.iter().map(|look| solid(look) * look.amount).sum::<f32>() / all; ALL],
            height: vec![0.0; ALL],
            order: std::array::from_fn(|_| vec![0.0; ALL]),
        };
        for (look, mask) in recipe.effects.iter().zip(masks) {
            let mut marks = draw(look, recipe.tile);
            if let Some(mask) = mask {
                let texels = mask.pixels.as_chunks::<4>().0;
                let (width, high) = (mask.width as usize, mask.height as usize);
                let shown = |at: usize| f32::from(texels[(at / SIDE * high / SIDE) * width + at % SIDE * width / SIDE][0]) / 255.0;
                marks.order.par_iter_mut().zip(&mut marks.height).enumerate().for_each(|(at, (order, height))| {
                    let shown = shown(at);
                    *order *= shown;
                    *height *= shown;
                });
            }
            let amount = look.amount.clamp(0.0, 1.0);
            let place = match look.place {
                WearPlace::Everywhere | WearPlace::Paint => 0,
                WearPlace::Edges => 1,
                WearPlace::Joints => 2,
                WearPlace::Low => 3,
                WearPlace::High => 4,
            };
            let half = match look.place {
                WearPlace::Everywhere => |order: f32| 0.5 + 0.5 * order,
                WearPlace::Paint => |order: f32| 0.5 * order,
                _ => |order: f32| order,
            };
            let solid = solid(look);
            let rows = tile.color.par_iter_mut().zip(&mut tile.roughness).zip(&mut tile.solid).zip(&mut tile.height).zip(&mut tile.order[place]);
            rows.enumerate().for_each(|(at, ((((color, roughness), opaque), height), order))| {
                // At full wear so much of it shows, and the first of it at once.
                let own = 1.0 - (1.0 - marks.order[at]) / amount.max(1e-3);
                *height += marks.height[at] * if amount > 0.0 { 1.0 } else { 0.0 };
                if own <= 0.0 || marks.order[at] <= 0.0 {
                    return;
                }
                let share = (own * 12.0).min(1.0);
                let mix = |a: f32, b: f32| a + (b - a) * share;
                for (channel, wanted) in color.iter_mut().zip(look.color) {
                    *channel = mix(*channel, wanted * marks.tone[at]);
                }
                *roughness = mix(*roughness, look.roughness);
                *opaque = mix(*opaque, solid);
                *order = order.max(half(own));
            });
        }
        tile
    }

    fn byte(value: f32) -> u8 {
        (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    }

    fn srgb(linear: f32) -> u8 {
        let linear = linear.clamp(0.0, 1.0);
        byte(if linear <= 0.003_130_8 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 })
    }

    /// One of the textures. `masks` has a picture for each effect that names one.
    pub(in crate::assets3d) fn bake(name: String, recipe: &WearRecipe, part: WearPart, masks: &[Option<ImportedImage>]) -> ImportedImage {
        let tile = put_together(recipe, masks);
        let mut pixels = vec![0; ALL * 4];
        let texel = |at: usize| match part {
            WearPart::Look => {
                let [r, g, b] = tile.color[at].map(srgb);
                [r, g, b, byte(tile.roughness[at])]
            }
            WearPart::Order => std::array::from_fn(|channel| byte(tile.order[channel][at])),
            WearPart::Shape => {
                let (x, y) = (at % SIDE, at / SIDE);
                let height = |x: usize, y: usize| tile.height[y % SIDE * SIDE + x % SIDE];
                let step = 2.0 * recipe.tile / SIDE as f32;
                let right = (height(x + 1, y) - height(x + SIDE - 1, y)) / step;
                let down = (height(x, y + 1) - height(x, y + SIDE - 1)) / step;
                // Green is up, as in the normal maps of files.
                let normal = Vec3::new(-right, down, 1.0).normalize();
                [byte(normal.x * 0.5 + 0.5), byte(normal.y * 0.5 + 0.5), byte(tile.solid[at]), byte(tile.order[4][at])]
            }
        };
        pixels.as_chunks_mut::<4>().0.par_iter_mut().enumerate().for_each(|(at, pixel)| *pixel = texel(at));
        ImportedImage { name, width: SIDE as u32, height: SIDE as u32, pixels }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::render3d::nanite::mesh3d::import::ImportedImage;

    const KINDS: [WearKind; 9] = [
        WearKind::Scratches,
        WearKind::Scuffs,
        WearKind::WornEdges,
        WearKind::Creases,
        WearKind::Cracks,
        WearKind::Stains,
        WearKind::Dust,
        WearKind::Rust,
        WearKind::PeelingPaint,
    ];

    fn look(kind: WearKind, amount: f32) -> WearLook {
        let size = match kind {
            WearKind::Scratches | WearKind::Scuffs => 0.001,
            _ => 0.03,
        };
        let color = [0.8, 0.1, 0.05];
        WearLook {
            kind, place: WearPlace::Everywhere, amount, size, length: 0.05, direction: 0.0, spread: 1.0, depth: 0.0003, color, roughness: 0.9,
            metallic: 0.0, opacity: 1.0, seed: 1, mask: AssetPath::default(),
        }
    }

    fn baked(effects: &[WearLook], part: WearPart) -> Vec<[u8; 4]> {
        let recipe = WearRecipe { tile: 0.5, effects: effects.to_vec() };
        bake("wear".into(), &recipe, part, &vec![None; effects.len()]).pixels.as_chunks::<4>().0.to_vec()
    }

    /// The share of the texels in which the first channel shows at some amount of wear.
    fn covered(order: &[[u8; 4]], wear: f32) -> f32 {
        let shows = |texel: &&[u8; 4]| (f32::from(texel[0]) / 255.0) * 2.0 - 1.0 > (1.0 - wear).max(0.004);
        order.iter().filter(shows).count() as f32 / order.len() as f32
    }

    #[test]
    fn wear_recipe_equality_agrees_with_the_cache_key() {
        use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

        let recipe = WearRecipe { tile: 0.5, effects: vec![look(WearKind::Scratches, 0.5)] };
        let mut other = recipe.clone();
        other.effects[0].direction = -0.0;
        let hash = |recipe: &WearRecipe| BuildHasherDefault::<DefaultHasher>::default().hash_one(recipe);
        assert_eq!(recipe, other);
        assert_eq!(hash(&recipe), hash(&other));

        other.effects[0].color[0] = f32::NAN;
        assert_eq!(other, other.clone());
        assert_ne!(recipe, other);
        other = recipe.clone();
        other.effects[0].mask = AssetPath::new("mask.png");
        assert_ne!(recipe, other);
    }

    /// Each effect shows more and more as the wear rises, and never all at once.
    #[test]
    fn scratches_and_the_next_effects_come_bit_by_bit() {
        come_bit_by_bit(&KINDS[..5]);
    }

    #[test]
    fn the_last_effects_come_bit_by_bit() {
        come_bit_by_bit(&KINDS[5..]);
    }

    fn come_bit_by_bit(kinds: &[WearKind]) {
        for &kind in kinds {
            let order = baked(&[look(kind, 0.8)], WearPart::Order);
            let shares = [0.0, 0.3, 0.6, 1.0].map(|wear| covered(&order, wear));
            println!("{kind:?}: {shares:?}");
            assert_eq!(shares[0], 0.0, "{kind:?}");
            assert!(shares[1] < shares[2] && shares[2] < shares[3], "{kind:?}: {shares:?}");
            assert!((0.01..0.9).contains(&shares[3]), "{kind:?}: {shares:?}");
            // Less of it takes less.
            let less = covered(&baked(&[look(kind, 0.3)], WearPart::Order), 1.0);
            assert!(less < shares[3], "{kind:?}: {less} of {shares:?}");
        }
    }

    /// The left side goes on at the right one and the upper at the lower one: a step across the seam is no larger than any other.
    #[test]
    fn every_effect_repeats_without_a_seam() {
        for kind in KINDS {
            let order = baked(&[look(kind, 1.0)], WearPart::Order);
            let at = |x: usize, y: usize| f32::from(order[y % SIDE * SIDE + x % SIDE][0]);
            let across = |x: usize| (0..SIDE).map(|y| (at(x + 1, y) - at(x, y)).abs()).sum::<f32>() / SIDE as f32;
            let down = |y: usize| (0..SIDE).map(|x| (at(x, y + 1) - at(x, y)).abs()).sum::<f32>() / SIDE as f32;
            let most = |step: &dyn Fn(usize) -> f32| (0..SIDE - 1).step_by(7).map(step).fold(0.0, f32::max);
            assert!(across(SIDE - 1) <= most(&across) * 1.5 + 1.0, "{kind:?}: {} against {}", across(SIDE - 1), most(&across));
            assert!(down(SIDE - 1) <= most(&down) * 1.5 + 1.0, "{kind:?}: {} against {}", down(SIDE - 1), most(&down));
        }
    }

    /// Where two effects meet, the later one is on top.
    #[test]
    fn a_later_effect_lies_on_the_ones_before() {
        let red = look(WearKind::Rust, 1.0);
        let green = WearLook { color: [0.05, 0.8, 0.1], seed: 5, ..look(WearKind::Stains, 0.5) };
        let greens = |effects: &[WearLook]| baked(effects, WearPart::Look).iter().filter(|texel| texel[1] > texel[0]).count() as f32 / (SIDE * SIDE) as f32;
        let (above, below) = (greens(&[red.clone(), green.clone()]), greens(&[green, red]));
        assert!((0.4..0.6).contains(&above) && below < 0.02, "{above} on top, {below} beneath");
    }

    #[test]
    fn an_effect_stays_in_its_place_and_its_mask() {
        for (place, channel) in [(WearPlace::Edges, 1), (WearPlace::Joints, 2), (WearPlace::Low, 3)] {
            let order = baked(&[WearLook { place, ..look(WearKind::Rust, 0.5) }], WearPart::Order);
            for other in 0..4 {
                assert_eq!(order.iter().any(|texel| texel[other] > 0), other == channel, "{place:?}, channel {other}");
            }
        }
        let high = WearLook { place: WearPlace::High, ..look(WearKind::Dust, 0.5) };
        assert!(baked(&[high.clone()], WearPart::Order).iter().all(|texel| *texel == [0; 4]));
        assert!(baked(&[high], WearPart::Shape).iter().any(|texel| texel[3] > 0));
        // What shows only where it is painted has the lower half.
        let painted = baked(&[WearLook { place: WearPlace::Paint, ..look(WearKind::Rust, 1.0) }], WearPart::Order);
        assert!(painted.iter().all(|texel| texel[0] <= 128) && painted.iter().any(|texel| texel[0] > 100));

        // White at the left and black at the right.
        let pixels = vec![[255, 255, 255, 255], [0, 0, 0, 255]].concat();
        let mask = ImportedImage { name: String::new(), width: 2, height: 1, pixels };
        let recipe = WearRecipe { tile: 0.5, effects: vec![look(WearKind::Rust, 1.0)] };
        let order = bake(String::new(), &recipe, WearPart::Order, &[Some(mask)]).pixels;
        let shows = |x: usize| (0..SIDE).any(|y| order[(y * SIDE + x) * 4] > 0);
        assert!(shows(SIDE / 4) && !shows(SIDE * 3 / 4));
    }

    #[test]
    fn metal_below_paint_is_told_from_dirt() {
        let solid = |metallic: f32, opacity: f32| {
            let effect = WearLook { metallic, opacity, ..look(WearKind::PeelingPaint, 1.0) };
            baked(&[effect], WearPart::Shape)[0][2]
        };
        assert_eq!((solid(1.0, 1.0), solid(0.0, 1.0), solid(0.0, 0.5)), (255, 128, 64));
    }
}
