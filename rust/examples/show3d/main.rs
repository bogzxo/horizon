//! Draws fixed views of a 3D project to PNG files and says what they cost.
//!
//! `show3d <project folder> <folder for the pictures> [vulkan] [show=show.json] [only=<camera or light>] [size=2560x1440] [samples=16]`
//!
//! With `cook` it fills the cache and needs no GPU. The project folder has a `show.json`, which [`scene::Show`] describes. Everything else goes the way of a game:
//! models are cooked by `CookService` into the project's cache, their pages stream in, and every step of the
//! renderer's frame runs in its order.
//!
//! Each camera gives a lit picture and one with a colour for each cluster. The lit one is the mean of `samples`
//! frames that differ by a part of a pixel, which stands in for TAA, and as long as the renderer has no
//! tone mapping the exposure and AgX happen here.

mod scene;
mod stage;

use std::path::{Path, PathBuf};
use std::time::Instant;

use glam::Vec3;
use horizon::graphics::ToneMap;

use scene::Show;
use stage::Stage;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

struct Options {
    project: PathBuf,
    pictures: PathBuf,
    vulkan: bool,
    cook: bool,
    show: String,
    only: Option<String>,
    size: [u32; 2],
    samples: u32,
}

fn options() -> Outcome<Options> {
    let mut args = std::env::args().skip(1);
    let mut folder = || args.next().map(PathBuf::from).ok_or("show3d <project folder> <folder for the pictures>");
    let mut options = Options {
        project: folder()?,
        pictures: folder()?,
        vulkan: false,
        cook: false,
        show: "show.json".into(),
        only: None,
        size: [2560, 1440],
        samples: 16,
    };
    for arg in args {
        match arg.split_once('=') {
            None if arg == "vulkan" => options.vulkan = true,
            None if arg == "cook" => options.cook = true,
            None if arg == "dx12" => options.vulkan = false,
            Some(("show", file)) => options.show = file.into(),
            Some(("only", name)) => options.only = Some(name.into()),
            Some(("samples", count)) => options.samples = count.parse::<u32>()?.max(1),
            Some(("size", size)) => {
                let (width, height) = size.split_once('x').ok_or("size=<width>x<height>")?;
                options.size = [width.parse()?, height.parse()?];
            }
            _ => return Err(format!("what is {arg}?").into()),
        }
    }
    Ok(options)
}

fn main() -> Outcome<()> {
    let options = options()?;
    let show = Show::read(&options.project.join(&options.show))?;
    std::fs::create_dir_all(&options.pictures)?;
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
    let mut stage = Stage::new(options.vulkan, &options.project, &show)?;
    println!("{}: ready after {:.1} s", stage.name, start.elapsed().as_secs_f32());
    let wanted = |name: &str| options.only.as_ref().is_none_or(|only| only == name);
    for light in &show.lights {
        for camera in &show.cameras {
            if !(wanted(&light.name) || wanted(&camera.name)) {
                continue;
            }
            stage.look(camera.view(options.size), light);
            println!(
                "{} triangles in {} instances of {} meshes",
                stage.source_triangles(),
                stage.visible().count(),
                stage.world.meshes.len()
            );
            stage.settle()?;
            let name = format!("{}_{}", light.name, camera.name);
            let ending = stage.name.to_lowercase();
            let picture = lit(&mut stage, light.exposure(camera), light.balance(), options.samples)?;
            save(&options.pictures.join(format!("{name}_{ending}.png")), options.size, &picture)?;
            let shot = stage.clusters()?;
            save(
                &options.pictures.join(format!("clusters_{}_{ending}.png", camera.name)),
                options.size,
                &shot.picture,
            )?;
            println!(
                "{name}: {} clusters with {} triangles drawn, {} pages in memory",
                shot.clusters, shot.triangles, shot.pages
            );
            println!("  {}", stage.times()?);
        }
    }
    println!("{}", stage.memory());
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
