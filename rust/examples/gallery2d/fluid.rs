//! Three connected basins from Horizon.Testing/Examples/Game/FluidExample.cs.
//! Own the raw solver here. Only the fixed callback advances it.
use super::{GalleryScene, Rng};
use horizon::{physics2d::*, prelude::*};

const GRAVITY: Vec2 = Vec2::new(0., -500.);
const SPOUT: Vec2 = Vec2::new(-1600. / 3., 410.);
pub struct Basins {
    camera: Camera2D,
    world: PhysicsWorld,
    walls: [Rect; 6],
    water: usize,
    sand: usize,
    rain: super::weather::Rain,
    block: BodyHandle,
    hose: bool,
    raining: bool,
    debug: bool,
    mouse: Vec2,
    pour: Option<usize>,
    due: [f32; 3],
    rng: Rng,
}
impl Basins {
    pub fn new(seed: u64) -> Self {
        let mut world = PhysicsWorld::new();
        world.set_gravity(vec2(0., -1500.));
        let walls = [
            Rect::new(-800., -450., 1600., 24.),
            Rect::new(-800., -450., 24., 900.),
            Rect::new(776., -450., 24., 900.),
            Rect::new(-800. / 3. - 12., -426., 24., 135.),
            Rect::new(800. / 3. - 12., -426., 24., 81.),
            Rect::new(SPOUT.x - 40., -366., 80., 24.),
        ];
        let basin = world.create_body(BodyKind::Static, Vec2::ZERO);
        for r in walls {
            world
                .add_collider(
                    basin,
                    ColliderShape::rectangle(vec2(r.x, r.y), r.size()),
                    ColliderRole::Solid,
                    "basin",
                    false,
                )
                .unwrap();
        }
        let block = world.create_body(BodyKind::Dynamic, vec2(0., -10000.));
        world
            .add_collider(
                block,
                ColliderShape::rectangle(Vec2::splat(-28.), Vec2::splat(56.)),
                ColliderRole::Solid,
                "crate",
                false,
            )
            .unwrap();
        let water = world.create_fluid_particle_group(8192);
        let sand = world.create_fluid_particle_group(4096);
        for id in [water, sand] {
            let group = world.fluid_group_mut(id).unwrap();
            group.set_radius(3.);
            group.set_gravity(GRAVITY);
            group.set_max_age(45.);
            group.set_max_life(45.);
            group.set_friction(if id == water { 1. } else { 12. });
            if id == sand {
                group.set_spread(0.);
            }
        }
        let rain = super::weather::Rain::fluid(&mut world);
        Self {
            camera: Camera2D::new(vec2(1600., 900.)),
            world,
            walls,
            water,
            sand,
            rain,
            block,
            hose: true,
            raining: true,
            debug: true,
            mouse: Vec2::ZERO,
            pour: None,
            due: [0.; 3],
            rng: Rng::new(seed),
        }
    }
    fn emit(&mut self, source: usize, dt: f32, target: Option<(usize, Vec2)>) {
        let rain = target.is_none();
        self.due[source] += dt * if rain { 300. } else { 400. };
        let count = (self.due[source] as usize).min(64);
        self.due[source] = self.due[source].fract();
        for _ in 0..count {
            if let Some((id, origin)) = target {
                let offset = vec2(self.rng.range_f32(-12., 12.), self.rng.range_f32(-6., 6.));
                self.world
                    .fluid_group_mut(id)
                    .unwrap()
                    .add(&[ParticleState2D::new(origin + offset, vec2(0., -120.))]);
            } else {
                let p = ParticleState2D::new(
                    vec2(self.rng.range_f32(-752., 752.), 426.),
                    vec2(0., -200.),
                );
                self.rain.emit(&mut self.world, p);
            }
        }
    }
}
impl GalleryScene for Basins {
    fn fixed_update(&mut self, dt: f32) {
        if self.hose && self.world.fluid_group(self.water).unwrap().len() < 7000 {
            self.emit(0, dt, Some((self.water, SPOUT)));
        }
        if let Some(id) = self.pour {
            self.emit(1, dt, Some((id, self.mouse)));
        }
        if self.raining {
            self.emit(2, dt, None);
        }
        self.world.step(dt);
        self.rain.step(dt);
    }
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, _: f32, _: bool) {
        let i = ctx.input;
        self.mouse = self.camera.screen_to_world(i.mouse, ctx.viewport);
        self.pour = if i.button(MouseButton::Left).down {
            Some(self.water)
        } else if i.button(MouseButton::Right).down {
            Some(self.sand)
        } else {
            None
        };
        if i.pressed(Key::P) {
            self.hose = !self.hose;
        }
        if i.pressed(Key::R) {
            self.raining = !self.raining;
        }
        if i.pressed(Key::D) {
            self.debug = !self.debug;
        }
        if i.pressed(Key::C) {
            for id in [self.water, self.sand] {
                self.world.fluid_group_mut(id).unwrap().clear();
            }
        }
        if i.pressed(Key::Space) {
            self.world
                .apply_radial_impulse(self.mouse, 160., 500., RadialTargets::Particles, None);
        }
        if i.pressed(Key::B) {
            let b = self.world.body_mut(self.block).unwrap();
            b.set_position(self.mouse);
            b.set_velocity(Vec2::ZERO);
        }
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame) {
        f.clear_color = Color::rgba(0.02, 0.02, 0.04, 1.0);
        f.transformed(self.camera.transform(ctx.viewport), |f| {
            let c = &mut f.canvas;
            for r in self.walls {
                c.fill_rect(r, Color::rgb(0.18, 0.22, 0.27));
                if self.debug {
                    c.stroke_rect(r, 0., 1., Color::WHITE);
                }
            }
            let p = self.world.body(self.block).unwrap().position();
            c.fill_rect(
                Rect::new(p.x - 28., p.y - 28., 56., 56.),
                Color::rgb(0.62, 0.34, 0.2),
            );
            for (particles, size, start, end) in [
                (
                    self.world.fluid_group(self.water).unwrap().particles(),
                    3.,
                    vec3(0.2, 0.55, 1.),
                    vec3(0., 0.1, 0.5),
                ),
                (
                    self.world.fluid_group(self.sand).unwrap().particles(),
                    3.,
                    vec3(0.95, 0.8, 0.45),
                    vec3(0.5, 0.35, 0.1),
                ),
            ] {
                for p in particles {
                    let rgb = end.lerp(start, p.life);
                    c.circle(p.position, size, Color::rgb(rgb.x, rgb.y, rgb.z));
                }
            }
        });
        self.rain
            .draw(&mut self.world, ctx, f, self.camera.transform(ctx.viewport));
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let group = self.world.fluid_group(self.water).unwrap();
        let water = group.len();
        let mut counts = [0usize; 3];
        let mut tops = [-450.0f32; 3];
        for p in group.particles() {
            let basin = if p.position.x < -800.0 / 3.0 {
                0
            } else if p.position.x < 800.0 / 3.0 {
                1
            } else {
                2
            };
            counts[basin] += 1;
            tops[basin] = tops[basin].max(p.position.y);
        }
        let sand = self.world.fluid_group(self.sand).unwrap().len();
        let mode = self.rain.mode();
        let status = format!(
            "Left water {water} [{} up to {:.0}, {} up to {:.0}, {} up to {:.0}]   Right sand {sand}   P hose   R rain {mode}   Space shockwave   B crate   C clear   D outlines",
            counts[0], tops[0], counts[1], tops[1], counts[2], tops[2]
        );
        let _ = f
            .ui_canvas
            .text(&Font::ui(), &status, vec2(24., 84.), 16., Color::WHITE);
    }
}
