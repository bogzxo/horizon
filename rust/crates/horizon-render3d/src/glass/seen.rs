//! Whether a view has any glass in it, so that the passes for glass are left out where nobody would see what they make.
//!
//! The answer comes from the instances of this frame and not from what the card drew some frames ago. A pane that comes
//! into view is there in its first picture.

use std::ops::Range;

use glam::{Vec3, Vec4};
use horizon_nanite::gpu::*;

use crate::api::{RenderWorld3D, View3D};
use crate::view;

/// As long as nobody [told](Self::follow) it of a world, there may be glass everywhere.
#[derive(Default)]
pub struct Seen {
    /// The sphere round each mesh, by its number, and how many materials it takes.
    meshes: Vec<Option<(Vec3, f32, u32)>>,
    /// A bit for each instance, set for those that are glass and visible.
    glass: Vec<u64>,
    is_told: bool,
}

impl Seen {
    /// Takes in what is new in a world: its meshes, and the instances of `moved` or all of them. `room` is how many of
    /// them are drawn at all.
    pub fn follow(&mut self, world: &RenderWorld3D, room: u32, moved: Option<&[Range<u32>]>) {
        for (handle, mesh) in &world.meshes {
            let at = handle.0 as usize;
            if self.meshes.len() <= at {
                self.meshes.resize(at + 1, None);
            }
            let mesh = horizon_nanite::gpu_mesh(mesh.header(), 0, 0);
            self.meshes[at] = Some((mesh.bounds_center.into(), mesh.bounds_radius, mesh.material_slots));
        }
        self.is_told = true;
        let room = world.instances.len().min(room as usize);
        self.glass.resize(room.div_ceil(64), 0);
        if let Some(last) = self.glass.last_mut().filter(|_| room % 64 != 0) {
            // Those that are gone, whose bits share a word with some that are left.
            *last &= (1 << (room % 64)) - 1;
        }
        let whole = 0..room as u32;
        for range in moved.unwrap_or(std::slice::from_ref(&whole)) {
            for at in range.start as usize..(range.end as usize).min(room) {
                const SHOWN: u32 = INSTANCE_GLASS | INSTANCE_VISIBLE;
                let bit = u64::from(world.instances[at].flags & SHOWN == SHOWN) << (at % 64);
                let word = &mut self.glass[at / 64];
                *word = *word & !(1 << (at % 64)) | bit;
            }
        }
    }

    /// Whether a view of `size` may show glass. What isn't known for sure counts as seen.
    pub fn is_in(&self, world: &RenderWorld3D, view: &View3D, size: [u32; 2]) -> bool {
        self.any(world, view, size, |_| true)
    }

    /// Whether a view may show glass with a material like this.
    pub fn has(&self, world: &RenderWorld3D, view: &View3D, size: [u32; 2], like: impl Fn(&GpuMaterial) -> bool) -> bool {
        self.any(world, view, size, |instance| {
            let Some((.., slots)) = self.meshes.get(instance.mesh as usize).copied().flatten() else { return true };
            let first = instance.material_base as usize;
            let of = |slot| world.materials.get(*world.instance_materials.get(slot)? as usize);
            (first..first + slots as usize).any(|slot| of(slot).is_none_or(&like))
        })
    }

    fn any(&self, world: &RenderWorld3D, view: &View3D, size: [u32; 2], counts: impl Fn(&GpuInstance) -> bool) -> bool {
        if !self.is_told {
            return true;
        }
        let planes = view::planes(&view.camera, size).map(Vec4::from);
        let mut words = self.glass.iter().enumerate().filter(|(_, word)| **word != 0);
        words.any(|(number, word)| {
            let bits = std::iter::successors(Some(*word), |left| Some(left & left.wrapping_sub(1))).take_while(|left| *left != 0);
            bits.into_iter().any(|left| {
                let at = number * 64 + left.trailing_zeros() as usize;
                self.may_show(world, at, view.camera.position, &planes) && world.instances.get(at).is_some_and(&counts)
            })
        })
    }

    fn may_show(&self, world: &RenderWorld3D, at: usize, eye: Vec3, planes: &[Vec4; 5]) -> bool {
        let Some(instance) = world.instances.get(at) else { return false };
        // What sways leaves the sphere of its mesh.
        if instance.flags & INSTANCE_SWAYS != 0 {
            return true;
        }
        let pose = (instance.pose != 0).then(|| world.instances.get(instance.pose as usize)).flatten();
        let mesh = self.meshes.get(instance.mesh as usize).copied().flatten();
        let mesh = mesh.map(|(middle, radius, _)| (middle, radius));
        let Some((middle, radius)) = pose.map(|pose| (Vec4::from(pose.world[0]).truncate(), pose.world[0][3])).or(mesh) else {
            return true;
        };
        let middle = Vec3::from(instance.world.map(|row| Vec4::from(row).dot(middle.extend(1.0))));
        // Far from the middle of the world the card rounds a place by more.
        let rounding = 1e-3 + 1e-6 * (middle.abs().max_element() + eye.abs().max_element());
        let radius = radius * instance.max_scale * 1.001 + rounding;
        planes.iter().all(|plane| plane.dot((middle - eye).extend(1.0)) >= -radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MeshHandle;
    use crate::cull::tests::shapes;
    use glam::Quat;

    const SIZE: [u32; 2] = [1920, 1080];

    /// A view along -Z from the middle of the world, and a way to place glass.
    fn world() -> (RenderWorld3D, View3D, impl Fn(Vec3) -> GpuInstance) {
        let mesh = std::sync::Arc::new(shapes::cooked().swap_remove(0));
        let header = horizon_nanite::gpu_mesh(horizon_nanite::MeshAsset::header(mesh.as_ref()), 0, 0);
        let middle = Vec3::from(header.bounds_center);
        let world = RenderWorld3D { meshes: vec![(MeshHandle(0), mesh as _)], ..Default::default() };
        let mut view = View3D { extent: SIZE, ..Default::default() };
        (view.camera.position, view.camera.rotation) = (Vec3::ZERO, Quat::IDENTITY);
        let place = move |at: Vec3| {
            let mut instance = shapes::instance(0, at - middle, Quat::IDENTITY, Vec3::ONE);
            instance.flags |= INSTANCE_VISIBLE | INSTANCE_GLASS;
            instance
        };
        (world, view, place)
    }

    #[test]
    fn glass_is_seen_where_it_is_in_view() {
        let (mut world, mut view, place) = world();
        let mut seen = Seen::default();
        assert!(seen.is_in(&world, &view, SIZE), "nobody has told it anything");
        let (before, behind) = (Vec3::new(0.0, 0.0, -40.0), Vec3::new(0.0, 0.0, 40.0));
        for (at, wanted) in [(before, true), (behind, false), (Vec3::new(400.0, 0.0, -40.0), false)] {
            world.instances = vec![place(at)];
            seen.follow(&world, 1, None);
            assert_eq!(seen.is_in(&world, &view, SIZE), wanted, "{at}");
        }
        view.camera.rotation = Quat::from_rotation_y(std::f32::consts::PI);
        world.instances = vec![place(behind)];
        seen.follow(&world, 1, None);
        assert!(seen.is_in(&world, &view, SIZE), "the camera has turned round");

        // Stone, and glass that is hidden.
        for flag in [INSTANCE_GLASS, INSTANCE_VISIBLE] {
            world.instances[0].flags &= !flag;
            seen.follow(&world, 1, None);
            assert!(!seen.is_in(&world, &view, SIZE));
            world.instances[0].flags |= flag;
        }
        // Rough glass behind the camera doesn't count, and what lies past the end of a list may be any.
        let is_rough = |material: &GpuMaterial| material.roughness > 0.5;
        let [smooth, rough] = [0.0, 1.0].map(|roughness| GpuMaterial { roughness, ..Default::default() });
        world.materials = vec![smooth, rough];
        let slots = world.meshes[0].1.header().material_slot_count as usize;
        world.instance_materials = [vec![0; slots], vec![1; slots]].concat();
        let of = |at: Vec3, material: usize| GpuInstance { material_base: (material * slots) as u32, ..place(at) };
        view.camera.rotation = Quat::IDENTITY;
        let cases = [([(before, 0), (behind, 1)], false), ([(before, 1), (behind, 0)], true), ([(before, 2), (behind, 0)], true)];
        for (at, wanted) in cases {
            world.instances = at.map(|(at, material)| of(at, material)).to_vec();
            seen.follow(&world, 2, None);
            assert!(seen.is_in(&world, &view, SIZE));
            assert_eq!(seen.has(&world, &view, SIZE, is_rough), wanted);
        }
        // Nobody knows how large this mesh is.
        world.instances = vec![GpuInstance { mesh: 7, ..place(before) }];
        seen.follow(&world, 1, None);
        assert!(seen.is_in(&world, &view, SIZE));
    }

    /// Whatever moves, comes and goes, the list is the one that is made anew.
    #[test]
    fn what_moved_is_enough_to_follow() {
        let (mut world, view, place) = world();
        let (before, behind) = (Vec3::new(0.0, 0.0, -40.0), Vec3::new(0.0, 0.0, 40.0));
        let stone = GpuInstance { flags: INSTANCE_VISIBLE, ..place(before) };
        world.instances = vec![stone; 130];
        let mut seen = Seen::default();
        seen.follow(&world, 130, None);
        type Change<'a> = (usize, GpuInstance, bool);
        let steps: [Change<'_>; 5] = [
            (63, place(behind), false),
            (64, place(before), true),
            (64, stone, false),
            (129, place(before), true),
            (129, place(behind), false),
        ];
        for (at, instance, wanted) in steps {
            world.instances[at] = instance;
            world.moved = vec![at as u32..at as u32 + 1];
            seen.follow(&world, world.instances.len() as u32, Some(&world.moved));
            assert_eq!(seen.is_in(&world, &view, SIZE), wanted, "{at}");
            let mut anew = Seen::default();
            anew.follow(&world, world.instances.len() as u32, None);
            assert_eq!(seen.glass, anew.glass);
        }
        // The end is cut off and comes back as stone, one more than before.
        world.instances[129] = place(before);
        seen.follow(&world, 130, Some(&[129..130]));
        assert!(seen.is_in(&world, &view, SIZE));
        world.instances.truncate(129);
        seen.follow(&world, 129, Some(&[]));
        assert!(!seen.is_in(&world, &view, SIZE));
        world.instances.push(stone);
        seen.follow(&world, 130, Some(&[129..130]));
        assert!(!seen.is_in(&world, &view, SIZE));
    }
}
