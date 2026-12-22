//! Plants that are there as a whole and as their parts.

use std::collections::BTreeSet;

use bytemuck::Zeroable;
use glam::Affine3A;
use horizon_nanite::parts::{Part, place};

use super::shapes::{panel, shards};
use super::*;

/// At every distance either the whole is drawn or all of its parts, and it changes over once, where the error of the
/// whole is as large as the settings allow.
#[test]
#[ignore = "needs a GPU"]
fn a_plant_is_drawn_as_a_whole_or_as_its_parts() {
    const ERROR: f32 = 0.02;
    for device in no_features() {
        let everything: &dyn Fn(u32) -> bool = &|_| true;
        let mut rig = Rig::new(
            device,
            vec![(panel(), everything), (shards(16, 8, 8), everything)],
            vec![],
        );
        rig.reserve(8);
        rig.adjust = Some(|uniform| uniform.flags |= VIEW_NO_OCCLUSION);
        let twigs = [-0.5, 0.0, 0.5].map(|x| Part {
            mesh: 1,
            material_base: 0,
            flags: INSTANCE_NO_CONE,
            place: Affine3A::from_translation(Vec3::X * x),
        });
        let mut whole = instance(
            0,
            Vec3::new(3.0, 1.0, 0.0),
            Quat::from_rotation_y(0.4),
            Vec3::splat(1.5),
        );
        whole.flags |= INSTANCE_NO_CONE;
        let mut parts = vec![];
        place(&mut whole, 2, ERROR, &twigs, &mut parts);
        // The places of the parts in the list are not next to the plant's.
        let empty = GpuInstance::zeroed();
        rig.world.instances = vec![parts[0], empty, whole, parts[1], parts[2]];
        let (mut near, mut far) = (0, 0);
        for step in 0..60 {
            let away = 3.0 + step as f32;
            let eye = Vec3::new(3.0, 1.0, away);
            let settings = Settings3D {
                threshold_px: 1.0,
                ..Default::default()
            };
            let uniform = rig.draw(
                0,
                View3D {
                    settings,
                    ..view(facing(eye, Vec3::new(3.0, 1.0, 0.0)))
                },
            );
            let drawn: BTreeSet<u32> = rig.visible().iter().map(|v| v.instance).collect();
            let mesh = &rig.meshes[0].gpu;
            let gap = away - mesh.bounds_radius * whole.max_scale;
            let is_near = ERROR * whole.max_scale * uniform.lod_scale > gap;
            let wanted = if is_near {
                BTreeSet::from([0, 3, 4])
            } else {
                BTreeSet::from([2])
            };
            assert_eq!(drawn, wanted, "{}, {away} m", rig.name);
            *if is_near { &mut near } else { &mut far } += 1;
        }
        assert!(near > 3 && far > 3, "{near} near, {far} far");
    }
}
