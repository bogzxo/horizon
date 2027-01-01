//! Lets tiles of 8 x 8 pixels take turns to ask for the shadows of lamps, with [`SHADOW_TURNS`](crate::trial::SHADOW_TURNS). What a tile
//! has to be like so that it can go on with the bits of the frame before is in past_bits.wgsl.

use bytemuck::{Pod, Zeroable};
use horizon_nanite::gpu::{GpuEnvironment, GpuLight};
use horizon_gpu::{BindingResource, TextureFormat, TextureUsages, TextureView};

use super::{BITS_FORMAT, CHANGED, compute};
use crate::capture::view_slots;
use crate::LightShares;
use crate::frame::FrameContext;
use crate::gi::shares::Factors;
use crate::inputs::Input;
use crate::resources::{Gpu, HDR_FORMAT, MAX_LIGHTS, Target, storage_buffer};
use crate::shadow::sample_entries;
use crate::sky::bind;

pub(super) const SURFACE_FORMAT: TextureFormat = TextureFormat::R32Uint;
/// Words with a bit for each lamp.
const WORDS: usize = MAX_LIGHTS as usize / 32;
/// Of changed_lamps.wgsl.
const FOR_ALL: u32 = 5;

/// `Turns` in turns.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct GpuTurns {
    goes_on: u32,
    lamps: u32,
    pages_new: u32,
    plants: u32,
    marked: [u32; WORDS],
    now: u32,
    light_goes_on: u32,
    pad: [u32; 2],
    relit: [u32; WORDS],
}

/// What a view keeps for its next frame.
struct Kept {
    /// Of the scene and the view.
    made_for: [u64; 2],
    /// A copy, because the glass uses the image itself after the lighting.
    bits: Target,
    /// Of this frame and of the one before, in turns.
    surfaces: [Target; 2],
    now: usize,
    inputs: Input,
    changed: horizon_gpu::Buffer,
    groups: [horizon_gpu::BindGroup; 2],
    last: Option<Last>,
    lamps: Vec<GpuLight>,
    /// The light of the frame before, with [`LIGHT_TURNS`](crate::trial::LIGHT_TURNS), and what it was of.
    lit: Option<Target>,
    lit_by: Option<LitBy>,
    shares: LightShares,
}

/// What the frame of a [`Kept`] was like.
#[derive(Clone, Copy, PartialEq)]
struct Last {
    frame: u32,
    /// How often lamps had got other places and slots by then.
    lamps: [u32; 2],
    /// Whether lighting found the shadows of plants.
    plants: bool,
    /// [`ShadowNews::runs`](crate::resources::ShadowNews::runs).
    runs: u32,
}

/// What the light of all tiles depends on: the environment with the kind of indirect light, the versions of the materials, the
/// generation of the sky's images and how many lamps there are.
type LitBy = (GpuEnvironment, u32, [u64; 2], u64, usize);

impl Last {
    /// Whether what was found then can be of use in the frame `now`, and whether shadow pages were drawn since.
    fn goes_on(&self, now: &Self) -> (bool, bool) {
        let runs = now.runs.wrapping_sub(self.runs);
        let next = now.frame.wrapping_sub(self.frame) == 1 && self.lamps == now.lamps && self.plants == now.plants;
        (next && runs <= 1, runs == 1)
    }
}

/// What stands for all that where tiles don't take turns.
struct Nothing {
    surface: Target,
    inputs: Input,
    changed: horizon_gpu::Buffer,
}

pub(super) struct Turns {
    /// Made with the first view that takes turns.
    changer: Option<horizon_gpu::ComputePipeline>,
    nothing: Nothing,
    views: Vec<Option<Kept>>,
}

/// What the passes of sorting.rs read of a view. The images are by `now`: the surfaces of the frame before, and those of this one.
pub(super) struct Bound<'a> {
    pub bits_before: &'a TextureView,
    pub surfaces: [[&'a TextureView; 2]; 2],
    pub inputs: BindingResource<'a>,
    pub changed: BindingResource<'a>,
}

/// Whether the shadow of a lamp may be another one. Its colour doesn't count.
fn is_other(a: &GpuLight, b: &GpuLight) -> bool {
    let shape = |l: &GpuLight| (l.position, l.range, l.kind, l.direction, l.cos_outer, l.source_radius, l.shadow);
    shape(a) != shape(b)
}

/// A bit for each lamp that isn't as it was. One that has come is among them, and one that has gone has no shadow any more.
fn marked(before: &[GpuLight], now: &[GpuLight], is_other: impl Fn(&GpuLight, &GpuLight) -> bool) -> [u32; WORDS] {
    let mut marked = [0; WORDS];
    for (at, lamp) in now.iter().enumerate().take(MAX_LIGHTS as usize) {
        if before.get(at).is_none_or(|before| is_other(before, lamp)) {
            marked[at / 32] |= 1 << (at % 32);
        }
    }
    marked
}

impl Turns {
    pub fn new(gpu: &Gpu) -> Self {
        let surface = Target::new(gpu, "no surfaces of the frame before", [1; 2], 1, SURFACE_FORMAT, TextureUsages::STORAGE_BINDING);
        let nothing = Nothing { surface, inputs: Input::of::<GpuTurns>(gpu), changed: storage_buffer(gpu, "no changed lamps", WORDS as u64 * 4) };
        Self { changer: None, nothing, views: vec![] }
    }

    /// Whether the tiles of the view take turns. A face of a cube has no frame before it. Of several views each sees only the shadow
    /// pages that were drawn for it, and not what another one has changed.
    pub fn wanted(ctx: &FrameContext<'_>) -> bool {
        (crate::trial::SHADOW_TURNS.on() || crate::trial::LIGHT_TURNS.on())
            && !ctx.targets.capture
            && ctx.world.views.len() == 1
            && ctx.scene.shadow_news.drawn.is_some()
            && matches!(ctx.view.camera.projection, crate::Projection3D::Perspective { .. })
    }

    /// Makes what the view needs, or drops it. True if it takes turns.
    pub fn refresh(&mut self, ctx: &mut FrameContext<'_>, layouts: &[Vec<horizon_gpu::BindGroupLayout>]) -> bool {
        self.views.resize_with(view_slots(ctx), || None);
        let slot = &mut self.views[ctx.view_index];
        let size = ctx.targets.size;
        let fits = |lit: &Target| [lit.texture.width(), lit.texture.height()] == size;
        // Kept when the rest is made again, or everybody who watches the generation would make everybody else begin again.
        let lit = slot.as_mut().and_then(|kept| kept.lit.take()).filter(fits);
        let lit = (Self::wanted(ctx) && crate::trial::LIGHT_TURNS.on())
            .then(|| lit.unwrap_or_else(|| Target::new(ctx.gpu, "light of a frame", size, 1, HDR_FORMAT, TextureUsages::COPY_DST)));
        show(ctx, lit.as_ref());
        let Some(drawn) = ctx.scene.shadow_news.drawn.as_ref().filter(|_| Self::wanted(ctx)) else {
            *slot = None;
            return false;
        };
        let made_for = [ctx.scene.generation(), ctx.targets.generation()];
        if let Some(kept) = slot.as_mut().filter(|kept| kept.made_for == made_for) {
            kept.lit = lit;
            return true;
        }
        let gpu = ctx.gpu;
        let bits = Target::new(gpu, "lights that reached a pixel", ctx.targets.size, 1, BITS_FORMAT, TextureUsages::COPY_DST);
        let surfaces = [0, 1].map(|_| Target::new(gpu, "surfaces of a frame", ctx.targets.size, 1, SURFACE_FORMAT, TextureUsages::STORAGE_BINDING));
        let (inputs, changed) = (Input::of::<GpuTurns>(gpu), storage_buffer(gpu, "changed lamps", WORDS as u64 * 4));
        let views = storage_buffer(gpu, "views of lamps before", u64::from(MAX_LIGHTS + 2 * FOR_ALL) * 4);
        let own = [(0, inputs.binding()), (1, drawn.as_entire_binding()), (2, views.as_entire_binding()), (3, changed.as_entire_binding())];
        let shadows = horizon_gpu::BindGroupDescriptor { label: Some("shadows of changed lamps"), layout: &layouts[CHANGED][3], entries: &sample_entries(ctx.scene) };
        let groups = [bind(gpu, "changed lamps", &layouts[CHANGED][0], &own), gpu.device.create_bind_group(&shadows)];
        self.changer.get_or_insert_with(|| compute(gpu, CHANGED, &layouts[CHANGED], &[]));
        *slot = Some(Kept { made_for, bits, surfaces, now: 0, inputs, changed, groups, last: None, lamps: vec![], lit, lit_by: None, shares: LightShares::ALL });
        true
    }

    pub fn bound<'a>(&'a self, ctx: &'a FrameContext<'_>) -> Bound<'a> {
        match self.views.get(ctx.view_index) {
            Some(Some(kept)) => {
                let [a, b] = kept.surfaces.each_ref().map(|surface| &surface.view);
                Bound { bits_before: &kept.bits.view, surfaces: [[b, a], [a, b]], inputs: kept.inputs.binding(), changed: kept.changed.as_entire_binding() }
            }
            _ => {
                let Nothing { surface, inputs, changed } = &self.nothing;
                // Any image with whole numbers will do, as nothing reads it.
                let none = &ctx.targets.motion.view;
                Bound { bits_before: none, surfaces: [[none, &surface.view]; 2], inputs: inputs.binding(), changed: changed.as_entire_binding() }
            }
        }
    }

    /// Finds the lamps with other shadows, ahead of the sorter and in the same pass. `slots` is how often lamps had got other slots.
    /// Gives the number of the frame's images.
    pub fn begin(&mut self, ctx: &mut FrameContext<'_>, slots: u32) -> usize {
        let Some(Some(kept)) = self.views.get_mut(ctx.view_index) else { return 0 };
        kept.now ^= 1;
        let lamps = ctx.scene.lamps.now(ctx.world);
        let news = &ctx.scene.shadow_news;
        let now = Last { frame: ctx.frame, lamps: [ctx.scene.lamps.changes(), slots], plants: ctx.scene.finds_plants, runs: news.runs };
        let (goes_on, pages_new) = kept.last.replace(now).map_or((false, false), |last| last.goes_on(&now));
        let environment = ctx.environment();
        let gi = environment.gi_mode.min(ctx.view.settings.gi as u32);
        let lit_by = (*environment, gi, ctx.world.material_versions, ctx.scene.sky.generation(), lamps.len());
        let shares = *ctx.shares();
        // While clouds move, a tile may be a frame behind. After a flash or a power cut it may not.
        let is_step = Factors::of(environment, &shares).is_step(&Factors::of(environment, &std::mem::replace(&mut kept.shares, shares)));
        let same_light = kept.lit_by.replace(lit_by).is_some_and(|before| before == lit_by) && !is_step;
        let turns = GpuTurns {
            goes_on: u32::from(goes_on && news.frame == ctx.frame && !ctx.view.cut),
            lamps: lamps.len() as u32,
            pages_new: pages_new.into(),
            plants: ctx.scene.finds_plants.into(),
            marked: marked(&kept.lamps, lamps, is_other),
            now: kept.now as u32,
            light_goes_on: u32::from(same_light && kept.lit.is_some()),
            pad: [0; 2],
            relit: marked(&kept.lamps, lamps, |a, b| a != b),
        };
        kept.lamps.clear();
        kept.lamps.extend_from_slice(lamps);
        let count = turns.lamps;
        ctx.give(&kept.inputs, bytemuck::bytes_of(&turns));
        if let Some(changer) = self.changer.as_ref().filter(|_| count != 0) {
            let pass = ctx.encoder.compute("shadow bits");
            pass.set_pipeline(changer);
            pass.set_bind_group(0, &kept.groups[0], &[]);
            pass.set_bind_group(3, &kept.groups[1], &[]);
            pass.dispatch_workgroups(count.div_ceil(32), 1, 1);
        }
        kept.now
    }

    /// Keeps the bits for the next frame, once all are written.
    pub fn end(&self, ctx: &mut FrameContext<'_>) {
        if let Some(Some(kept)) = self.views.get(ctx.view_index) {
            let size = kept.bits.texture.size();
            ctx.encoder.copy_texture_to_texture(ctx.targets.reaching.texture.as_image_copy(), kept.bits.texture.as_image_copy(), size);
        }
    }

    /// Keeps the light, once the last surface is lit.
    pub fn keep_light(&self, ctx: &mut FrameContext<'_>) {
        if let Some(lit) = self.views.get(ctx.view_index).and_then(|kept| kept.as_ref()?.lit.as_ref()) {
            ctx.encoder.copy_texture_to_texture(ctx.targets.hdr.texture.as_image_copy(), lit.texture.as_image_copy(), lit.texture.size());
        }
    }
}

/// Gives the light of the frame before to the lighting, or a single texel.
fn show(ctx: &mut FrameContext<'_>, lit: Option<&Target>) {
    let view = match lit {
        Some(lit) => lit.view.clone(),
        None if ctx.targets.lit_before.texture().width() == 1 => return,
        None => Target::new(ctx.gpu, "no light of a frame", [1; 2], 1, HDR_FORMAT, TextureUsages::empty()).view,
    };
    if ctx.targets.lit_before != view {
        ctx.targets.lit_before = view;
        ctx.targets.changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lamps_with_another_shape_are_marked() {
        let lamp = GpuLight { position: [1.0; 3], range: 5.0, ..Zeroable::zeroed() };
        let before = vec![lamp; 40];
        let mut now = before.clone();
        now[3].color = [2.0; 3];
        assert_eq!(marked(&before, &now, is_other), [0; WORDS]);
        assert_eq!(marked(&before, &now, |a, b| a != b)[0], 1 << 3);
        now[33].range = 6.0;
        now.push(lamp);
        let mut wanted = [0; WORDS];
        wanted[1] = 1 << 1 | 1 << 8;
        assert_eq!(marked(&before, &now, is_other), wanted);
    }

    #[test]
    fn only_the_next_frame_goes_on_and_only_if_it_knows_all_pages() {
        let before = Last { frame: u32::MAX, lamps: [3, 1], plants: false, runs: u32::MAX };
        let next = Last { frame: 0, ..before };
        assert_eq!(before.goes_on(&next), (true, false));
        assert_eq!(before.goes_on(&Last { runs: 0, ..next }), (true, true));
        for other in [Last { runs: 1, ..next }, Last { frame: 1, ..next }, Last { lamps: [3, 2], ..next }, Last { plants: true, ..next }] {
            assert!(!before.goes_on(&other).0);
        }
    }

    /// As turns.wgsl has it, where an array of a uniform goes in steps of 16 bytes.
    #[test]
    fn the_shader_has_the_same_layout() {
        assert_eq!(size_of::<GpuTurns>(), 32 + 2 * WORDS * 4);
        let old = "const TILE_IS_OLD = 0x20000000u;";
        assert!(include_str!("past_bits.wgsl").contains(old) && crate::shaders::LIGHTING.contains(old));
        assert!(include_str!("changed_lamps.wgsl").contains(&format!("FOR_ALL = {FOR_ALL}u;")));
        assert!(include_str!("turns.wgsl").contains(&format!("array<vec4<u32>, {}>", WORDS / 4)));
    }
}
