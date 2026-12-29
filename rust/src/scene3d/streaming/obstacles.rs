//! Published plant records. Solid shapes live in small groups so moving through
//! the forest does not rebuild a compound of all the trees around the camera.
use super::edits::{Layer, PlantId};
use super::{CrownProfile, Node, Placement};
use crate::physics3d::{ShapeData, ShapeKey, ShapePiece, SharedData};
use glam::{Affine3, Vec2, Vec3, Vec3Swizzles};
use std::collections::BTreeMap;

/// World bounds for selection, and an index in the landscape's model names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plant {
    pub id: PlantId,
    pub template: usize,
    pub transform: Affine3,
    pub min: Vec3,
    pub max: Vec3,
}

#[derive(Debug, Default)]
pub(super) struct Plants {
    pub items: Vec<Plant>,
    solids: Vec<Solid>,
    pub batches: Vec<Batch>,
}

#[derive(Debug)]
pub(crate) struct Batch {
    pub key: ShapeKey,
    pub shape: SharedData,
    pub center: Vec3,
    pub count: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Solid {
    center: Vec3,
    radius: f32,
    /// Half the straight trunk height, or zero for a boulder.
    half: f32,
}

impl Solid {
    pub fn trunk(p: Vec3, scale: f32, crown: &CrownProfile) -> Self {
        let radius = (crown.radius * 0.105).clamp(0.14, 0.66) * scale;
        let half = crown.height * 0.37 * scale;
        Self { center: p + Vec3::Y * half, radius, half }
    }

    pub fn cast(self, from: Vec3, dir: Vec3, reach: f32) -> Option<(f32, Vec3)> {
        let origin = from - self.center;
        let (p, d) = if self.half == 0.0 { (origin, dir) } else { (origin.with_y(0.0), dir.with_y(0.0)) };
        let a = d.length_squared();
        let b = p.dot(d);
        let c = p.length_squared() - self.radius * self.radius;
        let mut enter = 0.0f32;
        let mut exit = reach;
        if a > 0.0 {
            let disc = b * b - a * c;
            if disc < 0.0 {
                return None;
            }
            let root = disc.sqrt();
            enter = enter.max((-b - root) / a);
            exit = exit.min((-b + root) / a);
        } else if c > 0.0 {
            return None;
        }
        let mut normal = (p + d * enter).try_normalize().unwrap_or(-dir);
        if self.half > 0.0 {
            if dir.y == 0.0 {
                if origin.y.abs() > self.half {
                    return None;
                }
            } else {
                let a = (-self.half - origin.y) / dir.y;
                let b = (self.half - origin.y) / dir.y;
                if a.min(b) > enter {
                    enter = a.min(b);
                    normal = Vec3::Y * -dir.y.signum();
                }
                exit = exit.min(a.max(b));
            }
        }
        (enter <= exit).then_some((enter, if enter == 0.0 { -dir } else { normal }))
    }
}

pub(super) fn box_hit(min: Vec3, max: Vec3, from: Vec3, dir: Vec3, limit: f32) -> Option<f32> {
    let mut low = 0f32;
    let mut high = limit;
    for i in 0..3 {
        if dir[i] == 0.0 {
            if from[i] < min[i] || from[i] > max[i] {
                return None;
            }
        } else {
            let a = (min[i] - from[i]) / dir[i];
            let b = (max[i] - from[i]) / dir[i];
            low = low.max(a.min(b));
            high = high.min(a.max(b));
        }
    }
    (low <= high).then_some(low)
}

impl Plants {
    fn record(&mut self, id: PlantId, plant: &Placement, radius: f32, height: f32) {
        let p = plant.transform.translation;
        let across = Vec3::new(radius, 0.0, radius);
        self.items.push(Plant {
            id,
            template: plant.template,
            transform: plant.transform,
            min: p - across,
            max: p + across + height * Vec3::Y,
        });
    }

    pub fn tree(&mut self, id: PlantId, plant: &Placement, crown: &CrownProfile) {
        let size = plant.transform.matrix3.y_axis.length();
        self.record(id, plant, crown.radius * size, crown.height * size);
        self.solids.push(Solid::trunk(plant.transform.translation, size, crown));
    }

    pub fn other(&mut self, id: PlantId, plant: &Placement, height: f32) {
        self.record(id, plant, height * 0.45, height);
    }

    pub fn cover(&mut self, id: PlantId, plant: &Placement) {
        let size = plant.transform.matrix3.y_axis.length();
        if id.layer == Layer::Rock {
            self.record(id, plant, size * 0.52, size * 0.85);
            if size >= 1.0 {
                self.solids.push(Solid {
                    center: plant.transform.translation + Vec3::Y * (0.27 * size),
                    radius: 0.43 * size,
                    half: 0.0,
                });
            }
        } else {
            self.other(id, plant, size * 0.65);
        }
    }

    pub fn finish(&mut self, node: Node) {
        let mut bins = BTreeMap::<[i32; 2], Vec<Solid>>::new();
        for &s in &self.solids {
            let bin = ((s.center.xz() - node.min()) / 8.0).floor().as_ivec2().to_array();
            bins.entry(bin).or_default().push(s);
        }
        for ([x, z], bin) in bins {
            let p = node.min() + Vec2::new(x as f32 + 0.5, z as f32 + 0.5) * 8.0;
            let center = Vec3::new(p.x, 0.0, p.y);
            for chunk in bin.chunks(16) {
                let mut hash = blake3::Hasher::new();
                hash.update(b"landscape obstacles");
                hash.update(bytemuck::cast_slice(&center.to_array()));
                let pieces = chunk
                    .iter()
                    .map(|s| {
                        let radius = s.radius;
                        let center = s.center - center;
                        hash.update(bytemuck::cast_slice(&[center.x, center.y, center.z, radius, s.half]));
                        if s.half > 0.0 {
                            ShapePiece::Cylinder { center, radius, half_height: s.half }
                        } else {
                            ShapePiece::Ball { center, radius }
                        }
                    })
                    .collect();
                let key = ShapeKey(hash.finalize().into());
                let shape = SharedData::new(ShapeData::Pieces(pieces));
                shape.work_out(&[(Vec3::ONE, false)]);
                self.batches.push(Batch { key, shape, center, count: chunk.len() });
            }
        }
    }

    pub fn ray(&self, from: Vec3, dir: Vec3, limit: f32) -> Option<(f32, Vec3)> {
        self.solids.iter().filter_map(|s| s.cast(from, dir, limit)).min_by(|a, b| a.0.total_cmp(&b.0))
    }
}
