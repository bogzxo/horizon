//! Read a local camera track without opening a window or advancing a scene.
use super::{ActiveGround, CELL, Detail, Node, Vec2, Vec3, Vec3Swizzles, World};
use crate::scene3d::streaming::Biome;
use std::collections::{BTreeMap, BTreeSet};
use std::{env, fs};

/// Sample the same cooked canopy triangles that reach the renderer.
/// Each record contains three vertices in order, each with world position,
/// normal (six little-endian floats) and linear RGBA (four bytes).
#[test]
#[ignore = "survey canopy cells from a local project and a CSV of x,z,level"]
fn survey_canopy_triangles() {
    use crate::render3d::nanite::payload::ClusterReader;
    use std::io::{BufWriter, Write};

    let cells = fs::read(env::var_os("HORIZON_STREAMING").unwrap()).unwrap();
    let biome: Biome = serde_json::from_slice(&cells).unwrap();
    let half = biome.side / 2;
    let source = biome.streaming().unwrap().source;
    let list = fs::read_to_string(env::var_os("GROUND_NODES").unwrap()).unwrap();
    let file = fs::File::create_new(env::var_os("GROUND_TRIANGLES").unwrap()).unwrap();
    let mut out = BufWriter::new(file);
    let mut count = 0;
    for line in list.lines().skip(1) {
        let mut parts = line.split(',');
        let key = Node {
            x: parts.next().unwrap().parse().unwrap(),
            z: parts.next().unwrap().parse().unwrap(),
            level: parts.next().unwrap().parse().unwrap(),
        };
        assert!(key.level <= 6);
        let side = 1 << key.level;
        assert!([key.x, key.z].iter().all(|&v| (-half..=half - side).contains(&v)));
        let before = count;
        if let Some((_, mesh)) = source.load(key, Detail::Canopy).proxy {
            for (i, header) in mesh.clusters.iter().enumerate() {
                let reader = ClusterReader::new(mesh.cluster_words(i as u32), header).unwrap();
                for face in 0..reader.triangle_count() {
                    for index in reader.triangle(face).vertices.map(usize::from) {
                        for value in reader.position(index).to_array().into_iter().chain(reader.normal(index).to_array()) {
                            out.write_all(&value.to_le_bytes()).unwrap();
                        }
                        out.write_all(&reader.color(index).unwrap()).unwrap();
                    }
                    count += 1;
                }
            }
        }
        println!("canopy,{line},{before},{count}");
    }
    out.flush().unwrap();
    assert!(count > 0);
}

/// Count generated tree origins inside the camera frustum. Trees behind
/// other trees or ridges still count. This is independent of rasterization.
#[test]
#[ignore = "survey the final x,y,z,pitch,yaw row of a player camera track"]
fn survey_final_tree_frustum() {
    let cells = fs::read(env::var_os("HORIZON_STREAMING").unwrap()).unwrap();
    let biome: Biome = serde_json::from_slice(&cells).unwrap();
    let csv = fs::read_to_string(env::var_os("GROUND_TRACK").unwrap()).unwrap();
    let mut fields = csv.lines().last().unwrap().split(',');
    let mut value = || fields.next().unwrap().parse::<f32>().unwrap();
    let eye = Vec3::new(value(), value(), value());
    let (pitch, yaw) = (value().to_radians(), value().to_radians());
    let rotation = glam::Quat::from_rotation_y(yaw) * glam::Quat::from_rotation_x(pitch);
    let (forward, right, up) = (rotation * -Vec3::Z, rotation * Vec3::X, rotation * Vec3::Y);
    let vertical = (env::var("GROUND_FOV").unwrap().parse::<f32>().unwrap().to_radians() * 0.5).tan();
    let horizontal = vertical * env::var("GROUND_ASPECT").unwrap().parse::<f32>().unwrap();
    let near = env::var("GROUND_NEAR").unwrap().parse::<f32>().unwrap();
    let planes = [
        (forward, near),
        (forward * horizontal + right, 0.0),
        (forward * horizontal - right, 0.0),
        (forward * vertical + up, 0.0),
        (forward * vertical - up, 0.0),
    ];
    let half = biome.side / 2;
    let templates: BTreeSet<_> = biome.groups.iter().flat_map(|g| g.members.iter().map(|m| m.template)).collect();
    let source = biome.streaming().unwrap().source;
    let (mut total, mut inside, mut tested) = (0, 0, 0);
    // The current relief, river beds and model offsets fit within ±4096 m.
    // Forest caps each stand member's horizontal offset at 14.9 m.
    let radius = Vec3::new(CELL * 0.5 + 15.0, 4096.0, CELL * 0.5 + 15.0);
    for z in -half..half {
        for x in -half..half {
            let key = Node { x, z, level: 0 };
            let count = source.population(key).0;
            total += count;
            if count == 0 {
                continue;
            }
            let center = Vec3::new((x as f32 + 0.5) * CELL, 0., (z as f32 + 0.5) * CELL);
            let distances = planes.map(|(n, d)| (n.dot(center - eye) - d, n.abs().dot(radius)));
            if distances.iter().any(|&(d, r)| d < -r) {
                continue;
            }
            if distances.iter().all(|&(d, r)| d >= r) {
                inside += count;
                continue;
            }
            let cell = source.load(key, Detail::Trees);
            let mut seen = 0;
            for plant in cell.plants.iter().filter(|p| templates.contains(&p.template)) {
                let p = plant.transform.translation;
                assert!((p - center).abs().cmple(radius).all());
                seen += 1;
                inside += u64::from(planes.iter().all(|&(n, d)| n.dot(p - eye) >= d));
            }
            assert_eq!(seen, count);
            tested += seen;
        }
    }
    assert_eq!(total, source.count());
    println!("frustum,generated={total},inside={inside},boundary_roots={tested}");
}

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
