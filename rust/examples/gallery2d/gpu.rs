//! Submit particle simulation through the same presentation path used by the host.
use super::{CheckTally, GalleryApp, GalleryScene, report::TestChecks};
use horizon::{
    graphics::GraphicsDevice,
    particles::{CpuParticleSimulator, GpuParticleSimulator, ParticleStyle},
    prelude::*,
    presentation::GpuParticles2D,
};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, TryRecvError},
};

// Scene2DContext only lends scene-local resources. Bridge the host device at the
// Scene boundary every update so replacement devices are visible after loss.
pub struct GalleryHost(pub Scene2D<GalleryApp>);
macro_rules! forward{($($method:ident),*)=>{$(fn $method(&mut self,c:&mut SceneContext<'_>){self.0.$method(c)})*};}
impl Scene for GalleryHost {
    forward!(
        initialize,
        on_shown,
        on_suspended,
        on_resumed,
        on_left,
        on_returned,
        fixed_step_captured
    );
    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        if let Some(device) = c.resources.get::<GraphicsDevice>() {
            c.world.resources.insert(device.clone());
        } else {
            c.world.resources.remove::<GraphicsDevice>();
        }
        if let Some(status) = c.resources.get::<horizon::SurfaceStatus>() {
            c.world.resources.insert(status.clone());
        }
        if let Some(frame) = c.resources.get::<horizon::SubmittedFrame2D>() {
            c.world.resources.insert(frame.clone());
        }
        self.0.update(c, dt);
    }
    fn fixed_update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        self.0.fixed_update(c, dt)
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        self.0.draw(c, f)
    }
    fn close_requested(&mut self, c: &mut SceneContext<'_>) -> bool {
        self.0.close_requested(c)
    }
    fn file_hovered(&mut self, c: &mut SceneContext<'_>, p: Option<std::path::PathBuf>) {
        self.0.file_hovered(c, p)
    }
    fn file_dropped(&mut self, c: &mut SceneContext<'_>, p: std::path::PathBuf) {
        self.0.file_dropped(c, p)
    }
    fn file_dropped_data(&mut self, c: &mut SceneContext<'_>, n: String, b: Vec<u8>) {
        self.0.file_dropped_data(c, n, b)
    }
    fn draws_world(&self) -> bool {
        self.0.draws_world()
    }
    fn interpolates(&self) -> bool {
        self.0.interpolates()
    }
}
pub struct Burst {
    sim: Arc<GpuParticleSimulator>,
    count: u32,
}
impl Burst {
    pub fn new(ctx: &Scene2DContext<'_>, seed: u64, pos: Vec2) -> Result<Self, String> {
        let device = ctx
            .world
            .resources
            .get::<GraphicsDevice>()
            .ok_or("no presentation device")?;
        let sim = GpuParticleSimulator::new(device.clone(), 2048).map_err(|e| e.to_string())?;
        let mut burst = Self {
            sim: Arc::new(sim),
            count: 0,
        };
        burst.restart(ctx, seed, pos)?;
        Ok(burst)
    }
    pub fn restart(
        &mut self,
        ctx: &Scene2DContext<'_>,
        seed: u64,
        pos: Vec2,
    ) -> Result<(), String> {
        let device = ctx
            .world
            .resources
            .get::<GraphicsDevice>()
            .ok_or("no presentation device")?;
        if !self.sim.device_matches(device) {
            return Err("presentation device changed".into());
        }
        let mut spawn = CpuParticleSimulator::with_seed(2048, seed);
        spawn.add_burst(pos, 500, 300.);
        spawn.update(0.);
        self.sim
            .upload_states(spawn.states())
            .map_err(|e| e.to_string())?;
        self.count = spawn.count() as u32;
        Ok(())
    }
    pub fn draw(&self, f: &mut Frame) {
        let style = ParticleStyle {
            start_color: Color::rgb(0.3, 0.7, 0.9),
            particle_size: 3.,
            ..Default::default()
        };
        f.presentation.push_particles(
            GpuParticles2D::new(self.sim.clone(), self.count, style).with_step(0.8, vec2(0., 900.)),
        );
    }
}
pub struct Check {
    seed: u64,
    checks: TestChecks,
    burst: Option<Burst>,
    elapsed: f32,
    age: f32,
    pending: Option<Receiver<Result<u32, String>>>,
    live: Option<u32>,
    done: bool,
}
impl Check {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            checks: TestChecks::new("Particles"),
            burst: None,
            elapsed: 0.,
            age: 0.,
            pending: None,
            live: None,
            done: false,
        }
    }
    fn finish(&mut self, err: Option<String>) {
        if let Some(e) = err {
            self.checks.check(&e, false);
        }
        self.checks.report();
        self.done = true;
    }
}
impl GalleryScene for Check {
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if self.done {
            return;
        }
        self.elapsed += dt;
        c.request_redraw();
        if self.elapsed > 10. {
            self.finish(Some("GPU particle simulation or readback timed out".into()));
            return;
        }
        let Some(b) = &self.burst else {
            super::probes::particles(&mut self.checks, self.seed);
            match Burst::new(c, self.seed, c.viewport.center()) {
                Ok(b) => self.burst = Some(b),
                Err(e) => self.finish(Some(e)),
            }
            return;
        };
        if let Some(rx) = &self.pending {
            b.sim.poll_alive_count();
            match rx.try_recv() {
                Ok(Ok(n)) => {
                    self.pending = None;
                    if let Some(live) = self.live {
                        self.checks.check(
                            &format!("GPU ages below initial count ({live} to {n})"),
                            n < live && n < 500,
                        );
                        self.finish(None);
                    } else {
                        self.checks.check(
                            &format!("GPU reports 500 live instances, saw {n}"),
                            n == 500,
                        );
                        self.live = Some(n);
                    }
                }
                Ok(Err(e)) => self.finish(Some(e)),
                Err(TryRecvError::Disconnected) => {
                    self.finish(Some("GPU readback disconnected".into()))
                }
                Err(TryRecvError::Empty) => {}
            }
        } else if self.age
            >= if self.live.is_none() {
                0.15
            } else {
                0.15 + 0.8 * 2.2
            }
        {
            let (tx, rx) = mpsc::channel();
            if b.sim.request_alive_count(b.count, move |r| {
                let _ = tx.send(r);
            }) {
                self.pending = Some(rx);
            }
        }
    }
    fn render_world(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame) {
        if let Some(b) = &self.burst {
            b.draw(f);
            self.age += f.dt;
        }
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "CPU and GPU bursts    initial GPU count {:?}    {} checks    {} failures",
                self.live,
                self.checks.count(),
                self.checks.failed()
            ),
            vec2(24., 88.),
            17.,
            Color::WHITE,
        );
    }
    fn tally(&self) -> Option<CheckTally> {
        Some(self.checks.tally(self.done))
    }
}
