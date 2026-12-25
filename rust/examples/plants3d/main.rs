//! Test scenes with plants for the foliage plan (section 6): a meadow and a forest with plants that are painted to the most, both
//! again as they were up to the tenth version with far fewer of them, and the Bistro street, each with a camera path of 20 seconds.
//!
//! `cargo run --release --example plants3d --features nanite -- <command> plants=<folder> out=<folder> [...]`
//!
//! Commands: `report` draws the path and writes `report_<scene>.txt`, and a picture of each view. `pictures`
//! writes only the pictures. `check` draws each view twice and fails if a pixel differs. `steps` looks for a step
//! that shows when the detail changes under a moving camera, and fails if there is one. `floor` counts how much of the floor is
//! seen between the plants from the height of a player's eyes, ahead, 45 degrees down and straight down, and fails with the preset
//! `cinematic` if it is more than 5, 5 and 10 % or if a list of the card was too short. `levels` needs no GPU and says
//! what each shape costs at which distance, or each model of `model=<file>`, where `#` and a name pick a part. `film` makes a
//! film of the path, 60 pictures a second, with `ffmpeg=<the program>`. With `still=<the name of a view>` the camera stays there
//! and only the wind goes on.
//!
//! With `trials=list.txt` a `report` is a table instead: what settings of the engine's switches save on the path, each in turns
//! with the first one of the list, and how far the picture of the first view is from that one's, see [`turns`].
//!
//! Settings: `bare` for a report without pictures, `scene=meadow|forest|meadow_sparse|forest_sparse|street|all`, `project=<the Bistro show folder>` for the street,
//! `size=2560x1440`, `frames=1200`, `wind=0.4` from 0 to 1, `stiff` for plants that no wind can bend, `gi=sky|probes` (without it, probes if the show has boxes of them),
//! `preset=low|balanced|high|cinematic|sharp` (also as `HORIZON_PRESET`), `parts` for the parts of a tree near by, `vulkan`,
//! `software=24` for the pixels up to which the compute raster draws a cluster, and the sizes `grass=`, `flowers=`, `trees=`, `forest_grass=`, `ferns=`. `paint=0.5` paints the
//! dense scenes to half everywhere instead of to the most. The
//! folders can also be `PLANTS3D_PLANTS` and `PLANTS3D_PROJECT`.
//!
//! Without a preset `floor` goes through all four, and writes a picture of each place with the time of a frame and the number of plants.
//!
//! A report has plants that sway in a breeze of 0.4, as a game has, and says so in its first line. Reports from before
//! 25 December 2026 are of stiff plants, which cost less. The other commands compare pictures or look at shapes, so
//! their plants are stiff unless `wind=` or `sways` is given.
//!
//! A report is drawn with the preset `balanced`, as most games are, and says so in its first line. Reports from before the
//! second build of the tenth without a preset were drawn with `sharp`, which has more room and no budget. The other commands
//! use `sharp` unless another one is given, since a budget would change the shapes between two pictures.
//!
//! The plants are not part of the repository. The plants folder holds, from Poly Haven (CC0), at 1k:
//! grass_medium_01, celandine_01, dandelion_01, fern_02, shrub_02 and fir_sapling, each as glTF in its own
//! folder, the alpha maps of the first five as `textures/<name>_alpha_1k.png`, and searsia_lucida. The program
//! writes `generated/` in it.

#[cfg(feature = "nanite")]
mod report;
#[cfg(feature = "nanite")]
mod show;
#[cfg(feature = "nanite")]
mod stage;
#[cfg(feature = "nanite")]
#[path = "../show3d/turns.rs"]
mod turns;
#[cfg(feature = "nanite")]
#[path = "../show3d/volumes.rs"]
#[allow(dead_code)]
mod volumes;
#[cfg(feature = "nanite")]
mod world;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

#[cfg(not(feature = "nanite"))]
fn main() -> Outcome<()> {
    Err("plants3d needs the 3D renderer: add --features nanite".into())
}

#[cfg(feature = "nanite")]
fn main() -> Outcome<()> {
    run::main()
}

#[cfg(feature = "nanite")]
mod run {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use glam::{Vec2, Vec3};
    use horizon::assets3d::{AssetPath, CookService, CookState, MeshSource};
    use horizon::core::threading::WorkScheduler;
    use horizon::render3d::nanite::CookOptions;
    use horizon::render3d::nanite::gpu::CLUSTER_BRICKS;

    use crate::Outcome;
    use crate::stage::{Frame, Options, Stage};
    use crate::turns::{Trial, turns};
    use crate::world::{self, SECONDS, Sizes, Source, World};

    /// What the wind of a report is without `wind=`, 6 to 7 metres a second.
    const BREEZE: f32 = 0.4;

    #[derive(Debug, PartialEq)]
    enum Command {
        Report,
        Pictures,
        Check,
        Steps,
        Floor,
        Levels,
        Film,
    }

    struct Settings {
        command: Command,
        plants: Option<PathBuf>,
        project: Option<PathBuf>,
        out: PathBuf,
        scene: String,
        frames: u32,
        bare: bool,
        trials: Option<String>,
        ffmpeg: PathBuf,
        still: Option<String>,
        models: Vec<String>,
        options: Options,
        sizes: Sizes,
    }

    fn settings(mut args: impl Iterator<Item = String>) -> Outcome<Settings> {
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let command = match args.next().as_deref() {
            Some("report") => Command::Report,
            Some("pictures") => Command::Pictures,
            Some("check") => Command::Check,
            Some("steps") => Command::Steps,
            Some("floor") => Command::Floor,
            Some("levels") => Command::Levels,
            Some("film") => Command::Film,
            _ => return Err("plants3d report|pictures|check|steps|floor|levels|film plants=<folder>|model=<file> [project=<folder>] out=<folder>".into()),
        };
        let mut settings = Settings {
            command,
            plants: folder("PLANTS3D_PLANTS"),
            project: folder("PLANTS3D_PROJECT"),
            out: "plants3d_out".into(),
            scene: "all".into(),
            frames: 1200,
            bare: false,
            trials: None,
            ffmpeg: "ffmpeg".into(),
            still: None,
            models: vec![],
            options: Options {
                vulkan: false,
                size: [2560, 1440],
                probes: None,
                preset: String::new(),
                parts: false,
                software: None,
                wind: 0.0,
                sways: false,
            },
            sizes: Sizes::default(),
        };
        let (mut wind, mut sways) = (None, None);
        let mut preset = std::env::var("HORIZON_PRESET").ok();
        for arg in args {
            match arg.split_once('=') {
                None if arg == "vulkan" => settings.options.vulkan = true,
                None if arg == "sways" => sways = Some(true),
                None if arg == "stiff" => sways = Some(false),
                None if arg == "bare" => settings.bare = true,
                None if arg == "parts" => settings.options.parts = true,
                Some(("trials", file)) => settings.trials = Some(file.into()),
                Some(("ffmpeg", path)) => settings.ffmpeg = path.into(),
                Some(("still", view)) => settings.still = Some(view.into()),
                Some(("preset", name)) => preset = Some(name.into()),
                Some(("software", pixels)) => settings.options.software = Some(pixels.parse()?),
                Some(("plants", path)) => settings.plants = Some(path.into()),
                Some(("project", path)) => settings.project = Some(path.into()),
                Some(("model", path)) => settings.models.push(path.into()),
                Some(("out", path)) => settings.out = path.into(),
                Some(("scene", name)) if ["meadow", "forest", "meadow_sparse", "forest_sparse", "street", "all"].contains(&name) => {
                    settings.scene = name.into();
                }
                Some(("frames", count)) => settings.frames = count.parse::<u32>()?.max(2),
                Some(("wind", strength)) => wind = Some(strength.parse()?),
                Some(("gi", "sky")) => settings.options.probes = Some(false),
                Some(("gi", "probes")) => settings.options.probes = Some(true),
                Some(("size", size)) => {
                    let (width, height) = size.split_once('x').ok_or("size=<width>x<height>")?;
                    settings.options.size = [width.parse()?, height.parse()?];
                }
                Some(("grass", count)) => settings.sizes.grass = count.parse()?,
                Some(("flowers", count)) => settings.sizes.flowers = count.parse()?,
                Some(("trees", count)) => settings.sizes.trees = count.parse::<usize>()?.max(1),
                Some(("forest_grass", count)) => settings.sizes.forest_grass = count.parse()?,
                Some(("ferns", count)) => settings.sizes.ferns = count.parse()?,
                Some(("paint", amount)) => settings.sizes.paint = amount.parse::<f32>()?.clamp(0.0, 1.0),
                _ => return Err(format!("what is {arg}?").into()),
            }
        }
        let sways = sways.unwrap_or(wind.is_some() || matches!(settings.command, Command::Report | Command::Floor | Command::Film));
        settings.options.sways = sways;
        let usual = match settings.command {
            Command::Report => "balanced",
            // All of them.
            Command::Floor => "",
            _ => "sharp",
        };
        settings.options.preset = preset.unwrap_or_else(|| usual.into());
        settings.options.wind = wind.unwrap_or(if sways { BREEZE } else { 0.0 });
        Ok(settings)
    }

    fn make(name: &str, settings: &Settings) -> Outcome<World> {
        let service = |root: &Path| CookService::new(root, WorkScheduler::new(1));
        if name == "street" {
            let project = settings.project.as_deref().ok_or("the street needs project=<the Bistro show folder>")?;
            return world::street(project, &service(project));
        }
        let plants = settings.plants.as_deref().ok_or("set plants=<the folder with the plants>")?;
        match name {
            "meadow" | "meadow_sparse" => world::meadow(plants, &service(plants), settings.sizes, name == "meadow_sparse"),
            _ => world::forest(plants, &service(plants), settings.sizes, name == "forest_sparse"),
        }
    }

    fn save(path: &Path, ([width, height], pixels): &([u32; 2], Vec<u8>)) -> Outcome<()> {
        image::save_buffer(path, pixels, *width, *height, image::ExtendedColorType::Rgba8)?;
        println!("{}", path.display());
        Ok(())
    }

    /// The picture of a view, from a cut to it.
    fn shot(stage: &mut Stage, scene: &World, time: f32) -> Outcome<([u32; 2], Vec<u8>)> {
        stage.jump(scene, time);
        stage.settle()?;
        stage.picture()
    }

    /// What each shape costs at which distance, for a whole pixel of error.
    fn levels(sources: &[Source], fov: f32, height: u32) -> Outcome<()> {
        let pixels = height as f32 / (2.0 * (fov.to_radians() / 2.0).tan());
        for source in sources {
            let mut service = CookService::new(&source.root, WorkScheduler::new(3));
            let ticket = service.request(MeshSource::File(source.file.clone()), CookOptions::default());
            let mesh = loop {
                match service.state(ticket) {
                    Some(CookState::Ready(ready)) => break ready.mesh,
                    Some(CookState::Failed(failure)) => return Err(format!("{}: {failure}", source.file.as_str()).into()),
                    _ => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            };
            println!("{}, {} triangles before it was cooked", source.file.as_str(), mesh.header().source_triangles);
            for distance in [0.0, 10.0, 20.0, 40.0, 80.0, 160.0, 320.0, 640.0, 1e9f32] {
                let error = distance / pixels;
                let drawn = mesh.clusters().iter().filter(|c| c.self_error <= error && c.parent_error > error);
                let (mut clusters, mut bricks, mut triangles) = (0, 0, 0);
                for cluster in drawn {
                    clusters += 1;
                    if cluster.layout_bits & CLUSTER_BRICKS != 0 {
                        // Its triangles are there to be read, and never drawn.
                        bricks += 1;
                    } else {
                        triangles += u32::from(cluster.counts[1]);
                    }
                }
                println!(
                    "  {distance:>10} m, off by {:8.1} mm: {clusters:>6} clusters, {bricks:>6} of them bricks, \
                     {triangles:>7} triangles",
                    error * 1e3
                );
            }
        }
        Ok(())
    }

    /// By how much more a mesh may be off from one frame to the next when a camera walks up to it.
    const STEP: f32 = 1.02;
    /// Blocks of so many pixels are compared, because an eye sees a spot sooner than a pixel.
    const BLOCK: usize = 8;
    /// How much the brightness of a block changes from one frame to the next, of 255, before it counts as a step that
    /// shows.
    const SHOWS: f32 = 6.0;

    /// How much brighter each block of one picture is than that of another.
    fn differences([width, height]: [u32; 2], a: &[u8], b: &[u8]) -> Vec<f32> {
        let (width, height) = (width as usize, height as usize);
        let bright = |p: &[u8]| f32::from(p[0]) * 0.299 + f32::from(p[1]) * 0.587 + f32::from(p[2]) * 0.114;
        let mut out = Vec::with_capacity(width / BLOCK * (height / BLOCK));
        for y in (0..height / BLOCK).map(|y| y * BLOCK) {
            for x in (0..width / BLOCK).map(|x| x * BLOCK) {
                let rows = (y..y + BLOCK).map(|y| (y * width + x) * 4..(y * width + x + BLOCK) * 4);
                let sum: f32 = rows
                    .flat_map(|row| a[row.clone()].as_chunks::<4>().0.iter().zip(b[row].as_chunks::<4>().0))
                    .map(|(a, b)| bright(a) - bright(b))
                    .sum();
                out.push(sum / (BLOCK * BLOCK) as f32);
            }
        }
        out
    }

    /// The most that each block changes in one frame because of what is different between two walks.
    fn jumps(walk: &[([u32; 2], Vec<u8>)], other: &[([u32; 2], Vec<u8>)]) -> Vec<f32> {
        let apart: Vec<Vec<f32>> = walk.iter().zip(other).map(|(a, b)| differences(a.0, &a.1, &b.1)).collect();
        let mut most = vec![0.0f32; apart[0].len()];
        for frames in apart.windows(2) {
            for ((most, before), now) in most.iter_mut().zip(&frames[0]).zip(&frames[1]) {
                *most = most.max((now - before).abs());
            }
        }
        most
    }

    /// How far apart two walks are after their first picture, for each block in the mean of all the others. A change that
    /// goes over slowly is still small there, while a jump is nearly done.
    fn drifts(walk: &[([u32; 2], Vec<u8>)], other: &[([u32; 2], Vec<u8>)]) -> Vec<f32> {
        let apart: Vec<Vec<f32>> = walk.iter().zip(other).map(|(a, b)| differences(a.0, &a.1, &b.1)).collect();
        let mean = |block: usize| apart[1..].iter().map(|frame| frame[block]).sum::<f32>() / (apart.len() - 1) as f32;
        (0..apart[0].len()).map(|block| mean(block).abs()).collect()
    }

    /// Walks the same pieces of the path twice, and in the second walk the detail of everything changes in the middle by
    /// as much as it does from one frame to the next. What the two walks differ by more in one frame than in the one
    /// before is what jumps in front of a player, with the antialiasing and all else as in a game. True if no block jumps
    /// by so much that it shows.
    fn steps(stage: &mut Stage, scene: &World, name: &str, out: &Path) -> Outcome<bool> {
        const PLACES: u32 = 8;
        /// Frames before the change, so that the history is that of a moving camera, and pictures from there on.
        const BEFORE: u32 = 24;
        const PICTURES: u32 = 8;
        let mut good = true;
        for place in 0..PLACES {
            let from = SECONDS * (place as f32 + 0.5) / PLACES as f32;
            let mut walk = |times: f32| -> Outcome<Vec<([u32; 2], Vec<u8>)>> {
                stage.finer(1.0);
                stage.jump(scene, from);
                stage.settle()?;
                let mut pictures = vec![];
                for frame in 1..BEFORE + PICTURES {
                    if frame == BEFORE {
                        stage.finer(times);
                    }
                    stage.step(scene, from + frame as f32 / 60.0)?;
                    if frame + 1 >= BEFORE {
                        pictures.push(stage.picture()?);
                    }
                }
                Ok(pictures)
            };
            let (before, same, after) = (walk(1.0)?, walk(1.0)?, walk(STEP)?);
            let most = |values: &[f32]| values.iter().copied().fold(0.0, f32::max);
            let noise = most(&jumps(&before, &same));
            let changes = jumps(&before, &after);
            let shows = changes.iter().filter(|change| **change > SHOWS).count();
            let drifts = drifts(&before, &after);
            let drifted = drifts.iter().filter(|drift| **drift > SHOWS).count();
            let moves = differences(before[0].0, &before[0].1, &before[1].1).iter().map(|by| by.abs()).sum::<f32>();
            println!(
                "{name} at {from:.1} s: {shows} of {} blocks show a step, the largest is {:.1} of 255, {noise:.1} without \
                 a change of detail, and the walk itself changes a block by {:.1}. In the mean of the {PICTURES} frames \
                 after it {drifted} blocks differ by as much, the most by {:.1}",
                changes.len(),
                most(&changes),
                moves / changes.len() as f32,
                most(&drifts),
            );
            if shows > 0 {
                good = false;
                save(&out.join(format!("{name}_{place}_before.png")), &before[1])?;
                save(&out.join(format!("{name}_{place}_after.png")), &after[1])?;
            }
        }
        Ok(good)
    }

    /// How much of the floor is seen between the plants, in each direction in the mean of all places. True if it is as little as
    /// it has to be with plants that are painted to the most and the preset `cinematic`, and no list of the card was too short.
    fn floor(stage: &mut Stage, scene: &World, name: &str, settings: &Settings) -> Outcome<bool> {
        let Some((ground, places)) = &scene.floor else { return Ok(true) };
        let mut good = true;
        for (way, least) in [("ahead", 0.05), ("45_down", 0.05), ("straight_down", 0.1)] {
            let (mut all, mut bare, mut overflow, mut full) = (0usize, 0usize, 0, 0.0f32);
            let mut lines = vec![];
            for (number, [from, to]) in places.iter().enumerate() {
                let eye = Vec3::new(from.x, ground.at(*from) + 1.7, from.y);
                let along = (*to - *from).normalize();
                let along = Vec3::new(along.x, 0.0, along.y);
                let along = match way {
                    "ahead" => along,
                    "45_down" => along - Vec3::Y,
                    _ => along * 1.0e-3 - Vec3::Y,
                };
                let eye = (eye, eye + along);
                let (size, without) = stage.depths(scene, eye, 0.0)?;
                let (_, with) = stage.depths(scene, eye, 1.0)?;
                save(&settings.out.join(format!("{name}_{way}_{number}_{}.png", settings.options.preset)), &stage.picture()?)?;
                let (plants, blades) = stage.plants()?;
                let frame = stage.counted([0.0; 2])?;
                let before = (all, bare);
                overflow |= frame.overflow;
                full = frame.full.into_iter().fold(full, f32::max);
                for (pixel, (without, with)) in without.iter().zip(&with).enumerate() {
                    let place = stage.place(size, pixel, *without);
                    // Trunks and bushes are no floor.
                    if !place.is_finite() || (place.y - ground.at(Vec2::new(place.x, place.z))).abs() > 0.05 {
                        continue;
                    }
                    all += 1;
                    bare += usize::from((with - without).abs() < 0.003 + 0.001 * without);
                }
                let turn = crate::report::turn(&stage.linger(60)?);
                let seen = (bare - before.1) as f32 / (all - before.0).max(1) as f32 * 100.0;
                lines.push(format!(
                    "{name}_{way}_{number}_{}.png, {seen:.1} % floor, {:.2} ms card, {:.2} ms processor, {plants} plants, {blades} blades, {} triangles, {:.2} px error",
                    settings.options.preset, turn.card, turn.processor, frame.triangles, frame.error_px
                ));
            }
            let share = bare as f32 / all.max(1) as f32;
            println!(
                "{name}, {way} with {}: {:.1} % of the floor is seen, of {all} pixels. The fullest list has {:.0} % of its room, overflow {overflow}",
                settings.options.preset,
                share * 100.0,
                full * 100.0
            );
            lines.iter().for_each(|line| println!("  {line}"));
            good &= all > 0 && overflow == 0 && (share <= least || settings.options.preset != "cinematic");
        }
        Ok(good)
    }

    /// The frames of the path.
    fn path(stage: &mut Stage, scene: &World, frames: u32) -> Outcome<Vec<Frame>> {
        stage.jump(scene, 0.0);
        stage.settle()?;
        (0..frames).map(|number| stage.step(scene, SECONDS * number as f32 / (frames - 1) as f32)).collect()
    }

    /// A film of the path, or of what goes on in front of a camera that stays.
    fn film(stage: &mut Stage, scene: &World, name: &str, settings: &Settings) -> Outcome<()> {
        let still = match &settings.still {
            Some(wanted) => {
                let found = scene.views.iter().find(|(view, _)| view == wanted);
                Some(found.ok_or_else(|| format!("{name} has no view {wanted}"))?.1)
            }
            None => None,
        };
        let begin = still.unwrap_or(0.0);
        stage.jump(scene, begin);
        stage.settle()?;
        let [width, height] = stage.picture()?.0;
        let file = format!("film_{name}_{}{}.mp4", settings.options.preset, if still.is_some() { "_still" } else { "" });
        let file = settings.out.join(file);
        let mut ffmpeg = std::process::Command::new(&settings.ffmpeg)
            .args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba", "-r", "60", "-s", &format!("{width}x{height}"), "-i", "-"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(&file)
            .stdin(std::process::Stdio::piped())
            .spawn()?;
        let mut pictures = ffmpeg.stdin.take().ok_or("ffmpeg takes no pictures")?;
        for number in 0..settings.frames {
            let time = begin + number as f32 / 60.0;
            stage.pass(scene, still.unwrap_or(time.min(SECONDS)), time)?;
            pictures.write_all(&stage.picture()?.1)?;
        }
        drop(pictures);
        if !ffmpeg.wait()?.success() {
            return Err("ffmpeg made no film".into());
        }
        println!("{}", file.display());
        Ok(())
    }

    /// What the settings of a list save on the path, and how far they change the first view.
    fn trials(stage: &mut Stage, scene: &World, name: &str, list: &[Trial], settings: &Settings) -> Outcome<()> {
        let ending = stage.backend.to_lowercase();
        let mut first = true;
        let table = turns::<Box<dyn std::error::Error>>(&format!("{ending} {name}, {}", stage.plants), list, |one, wanted| {
            let turn = crate::report::turn(&path(stage, scene, settings.frames)?);
            let Some((view, time)) = scene.views.first().filter(|_| wanted) else { return Ok((turn, None)) };
            let picture = shot(stage, scene, *time)?;
            if first || one.name != list[0].name {
                save(&settings.out.join(format!("{name}_{view}_{}_{ending}.png", one.name)), &picture)?;
            }
            first = false;
            Ok((turn, Some(picture.1)))
        })?;
        print!("{table}");
        Ok(())
    }

    pub fn main() -> Outcome<()> {
        let mut settings = settings(std::env::args().skip(1))?;
        horizon::render3d::trial::known()?;
        let list = settings.trials.as_deref().map(crate::turns::read).transpose()?;
        if settings.command == Command::Levels && !settings.models.is_empty() {
            let source = |model: &String| {
                let (folder, file) = model.rsplit_once(['/', '\\']).unwrap_or((".", model));
                Source { root: folder.into(), file: AssetPath::new(file) }
            };
            let sources: Vec<Source> = settings.models.iter().map(source).collect();
            return levels(&sources, 60.0, settings.options.size[1]);
        }
        std::fs::create_dir_all(&settings.out)?;
        let names: &[&str] = match settings.scene.as_str() {
            "meadow" => &["meadow"],
            "forest" => &["forest"],
            "meadow_sparse" => &["meadow_sparse"],
            "forest_sparse" => &["forest_sparse"],
            "street" => &["street"],
            _ => &["meadow", "forest", "meadow_sparse", "forest_sparse", "street"],
        };
        let (mut differing, mut stepping, mut seen) = (0, 0, 0);
        for name in names {
            let start = Instant::now();
            let scene = make(name, &settings)?;
            if settings.command == Command::Levels {
                levels(&scene.sources, scene.fov, settings.options.size[1])?;
                continue;
            }
            if settings.command == Command::Floor {
                let given = settings.options.preset.clone();
                let presets: &[&str] = if given.is_empty() { &["low", "balanced", "high", "cinematic"] } else { &[&given] };
                for preset in presets {
                    settings.options.preset = preset.to_string();
                    let mut stage = Stage::new(&settings.options, &scene)?;
                    seen += usize::from(!floor(&mut stage, &scene, name, &settings)?);
                }
                settings.options.preset = given;
                continue;
            }
            let mut stage = Stage::new(&settings.options, &scene)?;
            println!("{name}: {} instances, ready after {:.0} s", scene.items.len(), start.elapsed().as_secs_f32());
            if settings.command == Command::Film {
                film(&mut stage, &scene, name, &settings)?;
                continue;
            }
            if settings.command == Command::Steps {
                stepping += usize::from(!steps(&mut stage, &scene, name, &settings.out)?);
                continue;
            }
            if let Some(list) = list.as_ref().filter(|_| settings.command == Command::Report) {
                trials(&mut stage, &scene, name, list, &settings)?;
                continue;
            }
            if settings.command == Command::Report {
                let frames = path(&mut stage, &scene, settings.frames)?;
                let text = crate::report::write(&stage, &scene, settings.options.size, &frames);
                print!("{text}");
                std::fs::write(settings.out.join(format!("report_{name}.txt")), text)?;
                std::fs::write(settings.out.join(format!("frames_{name}.csv")), crate::report::table(&frames))?;
                if settings.bare {
                    continue;
                }
            }
            for (view, time) in &scene.views {
                let picture = shot(&mut stage, &scene, *time)?;
                save(&settings.out.join(format!("{name}_{view}.png")), &picture)?;
                if settings.command == Command::Check {
                    // Somewhere else in between, so that the second picture is not only the first one kept.
                    stage.jump(&scene, (*time + SECONDS / 2.0) % SECONDS);
                    stage.settle()?;
                    let again = shot(&mut stage, &scene, *time)?;
                    let pixels = picture.1.chunks(4).zip(again.1.chunks(4)).filter(|(a, b)| a != b).count();
                    println!("{name} {view}: {pixels} pixels differ between two drawings");
                    differing += usize::from(pixels > 0);
                }
            }
        }
        if differing > 0 {
            return Err(format!("{differing} views were not the same twice").into());
        }
        if stepping > 0 {
            return Err(format!("the detail jumps in {stepping} scenes").into());
        }
        if seen > 0 {
            return Err(format!("the floor is seen, or a list was too short, in {seen} scenes").into());
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_report_has_plants_that_sway_unless_it_says_stiff() {
            let wind = |line: &str| {
                let options = settings(line.split(' ').map(String::from)).unwrap().options;
                (options.sways, options.wind)
            };
            assert_eq!(wind("report bare scene=meadow"), (true, BREEZE));
            assert_eq!(wind("report wind=1"), (true, 1.0));
            assert_eq!(wind("report stiff"), (false, 0.0));
            // The two differ in nothing but the plants.
            assert_eq!(wind("report stiff wind=0.4"), (false, 0.4));
            assert_eq!(wind("steps"), (false, 0.0));
            assert_eq!(wind("steps sways"), (true, BREEZE));
            assert_eq!(wind("floor"), (true, BREEZE));
            assert_eq!(wind("film"), (true, BREEZE));
        }
    }
}
