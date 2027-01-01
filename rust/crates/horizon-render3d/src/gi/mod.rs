//! Light probes: indirect light from points in a room that know how much light arrives there from everywhere (plan section
//! 7.3).
//!
//! [`draw_probes`] runs in front of a frame and draws a few faces for the probes that need it. The step `Gi` then writes the
//! indirect light of every pixel. `gather.wgsl` turns the faces around a probe into what is kept of it, and the processor
//! only decides which probe is next and where it stands.

mod ease;
mod grid;
mod in_view;
mod keep;
mod pace;
pub(crate) mod shares;
mod sight;
mod stood;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;
mod work;

use std::sync::Arc;
use std::time::Duration;

use bytemuck::Zeroable;
use horizon_graphics::own_shader;
use horizon_nanite::gpu::GpuView;
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, StorageTextureAccess, TextureViewDimension};

pub use self::pace::FrameTime;
use self::pace::Pace;
pub use self::work::{draw_probes, save_now};
use self::ease::{Behind, Easing};
pub use self::grid::probe_counts;
use self::grid::{GpuVolumes, Grid, Jumps};
use self::shares::{Factors, Held, PARTS};
use self::stood::Shape;
use self::work::{Tools, Work};
use crate::at_once::join;
use crate::capture::{self, view_slots};
use crate::frame::FrameContext;
use crate::late::{First, Late};
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::{Gpu, HDR_FORMAT, Target, storage_buffer, uniform_buffer};
use crate::shaders::{COMMON, GI, KEPT, TYPES, VOLUMES};
use crate::sky::{GpuSkyLight, SKY_LIGHT, bind, filtering, texture_smooth};
use crate::{Camera, GiMode, LightStore, PageJobs, RenderWorld3D};

const C: ShaderStages = ShaderStages::COMPUTE;
const FLAT: TextureViewDimension = TextureViewDimension::D2;
const GATHER: &str = include_str!("gather.wgsl");
const LOOKUP_TEXT: &str = include_str!("lookup.wgsl");
/// What a view keeps of its surfaces for the next frame, see turns.wgsl.
const SURFACE_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::R32Uint;

/// Tiles in a row of the image with the light, `COLUMNS` in gather.wgsl.
const COLUMNS: u32 = 64;
/// Texels a side of a probe's tile.
const TILE: u32 = 8;
/// Words of the bits that say which probes see the 8 x 8 x 8 places of a cell, first without what they see through a window
/// pane and then with it.
const SIGHT_WORDS: u64 = 256;

/// Group 1 of a pass that asks the probes, as gi.wgsl declares it.
pub const fn probe_bindings(stages: ShaderStages) -> [BindGroupLayoutEntry; 5] {
    [
        uniform::<GpuVolumes>(0, stages),
        texture_smooth(1, stages, FLAT),
        filtering(2, stages),
        storage(3, stages),
        storage(4, stages),
    ]
}

/// Stands in for that group where a world has no probes.
pub(crate) fn nobody(gpu: &Gpu, layout: &horizon_gpu::BindGroupLayout, sampler: &horizon_gpu::Sampler) -> horizon_gpu::BindGroup {
    let volumes = uniform_buffer(gpu, "no probe volumes", size_of::<GpuVolumes>() as u64);
    let [places, sight] = ["no places", "no sight"].map(|label| storage_buffer(gpu, label, 16));
    let light = Target::new(gpu, "no probes", [1; 2], 1, HDR_FORMAT, horizon_gpu::TextureUsages::empty());
    let entries = [
        (0, volumes.as_entire_binding()),
        (1, BindingResource::TextureView(&light.view)),
        (2, BindingResource::Sampler(sampler)),
        (3, places.as_entire_binding()),
        (4, sight.as_entire_binding()),
    ];
    bind(gpu, "no probes", layout, &entries)
}

const GATHER_PASS: PassDesc = PassDesc {
    entry: "cs_probe_light",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 1,
    shader: &[COMMON, GATHER],
    groups: &[&[
        uniform::<work::GpuGather>(0, C),
        storage(1, C),
        BindGroupLayoutEntry {
            binding: 2,
            visibility: C,
            ty: horizon_gpu::BindingType::StorageTexture {
                access: StorageTextureAccess::WriteOnly,
                format: HDR_FORMAT,
                view_dimension: TextureViewDimension::D2Array,
            },
            count: None,
        },
    ]],
};

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_light_probes",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, TYPES, SKY_LIGHT, VOLUMES, GI, LOOKUP_TEXT],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                texture_depth(1, C),
                texture_uint(2, C),
                texture_smooth(3, C, FLAT),
                uniform::<GpuSkyLight>(4, C),
                storage_texture(5, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
                texture_smooth(6, C, FLAT),
                texture_smooth(7, C, FLAT),
            ],
            &probe_bindings(C),
        ],
    },
    GATHER_PASS,
    PassDesc {
        entry: "cs_probe_sight",
        max_storage: 2,
        groups: &[&[uniform::<work::GpuGather>(0, C), storage(1, C), storage_mut(3, C)]],
        ..GATHER_PASS
    },
    PassDesc {
        entry: "cs_probe_place",
        max_storage: 2,
        groups: &[&[uniform::<work::GpuGather>(0, C), storage(1, C), storage_mut(4, C)]],
        ..GATHER_PASS
    },
    capture::FACE,
    PassDesc {
        entry: "vs_ease",
        also: &["fs_ease"],
        kind: PassKind::Draw,
        max_storage: 0,
        shader: &[include_str!("ease.wgsl")],
        groups: &[&[texture_load(0, ShaderStages::FRAGMENT)]],
    },
    PassDesc {
        entry: "cs_light_turns",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, TYPES, SKY_LIGHT, VOLUMES, GI, LOOKUP_TEXT, KEPT, include_str!("turns.wgsl")],
        groups: &[
            &[
                uniform::<GpuView>(0, C),
                texture_depth(1, C),
                texture_uint(2, C),
                texture_smooth(3, C, FLAT),
                uniform::<GpuSkyLight>(4, C),
                storage_texture(5, C, StorageTextureAccess::WriteOnly, HDR_FORMAT),
                texture_smooth(6, C, FLAT),
                texture_smooth(7, C, FLAT),
                texture_uint(8, C),
                texture_smooth(9, C, FLAT),
                texture_uint(10, C),
                storage_texture(11, C, StorageTextureAccess::ReadWrite, SURFACE_FORMAT),
                BindGroupLayoutEntry {
                    binding: 12,
                    visibility: C,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
            &probe_bindings(C),
        ],
    },
    PassDesc {
        entry: "vs_ease",
        also: &["fs_add"],
        kind: PassKind::Draw,
        max_storage: 0,
        shader: &[include_str!("ease.wgsl")],
        groups: &[&[
            texture(1, ShaderStages::FRAGMENT, horizon_gpu::TextureSampleType::Float { filterable: false }, TextureViewDimension::D2Array),
            uniform::<ease::GpuParts>(2, ShaderStages::FRAGMENT),
        ]],
    },
    PassDesc {
        entry: "cs_probes_in_view",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 1,
        shader: &[COMMON, TYPES, VOLUMES, include_str!("in_view.wgsl")],
        groups: &[&[uniform::<GpuView>(0, C), texture_depth(1, C), uniform::<GpuVolumes>(2, C), storage_mut(3, C)]],
    },
];
const LOOKUP: usize = 0;
const LIGHT: usize = 1;
const SIGHT: usize = 2;
const PLACE: usize = 3;
const EASE: usize = 5;
const TURNS: usize = 6;
const ADD: usize = 7;
const IN_VIEW: usize = 8;

/// Without all that is thought about probes that have no light yet. It does nothing once they have theirs, and yet it stands in the
/// shader that every pixel goes through.
const SETTLED: &[(&str, f64)] = &[("SOME_DARK", 0.0)];

#[derive(Clone)]
struct Stage {
    pipeline: horizon_gpu::ComputePipeline,
    layouts: Vec<horizon_gpu::BindGroupLayout>,
}

/// The pipelines by which a pixel asks the probes.
struct Asks {
    lookup: Stage,
    /// Only while pixels take turns.
    turns: Option<Stage>,
    in_view: Stage,
}

impl Asks {
    fn new(gpu: &Gpu) -> Self {
        let turns = || crate::trial::SHARE.on().then(|| Stage::new(gpu, &PASSES[TURNS]));
        let ((lookup, in_view), turns) = join(|| join(|| Stage::new(gpu, &PASSES[LOOKUP]), || Stage::new(gpu, &PASSES[IN_VIEW])), turns);
        Self { lookup, turns, in_view }
    }
}

impl Stage {
    fn new(gpu: &Gpu, pass: &PassDesc) -> Self {
        Self::with(gpu, pass, pass.bind_group_layouts(&gpu.device), &[])
    }

    fn with(gpu: &Gpu, pass: &PassDesc, layouts: Vec<horizon_gpu::BindGroupLayout>, constants: &[(&str, f64)]) -> Self {
        let module = own_shader(&gpu.device, pass.module());
        let pipeline = gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some(pass.entry),
            layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
            module: &module,
            entry_point: Some(pass.entry),
            compilation_options: horizon_gpu::PipelineCompilationOptions {
                constants,
                // turns.wgsl clears the one word it needs by itself then, in place of all of them one after the other.
                zero_initialize_workgroup_memory: pass.entry != PASSES[TURNS].entry || !crate::trial::TURN_READS.on(),
            },
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        Self { pipeline, layouts }
    }
}

/// Everything that is kept of the probes, and where they stand.
struct Field {
    /// Differs from that of every earlier one.
    generation: u64,
    /// The one with the highest priority first.
    grids: Vec<Grid>,
    /// The parts that the light is kept in.
    held: Held,
    /// What was found last, a layer for each part that is held, see shares.rs. The faces of other probes are lit by it, so it goes on
    /// from bounce to bounce without delay.
    light: Target,
    /// Those layers one by one.
    layers: Vec<horizon_gpu::TextureView>,
    /// The sum of all parts, and the light on its way from there to `shown`. Only while light eases, see [`Gi::eases`].
    eased: Option<[Target; 2]>,
    /// What the views see, the sum of all parts as they count now.
    shown: Target,
    /// What they counted for in the last sum.
    added: Option<Factors>,
    /// That was another sum than the one of the frame before, by so much that it shows.
    steps: bool,
    behind: Behind,
    /// Some probes have no light yet, or not all of it.
    guesses: bool,
    /// See `GpuVolumes::most`.
    most: [f32; 2],
    /// See `GpuVolumes::tint`. The colour comes in over some frames as `most` does.
    tint: glam::Vec3,
    /// Where the light of this frame isn't that of the frames before.
    jumps: Jumps,
    /// How far each probe was moved, and 1 for one that counts. See `probe_places` in gi.wgsl.
    places: horizon_gpu::Buffer,
    sight: horizon_gpu::Buffer,
}

impl Field {
    fn new(gpu: &Gpu, generation: u64, grids: Vec<Grid>, held: Held) -> Self {
        let probes: u32 = grids.iter().map(Grid::len).sum();
        let rows = probes.div_ceil(COLUMNS).max(1);
        let usage = horizon_gpu::TextureUsages::STORAGE_BINDING | horizon_gpu::TextureUsages::COPY_DST;
        let size = [COLUMNS * TILE, rows * TILE];
        let places = storage_buffer(gpu, "places of the probes", u64::from(probes.max(1)) * 16);
        gpu.queue.write_buffer(&places, 0, bytemuck::cast_slice(&vec![[0.0f32, 0.0, 0.0, -1.0 - work::UNTOLD]; probes as usize]));
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("light of the probes"),
            size: horizon_gpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: held.layers() },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: usage | horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = |dimension, base_array_layer, count| {
            texture.create_view(&horizon_gpu::TextureViewDescriptor {
                dimension: Some(dimension),
                base_array_layer,
                array_layer_count: Some(count),
                ..Default::default()
            })
        };
        let layers = (0..held.layers()).map(|layer| view(FLAT, layer, 1)).collect();
        let light = Target { view: view(TextureViewDimension::D2Array, 0, held.layers()), texture: texture.clone() };
        if probes > 0 {
            let megabytes = f64::from(size[0] * size[1]) * 8.0 * f64::from(held.layers() + 1) / f64::from(1 << 20);
            horizon_core::log_info!("Light probe cache: {probes} probes in {} parts, {megabytes:.1} MB.", held.layers());
        }
        Self {
            generation,
            grids,
            held,
            light,
            layers,
            eased: None,
            shown: Target::new(gpu, "light of the probes on show", size, 1, HDR_FORMAT, horizon_gpu::TextureUsages::RENDER_ATTACHMENT),
            added: None,
            steps: false,
            behind: Behind::default(),
            guesses: false,
            most: [0.0; 2],
            tint: glam::Vec3::ZERO,
            jumps: Jumps::default(),
            places,
            sight: storage_buffer(gpu, "what the probes see", u64::from(probes.max(1)) * SIGHT_WORDS * 4),
        }
    }
}

/// What a view needs to ask the probes.
struct ViewState {
    /// The generations of the view, the field and the sky.
    made_for: [u64; 3],
    volumes: Input,
    target: Target,
    /// The other of two images, while pixels take turns.
    second: Option<Target>,
    groups: [horizon_gpu::BindGroup; 2],
    turns: Option<Turns>,
}

/// What a view goes on from when its pixels take turns, see turns.wgsl.
struct Turns {
    /// Group 0 with the light and the surfaces of two frames. The first one writes `target` and reads `second`, the other one the
    /// other way round.
    groups: [horizon_gpu::BindGroup; 2],
    /// Which of them the last frame had. While the camera stands still it stays the same.
    now: usize,
    /// That frame, where its camera was, and whether it was behind a cover.
    last: Option<(u32, Camera, bool)>,
}

pub struct Gi {
    asks: Late<Asks>,
    /// Those that draw the probes. They stay when the scene is another one.
    tools: Late<Tools>,
    /// The world wants light from probes, and the pipelines for it are still being made.
    waits: bool,
    /// The one for turns, for the time in which all probes have their light, see [`SETTLED`]. Until it is made the other one does the same.
    settled: Late<Stage>,
    sampler: Option<horizon_gpu::Sampler>,
    field: Option<Field>,
    generations: u64,
    /// Not here while it draws, because the faces go through this folder too.
    work: Option<Work>,
    easing: Option<Easing>,
    /// New light comes in over some frames. Without it, it is there at once, one probe after the other. It is off until
    /// `other_light_comes_in_without_steps` has shown that it does what it is for.
    pub eases: bool,
    /// Faces after which unfinished light is written to its file, so that a program that crashes doesn't lose more than them.
    pub piece: u32,
    /// And how long fewer of them wait for it at most.
    pub while_running: Duration,
    /// Where the light is kept, and what writes it.
    store: Option<(Arc<dyn LightStore>, Arc<dyn PageJobs>)>,
    /// By handle.
    meshes: Vec<Shape>,
    views: Vec<Option<ViewState>>,
    /// The same for the faces of the light probes, by the part of the light that they are lit for.
    faces: [Option<ViewState>; PARTS],
    /// Tests compare with light that isn't kept in parts.
    pub whole: bool,
    /// Frames for which the scene still begins, at most. It is over when the probes around the camera have their first light.
    begins: u32,
    /// The world has been seen without light from probes, as a lower quality shows it.
    seen_without: bool,
    /// What the faces of the probes cost here. Another scene goes on with it.
    pub pace: Pace,
}

/// Frames after which a scene has begun, whatever its probes do. A view may leave them without light for good.
const LONGEST_BEGIN: u32 = 1_200;

/// The names under which a [`LightStore`] keeps the light of a world's volumes, as it is lit now. The second one of each is that
/// of the lamps it was found with, by which a game with a flame finds the light.
pub fn light_names(world: &RenderWorld3D, store: &dyn LightStore) -> Vec<[Vec<u8>; 2]> {
    let environment = Held::by(&world.environment).fixed(&world.environment);
    let (grids, _) = Grid::all(&world.light_probes);
    let mut lamps = world.lights.clone();
    work::lamps_as_found(store, &grids, &environment, &mut lamps);
    let names = |grid: &Grid| [keep::name(&grid.volume, &environment, &lamps), keep::lamps_name(&grid.volume, &environment)];
    grids.iter().map(names).collect()
}

/// The one of `names` whose light is the same as that of `wanted`, or so near that nobody sees the difference.
pub fn nearest_light<'a>(wanted: &[u8], names: impl IntoIterator<Item = &'a [u8]>) -> Option<usize> {
    let near = names.into_iter().enumerate().filter_map(|(at, name)| Some((at, keep::distance(wanted, name)?)));
    near.min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(at, _)| at)
}

pub use keep::is_finished;

/// Whether any view of a world wants light from probes.
pub(crate) fn is_wanted(world: &RenderWorld3D) -> bool {
    !world.light_probes.is_empty()
        && world.environment.gi_mode >= GiMode::Probes as u32
        && world.views.iter().any(|view| view.settings.gi >= GiMode::Probes)
}

impl Gi {
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            asks: Late::default(),
            tools: Late::default(),
            waits: false,
            settled: Late::default(),
            sampler: None,
            field: None,
            generations: 0,
            work: None,
            easing: None,
            eases: false,
            piece: work::PIECE,
            while_running: work::WHILE_RUNNING,
            store: None,
            meshes: vec![],
            views: vec![],
            faces: Default::default(),
            whole: false,
            begins: LONGEST_BEGIN,
            seen_without: false,
            pace: Pace::default(),
        }
    }

    /// The pipelines, ahead of the first frame of a world with probes. A later one that is the first with some gets them beside its
    /// picture, see [`waits`](Self::waits).
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        let wanted = first.needs(is_wanted(world));
        let Self { asks, tools, settled, .. } = self;
        let ask = || {
            asks.prepare(wanted, || Asks::new(gpu));
            let turns = asks.made().filter(|_| wanted && first == First::Any).and_then(|asks| asks.turns.as_ref());
            let layouts = turns.map(|stage| stage.layouts.clone());
            settled.prepare(layouts.is_some(), || Stage::with(gpu, &PASSES[TURNS], layouts.unwrap_or_default(), SETTLED));
        };
        join(ask, || tools.prepare(wanted, || Tools::new(gpu)));
    }

    /// Whether the pipelines of the probes are there. If not, they are made beside the picture.
    fn is_ready(&mut self, gpu: &Gpu) -> bool {
        // Both begin to be made in the same frame.
        [self.asks.get(gpu, Asks::new).is_some(), self.tools.get(gpu, Tools::new).is_some()] == [true; 2]
    }

    /// Whether light is missing from the picture because its pipelines are still being made. The one for the time in which all
    /// probes have their light isn't among them, because the others draw the same picture.
    pub fn is_making(&self) -> bool {
        self.waits
    }

    /// Makes the pipelines that ask the probes again, because their shaders are others now.
    pub(crate) fn renew(&mut self) {
        (self.asks, self.settled) = (Late::default(), Late::default());
        self.views.clear();
        self.faces = Default::default();
    }

    /// All light probes, those that are still to be drawn, the faces that were drawn ahead of this frame, and how often probes
    /// are still drawn at most.
    pub fn counts(&self) -> [u32; 4] {
        self.work.as_ref().map_or([0; 4], Work::counts)
    }

    /// Has each light probe drawn so many times more.
    #[cfg(test)]
    pub fn go_further(&mut self, rounds: u8) {
        self.work.as_mut().expect("there are probes").go_further(rounds);
    }

    /// Light probes that have no light yet.
    #[cfg(test)]
    pub fn probes_dark(&self) -> u32 {
        self.work.as_ref().map_or(0, Work::dark)
    }

    /// How far the light of all probes is, from 0 to 1. The last part of the way is a guess, because nobody knows how often the
    /// light still goes back and forth.
    pub fn progress(&self) -> f32 {
        self.work.as_ref().map_or(1.0, Work::progress)
    }

    /// Whether all probes have their light and nothing of it is still to be written to its file.
    pub fn is_kept(&self) -> bool {
        self.work.as_ref().is_some_and(Work::is_kept)
    }

    /// The next world is another one.
    pub fn forget(&mut self) {
        (self.field, self.work, self.begins, self.seen_without) = (None, None, LONGEST_BEGIN, false);
        self.waits = false;
        self.meshes.clear();
    }

    /// Whether some probes have no light at all yet.
    pub fn is_starting(&self) -> bool {
        self.waits || self.work.as_ref().is_some_and(Work::is_starting)
    }

    /// Whether the probes around the camera have light.
    pub fn has_first_light(&self) -> bool {
        self.work.as_ref().is_some_and(Work::has_first_light)
    }

    /// Whether some light isn't in a file yet and will be written once it is time.
    pub fn has_unsaved(&self) -> bool {
        let saves = self.store.as_ref().is_some_and(|(store, _)| store.saves());
        saves && self.work.as_ref().is_some_and(Work::has_unsaved)
    }

    pub fn keep_in(&mut self, store: Option<&Arc<dyn LightStore>>, jobs: &Arc<dyn PageJobs>) {
        let same = match (&self.store, store) {
            (Some((old, _)), Some(new)) => Arc::ptr_eq(old, new),
            (old, new) => old.is_none() && new.is_none(),
        };
        if !same {
            self.store = store.map(|store| (store.clone(), jobs.clone()));
        }
    }

    /// Light probes that have to be drawn at least once more. At least 1 until all of their light is on show.
    pub fn probes_left(&self) -> usize {
        let on_the_way = self.field.as_ref().is_some_and(|field| !field.behind.is_there());
        self.work.as_ref().map_or(0, Work::left).max((on_the_way || self.waits).into())
    }

    /// Whether the next pictures are others although no probe is left: light still comes in, or a thing that moved for long has just come to
    /// rest. A view that draws only when something changes goes on until then.
    pub fn is_easing(&self) -> bool {
        self.field.as_ref().is_some_and(|field| !field.behind.is_there()) || self.work.as_ref().is_some_and(Work::is_about_to_look)
    }

    /// Group 1 of a pass that asks the probes in this view, as [`probe_bindings`] has it, and generations that are others once
    /// it has to be made again. Nothing for a view without light from probes. It holds after the step `Gi`.
    pub(crate) fn lent(&self, view_index: usize) -> Option<([u64; 3], [(u32, BindingResource<'_>); 5])> {
        let (field, view) = (self.field.as_ref()?, self.views.get(view_index)?.as_ref()?);
        let entries = [
            (0, view.volumes.binding()),
            (1, BindingResource::TextureView(&field.shown.view)),
            (2, BindingResource::Sampler(self.sampler.as_ref()?)),
            (3, field.places.as_entire_binding()),
            (4, field.sight.as_entire_binding()),
        ];
        Some((view.made_for, entries))
    }

    /// Writes the light that arrives at each pixel from anywhere but the lamps and the sun into `ViewResources::indirect`.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        let on = ctx.environment().gi_mode.min(ctx.view.settings.gi as u32) >= GiMode::Probes as u32;
        self.views.resize_with(view_slots(ctx), || None);
        ctx.targets.begins = on && self.begins > 0;
        let Some(field) = self.field.as_ref().filter(|_| on) else {
            // Lighting takes the sky wherever this image is a single texel.
            if self.views[ctx.view_index].take().is_some() {
                let none = Target::new(ctx.gpu, "no indirect light", [1; 2], 1, HDR_FORMAT, horizon_gpu::TextureUsages::empty()).view;
                (ctx.targets.indirect, ctx.targets.indirect_now) = ([none.clone(), none], 0);
                ctx.targets.probes = None;
                ctx.targets.changed();
            }
            return;
        };
        let Some(Asks { lookup, turns: in_turns, in_view }) = self.asks.get(ctx.gpu, Asks::new) else { return };
        let sampler = self.sampler.get_or_insert_with(|| crate::sky::atmosphere::linear_sampler(ctx.gpu));
        let part = ctx.targets.part;
        // All parts of a face write into the same image, or whoever reads it would have to be told of another one each time.
        let size = ctx.targets.size;
        let shared = part.and_then(|_| self.faces.iter().flatten().map(|face| face.target.clone()).find(|target| {
            [target.texture.width(), target.texture.height()] == size
        }));
        let slot = part.map_or(&mut self.views[ctx.view_index], |part| &mut self.faces[part]);
        let made_for = |ctx: &FrameContext<'_>| [ctx.targets.generation(), field.generation, ctx.scene.sky.generation()];
        if slot.as_ref().is_none_or(|v| v.made_for != made_for(ctx)) {
            let old = slot.take();
            let (volumes, target, second) = match old {
                Some(v) if v.target.texture.width() == ctx.targets.size[0] && v.target.texture.height() == ctx.targets.size[1] => {
                    (v.volumes, v.target, v.second)
                }
                _ => {
                    let usage = horizon_gpu::TextureUsages::STORAGE_BINDING;
                    let volumes = Input::of::<GpuVolumes>(ctx.gpu);
                    let target = shared.unwrap_or_else(|| Target::new(ctx.gpu, "indirect light", ctx.targets.size, 1, HDR_FORMAT, usage));
                    (volumes, target, None)
                }
            };
            show(ctx, &target, second.as_ref());
            use BindingResource::{Sampler, TextureView};
            let view = [
                (0, ctx.targets.uniform.as_entire_binding()),
                (1, TextureView(&ctx.targets.depth.view)),
                (2, TextureView(&ctx.targets.gb_normal.view)),
                (3, TextureView(&ctx.targets.occlusion)),
                (4, ctx.scene.sky.light.as_entire_binding()),
                (5, TextureView(&target.view)),
                (6, TextureView(&ctx.targets.gb_color.view)),
                (7, TextureView(&ctx.targets.gb_params.view)),
            ];
            let probes = [
                (0, volumes.binding()),
                (1, TextureView(part.map_or(&field.shown.view, |part| &field.layers[field.held.layer(part)]))),
                (2, Sampler(sampler)),
                (3, field.places.as_entire_binding()),
                (4, field.sight.as_entire_binding()),
            ];
            let groups = [
                bind(ctx.gpu, "indirect light", &lookup.layouts[0], &view),
                bind(ctx.gpu, "light probes", &lookup.layouts[1], &probes),
            ];
            if ctx.targets.probes.replace(groups[1].clone()).is_none() {
                ctx.targets.changed();
            }
            *slot = Some(ViewState { made_for: made_for(ctx), volumes, target, second, groups, turns: None });
        }
        let Some(view) = slot else { return };
        // A face of a cube has no frame before it, and an orthographic view is one of an editor.
        let shares = crate::trial::SHARE.on()
            && !ctx.targets.capture
            && matches!(ctx.view.camera.projection, crate::Projection3D::Perspective { .. });
        if !shares {
            (view.turns, view.second) = (None, None);
        } else if view.turns.is_none() {
            let stage = in_turns.get_or_insert_with(|| Stage::new(ctx.gpu, &PASSES[TURNS]));
            let second = view.second.get_or_insert_with(|| {
                Target::new(ctx.gpu, "indirect light of a frame", ctx.targets.size, 1, HDR_FORMAT, horizon_gpu::TextureUsages::STORAGE_BINDING)
            });
            view.turns = Some(Turns::new(ctx, stage, [&view.target, second]));
        }
        show(ctx, &view.target, view.second.as_ref());
        // That made nothing of what this view asks the probes with old.
        view.made_for = made_for(ctx);

        let mut volumes = GpuVolumes::zeroed();
        // A face sees no light at all where the probes have none yet. The sky would come through the walls.
        volumes.fill(&field.grids, ctx.view.camera.position, ctx.targets.capture);
        let environment = ctx.environment();
        volumes.ambient = ctx.seen_environment().ambient.map(|a| a * std::f32::consts::PI / environment.gi_intensity.max(1.0e-3));
        volumes.tiles = [COLUMNS, field.light.texture.height() / TILE];
        volumes.guesses = match (ctx.targets.capture, field.guesses) {
            (false, guesses) => guesses.into(),
            (true, guesses) => if guesses { 2 } else { 3 },
        };
        volumes.most = field.most;
        volumes.tint = grid::tint_of(field.tint);
        volumes.tell(&field.jumps, ctx.view.camera.position);
        if let Some(turns) = &mut view.turns {
            let camera = ctx.view.camera;
            let covered = ctx.view.covered;
            let last = turns.last.replace((ctx.frame, camera, covered)).filter(|(at, ..)| !ctx.view.cut && ctx.frame.wrapping_sub(*at) == 1);
            let still = last.is_some_and(|(_, before, _)| before == camera);
            // No pixel can wait for its turn when all light is another one, as in a flash. Behind a cover the first light comes in at once and
            // at any time. If the cover came off right after it, the room would be seen as bright as the sky for some frames. So all of them
            // ask in the first frame without a cover too, for the light of the last one behind it was from before.
            let was_covered = last.is_some_and(|(_, _, covered)| covered);
            volumes.goes_on = if field.steps || covered || was_covered { 0.0 } else if still { 2.0 } else { f32::from(last.is_some()) };
            if !still {
                turns.now ^= 1;
            }
        }
        ctx.targets.indirect_now = view.turns.as_ref().map_or(0, |turns| turns.now);
        ctx.give(&view.volumes, bytemuck::bytes_of(&volumes));
        if let Some(work) = self.work.as_mut().filter(|_| !ctx.targets.capture) {
            work.in_view.record(ctx, in_view, view.volumes.binding());
        }
        let settled = in_turns.as_ref().filter(|_| volumes.guesses == 0 && view.turns.is_some()).and_then(|stage| {
            let layouts = stage.layouts.clone();
            self.settled.get(ctx.gpu, move |gpu| Stage::with(gpu, &PASSES[TURNS], layouts, SETTLED))
        });
        let pass = ctx.encoder.compute("light probes");
        let [width, height] = ctx.targets.size;
        pass.set_bind_group(1, &view.groups[1], &[]);
        if let (Some(turns), Some(stage)) = (&view.turns, &*in_turns) {
            pass.set_pipeline(settled.map_or(&stage.pipeline, |settled| &settled.pipeline));
            pass.set_bind_group(0, &turns.groups[turns.now], &[]);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            return;
        }
        pass.set_pipeline(&lookup.pipeline);
        pass.set_bind_group(0, &view.groups[0], &[]);
        pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
    }
}

/// Gives the image, or both of them, to whoever reads the light of a view.
fn show(ctx: &mut FrameContext<'_>, target: &Target, second: Option<&Target>) {
    let images = [target, second.unwrap_or(target)].map(|image| image.view.clone());
    if ctx.targets.indirect != images {
        ctx.targets.indirect = images;
        ctx.targets.changed();
    }
}

impl Turns {
    fn new(ctx: &FrameContext<'_>, stage: &Stage, light: [&Target; 2]) -> Self {
        use BindingResource::TextureView;
        let usage = horizon_gpu::TextureUsages::STORAGE_BINDING;
        let surfaces = [0, 1].map(|_| Target::new(ctx.gpu, "surfaces of a frame", ctx.targets.size, 1, SURFACE_FORMAT, usage));
        let nearest = ctx.gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor { label: Some("nearest"), ..Default::default() });
        let groups = [0, 1].map(|now: usize| {
            let before = 1 - now;
            let entries = [
                (0, ctx.targets.uniform.as_entire_binding()),
                (1, TextureView(&ctx.targets.depth.view)),
                (2, TextureView(&ctx.targets.gb_normal.view)),
                (3, TextureView(&ctx.targets.occlusion)),
                (4, ctx.scene.sky.light.as_entire_binding()),
                (5, TextureView(&light[now].view)),
                (6, TextureView(&ctx.targets.gb_color.view)),
                (7, TextureView(&ctx.targets.gb_params.view)),
                (8, TextureView(&ctx.targets.motion.view)),
                (9, TextureView(&light[before].view)),
                (10, TextureView(&surfaces[before].view)),
                (11, TextureView(&surfaces[now].view)),
                (12, BindingResource::Sampler(&nearest)),
            ];
            bind(ctx.gpu, "indirect light in turns", &stage.layouts[0], &entries)
        });
        Self { groups, now: 0, last: None }
    }
}
