//! Plants from shared parts: a twig is stored once and placed many times in a tree.
//!
//! Such a plant is in the list of instances twice: once as one mesh, the whole, which has its coarse levels, and
//! once as its parts, each an instance of a mesh that all plants share. The shaders show one of the two and never both.
//! They ask whether the finest error the whole is made for is still too large for where the camera is, with the same
//! test that chooses levels, so the change moves with the pixel error, the budget and the distance of the detail.
//! The fine levels of the whole are never asked for, and so its fine pages never leave the disk.
//!
//! A part keeps its own place, bounds and levels, so culling drops the hidden half of a crown by itself.
use glam::{Affine3A, Vec3};

use crate::MeshAsset;
use crate::gpu::{CLUSTER_BRICKS, GpuInstance, INSTANCE_MIRRORED, INSTANCE_PART, INSTANCE_WHOLE};

/// A mesh somewhere in a plant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    /// The number of a registered mesh.
    pub mesh: u32,
    /// Where its materials start.
    pub material_base: u32,
    /// Those of `INSTANCE_NO_CONE`, `INSTANCE_FORCE_MASKED` and `INSTANCE_NO_HOLES` that its materials need.
    pub flags: u32,
    /// Inside the plant.
    pub place: Affine3A,
}

/// The finest error a mesh is good for when its parts take over below it: that of its finest bricks, or without bricks
/// the one that leaves it `clusters` clusters.
pub fn whole_error(mesh: &dyn MeshAsset, clusters: usize) -> f32 {
    let all = mesh.clusters();
    let bricks = all
        .iter()
        .filter(|c| c.layout_bits & CLUSTER_BRICKS != 0)
        .map(|c| c.self_error)
        .reduce(f32::min);
    let coarse = || {
        let mut errors: Vec<f32> = all.iter().map(|c| c.self_error).collect();
        errors.sort_by(f32::total_cmp);
        errors.dedup();
        let cut = |error: f32| {
            all.iter()
                .filter(|c| c.self_error <= error && error < c.parent_error)
                .count()
        };
        let at = errors.partition_point(|error| cut(*error) > clusters);
        errors.get(at).or(errors.last()).copied().unwrap_or(0.0)
    };
    bricks.unwrap_or_else(coarse)
}

/// Makes `whole`, an instance of the whole plant that stands at place `at` of the list, step aside for the parts when
/// the camera is near, and appends those to `out`, where they may stand anywhere. `error` is [`whole_error`]. Call
/// it only when the meshes of all parts are there: until then a whole without parts is drawn at every distance.
pub fn place(
    whole: &mut GpuInstance,
    at: u32,
    error: f32,
    parts: &[Part],
    out: &mut Vec<GpuInstance>,
) {
    whole.flags |= INSTANCE_WHOLE;
    whole.user = error.to_bits();
    let kept = !(INSTANCE_WHOLE
        | INSTANCE_MIRRORED
        | crate::gpu::INSTANCE_NO_CONE
        | crate::gpu::INSTANCE_FORCE_MASKED
        | crate::gpu::INSTANCE_NO_HOLES);
    let (now, before) = (affine(&whole.world), affine(&whole.prev_world));
    out.extend(parts.iter().map(|part| {
        let (place, before) = (now * part.place, before * part.place);
        let mirrored = if place.matrix3.determinant() < 0.0 {
            INSTANCE_MIRRORED
        } else {
            0
        };
        GpuInstance {
            world: rows(&place),
            prev_world: rows(&before),
            mesh: part.mesh,
            material_base: part.material_base,
            flags: whole.flags & kept | part.flags | mirrored | INSTANCE_PART,
            // A finer whole asks for finer parts too: its scale is larger than what the matrix stretches by.
            max_scale: whole.max_scale * largest_scale(&part.place),
            prev_max_scale: whole.prev_max_scale * largest_scale(&part.place),
            user: at,
            ..*whole
        }
    }));
}

fn affine(rows: &[[f32; 4]; 3]) -> Affine3A {
    let [x, y, z] = *rows;
    let axis = |i: usize| Vec3::new(x[i], y[i], z[i]);
    Affine3A::from_cols(
        axis(0).into(),
        axis(1).into(),
        axis(2).into(),
        axis(3).into(),
    )
}

fn rows(place: &Affine3A) -> [[f32; 4]; 3] {
    let (m, t) = (place.matrix3.transpose(), place.translation);
    [
        m.x_axis.extend(t.x),
        m.y_axis.extend(t.y),
        m.z_axis.extend(t.z),
    ]
    .map(Into::into)
}

/// At least as large as anything the matrix stretches, and exact when it only scales and turns.
fn largest_scale(place: &Affine3A) -> f32 {
    let squares = place.matrix3.transpose() * place.matrix3;
    let row = |v: glam::Vec3A| v.abs().element_sum();
    row(squares.x_axis)
        .max(row(squares.y_axis))
        .max(row(squares.z_axis))
        .sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::{INSTANCE_NO_HOLES, INSTANCE_VISIBLE};
    use bytemuck::Zeroable;
    use glam::Quat;

    #[test]
    fn a_part_stands_where_the_plant_has_it() {
        let turned = Affine3A::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(0.7),
            Vec3::new(5.0, 1.0, -3.0),
        );
        let mut whole = GpuInstance {
            world: rows(&turned),
            prev_world: rows(&(Affine3A::from_translation(Vec3::Y) * turned)),
            flags: INSTANCE_VISIBLE | INSTANCE_NO_HOLES,
            entity: 9,
            max_scale: 2.0,
            prev_max_scale: 2.0,
            ..Zeroable::zeroed()
        };
        let twig = Affine3A::from_scale_rotation_translation(
            Vec3::new(-0.5, 0.5, 0.5),
            Quat::from_rotation_x(1.0),
            Vec3::new(0.0, 3.0, 1.0),
        );
        let mut out = vec![];
        place(
            &mut whole,
            17,
            0.25,
            &[Part {
                mesh: 4,
                material_base: 2,
                flags: 0,
                place: twig,
            }],
            &mut out,
        );
        assert_eq!(
            whole.flags,
            INSTANCE_VISIBLE | INSTANCE_NO_HOLES | INSTANCE_WHOLE
        );
        assert_eq!(f32::from_bits(whole.user), 0.25);
        let part = out[0];
        assert_eq!(
            (part.mesh, part.material_base, part.entity, part.user),
            (4, 2, 9, 17)
        );
        assert_eq!(
            part.flags,
            INSTANCE_VISIBLE | INSTANCE_PART | INSTANCE_MIRRORED
        );
        assert!((part.max_scale - 1.0).abs() < 1e-5);
        let point = Vec3::new(0.3, -0.2, 0.9);
        let wanted = turned.transform_point3(twig.transform_point3(point));
        assert!(affine(&part.world).transform_point3(point).distance(wanted) < 1e-5);
        assert!(
            affine(&part.prev_world)
                .transform_point3(point)
                .distance(wanted + Vec3::Y)
                < 1e-5
        );
    }

    #[test]
    fn the_whole_is_good_for_an_error_that_leaves_it_few_clusters() {
        let mesh = crate::fixtures::three_levels();
        let left = |error: f32| {
            mesh.clusters
                .iter()
                .filter(|c| c.self_error <= error && error < c.parent_error)
                .count()
        };
        assert_eq!(whole_error(&mesh, 100), 0.0);
        assert!(left(whole_error(&mesh, 4)) <= 4);
        assert_eq!(left(whole_error(&mesh, 0)), 2);
    }
}
