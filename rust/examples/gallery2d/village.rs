//! VillageExample, VillageExample.People and VillageExample.Sky.
use crate::{GalleryScene, Rng};
use horizon::{
    content::MemorySource,
    graphics::Filter,
    input::GamepadInput as Pad,
    lighting::{Light2D, Lighting2D},
    physics2d::*,
    pipeline2d::ExposureParams,
    prelude::*,
    presentation::Presentation2D,
    tilemap::*,
};
use horizon_ui::{
    WidgetId,
    compositor::{ModuleId, UiCompositor},
    controls::Label,
    layout_script::UiLayout,
};
use std::collections::HashMap;
const FILES: &[(&str, &[u8])] = &[
    (
        "cave.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave.png") as &[u8],
    ),
    (
        "cave.tmx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave.tmx") as &[u8],
    ),
    (
        "cave.tsx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave.tsx") as &[u8],
    ),
    (
        "cave_ao.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave_ao.png") as &[u8],
    ),
    (
        "cave_normal.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave_normal.png")
            as &[u8],
    ),
    (
        "cave_specular.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/cave_specular.png")
            as &[u8],
    ),
    (
        "hero.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/hero.png") as &[u8],
    ),
    (
        "house_a.tmx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/house_a.tmx") as &[u8],
    ),
    (
        "house_b.tmx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/house_b.tmx") as &[u8],
    ),
    (
        "interior.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/interior.png") as &[u8],
    ),
    (
        "interior.tsx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/interior.tsx") as &[u8],
    ),
    (
        "interior_ao.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/interior_ao.png")
            as &[u8],
    ),
    (
        "interior_normal.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/interior_normal.png")
            as &[u8],
    ),
    (
        "interior_specular.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/interior_specular.png")
            as &[u8],
    ),
    (
        "lab.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab.png") as &[u8],
    ),
    (
        "lab.tmx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab.tmx") as &[u8],
    ),
    (
        "lab.tsx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab.tsx") as &[u8],
    ),
    (
        "lab_ao.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab_ao.png") as &[u8],
    ),
    (
        "lab_normal.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab_normal.png")
            as &[u8],
    ),
    (
        "lab_specular.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/lab_specular.png")
            as &[u8],
    ),
    (
        "npc.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/npc.png") as &[u8],
    ),
    (
        "town.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/town.png") as &[u8],
    ),
    (
        "town.tsx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/town.tsx") as &[u8],
    ),
    (
        "town_ao.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/town_ao.png") as &[u8],
    ),
    (
        "town_normal.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/town_normal.png")
            as &[u8],
    ),
    (
        "town_specular.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/town_specular.png")
            as &[u8],
    ),
    (
        "village.tmx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/village/village.tmx") as &[u8],
    ),
];
struct Artwork {
    images: HashMap<String, Image>,
    surfaces: HashMap<String, Image>,
}
impl TileImageResolver for Artwork {
    fn resolve(&mut self, path: &str) -> Option<Image> {
        self.images.get(path).cloned()
    }
    fn surface_map(&self, path: &str) -> Option<&Image> {
        self.surfaces.get(path)
    }
}
struct Person {
    home: Vec2,
    pos: Vec2,
    to: Vec2,
    face: Vec2,
    look: i32,
    says: String,
    wanders: bool,
    rest: f32,
    body: BodyHandle,
}
struct Streets {
    world: PhysicsWorld,
    hero: CharacterController2D,
    paths: TileMapPathfinder,
    people: Vec<Person>,
}
impl Streets {
    fn enter(map: &TileMap, at: Vec2, rng: &mut Rng) -> Self {
        let mut world = PhysicsWorld::new();
        world.set_gravity(Vec2::ZERO);
        let walls = world.create_body(BodyKind::Static, Vec2::ZERO);
        for b in map.build_colliders(None) {
            world
                .add_collider(
                    walls,
                    ColliderShape::rectangle(b.min, b.size),
                    ColliderRole::Solid,
                    "street",
                    false,
                )
                .unwrap();
        }
        let mut hero = CharacterController2D::new(&mut world, at, vec2(10., 8.), true);
        hero.max_speed = 64.;
        hero.acceleration = 900.;
        hero.deceleration = 1400.;
        let mut people = vec![];
        map.dispatch_objects(|objects| {
            objects
                .of_class("npc", |o| {
                    let p = &o.properties;
                    let home = o.position;
                    let body = world.create_body(BodyKind::Kinematic, home);
                    world
                        .add_collider(
                            body,
                            ColliderShape::rectangle(vec2(-5., -4.), vec2(10., 8.)),
                            ColliderRole::Solid,
                            "villager",
                            false,
                        )
                        .unwrap();
                    people.push(Person {
                        home,
                        pos: home,
                        to: home,
                        face: TileMapRooms::direction_of(&p.get_string("faces", "down")),
                        look: p.get_int("look", 0).clamp(0, 3),
                        says: p.get_string("says", "..."),
                        wanders: p.get_bool("wanders", true),
                        rest: rng.next_f32() * 2.8,
                        body,
                    });
                })
                .dispatch()
        });
        Self {
            world,
            hero,
            paths: TileMapPathfinder::new(map, None),
            people,
        }
    }
    fn pos(&self) -> Vec2 {
        self.world.body(self.hero.body).unwrap().position()
    }
    fn step(&mut self, dt: f32, map: &TileMap, rng: &mut Rng) {
        self.hero.update(&mut self.world, dt);
        for i in 0..self.people.len() {
            let n = &self.people[i];
            if !n.wanders {
                continue;
            }
            if n.rest > 0. {
                self.people[i].rest -= dt;
                continue;
            }
            if n.pos == n.to {
                let d = [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y][rng.next_usize(4)];
                let end = n.pos + d * map.tile_size;
                let (x, y) = map.world_to_tile(end);
                let free = x >= map.left
                    && y >= map.top
                    && x < map.left + map.width
                    && y < map.top + map.height
                    && !self.paths.is_solid(x, y)
                    && (end - n.home).abs().max_element() <= 48.
                    && end.distance(self.pos()) > 14.
                    && !self.people.iter().enumerate().any(|(j, p)| {
                        i != j && (p.pos.distance(end) < 12. || p.to.distance(end) < 12.)
                    });
                let n = &mut self.people[i];
                n.face = d;
                if free {
                    n.to = end;
                } else {
                    n.rest = 0.6;
                }
            } else {
                let n = &mut self.people[i];
                let delta = n.to - n.pos;
                let step = 16. * dt / 0.34;
                if delta.length() <= step {
                    n.pos = n.to;
                    n.rest = 0.6 + rng.next_f32() * 2.2;
                } else {
                    n.pos += delta.normalize() * step;
                }
                self.world.body_mut(n.body).unwrap().set_position(n.pos);
            }
        }
        self.world.step(dt);
    }
}
pub struct Village {
    rooms: TileMapRooms,
    street: Streets,
    art: Artwork,
    swarm: super::weather::Fireflies,
    fireflies: horizon::particles::CpuParticleSimulator,
    pond: Rect,
    due: f32,
    hud: UiCompositor,
    module: ModuleId,
    labels: [WidgetId; 3],
    time: f32,
    hour: f32,
    hurry: bool,
    ao: bool,
    exposure: bool,
    bloom: bool,
    eye: Vec2,
    face: Vec2,
    said: String,
    until: f32,
    rng: Rng,
    minute: i32,
}
impl Village {
    pub fn new(seed: u64) -> Result<Self, String> {
        let source = MemorySource::from_embedded(FILES).map_err(|e| e.to_string())?;
        let rooms =
            TileMapRooms::load_from_content(&source, "village.tmx").map_err(|e| e.to_string())?;
        let mut images = HashMap::new();
        for &(path, data) in FILES {
            if path.ends_with(".png") {
                images.insert(
                    path.to_owned(),
                    Image::decode(data, Filter::Nearest).map_err(|e| format!("{path}: {e}"))?,
                );
            }
        }
        let mut surfaces = HashMap::new();
        for room in &rooms.rooms {
            for path in room.map.image_paths() {
                if surfaces.contains_key(path) {
                    continue;
                }
                let img = images
                    .get(path)
                    .ok_or_else(|| format!("unresolved village image {path}"))?;
                let stem = path.trim_end_matches(".png");
                let normal = images.get(&format!("{stem}_normal.png"));
                let ao = images.get(&format!("{stem}_ao.png"));
                if normal.is_some() || ao.is_some() {
                    surfaces.insert(
                        path.to_string(),
                        img.surface_map(
                            normal,
                            ao,
                            room.map.properties.get_float("OcclusionMapStrength", 1.),
                        )
                        .map_err(|e| e.to_string())?,
                    );
                }
            }
        }
        let map = &rooms.outside().map;
        let pond = map.find_object("pond").ok_or("missing village pond")?;
        let pond = Rect::from_min_size(pond.min(), pond.size);
        let mut fireflies = horizon::particles::CpuParticleSimulator::with_seed(512, seed);
        fireflies.set_max_age(3.2);
        fireflies.set_gravity(vec2(0., 3.));
        let at = map
            .objects
            .iter()
            .find(|o| o.class.eq_ignore_ascii_case("spawn"))
            .ok_or("village spawn")?
            .position;
        let mut rng = Rng::new(seed);
        let street = Streets::enter(map, at, &mut rng);
        let mut hud = UiCompositor::new();
        let module = hud.create_named("village");
        let m = hud.module_mut(module).unwrap();
        let layout = UiLayout::load(
            &mut m.ui,
            include_str!("../../../Horizon.Testing/Assets/examples/ui/village_hud.layout.hor"),
            "village_hud.layout.hor",
        )?;
        layout.apply(m);
        let part = |name: &str| {
            layout
                .get(name)
                .filter(|&id| m.ui.get::<Label>(id).is_some())
                .ok_or_else(|| format!("missing village HUD label {name}"))
        };
        let labels = [part("place_name")?, part("clock")?, part("notice")?];
        Ok(Self {
            rooms,
            street,
            art: Artwork { images, surfaces },
            swarm: Default::default(),
            fireflies,
            pond,
            due: 0.,
            hud,
            module,
            labels,
            time: 0.,
            hour: 16.75,
            hurry: false,
            ao: true,
            exposure: true,
            bloom: true,
            eye: at,
            face: -Vec2::Y,
            said: String::new(),
            until: 0.,
            rng,
            minute: -1,
        })
    }
    fn talk(&mut self) {
        let hero = self.street.pos();
        if let Some(n) = self
            .street
            .people
            .iter_mut()
            .filter(|n| n.pos.distance(hero) < 22.)
            .min_by(|a, b| {
                a.pos
                    .distance_squared(hero)
                    .total_cmp(&b.pos.distance_squared(hero))
            })
        {
            let d = hero - n.pos;
            n.face = if d.x.abs() > d.y.abs() {
                Vec2::X * d.x.signum()
            } else {
                Vec2::Y * d.y.signum()
            };
            n.rest = 3.;
            self.said.clone_from(&n.says);
            self.until = self.time + 4.5;
        }
    }
    fn sky(&self) -> Lighting2D {
        let t = ((self.hour - 6.) / 12.).clamp(0., 1.);
        let sun = (t * std::f32::consts::PI).sin().max(0.);
        let smooth = |x: f32| {
            let a = x.clamp(0., 1.);
            a * a * (3. - 2. * a)
        };
        let day = smooth(sun / 0.28);
        let night = 1. - smooth(sun / 0.1);
        let outside = if self.rooms.current == self.rooms.outside {
            1.
        } else {
            ((self.rooms.outside().opacity() - self.rooms.dim) / (1. - self.rooms.dim))
                .clamp(0., 1.)
        };
        let map = &self.rooms.current().map;
        let sky = vec3(0.14, 0.16, 0.32).lerp(vec3(0.5, 0.52, 0.5), day);
        let mut l = Lighting2D::new(
            map.properties
                .get_color("ambient", Vec4::splat(0.25))
                .truncate()
                .lerp(sky, outside),
        );
        l.time = self.time;
        l.y_up = true;
        l.lighting_pixel_size = 1.;
        l.shadow_softness = 5.;
        l.ambient_occlusion.enabled = self.ao;
        l.wall_height = map.properties.get_float("WallHeight", 40.);
        map.apply_shadow_casters_to_lighting(&mut l);
        l.add_light(Light2D::directional(
            (t - 1.) * std::f32::consts::PI,
            vec3(1., 0.62, 0.34).lerp(vec3(1., 0.97, 0.9), sun),
            sun.powf(0.55) * 0.6 * outside,
            150. - 124. * sun,
        ));
        l.add_light(Light2D::directional(
            -1.1,
            vec3(0.5, 0.6, 0.95),
            0.3 * night * outside,
            95.,
        ));
        for room in self.rooms.rooms.iter().filter(|r| r.is_showing()) {
            for o in room
                .map
                .objects
                .iter()
                .filter(|o| o.class.eq_ignore_ascii_case("light"))
            {
                let p = &o.properties;
                let intensity = p.get_float("light_intensity", 1.)
                    * room.opacity()
                    * if p.get_bool("night", false) {
                        night
                    } else {
                        1.
                    };
                if intensity <= 0.01 {
                    continue;
                }
                let mut light = Light2D::point(
                    o.position,
                    p.get_color("light_colour", Vec4::ONE).truncate(),
                    p.get_float("light_radius", 70.),
                    intensity,
                )
                .with_glow(p.get_float("light_glow", 0.));
                light.cast_shadows = p.get_bool("light_shadows", true);
                l.add_light(light);
            }
        }
        l
    }
}
impl GalleryScene for Village {
    fn fixed_update(&mut self, dt: f32) {
        self.street
            .step(dt, &self.rooms.current().map, &mut self.rng);
        if let Some((from, index)) = self.rooms.walk(self.street.pos())
            && self.rooms.current != from
        {
            let (to, door) = self.rooms.room(from).doors[index].other().unwrap();
            let r = self.rooms.room(to);
            let d = &r.doors[door];
            self.street = Streets::enter(&r.map, d.landing(r.map.tile_size), &mut self.rng);
            if d.direction != Vec2::ZERO {
                self.face = -d.direction;
            }
            self.said = if to == self.rooms.outside {
                "out again".into()
            } else {
                format!("inside {}", r.name.to_lowercase())
            };
            self.until = self.time + 2.;
        }
        self.rooms.update_state(dt);
    }
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        self.time += dt;
        let i = c.input;
        let pad = i.gamepads.first();
        let hit = |k, b| i.pressed(k) || pad.is_some_and(|p| p.was_pressed(b));
        for (k, b, flag) in [
            (Key::O, Pad::RightBumper, &mut self.ao),
            (Key::G, Pad::LeftBumper, &mut self.exposure),
            (Key::V, Pad::LeftStick, &mut self.bloom),
            (Key::T, Pad::Y, &mut self.hurry),
        ] {
            if hit(k, b) {
                *flag = !*flag;
            }
        }
        self.hour = (self.hour + dt / 9. * if self.hurry { 12. } else { 1. }) % 24.;
        if hit(Key::N, Pad::X) {
            self.hour = [5.5, 12., 17.5, 23.]
                .into_iter()
                .find(|h| *h > self.hour)
                .unwrap_or(5.5);
        }
        let sunlight = ((self.hour - 6.) * std::f32::consts::PI / 12.)
            .sin()
            .max(0.);
        if self.rooms.current == self.rooms.outside {
            self.due += dt * 7. * (1. - (sunlight / 0.1).clamp(0., 1.));
            while self.due >= 1. {
                self.due -= 1.;
                let p = self.pond.min()
                    + self.pond.size() * vec2(self.rng.next_f32(), self.rng.next_f32());
                self.fireflies.add_cone(
                    p,
                    Vec2::from_angle(self.rng.next_f32() * std::f32::consts::TAU),
                    0.5,
                    1,
                    5.,
                );
            }
        }
        self.swarm.update(&mut self.fireflies, dt);
        let stick = pad.map_or(Vec2::ZERO, |p| {
            let held = |b| p.is_down(b) as u8 as f32;
            p.state.left_stick
                + vec2(
                    held(Pad::DPadRight) - held(Pad::DPadLeft),
                    held(Pad::DPadUp) - held(Pad::DPadDown),
                )
        });
        let d = (i.direction(Key::A, Key::D, Key::S, Key::W)
            + i.direction(Key::Left, Key::Right, Key::Down, Key::Up)
            + stick)
            .clamp_length_max(1.);
        self.street.hero.move_input = d;
        if d.length_squared() > 0.01 {
            self.face = d.normalize();
        }
        if hit(Key::E, Pad::A) || i.pressed(Key::Space) {
            self.talk();
        }
        let map = &self.rooms.outside().map;
        let half = (c.viewport.size() / 4.).min(map.size()) * 0.5;
        self.eye = self
            .eye
            .lerp(self.street.pos(), 1. - (-7. * dt).exp())
            .clamp(map.min() + half, map.min() + map.size() - half);
        let ui = &mut self.hud.module_mut(self.module).unwrap().ui;
        let [place, clock, notice] = self.labels;
        let minute = (self.hour * 60.) as i32;
        if minute != self.minute {
            ui.get_mut::<Label>(clock).unwrap().set_text(format!(
                "{:02}:{:02}",
                minute / 60,
                minute % 60
            ));
            self.minute = minute;
        }
        let hint = if self.time < self.until {
            &self.said
        } else {
            "E talk    N skip time    T hurry    O AO    V bloom    G exposure"
        };
        for (id, text) in [(place, self.rooms.current().name.as_str()), (notice, hint)] {
            if ui.get::<Label>(id).unwrap().text() != text {
                ui.get_mut::<Label>(id).unwrap().set_text(text);
            }
        }
        self.hud.update(i, c.viewport, dt);
    }
    fn render_world(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame) {
        let mut cam = Camera2D::new(c.viewport.size() / 4.);
        cam.position = self.eye;
        let mut p = Presentation2D::fancy();
        if self.bloom {
            p = p.with_bloom(0.7, 0.3, 2);
        }
        if self.exposure {
            p = p.with_exposure(ExposureParams {
                enabled: true,
                ..Default::default()
            });
        }
        f.presentation = p;
        f.lighting = Some((self.sky(), cam.bounds()));
        let gpu = self
            .swarm
            .draw(c, f, cam.transform(c.viewport), &mut self.fireflies);
        f.transformed(cam.transform(c.viewport), |f| {
            for foreground in [false, true] {
                for room in self.rooms.rooms.iter().filter(|r| r.is_showing()) {
                    let opts = TileDrawOptions::default()
                        .with_view(cam.bounds())
                        .with_camera_center(self.eye)
                        .with_foreground(Some(foreground));
                    room.map.draw_to_canvas(&mut f.canvas, &mut self.art, opts);
                }
                if foreground {
                    continue;
                }
                if !gpu && self.rooms.current == self.rooms.outside {
                    for p in self.fireflies.states() {
                        f.canvas
                            .circle(p.position, 1., Color::rgba(0.8, 1., 0.35, p.life));
                        f.lighting.as_mut().unwrap().0.add_light(
                            Light2D::point(p.position, vec3(0.8, 1., 0.35), 8., p.life * 0.6)
                                .with_glow(0.2),
                        );
                    }
                }
                let mut draw = |name: &str, at: Vec2, col: i32, row: i32, flip: bool| {
                    f.canvas.sprite(
                        &self.art.images[name],
                        Rect::new(
                            ((col + flip as i32) * 16) as f32,
                            ((row + 1) * 16) as f32,
                            if flip { -16. } else { 16. },
                            -16.,
                        ),
                        Rect::new(at.x - 8., at.y - 6., 16., 16.),
                        Color::WHITE,
                    );
                };
                for n in &self.street.people {
                    let col = if n.face.y > 0.5 {
                        2
                    } else if n.face.x.abs() > 0.5 {
                        1
                    } else {
                        0
                    };
                    let hop = (n.pos.distance(n.to) / 16. * std::f32::consts::PI).sin() * 2.;
                    draw("npc.png", n.pos + Vec2::Y * hop, col, n.look, n.face.x < 0.);
                }
                let row = if self.face.y < -0.5 {
                    0
                } else if self.face.y > 0.5 {
                    1
                } else if self.face.x > 0. {
                    2
                } else {
                    3
                };
                let col = if self
                    .street
                    .world
                    .body(self.street.hero.body)
                    .unwrap()
                    .velocity()
                    .length()
                    > 1.
                {
                    (self.time / 0.14) as i32 % 3
                } else {
                    1
                };
                draw("hero.png", self.street.pos(), col, row, false);
            }
        });
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        self.hud.draw(&mut f.ui_canvas);
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!("Fireflies {}", self.swarm.mode()),
            vec2(24., 84.),
            16.,
            Color::WHITE,
        );
    }
}
