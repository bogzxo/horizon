use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glam::{Affine3A, Quat, Vec3};
use horizon::assets3d::{AssetPath, CookService};
use horizon::components3d::*;
use horizon::core::Color;
use horizon::core::threading::WorkScheduler;
use horizon::graphics::GraphicsDevice;
use horizon::render3d::{Camera, GpuLayer, Projection3D, Settings3D};
use horizon::scene::{EntityId, Spatial, Transform3D, World};
use horizon::scene3d::{Extractor3D, Meshes3D, SceneRenderer3D, ViewRequest3D};

use crate::show::{Light, Model, Place, Show};
use crate::volumes::Volume;
use crate::walk::Fill;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

struct Studio {
    device: GraphicsDevice,
    renderer: SceneRenderer3D,
    extractor: Extractor3D,
    world: World,
    settings: Settings3D,
    size: [u32; 2],
    camera: Camera,
}

fn spawn(world: &mut World, name: &str, transform: Transform3D) -> EntityId {
    let id = world.spawn(name);
    world.set_spatial(id, Spatial::D3(transform));
    id
}

fn towards(way: Vec3) -> Quat {
    Quat::from_rotation_y((-way.x).atan2(-way.z)) * Quat::from_rotation_x(way.y.atan2(way.x.hypot(way.z)))
}

/// Each mesh of a model with its place in it.
fn pieces(service: &CookService, model: &Model) -> Outcome<Vec<(AssetPath, Affine3A)>> {
    let file = AssetPath::new(&model.file);
    if !model.parts {
        return Ok(vec![(file, Affine3A::IDENTITY)]);
    }
    let outline = service.outline(&file)?;
    let (mut places, mut pieces) = (Vec::<Affine3A>::new(), vec![]);
    for node in &outline.nodes {
        let place = node.parent.map_or(Affine3A::IDENTITY, |parent| places[parent]) * node.transform;
        places.push(place);
        if let Some(mesh) = node.mesh {
            pieces.push((file.with_part(&outline.parts[mesh]), place));
        }
    }
    Ok(pieces)
}

pub fn run() -> Outcome<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project, description, volumes, pictures, rest @ ..] = &args[..] else {
        return Err("light_probes <project folder> <description> <volumes> <folder for the pictures> [name=value]".into());
    };
    let (mut light, mut cameras, mut size, mut faces, mut only) =
        ("day".to_owned(), "street,overview".to_owned(), [1600, 900], 96, None);
    let (mut lux, mut parts) = (false, false);
    for arg in rest {
        match arg.split_once('=') {
            Some(("light", name)) => light = name.into(),
            Some(("cameras", names)) => cameras = names.into(),
            Some(("faces", count)) => faces = count.parse()?,
            Some(("only", name)) => only = Some(name.to_owned()),
            Some(("lux", answer)) => lux = answer == "yes",
            Some(("parts", answer)) => parts = answer == "yes",
            Some(("size", text)) => {
                let (width, height) = text.split_once('x').ok_or("size=<width>x<height>")?;
                size = [width.parse()?, height.parse()?];
            }
            _ => return Err(format!("what is {arg}?").into()),
        }
    }
    let project = PathBuf::from(project);
    let show = Show::read(&project, description)?;
    // The names of the lights and cameras in the file.
    let names: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(project.join(description))?)?;
    let named = |list: &str, name: &str| {
        let all = names[list].as_array().into_iter().flatten();
        all.map(|entry| &entry["name"]).position(|found| found == name).ok_or(format!("there is no {name}"))
    };
    let hour = &show.lights[named("lights", &light)?];
    let volumes: Vec<Volume> = serde_json::from_str(&std::fs::read_to_string(volumes)?)?;
    std::fs::create_dir_all(pictures)?;

    let (device, caps) = pollster::block_on(GraphicsDevice::request_3d(&GraphicsDevice::instance_3d(), None))?;
    let info = device.adapter.get_info();
    println!("{} on {:?}, {caps:?}", info.name, info.backend);
    let service = CookService::new(project, WorkScheduler::new(4));
    let mut world = World::new();
    for model in show.models.iter().filter(|model| model.light.as_ref().is_none_or(|name| *name == light)) {
        let parts = pieces(&service, model)?;
        for at in if model.places.is_empty() { &[Place::ORIGIN][..] } else { &model.places } {
            let whole = Affine3A::from_scale_rotation_translation(Vec3::splat(at.scale), at.rotation(), at.at);
            for (asset, place) in &parts {
                let (scale, rotation, position) = (whole * *place).to_scale_rotation_translation();
                let id = spawn(&mut world, asset.as_str(), Transform3D { position, rotation, scale });
                world.add(
                    id,
                    Mesh3D {
                        asset: asset.clone(),
                        cast_shadows: if model.backdrop { CastShadows3D::Off } else { CastShadows3D::On },
                        ..Default::default()
                    },
                );
            }
        }
    }
    let lit = show.lamps.iter().filter(|lamp| lamp.light.as_ref().is_none_or(|name| *name == light) && hour.lamps > 0.0);
    for lamp in lit {
        let rotation = lamp.towards.map_or(Quat::IDENTITY, towards);
        let id = spawn(&mut world, "lamp", Transform3D { rotation, ..Transform3D::at(lamp.at) });
        let (color, range, source_radius) = (lamp.color(), lamp.range, lamp.radius);
        let (intensity, cast_shadows) = (lamp.candela() * hour.lamps, hour.lamp_shadows && lamp.shadows);
        if lamp.towards.is_some() {
            let (inner_angle, outer_angle) = (lamp.angle * 0.6, lamp.angle);
            let light = SpotLight3D { color, intensity, range, source_radius, inner_angle, outer_angle, cast_shadows };
            world.add(id, light);
        } else {
            world.add(id, OmniLight3D { color, intensity, range, source_radius, cast_shadows });
        }
    }
    let sun = spawn(&mut world, "sun", Transform3D { rotation: towards(hour.direction()), ..Default::default() });
    let shining = DirectionalLight3D { illuminance: hour.sun_lux, cast_shadows: hour.sun_shadows, ..Default::default() };
    world.add(sun, shining);
    let surroundings = spawn(&mut world, "surroundings", Transform3D::default());
    world.add(surroundings, Environment3D::default());
    let boxes: Vec<_> = volumes
        .iter()
        .map(|v| {
            let id = spawn(&mut world, "light", Transform3D { rotation: v.rotation(), ..Transform3D::at(v.at) });
            world.add(id, v.component());
            id
        })
        .collect();

    let mut mirrored = vec![];
    for one in &show.boxes {
        let id = spawn(&mut world, "reflections", Transform3D { rotation: one.rotation(), ..Transform3D::at(one.at) });
        world.add(id, one.component());
        mirrored.push(id);
    }

    let mut extractor = Extractor3D::default();
    extractor.set_library(Some(&Meshes3D::shared(Arc::new(Mutex::new(service)))));
    let settings = Settings3D {
        geometry_heap_bytes: 512 << 20,
        shadow_pool: [8192, 8192],
        light_probe_faces: faces,
        ..Settings3D::default()
    };
    let renderer = SceneRenderer3D::on(&device);
    let mut studio = Studio { device, renderer, extractor, world, settings, size, camera: Camera::default() };
    for (name, probes) in [("without", false), ("with", true)] {
        if only.as_ref().is_some_and(|only| only != name) {
            continue;
        }
        for id in &boxes {
            studio.world.set_entity_enabled(*id, probes);
        }
        for camera in cameras.split(',') {
            let shot = &show.cameras[named("cameras", camera)?];
            let projection = Projection3D::Perspective { fov: shot.fov };
            studio.camera = Camera { position: shot.from, rotation: towards(shot.to - shot.from), projection, near: 0.05 };
            let fill = hour.fill(show.room.as_ref(), shot.from);
            if let Some(environment) = studio.world.get_mut::<Environment3D>(surroundings) {
                // What the show has in the place of light that bounces is another one in the room, and there the probes know it.
                let ambient = if probes { hour.fill(show.room.as_ref(), Vec3::splat(1.0e4)).ambient } else { fill.ambient };
                *environment = look(hour, Fill { ev: fill.ev + shot.ev, ambient, ..fill }, probes);
            }
            studio.extractor.cut();
            studio.settle()?;
            let picture = Path::new(pictures).join(format!("{light}_{camera}_{name}.png"));
            studio.save(&picture)?;
            if lux && probes {
                std::fs::write(picture.with_extension("lux"), studio.lux()?)?;
                std::fs::write(picture.with_extension("light"), studio.light()?)?;
            }
            if parts {
                let beside = |part: &str| Path::new(pictures).join(format!("{light}_{camera}_{name}_{part}.png"));
                studio.settings.gtao = false;
                studio.settle()?;
                studio.save(&beside("no_gtao"))?;
                (studio.settings.gtao, studio.settings.bloom) = (true, false);
                studio.settle()?;
                studio.save(&beside("no_bloom"))?;
                (studio.settings.bloom, studio.settings.reflections) = (true, false);
                studio.settle()?;
                studio.save(&beside("no_rays"))?;
                for id in &mirrored {
                    studio.world.set_entity_enabled(*id, false);
                }
                studio.settle()?;
                studio.save(&beside("no_boxes"))?;
                studio.settings.reflections = true;
                for id in &mirrored {
                    studio.world.set_entity_enabled(*id, true);
                }
            }
        }
    }
    Ok(())
}

fn look(light: &Light, fill: Fill, probes: bool) -> Environment3D {
    let strongest = fill.ambient.max_element();
    let ambient = fill.ambient / strongest.max(1e-6);
    Environment3D {
        gi: EnvironmentGi3D {
            mode: match probes {
                true => Gi3D::Probes,
                false if fill.sky > 0.0 => Gi3D::Sky,
                false => Gi3D::Off,
            },
            intensity: if probes { 1.0 } else { fill.sky },
            ambient_color: Color::rgb(ambient.x, ambient.y, ambient.z).srgb(),
            ambient_intensity: strongest * std::f32::consts::PI,
        },
        fog: EnvironmentFog3D { density: light.fog[0], height: light.fog[1], falloff: light.fog[2], anisotropy: 0.6, ..Default::default() },
        grading: EnvironmentGrading3D { white_temperature: light.white, tonemap: ToneMap3D::Agx, ..Default::default() },
        exposure: EnvironmentExposure3D {
            mode: if fill.ev.is_nan() { Exposure3D::Auto } else { Exposure3D::Manual },
            // As in show_viewer.
            ev100: if fill.ev.is_nan() { 15.0 } else { fill.ev + (1.2f32 * 0.18 / 0.125).log2() },
            ..Default::default()
        },
        ..Default::default()
    }
}

/// How long light probes may draw, or shadows be missing, without getting any further.
const PATIENCE: Duration = Duration::from_secs(30);

impl Studio {
    fn frame(&mut self) -> Outcome<()> {
        let view = ViewRequest3D {
            extent: self.size,
            camera: Some(self.camera),
            settings: self.settings.clone(),
            ..Default::default()
        };
        let frame = self.extractor.extract(&self.world, 1.0, &[view]);
        let mut encoder = self.device.encoder("picture");
        self.renderer.draw(&mut encoder, &frame);
        self.device.submit(encoder);
        self.device.device.poll(horizon_gpu::PollType::wait_indefinitely())?;
        Ok(())
    }

    /// Draws until everything is loaded, every probe has its light and the picture is smooth.
    fn settle(&mut self) -> Outcome<()> {
        let start = Instant::now();
        let (mut loaded, mut said, mut faces, mut frames) = (None, Instant::now(), 0u64, 0);
        let mut quiet = 0;
        // Since when nothing but shadows is missing.
        let mut dim = Instant::now();
        // The fewest steps that were left, and since when.
        let mut fewest = (u32::MAX, Instant::now());
        while quiet < 60 {
            self.frame()?;
            let stats = self.renderer.render().stats().clone();
            faces += u64::from(stats.light_probe_faces);
            frames += 1;
            let loading = self.extractor.is_loading() || stats.pages_missing > 0;
            if !loading && loaded.is_none() {
                loaded = Some(start.elapsed());
            }
            if stats.light_probe_steps < fewest.0 || loading || stats.light_probes_left == 0 {
                fewest = (stats.light_probe_steps, Instant::now());
            } else if fewest.1.elapsed() > PATIENCE {
                return Err(format!(
                    "the light probes don't get on: {} of {} left, and {} steps for {} s; {faces} faces were drawn",
                    stats.light_probes_left, stats.light_probes, stats.light_probe_steps, PATIENCE.as_secs()
                )
                .into());
            }
            let busy = loading || stats.light_probes_left > 0;
            if busy || !stats.shadows_waiting {
                dim = Instant::now();
            } else if dim.elapsed() > PATIENCE {
                println!("shadows are still missing after {} s, the picture is without them", PATIENCE.as_secs());
                break;
            }
            quiet = if busy || stats.shadows_waiting { 0 } else { quiet + 1 };
            if self.extractor.is_loading() {
                std::thread::sleep(Duration::from_millis(5));
            }
            if said.elapsed() > Duration::from_secs(20) {
                said = Instant::now();
                println!(
                    "  {:.0} s: {} of {} probes left, {} steps, {faces} faces, {} pages missing, loading {}",
                    start.elapsed().as_secs_f32(),
                    stats.light_probes_left,
                    stats.light_probes,
                    stats.light_probe_steps,
                    stats.pages_missing,
                    self.extractor.is_loading()
                );
            }
        }
        let stats = self.renderer.render().stats();
        println!(
            "loaded after {:.1} s, settled after {:.1} s and {frames} frames; {} probes, {faces} faces; {} triangles, {} pages, overflow {}",
            loaded.unwrap_or_default().as_secs_f32(),
            start.elapsed().as_secs_f32(),
            stats.light_probes,
            stats.triangles,
            stats.pages_resident,
            stats.overflow
        );
        Ok(())
    }

    /// Lux of the light that arrives at each pixel from anywhere but the sun and the lamps: four half floats a pixel, the last
    /// of them the share of the sky.
    fn lux(&self) -> Outcome<Vec<u8>> {
        let targets = self.renderer.render().targets(0).ok_or("nothing was drawn")?;
        self.texels(targets.indirect[targets.indirect_now].texture(), 8)
    }

    /// The whole picture before any exposure, in the same form.
    fn light(&self) -> Outcome<Vec<u8>> {
        let light = &self.renderer.render().targets(0).ok_or("nothing was drawn")?.hdr;
        self.texels(&light.texture, 8)
    }

    fn save(&mut self, path: &Path) -> Outcome<()> {
        let layer = self.renderer.layers().get(GpuLayer::default()).ok_or("nothing was drawn")?.texture().clone();
        let [width, height] = self.size;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for texel in self.texels(&layer, 4)?.as_chunks::<4>().0 {
            let word = u32::from_le_bytes(*texel);
            rgb.extend([0, 10, 20].map(|bit| ((word >> bit & 1023) / 4) as u8));
        }
        image::save_buffer(path, &rgb, width, height, image::ExtendedColorType::Rgb8)?;
        println!("{}", path.display());
        Ok(())
    }

    fn texels(&self, texture: &horizon_gpu::Texture, bytes: u32) -> Outcome<Vec<u8>> {
        let [width, height] = self.size;
        let row = (width * bytes).next_multiple_of(horizon_gpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = self.device.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("picture"),
            size: u64::from(row * height),
            usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.encoder("read back");
        let layout = horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            horizon_gpu::TexelCopyBufferInfo { buffer: &staging, layout },
            texture.size(),
        );
        self.device.submit(encoder);
        let read = pollster::block_on(self.device.read_buffer(&staging, 0, staging.size()))?;
        Ok(read.chunks_exact(row as usize).flat_map(|line| &line[..(width * bytes) as usize]).copied().collect())
    }
}
