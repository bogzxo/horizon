//! Test scenes with plants for the foliage plan (section 6): a meadow, a forest and the Bistro street, each with
//! a camera path of 20 seconds.
//!
//! `cargo run --release --example plants3d --features nanite -- <command> plants=<folder> out=<folder> [...]`
//!
//! Commands: `report` draws the path and writes `report_<scene>.txt`, and a picture of each view. `pictures`
//! writes only the pictures. `check` draws each view twice and fails if a pixel differs.
//!
//! Settings: `scene=meadow|forest|street|all`, `project=<the Bistro show folder>` for the street,
//! `size=2560x1440`, `frames=1200`, `wind=on|off` (does nothing yet), `gi=sky|probes`, `vulkan`, and the sizes
//! `grass=`, `flowers=`, `trees=`, `forest_grass=`, `ferns=`. The folders can also be `PLANTS3D_PLANTS` and
//! `PLANTS3D_PROJECT`.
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
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use horizon::assets3d::CookService;
    use horizon::core::threading::WorkScheduler;

    use crate::Outcome;
    use crate::stage::{Options, Stage};
    use crate::world::{self, SECONDS, Sizes, World};

    #[derive(PartialEq)]
    enum Command {
        Report,
        Pictures,
        Check,
    }

    struct Settings {
        command: Command,
        plants: Option<PathBuf>,
        project: Option<PathBuf>,
        out: PathBuf,
        scene: String,
        frames: u32,
        wind: bool,
        options: Options,
        sizes: Sizes,
    }

    fn settings() -> Outcome<Settings> {
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let mut args = std::env::args().skip(1);
        let command = match args.next().as_deref() {
            Some("report") => Command::Report,
            Some("pictures") => Command::Pictures,
            Some("check") => Command::Check,
            _ => return Err("plants3d report|pictures|check plants=<folder> [project=<folder>] out=<folder>".into()),
        };
        let mut settings = Settings {
            command,
            plants: folder("PLANTS3D_PLANTS"),
            project: folder("PLANTS3D_PROJECT"),
            out: "plants3d_out".into(),
            scene: "all".into(),
            frames: 1200,
            wind: false,
            options: Options { vulkan: false, size: [2560, 1440], probes: false },
            sizes: Sizes::default(),
        };
        for arg in args {
            match arg.split_once('=') {
                None if arg == "vulkan" => settings.options.vulkan = true,
                Some(("plants", path)) => settings.plants = Some(path.into()),
                Some(("project", path)) => settings.project = Some(path.into()),
                Some(("out", path)) => settings.out = path.into(),
                Some(("scene", name)) if ["meadow", "forest", "street", "all"].contains(&name) => {
                    settings.scene = name.into();
                }
                Some(("frames", count)) => settings.frames = count.parse::<u32>()?.max(2),
                Some(("wind", "on")) => settings.wind = true,
                Some(("wind", "off")) => settings.wind = false,
                Some(("gi", "sky")) => settings.options.probes = false,
                Some(("gi", "probes")) => settings.options.probes = true,
                Some(("size", size)) => {
                    let (width, height) = size.split_once('x').ok_or("size=<width>x<height>")?;
                    settings.options.size = [width.parse()?, height.parse()?];
                }
                Some(("grass", count)) => settings.sizes.grass = count.parse()?,
                Some(("flowers", count)) => settings.sizes.flowers = count.parse()?,
                Some(("trees", count)) => settings.sizes.trees = count.parse::<usize>()?.max(1),
                Some(("forest_grass", count)) => settings.sizes.forest_grass = count.parse()?,
                Some(("ferns", count)) => settings.sizes.ferns = count.parse()?,
                _ => return Err(format!("what is {arg}?").into()),
            }
        }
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
            "meadow" => world::meadow(plants, &service(plants), settings.sizes),
            _ => world::forest(plants, &service(plants), settings.sizes),
        }
    }

    fn save(path: &Path, [width, height]: [u32; 2], pixels: &[u8]) -> Outcome<()> {
        image::save_buffer(path, pixels, width, height, image::ExtendedColorType::Rgba8)?;
        println!("{}", path.display());
        Ok(())
    }

    /// The picture of a view, from a cut to it.
    fn shot(stage: &mut Stage, scene: &World, time: f32) -> Outcome<Vec<u8>> {
        stage.jump(scene, time);
        stage.settle()?;
        stage.picture()
    }

    pub fn main() -> Outcome<()> {
        let settings = settings()?;
        std::fs::create_dir_all(&settings.out)?;
        let names: &[&str] = match settings.scene.as_str() {
            "meadow" => &["meadow"],
            "forest" => &["forest"],
            "street" => &["street"],
            _ => &["meadow", "forest", "street"],
        };
        let mut differing = 0;
        for name in names {
            let start = Instant::now();
            let scene = make(name, &settings)?;
            let mut stage = Stage::new(&settings.options, &scene)?;
            println!("{name}: {} instances, ready after {:.0} s", scene.items.len(), start.elapsed().as_secs_f32());
            if settings.command == Command::Report {
                stage.jump(&scene, 0.0);
                stage.settle()?;
                let mut frames = vec![];
                for number in 0..settings.frames {
                    let time = SECONDS * number as f32 / (settings.frames - 1) as f32;
                    frames.push(stage.step(&scene, time)?);
                }
                let text =
                    crate::report::write(&stage, &scene, settings.options.size, settings.wind, &frames);
                print!("{text}");
                std::fs::write(settings.out.join(format!("report_{name}.txt")), text)?;
            }
            for (view, time) in &scene.views {
                let picture = shot(&mut stage, &scene, *time)?;
                save(&settings.out.join(format!("{name}_{view}.png")), settings.options.size, &picture)?;
                if settings.command == Command::Check {
                    // Somewhere else in between, so that the second picture is not only the first one kept.
                    stage.jump(&scene, (*time + SECONDS / 2.0) % SECONDS);
                    stage.settle()?;
                    let again = shot(&mut stage, &scene, *time)?;
                    let pixels = picture.chunks(4).zip(again.chunks(4)).filter(|(a, b)| a != b).count();
                    println!("{name} {view}: {pixels} pixels differ between two drawings");
                    differing += usize::from(pixels > 0);
                }
            }
        }
        if differing > 0 {
            return Err(format!("{differing} views were not the same twice").into());
        }
        Ok(())
    }
}
