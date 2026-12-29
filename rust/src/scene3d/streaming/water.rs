//! Water levels, bank distances and bed profiles come from the same sections as the surface mesh.
use super::{CELL, Node, drainage, ground::Land, plants::noise};
#[cfg(test)]
#[path = "water_tests.rs"]
mod tests;
use crate::{nature::{Stretch, share_out}, render3d::water::{RIVER_ACROSS, SHORE_SIDE, Water}};
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::{collections::HashMap, sync::Arc};

// Deep reflectance in linear RGB. Use the same water at both sides of a confluence.
// The renderer attenuates the light on its path down to the bed and back.
const FRESH: Vec3 = Vec3::new(0.0052, 0.0105, 0.0084);
const CLARITY: f32 = 1.25;
const MARGIN: f32 = 11.0;
const MAX_HALF: f32 = MARGIN + 41.0;
pub(super) const VALLEY: f32 = 96.0;

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy)]
pub(super) struct Bank {
    pub distance: f32,
    pub level: f32,
    pub depth: f32,
    // 0 at a cut bank, 1 across a point bar.
    deposit: f32,
    // Displacement of the waterline from the broad outline of the valley.
    ripple: f32,
}

impl Bank {
    // A smooth union widens the mouth by at most four metres. Both meshes
    // extend farther than that beyond the waterline. Never join two levels
    // unless they already coincide.
    fn inlet(self, lake: Self) -> Self {
        let nearest = if self.distance < lake.distance { self } else { lake };
        if self.level != lake.level || (self.distance - lake.distance).abs() >= 16.0 {
            return nearest;
        }
        let extent = 16.0 * smooth((VALLEY - self.distance.max(lake.distance)) / 16.0);
        if extent <= 0.0 {
            return nearest;
        }
        let t = (0.5 + 0.5 * (self.distance - lake.distance) / extent).clamp(0.0, 1.0);
        let blend = |a: f32, b: f32| a + t * (b - a);
        Self {
            distance: blend(self.distance, lake.distance) - extent * t * (1.0 - t),
            level: self.level,
            depth: blend(self.depth, lake.depth),
            deposit: blend(self.deposit, lake.deposit),
            ripple: blend(self.ripple, lake.ripple),
        }
    }

    // The dry shoulder can fall below the river again where it rejoins
    // another valley. Stop the wet band before that transition.
    pub fn bank_height(self, height: f32) -> f32 {
        let above = (height - self.level).clamp(-16.0, 8.0);
        above + (8.0 - above) * smooth((self.distance - 9.0) / 9.0)
    }

    pub fn carve(self, relief: f32) -> f32 {
        let d = self.distance;
        if d >= VALLEY {
            return relief;
        }
        if d <= 0.0 {
            return self.level - (-d * (0.56 - 0.37 * self.deposit)).min(self.depth);
        }
        // Keep bars and wrack near the shore. Letting the same ripples
        // displace a steep valley side magnifies a metre into a deep groove.
        let d = d + self.ripple * smooth(d / 24.0) * smooth((VALLEY - d) / 24.0);
        let shelf = 6.0 + 16.0 * self.deposit;
        let rise = (0.29 - 0.22 * self.deposit) * shelf * (1.0 - (-d / shelf).exp());
        let shoulder = self.level + rise + 2.0 * smooth((d - shelf) / 23.0);
        // The shoulder returns to the original relief over the whole valley.
        // Its reach must not oscillate with the curvature of each section.
        let restored = shoulder + (relief - shoulder) * smooth((d - 3.0) / (VALLEY - 3.0));
        // A low neighbouring valley can dip back under the extended
        // strip. Finish the dry shelf before descending into that valley.
        let lip = self.level + rise + 0.55 * smooth(d / 5.0);
        restored + (lip - restored).max(0.0) * (1.0 - smooth((d - 36.0) / 28.0))
    }
}

#[derive(Default)]
pub(super) struct Network {
    water: Vec<Arc<Water>>,
    // Surface ownership excludes the wider slope sampling margin. Each bit
    // identifies a basin or tributary, shared by every cell it crosses.
    surfaces: HashMap<(i32, i32), u64>,
    // Each cell stores only the sections within reach of its banks.
    nearby: HashMap<(i32, i32), Vec<(usize, usize)>>,
}

fn split(path: &[Vec2]) -> Vec<Vec2> {
    let mut points = vec![path[0]];
    for pair in path.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        let mut t = vec![1.0];
        for (x, y) in [(a.x, b.x), (a.y, b.y)] {
            let low = (x.min(y) / CELL).floor() as i32;
            let high = (x.max(y) / CELL).ceil() as i32;
            for i in low + 1..high {
                t.push((i as f32 * CELL - x) / (y - x));
            }
        }
        t.sort_unstable_by(f32::total_cmp);
        for u in t {
            let p = a.lerp(b, u);
            if points.last().unwrap().distance_squared(p) > 0.0001 {
                points.push(p);
            }
        }
    }
    points
}

fn river(land: &Land, basin: &drainage::Basin, path: &[Vec2], seed: u32) -> Water {
    let end = path.iter().position(|p| p.distance(basin.center) < basin.radius * 0.47).unwrap_or(path.len() - 1);
    // Round centreline corners before splitting them at cell edges. A
    // reversal within one channel width folds the upstream strip back
    // across the lower one and leaves a vertical step in the carved bed.
    let mut bends = path[..=end.max(1)].to_vec();
    for _ in 0..6 {
        let old = bends.clone();
        for (i, p) in old.windows(3).enumerate() {
            let a = p[1] - p[0];
            let b = p[2] - p[1];
            let turn = (a.normalize_or_zero() - b.normalize_or_zero()).length();
            let extent = (a.length() + b.length()) * 0.5;
            let excess = (turn - extent / (2.0 * MAX_HALF)).max(0.0);
            bends[i + 1] = p[1].lerp((p[0] + p[2]) * 0.5, 0.55 * (excess / turn.max(0.001)));
        }
    }
    let points = split(&bends);
    let n = points.len();
    let mut levels = vec![basin.level; n];
    // A bend can leave the disc again. Stay level from the first overlap
    // of either bank, including the full segment that crosses the rim.
    let rim = points.iter().position(|p| p.distance(basin.center) <= basin.radius + MAX_HALF).unwrap_or(n);
    for i in (0..rim.saturating_sub(1)).rev() {
        let p = points[i];
        let ds = p.distance(points[i + 1]);
        let target = land.watershed(p) - 1.4;
        levels[i] = target.clamp(levels[i + 1] + 0.0008 * ds, levels[i + 1] + 0.18 * ds);
    }
    let mut gone = 0.0;
    let mut cuts = Vec::with_capacity(n);
    let mut min = Vec2::splat(f32::INFINITY);
    let mut max = -min;
    for (i, &p) in points.iter().enumerate() {
        let a = i.saturating_sub(1);
        let b = (i + 1).min(n - 1);
        gone += p.distance(points[a]);
        let reach = points[b] - points[a];
        let slope = (levels[b] - levels[a]) / reach.length().max(0.01);
        let reach_width = noise(p, 271.0, seed ^ 93);
        let shallow = noise(p, 87.0, seed ^ 101);
        let width = 7.5 + 18.0 * reach_width + 9.0 * shallow + 6.5 * (i as f32 / n as f32);
        // End the blend before the lake disc begins. When depth ties select either
        // surface the light, waves and foam at the join must already agree.
        let own = smooth((p.distance(basin.center) - basin.radius - width) / 115.0);
        let narrow = smooth((22.0 - width) / 10.0);
        let steep = smooth((-slope - 0.045) / 0.13);
        let rapid = steep * (0.26 + 0.74 * narrow.max(smooth((shallow - 0.48) * 3.6)));
        cuts.push(Stretch {
            middle: Vec3::new(p.x, levels[i], p.y),
            half: width + MARGIN,
            along: reach.normalize_or_zero(),
            speed: own * (0.58 + 0.76 * narrow + 0.34 * steep + 2.6 * rapid),
            slope,
            gone,
            own,
            fallen: own * rapid * 0.35,
            turbulence: 0.78,
            wet: width / (width + MARGIN),
            ..Default::default()
        });
        min = min.min(p - Vec2::splat(width + MARGIN));
        max = max.max(p + Vec2::splat(width + MARGIN));
    }
    share_out(&mut cuts);
    let c = (min + max) * 0.5;
    Water {
        position: Vec3::new(c.x, levels[0], c.y),
        size: Vec3::new(max.x - min.x, levels[0] - basin.level + 5.0, max.y - min.y),
        color: FRESH,
        foam: 0.28,
        clear: CLARITY,
        river: Some(cuts.into()),
        ..Water::default()
    }
}

impl Network {
    pub fn new(land: &Land, side: i32, seed: u32) -> Self {
        let mut out = Self::default();
        for basin in drainage::route(land, side, seed) {
            let c = basin.center;
            out.add(Water {
                position: Vec3::new(c.x, basin.level, c.y),
                size: Vec3::new(2.0 * basin.radius, 18.0, 2.0 * basin.radius),
                is_disc: true,
                color: FRESH,
                foam: 0.045,
                clear: CLARITY,
                ..Water::default()
            });
            for path in &basin.rivers {
                out.add(river(land, &basin, path, seed));
            }
        }
        // Sample after all tributaries are present so the mouth has the
        // same smooth union here, in the carved bed and in water queries.
        for id in 0..out.water.len() {
            let lake = &out.water[id];
            if lake.is_disc {
                let shore = out.shore(lake, seed);
                Arc::make_mut(&mut out.water[id]).shore = Some(shore);
            }
        }
        if let Some(path) = std::env::var_os("HORIZON_STREAM_WATER")
            && let Ok(file) = std::fs::File::create(path)
        {
            use std::io::Write;
            let mut log = std::io::BufWriter::new(file);
            let _ = writeln!(log, "body,kind,x,y,z,half,metres");
            for (i, body) in out.water.iter().enumerate() {
                if let Some(cuts) = &body.river {
                    for cut in cuts.iter() {
                        let [x, y, z] = cut.middle.to_array();
                        let _ = writeln!(log, "{i},river,{x},{y},{z},{},{}", cut.half, cut.gone);
                    }
                } else {
                    let [x, y, z] = body.position.to_array();
                    let _ = writeln!(log, "{i},lake,{x},{y},{z},{},0", body.size.x * 0.5);
                }
            }
        }
        out
    }

    fn shore(&self, lake: &Water, seed: u32) -> Arc<[u32]> {
        let radius = lake.size.x * 0.5;
        let step = lake.size.x / (SHORE_SIDE - 1) as f32;
        let mut field = Vec::with_capacity(SHORE_SIDE * SHORE_SIDE / 4);
        for z in 0..SHORE_SIDE {
            for x in (0..SHORE_SIDE).step_by(4) {
                let bytes = std::array::from_fn(|i| {
                    let local = Vec2::new((x + i) as f32, z as f32) * step - Vec2::splat(radius);
                    let bank = self.bank(lake.position.xz() + local, seed);
                    if bank.level != lake.position.y {
                        return 255;
                    }
                    (128.0 + (4.0 * bank.distance).round()) as u8
                });
                field.push(u32::from_le_bytes(bytes));
            }
        }
        field.into()
    }

    fn add(&mut self, water: Water) {
        let id = self.water.len();
        let bit = 1u64.checked_shl(id as u32).expect("drainage exceeded the surface budget");
        let mut record = |a: Vec2, b: Vec2, r: f32, i: usize| {
            let margin = Vec2::splat(r + VALLEY + 2.0);
            let lo = ((a.min(b) - margin) / CELL).floor().as_ivec2();
            let hi = ((a.max(b) + margin) / CELL).floor().as_ivec2();
            for z in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    self.nearby.entry((x, z)).or_default().push((id, i));
                    let min = Vec2::new(x as f32, z as f32) * CELL;
                    let max = min + Vec2::splat(CELL);
                    // A section ends on the cell boundary. Its expanded
                    // bounds also include the strip across that boundary.
                    let gap = (min - a.max(b)).max(a.min(b) - max).max(Vec2::ZERO);
                    if gap.length_squared() <= r * r {
                        *self.surfaces.entry((x, z)).or_default() |= bit;
                    }
                }
            }
        };
        if let Some(cuts) = &water.river {
            for (i, c) in cuts.windows(2).enumerate() {
                record(c[0].middle.xz(), c[1].middle.xz(), c[0].half.max(c[1].half), i);
            }
        } else {
            record(water.position.xz(), water.position.xz(), water.size.x * 0.5, 0);
        }
        self.water.push(Arc::new(water));
    }

    pub fn mask(&self, key: Node) -> u64 {
        let mut bits = 0;
        for z in key.z..key.z + (1 << key.level) {
            for x in key.x..key.x + (1 << key.level) {
                bits |= self.surfaces.get(&(x, z)).copied().unwrap_or_default();
            }
        }
        bits
    }

    pub fn cells(&self, key: Node) -> Vec<Arc<Water>> {
        let mut bits = self.mask(key);
        let mut found = Vec::with_capacity(bits.count_ones() as usize);
        while bits != 0 {
            found.push(self.water[bits.trailing_zeros() as usize].clone());
            bits &= bits - 1;
        }
        found
    }

    pub fn bank(&self, p: Vec2, seed: u32) -> Bank {
        let key = (p / CELL).floor().as_ivec2();
        let mut best = Bank { distance: f32::INFINITY, level: 0.0, depth: 0.0, deposit: 0.0, ripple: 0.0 };
        let mut lake = best;
        let mut surface = f32::NEG_INFINITY;
        let Some(entries) = self.nearby.get(&(key.x, key.y)) else {
            return best;
        };
        let rough = noise(p, 35.0, seed ^ 789) - 0.5;
        let bars = noise(p, 129.0, seed ^ 315);
        let wrack = noise(p, 16.0, seed ^ 106) - 0.5;
        for &(id, i) in entries {
            let water = &self.water[id];
            let here = if let Some(cuts) = &water.river {
                let (a, b) = (&cuts[i], &cuts[i + 1]);
                let delta = b.middle.xz() - a.middle.xz();
                let t = ((p - a.middle.xz()).dot(delta) / delta.length_squared().max(0.0001)).clamp(0.0, 1.0);
                let middle = a.middle.lerp(b.middle, t);
                let lateral = p - middle.xz();
                if lateral.length_squared() <= MAX_HALF * MAX_HALF
                    && let Some(y) = strip_height(a, b, p)
                {
                    // On a tight inside bend several pieces may overlap.
                    // From above, the depth pass retains the highest one.
                    surface = surface.max(y);
                }
                let curvature = |j: usize| {
                    let prev = &cuts[j.saturating_sub(1)];
                    let next = &cuts[(j + 1).min(cuts.len() - 1)];
                    prev.along.perp_dot(next.along) / (next.gone - prev.gone).max(4.0)
                };
                let turn = curvature(i) * (1.0 - t) + curvature(i + 1) * t;
                let across = a.along.lerp(b.along, t).perp_dot(lateral).clamp(-24.0, 24.0);
                let inside = (turn * across * 4.0).clamp(-1.0, 1.0);
                let deposit = (0.11 + 0.79 * bars + 0.43 * inside + 0.18 * rough).clamp(0.0, 1.0);
                let channel = a.half + (b.half - a.half) * t - MARGIN;
                let width = (channel + rough * 5.8 + wrack * 1.8 - 4.5 * smooth((deposit - 0.52) / 0.45)).max(5.0);
                let end = (cuts.last().unwrap().gone - cuts[0].gone).min(60.0);
                let inlet = (end - a.gone - (b.gone - a.gone) * t).max(0.0) / end.max(0.01);
                let head = (cuts[0].middle.xz() - p).dot(cuts[0].along) + 4.0;
                Bank {
                    distance: (p.distance(middle.xz()) - width * (1.0 - inlet * 0.85)).max(if i == 0 || inlet > 0.0 {
                        head
                    } else {
                        f32::NEG_INFINITY
                    }),
                    level: middle.y,
                    depth: 4.0,
                    deposit,
                    ripple: width - channel,
                }
            } else {
                let r = water.size.x * 0.5;
                let outline = r * (0.53 + 0.32 * noise(p, r * 0.6, seed ^ 511) + 0.12 * noise(p, 92.0, seed ^ 333));
                let edge = (outline + rough * 8.0 + wrack * 2.0).min(r - 6.0);
                let distance = p.distance(water.position.xz()) - edge;
                if distance < lake.distance {
                    lake = Bank { distance, level: water.position.y, depth: 15.0, deposit: bars, ripple: edge - outline };
                }
                continue;
            };
            if here.distance < best.distance {
                best = here;
            }
        }
        if surface.is_finite() {
            best.level = surface;
        }
        best.inlet(lake)
    }
}

// Match the two triangles of each square in vs_river. Projecting onto
// the centre line instead can put the surface a metre above a dry bend.
fn strip_height(a: &Stretch, b: &Stretch, p: Vec2) -> Option<f32> {
    let across = RIVER_ACROSS as f32;
    let edge = |cut: &Stretch| {
        let side = cut.along.perp() * cut.half;
        (cut.middle.xz() - side, side * (2.0 / across))
    };
    let (start, u) = edge(a);
    let (end, v) = edge(b);
    let triangle = |origin: Vec2, bank: Vec2, next: Vec2| {
        let q = p - origin;
        let along = next - origin;
        let area = bank.perp_dot(along);
        if area.abs() < 1.0e-6 {
            return None;
        }
        let t = bank.perp_dot(q) / area;
        let x = q.perp_dot(along) / area;
        (t >= -0.0001 && x >= -0.0001 && t + x <= 1.0001).then_some(t.clamp(0.0, 1.0))
    };
    for i in 0..RIVER_ACROSS {
        let left = start + u * i as f32;
        let right = end + v * (i + 1) as f32;
        if let Some(t) = triangle(left, u, end + v * i as f32) {
            return Some(a.middle.y + (b.middle.y - a.middle.y) * t);
        }
        if let Some(t) = triangle(right, -v, start + u * (i + 1) as f32) {
            return Some(b.middle.y + (a.middle.y - b.middle.y) * t);
        }
    }
    None
}
