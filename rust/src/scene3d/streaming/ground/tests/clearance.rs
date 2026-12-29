//! Read a local camera track without opening a window or advancing a scene.
use super::{ActiveGround, CELL, Detail, Node, Vec2, Vec3, Vec3Swizzles, World};
use crate::scene3d::streaming::Biome;
use std::collections::{BTreeMap, BTreeSet};
use std::{env, fs};

#[test]
#[ignore = "survey a local streaming project and a route,frame,x,y,z CSV"]
fn survey_track_clearance() {
    let cells = fs::read(env::var_os("HORIZON_STREAMING").unwrap()).unwrap();
    let biome: Biome = serde_json::from_slice(&cells).unwrap();
    let world = World::new(biome.side, biome.seed);
    let half = biome.side / 2;
    let crowns: BTreeMap<_, _> = biome.groups.iter().flat_map(|g| &g.members)
        .map(|m| (m.template, (m.crown.height, m.crown.radius))).collect();
    let source = biome.streaming().unwrap().source;
    let csv = fs::read_to_string(env::var_os("GROUND_TRACK").unwrap()).unwrap();
    let mut points = Vec::new();
    let mut keys = BTreeSet::new();
    for row in csv.lines().skip(1) {
        let mut fields = row.split(',');
        let route = fields.next().unwrap();
        let frame: u32 = fields.next().unwrap().parse().unwrap();
        let mut coord = || fields.next().unwrap().parse::<f32>().unwrap();
        let p = Vec3::new(coord(), coord(), coord());
        assert!(p.is_finite());
        points.push((route, frame, p));
        let q = (p.xz() / CELL).floor().as_ivec2();
        for x in (q.x - 1).max(-half)..=(q.x + 1).min(half - 1) {
            for z in (q.y - 1).max(-half)..=(q.y + 1).min(half - 1) {
                keys.insert(Node { x, z, level: 0 });
            }
        }
    }
    assert!(!points.is_empty());
    let terrain = ActiveGround::default();
    let mut scene = crate::scene::World::new();
    let owner = scene.spawn("Ground");
    let mut trees = BTreeMap::new();
    for key in keys {
        let cell = source.load(key, Detail::Trees);
        terrain.replace(&[], std::iter::once((owner, cell.tile.unwrap())));
        let roots = cell.plants.iter().filter_map(|plant| {
            let &(height, radius) = crowns.get(&plant.template)?;
            let scale = plant.transform.matrix3.y_axis.length();
            Some((plant.transform.translation, scale * height, scale * radius))
        }).collect::<Vec<_>>();
        trees.insert(key, roots);
    }
    let mut least = f32::INFINITY;
    for (route, frame, p) in points {
        let site = world.sample(p.xz());
        let ground = terrain.surface(p.xz()).unwrap().0;
        let water = site.water.unwrap_or(f32::NEG_INFINITY);
        let gap = p.y - ground.max(water);
        least = least.min(gap);
        // Only count trunks spanning the camera height. The enclosing
        // cylinder is conservative for both conifers and broadleaf crowns.
        let mut trunk = f32::INFINITY;
        let mut crown = f32::INFINITY;
        for (key, roots) in &trees {
            if key.distance(p.xz()) > 64.0 {
                continue;
            }
            for &(foot, height, radius) in roots {
                if p.y >= foot.y && p.y <= foot.y + height {
                    let d = foot.xz().distance(p.xz());
                    trunk = trunk.min(d);
                    crown = crown.min(d - radius);
                }
            }
        }
        println!("track,{route},{frame},{},{},{},{ground},{water},{},{gap},{trunk},{crown}", p.x, p.y, p.z, site.bank);
    }
    assert!(least.is_finite() && least > 0.0, "minimum clearance {least} m");
}
