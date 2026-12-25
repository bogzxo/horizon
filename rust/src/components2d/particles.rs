use std::rc::Rc;

use glam::{Affine2, Vec2};

use crate::graphics::BlendMode;
use crate::particles::{
    CpuParticleSimulator, Emitter, Particle2D, ParticleInstance, ParticleStyle, Rng, draw_particles,
};
use crate::scene::{CaptureContext, Captured, Component, Context, DrawContext};

use super::queue::SortKey;
use super::{Render2D, frame_info, render_settings, submit_paint};

/// Where the particles of an emitter live.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ParticleSpace {
    /// They stay where they were born when the entity moves, smoke behind a car.
    #[default]
    World,
    /// They move, turn and scale with the entity, a flame on a torch.
    Local,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Burst {
    count: usize,
    speed: f32,
    direction: Vec2,
    spread: f32,
}

/// Emits and draws particles at its entity, the scene side of the CPU particle simulator.
///
/// The emitter makes `rate` particles a second, [`burst`](Self::burst) throws a handful at
/// once. They are simulated by [`CpuParticleSimulator`] on fixed steps, so a run is the same
/// at any frame rate, and drawn by [`draw_particles`] between the steps with each particle
/// carried along its velocity to the moment shown, which is what interpolates them. A host
/// that never runs fixed steps has the particles simulated by `update` and drawn as they are.
///
/// Directions, speeds and gravity are in world units and follow the world's Y axis: in a
/// Y up world, the default, `Vec2::Y` points up and falling is a negative Y gravity.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleEmitter {
    /// Where, which way and how fast particles are born. The position is the entity's.
    pub emitter: Emitter,
    pub style: ParticleStyle,
    pub texture_path: String,
    pub start_emissive: f32,
    pub end_emissive: f32,
    pub lights: bool,
    seed: u64,
    pub space: ParticleSpace,
    /// Whether the emitter makes particles by its rate. Bursts do not depend on it.
    pub emitting: bool,
    pub visible: bool,
    /// Sorting layer, lower draws first. Only has an effect in sorted drawing.
    pub layer: i32,
    pub order: i32,
    pub blend: BlendMode,
    simulator: CpuParticleSimulator,
    rng: Rng,
    spawned: Vec<Particle2D>,
    bursts: Vec<Burst>,
    /// How many it throws at once in its first step, with its own speed.
    pub burst_at_start: usize,
    /// Whether it made that step.
    began: bool,
    /// World position of the entity as of the last step, for world space particles.
    origin: Vec2,
    fixed_driven: bool,
    step: f32,
}

impl ParticleEmitter {
    /// An emitter that keeps at most `capacity` particles alive, 1 second each.
    pub fn new(capacity: usize) -> Self {
        Self::with_seed(capacity, 0x5EED)
    }

    /// Like [`new`](Self::new) with a seed, so two runs make the same particles.
    pub fn with_seed(capacity: usize, seed: u64) -> Self {
        Self {
            emitter: Emitter::new(Vec2::ZERO, Vec2::Y).with_rate(0.0),
            style: ParticleStyle::default(),
            texture_path: String::new(),
            start_emissive: 0.,
            end_emissive: 0.,
            lights: true,
            seed,
            space: ParticleSpace::World,
            emitting: true,
            visible: true,
            layer: 0,
            order: 0,
            blend: BlendMode::Alpha,
            simulator: CpuParticleSimulator::with_seed(capacity, seed),
            rng: Rng::new(seed ^ 0x9E37_79B9_7F4A_7C15),
            spawned: Vec::new(),
            bursts: Vec::new(),
            burst_at_start: 0,
            began: false,
            origin: Vec2::ZERO,
            fixed_driven: false,
            step: 0.0,
        }
    }

    pub fn seed(&self) -> u64 {
        self.seed
    }
    /// Changes the authored pool without resetting simulation parameters.
    pub fn reset_pool(&mut self, capacity: usize, seed: u64) {
        let mut simulator = CpuParticleSimulator::with_seed(capacity, seed);
        simulator.set_gravity(self.simulator.gravity());
        simulator.set_max_age(self.simulator.max_age());
        self.simulator = simulator;
        self.seed = seed;
        self.rng = Rng::new(seed ^ 0x9E37_79B9_7F4A_7C15);
        self.bursts.clear();
    }

    /// Particles per second.
    pub fn rate(mut self, rate: f32) -> Self {
        self.emitter = self.emitter.with_rate(rate);
        self
    }

    /// The direction particles leave in and the angle, in radians, they are spread over.
    pub fn cone(mut self, direction: Vec2, spread: f32) -> Self {
        self.emitter.direction = direction;
        self.emitter = self.emitter.with_spread(spread);
        self
    }

    pub fn speed(mut self, speed: f32) -> Self {
        self.emitter = self.emitter.with_speed(speed);
        self
    }

    /// Seconds a particle lives.
    pub fn lifetime(mut self, seconds: f32) -> Self {
        self.simulator.set_max_age(seconds);
        self
    }

    pub fn gravity(mut self, gravity: Vec2) -> Self {
        self.simulator.set_gravity(gravity);
        self
    }

    pub fn style(mut self, style: ParticleStyle) -> Self {
        self.style = style;
        self
    }

    pub fn space(mut self, space: ParticleSpace) -> Self {
        self.space = space;
        self
    }

    pub fn layer(mut self, layer: i32) -> Self {
        self.layer = layer;
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    pub fn blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    /// Throws `count` particles out at the next step, spread as the emitter's cone is.
    pub fn burst(&mut self, count: usize, speed: f32) {
        self.bursts.push(Burst {
            count,
            speed,
            direction: self.emitter.direction,
            spread: self.emitter.spread,
        });
    }

    /// Particles alive.
    pub fn count(&self) -> usize {
        self.simulator.count()
    }

    pub fn simulator(&self) -> &CpuParticleSimulator {
        &self.simulator
    }

    pub fn simulator_mut(&mut self) -> &mut CpuParticleSimulator {
        &mut self.simulator
    }

    /// Removes every particle and every burst that has not happened yet.
    pub fn clear(&mut self) {
        self.simulator.clear();
        self.bursts.clear();
    }

    fn step(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        self.origin = ctx.world_position();
        let at = match self.space {
            ParticleSpace::World => self.origin,
            ParticleSpace::Local => Vec2::ZERO,
        };
        self.emitter.position = at;
        self.spawned.clear();
        if self.emitting {
            self.emitter.emit_bounded(
                dt,
                &mut self.rng,
                &mut self.spawned,
                self.simulator.maximum(),
            );
        }
        if !self.spawned.is_empty() {
            self.simulator.spawn_many_mut(&self.spawned);
        }
        if !std::mem::replace(&mut self.began, true) && self.burst_at_start > 0 {
            self.burst(self.burst_at_start, self.emitter.speed);
        }
        for burst in self.bursts.drain(..) {
            self.simulator
                .add_cone(at, burst.direction, burst.spread, burst.count, burst.speed);
        }
        self.simulator.update(dt);
        self.step = dt;
    }
}

impl Component for ParticleEmitter {
    fn update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.fixed_driven {
            self.step(ctx, dt);
        }
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.fixed_driven = true;
        self.step(ctx, dt);
    }

    fn removed(
        &mut self,
        _owner: crate::scene::EntityId,
        _resources: &mut crate::scene::Resources,
    ) {
        self.clear();
    }

    fn draw(&self, ctx: &mut DrawContext<'_>) {
        if let Some(live) = self.live(render_settings(ctx)) {
            live.paint(ctx);
        }
    }

    /// Keeps the particles as they are now, alive and where the last step left them, with the
    /// style and the layout of the world. The frame carries them to its own moment without cloning
    /// the particle array on each replay.
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        let render = ctx.resources.get::<Render2D>().copied().unwrap_or_default();
        let live = Rc::new(self.live(render)?);
        Some(Captured::new(move |ctx| paint_shared(&live, ctx)))
    }
}

/// The particles of an emitter as drawn: what [`ParticleEmitter`] draws and keeps for a held frame.
struct Live {
    instances: Vec<ParticleInstance>,
    style: ParticleStyle,
    flip: Affine2,
    space: ParticleSpace,
    fixed_driven: bool,
    step: f32,
    lights: bool,
    start_emissive: f32,
    end_emissive: f32,
    layer: i32,
    order: i32,
    blend: BlendMode,
}

impl ParticleEmitter {
    fn live(&self, render: Render2D) -> Option<Live> {
        if !self.visible || self.simulator.count() == 0 {
            return None;
        }
        // The drawing is in a Y down space where Y up worlds are flipped, so the particles
        // are mirrored into it and the matrix mirrors them back.
        let flip = if render.y_up {
            Affine2::from_scale(Vec2::new(1.0, -1.0))
        } else {
            Affine2::IDENTITY
        };
        let instances: Vec<ParticleInstance> = self
            .simulator
            .states()
            .iter()
            .filter(|state| state.is_alive())
            .map(|&state| {
                let mut instance = ParticleInstance::from_state(state);
                if render.y_up {
                    instance.offset.y = -instance.offset.y;
                    instance.velocity.y = -instance.velocity.y;
                }
                instance
            })
            .collect();
        if instances.is_empty() {
            return None;
        }
        Some(Live {
            instances,
            style: self.style.clone(),
            flip,
            space: self.space,
            fixed_driven: self.fixed_driven,
            step: self.step,
            lights: self.lights,
            start_emissive: self.start_emissive,
            end_emissive: self.end_emissive,
            layer: self.layer,
            order: self.order,
            blend: self.blend,
        })
    }
}

fn paint_shared(live: &Rc<Live>, ctx: &mut DrawContext<'_>) {
    let info = frame_info(&*ctx.frame);
    let mut style = live.style.clone();
    if live.fixed_driven {
        style.time_offset += (info.alpha - 1.0) * live.step;
    }
    let matrix = match live.space {
        ParticleSpace::World => live.flip,
        ParticleSpace::Local => ctx.transform.affine() * live.flip,
    };
    emit_particle_lights(
        &live.instances,
        &style,
        matrix,
        live.lights,
        live.start_emissive,
        live.end_emissive,
        ctx,
    );
    let key = SortKey::new(live.layer, live.order).with_z(ctx.transform.z_offset);
    let shared = Rc::clone(live);
    submit_paint(ctx, key, move |canvas| {
        paint_instances(
            canvas,
            &shared.instances,
            &style,
            matrix,
            shared.blend,
            shared.start_emissive,
            shared.end_emissive,
        );
    });
}

fn emit_particle_lights(
    _instances: &[ParticleInstance],
    _style: &ParticleStyle,
    _matrix: Affine2,
    _lights: bool,
    _start_emissive: f32,
    _end_emissive: f32,
    _ctx: &mut DrawContext<'_>,
) {
    #[cfg(feature = "effects")]
    if _lights
        && _start_emissive.max(_end_emissive) > 0.
        && let Some(frame) = _ctx.frame.downcast_mut::<crate::Frame>()
        && let Some((lighting, _)) = &mut frame.lighting
    {
        for particle in _instances {
            let t = particle.alive.clamp(0., 1.);
            let intensity =
                (_end_emissive + (_start_emissive - _end_emissive) * t).clamp(0., 1.) * t;
            if intensity <= 0. {
                continue;
            }
            let c = _style.end_color.lerp(_style.start_color, t);
            let position =
                _matrix.transform_point2(particle.offset + particle.velocity * _style.time_offset);
            lighting.add_emissive(horizon_lighting::EmissiveSource2D::point(
                position,
                glam::Vec3::new(c.r, c.g, c.b),
                _style.particle_size * 2.,
                intensity * c.a,
            ));
        }
    }
}

fn paint_instances(
    canvas: &mut horizon_graphics::Canvas,
    instances: &[ParticleInstance],
    style: &ParticleStyle,
    matrix: Affine2,
    blend: BlendMode,
    start: f32,
    end: f32,
) {
    canvas.blended(blend, |canvas| {
        canvas.transformed(matrix, |canvas| {
            if start == end {
                canvas.surface(None, start, |canvas| {
                    draw_particles(canvas, instances, style)
                });
            } else {
                for particle in instances {
                    canvas.surface(
                        None,
                        end + (start - end) * particle.alive.clamp(0., 1.),
                        |canvas| draw_particles(canvas, std::slice::from_ref(particle), style),
                    );
                }
            }
        });
    });
}

impl Live {
    fn paint(self, ctx: &mut DrawContext<'_>) {
        let Self {
            instances,
            mut style,
            flip,
            space,
            fixed_driven,
            step,
            lights,
            start_emissive,
            end_emissive,
            layer,
            order,
            blend,
        } = self;
        let info = frame_info(&*ctx.frame);
        if fixed_driven {
            // The state is the last step's. Drawn `1 - alpha` of a step earlier it sits
            // where the particle was between the last two.
            style.time_offset += (info.alpha - 1.0) * step;
        }
        let matrix = match space {
            ParticleSpace::World => flip,
            ParticleSpace::Local => ctx.transform.affine() * flip,
        };
        emit_particle_lights(
            &instances,
            &style,
            matrix,
            lights,
            start_emissive,
            end_emissive,
            ctx,
        );
        let key = SortKey::new(layer, order).with_z(ctx.transform.z_offset);
        submit_paint(ctx, key, move |canvas| {
            paint_instances(
                canvas,
                &instances,
                &style,
                matrix,
                blend,
                start_emissive,
                end_emissive,
            );
        });
    }
}
