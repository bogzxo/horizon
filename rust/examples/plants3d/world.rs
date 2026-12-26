//! The scenes: what lies where, the lights and the camera path of 20 seconds. Everything that is placed
//! comes from one seed, so a scene is the same every time.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use glam::{Affine3A, Quat, Vec2, Vec3, vec2, vec3};
use horizon::assets3d::{AssetPath, CookService};
use horizon::components3d::{PlantField3D, PlantKind3D, PlantPaint};
use horizon::core::Color;
use horizon::render3d::nanite::gpu::GpuLight;

use crate::Outcome;
use crate::show::{Fill, Light, Room, Show};
use crate::volumes::{Mirrored, Volume};

pub const SECONDS: f32 = 20.0;

/// The folder in the plants folder that this program writes and may delete.
const GENERATED: &str = "generated";

/// Numbers from a seed (SplitMix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to 1.
    pub fn unit(&mut self) -> f32 {
        (self.bits() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    fn below(&mut self, count: usize) -> usize {
        (self.bits() % count as u64) as usize
    }
}

/// Where the camera is at a time, and a point it looks at.
#[derive(Clone, Copy)]
pub struct Key {
    pub time: f32,
    pub from: Vec3,
    pub to: Vec3,
}

/// One mesh to cook: a file, or one part of it.
pub struct Source {
    /// The folder the cook service works in.
    pub root: PathBuf,
    pub file: AssetPath,
}

pub struct Item {
    pub source: usize,
    pub place: Affine3A,
    pub casts_shadow: bool,
}

/// Plants that grow by themselves on what lies under them.
pub struct Growth {
    pub field: PlantField3D,
    /// Their wind follows from their models, see [`bends`](crate::stage).
    pub kinds: Vec<PlantKind3D>,
}

/// What a scene is made of, before anything is cooked.
pub struct World {
    pub name: &'static str,
    pub sources: Vec<Source>,
    pub items: Vec<Item>,
    /// The first item is the ground they grow on.
    pub growth: Option<Growth>,
    /// What was placed, for the report.
    pub counts: Vec<(&'static str, usize)>,
    pub lamps: Vec<GpuLight>,
    pub light: Light,
    pub room: Option<Room>,
    pub light_probes: Vec<Volume>,
    pub boxes: Vec<Mirrored>,
    pub path: Vec<Key>,
    pub views: Vec<(&'static str, f32)>,
    /// Vertical, in degrees.
    pub fov: f32,
    /// The ground of a scene made here, and places on it with plants all round, each with what is looked at from there.
    pub floor: Option<(Ground, Vec<[Vec2; 2]>)>,
    /// The item that rolls, with its radius and the ground it rolls on.
    pub ball: Option<(usize, f32, Ground)>,
}

/// The sizes of the scenes, which the command line can change.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub grass: usize,
    pub flowers: usize,
    pub trees: usize,
    pub forest_grass: usize,
    pub ferns: usize,
    /// How much is painted everywhere in the dense scenes, from 0 to 1 for the most.
    pub paint: f32,
}

impl Default for Sizes {
    fn default() -> Self {
        Self { grass: 300_000, flowers: 6_000, trees: 5_000, forest_grass: 60_000, ferns: 30_000, paint: 1.0 }
    }
}

/// Soft hills. The height is a sum of waves and, in the forest, one round hill.
#[derive(Clone, Copy)]
pub struct Ground {
    pub half: f32,
    height: f32,
    hill: Option<(Vec2, f32, f32)>,
}

impl Ground {
    pub fn at(&self, p: Vec2) -> f32 {
        let waves = (p.x * 0.045).sin() * (p.y * 0.038).cos()
            + 0.5 * (p.x * 0.101 + 1.3).sin() * (p.y * 0.087 + 0.4).sin()
            + 0.25 * ((p.x + p.y) * 0.19).sin();
        let hill = self.hill.map_or(0.0, |(centre, high, wide)| {
            high * (-(p.distance_squared(centre)) / (wide * wide)).exp()
        });
        waves * self.height + hill
    }

    fn normal(&self, p: Vec2) -> Vec3 {
        let e = 0.2;
        let x = self.at(p + vec2(e, 0.0)) - self.at(p - vec2(e, 0.0));
        let z = self.at(p + vec2(0.0, e)) - self.at(p - vec2(0.0, e));
        vec3(-x, 2.0 * e, -z).normalize()
    }

    fn point(&self, p: Vec2, above: f32) -> Vec3 {
        vec3(p.x, self.at(p) + above, p.y)
    }
}

fn write_if_new(path: &Path, bytes: &[u8]) -> Outcome<()> {
    if std::fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// A picture of earth with `green` of it under moss, which goes on over its edges. From no photo, so that anybody can make the
/// scenes.
fn write_earth(plants: &Path, name: &str, earth: Vec3, green: f32) -> Outcome<()> {
    const SIDE: u32 = 512;
    let to = plants.join(GENERATED).join(name);
    if to.exists() {
        return Ok(());
    }
    // Even noise on a grid that repeats after the picture.
    let mut rng = Rng::new(0x07A0_0003);
    let grids: Vec<Vec<f32>> = (0..5).map(|level| (0..(8usize << level).pow(2)).map(|_| rng.unit()).collect()).collect();
    let noise = |level: usize, x: u32, y: u32| {
        let side = 8usize << level;
        let at = vec2(x as f32, y as f32) * (side as f32 / SIDE as f32);
        let (cell, part) = (at.floor(), at - at.floor());
        let part = part * part * (3.0 - 2.0 * part);
        let of = |dx: usize, dy: usize| grids[level][(cell.y as usize + dy) % side * side + (cell.x as usize + dx) % side];
        let (a, b) = (of(0, 0) + (of(1, 0) - of(0, 0)) * part.x, of(0, 1) + (of(1, 1) - of(0, 1)) * part.x);
        a + (b - a) * part.y
    };
    let pixels = image::RgbImage::from_fn(SIDE, SIDE, |x, y| {
        let coarse = 0.6 * noise(0, x, y) + 0.4 * noise(1, x, y);
        let fine = 0.4 * noise(2, x, y) + 0.3 * noise(3, x, y) + 0.3 * noise(4, x, y);
        let moss = ((coarse * 0.7 + fine * 0.3 - (1.0 - green)) * 5.0 + 0.5).clamp(0.0, 1.0);
        let color = earth.lerp(vec3(0.052, 0.078, 0.02), moss) * (0.45 + 1.1 * fine);
        image::Rgb(color.to_array().map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8))
    });
    std::fs::create_dir_all(plants.join(GENERATED))?;
    pixels.save(to)?;
    Ok(())
}

/// The mean colour of a picture.
fn mean_of(picture: &Path) -> Outcome<Vec3> {
    let pixels = image::open(picture)?.to_rgb8();
    let linear = |v: u8| (f32::from(v) / 255.0).powf(2.2);
    Ok(pixels.pixels().map(|pixel| Vec3::from(pixel.0.map(linear))).sum::<Vec3>() / pixels.pixels().len() as f32)
}

/// The ground as an OBJ with two materials. `trodden` tells where the second one, the path, lies. With `pictures` both have one of
/// [`write_earth`], every 3 m, and the path has the colour of the ground beside it at its edge.
fn write_ground(
    plants: &Path,
    name: &str,
    ground: &Ground,
    step: f32,
    pictures: Option<[&str; 2]>,
    trodden: impl Fn(Vec2) -> bool,
) -> Outcome<()> {
    let cells = (2.0 * ground.half / step).round() as usize;
    let side = 2.0 * ground.half / cells as f32;
    let place = |i: usize, j: usize| vec2(i as f32 * side - ground.half, j as f32 * side - ground.half);
    let mut obj = format!("mtllib {name}.mtl\n");
    for j in 0..=cells {
        for i in 0..=cells {
            let p = place(i, j);
            let v = ground.point(p, 0.0);
            let n = ground.normal(p);
            writeln!(obj, "v {:.3} {:.3} {:.3}\nvn {:.4} {:.4} {:.4}", v.x, v.y, v.z, n.x, n.y, n.z)?;
            if pictures.is_some() {
                writeln!(obj, "vt {:.4} {:.4}", p.x / 3.0, p.y / 3.0)?;
            }
        }
    }
    // The path has corners of its own, as a colour at its edge must not get into the ground beside it.
    let is_path = |i: usize, j: usize| i < cells && j < cells && trodden(place(i, j) + vec2(side, side) * 0.5);
    let mut own = vec![0; (cells + 1) * (cells + 1)];
    if let Some([grown, path]) = pictures {
        let edge = mean_of(&plants.join(GENERATED).join(grown))? / mean_of(&plants.join(GENERATED).join(path))?;
        let edge = edge.min(Vec3::ONE);
        let mut count = own.len();
        for j in 0..=cells {
            for i in 0..=cells {
                let around = [(1, 1), (0, 1), (1, 0), (0, 0)].map(|(x, y)| i >= x && j >= y && is_path(i - x, j - y));
                if !around.contains(&true) {
                    continue;
                }
                let v = ground.point(place(i, j), 0.0);
                let color = if around.contains(&false) { edge } else { Vec3::ONE };
                writeln!(obj, "v {:.3} {:.3} {:.3} {:.3} {:.3} {:.3}", v.x, v.y, v.z, color.x, color.y, color.z)?;
                count += 1;
                own[j * (cells + 1) + i] = count;
            }
        }
    }
    for (material, wanted) in [("grass", false), ("path", true)] {
        writeln!(obj, "usemtl {material}")?;
        for j in 0..cells {
            for i in 0..cells {
                if is_path(i, j) != wanted {
                    continue;
                }
                let at = j * (cells + 1) + i + 1;
                let [a, b, c, d] = [at, at + 1, at + cells + 2, at + cells + 1];
                if pictures.is_some() {
                    let [p, q, r, s] = [a, b, c, d].map(|at| if wanted { own[at - 1] } else { at });
                    writeln!(obj, "f {p}/{a}/{a} {s}/{d}/{d} {r}/{c}/{c}\nf {p}/{a}/{a} {r}/{c}/{c} {q}/{b}/{b}")?;
                    continue;
                }
                writeln!(obj, "f {a}//{a} {d}//{d} {c}//{c}\nf {a}//{a} {c}//{c} {b}//{b}")?;
            }
        }
    }
    let mtl = match pictures {
        None => "newmtl grass\nKd 0.055 0.085 0.022\nNs 1\nnewmtl path\nKd 0.19 0.13 0.075\nNs 1\n".to_string(),
        Some([grown, path]) => format!("newmtl grass\nKd 1 1 1\nmap_Kd {grown}\nNs 1\nnewmtl path\nKd 1 1 1\nmap_Kd {path}\nNs 1\n"),
    };
    write_if_new(&plants.join(GENERATED).join(format!("{name}.obj")), obj.as_bytes())?;
    write_if_new(&plants.join(GENERATED).join(format!("{name}.mtl")), mtl.as_bytes())
}

/// A ball of radius 1.
fn write_ball(plants: &Path) -> Outcome<()> {
    const AROUND: usize = 48;
    const DOWN: usize = 24;
    let mut obj = "mtllib ball.mtl\n".to_string();
    for j in 0..=DOWN {
        let (s, c) = (std::f32::consts::PI * j as f32 / DOWN as f32).sin_cos();
        for i in 0..AROUND {
            let (sa, ca) = (std::f32::consts::TAU * i as f32 / AROUND as f32).sin_cos();
            let n = vec3(s * ca, c, s * sa);
            writeln!(obj, "v {:.4} {:.4} {:.4}\nvn {:.4} {:.4} {:.4}", n.x, n.y, n.z, n.x, n.y, n.z)?;
        }
    }
    obj.push_str("usemtl ball\n");
    for j in 0..DOWN {
        for i in 0..AROUND {
            let a = j * AROUND + i + 1;
            let b = j * AROUND + (i + 1) % AROUND + 1;
            let [c, d] = [b + AROUND, a + AROUND];
            if j > 0 {
                writeln!(obj, "f {a}//{a} {b}//{b} {c}//{c}")?;
            }
            if j + 1 < DOWN {
                writeln!(obj, "f {a}//{a} {c}//{c} {d}//{d}")?;
            }
        }
    }
    write_if_new(&plants.join(GENERATED).join("ball.obj"), obj.as_bytes())?;
    write_if_new(&plants.join(GENERATED).join("ball.mtl"), b"newmtl ball\nKd 0.5 0.06 0.04\nNs 100\n")
}

/// Poly Haven keeps the holes of its leaves in a map of their own, and the importer cuts out by the alpha of
/// the colour map. This makes a copy of the model whose colour map has both, and gives its path.
fn with_holes(plants: &Path, name: &str) -> Outcome<String> {
    let from = plants.join(name);
    let gltf = format!("{name}_1k.gltf");
    let alpha_file = from.join("textures").join(format!("{name}_alpha_1k.png"));
    if !alpha_file.exists() {
        return Ok(format!("{name}/{gltf}"));
    }
    let to = plants.join(GENERATED).join(name);
    let colour = format!("{name}_diff_1k.jpg");
    let joined = format!("{name}_diff_alpha_1k.png");
    let text = std::fs::read_to_string(from.join(&gltf))?;
    if !text.contains(&colour) {
        return Err(format!("{gltf} does not name {colour}").into());
    }
    let text = text.replace(&colour, &joined);
    let mut model: serde_json::Value = serde_json::from_str(&text)?;
    for image in model["images"].as_array_mut().into_iter().flatten() {
        if image["uri"].as_str().is_some_and(|uri| uri.ends_with(&joined)) {
            image["mimeType"] = "image/png".into();
        }
    }
    write_if_new(&to.join(&gltf), &serde_json::to_vec(&model)?)?;
    let mut files = vec![format!("{name}.bin")];
    for entry in std::fs::read_dir(from.join("textures"))? {
        let file = entry?.file_name().to_string_lossy().into_owned();
        if file != colour && !file.ends_with("_alpha_1k.png") {
            files.push(format!("textures/{file}"));
        }
    }
    for file in files {
        write_if_new(&to.join(&file), &std::fs::read(from.join(&file))?)?;
    }
    let target = to.join("textures").join(&joined);
    if !target.exists() {
        let colour = image::open(from.join("textures").join(&colour))?.to_rgb8();
        let alpha = image::open(&alpha_file)?.to_luma8();
        if colour.dimensions() != alpha.dimensions() {
            return Err(format!("the alpha of {name} has another size than its colour").into());
        }
        let pixels = image::RgbaImage::from_fn(colour.width(), colour.height(), |x, y| {
            let c = colour.get_pixel(x, y).0;
            image::Rgba([c[0], c[1], c[2], alpha.get_pixel(x, y).0[0]])
        });
        pixels.save(target)?;
    }
    Ok(format!("{GENERATED}/{name}/{gltf}"))
}

/// One shape of a plant: a source, and how its model turns it.
#[derive(Clone, Copy)]
struct Shape {
    source: usize,
    stand: Affine3A,
}

/// Collects sources and places while a scene is made.
struct Maker<'a> {
    plants: &'a Path,
    service: &'a CookService,
    world: World,
}

impl Maker<'_> {
    fn source(&mut self, root: &Path, file: AssetPath) -> usize {
        self.world.sources.push(Source { root: root.to_path_buf(), file });
        self.world.sources.len() - 1
    }

    /// The shapes of a model: every node with a mesh, moved to the origin. `keep` picks them by name.
    fn shapes(&mut self, file: &str, keep: impl Fn(&str) -> bool) -> Outcome<Vec<Shape>> {
        let file = AssetPath::new(file);
        let outline = self.service.outline(&file)?;
        let mut whole: Vec<Affine3A> = vec![];
        let mut shapes = vec![];
        for node in &outline.nodes {
            let place = node.parent.map_or(Affine3A::IDENTITY, |parent| whole[parent]) * node.transform;
            whole.push(place);
            let Some(name) = node.mesh.map(|mesh| &outline.parts[mesh]) else { continue };
            if !keep(&node.name) {
                continue;
            }
            // The models lay their shapes side by side. Each one stands on its own origin.
            let mut stand = place;
            stand.translation = Default::default();
            let source = self.source(self.plants, file.with_part(name));
            shapes.push(Shape { source, stand });
        }
        if shapes.is_empty() {
            return Err(format!("{} has no shape that is wanted", file.as_str()).into());
        }
        Ok(shapes)
    }

    fn plant(&mut self, name: &str, keep: impl Fn(&str) -> bool) -> Outcome<Vec<Shape>> {
        let file = if name == "searsia_lucida" {
            format!("{name}/{name}.gltf")
        } else {
            with_holes(self.plants, name)?
        };
        self.shapes(&file, keep)
    }

    fn put(&mut self, shape: Shape, at: Vec3, turn: f32, scale: f32) {
        let outer = Affine3A::from_scale_rotation_translation(Vec3::splat(scale), Quat::from_rotation_y(turn), at);
        self.world.items.push(Item { source: shape.source, place: outer * shape.stand, casts_shadow: true });
    }

    /// Places `count` plants of some shapes where `free` allows, evenly with a little disorder. Where `thick`
    /// is low, fewer stand.
    #[allow(clippy::too_many_arguments)]
    fn scatter(
        &mut self,
        what: &'static str,
        rng: &mut Rng,
        ground: &Ground,
        shapes: &[Shape],
        count: usize,
        scale: [f32; 2],
        free: impl Fn(Vec2) -> bool,
    ) {
        let half = ground.half - 1.0;
        let mut placed = 0;
        let mut tries = 0;
        while placed < count && tries < count.saturating_mul(8) {
            tries += 1;
            let p = vec2(rng.range(-half, half), rng.range(-half, half));
            let thick = 0.65 + 0.35 * (p.x * 0.21).sin() * (p.y * 0.17).sin() + 0.2 * ((p.x - p.y) * 0.07).sin();
            if rng.unit() > thick || !free(p) {
                continue;
            }
            let shape = shapes[rng.below(shapes.len())];
            let turn = rng.range(0.0, std::f32::consts::TAU);
            self.put(shape, ground.point(p, 0.0), turn, rng.range(scale[0], scale[1]));
            placed += 1;
        }
        self.world.counts.push((what, placed));
    }

    fn ground(&mut self, name: &str) -> usize {
        let file = AssetPath::new(&format!("{GENERATED}/{name}.obj"));
        let source = self.source(self.plants, file);
        self.world.items.push(Item { source, place: Affine3A::IDENTITY, casts_shadow: true });
        source
    }
}

/// Clear noon in the open.
fn open_sky() -> Light {
    Light {
        name: "day".into(),
        sun: [44.0, 125.0],
        sun_lux: 100_000.0,
        sky: 0.5,
        ambient: vec3(1900.0, 2000.0, 2100.0),
        lamps: 0.0,
        sun_shadows: true,
        lamp_shadows: false,
        white: 5800.0,
        ev: Some(13.6),
        outside: None,
    }
}

fn empty(name: &'static str, light: Light) -> World {
    World {
        name,
        sources: vec![],
        items: vec![],
        growth: None,
        counts: vec![],
        lamps: vec![],
        light,
        room: None,
        light_probes: vec![],
        boxes: vec![],
        path: vec![],
        views: vec![],
        fov: 60.0,
        floor: None,
        ball: None,
    }
}

const MEADOW_SEED: u64 = 0x07A0_0001;
const FOREST_SEED: u64 = 0x07A0_0002;

/// A kind of plant with the look of `shape`: `on_a_metre` of them on a square metre in the quality `quality`, where it is painted
/// to the most.
fn kind(world: &World, shape: Shape, on_a_metre: f32, scale: f32, reach: f32) -> PlantKind3D {
    // Half of the places have one, so that `cinematic` has room for twice as many.
    let share = 0.5;
    let spacing = (share / on_a_metre).sqrt();
    PlantKind3D { asset: world.sources[shape.source].file.clone(), weight: share, spacing, scale, draw_distance: reach, ..Default::default() }
}

/// Paints `amount` of the plants everywhere, and takes them away along a line.
fn trodden(size: Vec3, amount: f32, along: impl Iterator<Item = Vec2>, wide: f32) -> String {
    let mut paint = PlantPaint::default();
    if amount < 1.0 {
        // So wide that its soft edge is far outside.
        paint.dab(size, 1.0, Vec2::ZERO, 1.0e5, amount, 1.0);
    }
    // Fewer and fewer towards the path, as where people walk now and then.
    let along: Vec<_> = along.collect();
    for (wider, share) in [(1.75, 0.6), (1.35, 0.3), (1.0, 0.0), (0.8, 0.0)] {
        for at in &along {
            paint.dab(size, 1.0, *at, wide * wider, amount * share, 1.0);
        }
    }
    paint.text()
}

/// `sparse` is the meadow as it was up to the tenth version: clumps of grass on a green floor, and most of that is seen. The other
/// one has a field of plants painted to the most.
pub fn meadow(plants: &Path, service: &CookService, sizes: Sizes, sparse: bool) -> Outcome<World> {
    let ground = Ground { half: 100.0, height: 2.2, hill: None };
    let name = if sparse { "meadow_sparse" } else { "meadow" };
    let file = if sparse { "meadow_ground" } else { "meadow_earth" };
    if !sparse {
        write_earth(plants, "earth_meadow.png", vec3(0.1, 0.065, 0.035), 0.62)?;
        write_earth(plants, "earth_path.png", vec3(0.17, 0.12, 0.07), 0.1)?;
    }
    let pictures = (!sparse).then_some(["earth_meadow.png", "earth_path.png"]);
    write_ground(plants, file, &ground, 1.0, pictures, |p| !sparse && (p.y - 8.0).abs() < 1.0 && p.x.abs() < 24.0)?;
    write_ball(plants)?;
    let mut make = Maker { plants, service, world: empty(name, open_sky()) };
    let mut rng = Rng::new(MEADOW_SEED);
    make.ground(file);

    let grass = make.plant("grass_medium_01", |name| !name.contains("tiny") && !name.contains("large"))?;
    let celandine = make.plant("celandine_01", |_| true)?;
    let dandelion = make.plant("dandelion_01", |_| true)?;
    let mut bushes = make.plant("shrub_02", |_| true)?;
    bushes.extend(make.plant("searsia_lucida", |_| true)?);
    let firs = make.plant("fir_sapling", |_| true)?;

    let ball_radius = 0.6;
    let lane = |p: Vec2| (p.y - 8.0).abs() < 0.8 && p.x.abs() < 24.0;
    if sparse {
        make.scatter("grass clumps", &mut rng, &ground, &grass, sizes.grass, [1.6, 2.6], |p| !lane(p));
        make.scatter("celandines", &mut rng, &ground, &celandine, sizes.flowers / 2, [1.2, 1.9], |p| !lane(p));
        make.scatter("dandelions", &mut rng, &ground, &dandelion, sizes.flowers - sizes.flowers / 2, [1.3, 2.0], |p| !lane(p));
        make.scatter("bushes", &mut rng, &ground, &bushes, 40, [0.7, 1.2], |p| p.length() > 9.0 && p.length() < 70.0);
    } else {
        let size = vec3(200.0, 12.0, 200.0);
        let painted = trodden(size, sizes.paint, (-96..=96).map(|at| vec2(at as f32 * 0.25, 8.0)), 1.0);
        let world = &make.world;
        let small = |shape: &Shape, on_a_metre, scale, reach| PlantKind3D { cast_shadows: false, ..kind(world, *shape, on_a_metre, scale, reach) };
        let mut kinds: Vec<_> = grass.iter().take(4).map(|shape| small(shape, 0.7, 1.9, 45.0)).collect();
        kinds.extend(celandine.iter().rev().take(3).map(|shape| small(shape, 0.35, 1.5, 55.0)));
        kinds.extend(dandelion.iter().rev().take(3).map(|shape| small(shape, 0.3, 1.6, 55.0)));
        // They hide who stands behind them, so they are the same in every quality.
        let bushes = make.world.sources.iter().filter(|source| source.file.as_str().contains("searsia"));
        kinds.extend(bushes.take(3).map(|source| PlantKind3D {
            asset: source.file.clone(),
            spacing: 14.0,
            weight: 0.25,
            scales_with_quality: false,
            ground_offset: -0.03,
            ..Default::default()
        }));
        kinds.iter_mut().for_each(|kind| kind.painted = painted.clone());
        let field = PlantField3D { size, blade_height: 0.4, painted, ..Default::default() };
        make.world.growth = Some(Growth { field, kinds });
    }
    for (at, place) in [[-34.0, -22.0], [28.0, -38.0], [46.0, 6.0], [-52.0, 18.0], [4.0, -60.0]].into_iter().enumerate()
    {
        make.put(firs[at % firs.len()], ground.point(place.into(), -0.1), at as f32 * 1.7, 7.0 + at as f32);
    }
    make.world.counts.push(("trees", 5));

    let ball = make.source(plants, AssetPath::new(&format!("{GENERATED}/ball.obj")));
    let place = Affine3A::from_scale(Vec3::splat(ball_radius));
    make.world.items.push(Item { source: ball, place, casts_shadow: true });
    make.world.ball = Some((make.world.items.len() - 1, ball_radius, ground));

    let key = |time, at: [f32; 2], above, to: [f32; 2], to_above| Key {
        time,
        from: ground.point(at.into(), above),
        to: ground.point(to.into(), to_above),
    };
    make.world.path = vec![
        key(0.0, [-16.0, 30.0], 1.7, [0.0, 0.0], 0.8),
        key(5.0, [-8.0, 22.0], 1.3, [2.0, 2.0], 0.6),
        key(10.0, [1.0, 16.0], 0.9, [6.0, 0.0], 0.6),
        key(15.0, [14.0, 22.0], 3.5, [0.0, -6.0], 0.5),
        key(20.0, [24.0, 52.0], 16.0, [-4.0, -12.0], 0.0),
    ];
    make.world.views = vec![("ground", 0.0), ("in_the_grass", 10.0), ("from_above", 20.0)];
    let places = [[-20.0, 20.0, -14.0, 60.0], [12.0, -6.0, 30.0, -40.0], [48.0, 30.0, 80.0, 10.0]];
    make.world.floor = Some((ground, places.map(|[x, z, to_x, to_z]| [vec2(x, z), vec2(to_x, to_z)]).into()));
    Ok(make.world)
}

/// The middle of the path through the forest.
fn trail(x: f32) -> f32 {
    26.0 * (x / 55.0).sin() + 8.0 * (x / 23.0).sin()
}

/// `sparse` is the forest as it was up to the tenth version. The other one has a floor of ferns, grass and what has fallen.
pub fn forest(plants: &Path, service: &CookService, sizes: Sizes, sparse: bool) -> Outcome<World> {
    let summit = vec2(70.0, -95.0);
    let ground = Ground { half: 250.0, height: 2.0, hill: Some((summit, 28.0, 45.0)) };
    let on_trail = |p: Vec2| (p.y - trail(p.x)).abs();
    let name = if sparse { "forest_sparse" } else { "forest" };
    let file = if sparse { "forest_ground" } else { "forest_earth" };
    if !sparse {
        write_earth(plants, "earth_forest.png", vec3(0.085, 0.052, 0.028), 0.42)?;
        write_earth(plants, "earth_path.png", vec3(0.17, 0.12, 0.07), 0.1)?;
    }
    let pictures = (!sparse).then_some(["earth_forest.png", "earth_path.png"]);
    write_ground(plants, file, &ground, 1.25, pictures, |p| on_trail(p) < 1.6)?;
    let mut make = Maker { plants, service, world: empty(name, open_sky()) };
    let mut rng = Rng::new(FOREST_SEED);
    make.ground(file);

    let firs = make.plant("fir_sapling", |_| true)?;
    let grass = make.plant("grass_medium_01", |name| name.contains("mid") || name.contains("tall"))?;
    let ferns = make.plant("fern_02", |_| true)?;
    let shrubs = make.plant("shrub_02", |_| true)?;

    // The tree whose crown the camera looks up into.
    let hero = vec2(-20.0, trail(-20.0) - 3.4);
    make.put(firs[0], ground.point(hero, -0.15), 0.4, 11.0);
    let clear = |p: Vec2| on_trail(p) > 3.2 && p.distance(summit) > 12.0 && p.distance(hero) > 4.5;
    make.scatter("trees besides the one looked up into", &mut rng, &ground, &firs, sizes.trees - 1, [4.5, 11.5], clear);
    if sparse {
        make.scatter("ferns", &mut rng, &ground, &ferns, sizes.ferns, [0.7, 1.4], |p| on_trail(p) > 2.0);
        make.scatter("shrubs", &mut rng, &ground, &shrubs, sizes.ferns / 10, [0.5, 1.1], |p| {
            on_trail(p) > 3.0 && p.distance(summit) > 8.0
        });
        make.scatter("grass clumps", &mut rng, &ground, &grass, sizes.forest_grass, [1.2, 2.2], |p| on_trail(p) > 1.5);
    } else {
        let bushes = make.plant("searsia_lucida", |name| name.contains("small") || name.contains("medium"));
        let bushes = bushes.or_else(|_| make.plant("searsia_lucida", |_| true))?;
        let size = vec3(500.0, 80.0, 500.0);
        let painted = trodden(size, sizes.paint, (-1000..=1000).map(|at| at as f32 * 0.25).map(|x| vec2(x, trail(x))), 1.7);
        let world = &make.world;
        let mut kinds: Vec<_> = ferns.iter().map(|shape| kind(world, *shape, 0.45, 1.1, 60.0)).collect();
        let small = |shape: &Shape| PlantKind3D { cast_shadows: false, ..kind(world, *shape, 0.8, 1.8, 40.0) };
        kinds.extend(grass.iter().take(3).map(small));
        kinds.extend(bushes.iter().rev().take(3).map(|shape| PlantKind3D {
            asset: world.sources[shape.source].file.clone(),
            spacing: 11.0,
            weight: 0.25,
            scale: 1.2,
            scales_with_quality: false,
            ground_offset: -0.03,
            ..Default::default()
        }));
        kinds.iter_mut().for_each(|kind| kind.painted = painted.clone());
        // Grass in the shade of trees is lower and has a green of its own on the brown floor.
        let (root, tip) = (Color::rgb(0.12, 0.15, 0.09), Color::rgb(0.265, 0.33, 0.195));
        let field = PlantField3D { size, spacing: 1.0, blade_height: 0.26, blades: 500.0, leaf_share: 0.5, root_color: root, tip_color: tip, painted, ..Default::default() };
        make.world.growth = Some(Growth { field, kinds });
    }

    let along = |time, x: f32| Key {
        time,
        from: ground.point(vec2(x, trail(x)), 1.7),
        to: ground.point(vec2(x + 9.0, trail(x + 9.0)), 1.9),
    };
    let under = |time, aside: f32| {
        let from = ground.point(hero + vec2(0.0, aside), 1.7);
        Key { time, from, to: from + vec3(0.8, 10.0, -1.2) }
    };
    let top = ground.point(summit, 9.0);
    make.world.path = vec![
        along(0.0, -70.0),
        along(4.0, -48.0),
        along(8.0, -26.0),
        under(10.0, 1.7),
        under(12.0, 1.5),
        Key { time: 16.0, from: ground.point(vec2(25.0, -50.0), 26.0), to: ground.point(vec2(0.0, 0.0), 4.0) },
        Key { time: 20.0, from: top, to: ground.point(vec2(-30.0, 30.0), 2.0) },
    ];
    make.world.views = vec![("along_the_path", 0.0), ("up_into_a_crown", 12.0), ("from_a_hill", 20.0)];
    let places = [[-60.0, 40.0, -50.0, 90.0], [20.0, 70.0, 60.0, 110.0], [-90.0, -70.0, -130.0, -100.0]];
    make.world.floor = Some((ground, places.map(|[x, z, to_x, to_z]| [vec2(x, z), vec2(to_x, to_z)]).into()));
    Ok(make.world)
}

pub fn street(project: &Path, service: &CookService) -> Outcome<World> {
    let mut show = Show::read(&project.join("show_full.json"))?;
    let at = show.lights.iter().position(|light| light.name == "day").ok_or("show_full.json has no day")?;
    let light = show.lights.swap_remove(at);
    let mut world = empty("street", light);
    for model in &show.models {
        if model.light.as_ref().is_some_and(|name| *name != world.light.name) {
            continue;
        }
        let file = AssetPath::new(&model.file);
        let places: Vec<Affine3A> = if model.places.is_empty() {
            vec![Affine3A::IDENTITY]
        } else {
            model.places.iter().map(|place| place.transform()).collect()
        };
        let mut inside: Vec<(AssetPath, Vec<Affine3A>)> = vec![];
        if model.parts {
            let outline = service.outline(&file)?;
            let mut at: Vec<Vec<Affine3A>> = vec![vec![]; outline.parts.len()];
            let mut whole: Vec<Affine3A> = vec![];
            for node in &outline.nodes {
                let place = node.parent.map_or(Affine3A::IDENTITY, |parent| whole[parent]) * node.transform;
                whole.push(place);
                if let Some(mesh) = node.mesh {
                    at[mesh].push(place);
                }
            }
            let used = outline.parts.iter().zip(at).filter(|(_, at)| !at.is_empty());
            inside.extend(used.map(|(name, at)| (file.with_part(name), at)));
        } else {
            inside.push((file, vec![Affine3A::IDENTITY]));
        }
        for (file, at) in inside {
            let source = world.sources.len();
            world.sources.push(Source { root: project.to_path_buf(), file });
            for outer in &places {
                let casts_shadow = !model.backdrop;
                world.items.extend(at.iter().map(|inner| Item { source, place: *outer * *inner, casts_shadow }));
            }
        }
    }
    world.counts.push(("instances of the Bistro", world.items.len()));
    let lit = |lamp: &&crate::show::Lamp| lamp.light.as_ref().is_none_or(|name| *name == world.light.name);
    world.lamps = show
        .lamps
        .iter()
        .filter(lit)
        .map(|lamp| {
            let mut gpu = lamp.gpu();
            gpu.color = gpu.color.map(|c| c * world.light.lamps);
            gpu.shadow = (world.light.lamp_shadows && lamp.shadows).into();
            gpu
        })
        .collect();
    world.counts.push(("lamps", world.lamps.len()));
    world.room = show.room;
    (world.light_probes, world.boxes) = (show.light_probes, show.boxes);
    let walk = show.walk.ok_or("show_full.json has no walk")?;
    let last = (walk.stops.len().max(2) - 1) as f32;
    world.path = walk
        .stops
        .iter()
        .enumerate()
        .map(|(number, stop)| Key { time: number as f32 / last * SECONDS, from: stop.at, to: stop.to })
        .collect();
    world.fov = walk.fov;
    world.views = vec![("down_the_street", 0.0), ("at_the_front", 8.0), ("inside", 20.0)];
    Ok(world)
}

impl World {
    /// The eye and the point it looks at, on a smooth curve through the keys.
    pub fn eye(&self, time: f32) -> (Vec3, Vec3) {
        let keys = &self.path;
        let last = keys.len() - 1;
        let at = keys.iter().rposition(|key| key.time <= time).unwrap_or(0).min(last - 1);
        let t = ((time - keys[at].time) / (keys[at + 1].time - keys[at].time)).clamp(0.0, 1.0);
        let of = |i: usize| keys[i.min(last)];
        let near = [of(at.saturating_sub(1)), of(at), of(at + 1), of(at + 2)];
        let mut from = curve(near.map(|key| key.from), t);
        // Before a steep way up the curve goes down first, which took the camera through the ferns.
        from.y = from.y.max(near[1].from.y.min(near[2].from.y));
        (from, curve(near.map(|key| key.to), t))
    }

    /// The light from everywhere when the eye is at a place.
    pub fn fill(&self, eye: Vec3) -> Fill {
        let light = &self.light;
        let inside = Fill { ambient: light.ambient, sky: light.sky, ev: light.ev.unwrap_or(13.0) };
        match (&self.room, light.outside) {
            (Some(room), Some(outside)) => inside.towards(outside, room.outside(eye)),
            _ => inside,
        }
    }

    /// Where the ball is at a time.
    pub fn ball_at(&self, time: f32) -> Option<(usize, Affine3A)> {
        let (item, radius, ground) = self.ball?;
        let x = -18.0 + 36.0 * time / SECONDS;
        let at = ground.point(vec2(x, 8.0), radius);
        let roll = Quat::from_rotation_z(-x / radius);
        Some((item, Affine3A::from_scale_rotation_translation(Vec3::splat(radius), roll, at)))
    }
}

/// Catmull-Rom from `b` to `c`.
fn curve([a, b, c, d]: [Vec3; 4], t: f32) -> Vec3 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * b + (c - a) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (3.0 * b - 3.0 * c + d - a) * t3)
}
