use super::*;
use crate::wind::{Wind, Sways, tests::{gust, steps, swaying}};
use glam::{Vec2, Vec3};
use horizon_nanite::NaniteMesh;

// Match cluster_room and check it independently against the integer
// vertex path. Winds are in mesh space, before the instance transform.
fn bounds(c: &GpuClusterHeader, i: &GpuInstance, table: &GpuWind) -> (Vec3, Vec3) {
    let slow = i.flags & INSTANCE_SLOW != 0;
    let [g, aside] = gust([i.world[0][3], i.world[2][3]], slow, table);
    let phase = ((i.flags >> INSTANCE_PHASE_SHIFT) & 63) as usize + if slow { 64 } else { 0 };
    let bend = ((table.phases[phase][0] as i16 as i32 * g) >> 11) as f32;
    let w = table.phases[(i.flags >> INSTANCE_TURN_SHIFT & 63) as usize][3];
    let (x, z) = (w as i16 as i32, w >> 16);
    let square = aside * aside >> 10;
    let ahead = 1023 - (square >> 1) - (square * square >> 13);
    let way = Vec3::new(((x * ahead - z * aside) >> 10) as f32, 0., ((z * ahead + x * aside) >> 10) as f32);
    let mut pair = [c.group & 127, c.group >> 7 & 127];
    let branch = c.group >> 14 & 127;
    let mut leaf = (c.group >> 21 & 63) * 2;
    if slow {
        pair = pair.map(|s| s + s * 2 / 3);
        leaf = (leaf * g as u32 + 3070) / 6141;
    }
    let swing = (451 * (2047 - g) + 2047 * g + 2047) >> 11;
    let unit = 2f32.powi((c.layout_bits >> ROOM_SHIFT & 31) as i32 - 16) / 128.;
    let high = unit * c.counts[3] as f32;
    let a = pair[0] as f32 * bend * (high - unit) / 268435456.;
    let b = pair[1] as f32 * bend * high / 268435456.;
    let flap = high * (branch + leaf) as f32 * swing as f32 / 268435456.;
    let power = (c.layout_bits >> SWAY_SHIFT & 31).min(27);
    let rounding = high * (0.00001 + 0.5 / (1u32 << power) as f32);
    let margin = way.abs() * (0.5 * (b - a) + flap) + Vec3::new(way.z, 1023., way.x).abs() * (0.5 * flap);
    (Vec3::from(c.cull_center) + way * (0.5 * (a + b)), Vec3::from(c.half_extent) + margin + rounding)
}

#[test]
#[ignore = "HORIZON_SWAY_MESHES lists cooked trees and bushes"]
fn tight_sway_contains_every_vertex_and_occupied_cell() {
    let mut checks = [0u64; 2];
    for path in std::env::split_paths(&std::env::var_os("HORIZON_SWAY_MESHES").unwrap()) {
        let mesh = NaniteMesh::read(&std::fs::read(&path).unwrap()).unwrap();
        assert_ne!(mesh.header.flags & CLUSTER_SWAYS, 0);
        let slow = !mesh.source.to_lowercase().contains("bush");
        let mut headers = mesh.clusters.clone();
        let page = |c: &GpuClusterHeader| &mesh.page_data[(c.page * PAGE_WORDS) as usize..];
        for c in &mut headers {
            if c.layout_bits & CLUSTER_SWAYS != 0 {
                pack(c, page(c));
                assert_ne!(c.counts[3], 0);
            }
        }
        for strength in [0.0, 0.04, 0.17, 0.4, 0.75, 1.] {
            for t in 0..4u32 {
                let wind = Wind { direction: Vec2::from_angle(2.1 * t as f32), strength,
                    gusts: if t == 0 { 0. } else { 1. }, time: t as f64 * 2.741, ..Wind::default() };
                let table = wind.table_for(true);
                let mut i = GpuInstance::zeroed();
                i.flags = swaying(t * 21, t * 7) | if slow { INSTANCE_SLOW } else { 0 };
                i.user = 4096;
                i.world[0][3] = -152.37;
                i.world[2][3] = 137.625;
                for c in &headers {
                    if c.layout_bits & CLUSTER_SWAYS == 0 { continue; }
                    let data = &page(c)[c.data_offset as usize..];
                    let r = ClusterReader::new(data, c).unwrap();
                    let (center, half) = bounds(c, &i, &table);
                    let power = (c.layout_bits >> SWAY_SHIFT & 31).min(27);
                    let offset = |vertex| Vec3::from_array(steps(r.last_word(vertex), &i, power, &table).map(|v| v as f32)) * f32::from_bits(data[3]);
                    let check = |p: Vec3, radius: f32| {
                        let d = (p - center).abs() + radius - half;
                        assert!(d.max_element() <= 2e-5, "{} {:?} {strength} {t} {:?} {:?}", mesh.source, c.counts, p, d);
                    };
                    if c.layout_bits & CLUSTER_BRICKS == 0 {
                        for v in 0..r.vertex_count() {
                            check(r.position(v) + offset(v), 0.);
                            checks[0] += 1;
                        }
                    } else {
                        let at = horizon_nanite::payload::cluster_words(r.vertex_count(), r.triangle_count(), c.layout_bits);
                        let origin = Vec3::from_array([0,1,2].map(|axis| f32::from_bits(data[at + axis])));
                        let cell = f32::from_bits(data[at + 3]);
                        for b in 0..r.vertex_count()/4 {
                            let words = &data[at + 4 + 5*b..];
                            let coord = words[2];
                            let base = Vec3::from_array([coord & 2047, coord >> 11 & 2047, coord >> 22].map(|x| x as f32));
                            // Checking the entire 4x4x4 cube includes every occupied cell and its full footprint.
                            check(origin + (base * 4. + 2.) * cell + offset(4*b), 2. * cell);
                            checks[1] += u64::from(words[0].count_ones() + words[1].count_ones());
                        }
                    }
                }
            }
        }
        println!("{} cumulative vertex and cell samples {checks:?}", mesh.source);
    }
    assert!(checks.iter().all(|n| *n > 0));
}
