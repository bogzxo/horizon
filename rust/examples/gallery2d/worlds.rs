//! Tile maps, camera and spatial audio are created by the production scene registry.
use super::{GalleryScene, SceneKind};
use horizon::{
    assets2d::{Assets2D, Registry, SceneAssets, SceneSpec},
    audio::{AudioMixer, SceneAudioSource2D, Sound},
    camera::{ActiveCamera2D, Camera2DControllerComponent},
    components2d::{TileMapComponent, draw_world},
    content::{ContentStore, MemorySource},
    lighting::{Light2D, Lighting2D},
    prelude::*,
    presentation::*,
};
use std::sync::Arc;

pub(super) struct Room {
    pub world: World,
    pub eye: EntityId,
    pulse: EntityId,
    listener: EntityId,
    center: Vec2,
    ambient: Vec3,
}
pub(super) fn source() -> Result<MemorySource, String> {
    MemorySource::from_embedded(&[
        (
            "cellar.tmx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/cellar.tmx") as &[u8],
        ),
        (
            "clouds.png",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/clouds.png") as &[u8],
        ),
        (
            "objects/lantern.tx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/objects/lantern.tx")
                as &[u8],
        ),
        (
            "objects/spawn.tx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/objects/spawn.tx")
                as &[u8],
        ),
        (
            "objects/spot.tx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/objects/spot.tx")
                as &[u8],
        ),
        (
            "tiles.tsx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/tiles.tsx") as &[u8],
        ),
        (
            "tiles_albedo.png",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/tiles_albedo.png")
                as &[u8],
        ),
        (
            "tiles_ao.png",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/tiles_ao.png")
                as &[u8],
        ),
        (
            "tiles_normal.png",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/tiles_normal.png")
                as &[u8],
        ),
        (
            "tiles_specular.png",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/tiles_specular.png")
                as &[u8],
        ),
        (
            "town.tmx",
            include_bytes!("../../../Horizon.Testing/Assets/examples/world/town.tmx") as &[u8],
        ),
    ])
    .map_err(|e| e.to_string())
}
pub(super) fn load(cellar: bool) -> Result<Room, String> {
    let src = source()?;
    let assets = Assets2D::new(Arc::new(ContentStore::new(Arc::new(src))));
    let mut world = World::new();
    let scope = SceneAssets::install(&mut world, &assets, "gallery");
    let spec=SceneSpec::parse(&r#"let scene={name:"gallery",entities:[
{name:"room",type:"TileMap",properties:{AssetPath:"town.tmx",Collision:false,CastShadows:true,EmitLights:true,SilhouetteShadows:true}},
{name:"eye",type:"Camera"},
{name:"listener",type:"Horizon.Audio.AudioListener2D"},
{name:"pulse",type:"Audio"}]};"#.replace("town.tmx",if cellar{"cellar.tmx"}else{"town.tmx"})).map_err(|e|format!("{e:?}"))?;
    let report = spec.apply_with(&mut world, &Registry::standard(), Some(&scope));
    if !report.is_clean() {
        return Err(format!("{report:?}"));
    }
    world.initialize_all();
    let id = |n: &str| world.find(n).ok_or_else(|| format!("missing {n}"));
    let (room, eye, pulse, listener) = (id("room")?, id("eye")?, id("pulse")?, id("listener")?);
    let map = world
        .get_mut::<TileMapComponent>(room)
        .ok_or("missing TileMapComponent")?;
    if !map.prepare_lighting() {
        return Err(map
            .last_error()
            .unwrap_or("could not prepare tile lighting")
            .to_string());
    }
    let map = map
        .map()
        .ok_or_else(|| map.last_error().unwrap_or("unloaded map").to_string())?;
    let ambient = map
        .properties
        .get_color("ambient", vec4(0.18, 0.2, 0.28, 1.))
        .truncate();
    let center = map.min()
        + if cellar {
            map.size() * 0.5
        } else {
            vec2(map.size().x * 0.5, 144.)
        };
    let levels: Vec<_> = (0..9600)
        .flat_map(|n| {
            let t = n as f32 / 48000.;
            let x = (t * 2200.).sin() * (-22. * t).exp() * 0.25;
            [x, x]
        })
        .collect();
    let s = world
        .get_mut::<SceneAudioSource2D>(pulse)
        .ok_or("missing audio source")?;
    s.source.clip = Some(Sound::from_levels(&levels, 48000, "flash").map_err(|e| e.to_string())?);
    s.source.spatialize = true;
    Ok(Room {
        world,
        eye,
        pulse,
        listener,
        center,
        ambient,
    })
}
pub struct Lights {
    room: Result<Room, String>,
    cellar: bool,
    crt: bool,
    warp: bool,
    blur: bool,
    pan: bool,
    shadows: bool,
    pixel: bool,
    show_ao: bool,
    ao: bool,
    moon: bool,
    spot: bool,
    glow: bool,
    time: f32,
    pointer: Vec2,
    pins: Vec<Light2D>,
    flash: Option<(Vec2, f32)>,
    scale: usize,
    seed: u64,
}
impl Lights {
    pub fn new(kind: SceneKind, seed: u64) -> Self {
        let cellar = kind == SceneKind::Lighting;
        Self {
            room: load(cellar),
            cellar,
            crt: kind == SceneKind::Post,
            warp: true,
            blur: false,
            pan: !cellar,
            shadows: true,
            pixel: true,
            show_ao: false,
            ao: true,
            moon: true,
            spot: true,
            glow: true,
            time: 0.,
            pointer: Vec2::ZERO,
            pins: vec![],
            flash: None,
            scale: 0,
            seed,
        }
    }
}
impl GalleryScene for Lights {
    fn fixed_update(&mut self, dt: f32) {
        if let Ok(r) = &mut self.room {
            r.world.fixed_update(dt);
        }
    }
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let Ok(r) = &mut self.room else { return };
        let i = c.input;
        if i.pressed(Key::F4) {
            self.scale = (self.scale + 1) % 4;
        }
        if self.cellar {
            for (key, flag) in [
                (Key::P, &mut self.pixel),
                (Key::V, &mut self.show_ao),
                (Key::S, &mut self.shadows),
                (Key::O, &mut self.ao),
                (Key::T, &mut self.spot),
                (Key::M, &mut self.moon),
                (Key::G, &mut self.glow),
            ] {
                if i.pressed(key) {
                    *flag = !*flag;
                }
            }
            if i.pressed(Key::C) {
                self.pins.clear();
            }
        } else {
            for (key, flag) in [
                (Key::C, &mut self.crt),
                (Key::W, &mut self.warp),
                (Key::B, &mut self.blur),
                (Key::P, &mut self.pan),
            ] {
                if i.pressed(key) {
                    *flag = !*flag;
                }
            }
        }
        if self.cellar || self.pan {
            self.time += dt;
        }
        let cam = &mut r
            .world
            .get_mut::<Camera2DControllerComponent>(r.eye)
            .unwrap()
            .camera;
        cam.view_size =
            vec2(c.viewport.width, c.viewport.height) / if self.cellar { 2. } else { 3. };
        cam.position = (r.center
            + if self.cellar {
                Vec2::ZERO
            } else {
                vec2((self.time * 1.6).sin() * 70., 0.)
            })
        .round();
        self.pointer = cam.screen_to_world(i.mouse, c.viewport);
        let pos = cam.position;
        r.world.entity_mut(r.listener).unwrap().transform_mut().position = pos;
        if self.cellar && i.button(MouseButton::Left).pressed {
            let mut color = || {
                self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                0.3 + (self.seed >> 40) as f32 / 16777216. * 0.7
            };
            self.pins.push(Light2D::point(
                self.pointer,
                vec3(color(), color(), color()),
                170.,
                1.1,
            ));
        }
        if let Some((_, ttl)) = &mut self.flash {
            *ttl -= dt;
            if *ttl <= 0. {
                self.flash = None;
            }
        }
        if self.cellar && i.button(MouseButton::Right).pressed {
            self.flash = Some((self.pointer, 0.4));
            r.world.entity_mut(r.pulse).unwrap().transform_mut().position = self.pointer;
            let src = r.world.get_mut::<SceneAudioSource2D>(r.pulse).unwrap();
            src.mixer = c.world.resources.get::<Arc<AudioMixer>>().cloned();
            src.listener_position = pos;
            src.play_at(self.pointer);
        }
        r.world.update(dt);
    }
    fn render_world(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame) {
        let Ok(r) = &mut self.room else { return };
        let Some(cam) = r.world.resources.get::<ActiveCamera2D>().map(|a| a.camera) else {
            return;
        };
        let mut p = Presentation2D::fancy();
        p.render_scale = [
            RenderScale2D::auto(),
            RenderScale2D::native(),
            RenderScale2D::at(0.75),
            RenderScale2D::at(0.5),
        ][self.scale];
        if self.blur {
            p = p.with_blur(5., 1);
        }
        if self.crt {
            let mut tube = CrtParams2D::new();
            tube.enabled = true;
            tube.pixel_size = 3.;
            if !self.warp {
                tube.warp = [0.; 2];
            }
            p = p.with_crt(tube);
        }
        f.presentation = p;
        let mut l = Lighting2D::new(Vec3::splat(if self.cellar { 0.13 } else { 0.55 }));
        l.ambient_occlusion.enabled = self.ao;
        l.show_ambient_occlusion = self.show_ao;
        l.lighting_pixel_size = if self.pixel { 1. } else { 0. };
        l.time = self.time;
        l.y_up = true;
        if self.cellar {
            l.lights
                .push(Light2D::point(self.pointer, Vec3::ONE, 170., 1.1).with_size(4.));
            l.lights.extend_from_slice(&self.pins);
            if self.moon {
                l.lights.push(Light2D::directional(
                    -1.2,
                    vec3(0.55, 0.65, 0.9),
                    0.35,
                    500.,
                ));
            }
            if self.spot {
                l.lights.push(Light2D::spot(
                    r.center + vec2(0., 160.),
                    -1.57 + 0.7 * self.time.sin(),
                    0.7,
                    Vec3::ONE,
                    350.,
                    1.5,
                ));
            }
            if let Some((at, ttl)) = self.flash {
                l.lights
                    .push(Light2D::point(at, Vec3::ONE, 300., 7.5 * ttl));
            }
        }
        f.lighting = Some((l, cam.bounds()));
        f.transformed(cam.transform(c.viewport), |f| {
            draw_world(&mut r.world, f, 1.);
            if self.cellar {
                let at = r.center
                    + vec2(
                        230. * (self.time * 0.35).cos(),
                        110. * (self.time * 0.5).sin() - 30.,
                    );
                f.canvas.circle(at, 13., Color::rgb(1., 0.7, 0.3));
                if self.glow {
                    f.lighting
                        .as_mut()
                        .unwrap()
                        .0
                        .lights
                        .push(Light2D::point(at, vec3(1., 0.6, 0.18), 80., 1.).with_glow(1.));
                }
            }
        });
        if !self.shadows {
            let l = &mut f.lighting.as_mut().unwrap().0;
            l.occluders.clear();
            l.occlusion_mask = None;
            for light in &mut l.lights {
                light.cast_shadows = false;
            }
        }
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let s = match &self.room {
            Err(e) => format!("Scene load failed   {e}"),
            Ok(r) if r.world.resources.get::<ActiveCamera2D>().is_none() => {
                "No active camera".into()
            }
            Ok(_) if self.cellar => format!(
                "Left pin ({})   Right flash   C clear   S shadows {}   O AO {}   V AO only   P pixel   M moon   T spot   G glow",
                self.pins.len(),
                self.shadows,
                self.ao
            ),
            Ok(_) => format!(
                "C tube {}   W warp {}   B blur {}   P pan {}   F4 scale {}",
                self.crt,
                self.warp,
                self.blur,
                self.pan,
                ["auto", "native", "75%", "50%"][self.scale]
            ),
        };
        #[cfg(target_arch = "wasm32")]
        if let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("horizon-canvas"))
            .filter(|e| e.has_attribute("data-workflow"))
            && canvas.get_attribute("data-scale-caption").as_deref() != Some(s.as_str())
        {
            let _ = canvas.set_attribute("data-scale-caption", &s);
        }
        let _ = f
            .ui_canvas
            .text(&Font::ui(), &s, vec2(24., 88.), 17., Color::WHITE);
    }
}

// Freeze the cellar independently of the pointer and the live demo's clock.
// This keeps every scaler's input identical down to the light flicker phase.
impl Room {
    pub fn fixture(
        &mut self,
        c: &Scene2DContext<'_>,
        f: &mut Frame,
        blob: &Image,
        pixel_size: f32,
    ) {
        let cam = &mut self
            .world
            .get_mut::<Camera2DControllerComponent>(self.eye)
            .unwrap()
            .camera;
        cam.view_size = c.viewport.size() / pixel_size;
        cam.position = self.center;
        // This static fixture has no simulation turn. The controller only
        // publishes ActiveCamera2D during a positive update. Tile culling,
        // lighting and drawing must all use the same freshly framed view.
        let cam = *cam;
        self.world
            .resources
            .get_mut::<ActiveCamera2D>()
            .expect("registered cellar camera")
            .camera = cam;
        let mut l = Lighting2D::new(self.ambient);
        l.ambient_occlusion.enabled = true;
        l.y_up = true;
        l.add_light(
            Light2D::point(self.center + vec2(-120., 24.), Vec3::ONE, 170., 1.1).with_size(4.),
        );
        f.lighting = Some((l, cam.bounds()));
        f.transformed(cam.transform(c.viewport), |f| {
            draw_world(&mut self.world, f, 1.);
            f.canvas.sprite(
                blob,
                Rect::new(0., 16., 16., -16.),
                Rect::new(self.center.x - 64., self.center.y - 24., 48., 48.),
                Color::WHITE,
            );
        });
        for light in &mut f.lighting.as_mut().unwrap().0.lights {
            light.flicker = 0.;
        }
        let _ = f.canvas.text(
            &Font::ui(),
            "THE CELLAR  0123456789",
            c.viewport.center() + vec2(-105., c.viewport.height * 0.21),
            18.,
            Color::WHITE,
        );
    }
}
