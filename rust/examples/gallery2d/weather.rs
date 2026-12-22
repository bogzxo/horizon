//! Single-owner particle pools. Only draw touches the device. Physics publishes
//! shapes and shockwaves through the same feed as other world consumers.
use horizon::{
    graphics::GraphicsDevice,
    particles::{CpuParticleSimulator, GpuParticleSimulator, ParticleState, ParticleStyle},
    physics2d::*,
    prelude::*,
    presentation::GpuParticles2D,
};
use std::sync::{Arc, Mutex};

// The HUD is captured in screenshots. Also record transitions for headless
// comparisons without treating an enqueue as evidence of successful GPU output.
fn announce(message: String) {
    #[cfg(not(target_arch = "wasm32"))]
    println!("{message}");
    #[cfg(target_arch = "wasm32")]
    web_sys::console::log_1(&message.into());
}

#[derive(Default)]
struct Ring {
    cursor: u32,
    slots: u32,
}
impl Ring {
    fn append(
        &mut self,
        sim: &GpuParticleSimulator,
        states: &[ParticleState],
    ) -> Result<(), String> {
        sim.upload_states_at(self.cursor, states)
            .map_err(|e| e.to_string())?;
        self.cursor = (self.cursor + states.len() as u32) % sim.capacity();
        self.slots = (self.slots + states.len() as u32).min(sim.capacity());
        Ok(())
    }
}

pub struct Rain {
    cpu: usize,
    feed: Arc<Mutex<PhysicsParticleFeed2D>>,
    gpu: Option<GpuPhysicsParticleBridge>,
    ring: Ring,
    pending: Vec<ParticleState>,
    elapsed: f32,
    capacity: u32,
    config: PhysicsParticleGpuConfig,
    age: f32,
    style: ParticleStyle,
    failed: bool,
    scene: &'static str,
}
const GRAVITY: Vec2 = Vec2::new(0., -500.);
impl Rain {
    pub fn fluid(world: &mut PhysicsWorld) -> Self {
        Self::new(
            world,
            "fluid",
            8192,
            6.,
            PhysicsParticleGpuConfig {
                radius: 2.,
                restitution: 0.45,
                friction: 4.,
                ..Default::default()
            },
            ParticleStyle::default()
                .with_size(2.)
                .with_colors(Color::rgb(0.9, 0.95, 1.), Color::rgb(0.3, 0.4, 0.5)),
        )
    }
    pub fn town(world: &mut PhysicsWorld) -> Self {
        Self::new(
            world,
            "town",
            4096,
            2.6,
            PhysicsParticleGpuConfig {
                radius: 1.,
                restitution: 0.25,
                friction: 6.,
                ..Default::default()
            },
            ParticleStyle::default()
                .with_size(1.)
                .with_colors(Color::rgb(0.75, 0.85, 1.), Color::rgb(0.3, 0.4, 0.6)),
        )
    }
    fn new(
        world: &mut PhysicsWorld,
        scene: &'static str,
        capacity: u32,
        age: f32,
        config: PhysicsParticleGpuConfig,
        style: ParticleStyle,
    ) -> Self {
        let cpu = world.create_particle_group(capacity as usize);
        let drops = world.particle_group_mut(cpu).unwrap();
        drops.set_radius(config.radius);
        drops.set_restitution(config.restitution);
        drops.set_friction(config.friction);
        drops.set_gravity(GRAVITY);
        drops.set_max_age(age);
        Self {
            cpu,
            feed: world.create_particle_feed(),
            gpu: None,
            ring: Ring::default(),
            pending: Vec::with_capacity(64),
            elapsed: 0.,
            capacity,
            config,
            age,
            style,
            failed: false,
            scene,
        }
    }
    pub fn mode(&self) -> &'static str {
        if self.failed {
            "CPU"
        } else if self.ring.slots == 0 {
            "pending"
        } else {
            "GPU physics"
        }
    }
    pub fn emit(&mut self, world: &mut PhysicsWorld, p: ParticleState2D) {
        if self.failed {
            world.particle_group_mut(self.cpu).unwrap().add(&[p]);
        } else if self.pending.len() < self.capacity as usize {
            self.pending.push(p.into());
        }
    }
    pub fn step(&mut self, dt: f32) {
        if !self.failed {
            self.elapsed += dt;
        }
    }
    fn submit(
        &mut self,
        ctx: &Scene2DContext<'_>,
        f: &mut Frame,
        transform: Affine2,
    ) -> Result<(), String> {
        let device = ctx
            .world
            .resources
            .get::<GraphicsDevice>()
            .ok_or("missing graphics device")?;
        if self.gpu.is_none() {
            self.gpu = Some(
                GpuPhysicsParticleBridge::new(device.clone(), self.capacity)
                    .map_err(|e| e.to_string())?,
            );
        }
        let bridge = self.gpu.as_mut().unwrap();
        if !bridge.device_matches(device) {
            bridge
                .replace_device(device.clone())
                .map_err(|e| e.to_string())?;
            announce(format!(
                "gallery {} rain device replaced, discarded_gpu_slots={}",
                self.scene, self.ring.slots
            ));
            self.ring = Ring::default();
        }
        let first = self.ring.slots == 0;
        self.ring.append(bridge.simulator(), &self.pending)?;
        // Keep the physics pass separate from the standard gravity-only step.
        // Limit step size so a delayed draw cannot tunnel through thin walls.
        let mut feed = self.feed.lock().map_err(|_| "physics feed poisoned")?;
        let steps = (self.elapsed * 120.).ceil() as u32;
        for _ in 0..steps {
            let dt = self.elapsed / steps as f32;
            bridge
                .simulate_feed(
                    &mut feed,
                    self.ring.slots,
                    dt,
                    self.age,
                    GRAVITY,
                    &self.config,
                )
                .map_err(|e| e.to_string())?;
        }
        self.elapsed = 0.;
        self.pending.clear();
        if self.ring.slots == 0 {
            return Ok(());
        }
        f.presentation.push_particles(
            GpuParticles2D::new(
                bridge.shared_simulator(),
                self.ring.slots,
                self.style.clone(),
            )
            .with_transform(transform),
        );
        if first {
            announce(format!(
                "gallery {} rain={} capacity={}",
                self.scene,
                self.mode(),
                self.capacity
            ));
        }
        Ok(())
    }
    pub fn draw(
        &mut self,
        world: &mut PhysicsWorld,
        ctx: &Scene2DContext<'_>,
        f: &mut Frame,
        transform: Affine2,
    ) {
        if !self.failed {
            match self.submit(ctx, f, transform) {
                Ok(()) => return,
                Err(reason) => {
                    self.failed = true;
                    announce(format!(
                        "gallery {} rain=CPU reason={reason} discarded_gpu_slots={}",
                        self.scene, self.ring.slots
                    ));
                    self.gpu = None;
                    world.remove_particle_feed(&self.feed);
                    let group = world.particle_group_mut(self.cpu).unwrap();
                    for p in self.pending.drain(..) {
                        group.add(&[p.into()]);
                    }
                }
            }
        }
        f.transformed(transform, |f| {
            for p in world.particle_group(self.cpu).unwrap().particles() {
                let color = self.style.end_color.lerp(self.style.start_color, p.life);
                f.canvas.circle(p.position, self.config.radius, color);
            }
        });
    }
}

#[derive(Default)]
pub struct Fireflies {
    gpu: Option<Arc<GpuParticleSimulator>>,
    ring: Ring,
    failed: bool,
}
impl Fireflies {
    pub fn update(&self, spawn: &mut CpuParticleSimulator, dt: f32) {
        // GPU mode only drains the spawn queue. Presentation owns all integration.
        spawn.update(if self.failed { dt } else { 0. });
    }
    pub fn mode(&self) -> &'static str {
        if self.failed {
            "CPU"
        } else if self.ring.slots > 0 {
            "GPU compute"
        } else {
            "pending"
        }
    }
    pub fn draw(
        &mut self,
        ctx: &Scene2DContext<'_>,
        f: &mut Frame,
        transform: Affine2,
        spawn: &mut CpuParticleSimulator,
    ) -> bool {
        if self.failed {
            return false;
        }
        if spawn.states().is_empty() && self.gpu.is_none() {
            return true;
        }
        match self.submit(ctx, f, transform, spawn.states()) {
            Ok(()) => {
                spawn.clear();
                true
            }
            Err(reason) => {
                self.failed = true;
                self.gpu = None;
                announce(format!(
                    "gallery village fireflies=CPU reason={reason} discarded_gpu_slots={}",
                    self.ring.slots
                ));
                false
            }
        }
    }
    fn submit(
        &mut self,
        ctx: &Scene2DContext<'_>,
        f: &mut Frame,
        transform: Affine2,
        states: &[ParticleState],
    ) -> Result<(), String> {
        let device = ctx
            .world
            .resources
            .get::<GraphicsDevice>()
            .ok_or("missing graphics device")?;
        if self
            .gpu
            .as_ref()
            .is_none_or(|sim| !sim.device_matches(device))
        {
            self.gpu = Some(Arc::new(
                GpuParticleSimulator::new(device.clone(), 512).map_err(|e| e.to_string())?,
            ));
            if self.ring.slots > 0 {
                announce(format!(
                    "gallery village fireflies device replaced, discarded_gpu_slots={}",
                    self.ring.slots
                ));
                self.ring = Ring::default();
            }
        }
        let sim = self.gpu.as_ref().unwrap();
        let first = self.ring.slots == 0;
        self.ring.append(sim, states)?;
        // After device loss the next dusk emission may still be minutes away.
        // Do not report or enqueue a compute pass until this new pool has data.
        if self.ring.slots == 0 {
            return Ok(());
        }
        let style = ParticleStyle::default()
            .with_size(1.)
            .with_colors(Color::rgb(0.75, 1., 0.4), Color::rgb(0.3, 0.6, 0.15));
        f.presentation.push_particles(
            GpuParticles2D::new(sim.clone(), self.ring.slots, style)
                .with_transform(transform)
                .with_step(3.2, vec2(0., 3.))
                .emissive(),
        );
        if first {
            announce("gallery village fireflies=GPU compute capacity=512".into());
        }
        Ok(())
    }
}
