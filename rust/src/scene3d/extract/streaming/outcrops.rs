//! Sink only the rendered face. Collision and height queries always see
//! the original seated mesh, including across an active cell boundary.
use super::{Affine3, Extractor3D, GpuInstance, INSTANCE_NO_SHADOW, INSTANCE_VISIBLE, Loaded, Resident, Vec3};

pub(super) struct Outcrop {
    index: usize,
    seat: Vec3,
    inward: Vec3,
}

impl Outcrop {
    pub(super) fn new(index: usize, placement: Affine3) -> Self {
        // Local +Z points out of the hillside. The axis includes the scale
        // of the scan, so broad faces travel farther than loose stones.
        Self { index, seat: placement.translation, inward: -placement.matrix3.z_axis * 0.25 }
    }

    fn draw(&self, mut instance: GpuInstance, view: &RangeView) -> GpuInstance {
        let d2 = view.eye.distance_squared(self.seat);
        if d2 >= view.limit * view.limit {
            instance.flags &= !(INSTANCE_VISIBLE | INSTANCE_NO_SHADOW);
            return instance;
        }
        // Keep the face moving very slowly as it leaves its seat. The last
        // stretch, once it is below the surface, can be much faster.
        let t = (3.0 * d2.sqrt() / view.limit - 2.0).clamp(0.0, 1.0);
        let center = self.seat + self.inward * (t * t * (0.35 + 0.65 * t));
        let previous = instance.world;
        for i in 0..3 {
            instance.world[i][3] = center[i];
        }
        instance.prev_world = if instance.flags & INSTANCE_VISIBLE != 0 { previous } else { instance.world };
        instance.flags |= INSTANCE_VISIBLE;
        instance
    }
}

pub(super) struct RangeView {
    eye: Vec3,
    limit: f32,
    moved: bool,
}

fn reach(foliage: f32) -> f32 {
    if foliage > 1.5 { 648.0 } else if foliage >= 0.8 { 600.0 } else if foliage >= 0.5 { 528.0 } else { 456.0 }
}

impl Loaded {
    fn expose(&self, renderer: &mut Extractor3D, view: &RangeView) {
        for rock in &self.outcrops {
            let at = self.slot(rock.index);
            let old = renderer.instances[at];
            let next = rock.draw(old, view);
            if old != next {
                renderer.write(at, next);
            }
        }
    }
}

impl Resident {
    pub(super) fn expose(&mut self, renderer: &mut Extractor3D, eye: Vec3, foliage: f32, changed: bool) {
        let limit = reach(foliage);
        let moved = self.rock_view.as_ref().is_none_or(|v| v.eye != eye || v.limit != limit);
        // On the first still frame, clear motion from the last camera step.
        // Cell swaps also restore visibility bits, even at a stationary eye.
        if !changed && !moved && !self.rock_view.as_ref().is_some_and(|v| v.moved) {
            return;
        }
        let view = RangeView { eye, limit, moved };
        for entry in self.cells.values().chain(self.fading.iter().flat_map(|fade| &fade.outgoing)) {
            entry.expose(renderer, &view);
        }
        self.rock_view = Some(view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytemuck::Zeroable;

    #[test]
    fn wall_approach_keeps_the_frame_and_sinks_along_the_normal() {
        let mut placement = Affine3::IDENTITY;
        placement.translation = Vec3::new(1000., 525., 310.);
        placement.matrix3 = glam::Mat3::from_rotation_x(-0.46) * 36.0;
        let rock = Outcrop::new(0, placement);
        let mut instance = GpuInstance::zeroed();
        instance.user = super::super::OUTCROP;
        instance.material_base = 19;
        let mut last = 9.0;
        let normal = placement.matrix3.z_axis.normalize();
        for step in 0..=300 {
            let d = 700.0 - 620.0 * step as f32 / 300.0;
            let view = RangeView { eye: rock.seat + d * Vec3::Y, limit: reach(1.0), moved: true };
            let next = rock.draw(instance, &view);
            assert_eq!(next.flags & INSTANCE_VISIBLE != 0, d < 600.0);
            assert_eq!((next.user, next.material_base), (instance.user, instance.material_base));
            if d < 600.0 {
                let position = Vec3::from_array(next.world.map(|row| row[3]));
                let shift = rock.seat - position;
                let depth = normal.dot(shift);
                assert!(shift.cross(normal).length() < 0.0001);
                assert!(depth <= last + 0.0001 && last - depth < 0.26);
                if d < 400.0 {
                    assert_eq!(position, rock.seat);
                }
                if instance.flags & INSTANCE_VISIBLE != 0 {
                    assert_eq!(next.prev_world, instance.world);
                }
                last = depth;
            }
            instance = next;
        }
        for preset in [0.2, 0.5, 1.0, 2.0] {
            let view = RangeView { eye: rock.seat + Vec3::X * 700., limit: reach(preset), moved: false };
            assert_eq!(rock.draw(instance, &view).flags & INSTANCE_VISIBLE, 0);
        }
    }
}
