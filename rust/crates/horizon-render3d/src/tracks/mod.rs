//! What the ground remembers of whoever went over it: grass that lies where somebody trod, and prints in the snow.
//!
//! One square of cells goes along with the first view, and all views read it with tracks.wgsl. A print that has left the square is
//! gone. It is only for the eye, and nothing in a game goes by it. Most frames do nothing here: the pass runs when something
//! presses, when the camera has gone on by a metre, and a few times a second while grass rises or snow fills a print. A world with
//! neither grass nor snow makes nothing of this.

mod map;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use bytemuck::{Pod, Zeroable};
use glam::{IVec2, Vec2, Vec3};
use horizon_gpu::{BindingResource, ShaderStages, TextureFormat, TextureUsages};

pub use self::map::TracksMap;
use crate::api::RenderWorld3D;
use crate::commands::Commands;
use crate::frame::FrameContext;
use crate::glass::{make_texture, part};
use crate::inputs::Input;
use crate::late::{First, Late};
use crate::pass::*;
use crate::resources::Gpu;
use crate::sky::bind;
use crate::trial::our_module;

/// Cells of the square each way.
pub const SIDE: u32 = 512;
/// Metres of a cell, as in tracks.wgsl.
pub const CELL: f32 = 0.125;
/// The square goes along in steps of so many cells.
const STRIDE: i32 = 8;
/// The most that press at once. Of more the widest count.
const MOST: usize = 32;
/// Cells that a print is wide at least from its middle, or it could fall between them.
const SMALLEST: f32 = 1.2;
/// Seconds in which grass that lies stands up again.
const RISES: f64 = 90.0;
/// A cell can hold so many steps between nothing and all.
const FINEST: f64 = 255.0;
/// What goes away by itself waits until it is so many of them. That is still too little to be seen.
const AT_ONCE: f64 = 2.0;
/// Seconds that a print waits for somebody to see the ground.
const WAITS: f64 = 0.5;
/// After so many seconds nobody knows what became of a print.
const LONGEST: f64 = 600.0;

/// Something that presses on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Press {
    pub place: Vec3,
    /// Metres from its middle to its side.
    pub size: f32,
    /// How far it treads grass down and presses snow in, each from 0 to 1.
    pub grass: f32,
    pub snow: f32,
}

/// The ground of a world, as far as it remembers anything.
#[derive(Clone, Debug, Default)]
pub struct Ground {
    /// Whether there is anything that keeps a print.
    pub remembers: bool,
    /// New since the last world.
    pub presses: Vec<Press>,
    /// The share of a print that new snow fills in a second.
    pub fills: f32,
}

impl Ground {
    /// Empties it and keeps its list.
    pub fn clear(&mut self) {
        self.presses.clear();
        (self.remembers, self.fills) = (false, 0.0);
    }
}

/// `Tracks` in tracks.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct GpuTracks {
    first: [i32; 2],
    is_there: u32,
    pad: u32,
}

/// `Press` in press.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuPress {
    at: [f32; 2],
    wide: f32,
    height: f32,
    grass: f32,
    snow: f32,
    pad: [f32; 2],
}

/// `Now` in press.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct GpuNow {
    before: [i32; 2],
    count: u32,
    fresh: u32,
    rises: f32,
    fills: f32,
    pad: [f32; 2],
    low: [f32; 2],
    high: [f32; 2],
    all: [GpuPress; MOST],
}

/// How the memory goes on, without the card.
#[derive(Default)]
struct Memory {
    /// With the second in which each was heard.
    waiting: Vec<(f64, Press)>,
    /// The world that was heard last.
    epoch: Option<u64>,
    seconds: f64,
    first: IVec2,
    /// How much of the deepest print is left at most, of grass and of snow, in the steps of a cell.
    left: [f64; 2],
    /// What should have gone away by now and is still there.
    owed: [f64; 2],
}

impl Memory {
    fn is_there(&self) -> bool {
        self.left != [0.0; 2]
    }

    fn tracks(&self) -> GpuTracks {
        GpuTracks { first: self.first.into(), is_there: u32::from(self.is_there()), pad: 0 }
    }

    /// Takes in what has pressed by `seconds` of a new world.
    fn hear(&mut self, epoch: u64, seconds: f64, presses: &[Press]) {
        if self.epoch.replace(epoch) == Some(epoch) {
            return;
        }
        // The world may have gone back, or nobody has looked.
        self.waiting.retain(|(heard, _)| (0.0..=WAITS).contains(&(seconds - heard)));
        let new = presses.iter().filter(|one| one.place.is_finite() && one.size > 0.0 && one.grass.max(one.snow) > 0.0);
        self.waiting.extend(new.map(|one| (seconds, *one)));
        if self.waiting.len() > MOST {
            self.waiting.sort_by(|(_, a), (_, b)| b.size.total_cmp(&a.size));
            self.waiting.truncate(MOST);
        }
    }

    /// Goes on to `seconds` of the world. `None` if the cells stay as they are.
    fn go_on(&mut self, seconds: f64, camera: Vec3, fills: f32) -> Option<GpuNow> {
        let passed = seconds - std::mem::replace(&mut self.seconds, seconds);
        if !(0.0..=LONGEST).contains(&passed) {
            (self.left, self.owed) = Default::default();
        }
        let fresh = !self.is_there();
        if fresh && self.waiting.is_empty() {
            return None;
        }
        let mut goes = [0.0; 2];
        for (at, rate) in [1.0 / RISES, f64::from(fills.max(0.0))].into_iter().enumerate() {
            if self.left[at] > 0.0 {
                self.owed[at] += passed.max(0.0) * rate * FINEST;
                goes[at] = self.owed[at].floor();
            }
        }
        let here = (Vec2::new(camera.x, camera.z) / (CELL * STRIDE as f32)).round().as_ivec2() * STRIDE;
        let first = here - IVec2::splat(SIDE as i32 / 2);
        let is_due = goes.iter().any(|goes| *goes >= AT_ONCE);
        if self.waiting.is_empty() && !is_due && first == self.first {
            return None;
        }
        let mut now = GpuNow {
            before: self.first.into(),
            count: self.waiting.len() as u32,
            fresh: u32::from(fresh),
            rises: (goes[0] / FINEST).min(1.0) as f32,
            fills: (goes[1] / FINEST).min(1.0) as f32,
            low: [f32::MAX; 2],
            high: [f32::MIN; 2],
            ..Zeroable::zeroed()
        };
        for at in 0..2 {
            self.left[at] = (self.left[at] - goes[at]).max(0.0);
            self.owed[at] = if self.left[at] > 0.0 { self.owed[at] - goes[at] } else { 0.0 };
        }
        let (mut low, mut high) = (Vec2::from(now.low), Vec2::from(now.high));
        for ((_, one), place) in self.waiting.drain(..).zip(&mut now.all) {
            // Whole cells first, so that nothing is lost far from the middle of the world.
            let cell = (Vec2::new(one.place.x, one.place.z) / CELL).as_dvec2() - first.as_dvec2();
            let (at, wide) = (cell.as_vec2(), (one.size / CELL).max(SMALLEST));
            (low, high) = (low.min(at - wide), high.max(at + wide));
            let [grass, snow] = [one.grass, one.snow].map(|deep| deep.clamp(0.0, 1.0));
            *place = GpuPress { at: at.into(), wide, height: one.place.y, grass, snow, pad: [0.0; 2] };
            for (left, deep) in self.left.iter_mut().zip([grass, snow]) {
                *left = left.max((f64::from(deep) * FINEST).ceil());
            }
        }
        (now.low, now.high) = (low.into(), high.into());
        self.first = first;
        Some(now)
    }
}

const C: ShaderStages = ShaderStages::COMPUTE;
/// For all who read it. They have a uniform `tracks` and a texture `tracks_map`, which are in [`TracksMap`].
pub const TRACKS: &str = include_str!("tracks.wgsl");
const PRESS: &str = include_str!("press.wgsl");
const FORMAT: TextureFormat = TextureFormat::Rgba8Unorm;

pub const PASSES: &[PassDesc] = &[PassDesc {
    entry: "cs_tracks",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 0,
    shader: &[TRACKS, PRESS],
    groups: &[&[
        uniform::<GpuNow>(0, C),
        uniform::<GpuTracks>(1, C),
        texture_load(2, C),
        storage_texture(3, C, horizon_gpu::StorageTextureAccess::WriteOnly, FORMAT),
    ]],
}];

struct Kit {
    pipeline: horizon_gpu::ComputePipeline,
    group: horizon_gpu::BindGroup,
    now: Input,
    /// `Tracks` for this pass and for all who read the last step.
    tracks: horizon_gpu::Buffer,
    /// The cells as the last step left them, and the place where a step writes them.
    cells: [horizon_gpu::Texture; 2],
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let pass = &PASSES[0];
        let layouts = pass.bind_group_layouts(&gpu.device);
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            module: &our_module(&gpu.device, pass.module()),
            entry_point: Some(pass.entry),
            compilation_options: Default::default(),
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        // The tests read it.
        let read = if cfg!(test) { TextureUsages::COPY_SRC } else { TextureUsages::empty() };
        let cells = [TextureUsages::COPY_DST | read, TextureUsages::STORAGE_BINDING | TextureUsages::COPY_SRC]
            .map(|usage| make_texture(gpu, "tracks on the ground", [SIDE; 2], [1; 2], FORMAT, usage));
        let tracks = map::uniform(gpu);
        let now = Input::of::<GpuNow>(gpu);
        let [last, next] = cells.each_ref().map(|cells| part(cells, 0, 0));
        let group = bind(
            gpu,
            pass.entry,
            &layouts[0],
            &[
                (0, now.binding()),
                (1, tracks.as_entire_binding()),
                (2, BindingResource::TextureView(&last)),
                (3, BindingResource::TextureView(&next)),
            ],
        );
        Self { pipeline, group, now, tracks, cells }
    }
}

#[derive(Default)]
pub struct Tracks {
    kit: Late<Box<Kit>>,
    memory: Memory,
    /// What the card has of [`Memory::tracks`].
    told: GpuTracks,
}

impl Tracks {
    /// The pipeline, ahead of the first frame, if the world has ground that remembers or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        self.kit.prepare(first.needs_or_may(world.ground.remembers), || Box::new(Kit::new(gpu)));
    }

    /// For a later scene, see [`Late::ahead`].
    pub fn ahead(&mut self, gpu: &Gpu) {
        self.kit.ahead(gpu, |gpu| Box::new(Kit::new(gpu)));
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making()
    }

    /// Before anything reads the memory. The first view takes it along.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        if ctx.view_index == 0 {
            self.go_on(ctx.gpu, &mut ctx.encoder, &mut ctx.scene.tracks, ctx.world, ctx.view.camera.position);
        }
    }

    fn go_on(&mut self, gpu: &Gpu, encoder: &mut Commands<'_>, map: &mut TracksMap, world: &RenderWorld3D, eye: Vec3) {
        let ground = &world.ground;
        if ground.remembers {
            self.memory.hear(world.epoch, world.seconds, &ground.presses);
        } else if self.memory.epoch.is_some() {
            self.memory = Memory::default();
        }
        if !ground.remembers && self.told.is_there == 0 {
            return;
        }
        let Some(kit) = self.kit.get(gpu, |gpu| Box::new(Kit::new(gpu))) else { return };
        map.hold(&kit.cells[0], &kit.tracks);
        let now = self.memory.go_on(world.seconds, eye, ground.fills);
        let tracks = self.memory.tracks();
        if std::mem::replace(&mut self.told, tracks) != tracks {
            gpu.queue.write_buffer(&kit.tracks, 0, bytemuck::bytes_of(&tracks));
        }
        let Some(now) = now else { return };
        kit.now.write(0, bytemuck::bytes_of(&now));
        let pass = encoder.compute("tracks on the ground");
        pass.set_pipeline(&kit.pipeline);
        pass.set_bind_group(0, &kit.group, &[]);
        pass.dispatch_workgroups(SIDE / 8, SIDE / 8, 1);
        let [last, next] = &kit.cells;
        encoder.copy_texture_to_texture(next.as_image_copy(), last.as_image_copy(), last.size());
    }
}
