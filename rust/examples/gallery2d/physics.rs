//! PhysicsCheck.cs. Use a private 120 Hz solver and bound the number of steps per update.
use crate::{
    GalleryScene,
    report::{CheckTally, TestChecks},
};
use horizon::{physics2d::*, prelude::*};
const DT: f32 = 1. / 120.;
const GRAVITY: f32 = 1200.;
const LAUNCH: u32 = 870;
const STAGE_LIMIT: u32 = 240; // Two seconds each for ascent and return.
const JUMP_END: u32 = LAUNCH + 2 * STAGE_LIMIT;
const BOXES: [(f32, f32, f32, f32); 5] = [
    (-800., -350., 1600., 50.),
    (-60., -300., 40., 6.),
    (120., -300., 30., 120.),
    (400., -300., 10., 160.),
    (640., -300., 10., 160.),
];
pub struct Physics {
    crates: [BodyHandle; 3],
    ball: BodyHandle,
    bounced: bool,
    before: Vec2,
    world: PhysicsWorld,
    hero: CharacterController2D,
    water: usize,
    tick: u32,
    launch_y: f32,
    jumped: bool,
    rose: bool,
    descending: Option<u32>,
    landed: bool,
    peak: f32,
    checks: TestChecks,
}
impl Physics {
    pub fn new() -> Self {
        let mut world = PhysicsWorld::new();
        world.set_gravity(vec2(0., -GRAVITY));
        let ground = world.create_body(BodyKind::Static, Vec2::ZERO);
        for (x, y, w, h) in BOXES {
            world
                .add_collider(
                    ground,
                    ColliderShape::rectangle(vec2(x, y), vec2(w, h)),
                    ColliderRole::Solid,
                    "ground",
                    false,
                )
                .unwrap();
        }
        let crates = [vec2(-600., 200.), vec2(-520., 200.), vec2(-440., 350.)].map(|at| {
            let id = world.create_body(BodyKind::Dynamic, at);
            world
                .add_collider(
                    id,
                    ColliderShape::rectangle(Vec2::splat(-14.), Vec2::splat(28.)),
                    ColliderRole::Solid,
                    "crate",
                    false,
                )
                .unwrap();
            id
        });
        world.body_mut(crates[1]).unwrap().set_gravity_scale(0.5);
        world.body_mut(crates[2]).unwrap().set_max_fall_speed(200.);
        let ball = world.create_body(BodyKind::Dynamic, vec2(-300., 100.));
        world
            .add_collider(
                ball,
                ColliderShape::circle(Vec2::ZERO, 12.),
                ColliderRole::Solid,
                "ball",
                false,
            )
            .unwrap();
        world.body_mut(ball).unwrap().set_material(BodyMaterial {
            restitution: 0.6,
            ..Default::default()
        });
        let hero =
            CharacterController2D::new(&mut world, vec2(-150., -290.), vec2(16., 24.), false);
        let water = world.create_fluid_particle_group(2048);
        let g = world.fluid_group_mut(water).unwrap();
        g.set_radius(3.);
        g.set_friction(1.);
        g.set_max_life(0.);
        g.set_max_age(1000.);
        g.set_gravity(vec2(0., -GRAVITY));
        Self {
            crates,
            ball,
            bounced: false,
            before: Vec2::ZERO,
            world,
            hero,
            water,
            tick: 0,
            launch_y: f32::NAN,
            jumped: false,
            rose: false,
            descending: None,
            landed: false,
            peak: f32::NEG_INFINITY,
            checks: TestChecks::new("Physics"),
        }
    }
    fn step(&mut self) {
        let h = &mut self.hero;
        let p = self.world.body(h.body).unwrap().position();
        let [full, half, heavy] = self.crates.map(|id| self.world.body(id).unwrap());
        let ball = self.world.body(self.ball).unwrap();
        self.bounced |= ball.velocity().y > 1.;
        match self.tick {
            36 => {
                let fall = 200. - full.position().y;
                self.checks.check(
                    "half gravity falls half as far",
                    fall > 10. && ((200. - half.position().y) / fall - 0.5).abs() < 0.1,
                );
                self.checks.check(
                    "maximum fall speed",
                    (heavy.velocity().y + 200.).abs() <= 2.,
                );
            }
            516 => {
                self.checks.check(
                    "crate rests touching the floor",
                    (full.position().y + 286.).abs() <= 1.
                        && full.velocity() == Vec2::ZERO
                        && self
                            .world
                            .collider(full.colliders()[0])
                            .is_some_and(|shape| shape.is_touching()),
                );
                self.checks.check(
                    "ball bounces then stops on the floor",
                    self.bounced
                        && (ball.position().y + 288.).abs() <= 1.5
                        && ball.velocity().y.abs() < 1.,
                );
            }
            1125 => {
                let d = heavy.position() - self.before;
                self.checks.check(
                    "radial impulse moves crate up and right",
                    d.x > 3. && d.y > 3.,
                );
            }

            30 => h.move_input = Vec2::X,
            390 => {
                self.checks.check(
                    "stops flush against slab",
                    h.grounded && (p.x + 68.).abs() <= 1.,
                );
                h.jump();
            }
            LAUNCH => {
                self.checks.check(
                    "jumps slab and stops flush at wall",
                    h.grounded && (p.x - 112.).abs() <= 2. && (p.y + 300.).abs() <= 1.,
                );
                self.launch_y = p.y;
                h.move_input = Vec2::ZERO;
                h.holding_jump = true;
                h.jump();
            }
            1110 => {
                self.before = heavy.position();
                self.world.apply_radial_impulse(
                    self.before - Vec2::splat(30.),
                    100.,
                    500.,
                    RadialTargets::All,
                    None,
                );
            }
            JUMP_END => {
                // PhysicsCheck.cs starts its peak at zero in a negative-Y room
                // and uses spawn Y instead of the floor. Measure actual travel.
                let rise = self.peak - self.launch_y;
                let ideal = 0.5 * h.jump_speed * h.jump_speed / GRAVITY;
                self.checks
                    .check("jump event and upward motion", self.jumped && self.rose);
                self.checks.check(
                    &format!("jump rises {rise:.2} above launch, over 60% of {ideal:.2}"),
                    rise > 0.6 * ideal,
                );
                self.checks.check(
                    "airborne descent within two seconds",
                    self.descending.is_some(),
                );
                self.checks.check(
                    "lands back on the floor within two seconds of descent",
                    self.landed && h.grounded && (p.y - self.launch_y).abs() <= 1.,
                );
            }
            1698 => {
                let drops = self.world.fluid_group(self.water).unwrap().particles();
                self.checks.check("water is conserved", drops.len() >= 588);
                let mut low = f32::INFINITY;
                let mut high = f32::NEG_INFINITY;
                let mut inside = 0;
                for d in drops {
                    if (405.0..=645.).contains(&d.position.x) {
                        inside += 1;
                        low = low.min(d.position.y);
                        high = high.max(d.position.y);
                    }
                }
                self.checks.check(
                    "water settles inside basin",
                    inside >= 588 && low > -302. && high - low < 120.,
                );
                self.checks.report();
            }
            _ => {}
        }
        if (1110..1398).contains(&self.tick) && (self.tick - 1110) % 48 == 0 {
            let drops: [ParticleState2D; 100] = std::array::from_fn(|i| {
                ParticleState2D::new(
                    vec2(470. + (i % 20) as f32 * 5., -260. + (i / 20) as f32 * 5.),
                    Vec2::ZERO,
                )
            });
            self.world.fluid_group_mut(self.water).unwrap().add(&drops);
        }
        h.update(&mut self.world, DT);
        self.world.step(DT);
        if (LAUNCH..JUMP_END).contains(&self.tick) && !self.landed {
            let body = self.world.body(h.body).unwrap();
            let y = body.position().y;
            let vy = body.velocity().y;
            self.peak = self.peak.max(y);
            self.jumped |= h
                .events()
                .iter()
                .any(|e| matches!(e, CharacterEvent2D::Jumped));
            self.rose |= self.jumped && !h.grounded && y > self.launch_y && vy > 0.;
            if let Some(start) = self.descending {
                self.landed = self.tick - start <= STAGE_LIMIT
                    && h.grounded
                    && (y - self.launch_y).abs() <= 1.;
            } else if self.rose
                && self.tick < LAUNCH + STAGE_LIMIT
                && !h.grounded
                && vy < 0.
                && y < self.peak
            {
                self.descending = Some(self.tick);
            }
        }
        self.tick += 1;
    }
}
impl GalleryScene for Physics {
    fn update(&mut self, _: &mut Scene2DContext<'_>, _: f32, _: bool) {
        if self.tick == 0 {
            super::probes::physics(&mut self.checks);
        }
        for _ in 0..4 {
            if self.tick <= 1698 {
                self.step();
            }
        }
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, f: &mut Frame) {
        f.transformed(
            Camera2D::new(vec2(1600., 900.)).transform(ctx.viewport),
            |f| {
                for (x, y, w, h) in BOXES {
                    f.canvas
                        .fill_rect(Rect::new(x, y, w, h), Color::rgb(0.42, 0.5, 0.62));
                }
                for body in self.crates {
                    let pos = self.world.body(body).unwrap().position();
                    f.canvas.fill_rect(
                        Rect::new(pos.x - 14., pos.y - 14., 28., 28.),
                        Color::rgb(0.8, 0.47, 0.23),
                    );
                }
                f.canvas.circle(
                    self.world.body(self.ball).unwrap().position(),
                    12.,
                    Color::rgb(0.27, 0.85, 0.65),
                );
                let p = self.world.body(self.hero.body).unwrap().position();
                f.canvas
                    .fill_rect(Rect::new(p.x - 8., p.y, 16., 24.), Color::rgb(1., 0.7, 0.2));
                for d in self.world.fluid_group(self.water).unwrap().particles() {
                    f.canvas.circle(d.position, 3., Color::rgb(0.2, 0.55, 1.));
                }
            },
        );
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "Physics   {} ticks   {} passed   {} failed",
                self.tick,
                self.checks.passed(),
                self.checks.failed()
            ),
            vec2(24., 95.),
            18.,
            Color::WHITE,
        );
    }
    fn tally(&self) -> Option<CheckTally> {
        Some(self.checks.tally(self.tick > 1698))
    }
}
