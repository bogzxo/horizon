//! The renderer needs only the loose leaves and sticks within a few steps.
//! Every metre square owns one slot modulo 32. The replacement is always
//! outside the longest reach on both sides, including at cell boundaries.
use super::*;
use glam::{IVec2, Mat3};

const SIDE: i32 = 32;
const HALF: i32 = SIDE / 2;
const WIDTH: f32 = 2.5;

#[derive(Default)]
pub(super) struct Patch {
    pub(super) groups: Vec<u32>,
    pieces: Vec<Piece>,
    anchor: Option<(IVec2, u64)>,
}

struct Piece {
    slot: usize,
    place: Placement,
    end: f32,
}

fn slot_of(p: IVec2) -> usize {
    (p.y.rem_euclid(SIDE) * SIDE + p.x.rem_euclid(SIDE)) as usize
}

fn dice(p: IVec2, seed: u32, salt: u32) -> f32 {
    let mut h = (p.x as u32).wrapping_mul(0x9e37_79b1) ^ (p.y as u32).wrapping_mul(0x85eb_ca77) ^ seed ^ salt;
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    (h >> 8) as f32 / 16777216.0
}

fn size(end: f32, distance: f32) -> f32 {
    let t = ((end - distance) / WIDTH).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn scatter(tile: &Tile, bin: IVec2, seed: u32, templates: &[usize]) -> Option<Piece> {
    let rand = |salt| dice(bin, seed, salt);
    let p = bin.as_vec2() + Vec2::splat(0.03) + 0.94 * Vec2::new(rand(713), rand(714));
    let litter = tile.shares(p)?[1];
    if litter < 0.08 || rand(715) >= 1.18 * litter {
        return None;
    }
    let (y, slope) = tile.part.surface_at(p)?;
    if slope.length_squared() > 0.72 {
        return None;
    }
    let mut basis = Mat3::from_rotation_y(rand(716) * std::f32::consts::TAU) * (0.73 + 0.58 * rand(717));
    // The local ground plane of a scan is y=0. Put it just into the
    // same triangle as the plant field and shear it along both slopes.
    for axis in [&mut basis.x_axis, &mut basis.z_axis] {
        axis.y = axis.x * slope.x + axis.z * slope.y;
    }
    let transform = Affine3 { matrix3: basis, translation: Vec3::new(p.x, y - 0.003, p.y) };
    let template = *templates.get((rand(718) * templates.len() as f32) as usize)?;
    let tint = crate::scene3d::streaming::visibility::undergrowth(u32::MAX, litter);
    Some(Piece { slot: slot_of(bin), place: Placement { template, transform, tint }, end: 9.0 + 4.0 * rand(719) })
}

impl Resident {
    pub(super) fn scatter_litter(&mut self, renderer: &mut Extractor3D, eye: Vec3, seed: u32, templates: &[usize]) {
        let center = Vec2::new(eye.x, eye.z).floor().as_ivec2();
        let patch = &mut self.litter;
        let anchor = Some((center, self.integrated));
        if patch.anchor != anchor {
            patch.anchor = anchor;
            let mut stale = [0u32; SIDE as usize];
            for old in patch.pieces.drain(..) {
                stale[old.slot / 32] |= 1 << (old.slot % 32);
            }
            for z in center.y - HALF..center.y + HALF {
                for x in center.x - HALF..center.x + HALF {
                    let key = Node { x: x.div_euclid(CELL as i32), z: z.div_euclid(CELL as i32), level: 0 };
                    let Some(tile) = self.cells.get(&key).and_then(|c| c.tile.as_ref()) else { continue };
                    if let Some(piece) = scatter(tile, IVec2::new(x, z), seed, templates) {
                        stale[piece.slot / 32] &= !(1 << (piece.slot % 32));
                        patch.pieces.push(piece);
                    }
                }
            }
            if !patch.pieces.is_empty() && patch.groups.is_empty() {
                patch.groups.extend((0..SIDE * SIDE / 64).map(|_| renderer.group()));
            }
            for (row, mut holes) in stale.into_iter().enumerate() {
                while holes != 0 {
                    let slot = row * 32 + holes.trailing_zeros() as usize;
                    renderer.write(patch.groups[slot / 64] as usize + slot % 64, GpuInstance::zeroed());
                    holes &= holes - 1;
                }
            }
        }
        for piece in &patch.pieces {
            let at = patch.groups[piece.slot / 64] as usize + piece.slot % 64;
            let distance = eye.distance_squared(piece.place.transform.translation);
            if distance >= piece.end * piece.end {
                if renderer.instances[at].flags != 0 {
                    renderer.write(at, GpuInstance::zeroed());
                }
                continue;
            }
            let scale = size(piece.end, distance.sqrt());
            let mut place = piece.place.clone();
            place.transform.matrix3 *= scale;
            let mut model = renderer.instances[self.templates[place.template]];
            // Contact comes from ambient occlusion. A moving size must
            // not invalidate the static sun pages across a whole stand.
            model.flags |= INSTANCE_VISIBLE | INSTANCE_NO_SHADOW;
            let mut now = instance(model, place);
            let previous = renderer.instances[at];
            if previous.flags & INSTANCE_VISIBLE != 0 && previous.world[0][3] == now.world[0][3] && previous.world[2][3] == now.world[2][3]
            {
                now.prev_world = previous.world;
            }
            renderer.write(at, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn litter_wraps_out_of_sight_on_both_sides_of_zero() {
        for z in -HALF..HALF {
            for x in -HALF..HALF {
                let p = IVec2::new(x, z);
                let end = 9.0 + 4.0 * dice(p, 42, 719);
                assert_eq!(size(end, end), 0.0);
                assert_eq!(size(end, end - WIDTH), 1.0);
                assert!((size(end, end - 0.5 * WIDTH) - 0.5).abs() < 1e-5);
                assert_eq!(slot_of(p), slot_of(p + IVec2::new(SIDE, 0)));
                assert_eq!(slot_of(p), slot_of(p - IVec2::new(0, SIDE)));
                assert_eq!(size(end, HALF as f32 - 1.0), 0.0);
            }
        }
    }
}
