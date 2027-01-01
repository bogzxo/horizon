//! Sorts the tiles of a view by what they have to ask of the shadow maps, with [`SORT_TILES`](crate::trial::SORT_TILES). Each kind of
//! tile then has a shader that knows of nothing else. How the lists lie in their buffer is in tile_work.wgsl.

use horizon_gpu::BindingResource;

use super::turns::Turns;
use super::{SORT, SORTED, compute};
use crate::at_once::{at_once, join};
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::resources::Gpu;
use crate::sky::bind;

/// The arguments of a dispatch for each kind of tile, `TILE_ROW` in tile_work.wgsl and no rows yet.
const HEAD: [[u32; 4]; 8] = [[64, 0, 1, 0]; 8];

/// The lists of a view.
struct Lists {
    made_for: [u64; 2],
    /// Words with a bit for each light that a tile has room for.
    words: u32,
    /// Whether the tiles take turns.
    turns: bool,
    /// Whether nothing is in them. New ones have no arguments either.
    empty: bool,
    work: horizon_gpu::Buffer,
    /// By what [`Turns::begin`] says.
    sort: [horizon_gpu::BindGroup; 2],
    bits: [horizon_gpu::BindGroup; 2],
}

pub(super) struct Sorting {
    /// By what they leave out.
    sorters: Vec<(u32, horizon_gpu::ComputePipeline)>,
    /// By what they leave out, the number of the kind and whether they know of plants.
    workers: Vec<([u32; 3], horizon_gpu::ComputePipeline)>,
    /// [`HEAD`].
    head: horizon_gpu::Buffer,
    nearest: horizon_gpu::Sampler,
    turns: Turns,
    views: Vec<Option<Lists>>,
}

/// The groups that both passes share with all views.
pub(super) struct Shared<'a> {
    pub sort_lights: &'a horizon_gpu::BindGroup,
    pub lights: &'a horizon_gpu::BindGroup,
    pub shadows: &'a horizon_gpu::BindGroup,
}

impl Sorting {
    pub fn new(gpu: &Gpu) -> Self {
        let head = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("tiles to work on, empty"),
            size: size_of_val(&HEAD) as u64,
            usage: horizon_gpu::BufferUsages::COPY_SRC | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&head, 0, bytemuck::bytes_of(&HEAD));
        let nearest = gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor { label: Some("nearest"), ..Default::default() });
        Self { sorters: vec![], workers: vec![], head, nearest, turns: Turns::new(gpu), views: vec![] }
    }

    /// Empties the lists of the view before its tiles are sorted. The first call in a frame does it, beside other copies, because one
    /// between two dispatches ends the pass that they could share. `lamps` is where the lamps of each tile go, for lighting.wgsl, and
    /// `places` are [`filter_places`](super::filter_places).
    pub fn begin(&mut self, ctx: &mut FrameContext<'_>, layouts: &[Vec<horizon_gpu::BindGroupLayout>], lamps: &horizon_gpu::Buffer, places: &horizon_gpu::Buffer) {
        if !crate::trial::SORT_TILES.on() {
            return;
        }
        let words = (ctx.scene.lamps.now(ctx.world).len() as u32).div_ceil(32);
        // Ahead of the generation, which it may change.
        let turns = self.turns.refresh(ctx, layouts);
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        self.views.resize_with(view_slots(ctx), || None);
        let fits = |lists: &Lists| lists.made_for == made_for && lists.words >= words && lists.turns == turns;
        if !self.views[ctx.view_index].as_ref().is_some_and(fits) {
            self.views[ctx.view_index] = Some(self.lists(ctx, layouts, [lamps, places], words, turns));
        }
        let Some(lists) = &mut self.views[ctx.view_index] else { return };
        if !std::mem::replace(&mut lists.empty, true) {
            ctx.encoder.copy_buffer_to_buffer(&self.head, 0, &lists.work, 0, size_of_val(&HEAD) as u64);
        }
    }

    fn lists(&self, ctx: &FrameContext<'_>, layouts: &[Vec<horizon_gpu::BindGroupLayout>], [lamps, places]: [&horizon_gpu::Buffer; 2], words: u32, turns: bool) -> Lists {
        use BindingResource::{Sampler, TextureView};
        let (gpu, targets, scene) = (ctx.gpu, &*ctx.targets, &*ctx.scene);
        let tiles = u64::from(targets.size[0].div_ceil(8)) * u64::from(targets.size[1].div_ceil(8));
        // A place in each of the lists, the record and the word for the map.
        let each = (HEAD.len() as u64 + u64::from(words) + 6) * 4;
        let work = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("tiles to work on"),
            size: size_of_val(&HEAD) as u64 + tiles * each,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::INDIRECT | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let both = [
            (0, targets.uniform.as_entire_binding()),
            (1, scene.environment.as_entire_binding()),
            (2, scene.froxel_view.as_entire_binding()),
            (4, TextureView(&targets.depth.view)),
            (6, TextureView(&targets.gb_normal.view)),
            (7, TextureView(&targets.gb_params.view)),
            (16, work.as_entire_binding()),
            (8, TextureView(&targets.motion.view)),
        ];
        let kept = self.turns.bound(ctx);
        let before = |now: usize| [(9, TextureView(kept.bits_before)), (10, TextureView(kept.surfaces[now][0]))];
        let sort = [0, 1].map(|now| {
            let own = [(15, lamps.as_entire_binding()), (17, Sampler(&self.nearest)), (5, TextureView(&targets.gb_color.view)), (11, kept.inputs.clone()), (18, kept.changed.clone())];
            let all: Vec<_> = both.iter().cloned().chain(before(now)).chain(own).collect();
            bind(gpu, "tiles to sort", &layouts[SORT][0], &all)
        });
        let bits = [0, 1].map(|now| {
            let own = [(3, places.as_entire_binding()), (12, TextureView(&targets.reaching.view)), (13, TextureView(kept.surfaces[now][1]))];
            let all: Vec<_> = both.iter().cloned().chain(before(now)).chain(own).collect();
            bind(gpu, "sorted tiles", &layouts[SORTED][0], &all)
        });
        let made_for = [scene.generation(), targets.generation()];
        Lists { made_for, words, turns, empty: false, work, sort, bits }
    }

    /// Makes what runs for the first time, all at once: what sorts, and what works through the tiles of `kinds`.
    fn make(&mut self, gpu: &Gpu, layouts: &[Vec<horizon_gpu::BindGroupLayout>], left: u32, kinds: &[[u32; 3]]) {
        let new = self.sorters.iter().all(|(made, _)| *made != left);
        let missing: Vec<_> = kinds.iter().filter(|kind| self.workers.iter().all(|(made, _)| made != *kind)).copied().collect();
        if !new && missing.is_empty() {
            return;
        }
        let sorter = || new.then(|| compute(gpu, SORT, &layouts[SORT], &[("LEAVE_OUT", left.into())]));
        let worker = |at: usize| {
            let [left, kind, plants] = missing[at];
            let [sun, lamps, past] = [0, 1, 2].map(|bit| f64::from(kind >> bit & 1));
            let constants = [("LEAVE_OUT", left.into()), ("FOR_SUN", sun), ("FOR_LAMPS", lamps), ("FOR_PAST", past), ("SHADOW_PLANTS", plants.into())];
            compute(gpu, SORTED, &layouts[SORTED], &constants)
        };
        let (sorter, workers) = join(sorter, || at_once(missing.len(), worker));
        self.sorters.extend(sorter.map(|made| (left, made)));
        self.workers.extend(missing.iter().copied().zip(workers));
    }

    /// Finds the lamps of each tile and the bits of each pixel, in one pass. `left` is what is left out. Only the kinds of tiles run
    /// that there can be: with nothing to ask for, with `sun`, with `lamps`, with both, and the same four once more with
    /// bits of the frame before. `slots` is how often lamps had got other slots.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, layouts: &[Vec<horizon_gpu::BindGroupLayout>], shared: &Shared<'_>, left: u32, [sun, lamps]: [bool; 2], slots: u32) {
        let plants = u32::from(ctx.scene.finds_plants);
        let past = lamps && self.views.get(ctx.view_index).is_some_and(|lists| lists.as_ref().is_some_and(|lists| lists.turns));
        let there = [true, sun, lamps, sun && lamps, past, sun && past, past, sun && past];
        // The first kind asks for nothing, so it is the same with plants.
        let kinds: Vec<_> = (0..8).filter(|kind| there[*kind as usize]).map(|kind| [left, kind, plants * kind.min(1)]).collect();
        self.make(ctx.gpu, layouts, left, &kinds);
        let now = self.turns.begin(ctx, slots);
        let Some(Some(lists)) = self.views.get_mut(ctx.view_index) else { return };
        lists.empty = false;
        ctx.targets.waits.tiles = crate::trial::SHOW_TURNS.on().then(|| lists.work.clone());
        let [width, height] = ctx.targets.size;
        let pass = ctx.encoder.compute("shadow bits");
        if let Some((_, sorter)) = self.sorters.iter().find(|(made, _)| *made == left) {
            pass.set_pipeline(sorter);
            pass.set_bind_group(0, &lists.sort[now], &[]);
            pass.set_bind_group(1, shared.sort_lights, &[]);
            pass.dispatch_workgroups(width.div_ceil(64), height.div_ceil(64), 1);
        }
        pass.set_bind_group(0, &lists.bits[now], &[]);
        pass.set_bind_group(1, shared.lights, &[]);
        pass.set_bind_group(3, shared.shadows, &[]);
        for kind in kinds {
            if let Some((_, worker)) = self.workers.iter().find(|(made, _)| *made == kind) {
                pass.set_pipeline(worker);
                pass.dispatch_workgroups_indirect(&lists.work, u64::from(kind[1]) * size_of_val(&HEAD[0]) as u64);
            }
        }
        self.turns.end(ctx);
    }

    /// Keeps the light of the view for its next frame, if that goes on with it.
    pub fn keep_light(&self, ctx: &mut FrameContext<'_>) {
        self.turns.keep_light(ctx);
    }
}
