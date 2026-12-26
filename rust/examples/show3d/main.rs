//! Draws fixed views of a 3D project to PNG files and says what they cost.
//!
//! `show3d <project folder> <folder for the pictures> [vulkan] [show=show.json] [only=<camera, light or light_camera, several with commas>] [size=2560x1440] [samples=16]`
//!
//! The light of the light probes is kept in the project's cache, as in a game, and a start that is stopped or doesn't get to the
//! end of it leaves what it has for the next one. `anew` finds it from nothing and keeps none, to see how long it takes.
//!
//! `HORIZON_PRESET` is `low`, `balanced`, `high` or `sharp`, and `balanced` where it isn't set. The first line of the output names it.
//!
//! With `cook` it fills the cache and needs no GPU. The project folder has a `show.json`, which [`scene::Show`] describes. Everything else goes the way of a game:
//! models are cooked by `CookService` into the project's cache, their pages stream in, and every step of the
//! renderer's frame runs in its order.
//!
//! Each camera gives a lit picture and one with a colour for each cluster. The lit one is what a window shows once the
//! antialiasing has come to rest, with the bloom and the renderer's own exposure and tone map.
//! `error=0.1` allows shapes only that part of a pixel, so far levels can be held against nearly the source.
//!
//! With `light` the light before all of that is saved too, in cd/m² and as three floats for each pixel, the mean of
//! `samples` frames that differ by a part of a pixel. Each `region=` then says how bright it is.
//!
//! With `as_before` models are drawn as in all pictures and times of this program until 25 December 2026, which wasn't as in a game: no
//! light came through leaves, no glass was full, far leaves were coarser, and small ones without holes never went to the compute
//! rasteriser. The difference says what that makes in time.
//!
//! With `walk` it goes the show's walk instead, in every light or in the one that `only` names. The walk is the same
//! steps each time, so two runs can be compared: `walk_<light>_<backend>.csv` has the time and the triangles of each
//! step. `every=100` also saves a picture of each hundredth step.
//!
//! With `still=64` it draws as many frames of each camera as a window would, and says how much the picture changes
//! although nothing moves. `<light>_<camera>_swing.png` shows where. Each `region=plates:900,400,300,200` gets numbers of
//! its own, and with `film` its frames are saved too. `without=taa,memory,jitter,software,occlusion,noise,shadows,bloom,gtao,reflections`
//! leaves parts of the renderer out.
//!
//! With `moving=16` the camera walks past and turns, and as many frames are held against the best ones of the same moments,
//! see [`moving`]. That takes ten times as many frames.
//!
//! With `while=sun`, `while=things`, `while=both` or `while=lamps` it goes on drawing while they move, and each 30 frames it
//! says how far the picture is from the one of the same moment at rest, see [`shifting`]. `pace=0.005` is how many degrees the
//! sun goes in a frame.
//!
//! With `ways` it comes to each camera of the same light from every other one, and says how far the picture at rest is from
//! the one after a cut, see [`ways`].
//!
//! With `walk` as well as `while=` it goes the walk while they move, and with `while=nothing` in the same way without that. It
//! says how long the frames and their passes take, see [`busy`]. The same things move in the same way at each start.
//!
//! With `times=200` it draws as many frames of each camera as a window would, and says how long they and their steps take:
//! the middle one, and the one that only 1 % are slower than. All of them are in `times_*.csv`. It saves no pictures.
//!
//! With `trials=list.txt` it goes through settings of the switches that the engine has for what is being tried, in turns with
//! the first one, and says for each what it saves and how far its picture is from that of the first one, see [`turns`]. Together
//! with `walk` and `while=` each goes the walk. `steps=450` makes a walk shorter, in fewer and larger steps.
//!
//! With `wet=0.8` all of it is shown after rain, and what lies under a roof stays dry. `wet=1,0.7,0.5` has puddles too, which are
//! full with 1, and rain falls into them. See [`rain`].

mod busy;
mod moving;
mod rain;
mod scene;
mod shifting;
mod stage;
mod still;
mod trials;
mod turns;
#[allow(dead_code)]
mod volumes;
mod walk;
mod waters;
mod ways;

use std::path::{Path, PathBuf};
use std::time::Instant;

use glam::{Vec2, Vec3};
use horizon::graphics::ToneMap;

use scene::{Light, Show, exposure, view};
use stage::Stage;
use still::{Parts, Region};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

struct Options {
    project: PathBuf,
    pictures: PathBuf,
    vulkan: bool,
    cook: bool,
    walk: bool,
    ways: bool,
    every: Option<u32>,
    show: String,
    only: Option<String>,
    size: [u32; 2],
    samples: u32,
    still: Option<u32>,
    moving: Option<u32>,
    shifting: Option<String>,
    /// Degrees that the sun goes in a frame.
    pace: f32,
    /// How far, in pixels, a shape may be from the truth. A small one draws nearly the source.
    error: Option<f32>,
    times: Option<usize>,
    trials: Option<String>,
    steps: Option<u32>,
    /// How wet it is, how full puddles are, and how hard it rains.
    wet: Option<[f32; 3]>,
    regions: Vec<Region>,
    film: bool,
    light: bool,
    anew: bool,
    as_before: bool,
    parts: Parts,
}

fn options() -> Outcome<Options> {
    let mut args = std::env::args().skip(1);
    let mut folder = || args.next().map(PathBuf::from).ok_or("show3d <project folder> <folder for the pictures>");
    let mut options = Options {
        project: folder()?,
        pictures: folder()?,
        vulkan: false,
        cook: false,
        walk: false,
        ways: false,
        every: None,
        show: "show.json".into(),
        only: None,
        size: [2560, 1440],
        samples: 16,
        still: None,
        moving: None,
        shifting: None,
        pace: 0.005,
        error: None,
        times: None,
        trials: None,
        steps: None,
        wet: None,
        regions: vec![],
        film: false,
        light: false,
        anew: false,
        as_before: false,
        parts: Parts::default(),
    };
    for arg in args {
        match arg.split_once('=') {
            None if arg == "vulkan" => options.vulkan = true,
            None if arg == "cook" => options.cook = true,
            None if arg == "walk" => options.walk = true,
            None if arg == "ways" => options.ways = true,
            None if arg == "film" => options.film = true,
            None if arg == "light" => options.light = true,
            None if arg == "anew" => options.anew = true,
            None if arg == "as_before" => options.as_before = true,
            None if arg == "dx12" => options.vulkan = false,
            Some(("show", file)) => options.show = file.into(),
            Some(("only", name)) => options.only = Some(name.into()),
            Some(("every", count)) => options.every = Some(count.parse::<u32>()?.max(1)),
            Some(("still", count)) => options.still = Some(count.parse::<u32>()?.max(2)),
            Some(("moving", count)) => options.moving = Some(count.parse::<u32>()?.max(2)),
            Some(("while", what @ ("sun" | "things" | "both" | "lamps" | "nothing"))) => {
                options.shifting = Some(what.into())
            }
            Some(("pace", degrees)) => options.pace = degrees.parse()?,
            Some(("error", pixels)) => options.error = Some(pixels.parse()?),
            Some(("times", count)) => options.times = Some(count.parse::<usize>()?.max(2)),
            Some(("trials", file)) => options.trials = Some(file.into()),
            Some(("steps", count)) => options.steps = Some(count.parse::<u32>()?.max(100)),
            Some(("wet", share)) => {
                let mut parts = share.split(',').map(|part| part.parse::<f32>().map(|part| part.clamp(0.0, 1.0)));
                let mut next = || parts.next().unwrap_or(Ok(0.0));
                options.wet = Some([next()?, next()?, next()?]);
            }
            Some(("region", region)) => options.regions.push(Region::read(region)?),
            Some(("without", parts)) => options.parts = Parts::without(parts)?,
            Some(("samples", count)) => options.samples = count.parse::<u32>()?.max(1),
            Some(("size", size)) => {
                let (width, height) = size.split_once('x').ok_or("size=<width>x<height>")?;
                options.size = [width.parse()?, height.parse()?];
            }
            _ => return Err(format!("what is {arg}?").into()),
        }
    }
    if options.shifting.as_ref().is_some_and(|what| what == "nothing") && !options.walk {
        return Err("while=nothing goes with walk only".into());
    }
    Ok(options)
}

fn main() -> Outcome<()> {
    let options = options()?;
    horizon::render3d::trial::known()?;
    let (preset, _) = scene::preset()?;
    println!("the preset {preset}");
    let mut show = Show::read(&options.project.join(&options.show))?;
    if let (Some(walk), Some(steps)) = (&mut show.walk, options.steps) {
        walk.steps = steps;
    }
    std::fs::create_dir_all(&options.pictures)?;
    let trials = options.trials.as_deref().map(turns::read).transpose()?;
    let start = Instant::now();
    if options.cook {
        let kitchen = stage::Kitchen::new(&options.project, &show)?;
        for mesh in kitchen.parts.iter().map(|part| &part.cooked) {
            // Makes the BC7 file too.
            mesh.textures.iter().try_for_each(|texture| texture.load_bc7().map(drop))?;
        }
        println!("everything is cooked after {:.1} s", start.elapsed().as_secs_f32());
        return Ok(());
    }
    let mut stage = Stage::new(options.vulkan, &options.project, &show, options.anew, options.as_before)?;
    println!("{}: ready after {:.1} s", stage.name, start.elapsed().as_secs_f32());
    println!("{} triangles in all shapes, {} lamps", stage.shape_triangles(), show.lamps.len());
    if let Some(wet) = options.wet {
        let sum: Vec3 = show.cameras.iter().map(|shot| shot.from).sum();
        let middle = sum / show.cameras.len().max(1) as f32;
        stage.rain(wet, Vec2::new(middle.x, middle.z))?;
    }
    let wanted = |name: &str| options.only.as_ref().is_none_or(|only| only.split(',').any(|one| one == name));
    if options.walk {
        for light in show.lights.iter().filter(|light| wanted(&light.name)) {
            match (&options.shifting, &trials) {
                (Some(what), Some(list)) => {
                    let title = format!("{} walk_{}_{what}", stage.name.to_lowercase(), light.name);
                    let table = turns::turns::<Box<dyn std::error::Error>>(&title, list, |_, _| {
                        Ok((busy::busy(&mut stage, &show, light, &options, what)?, None))
                    })?;
                    print!("{table}");
                }
                (Some(what), None) => drop(busy::busy(&mut stage, &show, light, &options, what)?),
                (None, _) => walk(&mut stage, &show, light, &options)?,
            }
        }
        println!("{}", stage.memory());
        return Ok(());
    }
    for light in &show.lights {
        for camera in &show.cameras {
            let name = format!("{}_{}", light.name, camera.name);
            if !(wanted(&light.name) || wanted(&camera.name) || wanted(&name)) {
                continue;
            }
            if let Some(frames) = options.still {
                still::still(&mut stage, &name, camera, light, &options, frames)?;
                continue;
            }
            if let Some(frames) = options.moving {
                moving::moving(&mut stage, &name, camera, light, &options, frames)?;
                continue;
            }
            if let Some(what) = &options.shifting {
                shifting::shifting(&mut stage, &name, camera, light, &options, what)?;
                continue;
            }
            if options.ways {
                ways::ways(&mut stage, &name, &show.cameras, camera, light, &options)?;
                continue;
            }
            if let Some(list) = &trials {
                trials::trials(&mut stage, &name, camera, light, &options, list, options.times.unwrap_or(100))?;
                continue;
            }
            if let Some(frames) = options.times {
                times(&mut stage, &name, camera, light, &options, frames)?;
                continue;
            }
            let view = still::view_of(&stage, camera, light, &options);
            stage.look(view.clone(), light);
            options.parts.light(&mut stage);
            println!(
                "{} triangles in {} instances of {} meshes",
                stage.source_triangles(),
                stage.visible().count(),
                stage.mesh_count()
            );
            stage.settle()?;
            let ending = stage.name.to_lowercase();
            if options.light {
                bright(&mut stage, &name, &options)?;
            }
            stage.look(view, light);
            options.parts.light(&mut stage);
            stage.like_a_window(Some(options.parts));
            let mut picture = stage.shown()?;
            for _ in 1..still::SETTLE {
                picture = stage.shown()?;
            }
            stage.like_a_window(None);
            save(&options.pictures.join(format!("{name}_{ending}.png")), options.size, &picture)?;
            let shot = stage.clusters()?;
            save(
                &options.pictures.join(format!("clusters_{}_{ending}.png", camera.name)),
                options.size,
                &shot.picture,
            )?;
            let drawn = shot.drawn;
            println!(
                "{name}: {} clusters with {} triangles drawn, {} pages in memory, overflow {}, {} lamps lit, {} shadow pages",
                drawn.clusters,
                drawn.triangles,
                drawn.pages,
                drawn.overflow,
                stage.world.lights.len(),
                stage.shadow_pages()?
            );
            let [middle, slowest] = stage.still_ms()?;
            println!("  {middle:.2} ms from the start of a frame to its end, {slowest:.2} the slowest of 60");
            println!("  {}", stage.times()?);
        }
    }
    println!("{}", stage.memory());
    Ok(())
}

/// How long the frames of a still camera take, and each of their steps.
fn times(stage: &mut Stage, name: &str, shot: &scene::Shot, light: &Light, options: &Options, frames: usize) -> Outcome<()> {
    stage.look(still::view_of(stage, shot, light, options), light);
    stage.settle()?;
    stage.like_a_window(Some(options.parts));
    let stage::Times { in_a_row, whole, processor, closed, recording, timed, steps } = stage.frames_and_steps(frames)?;
    stage.like_a_window(None);
    let show = |name: &str, mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        let at = |share: usize| times.get(times.len().saturating_sub(1) * share / 100).copied().unwrap_or(f64::NAN);
        println!("time {name}: {:.3} {:.3}", at(50), at(99));
    };
    println!("{name}: {frames} frames, the middle one and the one that 1 % are slower than, in ms");
    let rest = |all: &[f64], part: &[f64]| all.iter().zip(part).map(|(all, part)| all - part).collect::<Vec<f64>>();
    let (closing, submitting, waiting) = (rest(&closed, &recording), rest(&processor, &recording), rest(&whole, &processor));
    // The frames one by one, to see what the slow ones have in common. The steps are of other frames than the first columns, and each
    // of the three kinds of frames was drawn by itself. "whole frame with steps" is of the frames whose steps follow a few lines below.
    let mut lines = String::from("frame,frame to frame,whole frame,recording,closing,handing over,waiting for the card,whole frame with steps");
    steps.iter().for_each(|(step, _)| lines += &format!(",{step}"));
    for frame in 0..frames {
        lines += &format!("\n{frame}");
        for times in [&in_a_row, &whole, &recording, &closing, &submitting, &waiting, &timed] {
            lines += &format!(",{:.3}", times.get(frame).copied().unwrap_or(f64::NAN));
        }
        steps.iter().for_each(|(_, times)| lines += &format!(",{:.4}", times.get(frame).copied().unwrap_or(f32::NAN)));
    }
    std::fs::write(options.pictures.join(format!("times_{name}_{}.csv", stage.name.to_lowercase())), lines + "\n")?;
    show("frame to frame", in_a_row);
    show("whole frame", whole);
    show("processor", processor);
    show("processor: recording", recording);
    show("processor: handing over", submitting);
    show("processor: handing over, closing the commands", closing);
    show("waiting for the card", waiting);
    let count = steps.iter().map(|(_, times)| times.len()).max().unwrap_or(0);
    let every = steps.iter().filter(|(step, times)| times.len() == count && !stage::is_piece(step));
    let sum = |frame: usize| every.clone().map(|(_, times)| f64::from(times[frame])).sum();
    show("all steps on the GPU", (0..count).map(sum).collect());
    for (step, times) in steps {
        show(step, times.into_iter().map(f64::from).collect());
    }
    print!("{}", stage.light_counts());
    Ok(())
}

/// Goes the show's walk in one light.
fn walk(stage: &mut Stage, show: &Show, light: &Light, options: &Options) -> Outcome<()> {
    let walk = show.walk.as_ref().ok_or("the show has no walk")?;
    let way = walk.way();
    let eye = |step: u32| way.eye(step as f32 / walk.steps.max(1) as f32).ok_or("the walk goes nowhere");
    let look = |step: u32| eye(step).map(|eye| view(eye.at, eye.to, walk.fov, options.size));
    stage.look(look(0)?, light);
    stage.settle()?;
    let ending = stage.name.to_lowercase();
    let mut lines = String::from("step,ms,clusters,triangles,pages,missing,overflow,probes_left,probe_faces\n");
    let mut times = vec![];
    let mut most = stage::Drawn::default();
    // Light probes are drawn again when what they saw has changed, and nothing changes on a walk.
    let (mut marked, mut faces) = (0, 0);
    for step in 0..=walk.steps {
        let (fill, ms) = stage.step(look(step)?, light)?;
        let drawn = stage.drawn()?;
        let [_, probes_left, probe_faces] = stage.light_probes();
        (marked, faces) = (marked + u32::from(probes_left > 0), faces + probe_faces);
        lines += &format!(
            "{step},{ms:.3},{},{},{},{},{},{probes_left},{probe_faces}\n",
            drawn.clusters, drawn.triangles, drawn.pages, drawn.missing, drawn.overflow
        );
        times.push(ms);
        most.clusters = most.clusters.max(drawn.clusters);
        most.triangles = most.triangles.max(drawn.triangles);
        most.missing = most.missing.max(drawn.missing);
        most.overflow |= drawn.overflow;
        if options.every.is_some_and(|every| step % every == 0) {
            let picture = lit(stage, exposure(fill.ev), light.balance(), 1)?;
            let name = format!("walk_{}_{step:04}_{ending}.png", light.name);
            save(&options.pictures.join(name), options.size, &picture)?;
        }
    }
    std::fs::write(options.pictures.join(format!("walk_{}_{ending}.csv", light.name)), lines)?;
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share) as usize];
    println!(
        "walk_{}: {:.1} m in {} steps, {:.2} ms in the mean, {:.2} the middle, {:.2} for 95 of 100, {:.2} the slowest",
        light.name,
        way.length(),
        walk.steps,
        times.iter().sum::<f64>() / times.len() as f64,
        at(0.5),
        at(0.95),
        at(1.0)
    );
    println!(
        "  at most {} clusters with {} triangles, {} pages missing, overflow {}",
        most.clusters, most.triangles, most.missing, most.overflow
    );
    println!("  light probes were marked in {marked} steps, {faces} faces of them were drawn");
    Ok(())
}

/// The light of a picture before antialiasing, bloom, exposure and tone map.
fn bright(stage: &mut Stage, name: &str, options: &Options) -> Outcome<()> {
    let mut sum = vec![Vec3::ZERO; (options.size[0] * options.size[1]) as usize];
    for sample in 0..options.samples {
        let light = stage.shoot([halton(sample + 1, 2) - 0.5, halton(sample + 1, 3) - 0.5])?;
        sum.iter_mut().zip(light).for_each(|(sum, light)| *sum += light / options.samples as f32);
    }
    for region in &options.regions {
        let (mean, count) = region.pixels(options.size).fold((Vec3::ZERO, 0), |(all, count), at| (all + sum[at], count + 1));
        let mean = mean / count.max(1) as f32;
        println!("  {:<14} {:.0} cd/m², {mean:.0}", region.name, mean.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
    }
    std::fs::write(options.pictures.join(format!("{name}.light")), bytemuck::cast_slice(&sum))?;
    Ok(())
}

/// The mean of `samples` pictures in display values. Without an exposure the first of them decides.
fn lit(stage: &mut Stage, exposure: Option<f32>, balance: Vec3, samples: u32) -> Outcome<Vec<[u8; 4]>> {
    let mut exposure = exposure;
    let mut sum: Vec<Vec3> = vec![];
    for sample in 0..samples {
        let hdr = stage.shoot([halton(sample + 1, 2) - 0.5, halton(sample + 1, 3) - 0.5])?;
        let exposure = *exposure.get_or_insert_with(|| {
            let light = |c: &Vec3| f64::from(c.dot(Vec3::new(0.2126, 0.7152, 0.0722)).max(1e-3).ln());
            let mean = (hdr.iter().map(light).sum::<f64>() / hdr.len() as f64).exp() as f32;
            println!("  {mean:.1} cd/m² in the middle, which is {:.1} EV", (mean / 0.125).log2());
            0.18 / mean
        });
        sum.resize(hdr.len(), Vec3::ZERO);
        for (sum, light) in sum.iter_mut().zip(&hdr) {
            *sum += ToneMap::Agx.apply_linear(*light * balance * exposure).clamp(Vec3::ZERO, Vec3::ONE);
        }
    }
    let byte = |v: f32| (v / samples as f32 * 255.0 + 0.5) as u8;
    Ok(sum.iter().map(|c| [byte(c.x), byte(c.y), byte(c.z), 255]).collect())
}

/// Evenly spread numbers from 0 to 1.
fn halton(mut index: u32, base: u32) -> f32 {
    let (mut part, mut sum) = (1.0, 0.0);
    while index > 0 {
        part /= base as f32;
        sum += part * (index % base) as f32;
        index /= base;
    }
    sum
}

fn save(path: &Path, [width, height]: [u32; 2], pixels: &[[u8; 4]]) -> Outcome<()> {
    let color = image::ExtendedColorType::Rgba8;
    image::save_buffer(path, bytemuck::cast_slice(pixels), width, height, color)?;
    println!("{}", path.display());
    Ok(())
}
