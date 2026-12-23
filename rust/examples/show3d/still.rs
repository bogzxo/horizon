//! How still the picture stands when nothing moves, drawn as a window draws it: with the jitter, the antialiasing and
//! the raster it would have. A single picture can't show a flicker, so this looks at many frames in a row.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use horizon::render3d::View3D;
use horizon::render3d::nanite::gpu::SUN_SHADOWS;

use crate::scene::{Light, Shot};
use crate::stage::{Bin, Stage};
use crate::{Options, Outcome, save};

/// Frames for the antialiasing to come to rest. It counts up to 40 of them, and what it began with has to fade.
const SETTLE: u32 = 200;
/// Steps of 255 from which on a change of one pixel is easy to see.
pub const SEEN: u8 = 8;

/// A part of the picture, in pixels from its upper left corner.
#[derive(Clone, Debug)]
pub struct Region {
    pub name: String,
    pub at: [u32; 2],
    pub size: [u32; 2],
}

impl Region {
    /// `name:x,y,width,height`
    pub fn read(text: &str) -> Outcome<Self> {
        let (name, numbers) = text.split_once(':').ok_or("region=<name>:<x>,<y>,<width>,<height>")?;
        let numbers = numbers.split(',').map(str::parse).collect::<Result<Vec<u32>, _>>()?;
        let [x, y, width, height] = numbers[..] else { return Err("a region has four numbers".into()) };
        Ok(Self { name: name.into(), at: [x, y], size: [width, height] })
    }

    fn pixels(&self, [width, height]: [u32; 2]) -> impl Iterator<Item = usize> + use<> {
        let [left, top] = self.at;
        let [right, bottom] = [(left + self.size[0]).min(width), (top + self.size[1]).min(height)];
        (top..bottom).flat_map(move |y| (left..right).map(move |x| (y * width + x) as usize))
    }
}

/// What to leave out, to see what a flicker comes from.
#[derive(Clone, Copy, Debug)]
pub struct Parts {
    pub taa: bool,
    /// See `Settings3D::taa_memory`.
    pub memory: bool,
    pub jitter: bool,
    pub software: bool,
    pub occlusion: bool,
    /// The noise of the shadows changes with the frame.
    pub noise: bool,
    pub shadows: bool,
    pub bloom: bool,
    pub gtao: bool,
    pub reflections: bool,
}

impl Default for Parts {
    fn default() -> Self {
        Self {
            taa: true,
            memory: false,
            jitter: true,
            software: true,
            occlusion: true,
            noise: true,
            shadows: true,
            bloom: true,
            gtao: true,
            reflections: true,
        }
    }
}

impl Parts {
    /// `without=jitter,noise`
    pub fn without(names: &str) -> Outcome<Self> {
        let mut parts = Self::default();
        for name in names.split(',') {
            let part = match name {
                "taa" => &mut parts.taa,
                "jitter" => &mut parts.jitter,
                "software" => &mut parts.software,
                "occlusion" => &mut parts.occlusion,
                "noise" => &mut parts.noise,
                "shadows" => &mut parts.shadows,
                "bloom" => &mut parts.bloom,
                "gtao" => &mut parts.gtao,
                "reflections" => &mut parts.reflections,
                _ => return Err(format!("there is no {name} to leave out").into()),
            };
            *part = false;
        }
        Ok(parts)
    }

    /// `with=memory`, for what is off by itself.
    pub fn with(mut self, names: &str) -> Outcome<Self> {
        for name in names.split(',') {
            match name {
                "memory" => self.memory = true,
                _ => return Err(format!("there is no {name} to add").into()),
            }
        }
        Ok(self)
    }
}

/// Black where nothing changes, then blue, red and yellow, and white from 64 steps on.
pub fn color(swing: u8) -> [u8; 4] {
    let ramp = |v: u32, from: u32| (v.saturating_sub(from) * 4).min(255) as u8;
    let v = u32::from(swing) * 4;
    [ramp(v, 32), ramp(v, 128), if v < 128 { ramp(v, 0) / 2 } else { ramp(v, 192) }, 255]
}

/// The darkest and the brightest value of each channel of a pixel, in steps of 255.
struct Swing {
    least: Vec<[u8; 3]>,
    most: Vec<[u8; 3]>,
}

impl Swing {
    fn add(&mut self, picture: &[[u8; 4]]) {
        self.least.resize(picture.len(), [255; 3]);
        self.most.resize(picture.len(), [0; 3]);
        for ((least, most), now) in self.least.iter_mut().zip(&mut self.most).zip(picture) {
            for channel in 0..3 {
                least[channel] = least[channel].min(now[channel]);
                most[channel] = most[channel].max(now[channel]);
            }
        }
    }

    fn of(&self, pixel: usize) -> u8 {
        (0..3).map(|channel| self.most[pixel][channel] - self.least[pixel][channel]).max().unwrap_or(0)
    }

    fn picture(&self) -> Vec<[u8; 4]> {
        (0..self.least.len()).map(|pixel| color(self.of(pixel))).collect()
    }

    fn sum(&self, pixels: impl Iterator<Item = usize>) -> String {
        let mut swings: Vec<u8> = pixels.map(|pixel| self.of(pixel)).collect();
        swings.sort_unstable();
        let count = swings.len().max(1) as f64;
        let mean = swings.iter().map(|v| f64::from(*v)).sum::<f64>() / count;
        let seen = swings.iter().filter(|v| **v >= SEEN).count() as f64 / count * 100.0;
        let at = |share: f64| swings.get((share * (count - 1.0)) as usize).copied().unwrap_or(0);
        format!(
            "{mean:.2} in the mean, {} for 99 of 100, {} the most, {seen:.2} % by {SEEN} or more",
            at(0.99),
            at(1.0)
        )
    }
}

type Lists = BTreeMap<(u32, u32), Bin>;

/// The view of a shot without the parts that are left out, with the exposure that the light has there.
pub fn view_of(stage: &Stage, shot: &Shot, light: &Light, options: &Options) -> View3D {
    let parts = options.parts;
    let mut view: View3D = shot.view(options.size);
    let fill = stage.fill(view.camera.position, light);
    let ev = fill.ev + shot.ev;
    let settings = &mut view.settings;
    settings.taa = parts.taa;
    settings.taa_memory = parts.memory;
    settings.occlusion_culling = parts.occlusion;
    settings.bloom = parts.bloom;
    settings.gtao = parts.gtao;
    settings.reflections = parts.reflections;
    settings.bloom_intensity = 0.05;
    settings.auto_exposure = ev.is_nan();
    settings.white_temperature = light.white;
    if !ev.is_nan() {
        settings.exposure_ev100 = ev + (1.2f32 * 0.18 / 0.125).log2();
    }
    view
}

pub fn still(stage: &mut Stage, name: &str, shot: &Shot, light: &Light, options: &Options, frames: u32) -> Outcome<()> {
    let parts = options.parts;
    let view = view_of(stage, shot, light, options);
    let look = |stage: &mut Stage| {
        stage.look(view.clone(), light);
        if !parts.shadows {
            stage.world.lights.iter_mut().for_each(|lamp| lamp.shadow = 0);
            stage.world.environment.flags &= !SUN_SHADOWS;
        }
    };
    look(stage);
    stage.settle()?;
    // The camera jumps here once more, with everything loaded. What came before had no jitter, and the antialiasing would
    // need seconds to forget it.
    look(stage);
    stage.like_a_window(Some(parts));
    for _ in 0..SETTLE {
        stage.shown()?;
    }

    let mut swing = Swing { least: vec![], most: vec![] };
    let mut steps = vec![0u64; options.regions.len() + 1];
    let mut last: Vec<[u8; 4]> = vec![];
    let mut lists: Vec<Lists> = vec![];
    let whole = Region { name: "all of it".into(), at: [0; 2], size: options.size };
    let regions: Vec<&Region> = options.regions.iter().chain([&whole]).collect();
    let folder = options.pictures.join(name);
    let mut counts = String::from("frame,clusters,opaque,masked,software,shadow_table");
    regions.iter().for_each(|region| counts += &format!(",{}", region.name));
    counts.push('\n');
    let mut tables = BTreeSet::new();
    for frame in 0..frames {
        let picture = stage.shown()?;
        swing.add(&picture);
        for (steps, region) in steps.iter_mut().zip(&regions) {
            if !last.is_empty() {
                let step = |pixel: usize| u64::from(picture[pixel][1].abs_diff(last[pixel][1]));
                *steps += region.pixels(options.size).map(step).sum::<u64>();
            }
        }
        for region in options.regions.iter().filter(|_| options.film) {
            std::fs::create_dir_all(&folder)?;
            film(&folder, region, frame, options.size, &picture)?;
        }
        let list = stage.list()?;
        let of = |bin: Bin| list.values().filter(|b| **b == bin).count();
        let table = stage.shadow_table_print()?;
        tables.insert(table);
        counts += &format!(
            "{frame},{},{},{},{},{table:08x}",
            list.len(),
            of(Bin::Opaque),
            of(Bin::Masked),
            of(Bin::Software)
        );
        for region in &regions {
            let sum = |sum: u64, pixel: usize| sum + picture[pixel].iter().take(3).map(|v| u64::from(*v)).sum::<u64>();
            let pixels = region.pixels(options.size).count().max(1);
            counts += &format!(",{:.3}", region.pixels(options.size).fold(0, sum) as f64 / (3 * pixels) as f64);
        }
        counts.push('\n');
        lists.push(list);
        if frame + 1 == frames {
            save(&options.pictures.join(format!("{name}_last.png")), options.size, &picture)?;
        }
        last = picture;
    }
    stage.like_a_window(None);

    println!("{name}: {frames} frames of a still camera, {parts:?}");
    for (region, steps) in regions.iter().zip(&steps) {
        let pixels = region.pixels(options.size).count().max(1) as f64;
        println!(
            "  {:<14} swings by {}. {:.3} from frame to frame",
            region.name,
            swing.sum(region.pixels(options.size)),
            *steps as f64 / pixels / f64::from(frames.max(2) - 1)
        );
    }
    println!("  {} different shadow tables", tables.len());
    std::fs::write(options.pictures.join(format!("{name}_counts.csv")), counts)?;
    save(&options.pictures.join(format!("{name}_swing.png")), options.size, &swing.picture())?;
    changes(stage, &lists, &options.pictures.join(format!("{name}_changes.csv")))
}

/// Which clusters come and go, and which change between the rasters.
fn changes(stage: &Stage, lists: &[Lists], file: &Path) -> Outcome<()> {
    let counts: Vec<usize> = lists.iter().map(BTreeMap::len).collect();
    println!("  clusters by frame {counts:?}");
    let again = lists.iter().zip(lists.iter().skip(8)).filter(|(a, b)| a == b).count();
    println!("  {again} of {} lists are the one of 8 frames before", lists.len().saturating_sub(8));
    let all: BTreeSet<(u32, u32)> = lists.iter().flat_map(|list| list.keys().copied()).collect();
    let mut lines = String::from("mesh,instance,cluster,frames_there,frames_software\n");
    let (mut come, mut turn) = (0, 0);
    let mut by_mesh: BTreeMap<&str, usize> = BTreeMap::new();
    for key in &all {
        let there = lists.iter().filter(|list| list.contains_key(key)).count();
        let software = lists.iter().filter(|list| list.get(key) == Some(&Bin::Software)).count();
        let comes = there < lists.len();
        let turns = software != 0 && software != there;
        if !comes && !turns {
            continue;
        }
        come += usize::from(comes);
        turn += usize::from(turns);
        let mesh = stage.name_of(key.0);
        *by_mesh.entry(mesh).or_default() += 1;
        lines += &format!("{mesh},{},{},{there},{software}\n", key.0, key.1);
    }
    println!("  {} clusters in any frame, {come} come and go, {turn} change the raster", all.len());
    let mut by_mesh: Vec<_> = by_mesh.into_iter().collect();
    by_mesh.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    println!("  most in {:?}", &by_mesh[..by_mesh.len().min(8)]);
    std::fs::write(file, lines)?;
    Ok(())
}

/// One region of one frame, for a film.
fn film(folder: &Path, region: &Region, frame: u32, [width, height]: [u32; 2], picture: &[[u8; 4]]) -> Outcome<()> {
    let size = [region.size[0].min(width - region.at[0]), region.size[1].min(height - region.at[1])];
    let pixels: Vec<[u8; 4]> = region.pixels([width, height]).map(|pixel| picture[pixel]).collect();
    let file = folder.join(format!("{}_{frame:03}.png", region.name));
    image::save_buffer(file, bytemuck::cast_slice(&pixels), size[0], size[1], image::ExtendedColorType::Rgba8)?;
    Ok(())
}
