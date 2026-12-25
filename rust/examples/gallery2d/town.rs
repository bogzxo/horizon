//! Horizon.Testing/Examples/Showcase/TownExample.cs.
use crate::{
    GalleryScene, Rng,
    worlds::{self, Room},
};
use horizon::{
    camera::{ActiveCamera2D, Camera2DControllerComponent},
    components2d::{SortKey, SpriteQueue, TileMapComponent, enable_sorting, flush},
    input::GamepadInput as Pad,
    lighting::{Light2D, Lighting2D},
    physics2d::*,
    prelude::*,
    presentation::{CrtParams2D, Presentation2D},
    tween::Easing,
};
use horizon_ui::{
    WidgetId,
    compositor::{ModuleId, UiCompositor},
    controls::{Label, ProgressBar},
    layout_script::UiLayout,
};
pub struct Town {
    room: Room,
    world: PhysicsWorld,
    hero: CharacterController2D,
    blob: Image,
    eye: Vec2,
    min: Vec2,
    size: Vec2,
    view: Vec2,
    rain: super::weather::Rain,
    raining: bool,
    due: f32,
    rng: Rng,
    lantern: bool,
    bloom: bool,
    tube: bool,
    hud: UiCompositor,
    module: ModuleId,
    notice: WidgetId,
    street: WidgetId,
    zones: Vec<(Vec2, Vec2, String)>,
    signs: Vec<(Vec2, String)>,
    squash: Vec2,
    elapsed: f32,
    age: f32,
    sky: Color,
}
impl Town {
    pub fn new(seed: u64) -> Result<Self, String> {
        let mut room = worlds::load(false)?;
        enable_sorting(&mut room.world);
        let id = room.world.find("room").ok_or("missing street")?;
        let tiles = room
            .world
            .get_mut::<TileMapComponent>(id)
            .ok_or("missing TileMap")?;
        let map = tiles.map().ok_or("street was not loaded")?;
        let (min, size) = (map.min(), map.size());
        let sky = map
            .background_color
            .map_or(Color::rgb(0.1, 0.13, 0.24), |c| {
                Color::rgba(c.x, c.y, c.z, c.w)
            });
        let mut spawn = None;
        let mut zones = vec![];
        let mut signs = vec![];
        map.dispatch_objects(|objects| {
            objects
                .of_class("spawn", |o| spawn = Some(o.position))
                .of_class("zone", |o| {
                    zones.push((
                        o.min(),
                        o.min() + o.size,
                        format!("under the {}, out of the rain", o.name),
                    ))
                })
                .of_class("sign", |o| {
                    signs.push((
                        o.position,
                        format!(
                            "the sign says {:?}",
                            o.properties.get_string("label", "a sign")
                        ),
                    ))
                })
                .dispatch()
        });
        let spawn = spawn.ok_or("town.tmx has no spawn")?;
        let mut world = PhysicsWorld::new();
        world.set_gravity(vec2(0., -620.));
        let ground = world.create_body(BodyKind::Static, Vec2::ZERO);
        for b in map.build_colliders(None) {
            world
                .add_collider(
                    ground,
                    ColliderShape::rectangle(b.min, b.size),
                    ColliderRole::Solid,
                    "street",
                    b.one_way,
                )
                .ok_or("street fixture")?;
        }
        for x in [min.x - 16., min.x + size.x] {
            world
                .add_collider(
                    ground,
                    ColliderShape::rectangle(vec2(x, min.y - 200.), vec2(16., size.y + 600.)),
                    ColliderRole::Solid,
                    "boundary",
                    false,
                )
                .ok_or("street boundary")?;
        }
        tiles.parallax_origin = Some(spawn);
        let mut hero = CharacterController2D::new(&mut world, spawn, Vec2::splat(10.), false);
        hero.max_speed = 88.;
        hero.jump_speed = 225.;
        let rain = super::weather::Rain::town(&mut world);
        let mut hud = UiCompositor::new();
        let module = hud.create_named("town");
        let m = hud.module_mut(module).unwrap();
        let layout = UiLayout::load(
            &mut m.ui,
            include_str!("../../../Horizon.Testing/Assets/examples/ui/town_hud.layout.hor"),
            "town_hud.layout.hor",
        )?;
        layout.apply(m);
        let street = layout
            .get("street")
            .filter(|&id| m.ui.get::<ProgressBar>(id).is_some())
            .ok_or("town HUD street progress bar")?;
        let notice = layout
            .get("notice")
            .filter(|&id| m.ui.get::<Label>(id).is_some())
            .ok_or("town HUD notice label")?;
        let blob = Image::decode(
            include_bytes!("../../../Horizon.Testing/Assets/examples/sprites/blob.png"),
            horizon::graphics::Filter::Nearest,
        )
        .map_err(|e| e.to_string())?;
        Ok(Self {
            room,
            world,
            hero,
            blob,
            eye: spawn,
            min,
            size,
            view: vec2(1600., 900.) / 3.,
            rain,
            raining: true,
            due: 0.,
            rng: Rng::new(seed),
            lantern: true,
            bloom: true,
            tube: true,
            hud,
            module,
            notice,
            street,
            zones,
            signs,
            squash: Vec2::ONE,
            elapsed: 1.,
            age: 0.,
            sky,
        })
    }
}
impl GalleryScene for Town {
    fn clear_color(&self) -> Color {
        self.sky
    }
    fn fixed_update(&mut self, dt: f32) {
        self.hero.update(&mut self.world, dt);
        self.elapsed += dt;
        for event in self.hero.events() {
            match event {
                CharacterEvent2D::Jumped => {
                    self.squash = vec2(0.8, 1.22);
                    self.elapsed = 0.;
                }
                CharacterEvent2D::Landed { fall_speed } if *fall_speed > 150. => {
                    self.squash = vec2(1.28, 0.72);
                    self.elapsed = 0.;
                }
                _ => {}
            }
        }
        if self.raining {
            self.due += dt * 260.;
            while self.due >= 1. {
                self.due -= 1.;
                let at = self.eye
                    + vec2(
                        (self.rng.next_f32() * 2. - 1.) * (self.view.x * 0.5 + 40.),
                        self.view.y * 0.5 + 8.,
                    );
                let velocity = Vec2::from_angle((self.rng.next_f32() - 0.5) * 0.04)
                    .rotate(vec2(-0.15, -1.).normalize())
                    * 260.;
                self.rain
                    .emit(&mut self.world, ParticleState2D::new(at, velocity));
            }
        }
        self.world.step(dt);
        self.rain.step(dt);
        self.room.world.fixed_update(dt);
    }
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        let i = c.input;
        let pad = i.gamepads.first();
        for (key, flag) in [
            (Key::C, &mut self.tube),
            (Key::V, &mut self.bloom),
            (Key::R, &mut self.raining),
            (Key::L, &mut self.lantern),
        ] {
            if i.pressed(key) {
                *flag = !*flag;
            }
        }
        let down = |k| i.down(k) as u8 as f32;
        let stick = pad.map_or(0., |p| {
            p.state.left_stick.x + p.is_down(Pad::DPadRight) as u8 as f32
                - p.is_down(Pad::DPadLeft) as u8 as f32
        });
        self.hero.move_input = Vec2::X
            * (down(Key::D) - down(Key::A) + down(Key::Right) - down(Key::Left) + stick)
                .clamp(-1., 1.);
        let jump = [Key::W, Key::Up, Key::Space];
        self.hero.holding_jump =
            jump.iter().any(|&k| i.down(k)) || pad.is_some_and(|p| p.is_down(Pad::A));
        if jump.iter().any(|&k| i.pressed(k)) || pad.is_some_and(|p| p.was_pressed(Pad::A)) {
            self.hero.jump();
        }
        let pos = self.world.body(self.hero.body).unwrap().position();
        self.age += dt;
        self.view = c.viewport.size() / 3.;
        let half = self.view.min(self.size) * 0.5;
        self.eye = self
            .eye
            .lerp(pos + vec2(0., 40.), 1. - (-5. * dt).exp())
            .clamp(self.min + half, self.min + self.size - half);
        let cam = &mut self
            .room
            .world
            .get_mut::<Camera2DControllerComponent>(self.room.eye)
            .unwrap()
            .camera;
        cam.position = self.eye;
        cam.view_size = self.view;
        self.room.world.update(dt);
        let mut says = "";
        for (min, max, text) in &self.zones {
            if pos.x > min.x && pos.x < max.x && pos.y >= min.y - 1. && pos.y < max.y {
                says = text;
            }
        }
        for (at, text) in &self.signs {
            if pos.distance(*at) < 20. {
                says = text;
            }
        }
        let ui = &mut self.hud.module_mut(self.module).unwrap().ui;
        ui.get_mut::<ProgressBar>(self.street).unwrap().value =
            ((pos.x - self.min.x) / self.size.x).clamp(0., 1.);
        let label = ui.get_mut::<Label>(self.notice).unwrap();
        if label.text() != says {
            label.set_text(says);
        }
        self.hud.update(i, c.viewport, dt);
    }
    fn render_world(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame) {
        let Some(cam) = self
            .room
            .world
            .resources
            .get::<ActiveCamera2D>()
            .map(|a| a.camera)
        else {
            return;
        };
        let body = self.world.body(self.hero.body).unwrap();
        let pos = body.position();
        let mut p = Presentation2D::fancy();
        if self.bloom {
            p = p.with_bloom(0.7, 0.3, 2);
        }
        if self.tube {
            p = p.with_crt(CrtParams2D {
                enabled: true,
                pixel_size: 3.,
                warp: [1. / 64., 1. / 48.],
                ..Default::default()
            });
        }
        f.presentation = p;
        let mut l = Lighting2D::new(vec3(0.24, 0.26, 0.36));
        l.ambient_occlusion.enabled = true;
        l.lighting_pixel_size = 1.;
        l.time = self.age;
        l.y_up = true;
        if self.lantern {
            let mut lamp =
                Light2D::point(pos + vec2(0., 6.), vec3(1., 0.85, 0.6), 70., 0.9).with_size(3.);
            lamp.cast_shadows = false;
            l.add_light(lamp);
        }
        f.lighting = Some((l, cam.bounds()));
        f.transformed(cam.transform(c.viewport), |f| {
            // Submit the actor between the map component's background (-1) and foreground (+1).
            let world = &mut self.room.world;
            world.resources.get::<SpriteQueue>().unwrap().clear();
            world.draw_interpolated(f, 1.);
            let (row, frames, delay) = if self.hero.grounded && body.velocity().x.abs() < 8. {
                (0., 4, 0.18)
            } else {
                (1., 6, 0.1)
            };
            let col = ((self.age / delay) as usize % frames) as f32;
            let flip = self.hero.facing.x < 0.;
            let source = Rect::new(
                (col + if flip { 1. } else { 0. }) * 16.,
                (row + 1.) * 16.,
                if flip { -16. } else { 16. },
                -16.,
            );
            let size = self.squash.lerp(
                Vec2::ONE,
                Easing::OutBack.apply((self.elapsed / 0.24).min(1.)),
            ) * 16.;
            let blob = self.blob.clone();
            world.resources.get::<SpriteQueue>().unwrap().submit(
                SortKey::new(0, 0),
                move |canvas| {
                    canvas.sprite(
                        &blob,
                        source,
                        Rect::new(pos.x - size.x * 0.5, pos.y, size.x, size.y),
                        Color::WHITE,
                    );
                },
            );
            flush(world, f);
        });
        self.rain
            .draw(&mut self.world, c, f, cam.transform(c.viewport));
    }
    fn render_ui(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        self.hud.draw(&mut f.ui_canvas);
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "A / D walk    Space jump    R rain {}    L lantern    C tube    V bloom",
                self.rain.mode()
            ),
            vec2(24., c.viewport.height - 60.),
            16.,
            Color::WHITE,
        );
    }
}
