//! Water levels, bank distances and bed profiles come from the same sections as the surface mesh.
use super::{CELL, Node, drainage, ground::Land, plants::noise};
#[cfg(test)]
#[path = "water_tests.rs"]
mod tests;
use crate::{nature::Stretch, render3d::water::Water};
use glam::{Vec2, Vec3, Vec3Swizzles};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Copy)]
pub(super) struct Bank {
    pub distance: f32,
    pub level: f32,
    pub depth: f32,
}

impl Bank {
    pub fn carve(self, relief: f32) -> f32 {
        let d = self.distance;
        if d >= 58.0 {
            return relief;
        }
        if d <= 0.0 {
            return self.level - (-d * 0.42).min(self.depth);
        }
        // Gravel shelves lift the terrain just above the sheet. Blend the outer valley
        // back to its original profile with zero derivative at both ends.
        let t = ((d - 9.0) / 49.0).clamp(0.0, 1.0);
        let bank = self.level + d.min(9.0) * 0.23;
        bank + (relief - bank) * t * t * (3.0 - 2.0 * t)
    }
}

#[derive(Default)]
pub(super) struct Network {
    water: Vec<Arc<Water>>,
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
    let points = split(&path[..=end.max(1)]);
    let n = points.len();
    let mut levels = vec![basin.level; n];
    // Keep the inlet level under the lake and limit falls to a fraction of the segment length.
    for i in (0..n - 1).rev() {
        let p = points[i];
        let ds = p.distance(points[i + 1]);
        if p.distance(basin.center) > basin.radius {
            let target = land.height(p) - 1.4;
            levels[i] = target.clamp(levels[i + 1] + 0.0008 * ds, levels[i + 1] + 0.18 * ds);
        }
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
        let width = 13.0 + 17.0 * noise(p, 322.0, seed ^ 93) + 9.0 * (i as f32 / n as f32);
        let own = ((p.distance(basin.center) / basin.radius - 0.51) * 5.0).clamp(0.0, 1.0);
        cuts.push(Stretch {
            middle: Vec3::new(p.x, levels[i], p.y),
            half: width + 7.0,
            along: reach.normalize_or_zero(),
            speed: own * (1.2 + (-slope * 25.0).min(4.0)),
            slope,
            gone,
            own,
            fallen: (-slope - 0.07).max(0.0) * 1.5,
            turbulence: 0.9,
        });
        min = min.min(p - Vec2::splat(width + 7.0));
        max = max.max(p + Vec2::splat(width + 7.0));
    }
    let c = (min + max) * 0.5;
    Water {
        position: Vec3::new(c.x, levels[0], c.y),
        size: Vec3::new(max.x - min.x, levels[0] - basin.level + 5.0, max.y - min.y),
        color: Vec3::new(0.019, 0.097, 0.083),
        foam: 0.56,
        clear: 3.3,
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
                color: Vec3::new(0.016, 0.081, 0.095),
                foam: 0.27,
                clear: 5.0,
                ..Water::default()
            });
            for path in &basin.rivers {
                out.add(river(land, &basin, path, seed));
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

    fn add(&mut self, water: Water) {
        let id = self.water.len();
        let mut record = |a: Vec2, b: Vec2, r: f32, i: usize| {
            let margin = Vec2::splat(r + 60.0);
            let lo = ((a.min(b) - margin) / CELL).floor().as_ivec2();
            let hi = ((a.max(b) + margin) / CELL).floor().as_ivec2();
            for z in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    self.nearby.entry((x, z)).or_default().push((id, i));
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

    pub fn cells(&self, key: Node) -> Vec<Arc<Water>> {
        let mut found = Vec::new();
        for z in key.z..key.z + (1 << key.level) {
            for x in key.x..key.x + (1 << key.level) {
                if let Some(entries) = self.nearby.get(&(x, z)) {
                    for &(id, _) in entries {
                        if !found.contains(&id) {
                            found.push(id);
                        }
                    }
                }
            }
        }
        found.sort_unstable();
        found.into_iter().map(|i| self.water[i].clone()).collect()
    }

    pub fn bank(&self, p: Vec2, seed: u32) -> Bank {
        let key = (p / CELL).floor().as_ivec2();
        let mut best = Bank { distance: f32::INFINITY, level: 0.0, depth: 0.0 };
        let Some(entries) = self.nearby.get(&(key.x, key.y)) else {
            return best;
        };
        let rough = noise(p, 35.0, seed ^ 789) - 0.5;
        for &(id, i) in entries {
            let water = &self.water[id];
            let here = if let Some(cuts) = &water.river {
                let a = cuts[i];
                let b = cuts[i + 1];
                let delta = b.middle.xz() - a.middle.xz();
                let t = ((p - a.middle.xz()).dot(delta) / delta.length_squared().max(0.0001)).clamp(0.0, 1.0);
                let middle = a.middle.lerp(b.middle, t);
                let width = a.half + (b.half - a.half) * t - 7.0 + rough * 3.0;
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
                }
            } else {
                let r = water.size.x * 0.5;
                let edge = r * (0.57 + 0.30 * noise(p, r * 0.6, seed ^ 511) + 0.088 * noise(p, 92.0, seed ^ 333)) + rough * 4.0;
                Bank { distance: p.distance(water.position.xz()) - edge, level: water.position.y, depth: 15.0 }
            };
            if here.distance < best.distance {
                best = here;
            }
        }
        best
    }
}
