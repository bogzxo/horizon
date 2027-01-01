//! Virtual shadow pages (plan section 7.2).
//!
//! Every shadow map is cut into pages of 128 x 128 texels, and only those that a visible pixel needs have a place
//! in one atlas. A page is drawn once and stays until something in it moves, so a still scene draws none. The
//! sun has ten levels around each camera ([`clip`]), and local lights have one or six views ([`local`]).
//!
//! One frame of a camera, all of it decided on the GPU:
//! - casters.wgsl finds what moved and marks the pages its shadow lay in and lies in,
//! - mark.wgsl marks the pages that pixels need,
//! - pages.wgsl gives them slots of the atlas and lists the ones to draw,
//! - `cull.wgsl` with lights.wgsl finds the clusters for all of these at once, in the light's own detail,
//! - expand.wgsl and draw.wgsl draw them.
//!
//! What moved a short time ago is a mover. The still part of a page that a mover touches is kept in a second, smaller
//! atlas under the movers, so the next move costs a copy and the movers, not everything else in the page as well. Who
//! reads shadows only knows the first atlas.
//!
//! Plants that sway in the wind have pages of their own at the end of the atlas, where they stand upright. Who reads a
//! shadow looks up the place the wind has them from, so the wind never has a page drawn again (sways.wgsl).
//!
//! While nothing changes at all, none of this runs ([`still`]).
//!
//! `shadow.wgsl` is what lighting calls. Where a page is missing it takes the next coarser one.

mod clip;
mod distant;
pub use distant::{SunGround, SPACING as SUN_SPACING};
mod local;
mod passes;
mod still;
#[cfg(not(target_arch = "wasm32"))]
mod trace;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use std::mem::offset_of;
use std::sync::{Arc, Mutex};

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use horizon_core::log_warning;
use horizon_nanite::MAX_BVH_LEVELS;
use horizon_nanite::gpu::*;
use horizon_gpu::util::DownloadBuffer;
use horizon_gpu::{BindGroupEntry, BindGroupLayoutEntry, BindingResource, ShaderStages};

use self::clip::{LEVELS, PAGE_TEXELS, PAGES, SPARE, SunClip};
use self::local::{Held, LOCAL_VIEWS, LocalViews, Progress, SHADOW_LIGHTS};
use self::passes::{Pipeline, Resources, Stage};
use self::still::Still;
use crate::capture::view_slots;
use crate::frame::FrameContext;
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::{DEPTH_FORMAT, Gpu, MAX_LIGHTS, SceneResources, read_both_ways, storage_buffer, uniform_buffer};
use crate::wind::{Sways, Wind};
use crate::{Camera, Projection3D, RenderWorld3D, View3D};

pub use self::passes::PASSES;

/// Group 3 of a pass that samples shadows, for the stages it samples them in. Its shader has
/// [`SHADOW`](crate::shaders::SHADOW) after `COMMON` and `TYPES`.
pub const fn sample_bindings(stages: ShaderStages) -> [BindGroupLayoutEntry; 4] {
    [storage(0, stages), storage(1, stages), texture_depth(2, stages), uniform_views(stages)]
}

/// The views once more, for the switch `uniform_views`.
const fn uniform_views(stages: ShaderStages) -> BindGroupLayoutEntry {
    uniform::<[GpuShadowView; VIEWS]>(3, stages)
}

/// Where lamps would need more views than these, some have no shadow, and the buffer doesn't grow. So it always fits as a uniform.
const _: () = assert!(VIEWS * size_of::<GpuShadowView>() <= crate::resources::MOST_UNIFORM);

/// Room for the views of the sun and of all lamps, with nothing in it. Shaders read it as storage or as a uniform.
pub(crate) fn views_buffer(gpu: &Gpu) -> horizon_gpu::Buffer {
    read_both_ways(gpu, "shadow views", (VIEWS * size_of::<GpuShadowView>()) as u64)
}

/// What belongs into that group. Make it again when `SceneResources::generation` changes.
pub fn sample_entries(scene: &SceneResources) -> [BindGroupEntry<'_>; 4] {
    [
        BindGroupEntry { binding: 0, resource: scene.shadow_views.as_entire_binding() },
        BindGroupEntry { binding: 1, resource: scene.shadow_table.as_entire_binding() },
        BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&scene.shadow_atlas) },
        BindGroupEntry { binding: 3, resource: scene.shadow_views.as_entire_binding() },
    ]
}

/// The sun's levels of one camera, then the views of local lights.
/// Of the sun: its levels, and the spare table.
const SUN_VIEWS: usize = LEVELS + 1;
pub(crate) const VIEWS: usize = SUN_VIEWS + LOCAL_VIEWS;
/// Cameras whose sun levels have a place in the page table: four players, and behind them the faces of the light probes and
/// those of the reflection probes. A view past these has no shadows of the sun.
pub(crate) const CAMERAS: usize = 6;
const LEVEL_PAGES: u32 = (PAGES * PAGES) as u32;
const CAMERA_PAGES: u32 = LEVEL_PAGES * SUN_VIEWS as u32;
const LOCAL_PAGES: u32 = CAMERA_PAGES * CAMERAS as u32;
/// 8 x 8 pages of a view, then 4 x 4, 2 x 2 and 1 with coarser texels.
const LOCAL_STRIDE: u32 = 96;
/// Places of the page table.
const VIRTUAL_PAGES: u32 = 92_160;
/// Words of one mask with a bit a page.
const MASK_WORDS: u32 = VIRTUAL_PAGES / 32;
/// Per sun view, columns and rows for all casters and for static casters alone.
const STRIP_WORDS: u32 = 4 * SUN_VIEWS as u32 + 12; // followed by a retry exponent per sun view, aligned to vec4
const DRAW_WORDS: u32 = MASK_WORDS * 3 + STRIP_WORDS;
const _: () = assert!(LOCAL_PAGES + LOCAL_STRIDE * LOCAL_VIEWS as u32 <= VIRTUAL_PAGES);

/// Work items of the shadow views carry the view's number above these bits of `instance`.
const VIEW_SHIFT: u32 = 20;
/// Instances the shadow pages can tell apart, and so the most that a scene has room for. As many as fit in one binding of
/// WebGPU's default limits.
pub const MAX_INSTANCES: usize = 1 << VIEW_SHIFT;
const _: () = assert!(AIMS <= 1 << (32 - VIEW_SHIFT));
/// What pages are drawn for: a level of the sun, or one of the four of a local light's view.
const AIMS: usize = SUN_VIEWS + 4 * LOCAL_VIEWS;
/// In the page table behind the lights: how much coarser lamps are asked for, then the answers for their pages.
const COARSER_AT: u64 = (VIRTUAL_PAGES + MAX_LIGHTS) as u64;

const MOST_SLOTS: u32 = 4096;
/// Pages under the movers, at most, and never more than half of the atlas. A page in the way of a mover that finds none is drawn with all
/// that is still in it each time, and in a street with lamps that swing and figures that breathe more than 800 are.
const MOST_UNDER: u32 = 2048;
/// Frames for which something can be a mover after its last move, with one to spare. `REST` in groups.wgsl.
const MOVER_FRAMES: u32 = 48;
/// When no more than this many instances are named as moved, those that are new count as movers at once.
const NEW_MOVERS: u32 = 1024;
/// A scene that opens and a cut have all of their shadows so many frames after the last geometry has come.
const OPENS_IN: u32 = 10;
/// They stop hurrying after so many frames, whatever still arrives, because somebody may be playing by then.
const OPENS_FOR: u32 = 180;
const BOX_CAP: u32 = 16_384;
/// Pages for plants that sway, at most, and never more than a quarter of the atlas.
const MOST_PLANTS: u32 = 1024;
/// Cells of the field of such a page, and words a cell while it is made.
const FIELD: u32 = 256;
const CELL_WORDS: u32 = 6;
/// Pairs with plants, behind the triangles.
const SWAY_PAIRS: u32 = 524_288;
/// In the page table: the wind as `WIND_AT` of sways.wgsl has it, and behind it the fields.
const WIND_AT: u64 = 121_857;
/// One depth adjustment per physical slot, before the wind fields.
const DEPTH_AT: u64 = 123_392;
const FIELDS_AT: u64 = DEPTH_AT + MOST_SLOTS as u64;
const _: () = assert!(COARSER_AT + 1 + LOCAL_STRIDE as u64 * LOCAL_VIEWS as u64 + MOST_SLOTS as u64 == WIND_AT);
/// Behind the fields, for each slot: which page the rest is for, and 16 x 16 depths.
const HIDE_WORDS: u64 = 257;
const PAIR_CAP: u32 = 524_288 + 3 * 131_072;
/// Four lists behind the pairs.
const LIST_TRIANGLES: u32 = 262_144;
/// Instances in a group with a box around it, and pairs of a group and an aim behind the other parts of `orders`.
const GROUP: u32 = 64;
const GROUP_CAP: u32 = 262_144;
const _: () = assert!(MAX_INSTANCES as u32 / GROUP <= BOX_CAP);
/// Ranges of moved instances the uniform has room for.
const MOVED_RANGES: usize = 256;
/// Workgroups in a row of a large dispatch, `ROW` in views.wgsl.
const ROW: u32 = 32_768;

// Words of the `state` buffer and masks, as store.wgsl numbers them.
/// One retry word per slot, then the order of the plants.
const STATE_WORDS: u64 = S_PLANT_KEYS.end + MOST_SLOTS as u64 / 32;
/// Pages with plants by their place in the order, and how many places are held.
const S_PLANT_KEYS: std::ops::Range<u64> = 13_440..14_465;
/// Steps of the order from the largest and nearest view to the smallest and farthest one, four of them for each doubling.
const PLANT_STEPS: f32 = 32.0;
const S_BOXES: u64 = 2;
const S_DRAWN: u64 = 3;
const S_OVERFLOW: u64 = 1;
// Culling diagnostics occupy words 48 through 58.
pub(crate) const C_SHADOW_OVERFLOW: u32 = 59;
const _: () = assert!(C_SHADOW_OVERFLOW < horizon_nanite::gpu::C_VEGETATION);
/// First spare word after C_CUBES. Cleared with the view, even on frames when the atlas rests.
pub(crate) const C_SHADOW_PAGES: u32 = C_CUBES + 1;
const _: () = assert!(C_SHADOW_PAGES < 48);
const S_COARSER: u64 = 7;
const S_SLOT_COUNT: u64 = 136;
const S_CALM: u64 = 504;
const M_DRAWN: u64 = 17_280;
/// Counters of what goes under the movers.
const S_UNDER: std::ops::Range<u64> = 640..652;
/// Work by level and by rank.
const S_WORK_SUMS: std::ops::Range<u64> = 656..752;
/// Pairs of clusters with few triangles, behind those with plants.
const S_SHORT: std::ops::Range<u64> = 655..656;
const SHORT_PAIRS: u32 = 524_288;
/// Pairs of clusters inside their page, all and those with few triangles.
const S_INSIDE: std::ops::Range<u64> = 772..774;
const INSIDE_PAIRS: u32 = 524_288;
const S_JOINED: u64 = 505;
/// Places and pairs of plants, then a bit for each slot with some.
const S_SWAY: [std::ops::Range<u64>; 2] = [768..771, 776..904];
/// A bit for each view of a lamp with something missing.
const S_LATE: u64 = 752;
/// A bit for the first view of a lamp's next views once they are on show.
const S_SHOWN: u64 = 760;
const VIEW_WORDS: usize = LOCAL_VIEWS / 32;
const ARGS: [&str; 6] = ["touch", "instances", "clusters", "expand", "triangles", "groups"];
const A_CLEAR: u64 = ARGS.len() as u64;
const A_DRAWS: u64 = A_CLEAR + 1;
/// Draws of clusters and triangles for one of the two atlases.
const DRAW_COUNT: usize = 6;
const A_SWAYS: u64 = A_DRAWS + 2 * DRAW_COUNT as u64;
const A_HIDES: u64 = A_SWAYS + 1;
const A_SHORT: u64 = A_HIDES + 1;
const A_INSIDE: u64 = A_SHORT + 1;
const A_SHORT_INSIDE: u64 = A_INSIDE + 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct PageView {
    view_proj: [[f32; 4]; 4],
    origin: [f32; 3],
    lod_scale: f32,
    base: u32,
    side: u32,
    wrap: [u32; 2],
    kind: u32,
    near: f32,
    range: f32,
    light: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct SunLevel {
    moved: [i32; 2],
    inside: [i32; 2],
    turned: u32,
    fixed_plants: u32,
    sway_capacity: u32,
    plant_scale: f32,
}

/// The spare table may represent any sun level. Use its actual texel size.
/// Whole crowns keep the caster lists bounded on a drive through dense
/// trees. The intermediate setting preserves the finer cuts close up.
fn plant_shadow_scale(texel: f64, crowns: u32) -> f32 {
    if crowns == 0 || (crowns == 1 && texel < 0.25) {
        1.0
    } else if crowns == 1 && texel < 0.5 {
        0.5
    } else if crowns == 5 && texel <= 0.0625 {
        // One texel up to metre-wide pages, then two, four and eight.
        (0.0078125 / texel).min(1.0) as f32
    } else if crowns == 4 && texel < 0.0625 {
        // A page less than eight metres across can put individual gaps
        // on the nearby forest floor. Keep the full cut for those pages.
        1.0
    } else if crowns == 4 && texel == 0.0625 {
        // One transition level with half-metre detail before whole crowns.
        0.125
    } else if crowns == 3 && texel <= 0.0625 {
        // Four texels of error on levels zero to five. At the edge of
        // that range a page spans eight metres and covers most of a tree.
        0.25
    } else {
        // Keep ROOT_ERROR above the refinement threshold. Zero would
        // reject even the root and remove the caster altogether.
        1.0 / 4_294_967_296.0
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct MarkLight {
    position: [f32; 3],
    range: f32,
    first: u32,
    count: u32,
    candela: f32,
    source_radius: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Shadows {
    frame: u32,
    slots: u32,
    columns: u32,
    rows: u32,
    camera: u32,
    view_count: u32,
    light_count: u32,
    flags: u32,
    instance_count: u32,
    page_capacity: u32,
    moved_count: u32,
    range_count: u32,
    group_count: u32,
    page_limit: u32,
    under: [u32; 2],
    work_limit: u32,
    mark_step: u32,
    mark_at: [u32; 2],
    spare_level: u32,
    spare_left: u32,
    stamp: u32,
    finish_in: u32,
    next_view: u32,
    next_count: u32,
    plants: u32,
    gust_cells: f32,
    near_at: [u32; 2],
    moving_coarser: f32,
    fixed_budget: u32,
    later: [u32; VIEW_WORDS],
    levels: [SunLevel; SUN_VIEWS],
    view_of_table: [[u32; 4]; 3],
    views: [[u32; 4]; 67],
    stale: [[u32; 4]; 3],
    ranges: [[[u32; 2]; 2]; MOVED_RANGES / 2],
    lights: [MarkLight; SHADOW_LIGHTS],
    // Near rock faces share the camera cut even on a coarse sun page.
    eye_scale: [f32; 4],
    eye_limits: [f32; 4],
    plant_keys: [u16; 272],
}
const _: () = assert!(VIEWS <= 272);

/// Frames for which a camera has to be in one place before it stands. From then on nothing depends on the way there any more, because two
/// equal pictures want the same pages. A head that breathes is in one place too for some frames, at the end of each breath.
const STANDS: u32 = 16;
/// Where a camera is, and for how many frames it has been there.
fn stood((last, frames): (Vec3, u32), now: Vec3) -> (Vec3, u32) {
    (now, if last == now { frames.saturating_add(1) } else { 0 })
}

/// The key of a view in the order of the plants: a step for how far away it is in parts of its own size, and below that five bits for whom it
/// belongs to. One close to the border between two steps keeps that of its `last` key until all cameras stand, or a head that breathes would
/// have its pages drawn again and again.
fn plant_key(far: f32, own: u16, last: u16, stands: bool) -> u16 {
    let step = (4.0 * far.max(1.0e-6).log2() + 0.5 * PLANT_STEPS).clamp(0.0, PLANT_STEPS - 0.01);
    let last = last >> 5;
    let step = if !stands && (step - f32::from(last) - 0.5).abs() < 0.75 { last } else { step as u16 };
    step << 5 | own
}
/// The streamed sun takes its limits from the two controls. A cut needs all levels immediately.
fn page_limits(preset: [u32; 2], caps: [u32; 2], streamed: bool, whole: bool) -> ([u32; 2], bool) {
    if whole { return ([u32::MAX; 2], false); }
    let limit = |value| if value == 0 { u32::MAX } else { value };
    if streamed { return (caps.map(limit), caps != [0; 2]); }
    (preset.map(limit), false)
}

const FLAG_SUN: u32 = 1;
const FLAG_NEW_MOVE: u32 = 2;
const FLAG_MOVERS: u32 = 4;
const FLAG_PLANTS: u32 = 8;
const FLAG_HIDES: u32 = 16;
const FLAG_LEAVES_HIDDEN: u32 = 64;
const FLAG_FINER: u32 = 32;
const FLAG_STRIPS: u32 = 128;
const HOLD_SHIFT: u32 = 8;
#[cfg(not(target_arch = "wasm32"))]
const FLAG_TRACE: u32 = 1 << 31;
/// Frames a page keeps its place after a pixel wanted it, `[moving, still]` camera. The jitter repeats after eight.
const HOLD: [u32; 2] = [1, 8];

/// The atlas and the buffers that go with it. Everything about its pages is on the GPU.
struct Pool {
    distant: Option<distant::Distant>,
    /// Pages a row and a column of the atlas.
    size: [u32; 2],
    /// How many at its end are for plants that sway.
    plants: u32,
    /// Whether the table has room for what hides behind each page.
    hides: bool,
    atlas: horizon_gpu::TextureView,
    /// The same of what is still in pages with movers.
    under_size: [u32; 2],
    /// What `most_under` was when it was made.
    most_under: u32,
    under: horizon_gpu::TextureView,
    state: horizon_gpu::Buffer,
    masks: horizon_gpu::Buffer,
    slots: horizon_gpu::Buffer,
    orders: horizon_gpu::Buffer,
    pairs: horizon_gpu::Buffer,
    boxes: horizon_gpu::Buffer,
    casters: horizon_gpu::Buffer,
    groups: horizon_gpu::Buffer,
    moves: horizon_gpu::Buffer,
    fields: horizon_gpu::Buffer,
    args: horizon_gpu::Buffer,
    /// Of the shadow pages' own culling run.
    visible_clusters: horizon_gpu::Buffer,
    /// Not the scene's, which the glass passes read later in the frame.
    raster_list: horizon_gpu::Buffer,
    counters: horizon_gpu::Buffer,
    draw_mask: horizon_gpu::Buffer,
    /// Instances `casters` has room for.
    capacity: u32,
}

/// The casters, their groups and the frames of their last moves.
fn caster_lists(gpu: &Gpu, instances: u32) -> [horizon_gpu::Buffer; 3] {
    [
        storage_buffer(gpu, "shadow casters", u64::from(instances) * 112),
        storage_buffer(gpu, "groups of casters", u64::from(instances.div_ceil(GROUP)) * 32),
        storage_buffer(gpu, "frames of the last moves", u64::from(instances) * 4),
    ]
}

/// Whether each page says how far it lets light through.
fn says_what_hides() -> bool {
    use crate::trial::{HIDDEN_CASTERS, HIDDEN_SUN};
    HIDDEN_CASTERS.on() || HIDDEN_SUN.on() || crate::trial::SUN_FLAT.on()
}

/// Pages a row and a column of the part under the movers, for an atlas of `size`.
fn under_pages(size: [u32; 2], most: u32) -> [u32; 2] {
    let columns = size[0].min(most);
    [columns, ((size[0] * size[1] / 2).min(most) / columns).max(1)]
}

fn most_under() -> u32 {
    (crate::trial::UNDER_PLACES.get() as u32).clamp(1, MOST_UNDER)
}

impl Pool {
    /// Where the table has what hides behind the pages, `hides_at` in store.wgsl. 0 when it has no room for that.
    fn hides_from(&self) -> u32 {
        if self.hides { (FIELDS_AT + u64::from(2 * FIELD * self.plants)) as u32 } else { 0 }
    }

    /// Puts the atlas and the tables into `scene`.
    fn new(gpu: &Gpu, scene: &mut SceneResources, size: [u32; 2], plants: bool) -> Self {
        use horizon_gpu::BufferUsages as U;
        let words = |label: &str, count: u64| storage_buffer(gpu, label, count * 4);
        let depth = |label, size: [u32; 2]| {
            let [width, height] = size.map(|pages| pages * PAGE_TEXELS);
            let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                label: Some(label),
                size: horizon_gpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: horizon_gpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT
                    | horizon_gpu::TextureUsages::TEXTURE_BINDING
                    | horizon_gpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            texture.create_view(&Default::default())
        };
        let atlas = depth("shadow atlas", size);
        let plants = if plants { (size[0] * size[1] / 4).min(MOST_PLANTS) } else { 0 };
        let most_under = most_under();
        let under_size = under_pages(size, most_under);
        scene.shadow_atlas = atlas.clone();
        let hides = says_what_hides();
        let depths = if hides { u64::from(size[0] * size[1]) * HIDE_WORDS } else { 0 };
        let distant = crate::trial::DISTANT_SUN.on().then(distant::Distant::default);
        let extra = if distant.is_some() { distant::WORDS } else { 0 };
        scene.shadow_table = words("shadow page table", FIELDS_AT + u64::from(2 * FIELD * plants) + depths + extra);
        scene.shadow_views = views_buffer(gpu);
        let draw_mask = scene.shadow_news.drawn.insert(uniform_buffer(gpu, "shadow draw masks", u64::from(DRAW_WORDS) * 4)).clone();
        scene.changed();
        let capacity = scene.capacity.instances;
        let [casters, groups, moves] = caster_lists(gpu, capacity);
        Self {
            size,
            plants,
            hides,
            distant,
            atlas,
            most_under,
            under_size,
            under: depth("shadow atlas under the movers", under_size),
            state: words("shadow state", STATE_WORDS),
            masks: words("shadow page masks", u64::from(MASK_WORDS * 9 + STRIP_WORDS) + {
                #[cfg(not(target_arch = "wasm32"))]
                { trace::PageTrace::extra_mask_words() }
                #[cfg(target_arch = "wasm32")]
                { 0 }
            }),
            slots: words("shadow slots", u64::from(2 * MOST_SLOTS + MOST_UNDER + 1) * 4),
            orders: words("shadow orders", u64::from(MOST_SLOTS) * 3 + AIMS as u64 + u64::from(GROUP_CAP + MOST_UNDER + MOST_PLANTS)),
            pairs: words("shadow pairs", u64::from(PAIR_CAP + 4 * LIST_TRIANGLES + SWAY_PAIRS + SHORT_PAIRS + INSIDE_PAIRS)),
            boxes: words("moved boxes", u64::from(BOX_CAP) * 8),
            casters,
            groups,
            moves,
            fields: words("sway fields in the making", u64::from((plants * FIELD * CELL_WORDS).max(1))),
            args: gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("shadow arguments"),
                size: (A_SHORT_INSIDE + 1) * 16,
                usage: U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC,
                mapped_at_creation: false,
            }),
            visible_clusters: words("clusters in shadow pages", u64::from(VISIBLE_CAP) * 2),
            raster_list: words("lists of clusters in shadow pages", u64::from(VISIBLE_CAP) * 3),
            counters: words("shadow counters", COUNTER_WORDS.into()),
            draw_mask,
            capacity,
        }
    }

    /// The instances' buffer may have grown, and what goes with it has to as well. Only the GPU knows what is in these, so
    /// it copies that, and no shadow has to be drawn again. A larger buffer of instances is a new generation of the scene,
    /// which makes the bind groups again.
    fn grow(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, instances: u32) {
        if instances <= self.capacity {
            return;
        }
        self.capacity = instances;
        for (held, larger) in [&mut self.casters, &mut self.groups, &mut self.moves].into_iter().zip(caster_lists(gpu, instances)) {
            encoder.copy_buffer_to_buffer(held, 0, &larger, 0, held.size());
            *held = larger;
        }
    }

    /// Pages for all but plants that sway.
    fn slot_count(&self) -> u32 {
        self.size[0] * self.size[1] - self.plants
    }
}

/// Pages a row and a column for the texels the settings ask for. A row has a power of two, so that every read finds its page without
/// a division.
fn atlas_pages(gpu: &Gpu, texels: [u32; 2]) -> [u32; 2] {
    let most = gpu.device.limits().max_texture_dimension_2d / PAGE_TEXELS;
    let columns = 1 << (texels[0] / PAGE_TEXELS).clamp(1, most.min(MOST_SLOTS)).ilog2();
    [columns, (texels[1] / PAGE_TEXELS).clamp(1, most.min(MOST_SLOTS / columns))]
}

/// What a camera has of its own, because several can be recorded into one encoder.
struct CameraState {
    clip: SunClip,
    /// See [`stood`].
    stood: (Vec3, u32),
    /// The last frame it was recorded in.
    frame: u32,
    /// Since the scene opened or the last cut: frames so far, and frames until all shadows have to be there. The second is 0
    /// when that is over.
    opens: [u32; 2],
    /// How far geometry may be off, a metre away.
    geometry: f32,
    /// What `cs_mark_near` looks at in this frame, see [`near_groups`].
    near: [[u32; 2]; 2],
    page_views: Input,
    shadows: Input,
    /// Copied into `SceneResources::shadow_views` when it is this camera's turn.
    sampled: Input,
    /// With the generations they were made for: of the scene, the view and the maps.
    groups: Option<([u64; 3], Vec<Vec<horizon_gpu::BindGroup>>)>,
}

impl CameraState {
    /// Whether nothing of it depends on the way there any more, or nobody has recorded it in the frame `last` or since. The place of the
    /// faces of probes stays for as long as there are probes, and nobody comes to rest there.
    fn stands(&self, last: u32) -> bool {
        self.frame < last || self.stood.1 >= STANDS
    }
}

/// Filled once a frame a camera, and kept because of its size.
struct Scratch {
    page_views: Box<[PageView; VIEWS]>,
    sampled: Box<[GpuShadowView; VIEWS]>,
    shadows: Box<Shadows>,
    first_views: Box<[u32; MAX_LIGHTS as usize]>,
}

/// Made when something first asks for shadows.
struct Kit {
    stages: Vec<Stage>,
    /// Uniforms picked by a dynamic offset, `stride` bytes apart.
    cull_params: horizon_gpu::Buffer,
    sizes: horizon_gpu::Buffer,
    first_pairs: horizon_gpu::Buffer,
    stride: u32,
    pool: Pool,
}

pub struct Shadow {
    #[cfg(not(target_arch = "wasm32"))]
    trace: Option<trace::Trace>,
    #[cfg(not(target_arch = "wasm32"))]
    page_trace: Option<trace::PageTrace>,
    /// Exercise a frame with no discretionary draws. Zero in a scene means unlimited.
    #[cfg(test)]
    no_spare_draws: bool,
    #[cfg(test)]
    sway_pair_limit: u32,
    #[cfg(test)]
    redraw_limit: u32,
    kit: Option<Kit>,
    cameras: Vec<CameraState>,
    locals: LocalViews,
    follow: Follow,
    /// The views of a lamp are new in this frame, and what they need has to be known at once.
    follows: bool,
    /// Where the lamps are whose views are new, and how far they reach.
    begun: Vec<(Vec3, f32)>,
    scratch: Scratch,
    /// Views of local lights that have to be drawn again in this frame.
    stale: [u32; VIEWS.div_ceil(32)],
    /// The frame of the last call, and the one it was before.
    frame: Option<u32>,
    /// Frames in which the passes ran. The GPU counts the age of pages in these.
    clock: u32,
    /// Whether all cameras stand, as the first one of the frame found it. All of the frame go by it, or they would disagree about the lamps.
    stands: bool,
    /// The clock when the world last named something as moved.
    stirred: Option<u32>,
    /// What is new in this frame counts as a mover.
    new_moves: bool,
    still: Still,
    /// Geometry is still coming.
    loading: bool,
    /// The largest `SceneResources::coarser_shadows` that a page on show may have been drawn with.
    coarsest: f32,
    /// All pages are drawn again, because their shapes may be finer now.
    finer: bool,
    /// The passes don't run in this frame.
    resting: bool,
    /// For tools that measure the passes: false runs them in every frame.
    #[doc(hidden)]
    pub may_rest: bool,
    /// For tools that measure: a bit for each level of the sun that is drawn again as a whole in every frame.
    #[doc(hidden)]
    pub redraw: u32,
    /// Looks for pages at all pixels in every frame that otherwise take turns. For tools.
    #[doc(hidden)]
    pub thorough: bool,
    /// There has been an instance that sways.
    plants: bool,
    wind_range: f32,
    sun_crowns: u32,
    epoch: u64,
    /// [`Stream::loaded`](crate::stream::Stream::loaded) as it was in the last frame.
    meshes: u32,
    instances: u32,
    /// Groups that hold an instance of this frame or the last.
    groups: u32,
    /// The shadows of the last frame are still in the tables.
    shown: bool,
    /// Timestamps of a test, [`MARKS`] a frame, and how many are taken.
    #[cfg(test)]
    times: Option<(horizon_gpu::QuerySet, u32)>,
}

/// Whether shadows whose shapes were `drawn` this many times coarser are worth drawing again now that `may` is enough. What
/// they have too little falls slowly, so it goes in steps.
fn is_finer(drawn: f32, may: f32) -> bool {
    drawn > may * 1.5 || may == 1.0 && drawn > 1.05
}

/// Which of the next views of lamps the GPU shows already, as it was some frames ago.
#[derive(Default)]
struct Follow {
    /// The frame it is from, and a bit for each first view.
    answer: Arc<Mutex<(u32, [u32; VIEW_WORDS])>>,
}

impl Follow {
    /// `clock` is the last recorded frame.
    fn ask(&self, gpu: &Gpu, state: &horizon_gpu::Buffer, clock: u32) {
        let answer = self.answer.clone();
        let words = state.slice(S_SHOWN * 4..(S_SHOWN + VIEW_WORDS as u64) * 4);
        DownloadBuffer::read_buffer(&gpu.device, &gpu.queue, &words, move |bytes| {
            // Without an answer the lamp waits for the next one.
            if let (Ok(bytes), Ok(mut answer)) = (bytes, answer.lock()) {
                *answer = (clock, bytemuck::pod_read_unaligned(&bytes));
            }
        });
    }

    /// The frame it is from.
    fn known(&self) -> u32 {
        self.answer.lock().map_or(0, |answer| answer.0)
    }

    /// Whether these views, which are from the frame `since`, are on show.
    fn shows(&self, held: &Held, since: u32) -> bool {
        let Ok(answer) = self.answer.lock() else { return false };
        let (clock, shown) = &*answer;
        *clock >= since && shown[held.first as usize / 32] >> (held.first % 32) & 1 != 0
    }
}

/// Before the first pass, then after finding the pages, after finding the clusters, and after drawing.
#[cfg(test)]
const MARKS: u32 = 4;

/// Parameters of `cull.wgsl`: the node levels, then the instances and the clusters. The run counts as the second
/// pass, whose clusters are in the second region of their queue.
fn cull_params() -> Vec<[u32; 4]> {
    let level = |level: u32| [1, level & 1, C_NODES_P1 + level, C_NODES_P1 + level + 1];
    (0..MAX_BVH_LEVELS).map(level).chain([[1, 0, C_NODES_P1, 0]]).collect()
}

fn parameters(gpu: &Gpu, label: &str, stride: u32, values: &[[u32; 4]]) -> horizon_gpu::Buffer {
    let mut bytes = vec![0; values.len() * stride as usize];
    for (slot, value) in bytes.chunks_exact_mut(stride as usize).zip(values) {
        slot[..size_of_val(value)].copy_from_slice(bytemuck::bytes_of(value));
    }
    let buffer = uniform_buffer(gpu, label, bytes.len() as u64);
    gpu.queue.write_buffer(&buffer, 0, &bytes);
    buffer
}

impl Kit {
    fn new(gpu: &Gpu, scene: &mut SceneResources, size: [u32; 2], plants: bool) -> Self {
        let stride = gpu.device.limits().min_uniform_buffer_offset_alignment.max(16);
        // Of the first two bins, then of the lists of triangles.
        let list = |list: u32| PAIR_CAP + list * LIST_TRIANGLES;
        let starts = [0, 524_288, list(0), list(1), list(2), list(3)];
        // What goes under the movers fills the same lists from their ends.
        let ends = [524_288, 655_360, list(1), list(2), list(3), list(4)];
        let short = list(4) + SWAY_PAIRS;
        // Clusters with few triangles, those inside their page, and what is both from the end of the first.
        let alone = [[short, 0, 0, 0], [short + SHORT_PAIRS, 0, 0, 0], [short + SHORT_PAIRS - 1, 1, 0, 0]];
        let first_pairs: Vec<_> =
            starts.map(|at| [at, 0, 0, 0]).into_iter().chain(ends.map(|end| [end - 1, 1, 0, 0])).chain(alone).collect();
        let numbers = |values: &[u32]| values.iter().map(|v| [*v, 0, 0, 0]).collect::<Vec<_>>();
        Self {
            stages: passes::stages(gpu),
            cull_params: parameters(gpu, "shadow culling parameters", stride, &cull_params()),
            sizes: parameters(gpu, "shadow argument steps", stride, &numbers(&[0, 1, 2, 3, 4, 5, 6, 7])),
            first_pairs: parameters(gpu, "first shadow pairs", stride, &first_pairs),
            stride,
            pool: Pool::new(gpu, scene, size, plants),
        }
    }
}

/// Records dispatches of one camera.
struct Recorder<'a, 'e> {
    pass: &'e mut horizon_gpu::ComputePass<'static>,
    kit: &'a Kit,
    groups: &'a [Vec<horizon_gpu::BindGroup>],
}

impl Recorder<'_, '_> {
    fn set(&mut self, stage: usize, groups: usize, parameter: Option<u32>) {
        if let Pipeline::Compute(pipeline) = &self.kit.stages[stage].pipeline {
            self.pass.set_pipeline(pipeline);
        }
        let offset = parameter.map(|p| p * self.kit.stride);
        for (number, group) in self.groups[groups].iter().enumerate() {
            let offsets = if number == 0 { offset.as_slice() } else { &[] };
            self.pass.set_bind_group(number as u32, group, offsets);
        }
    }
    fn run(&mut self, stage: usize, workgroups: [u32; 2]) {
        self.set(stage, stage, None);
        self.pass.dispatch_workgroups(workgroups[0], workgroups[1], 1);
    }
    /// Turns counters into the arguments of the next step.
    fn size(&mut self, step: u32) {
        self.set(passes::SIZES, passes::SIZES, Some(step));
        self.pass.dispatch_workgroups(1, 1, 1);
    }
    fn indirect(&mut self, stage: usize, parameter: Option<u32>, args: u64) {
        self.set(stage, stage, parameter);
        self.pass.dispatch_workgroups_indirect(&self.kit.pool.args, args * 16);
    }
}

/// The line for the log when shadows never come to rest: `state` and `slots` of store.wgsl after the last frame.
fn what_waits(state: &[u32], slots: &[[u32; 4]], known: &str) -> String {
    let [budget, overflow, drawn, requests, unrest] = [0, 1, 3, 5, 292].map(|word: usize| state[word]);
    let clock = slots.iter().map(|slot| slot[1]).max().unwrap_or(0);
    let wanted = || slots.iter().enumerate().filter(|(_, slot)| slot[0] != 0 && slot[1] == clock);
    let is_rough = |at: usize| state[8 + at / 32] >> (at % 32) & 1 != 0 || slots[at][3] & 2 != 0;
    let stale = wanted().filter(|(_, slot)| slot[3] & 1 != 0).count();
    let rough = wanted().filter(|(at, _)| is_rough(*at)).count();
    let mut line = format!(
        "Shadows didn't converge within {} frames. Rendering continues. Frame {clock}: {} pages requested, {} new, {} of {} slots used, {} pages rendered, {stale} pending, {rough} from coarse geometry. Local lights {:.2} levels coarser, page budget {}, full lists {:#x}, unrest {}, {known}. First pending or coarse pages (slot, page, state, frame of the request):",
        still::LONGEST,
        wanted().count(),
        requests,
        slots.iter().filter(|slot| slot[0] != 0).count(),
        slots.len(),
        drawn,
        f32::from_bits(state[S_COARSER as usize]),
        budget,
        overflow,
        unrest,
    );
    for (at, slot) in wanted().filter(|(at, slot)| slot[3] & 1 != 0 || is_rough(*at)).take(8) {
        line += &format!(" {at} {} {:#x} {},", slot[0] - 1, slot[3], slot[2] >> 20);
    }
    line.trim_end_matches([',', ':']).into()
}

/// The wind for the plants in shadow pages, as sways.wgsl has it from `WIND_AT` on.
fn wind_words(wind: &Wind, forest: bool) -> Vec<u32> {
    let table = wind.table_for(forest);
    let low = |word: i32| i32::from(word as u16 as i16);
    let phases = |of: fn(&[i32; 4]) -> i32| table.phases.iter().map(move |words| of(words) as f32 / 2047.0);
    let stems = phases(|words| i32::from(words[0] as u16 as i16));
    let [calm, strong] = [phases(|words| words[0] >> 16), phases(|words| i32::from(words[1] as u16 as i16))];
    let way = [low(table.phases[0][3]), table.phases[0][3] >> 16].map(|part| part as f32 / 1023.0);
    let floats = stems.chain(calm).chain(strong).chain(way).map(f32::to_bits);
    floats.chain(table.gusts.iter().flatten().copied()).collect()
}

/// Metres a pixel covers at a distance of one metre, or anywhere in an orthographic view.
fn pixel_size(camera: &Camera, height: u32) -> (f32, bool) {
    match camera.projection {
        Projection3D::Perspective { fov } => (2.0 * (fov.to_radians() * 0.5).tan() / height as f32, false),
        Projection3D::Orthographic { height: metres } => (metres / height as f32, true),
    }
}

/// The size of a pixel on the lit things around a light, in the view that shows them largest.
fn pixel_near(views: &[View3D], position: Vec3, range: f32) -> f32 {
    let one = |view: &View3D| {
        let (size, flat) = pixel_size(&view.camera, crate::view::render_size(view)[1]);
        let distance = view.camera.position.distance(position);
        if flat { size } else { size * (distance - range * 0.5).max(range * 0.25) }
    };
    views.iter().map(one).fold(f32::MAX, f32::min)
}

/// The groups of `cs_mark_near` that see what `lamps` may reach: the first one, and how many there are each way. A lamp is a
/// box here, which the view shows as a box around its corners, or as the whole picture if one of them is behind the camera.
fn near_groups(camera: &Camera, [width, height]: [u32; 2], lamps: &[(Vec3, f32)]) -> [[u32; 2]; 2] {
    // 8 groups of 2 pixels.
    const SIDE: f32 = 16.0;
    let size = Vec2::new(width as f32, height as f32);
    let clip = crate::view::view_projection(camera, size.x / size.y, Vec2::ZERO);
    let (mut least, mut most) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for (position, range) in lamps {
        let away = *position - camera.position;
        for corner in 0..8 {
            let sign = |axis: u32| if corner >> axis & 1 == 0 { -range } else { *range };
            let at = clip * (away + Vec3::new(sign(0), sign(1), sign(2))).extend(1.0);
            if at.w <= camera.near.max(1e-3) {
                (least, most) = (Vec2::ZERO, size);
                break;
            }
            let pixel = (Vec2::new(at.x, -at.y) / at.w * 0.5 + 0.5) * size;
            (least, most) = (least.min(pixel), most.max(pixel));
        }
    }
    let first = (least.clamp(Vec2::ZERO, size) / SIDE).floor().as_uvec2();
    let end = (most.clamp(Vec2::ZERO, size) / SIDE).ceil().as_uvec2();
    if lamps.is_empty() || end.cmple(first).any() { [[0; 2]; 2] } else { [first.into(), (end - first).into()] }
}

fn wants_sun(world: &RenderWorld3D) -> bool {
    let direction = Vec3::from(world.environment.sun_direction);
    world.environment.flags & SUN_SHADOWS != 0 && direction.is_finite() && direction.length_squared() > 1e-12
}

/// Puts the ranges of the first `count` instances that may have changed into `out`, each with the number of instances before it.
/// When there are too many of them, neighbours become one. What didn't change is found out later.
fn moved_ranges(world: &RenderWorld3D, count: u32, before: u32, everything: bool, out: &mut [[u32; 2]]) -> [u32; 2] {
    if everything {
        out[0] = [0, 0];
        return [1, count.max(before)];
    }
    let (mut used, mut total) = (0, 0);
    let mut add = |first: u32, end: u32| {
        if end > first {
            out[used] = [first, total];
            used += 1;
            total += end - first;
        }
    };
    let room = MOVED_RANGES - 1;
    for some in world.moved.chunks(world.moved.len().div_ceil(room).max(1)) {
        let first = some.iter().map(|r| r.start).min().unwrap_or(0);
        let end = some.iter().map(|r| r.end).max().unwrap_or(0);
        add(first, end.min(count));
    }
    // Instances that are gone.
    add(count, before);
    [used as u32, total]
}

fn dispatch_rows(invocations: u32) -> [u32; 2] {
    let groups = invocations.div_ceil(64);
    [groups.min(ROW), groups.div_ceil(ROW)]
}

impl Shadow {
    pub fn new(_gpu: &Gpu) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            trace: trace::Trace::from_env(),
            #[cfg(not(target_arch = "wasm32"))]
            page_trace: trace::PageTrace::from_env(),
            #[cfg(test)]
            no_spare_draws: false,
            #[cfg(test)]
            sway_pair_limit: SWAY_PAIRS,
            #[cfg(test)]
            redraw_limit: 0,
            kit: None,
            cameras: vec![],
            locals: LocalViews::new(),
            follow: Follow::default(),
            follows: false,
            begun: vec![],
            scratch: Scratch {
                page_views: Box::new([Zeroable::zeroed(); VIEWS]),
                sampled: Box::new([Zeroable::zeroed(); VIEWS]),
                shadows: Box::new(Zeroable::zeroed()),
                first_views: Box::new([0; MAX_LIGHTS as usize]),
            },
            stale: Default::default(),
            frame: None,
            clock: 0,
            stands: false,
            stirred: None,
            new_moves: false,
            still: Still::default(),
            loading: false,
            resting: false,
            may_rest: true,
            redraw: 0,
            coarsest: 1.0,
            finer: false,
            thorough: false,
            plants: false,
            wind_range: 0.0,
            sun_crowns: 0,
            epoch: 0,
            meshes: 0,
            instances: 0,
            groups: 0,
            shown: false,
            #[cfg(test)]
            times: None,
        }
    }
    #[cfg(test)]
    fn mark(&self, encoder: &mut horizon_gpu::CommandEncoder, number: u32) {
        if let Some((set, taken)) = self.times.as_ref().filter(|(set, taken)| *taken < set.count()) {
            encoder.write_timestamp(set, taken + number);
        }
    }
    #[cfg(not(test))]
    fn mark(&self, _: &mut horizon_gpu::CommandEncoder, _: u32) {}

    /// The pipelines and the atlas, ahead of the first frame with something that casts a shadow.
    pub fn make(&mut self, gpu: &Gpu, scene: &mut SceneResources, texels: [u32; 2]) {
        self.kit.get_or_insert_with(|| Kit::new(gpu, scene, atlas_pages(gpu, texels), false));
    }

    /// For tools that count: `state`, `slots` and `masks` of store.wgsl, and how many views moved boxes were tested in.
    #[doc(hidden)]
    pub fn counters(&self) -> Option<([&horizon_gpu::Buffer; 3], u32)> {
        let pool = &self.kit.as_ref()?.pool;
        Some(([&pool.state, &pool.slots, &pool.masks], self.scratch.shadows.view_count))
    }

    /// The next world is another one, so every page is drawn again. Its instances and meshes have the numbers of the last one, and
    /// one that stands in the same place would else keep the shadow of what stood there.
    pub fn forget(&mut self) {
        self.frame = None;
    }

    /// Whether pages may still be waiting to be drawn. So it is while anything moves, and for some frames after that, but
    /// never for more than [`still::LONGEST`].
    pub fn is_waiting(&self) -> bool {
        self.shown && self.still.waits(self.clock)
    }

    /// Leaves the atlas, the page table and the shadow views in `SceneResources`. `meshes` is what `Stream::loaded` says.
    /// `missing` are pages of geometry on their way.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, meshes: u32, missing: u32) {
        // The faces of the probes are a camera too, which nobody draws with most of the time. What is bound for it would keep a
        // geometry heap in memory that was replaced.
        for camera in &mut self.cameras {
            camera.groups.take_if(|(made_for, _)| made_for[0] != ctx.scene.generation());
        }
        // Probe faces need the undimmed sun even under solid cloud cover.
        // Keep the shared atlas available for those views and local lamps.
        let sun = wants_sun(ctx.world) && (ctx.targets.capture || ctx.shares().direct_sun()) && ctx.view_index < CAMERAS;
        let any = wants_sun(ctx.world) || ctx.world.lights.iter().any(|l| l.shadow != 0);
        if !any {
            self.hide(ctx);
            return;
        }
        let size = atlas_pages(ctx.gpu, ctx.world.views.first().unwrap_or(ctx.view).settings.shadow_pool);
        if self.frame != Some(ctx.frame) {
            ctx.scene.plants_sway = ctx.scene.plants_sway || self.has_new_plants(ctx.world);
            // Nobody would find them in pages of their own before lighting looks there.
            self.plants = ctx.scene.plants_sway && ctx.scene.finds_plants && crate::trial::PLANT_SHADOWS.on();
        }
        let plants = self.plants;
        let fits = |kit: &Kit| kit.pool.size == size && kit.pool.most_under == most_under() && kit.pool.hides == says_what_hides() && (kit.pool.plants != 0) == plants
            && kit.pool.distant.is_some() == crate::trial::DISTANT_SUN.on();
        // A change moves plants between the still and wind atlases.
        // Invalidate once, then keep the same pages as the camera moves.
        let range = if plants { crate::trial::PLANT_SHADOW_M.get() } else { 0.0 };
        let sun_crowns = crate::trial::SUN_CROWNS.get() as u32;
        let mut everything = self.wind_range != range || self.sun_crowns != sun_crowns;
        self.wind_range = range;
        self.sun_crowns = sun_crowns;
        if !self.kit.as_ref().is_some_and(fits) {
            everything = true;
            match &mut self.kit {
                Some(kit) => kit.pool = Pool::new(ctx.gpu, ctx.scene, size, plants),
                None => self.kit = Some(Kit::new(ctx.gpu, ctx.scene, size, plants)),
            }
        } else if let Some(kit) = &mut self.kit {
            kit.pool.grow(ctx.gpu, &mut ctx.encoder, ctx.scene.capacity.instances);
        }
        let first = self.frame != Some(ctx.frame);
        if first {
            // After a frame without, nobody knows what has moved.
            everything |= !self.shown || self.frame.is_none_or(|f| f.wrapping_add(1) != ctx.frame);
            if let Some(field) = self.kit.as_mut().and_then(|kit| kit.pool.distant.as_mut()) {
                field.update(ctx, everything);
            }
            // A mesh that comes to be drawn gives a shadow to instances that didn't move, and that is frames after the
            // world named it.
            let arrived = std::mem::replace(&mut self.meshes, meshes) != meshes;
            self.loading = arrived || missing != 0;
            if self.loading {
                self.still.loads(self.clock + 1);
            }
            let coarser = ctx.scene.coarser_shadows;
            self.finer = is_finer(self.coarsest, coarser);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(trace) = &mut self.trace {
                self.finer |= trace.begin(ctx);
            }
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(trace) = &mut self.page_trace {
                trace.begin(ctx);
            }
            self.resting = self.rests(ctx, everything || arrived || self.finer);
            if !self.resting {
                self.coarsest = if everything || self.finer { coarser } else { self.coarsest.max(coarser) };
                if let Some(kit) = self.kit.as_ref().filter(|_| self.locals.is_late()) {
                    self.follow.ask(ctx.gpu, &kit.pool.state, self.clock);
                }
                self.clock += 1;
                if self.still.gives_up(self.clock) {
                    self.say_what_waits(ctx, missing);
                }
                self.begin_frame(ctx, everything, arrived);
            }
            if plants {
                let at = WIND_AT * 4;
                let forest = ctx.world.views.iter().any(|v| v.settings.vegetation.is_some());
                ctx.gpu.queue.write_buffer(&ctx.scene.shadow_table, at, bytemuck::cast_slice(&wind_words(&ctx.world.wind, forest)));
            }
            (self.epoch, self.frame, self.shown) = (ctx.world.epoch, Some(ctx.frame), true);
        }
        ctx.scene.shadow_news.tell(ctx.frame, self.resting, everything);
        ctx.scene.shadow_news.counters = self.kit.as_ref().filter(|_| !self.resting).map(|kit| kit.pool.counters.clone());
        if self.resting {
            #[cfg(not(target_arch = "wasm32"))]
            if first && let Some(trace) = &mut self.page_trace {
                trace.record(ctx, None);
            }
            self.rest(ctx, first);
            return;
        }
        self.write_camera(ctx, sun, first, everything);
        self.encode(ctx, sun, first);
        #[cfg(not(target_arch = "wasm32"))]
        if first && let (Some(trace), Some(kit)) = (&mut self.trace, &self.kit) {
            trace.record(ctx, &kit.pool, &self.scratch);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if first && let Some(trace) = &mut self.page_trace {
            trace.record(ctx, self.kit.as_ref().map(|kit| &kit.pool));
        }
        #[cfg(test)]
        if let Some((set, taken)) = &mut self.times {
            *taken = set.count().min(*taken + MARKS);
        }
    }

    /// Writes into the log what the last frame wanted and what was missing, for finding out why shadows never came to rest.
    fn say_what_waits(&self, ctx: &FrameContext<'_>, missing: u32) {
        let (Some(kit), gpu) = (&self.kit, ctx.gpu) else { return };
        let (state, slots) = (&kit.pool.state, &kit.pool.slots);
        let places = kit.pool.slot_count() as usize;
        let known = format!(
            "{} views, {} missing geometry pages, local lights {}, limit per frame: {} pages, {} work units",
            self.scratch.shadows.view_count,
            missing,
            if self.locals.is_late() { "late" } else { "in place" },
            self.scratch.shadows.page_limit,
            self.scratch.shadows.work_limit
        );
        // Whichever arrives last writes the line.
        let both = Arc::new(Mutex::new((vec![], vec![])));
        let say = move |found: &(Vec<u32>, Vec<[u32; 4]>)| {
            if !found.0.is_empty() && !found.1.is_empty() {
                log_warning!("{}", what_waits(&found.0, &found.1, &known));
            }
        };
        let (other, say_too) = (both.clone(), say.clone());
        let words = state.slice(..(S_SHOWN + VIEW_WORDS as u64) * 4);
        DownloadBuffer::read_buffer(&gpu.device, &gpu.queue, &words, move |bytes| {
            if let (Ok(bytes), Ok(mut found)) = (bytes, both.lock()) {
                found.0 = bytemuck::pod_collect_to_vec(&bytes);
                say(&found);
            }
        });
        DownloadBuffer::read_buffer(&gpu.device, &gpu.queue, &slots.slice(..places as u64 * 16), move |bytes| {
            if let (Ok(bytes), Ok(mut found)) = (bytes, other.lock()) {
                found.1 = bytemuck::pod_collect_to_vec(&bytes);
                say_too(&found);
            }
        });
    }

    /// Whether something that sways has come since the last frame.
    fn has_new_plants(&self, world: &RenderWorld3D) -> bool {
        let sways = |instances: &[GpuInstance]| instances.iter().any(|instance| instance.flags & INSTANCE_SWAYS != 0);
        let known = self.instances as usize;
        if self.frame.is_none() || !self.shown || world.epoch > self.epoch.saturating_add(1) {
            return sways(&world.instances);
        }
        let moved = world.moved.iter().filter_map(|some| world.instances.get(some.start as usize..(some.end as usize).min(world.instances.len())));
        moved.into_iter().any(sways) || world.instances.get(known..).is_some_and(sways)
    }

    /// Whether the shadows of the last frame are right for all views of this one.
    fn rests(&mut self, ctx: &FrameContext<'_>, everything: bool) -> bool {
        let world = ctx.world;
        let same = self.still.same(world, ctx.scene.lamps.changes())
            && !everything
            && !self.locals.is_late()
            && !ctx.targets.capture
            // The first view of the frame is the one that has the wind blow.
            && self.cameras.get(ctx.view_index).is_some_and(|camera| camera.groups.is_some())
            && (!world.shares.direct_sun() || !wants_sun(world) || self.cameras.iter().all(|camera| camera.clip.is_settled()))
            && self.cameras.iter().all(|camera| camera.stands(self.clock))
            && world.moved.is_empty()
            && world.epoch <= self.epoch.saturating_add(1)
            && ctx.scene.instances_of(world) == self.instances;
        let Some(kit) = self.kit.as_ref().filter(|_| same && self.may_rest) else {
            self.still.stir(self.clock + 1);
            return false;
        };
        self.still.rests(ctx.gpu, kit.pool.state.slice(S_CALM * 4..S_CALM * 4 + 4), self.clock)
    }

    /// Only what the sampler has to know of the camera and the wind can be new, and other views may have left theirs.
    fn rest(&mut self, ctx: &mut FrameContext<'_>, first: bool) {
        if first && self.plants {
            self.blow(ctx);
        }
        let Some(state) = self.cameras.get_mut(ctx.view_index) else { return };
        state.opens = [0; 2];
        let geometry = pixel_size(&ctx.view.camera, ctx.targets.size[1]).0 * ctx.view.settings.threshold_px;
        let changed = state.geometry != geometry;
        if changed {
            state.geometry = geometry;
            let at = 2 * size_of::<GpuShadowView>() + offset_of!(GpuShadowView, light);
            state.sampled.write(at as u64, bytemuck::bytes_of(&geometry));
        }
        if changed || ctx.world.views.len() > 1 {
            state.sampled.copy_to(&mut ctx.encoder, &ctx.scene.shadow_views);
        }
    }

    /// The wind of this frame in pages that nobody draws.
    fn blow(&mut self, ctx: &mut FrameContext<'_>) {
        self.bind(ctx);
        let (Some(kit), Some(state)) = (&self.kit, self.cameras.get(ctx.view_index)) else { return };
        let Some((_, groups)) = &state.groups else { return };
        {
            let mut run = Recorder { pass: ctx.encoder.compute("wind in shadow pages"), kit, groups };
            run.run(passes::SWAY_PUSH, [kit.pool.plants, 1]);
        }
        ctx.part("shadow pages: drawing");
    }

    /// Makes the bind groups of a view again when a buffer in them is another one.
    fn bind(&mut self, ctx: &FrameContext<'_>) {
        let (Some(kit), Some(state)) = (&self.kit, self.cameras.get_mut(ctx.view_index)) else { return };
        let maps = &ctx.scene.material_maps;
        let generations = [ctx.scene.generation(), ctx.targets.generation(), maps.generation()];
        if state.groups.as_ref().is_none_or(|(made_for, _)| *made_for != generations) {
            let resources = Resources {
                scene: ctx.scene,
                targets: ctx.targets,
                pool: &kit.pool,
                page_views: &state.page_views,
                shadows: &state.shadows,
                cull_params: &kit.cull_params,
                sizes: &kit.sizes,
                first_pairs: &kit.first_pairs,
            };
            state.groups = Some((generations, passes::bind_groups(ctx.gpu, &kit.stages, &resources, maps)));
        }
    }

    /// Nothing throws a shadow any more. What the tables hold is hidden, once.
    fn hide(&mut self, ctx: &mut FrameContext<'_>) {
        if std::mem::take(&mut self.shown) {
            ctx.encoder.clear_buffer(&ctx.scene.shadow_views, 0, None);
            // The lights' first views, and with them all that is behind them.
            ctx.encoder.clear_buffer(&ctx.scene.shadow_table, u64::from(VIRTUAL_PAGES) * 4, None);
        }
        self.frame = Some(ctx.frame);
        self.epoch = ctx.world.epoch;
    }

    /// What all cameras share: the local lights and the instances that moved.
    fn begin_frame(&mut self, ctx: &FrameContext<'_>, everything: bool, arrived: bool) {
        let world = ctx.world;
        let stale = &mut self.stale;
        *stale = if everything { [u32::MAX; VIEWS.div_ceil(32)] } else { Default::default() };
        let views = if world.views.is_empty() { std::slice::from_ref(ctx.view) } else { &world.views };
        let lights = ctx.scene.lamps.now(world);
        let (settings, follow) = (&ctx.view.settings, &self.follow);
        let progress = Progress {
            clock: self.clock,
            at_once: everything
                || views.iter().any(|view| view.cut)
                || ctx.targets.capture
                || (settings.shadow_page_limit, settings.shadow_work_limit) == (0, 0),
            done: &|held, since| follow.shows(held, since),
            known: follow.known(),
        };
        let before = *stale;
        self.locals.update(
            lights,
            &progress,
            |position, range| pixel_near(views, position, range),
            |view| stale[(SUN_VIEWS + view) / 32] |= 1 << ((SUN_VIEWS + view) % 32),
        );
        self.follows = before != *stale;
        self.begun.clear();
        if self.follows && crate::trial::NEAR_MARKS.on() {
            let begun = self.locals.all().filter(|(_, held, _)| {
                let view = SUN_VIEWS + held.first as usize;
                (before[view / 32] ^ stale[view / 32]) >> (view % 32) & 1 != 0
            });
            self.begun.extend(begun.map(|(light, held, _)| (held.position(), lights[light].range)));
        }
        for (first, held) in self.scratch.first_views.iter_mut().zip(self.locals.held()) {
            *first = if held.count == 0 { 0 } else { SUN_VIEWS as u32 + held.first };
        }
        ctx.gpu.queue.write_buffer(
            &ctx.scene.shadow_table,
            u64::from(VIRTUAL_PAGES) * 4,
            bytemuck::bytes_of(&*self.scratch.first_views),
        );

        // A world that was never drawn may have moved something this one doesn't tell of.
        let all = everything || arrived || world.epoch > self.epoch.saturating_add(1);
        let shadows = &mut self.scratch.shadows;
        let ranges = bytemuck::cast_slice_mut(&mut shadows.ranges);
        let count = ctx.scene.instances_of(world);
        [shadows.range_count, shadows.moved_count] = moved_ranges(world, count, self.instances, all, ranges);
        if shadows.moved_count != 0 {
            self.stirred = Some(self.clock);
        }
        self.new_moves = !all && shadows.moved_count <= NEW_MOVERS;
        self.groups = count.max(self.instances).div_ceil(GROUP);
        self.instances = count;
    }

    /// Whether something may have moved a short time ago. The GPU knows for sure.
    fn may_have_movers(&self) -> bool {
        self.stirred.is_some_and(|at| self.clock - at <= MOVER_FRAMES)
    }

    /// Fills the uniforms of a camera. Local lights are looked at once a frame, with the first camera.
    fn write_camera(&mut self, ctx: &mut FrameContext<'_>, sun: bool, first: bool, everything: bool) {
        let gpu = ctx.gpu;
        self.cameras.truncate(view_slots(ctx));
        while self.cameras.len() <= ctx.view_index {
            self.cameras.push(CameraState {
                clip: SunClip::default(),
                stood: (Vec3::ZERO, 0),
                frame: 0,
                opens: [0; 2],
                geometry: 0.0,
                near: [[0; 2]; 2],
                page_views: Input::of::<[PageView; VIEWS]>(gpu),
                shadows: Input::of::<Shadows>(gpu),
                sampled: Input::of::<[GpuShadowView; VIEWS]>(gpu),
                groups: None,
            });
        }
        let movers = self.may_have_movers();
        if first {
            // The clock is that of this frame by now.
            self.stands = self.cameras.iter().all(|camera| camera.stands(self.clock - 1));
        }
        let stand = self.stands;
        let (Some(kit), Some(state)) = (&self.kit, self.cameras.get_mut(ctx.view_index)) else { return };
        state.stood = stood(state.stood, ctx.view.camera.position);
        if state.stood.1 == STANDS {
            // Its windows and its steps are other ones now, so the pages have to come to rest once more.
            self.still.stir(self.clock);
        }
        let Scratch { page_views, sampled, shadows, .. } = &mut self.scratch;
        let camera = &ctx.view.camera;
        let mut stale = self.stale;
        let mut used = 0;
        let mut use_view = |shadows: &mut Shadows, view: usize| {
            shadows.views[used / 4][used % 4] = view as u32;
            used += 1;
        };

        page_views.fill(Zeroable::zeroed());
        sampled.fill(Zeroable::zeroed());
        // The faces of a cube are the same camera several times a frame.
        let forgotten = everything || (state.frame + 1 != self.clock && state.frame != self.clock);
        // While lamps keep the shadows going without a sun, nobody draws its pages again when something moves in them. So
        // none of them is good any more when it comes back.
        if forgotten || !sun {
            state.clip = SunClip::default();
        }
        #[cfg(test)]
        let had_plane = state.clip.has_plane();
        let mut comes = false;
        if sun {
            state.clip.stands = state.stood.1 >= STANDS;
            let changes = state.clip.update(ctx.environment().sun_direction.into(), camera.position, crate::trial::WHOLE_SHADOWS.on());
            // It may come back at full light, and pages that wait would let it into closed rooms. One that moves from morning to noon
            // comes to another plane, and nobody should see that either.
            comes = state.clip.is_anew();
            let turn = state.clip.turn();
            (shadows.spare_level, shadows.spare_left) = turn.map_or((u32::MAX, 1), |(level, left)| (level as u32, left));
            for (level, change) in changes.iter().enumerate() {
                let view = state.clip.view(level);
                let base = ctx.view_index as u32 * CAMERA_PAGES + view.table as u32 * LEVEL_PAGES;
                shadows.view_of_table[view.table / 4][view.table % 4] = level as u32;
                let [column, row] = view.wrap;
                page_views[level] = PageView {
                    view_proj: view.view_proj.to_cols_array_2d(),
                    origin: view.origin.as_vec3().into(),
                    lod_scale: view.lod_scale / ctx.scene.coarser_shadows,
                    light: change.depth_shift.to_bits(),
                    base,
                    side: PAGES as u32,
                    wrap: view.wrap,
                    ..Zeroable::zeroed()
                };
                sampled[level] = GpuShadowView {
                    view_proj: view.view_proj.to_cols_array_2d(),
                    origin: (view.origin - camera.position.as_dvec3()).as_vec3().into(),
                    texel_m: view.texel as f32,
                    page_table_base: base,
                    pages_x: PAGES as u32 | column << 8 | row << 16,
                    kind: 0,
                    light: 0,
                };
                let half = view.texel * f64::from(PAGE_TEXELS) * f64::from(PAGES / 2);
                let fixed = self.wind_range > 0.0 && half > f64::from(self.wind_range);
                shadows.levels[level] = SunLevel {
                    moved: change.moved,
                    inside: view.inside,
                    turned: view.turned.into(),
                    fixed_plants: fixed.into(),
                    sway_capacity: 0,
                    plant_scale: plant_shadow_scale(view.texel, if ctx.view.settings.vegetation.is_some() { self.sun_crowns } else { 0 }),
                };
                // A pixel of the screen is about as wide as a texel of the level it asks, so the level says how far away it is.
                shadows.plant_keys[level] = plant_key(view.texel as f32 * 100.0, 0, shadows.plant_keys[level], stand);
                stale[level / 32] &= !(1 << (level % 32));
                stale[level / 32] |=
                    u32::from(change.stale || forgotten || self.redraw >> level & 1 != 0) << (level % 32);
                if level != SPARE || turn.is_some() {
                    use_view(shadows, level);
                }
            }
        }

        // What the sampler has to know of the camera.
        let (pixel, flat) = pixel_size(camera, ctx.targets.size[1]);
        let geometry = pixel * ctx.view.settings.threshold_px;
        let scale = crate::view::lod_scale(camera, ctx.targets.size[1], ctx.view.settings.threshold_px);
        shadows.eye_scale = camera.position.extend(scale).to_array();
        let debris = crate::trial::DEBRIS_SHADOW_PIXELS.get() * pixel;
        shadows.eye_limits = [camera.near, crate::view::falloff(ctx.view.settings.lod_distance), if flat { 0.0 } else { 100.0 }, if flat { -debris } else { debris }];
        // The filter of a shadow is a few pixels wide. In a cube face that is more than a wall, and the sun would come in.
        let pixel = if ctx.targets.capture { pixel / crate::capture::finer_shadows(ctx.targets.size[0]) } else { pixel };
        (sampled[0].light, sampled[1].light) = (pixel.to_bits(), flat.into());
        sampled[2].light = geometry.to_bits();
        sampled[3].light = self.plants.into();
        // Leaves keep their detail far away, and for them this is more than is needed. That only makes their own shade a
        // little brighter.
        let grows = if crate::trial::FAR_OFFSET.on() { crate::view::falloff(ctx.view.settings.lod_distance) } else { 0.0 };
        sampled[4].light = grows.to_bits();
        sampled[5].light = kit.pool.size[0].ilog2();
        sampled[6].light = kit.pool.hides_from();
        let drift = if sun { state.clip.drift() } else { 0.0 };
        sampled[7].light = (sun && drift == 0.0).into();
        sampled[8].light = drift.to_bits();
        if sun && kit.pool.distant.is_some() && ctx.world.sun_ground.is_some() {
            sampled[9].light = (ctx.scene.shadow_table.size() / 4 - distant::WORDS) as u32;
        }
        state.geometry = geometry;

        let mut lights = 0;
        for (number, held, is_next) in self.locals.all() {
            let Held { first: from, count, .. } = *held;
            let id = ctx.scene.lamps.id(ctx.world, number).unwrap_or_default() as u32;
            for face in 0..count {
                let view = self.locals.view(held, face);
                let place = SUN_VIEWS + (from + face) as usize;
                let base = LOCAL_PAGES + (from + face) * LOCAL_STRIDE;
                page_views[place] = PageView {
                    view_proj: view.view_proj.to_cols_array_2d(),
                    origin: view.position.into(),
                    lod_scale: view.lod_scale / ctx.scene.coarser_shadows,
                    base,
                    side: view.side,
                    wrap: [0; 2],
                    kind: 1,
                    near: view.near,
                    range: view.range,
                    light: number as u32,
                };
                sampled[place] = GpuShadowView {
                    view_proj: view.view_proj.to_cols_array_2d(),
                    origin: (view.position - camera.position).into(),
                    texel_m: view.texel,
                    page_table_base: base,
                    pages_x: view.side,
                    kind: if count == 1 { 1 } else { 2 },
                    light: number as u32,
                };
                // It is the same whichever camera is recorded, and whichever views the lamp got. The face of a probe has no say in it.
                let far = |from: Vec3| from.distance(view.position);
                let eye = ctx.world.views.iter().map(|other| far(other.camera.position)).reduce(f32::min).unwrap_or_else(|| far(camera.position));
                let own = id.wrapping_mul(6).wrapping_add(face).wrapping_mul(0x9e37_79b1) >> 27;
                shadows.plant_keys[place] = plant_key(eye / view.range, own as u16, shadows.plant_keys[place], stand);
                // What moved in them is marked once.
                if first {
                    use_view(shadows, place);
                }
            }
            let light = &ctx.scene.lamps.now(ctx.world)[number];
            shadows.lights[lights] = MarkLight {
                position: (held.position() - camera.position).into(),
                range: light.range,
                first: SUN_VIEWS as u32 + from,
                count,
                // Below 0 for those that nobody sees yet.
                candela: Vec3::from(light.color).dot(Vec3::new(0.2126, 0.7152, 0.0722)).max(1e-6)
                    * if is_next { -1.0 } else { 1.0 },
                source_radius: if self.locals.moves(number) { -light.source_radius.max(1e-6) } else { light.source_radius },
            };
            lights += 1;
        }
        if !first {
            stale.iter_mut().enumerate().for_each(|(word, s)| *s &= if word == 0 { (1 << SUN_VIEWS) - 1 } else { 0 });
        }

        (shadows.frame, shadows.slots) = (self.clock, kit.pool.slot_count());
        [shadows.columns, shadows.rows] = kit.pool.size;
        (shadows.camera, shadows.view_count) = (ctx.view_index as u32, used as u32);
        let hold = HOLD[usize::from(ctx.view.previous == *camera)];
        (shadows.light_count, shadows.flags) = (lights as u32, u32::from(sun) * FLAG_SUN | hold << HOLD_SHIFT);
        #[cfg(not(target_arch = "wasm32"))]
        if first && self.page_trace.as_ref().is_some_and(trace::PageTrace::recording) {
            shadows.flags |= FLAG_TRACE;
        }
        shadows.flags |= u32::from(self.new_moves) * FLAG_NEW_MOVE | u32::from(movers) * FLAG_MOVERS;
        shadows.under = kit.pool.under_size;
        shadows.plants = kit.pool.plants;
        shadows.gust_cells = crate::wind::grain();
        shadows.flags |= u32::from(kit.pool.plants != 0) * FLAG_PLANTS | u32::from(kit.pool.hides) * FLAG_HIDES;
        shadows.flags |= u32::from(self.finer) * FLAG_FINER | u32::from(crate::trial::HIDDEN_CASTERS.on()) * FLAG_LEAVES_HIDDEN;
        shadows.flags |= u32::from(sun && ctx.view.settings.vegetation.is_some() && crate::trial::SUN_STRIPS.on()) * FLAG_STRIPS;
        shadows.instance_count = ctx.scene.instances_of(ctx.world);
        shadows.page_capacity = ctx.scene.capacity.virtual_pages;
        shadows.stamp = ctx.frame;
        shadows.group_count = shadows.instance_count.div_ceil(GROUP);
        // The first picture has all of its shadows, and so has one that is taken once, for a light probe, and the first with
        // a sun.
        let whole = forgotten || comes || ctx.view.cut || ctx.targets.capture || crate::trial::WHOLE_SHADOWS.on();
        let streamed = sun && ctx.view.settings.vegetation.is_some() && ctx.view.settings.foliage <= 1.5 && lights == 0;
        let settings = &ctx.view.settings;
        let [so_far, left] = state.opens;
        state.opens = match (whole, left) {
            (true, _) => [0, OPENS_IN],
            (_, 0) => [0; 2],
            _ if so_far >= OPENS_FOR => [0; 2],
            _ => [so_far + 1, if self.loading { OPENS_IN } else { left - 1 }],
        };
        shadows.finish_in = state.opens[1];
        (shadows.next_view, shadows.next_count) =
            self.locals.comes_first().map_or((0, 0), |held| (SUN_VIEWS as u32 + held.first, held.count));
        shadows.later = [0; VIEW_WORDS];
        for view in self.locals.later(self.clock).flat_map(|held| held.first..held.first + held.count) {
            shadows.later[view as usize / 32] |= 1 << (view % 32);
        }
        let part = |limit: u32| if limit == 0 { 0 } else { ((limit as f32 * crate::trial::SHADOW_WORK_PART.get()) as u32).max(1) };
        let preset = [settings.shadow_page_limit, part(settings.shadow_work_limit)];
        let caps = [crate::trial::SUN_PAGES.get() as u32, crate::trial::SUN_WORK.get() as u32];
        let (limits, fixed) = page_limits(preset, caps, streamed, whole);
        [shadows.page_limit, shadows.work_limit] = limits;
        shadows.levels[0].sway_capacity = SWAY_PAIRS;
        #[cfg(test)]
        {
            shadows.levels[0].sway_capacity = self.sway_pair_limit.min(SWAY_PAIRS);
        }
        shadows.fixed_budget = if fixed { 1 } else { u32::from(streamed) * 2 };
        if fixed { shadows.finish_in = 0; }
        let redraw_limit = crate::trial::SHADOW_REDRAW_PAGES.get() as u32;
        #[cfg(test)]
        let redraw_limit = redraw_limit.max(self.redraw_limit);
        if redraw_limit != 0 && !whole {
            shadows.page_limit = shadows.page_limit.min(redraw_limit);
            shadows.fixed_budget = 3;
            shadows.finish_in = 0;
        }
        #[cfg(test)]
        if self.no_spare_draws && streamed && had_plane {
            shadows.fixed_budget = 1;
            shadows.page_limit = 0;
            shadows.work_limit = u32::MAX;
            shadows.finish_in = 0;
        }
        // One pixel in 16, and in four frames each of those that are two apart.
        let turn = [[0, 0], [2, 2], [2, 0], [0, 2]][self.clock as usize % 4];
        (shadows.mark_step, shadows.mark_at) =
            if whole || self.thorough || state.clip.is_quick() || self.follows && self.begun.is_empty() { (2, [0; 2]) } else { (4, turn) };
        state.near = if shadows.mark_step == 4 { near_groups(camera, ctx.targets.size, &self.begun) } else { [[0; 2]; 2] };
        shadows.near_at = state.near[0];
        shadows.moving_coarser = crate::trial::MOVING_COARSER.get();
        bytemuck::cast_slice_mut::<_, u32>(&mut shadows.stale)[..stale.len()].copy_from_slice(&stale);
        state.frame = self.clock;
        ctx.give(&state.page_views, bytemuck::bytes_of(&**page_views));
        ctx.give(&state.sampled, bytemuck::bytes_of(&**sampled));
        ctx.give(&state.shadows, bytemuck::bytes_of(&**shadows));
        self.bind(ctx);
    }

    fn encode(&self, ctx: &mut FrameContext<'_>, sun: bool, first: bool) {
        let (Some(kit), Some(state)) = (&self.kit, self.cameras.get(ctx.view_index)) else { return };
        let Some((_, groups)) = &state.groups else { return };
        let Kit { pool, .. } = kit;
        let encoder = &mut ctx.encoder;
        let scene = &*ctx.scene;
        let shadows = &self.scratch.shadows;

        self.mark(encoder, 0);
        state.sampled.copy_to(encoder, &scene.shadow_views);
        if first {
            encoder.clear_buffer(&pool.state, S_BOXES * 4, Some(4));
            encoder.clear_buffer(&pool.state, S_JOINED * 4, Some(4));
            encoder.clear_buffer(&pool.state, S_LATE * 4, Some(VIEW_WORDS as u64 * 4));
        }
        encoder.clear_buffer(&pool.state, (S_BOXES + 1) * 4, Some((S_COARSER - S_BOXES - 1) * 4));
        encoder.copy_buffer_to_buffer(&pool.state, S_COARSER * 4, &scene.shadow_table, COARSER_AT * 4, 4);
        encoder.clear_buffer(&pool.state, S_SLOT_COUNT * 4, Some((S_CALM - S_SLOT_COUNT) * 4));
        let [counts, bits] = S_SWAY;
        for words in [S_UNDER, S_SHORT, S_INSIDE, S_WORK_SUMS, S_PLANT_KEYS, counts, bits] {
            encoder.clear_buffer(&pool.state, words.start * 4, Some((words.end - words.start) * 4));
        }
        encoder.clear_buffer(&pool.masks, 0, None);
        encoder.clear_buffer(&pool.counters, 0, None);

        // Which pages are wanted, where they go, and which of them are drawn.
        let mut run = Recorder { pass: encoder.compute("shadow pages"), kit, groups };
        let movers = self.may_have_movers();
        if movers {
            if first {
                if shadows.moved_count != 0 {
                    run.run(passes::FIND_CASTERS, dispatch_rows(shadows.moved_count));
                }
                let groups = self.groups;
                run.run(passes::GROUP_BOXES, [groups.min(ROW), groups.div_ceil(ROW)]);
            }
            run.size(0);
            run.indirect(passes::TOUCH, None, 0);
        }
        let [width, height] = ctx.targets.size;
        run.run(passes::MARK, [width, height].map(|side| side.div_ceil(8 * shadows.mark_step)));
        let [_, near] = state.near;
        if near[0] * near[1] != 0 {
            run.run(passes::MARK_NEAR, near);
        }
        if sun {
            run.run(passes::ABOVE, [1, 1]);
        }
        if shadows.light_count != 0 {
            run.run(passes::WHOLE, [shadows.light_count.div_ceil(64), 1]);
        }
        let slots = [pool.slot_count().div_ceil(64), 1];
        let words = [MASK_WORDS / 64, 1];
        run.run(passes::SLOT_STATES, slots);
        run.run(passes::ASK, words);
        run.run(passes::PLAN, [1, 1]);
        run.run(passes::LIST_PAGES, words);
        run.run(passes::LIST_SLOTS, slots);
        run.run(passes::ASSIGN, slots);
        if movers {
            run.run(passes::UNDER, [(pool.under_size[0] * pool.under_size[1]).div_ceil(64), 1]);
        }
        run.run(passes::RANK, slots);
        run.run(passes::COLLECT, slots);
        if self.locals.is_late() {
            run.run(passes::FOLLOW, [shadows.light_count.div_ceil(64), 1]);
        }
        if shadows.light_count != 0 {
            run.run(passes::ANSWERS, [LOCAL_VIEWS as u32 * 2, 1]);
        }
        run.size(1);

        self.mark(encoder, 1);
        ctx.part("shadow pages: which");
        let encoder = &mut ctx.encoder;
        let scene = &*ctx.scene;

        // The clusters in them. Pages of geometry that are missing go into the camera's list of requests.
        let mask = u64::from(DRAW_WORDS) * 4;
        encoder.copy_buffer_to_buffer(&pool.masks, M_DRAWN * 4, &pool.draw_mask, 0, mask);
        encoder.copy_buffer_to_buffer(&pool.state, S_DRAWN * 4, &scene.counters, u64::from(C_SHADOW_PAGES) * 4, 4);
        let requests = u64::from(C_REQUESTS) * 4;
        encoder.copy_buffer_to_buffer(&scene.counters, requests, &pool.counters, requests, 4);
        for args in &scene.node_args {
            encoder.copy_buffer_to_buffer(&scene.args_template, 0, args, 0, args.size());
        }
        let mut run = Recorder { pass: encoder.compute("clusters in shadow pages"), kit, groups };
        run.indirect(passes::GROUPS_SEEN, None, 5);
        run.size(6);
        run.indirect(passes::INSTANCES, Some(MAX_BVH_LEVELS), 1);
        // Each dispatch does two levels.
        for level in 0..ctx.bvh_levels.min(MAX_BVH_LEVELS).div_ceil(2) {
            let odd = level & 1 == 1;
            run.set(passes::NODES, if odd { PASSES.len() } else { passes::NODES }, Some(level));
            run.pass
                .dispatch_workgroups_indirect(&scene.node_args[usize::from(odd)], u64::from(C_NODES_P1 + level) * 16);
        }
        run.size(2);
        run.indirect(passes::CLUSTERS, Some(MAX_BVH_LEVELS), 2);
        run.size(3);
        run.indirect(passes::EXPAND, None, 3);
        // Finish the lists before releasing or replacing any wind field.
        // Triangle clipping depends on the extent of a page, not its slot.
        run.size(4);
        run.indirect(passes::TRIANGLES, None, 4);
        run.size(5);
        if pool.plants != 0 {
            if crate::trial::PLANT_ORDER.on() {
                run.run(passes::SWAY_RANK, slots);
                run.run(passes::SWAY_CUT, [1, 1]);
                run.run(passes::SWAY_WANT, slots);
            }
            run.run(passes::SWAY_FREE, [pool.plants.div_ceil(64), 1]);
            run.run(passes::SWAY_GIVE, slots);
            run.run(passes::FIELD_CLEAR, [pool.plants, 1]);
            run.size(7);
            run.indirect(passes::FIELD_TOPS, None, A_SWAYS);
            run.indirect(passes::FIELD_SUMS, None, A_SWAYS);
            run.run(passes::FIELD_SPREAD, [pool.plants, 1]);
        }
        // The shadow draw lists are separate from the main visibility list.
        // Capture their final overflow flags before next frame's recovery.
        encoder.copy_buffer_to_buffer(&pool.state, S_OVERFLOW * 4, &scene.counters, u64::from(C_SHADOW_OVERFLOW) * 4, 4);
        encoder.copy_buffer_to_buffer(&pool.counters, requests, &scene.counters, requests, 4);
        self.mark(encoder, 2);
        ctx.part("shadow pages: clusters");
        let encoder = &mut ctx.encoder;

        // Under the movers first, because the atlas takes pages from there.
        for under in [true, false].into_iter().skip(usize::from(!movers)) {
            let mut render = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some(if under { "under the movers" } else { "shadow pages" }),
                depth_stencil_attachment: Some(horizon_gpu::RenderPassDepthStencilAttachment {
                    view: if under { &pool.under } else { &pool.atlas },
                    depth_ops: Some(horizon_gpu::Operations { load: horizon_gpu::LoadOp::Load, store: horizon_gpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let mut draw = |stage: usize, list: usize, args: u64| {
                let Pipeline::Draw(pipeline) = &kit.stages[stage].pipeline else { return };
                render.set_pipeline(pipeline);
                for (number, group) in groups[stage].iter().enumerate() {
                    let offset = [list as u32 * kit.stride];
                    render.set_bind_group(number as u32, group, if number == 0 { &offset } else { &[] });
                }
                render.draw_indirect(&pool.args, args * 16);
            };
            let [clear, copy] = if under { [passes::CLEAR_UNDER, passes::FILL] } else { [passes::CLEAR, passes::OVER] };
            draw(clear, 0, A_CLEAR);
            if movers {
                draw(copy, 0, A_CLEAR);
            }
            if !under && pool.plants != 0 {
                draw(passes::CLEAR_PLANTS, 0, A_CLEAR);
            }
            let first = usize::from(under) * DRAW_COUNT;
            for list in 0..DRAW_COUNT {
                draw(passes::DRAWS + list, first + list, A_DRAWS + (first + list) as u64);
            }
            if !under {
                draw(passes::DRAWS, 2 * DRAW_COUNT, A_SHORT);
                draw(passes::DRAW_INSIDE, 2 * DRAW_COUNT + 1, A_INSIDE);
                draw(passes::DRAW_INSIDE, 2 * DRAW_COUNT + 2, A_SHORT_INSIDE);
            }
        }
        if pool.hides {
            let mut run = Recorder { pass: encoder.compute("what hides behind shadow pages"), kit, groups };
            run.indirect(passes::HIDE, None, A_HIDES);
        }
        if pool.plants != 0 {
            let mut run = Recorder { pass: encoder.compute("wind in shadow pages"), kit, groups };
            run.run(passes::SWAY_PUSH, [pool.plants, 1]);
        }
        self.mark(encoder, 3);
        ctx.part("shadow pages: drawing");
    }
}

const _: () = assert!(size_of::<PageView>() == 112 && size_of::<MarkLight>() == 32 && size_of::<SunLevel>() == 32);
const _: () = assert!(offset_of!(Shadows, levels) == 160 && size_of::<Shadows>() & 15 == 0);
