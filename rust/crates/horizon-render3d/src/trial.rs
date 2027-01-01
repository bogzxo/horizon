//! Things that can be done in more than one way, tried on one build. Compiling takes many minutes, so all the ways go into one
//! program and are chosen while it runs.
//!
//! A [`Switch`] has a name and a number. Rust reads the number with [`Switch::get`]. A shader has a line such as
//! `const TRIAL_LEAF_BITS = 0u;`, whose number is put in when the shader is compiled, so a way that isn't chosen costs nothing.
//!
//! `HORIZON_TRIAL` sets them at the start, as `tile_away=0,share=0`, or names a file with such lines, which is read again
//! whenever it is saved. `HORIZON_TRIAL_SHADERS` names the folder `src` of this crate, and its shaders then take the place of
//! those in the program as soon as they are saved. One with a mistake is named in the log, and the last good one stays.
//!
//! Once it is known which way is best, the switch goes and so do the other ways.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError, RwLock};

use horizon_core::{log_info, log_warning};

/// How often files are looked at, in frames.
const LOOKS: u32 = 15;

pub struct Switch {
    pub name: &'static str,
    /// For whoever sees it in a panel.
    pub says: &'static str,
    /// The least, the most and the step between two values.
    pub range: [f32; 3],
    /// What a program does that nobody tries anything with, and what its shaders say. On DX12 [`now_usual`](Self::now_usual) counts.
    pub usual: f32,
    /// The same on DX12, where some ways are faster that cost time on Vulkan.
    on_dx12: f32,
    /// The constant in the shaders, or nothing for one that only Rust reads.
    constant: &'static str,
    now: AtomicU32,
}

impl Switch {
    const fn new(name: &'static str, says: &'static str, range: [f32; 3], usual: f32, constant: &'static str) -> Self {
        Self { name, says, range, usual, on_dx12: usual, constant, now: AtomicU32::new(usual.to_bits()) }
    }

    const fn on_dx12(mut self, usual: f32) -> Self {
        self.on_dx12 = usual;
        self
    }

    /// What is usual with the card as it is used now.
    pub fn now_usual(&self) -> f32 {
        self.usual_on(ON_DX12.load(Relaxed))
    }

    fn usual_on(&self, dx12: bool) -> f32 {
        if dx12 { self.on_dx12 } else { self.usual }
    }

    pub fn get(&self) -> f32 {
        f32::from_bits(self.now.load(Relaxed))
    }

    pub fn on(&self) -> bool {
        self.get() != 0.0
    }

    pub fn set(&self, value: f32) {
        let value = value.clamp(self.range[0], self.range[1]);
        if self.now.swap(value.to_bits(), Relaxed) != value.to_bits() && !self.constant.is_empty() {
            SHADERS.fetch_add(1, Relaxed);
        }
    }
}

pub static SHARE: Switch = Switch::new(
    "share",
    "Light of the probes. 0 every pixel asks in every frame, 1 the pixels take turns",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static SHARE_PART: Switch =
    Switch::new("share_part", "With share, one of how many pixels asks in a frame", [2.0, 4.0, 2.0], 4.0, "TRIAL_SHARE_PART");
pub static SHARE_AGE: Switch =
    Switch::new("share_age", "With share, frames after which light is too old", [4.0, 15.0, 1.0], 8.0, "TRIAL_SHARE_AGE");
pub static SHARE_EDGES: Switch = Switch::new(
    "share_edges",
    "With share, 1 lets pixels beside the edge of something ask in every frame, 2 in every second one, 0 leaves dark dots there",
    [0.0, 2.0, 1.0],
    1.0,
    "TRIAL_SHARE_EDGES",
);
pub static KEEP_SCENE: Switch = Switch::new(
    "keep_scene",
    "From one scene to the next. 0 all geometry and all textures leave the card, 1 what both scenes use stays there",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static PLANT_SELF: Switch = Switch::new(
    "plant_self",
    "With plant_shadows, a plant throws no shadow on what is nearer to it than this part of the way the wind moves it. With 0 trees have dark patches of their own that come and go, and with much more than 1 shadows end before they reach the plant",
    [0.0, 2.0, 0.05],
    0.75,
    "TRIAL_PLANT_SELF",
);
pub static SWAY_EDGES: Switch = Switch::new(
    "sway_edges",
    "Keep the upright canopy shadow where wind carries a sun sample beyond the available plant pages",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SWAY_EDGES",
);
pub static PLANT_SHADOW_M: Switch = Switch::new(
    "plant_shadow_m", "Move sun shadows in levels with half-width up to this many metres. 0 keeps every level moving.",
    [0.0, 2048.0, 4.0], 0.0, "",
);
pub static PLANT_HISTORY: Switch = Switch::new(
    "plant_history", "Draw visible groves and distant crowns first and test the rest against current depth.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static NEAR_DETAIL: Switch = Switch::new(
    "near_detail", "Keep the preset's leaf detail close to the camera even when lists fill.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static BRICK_COVER: Switch = Switch::new(
    "brick_cover", "Use measured foliage coverage and stable sampling for cells smaller than a pixel.",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_BRICK_COVER",
);
pub static CROWN_GAPS: Switch = Switch::new(
    "crown_gaps", "Keep separate tree crowns in the distant surface when loading a world.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static FOREST_FLOOR: Switch = Switch::new(
    "forest_floor", "Grow understory and shade grass under trees. Level 2 adds low bushes to woody clumps.",
    [0.0, 2.0, 1.0], 0.0, "TRIAL_FOREST_FLOOR",
);
pub static CANOPY_LEAF: Switch = Switch::new(
    "canopy_leaf", "Average the exposed leaves of streamed canopy patches when loading a world.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static BRICK_DEPTH: Switch = Switch::new(
    "brick_depth", "Reject occupied brick halves against the first pass before rasterization.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static BRICK_FRONT: Switch = Switch::new(
    "brick_front", "Refresh depth after the second hardware pass before testing vegetation.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static BRICK_READS: Switch = Switch::new(
    "brick_reads", "Read the finished raster list and masks without interlocked operations.",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_BRICK_READS",
);
pub static BRICK_RETRY: Switch = Switch::new(
    "brick_retry", "Retest individual losing bricks once in four frames during slow camera movement.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static SCENE_CLOCK: Switch = Switch::new(
    "scene_clock", "Schedule fixed-step captures, jitter and noise by scene time after loading.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static BRICK_COUNTS: Switch = Switch::new(
    "brick_counts", "Report brick size and visible fraction every N frames. Waits for the GPU. Zero disables readback.",
    [0.0, 65535.0, 1.0], 0.0, "",
);
pub static TREE_PX: Switch = Switch::new(
    "tree_px", "Projected cell size for individual streamed plants in pixels. 0 uses the preset.",
    [0.0, 8.0, 0.05], 0.0, "",
);
pub static GROVE_PX: Switch = Switch::new(
    "grove_px", "Projected cell size for grouped streamed plants in pixels. 0 uses the preset.",
    [0.0, 8.0, 0.05], 0.0, "",
);
pub static TIGHT_SWAY: Switch = Switch::new(
    "tight_sway", "Bound moving clusters by the current gust and the range of their vertex weights.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static LEAF_ERROR: Switch = Switch::new(
    "leaf_error", "Override the preset masked leaf error beyond 15–30 metres. Zero uses the foliage preset.",
    [0.0, 3.0, 0.5], 0.0, "",
);
pub static LEAF_BOUNDS: Switch = Switch::new(
    "leaf_bounds", "Use the projected bound for this gust to route small masked trees to the software alpha test, in pixels.",
    [0.0, 48.0, 1.0], 0.0, "TRIAL_LEAF_BOUNDS",
);
pub static LEAF_REPLAY: Switch = Switch::new(
    "leaf_replay", "With pass timing enabled, replay the first hardware lists at half and full viewport size.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static GROVE_FIRST: Switch = Switch::new(
    "grove_first", "Draw winning grove clusters first and retest the rest against the current canopy.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static SPLAT_DRAW: Switch = Switch::new(
    "splat_draw", "Dispatch compact bricks separately and unroll footprints up to two pixels per side.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_SPLAT_DRAW",
);
pub static BRICK_MIP: Switch = Switch::new(
    "brick_mip", "Reject covered bricks with one conservative pyramid level before the exact pixel test.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_BRICK_MIP",
);
pub static BRICK_PACK: Switch = Switch::new(
    "brick_pack", "Compact the second software dispatch to clusters with surviving cells and triangles.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static GROVE_PERIOD: Switch = Switch::new(
    "grove_period", "Frames between tests of distant grove clusters after two losses. Use zero, two or four.",
    [0.0, 4.0, 2.0], 4.0, "",
);
pub static GROVE_COMPACT: Switch = Switch::new(
    "grove_compact", "Dispatch only surviving bricks. Refresh siblings in four frames.",
    [0.0, 4.0, 4.0], 0.0, "TRIAL_GROVE_COMPACT",
);
pub static FAR_CROWN: Switch = Switch::new(
    "far_crown", "Use a single filtered leaf material on distant crowns, retaining normals and shelter.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_FAR_CROWN",
);
pub static SUN_FLAT: Switch = Switch::new(
    "sun_flat", "Reuse a sun depth within a uniform shadow filter footprint.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_SUN_FLAT",
);
pub static GROVE_HALF: Switch = Switch::new(
    "grove_half", "In compact mode test unsheltered distant losses every other frame. Winners keep the full guard.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_GROVE_HALF",
);
pub static GROVE_SHELTER: Switch = Switch::new(
    "grove_shelter", "Require recent cover within twenty metres before deferring a distant grove cluster.",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_GROVE_SHELTER",
);
pub static GROVE_LATE: Switch = Switch::new(
    "grove_late", "Apply grove history to descendants of deferred parents against current depth.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_GROVE_LATE",
);
pub static GROVE_AUDIT: Switch = Switch::new(
    "grove_audit", "Record submitted brick boxes and deferral causes during a grove check for HORIZON_GROVE_FILE.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_GROVE_AUDIT",
);
pub static GROVE_CHECK: Switch = Switch::new(
    "grove_check", "Check skipped grove clusters against the same frame from this scene second. Zero disables GPU readback.",
    [0.0, 3600.0, 0.1], 0.0, "",
);
pub static BRICK_EARLY: Switch = Switch::new(
    "brick_early", "Check a whole grove brick against current depth before walking its cells.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static PARENT_SWAY: Switch = Switch::new(
    "parent_sway", "Use the current gust to bound moving plants and their branches.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static FOREST_CUT: Switch = Switch::new(
    "forest_cut", "Hold the outer forest at a quarter step from 0 through 6. -1 restores forest_far or automatic control.",
    [-1.0, 6.0, 1.0], -1.0, "",
);
pub static FOREST_FAR: Switch = Switch::new(
    "forest_far", "Fixed plant error factor beyond 80 m for measurements. 0 adapts to list pressure.",
    [0.0, 2.5, 0.25], 0.0, "",
);
pub static FOREST_PRESSURE: Switch = Switch::new(
    "forest_pressure", "Keep trees within 80 m at full detail while the outer factor stays at or below 2.5.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static NEAR_PRESSURE: Switch = Switch::new(
    "near_pressure", "Let nearby plants use coarser leaves before the cluster lists fill. 0 keeps the fixed detail floor.",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static PLANT_SHADOWS: Switch =
    Switch::new("plant_shadows", "Shadows of plants. 0 they stand still, 1 they move in the wind", [0.0, 1.0, 1.0], 1.0, "");
pub static TILE_AWAY: Switch = Switch::new(
    "tile_away",
    "A tile asks for the shadow of a light if one of its pixels is turned away from it by no more than this. 0.35 is what a pixel asks by itself, 0 only lights that one of them faces. Then the edges of things may have a dark line, a pixel wide, on the side of a lamp",
    [0.0, 0.35, 0.05],
    0.35,
    "TRIAL_TILE_AWAY",
);
pub static LEAF_BITS: Switch = Switch::new(
    "leaf_bits",
    "Leaves that turn away from the sun and shine because it comes through them. 1 asks for the shadow on their other side with 9 reads, as everything else does, 0 with 25",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_LEAF_BITS",
);
pub static LEAF_LAMPS: Switch = Switch::new(
    "leaf_lamps",
    "Leaves with a lamp behind them. 1 asks for the shadow on their other side with one read that the pixels around share, as everything else does, 0 with 25 for each lamp and pixel",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_LEAF_LAMPS",
);
pub static SUN_TILES: Switch = Switch::new(
    "sun_tiles",
    "Shadow of the sun. 1 lets the pixels of a tile look for its edge only where they disagree about it, 2 lets them say so after two reads in place of five, 0 lets each of them look",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_SUN_TILES",
);
pub static LAMP_ASKS: Switch = Switch::new(
    "lamp_asks",
    "Only to see what asking for the shadows of lamps costs, which are gone with 1 and 2. 1 doesn't ask, 2 works out the place in the map and doesn't read it",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_LAMP_ASKS",
);
pub static PLANT_ORDER: Switch = Switch::new(
    "plant_order",
    "Who gets the places for swaying plants when there are too few. 0 whoever comes first, 1 in a fixed order from large and near to small and far",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_PLANT_ORDER",
);
pub static BITS_APART: Switch = Switch::new(
    "bits_apart",
    "Shadows of the sun and of lamps. 0 one shader asks for both, 1 views with only one of them have a shader without the other, 2 they also have one each where a view has both. The first picture after a change comes late",
    [0.0, 2.0, 1.0],
    0.0,
    "",
)
.on_dx12(2.0);
pub static SHORT_ASK: Switch = Switch::new(
    "short_ask",
    "Shadows of lamps. 1 works out what both looks at the map of a lamp have in common once, and a pixel that leaves a lamp to others doesn't have it tested again whether that shines there. The same places are read, but for rounding",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SHORT_ASK",
);
pub static SORT_TILES: Switch = Switch::new(
    "sort_tiles",
    "Shadows of the sun and of lamps. 0 one shader for the whole picture, 1 the tiles of 8 x 8 pixels are sorted by what they ask for and each kind has its own shader, 2 the same, and pixels at an edge ask for lamps by themselves in place of sharing the reads out. Takes the place of bits_apart. The first picture after a change comes late",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_SORT_TILES",
);
pub static SHADOW_TURNS: Switch = Switch::new(
    "shadow_turns",
    "With sort_tiles, shadows of lamps. 0 all tiles of 8 x 8 pixels ask in each frame. 1 one tile of four asks for all its lamps, and the others go on with what the same place had before, if nothing in them moves and no lamp there has another shadow than before. Lamps with an edge of a shadow in the tile are asked for there too. 2 edges of shadows and leaves take turns too while the picture stands still",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_SHADOW_TURNS",
);
pub static LIGHT_TURNS: Switch = Switch::new(
    "light_turns",
    "With sort_tiles, light of the surfaces. 0 all of them are lit in each frame. 1 one of two tiles of 8 x 8 pixels goes on with the light of the frame before if it stands still, has one colour, one roughness and no edge of a shadow, and no lamp there has changed. 2 the same with any colours and edges while the picture stands still, which says nothing about a camera that moves",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_LIGHT_TURNS",
);
pub static FILTER_PLACES: Switch = Switch::new(
    "filter_places",
    "Shadows. Where pixels have the places of the filter from. 0 from a table in the shader, which each pixel copies on DX12 before it reads from it, 1 from a buffer",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_FILTER_PLACES",
)
.on_dx12(1.0);
pub static HIDDEN_SUN: Switch = Switch::new(
    "hidden_sun",
    "Shadow of the sun. 1 a tile of 8 x 8 pixels doesn't ask for the sun when all of it lies far behind something, as the pages of its shadow have it, 0 its pixels ask and find that out",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_HIDDEN_SUN",
);
pub static SHARED_MASKS: Switch = Switch::new(
    "shared_masks",
    "Which lamps reach a froxel. 1 shares the lamps out among all 32 invocations, 0 each has the 32 of its word",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SHARED_MASKS",
);
pub static BEHIND_WALLS: Switch = Switch::new(
    "behind_walls",
    "The sun's shadow. 1 a place of the filter that lies behind a wall seen beside the pixel gives no light, 0 it does",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_BEHIND_WALLS",
);
pub static SUN_ONCE: Switch = Switch::new(
    "sun_once",
    "Shadow of the sun. 1 projects the places of a filter together, 0 one by one, as it was. Pixels at an edge may differ",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SUN_ONCE",
);
pub static SUN_DRIFT: Switch = Switch::new(
    "sun_drift",
    "Shadow of a sun that moves. 1 looks for what throws it where its shadow was when the map was drawn, so edges move in every frame. 0 they stand still until the map is drawn again",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SUN_DRIFT",
);
pub static FOREST_SUN: Switch = Switch::new(
    "forest_sun",
    "Streamed daylight up to quality. Use one set of sun bits for reflection and leaf transmission",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_FOREST_SUN",
);
pub static FOREST_TILES: Switch = Switch::new(
    "forest_tiles",
    "Streamed daylight up to quality. Skip the filter in unanimous tiles with a full search at 1 or one search tap and the centre at 2",
    [0.0, 2.0, 1.0],
    2.0,
    "TRIAL_FOREST_TILES",
);
pub static FOREST_BITS: Switch = Switch::new(
    "forest_bits",
    "Streamed daylight without lamps up to quality. Count the sun samples directly without preparing lamp masks",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_FOREST_BITS",
);
pub static SUN_STRIPS: Switch = Switch::new(
    "sun_strips",
    "Cull sun casters against the rows and columns drawn this frame. 0 scans the old per-level masks",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static SUN_PAIR_BUDGET: Switch = Switch::new(
    "sun_pair_budget",
    "Schedule streamed pages by predicted draw and wind pairs. An explicit sun_work limit takes precedence.",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SUN_PAIR_BUDGET",
);
pub static UPRIGHT_PLANTS: Switch = Switch::new(
    "upright_plants",
    "Shadow pages whose plants found no place of their own. 1 they stand among what is still and are kept under the movers with it, 0 all that is still in such a page is drawn again whenever something moves there",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_UPRIGHT_PLANTS",
);
pub static CASTER_SHADOW_REST: Switch = Switch::new(
    "caster_shadow_rest",
    "The part of a texel of a shadow page that a thing or a figure may move before the page is drawn again. 0 draws it again with every change",
    [0.0, 1.0, 0.05],
    0.25,
    "TRIAL_CASTER_REST",
);
pub static CASTER_PARTS: Switch = Switch::new(
    "caster_parts",
    "Which shadow pages a thing that moves is drawn into again. 1 those near one of up to eight boxes around its parts, 0 those near the box around all of it",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_CASTER_PARTS",
);
pub static UNDER_WAITS: Switch = Switch::new(
    "under_waits",
    "What is still in a shadow page that waits for its turn to be drawn again with what moves. 1 it is kept while the page waits, 0 it is given up after a few frames",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_UNDER_WAITS",
);
pub static LONG_WAITS: Switch = Switch::new(
    "long_waits",
    "Which of the shadow pages that wait gets its turn. 1 those that have waited for more than 24, 48 or 96 frames come before the others, 0 all that have come to the front are equal",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_LONG_WAITS",
);
pub static UNDER_PLACES: Switch = Switch::new(
    "under_places",
    "How many shadow pages at most keep what is still in them while something moves there, and never more than half of the atlas. The others draw all of it again each time. 64 KB of memory for each",
    [512.0, 2048.0, 512.0],
    2048.0,
    "",
);
pub static SHADOW_WORK_PART: Switch = Switch::new(
    "shadow_work_part",
    "Only to compare with. The part of the work for shadow pages in a frame that the quality allows",
    [0.05, 1.0, 0.05],
    1.0,
    "",
);
pub static DEBRIS_SHADOW_PIXELS: Switch = Switch::new(
    "debris_shadow_pixels",
    "Minimum projected debris caster diameter in pixels. Zero leaves all debris shadows enabled",
    [0.0, 32.0, 0.5], 0.0, "",
);
pub static SHADOW_REDRAW_PAGES: Switch = Switch::new(
    "shadow_redraw_pages",
    "Maximum shadow pages redrawn per frame after the camera is ready. Zero uses the preset limit",
    [0.0, 1024.0, 1.0], 0.0, "",
);
pub static DAY_DRAW: Switch = Switch::new(
    "day_draw",
    "Light streamed views without local lights or probe maps in one draw. 1 uses the general shader, 2 specializes for sky and sun.",
    [0.0, 2.0, 1.0], 0.0, "",
);
pub static SHADE_FLOOR: Switch = Switch::new(
    "shade_floor",
    "Diagnostic. 1 grey materials, 2 surface counts, 3 grey bricks, 4 grey other models, 5 omit rock relief, 6 omit banks, 7 grey ground.",
    [0.0, 7.0, 1.0], 0.0, "TRIAL_SHADE_FLOOR",
);
pub static LIGHT_FLOOR: Switch = Switch::new(
    "light_floor",
    "Diagnostic. Keep only direct diffuse sunlight and one centre shadow sample.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_LIGHT_FLOOR",
);
pub static SUN_CENSUS: Switch = Switch::new(
    "sun_census",
    "Diagnostic. Include per-pixel sun search votes in a surface snapshot without local lights.",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_SUN_CENSUS",
);
pub static MATTE_LIGHT: Switch = Switch::new(
    "matte_light",
    "Skip the reflection and gloss calculations on surfaces with no specular response.",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_MATTE_LIGHT",
);
pub static FAR_LAYERS: Switch = Switch::new(
    "far_layers",
    "Blend two coarse colour samples on distant streamed ground.",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_FAR_LAYERS",
);
pub static SUN_CROWNS: Switch = Switch::new(
    "sun_crowns",
    "Streamed sun casters. 0 follows texel size, 1 keeps fine detail near, 2 uses whole crowns, 3 allows four texels near, 4 keeps fine detail below eight metre pages, 5 doubles the error at each step from two to eight metres.",
    [0.0, 5.0, 1.0],
    2.0,
    "",
);
pub static SUN_PAGES: Switch = Switch::new(
    "sun_pages",
    "Steady shadow page limit in streamed views up to quality. 0 removes the page limit",
    [0.0, 256.0, 1.0],
    0.0,
    "",
);
pub static SUN_WORK: Switch = Switch::new(
    "sun_work",
    "Cluster and page pairs per streamed frame up to quality. 0 removes the work limit",
    [0.0, 12000.0, 100.0],
    0.0,
    "",
);
pub static WHOLE_SHADOWS: Switch = Switch::new(
    "whole_shadows",
    "Only to compare with. 1 draws all shadows in each frame without a limit, 0 as the quality says",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static UNIFORM_VIEWS: Switch = Switch::new(
    "uniform_views",
    "How shaders read the views that shadows are drawn from. 0 out of a storage buffer, 1 out of a uniform one, which cards may read faster, above all on DX12, 2 also the lamps where pixels ask for their shadows, 3 also the lamps where they light something, glass too",
    [0.0, 3.0, 1.0],
    3.0,
    "TRIAL_UNIFORM_VIEWS",
);
pub static QUICK_LAMPS: Switch = Switch::new(
    "quick_lamps",
    "Light of lamps on surfaces and glass. 1 works it out with fewer divisions and roots, and asks first whether the lamp is in shadow, 0 as it was. The numbers differ by what rounding does",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_QUICK_LAMPS",
);
pub static DISCARD_OTHERS: Switch = Switch::new(
    "discard_others",
    "Light of the sun and of lamps. Two shaders cover the picture, each for its own surfaces. 1 discards the pixels of the other one, 0 blends nothing into them",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_DISCARD_OTHERS",
);
pub static ONE_PANE: Switch = Switch::new(
    "one_pane",
    "Glass. 1 keeps one layer at a time and works out those before the last a second time, 0 keeps all four, which takes slow memory in every pixel with glass",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_ONE_PANE",
);
/// The line of shadow.wgsl for each way, see [`UNIFORM_VIEWS`].
const VIEW_LINES: [&str; 2] = [
    "@group(3) @binding(0) var<storage, read> shadow_views: array<GpuShadowView>;",
    "@group(3) @binding(3) var<uniform> shadow_views: array<GpuShadowView, 267>;",
];
/// The same for the lamps in shadow_bits.wgsl, from 2 on, and in lighting.wgsl, from 3 on.
const LAMP_LINES: [&str; 2] = [
    "@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;",
    "@group(1) @binding(8) var<uniform> lights: array<GpuLight, 1024>;",
];
pub static PLAIN_TILES: Switch = Switch::new(
    "plain_tiles",
    "1 fills the surfaces of tiles without bricks, wind, bones, painted vertices and materials from three sides by a shorter shader",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_PLAIN_TILES",
);
pub static CLASSIFY_MOVES: Switch = Switch::new(
    "classify_moves",
    "Tiles by shader class, and motion. 1 one pass finds both, 0 one before the surfaces are filled and one after them",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static CHAINS_BY_TURNS: Switch = Switch::new(
    "chains_by_turns",
    "Before the reflections, 1 the levels of the nearest depths and the smaller pictures are made by turns, 0 one after the other",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static CULL_CORNERS: Switch = Switch::new(
    "cull_corners", "Share projection terms between the eight corners of a visibility box",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_CULL_CORNERS",
);
pub static HZB_FOOTPRINT: Switch = Switch::new(
    "hzb_footprint", "Check all four depth taps together except along odd image edges",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_HZB_FOOTPRINT",
);
pub static WINNER_QUADS: Switch = Switch::new(
    "winner_quads", "Record equal cluster and brick winners once along each edge of a pixel quad",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_WINNER_QUADS",
);
pub static GTAO_CENTRE: Switch = Switch::new(
    "gtao_centre", "Keep the occlusion texel at its own surface without reconstructing its plane",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_GTAO_CENTRE",
);
pub static TAA_CHANNELS: Switch = Switch::new(
    "taa_channels", "Share curved RGB and unpacked motion across the temporal filter neighbourhood",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_TAA_CHANNELS",
);
pub static FOG_COLUMNS: Switch = Switch::new(
    "fog_columns", "Share the farthest visible fog slice across four cells of a column",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_FOG_COLUMNS",
);
pub static GTAO_ONCE: Switch = Switch::new(
    "gtao_once",
    "Soft shading. 1 reads the normals of the half-size texels from one image that its first pass leaves, 0 finds them anew each time",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_GTAO_ONCE",
);
pub static GTAO_OPEN: Switch = Switch::new(
    "gtao_open",
    "Soft shading. 1 looks only half as far around where nothing closes off a whole tile of 16 x 16 pixels, 0 looks everywhere",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_GTAO_OPEN",
);
pub static ROUGH_HALF: Switch = Switch::new(
    "rough_half",
    "Reflections. 1 lets every other pixel of a surface that isn't smooth take what those beside it have found, 0 each pixel asks",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_ROUGH_HALF",
);
pub static SOFT_REFLECTIONS: Switch = Switch::new(
    "soft_reflections",
    "Reflections. 1 spreads the edge between what the rays found and where they found nothing over as many pixels as the surface is rough, 0 leaves it sharp. Not together with rough_half or reflect_turns",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SOFT_REFLECTIONS",
);
pub static SHOW_TURNS: Switch = Switch::new(
    "show_turns",
    "Only for looking. Draws a map over the picture of what goes on with older answers, in green over grey. 1 shadows of lamps, the greener the more of a tile's lamps can wait, 2 the light, 3 reflections. 0 draws none. It shows what shadow_turns, light_turns or reflect_turns do, so one of them has to be on",
    [0.0, 3.0, 1.0],
    0.0,
    "TRIAL_SHOW_TURNS",
);
pub static REFLECT_TURNS: Switch = Switch::new(
    "reflect_turns",
    "Reflections. 0 every pixel follows its ray in each frame, 2 and 4 one pixel of so many does. The others go on with what the same place mirrored before if it stands still, is dull and isn't beside an edge, for one frame at most while anything in the world moves. Takes the place of rough_half",
    [0.0, 4.0, 2.0],
    0.0,
    "TRIAL_REFLECT_TURNS",
);
pub static NEAR_MARKS: Switch = Switch::new(
    "near_marks",
    "In a frame in which a lamp moves, 0 all pixels say which pages of shadow they want, 1 only those the lamp can reach do",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static MOVING_COARSER: Switch =
    Switch::new("moving_coarser", "Levels that the shadow of a lamp is drawn coarser while it moves", [0.0, 2.0, 1.0], 0.0, "");
pub static HIDDEN_CASTERS: Switch = Switch::new(
    "hidden_casters",
    "Pages of shadow. 1 leaves out what lies behind something else as the light sees it, by the next coarser page, 0 draws all",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static FRAGMENT_MATERIAL: Switch = Switch::new(
    "fragment_material",
    "Standard material evaluation. 0 compact compute tiles, 1 full-screen fragment resolve with four attachments.",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static LIGHTING_RATE: Switch = Switch::new(
    "lighting_rate",
    "Diagnostic lighting footprint. 0 full, 1 wide, 2 tall, 3 quad. Coarse draws can cross silhouettes.",
    [0.0, 3.0, 1.0], 0.0, "",
);
pub static FEW_PASSES: Switch = Switch::new(
    "few_passes",
    "Passes of a frame. 0 one or more for each step, 1 steps that follow each other share one, which costs the processor less",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static CLOSE_APART: Switch = Switch::new(
    "close_apart",
    "Split recording after this many pass or copy requests. 0 keeps a single command stream through submission.",
    [0.0, 200.0, 10.0],
    0.0,
    "",
);
pub static HAND_EARLY: Switch = Switch::new(
    "hand_early",
    "With close_apart. 1 gives each part of a frame to the card as soon as it is closed, so that the card begins while others are still being closed, 0 gives it all of them together. The picture is the same",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static FRAMES_AHEAD: Switch = Switch::new(
    "frames_ahead",
    "Frames that wait for the display at most. 1 begins to record one when the last is shown, 2 while the card still draws it, for a frame more of delay",
    [1.0, 3.0, 1.0],
    1.0,
    "",
);
pub static WHOLE_WALK: Switch = Switch::new(
    "whole_walk",
    "1 looks at everything in the world in every frame, as it was before frames only looked at what has changed",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static POSES_AT_ONCE: Switch = Switch::new(
    "poses_at_once",
    "Many animated figures. 1 works out their poses on several threads, 0 one after the other",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static POSE_ROOMS: Switch = Switch::new(
    "pose_rooms",
    "Clusters of animated figures. 0 culls and refines all of them by the box of the whole figure, 1 culls each by a box that follows its bones, 2 also takes its level of detail from there",
    [0.0, 2.0, 1.0],
    2.0,
    "TRIAL_POSE_ROOMS",
);
pub static BODY_ZONES: Switch = Switch::new(
    "body_zones",
    "Bodies below clothes. 1 leaves out the zones that something worn covers, 0 draws all of them",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static PACKED_MESHES: Switch = Switch::new(
    "packed_meshes",
    "From the next cook on. 1 gives meshes about a fifth less data, for more work at each vertex. Each way has files of its own",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static MIXED_BRICKS: Switch = Switch::new(
    "mixed_bricks",
    "From the next cook on. 1 lets each cell of a far plant have its own material, 0 one material for 64 cells",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static BRICK_STEPS: Switch = Switch::new(
    "brick_steps",
    "From the next cook on. 1 adds sizes of bricks between those of a tree. HORIZON_BRICK_MODELS selects others for a model",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static BRICK_OFFSETS: Switch = Switch::new(
    "brick_offsets",
    "From the next cook on. 1 groups whole octants into fewer bricks for trees and the meshes in HORIZON_BRICK_MODELS",
    [0.0, 1.0, 1.0], 1.0, "",
);
pub static BRICK_FINE: Switch = Switch::new(
    "brick_fine",
    "From the next cook on. Add the finer cell size given in HORIZON_BRICK_MODELS",
    [0.0, 1.0, 1.0], 0.0, "",
);
pub static CUT_LEAVES: Switch = Switch::new(
    "cut_leaves",
    "From the next cook on. 1 cuts leaves on cards out along their outline, so that small ones need no pixel shader, 0 leaves the cards",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static BY_PLACE: Switch = Switch::new(
    "by_place",
    "From the next scene on. 1 puts many new things next to each other in the list of instances when they stand next to each other, so that the shadow pages can leave out groups of them, 0 keeps the order they were made in",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static SHORT_PAIRS: Switch = Switch::new(
    "short_pairs",
    "Shadow pages. 1 draws clusters of few triangles by themselves, with 96 corners each, 0 all with the 372 of the largest",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SHORT_PAIRS",
);
pub static INSIDE_PAIRS: Switch = Switch::new(
    "inside_pairs",
    "Shadow pages. 1 draws opaque clusters that lie wholly inside one page without a fragment shader, 0 all with the one that throws away what is outside",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_INSIDE_PAIRS",
);
pub static PAIR_ROOM: Switch = Switch::new(
    "pair_room",
    "Only for tests. So many pairs of an opaque cluster and a shadow page fit into their list, 0 as many as there is room for",
    [0.0, 524_288.0, 1.0],
    0.0,
    "TRIAL_PAIR_ROOM",
);
pub static LAST_BRICKS: Switch = Switch::new(
    "last_bricks",
    "From the next cook on. 1 lets the bricks of a far plant get coarser until one or two are left, 0 stops at the first level that fits a cluster",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static LAST_TRIANGLES: Switch = Switch::new(
    "last_triangles",
    "From the next cook on. 1 lets the last cluster of a small mesh get coarser until about a dozen triangles are left, 0 stops at the first level that fits a cluster",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static SMALL_PAGES: Switch = Switch::new(
    "small_pages",
    "From the next start on. 1 lets pages of geometry that are less than half full share a place in memory, 0 each has its own",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static MOST_PX: Switch = Switch::new(
    "most_px",
    "Pixels of error up to which the triangle budget may make shapes coarser. What is still too much is drawn over the budget",
    [1.0, 64.0, 0.5],
    4.0,
    "",
);
pub static BRICK_PX: Switch = Switch::new(
    "brick_px",
    "The same in a scene with plants or other shapes that are made of cubes further away, which are as large as the error",
    [1.0, 64.0, 0.5],
    2.0,
    "",
);
pub static CUBE_PX: Switch = Switch::new(
    "cube_px",
    "Pixels that the cubes of far plants may be large, however coarse the triangle budget makes everything else. The triangles in front of them go on for so much longer. 0 for cubes as large as the error, 1 for none that can be seen as one. Goes before cube_least",
    [0.0, 4.0, 0.25],
    0.0,
    "",
);
pub static CUBE_LEAST: Switch = Switch::new(
    "cube_least",
    "Pixels that the cubes of far plants may always be large, where the error allows less, as with cinematic. They get at most twice as large as the error, and begin where they do without it. Never larger than cube_px says. 0 for cubes as large as the error",
    [0.0, 2.0, 0.25],
    0.0,
    "",
);
pub static PLANT_REACH: Switch = Switch::new(
    "plant_reach",
    "What the reach of small painted plants is multiplied by. Behind them are the blades of their field, which cost less",
    [0.25, 2.0, 0.05],
    1.0,
    "",
);
pub static FADE: Switch = Switch::new(
    "fade",
    "Far plants go over from one level of detail to the next while its error grows by this part. 0 changes at once",
    [0.0, 0.5, 0.05],
    0.25,
    "",
);
pub static FADE_NEAR: Switch = Switch::new(
    "fade_near",
    "With fade, plants also go over from bricks to triangles bit by bit. 0 changes at once",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_FADE_NEAR",
);
pub static SOUND_WALLS: Switch =
    Switch::new("sound_walls", "Sounds in 3D. 1 muffles what is behind a wall, 0 hears through walls", [0.0, 1.0, 1.0], 1.0, "");
pub static SOUND_ROOMS: Switch =
    Switch::new("sound_rooms", "Sounds in 3D. 1 gives them the echo of the room around the listener", [0.0, 1.0, 1.0], 1.0, "");
pub static SOUND_RESERVE: Switch = Switch::new(
    "sound_reserve",
    "How many ms the output of the sound holds on Windows. 20 is the least it can. More helps when the computer is so busy that sound breaks off, and is heard as delay",
    [20.0, 40.0, 10.0],
    20.0,
    "",
);
pub static FOLLOW: Switch = Switch::new(
    "follow",
    "Light that never rests, as the sun of a day that passes. 1 draws the probes by the camera more often and lets it in evenly",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static LOOK_AHEAD: Switch = Switch::new(
    "look_ahead",
    "Frames that a moving camera is ahead of itself when it asks for finer meshes and textures. 0 asks only for what is missing now",
    [0.0, 120.0, 5.0],
    45.0,
    "",
);
pub static MAPS_ALONE: Switch = Switch::new(
    "maps_alone",
    "1 lets only one large array of textures at a time change its size, as each is there twice until it is copied. 0 lets all",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static EASE_MAPS: Switch = Switch::new(
    "ease_maps",
    "Frames in which a sharper texture takes the place of the one before. 0 changes at once",
    [0.0, 60.0, 2.0],
    20.0,
    "",
);

pub static OWN_PACE: Switch = Switch::new(
    "own_pace",
    "1 lets a game with vsync keep to the refresh rate by itself where no display holds it back, as behind other windows. 0 draws as fast as it can there",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);

pub static LEAVE_OUT: Switch = Switch::new(
    "leave_out",
    "Only to see what the parts of the light cost, the picture is wrong. The sum of 1 shadow of the sun, 2 shadows of lamps, 4 lamps, 8 probes, 16 GTAO, 32 all lamps but the first, 64 bits of the pixels around, 128 highlights, 256 light from around, 512 leaves and coats, 1024 everything",
    [0.0, 2047.0, 1.0],
    0.0,
    "",
);
pub static LIGHT_COUNTS: Switch = Switch::new(
    "light_counts",
    "1 counts for each pixel its lamps and the reads of their shadows. A frame then takes longer",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

pub static CONE_SHADOW: Switch = Switch::new(
    "cone_shadow",
    "Shadows of plates and cutlery under lamps for next to nothing: how much of a lamp is lost where GTAO says that its way is closed. 0 none, 1 all",
    [0.0, 1.0, 0.05],
    1.0,
    "TRIAL_CONE_SHADOW",
);
pub static FAR_OFFSET: Switch = Switch::new(
    "far_offset",
    "1 lets shadows know that what is farther away than the detail distance of the settings is drawn coarser. With 0 such ground can shade itself in spots",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static GRASS_SHADE: Switch = Switch::new(
    "grass_shade",
    "How much shade grass throws on the ground beside it and on what stands in it. 0 throws none",
    [0.0, 1.0, 0.1],
    0.0,
    "",
);
pub static FOG_BEHIND: Switch = Switch::new(
    "fog_behind",
    "1 works out no light for the fog behind walls and the ground, where nobody sees it. 0 does so everywhere",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static SMOKE_BEHIND: Switch = Switch::new(
    "smoke_behind",
    "1 draws particles behind glass before the glass, so that it dyes them. 0 draws all of them over it",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static GLASS_MOTION: Switch = Switch::new(
    "glass_motion",
    "1 lets the antialiasing follow glass that hides most of what is behind it. 0 follows what is behind",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_GLASS_MOTION",
);
pub static GLASS_SEEN: Switch = Switch::new(
    "glass_seen",
    "1 leaves the passes for glass out while no glass is in view. 0 runs them as soon as something in the world is of glass",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static LAMP_PLACES: Switch = Switch::new(
    "lamp_places",
    "1 lets the nearest lamps shine when there are more than 1,024, and each keeps its place while others come and go. 0 takes the first ones of the scene, in its order",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static KNOWN_LISTS: Switch = Switch::new(
    "known_lists",
    "1 takes the scene's word for it that no material is new since the last frame. 0 compares all of them in every frame",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static GRASS_ROOM: Switch = Switch::new(
    "grass_room",
    "1 gives each field of grass as much memory and looks at as many places for it as its size needs. 0 does for each what a large meadow needs",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static GRASS_RINGS: Switch = Switch::new(
    "grass_rings",
    "1 looks for blades of grass in three rings around the camera, so that near ones are drawn before far ones. 0 looks everywhere at once, and the card says which come first",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static GRASS_KEPT: Switch = Switch::new(
    "grass_kept",
    "1 works out each blade of grass once and keeps it for its corners. 0 does it again for each of its 3 to 11 corners",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static GROUND_ONCE: Switch = Switch::new(
    "ground_once",
    "1 draws the ground under grass once, on cards that can blend with two colours. 0 draws it once for its colour and once for the rest",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static GRASS_AMOUNT: Switch = Switch::new(
    "grass_amount",
    "How many blades of grass there are, as a share of what the quality wants. Painted plants stay as they are",
    [0.0, 4.0, 0.05],
    1.0,
    "",
);
pub static GRASS_NEAR: Switch = Switch::new(
    "grass_near",
    "How many times as many blades of grass there are within about 8 metres, up to all that a field asks for. 1 has as many there as the quality wants everywhere",
    [1.0, 3.0, 0.1],
    1.0,
    "",
);
pub static LOW_LEAVES: Switch = Switch::new(
    "low_leaves",
    "How many of the broad leaves close to the ground that a field of grass asks for are there. Blades stand in the places of the others",
    [0.0, 2.0, 0.25],
    1.0,
    "",
);
pub static FAR_GROUND: Switch = Switch::new(
    "far_ground",
    "1 gives the ground beyond the last blade the colour of the grass on it, so that far slopes look like those near by. 2 gives it tufts too, and hides the picture of ground whose colour the grass has",
    [0.0, 2.0, 0.25],
    1.0,
    "",
);
pub static WALK_FRAMES: Switch = Switch::new(
    "walk_frames",
    "Antialiasing while the camera walks. For how many pixels of way the history counts: 2 follows light the fastest, 8 flickers less. Best together with sharp_past",
    [1.0, 16.0, 1.0],
    2.0,
    "TRIAL_WALK_FRAMES",
);
pub static SHARP_PAST: Switch = Switch::new(
    "sharp_past",
    "How antialiasing reads its history while something moves. 0 a filter of 4 x 4 pixels, 1 one of 6 x 6, which keeps fine lines over more frames",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SHARP_PAST",
);
pub static LEFT_TILES: Switch = Switch::new(
    "left_tiles",
    "How antialiasing looks at the pixels around for something that has left. 0 reads them for each pixel that asks, 1 once for each tile, 2 only for tiles where a pixel asks. The picture is the same",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_LEFT_TILES",
);

pub static COUNTED: Switch = Switch::new(
    "counted",
    "From the next start on. 1 puts wgpu's counters into the loops of glass, shading, soft shading, reflections and shadow pages, as it was",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

/// A module of one of our own shaders whose loops are known to end, see `own_shader`. The counters cost 28 % of the raster in
/// a forest on DX12. What they cost in the passes that come here is still to be measured, with [`COUNTED`].
pub(crate) fn our_module(device: &horizon_gpu::Device, shader: horizon_gpu::ShaderModuleDescriptor<'_>) -> horizon_gpu::ShaderModule {
    match COUNTED.get() > 0.0 {
        true => device.create_shader_module(shader),
        false => horizon_graphics::own_shader(device, shader),
    }
}

pub static PARTICLE_SORT: Switch =
    Switch::new("particle_sort", "Particles in 3D. 1 draws the furthest first, 0 in the order in which they lie", [0.0, 1.0, 1.0], 1.0, "");
pub static PARTICLE_PAST: Switch = Switch::new(
    "particle_past",
    "Where particles cover a pixel, the share of the last pictures that stays in it. 1 as everywhere else, 0 only this one",
    [0.0, 1.0, 0.05],
    0.25,
    "TRIAL_PARTICLE_PAST",
);

pub static KEEP_UPLOADS: Switch = Switch::new(
    "keep_uploads",
    "On DirectX 12, so many MiB of main memory stay there for what goes to the card. 0 makes and destroys that memory whenever something loads",
    [0.0, 64.0, 16.0],
    0.0,
    "",
);
pub static CELL_PARTS: Switch = Switch::new(
    "cell_parts",
    "Prepare large groups of static meshes over several frames before replacing their distant surface",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static CELL_BUDGET: Switch = Switch::new(
    "cell_budget",
    "Limit the time and upload work of arriving cells in each frame. Ground under a player still comes first",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static COMPILE_BEHIND: Switch = Switch::new(
    "compile_behind",
    "On Windows, 1 lets threads that compile pipelines for a later scene come after ordinary threads, 2 all that compile",
    [0.0, 2.0, 1.0],
    1.0,
    "",
);
pub static DRAW_FIRST: Switch = Switch::new(
    "draw_first",
    "On Windows, 1 lets the thread that draws come a little before other ordinary threads, 2 a little more. Sound stays before it",
    [0.0, 2.0, 1.0],
    0.0,
    "",
);
pub static EVEN_PICTURE: Switch = Switch::new(
    "even_picture",
    "1 draws what lies between two steps of the physics for a clock that goes in whole refreshes of the display. The steps stay as they are",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

pub static WET_DARK: Switch = Switch::new(
    "wet_dark",
    "How much of the light a surface keeps in that is soaked with water. 0 rain makes nothing darker",
    [0.0, 0.9, 0.05],
    0.6,
    "TRIAL_WET_DARK",
);
pub static WET_ROUGH: Switch = Switch::new(
    "wet_rough",
    "What is left of the roughness of a surface under a film of water. Below 0.4 of roughness it mirrors the picture, which costs time",
    [0.1, 1.0, 0.05],
    0.4,
    "TRIAL_WET_ROUGH",
);
pub static WET_FILM: Switch = Switch::new(
    "wet_film",
    "The smoothest that a surface gets by a film of water, puddles left out",
    [0.03, 0.4, 0.01],
    0.08,
    "TRIAL_WET_FILM",
);
pub static WET_LEAF: Switch = Switch::new(
    "wet_leaf",
    "The smoothest that a leaf gets in the rain. Below 0.4 each one mirrors the picture, which may sparkle and costs time",
    [0.1, 0.9, 0.02],
    0.42,
    "TRIAL_WET_LEAF",
);
pub static WET_BLADE: Switch = Switch::new(
    "wet_blade",
    "How much water gets into a blade of grass, which makes it darker",
    [0.0, 1.0, 0.05],
    0.4,
    "TRIAL_WET_BLADE",
);
pub static BLADE_FILM: Switch = Switch::new(
    "blade_film",
    "The roughness of a wet blade of grass close by. A dry one has 0.6",
    [0.1, 0.6, 0.05],
    0.45,
    "TRIAL_BLADE_FILM",
);
pub static PUDDLE_COVER: Switch = Switch::new(
    "puddle_cover",
    "How far the water rises until puddles are full. With 0.44 they cover about a third of level ground, with 0 there are none but in hollows",
    [0.0, 0.9, 0.02],
    0.44,
    "TRIAL_PUDDLE_COVER",
);
pub static PUDDLE_SIZE: Switch = Switch::new(
    "puddle_size",
    "Metres from one puddle to the next, more or less",
    [0.5, 8.0, 0.1],
    1.9,
    "TRIAL_PUDDLE_SIZE",
);
pub static PUDDLE_SHORE: Switch = Switch::new(
    "puddle_shore",
    "How slowly a puddle gets deeper from its edge. More makes softer edges",
    [0.01, 0.4, 0.01],
    0.05,
    "TRIAL_PUDDLE_SHORE",
);
pub static PUDDLE_HOLLOW: Switch = Switch::new(
    "puddle_hollow",
    "How much hollows in the ground count for where puddles are. 0 they are anywhere on level ground",
    [0.0, 30.0, 1.0],
    5.0,
    "TRIAL_PUDDLE_HOLLOW",
);
pub static PUDDLE_DARK: Switch = Switch::new(
    "puddle_dark",
    "The part of the light that the water of a puddle keeps in, so how deep it looks",
    [0.0, 0.9, 0.05],
    0.25,
    "TRIAL_PUDDLE_DARK",
);
pub static PUDDLE_ROUGH: Switch = Switch::new(
    "puddle_rough",
    "How rough the water of a puddle is. Less mirrors more sharply",
    [0.02, 0.4, 0.01],
    0.04,
    "TRIAL_PUDDLE_ROUGH",
);
pub static RING_STEEP: Switch = Switch::new(
    "ring_steep",
    "How steep the rings are that drops of rain leave on puddles. 0 there are none",
    [0.0, 1.0, 0.05],
    0.35,
    "TRIAL_RING_STEEP",
);
pub static DROP_SIZE: Switch = Switch::new(
    "drop_size",
    "Metres between the drops on wet leaves and on wet paint, which also get larger with it",
    [0.004, 0.04, 0.001],
    0.011,
    "TRIAL_DROP_SIZE",
);
pub static DROP_MANY: Switch = Switch::new(
    "drop_many",
    "How many places on wet leaves and on wet paint have a drop. 0 none, from 1 on all of them",
    [0.0, 2.0, 0.1],
    1.2,
    "TRIAL_DROP_MANY",
);
pub static TRACKS: Switch = Switch::new(
    "tracks",
    "The ground remembers steps and blows, in grass and in snow, in 64 m around the camera. 0 forgets them",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

pub static HEAP_AHEAD: Switch = Switch::new(
    "heap_ahead",
    "1 has another thread make the larger memory for shapes before the one there is full. 0 makes it within the frame that needs it",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static PROBE_FRONT: Switch = Switch::new(
    "probe_front",
    "Light of the probes. 1 probes behind a surface don't count and don't choose whose light it gets, 0 they do. Then a corner of two walls may have a bright strip with torn edges",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_PROBE_FRONT",
);
pub static PROBE_OPEN: Switch = Switch::new(
    "probe_open",
    "Light of the probes. 1 the place before a surface that decides which probes count is looked for along its most open way, 0 along its normal. Then a thin bright line can run along the edge of two thin walls with the sun behind them. 1 takes that way from GTAO, and in views without it and for the probes themselves from the walls that the picture shows beside a surface. 2 takes it from those walls everywhere",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_PROBE_OPEN",
);
pub static TURN_READS: Switch = Switch::new(
    "turn_reads",
    "With share, how a pixel reads what lies beside it. 0 each depth and normal by itself, 1 four at once, 2 a whole group of pixels into shared memory first. The picture is the same",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_TURN_READS",
);
pub static PROBE_FIRST: Switch = Switch::new(
    "probe_first",
    "Light of the probes. Those beside something that came, moved or went are drawn before all others, with up to so many times as many faces a frame for a while. 0 they wait for their turn, and what stood at a wall leaves a patch there for many seconds",
    [0.0, 8.0, 1.0],
    3.0,
    "",
);
pub static NEAR_FIRST: Switch = Switch::new(
    "near_first",
    "Once all light probes have some light, those near the camera get the rest of theirs before all others, those in front of it first. 0 has them drawn by number",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

pub static GLOW_KEPT: Switch = Switch::new(
    "glow_kept",
    "Bloom. 1 what glows loses the light that lies around it, as in a lens, 0 it keeps it and the picture gets brighter",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);

/// How a storm looks, for whoever makes a film of it. None of them makes anything faster.
pub static RAIN_DROPS: Switch = Switch::new(
    "rain_drops",
    "How many drops the rain of the weather has, for 1 as usual",
    [0.25, 3.0, 0.05],
    1.0,
    "",
);
pub static RAIN_SIZE: Switch = Switch::new(
    "rain_size",
    "How thick these drops are, for 1 as usual",
    [0.25, 4.0, 0.05],
    1.0,
    "",
);
pub static RAIN_LONG: Switch = Switch::new(
    "rain_long",
    "How long the streak of each drop is, for 1 as usual",
    [0.0, 4.0, 0.05],
    1.0,
    "",
);
pub static RAIN_BRIGHT: Switch = Switch::new(
    "rain_bright",
    "How much one sees of a drop, for 1 as usual",
    [0.0, 2.5, 0.05],
    1.0,
    "",
);
pub static STORM_DARK: Switch = Switch::new(
    "storm_dark",
    "How much darker clouds make the picture, for 1 as usual. 0 leaves all of it to the exposure",
    [0.0, 3.0, 0.05],
    1.0,
    "",
);
pub static STORM_FOG: Switch = Switch::new(
    "storm_fog",
    "How thick the fog of rain, snow and wet ground is, for 1 as usual. Mist has its number in the weather",
    [0.0, 5.0, 0.05],
    1.0,
    "",
);

pub static AEROSOL: Switch = Switch::new(
    "aerosol",
    "Relative aerosol density for atmospheric scattering and extinction. 0 keeps molecular scattering and ozone",
    [0.0, 2.0, 0.05],
    1.0,
    "TRIAL_AEROSOL",
);
pub static CLOUD_BASE: Switch = Switch::new(
    "cloud_base",
    "Fair-weather cloud base in metres for both the sky and its shadows",
    [horizon_nature::CLOUD_HEIGHT, 3000.0, 50.0],
    horizon_nature::CLOUD_HEIGHT,
    "",
);
pub static CLOUD_EDGE: Switch = Switch::new(
    "cloud_edge",
    "Relative width of visible cloud edges in fair weather. Lower values sharpen the outline",
    [0.25, 1.0, 0.05],
    1.0,
    "TRIAL_CLOUD_EDGE",
);

pub static PLANT_SKY: Switch = Switch::new(
    "plant_sky",
    "Sky occlusion under streamed crowns. Enable before cooking the plants",
    [0.0, 1.0, 0.05],
    0.0,
    "TRIAL_PLANT_SKY",
);

pub static DISTANT_SUN: Switch = Switch::new(
    "distant_sun",
    "Extend sun shadows from streamed ground and crowns beyond the last pages. Set before streaming",
    [0.0, 1.0, 0.05],
    0.0,
    "TRIAL_DISTANT_SUN",
);

pub static SHARED_SUN: Switch = Switch::new(
    "shared_sun",
    "Lighting. 1 uses one sun and cloud calculation for either side of a leaf, 0 handles each side separately",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SHARED_SUN",
);
pub static CLOUD_TILES: Switch = Switch::new(
    "cloud_tiles",
    "Sun shadows. 1 shares the cloud sample between close neighbours and skips pages beyond the last clipmap",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_CLOUD_TILES",
);
pub static CANOPY_LIGHT: Switch = Switch::new(
    "canopy_light",
    "Light through and reflected by the leaves above streamed plants, 0 off, 1 on",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

pub static AIR_PASS: Switch = Switch::new(
    "air_pass",
    "Draw the common fog volume. 0 measures the same scene and weather with the volume bypassed",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);

pub static SHADE_ROLL: Switch = Switch::new(
    "shade_roll",
    "Compress sunlit highlights together when the daylight meter opens in deep shade",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SHADE_ROLL",
);

pub static AUTO_MIST: Switch = Switch::new(
    "auto_mist",
    "Form mist over water and in hollows according to the sun and weather",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_AUTO_MIST",
);

pub static LITTER_LIGHT: Switch = Switch::new(
    "litter_light",
    "Relief, light from canopy openings and ambient contact on wooded terrain",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_LITTER_LIGHT",
);

pub static VALLEY_HAZE: Switch = Switch::new(
    "valley_haze",
    "Streamed daylight. 0 compares the old planetary air without the valley fog, 1 follows the terrain",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);

pub static FAIR_CLOUDS: Switch = Switch::new(
    "fair_clouds",
    "Supply broken cloud and its moving shade in streamed scenes without authored weather. Set before scene load",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static CLOUD_LIGHT: Switch = Switch::new(
    "cloud_light",
    "Streamed daylight. 1 shades the sides of the clouds and deepens the blue overhead, 0 uses the plain sky",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);

pub static DAYLIGHT_METER: Switch = Switch::new(
    "daylight_meter",
    "Streamed daylight. 1 holds colour in bright clouds and foliage, 0 uses the general automatic exposure",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static SHADE_STOPS: Switch = Switch::new(
    "shade_stops",
    "How many stops darker to keep a shaded view at EV 8 in streamed daylight, fading to none at EV 12",
    [0.0, 2.0, 0.05],
    1.2,
    "TRIAL_SHADE_STOPS",
);
pub static SHELTERED_SKY: Switch = Switch::new(
    "sheltered_sky",
    "Use stand visibility for nearby sky light on ground, foliage and bark",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SHELTERED_SKY",
);
pub static CASTER_FADE: Switch = Switch::new(
    "caster_fade",
    "Hand shadow texels from outgoing vegetation to the next cell over the same six draws as the camera",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_CASTER_FADE",
);
pub static RIVER_CURRENT: Switch = Switch::new(
    "river_current",
    "Carry broad surface currents and wakes along the bed of rivers",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_RIVER_CURRENT",
);
pub static MEADOW_STRAW: Switch = Switch::new(
    "meadow_straw",
    "Warm dry patches of grass and open shrubs on streamed land",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_MEADOW_STRAW",
);
pub static WATER_EDGES: Switch = Switch::new(
    "water_edges",
    "Filter sun and reflection edges over the visible footprint of water",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_WATER_EDGES",
);
pub static WOOD_LIGHT: Switch = Switch::new(
    "wood_light",
    "Let lit leaves and the open sky illuminate the understory in streamed daylight",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_WOOD_LIGHT",
);
pub static DAY_CLOUDS: Switch = Switch::new(
    "day_clouds",
    "Light the upper cloud layer above a shared base in fair streamed daylight",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_DAY_CLOUDS",
);
pub static OPEN_WATER: Switch = Switch::new(
    "open_water",
    "Streamed water in air. 1 for the surface, 2 for body alone, 3 for reflection alone, 4 for the surface without air",
    [0.0, 4.0, 1.0],
    0.0,
    "TRIAL_OPEN_WATER",
);
pub static DAYLIGHT_LAND: Switch = Switch::new(
    "daylight_land",
    "Maximum extra stops for the ground beneath a broad bright sky in streamed daylight",
    [0.0, 1.0, 0.05],
    1.0,
    "TRIAL_DAYLIGHT_LAND",
);
pub static DAYLIGHT_STOPS: Switch = Switch::new(
    "daylight_stops",
    "Maximum stops from middle grey to the bright end of the daylight meter",
    [1.0, 3.0, 0.05],
    1.65,
    "TRIAL_DAYLIGHT_STOPS",
);

pub static PLANT_TILES: Switch = Switch::new(
    "plant_tiles",
    "1 shades bark and leaves in a single tile pass, 0 visits mixed tiles twice",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_PLANT_TILES",
);
pub static WIND_MOTION: Switch = Switch::new(
    "wind_motion",
    "1 shares the wind displacement of a brick across its corners and reprojects its visible depth",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_WIND_MOTION",
);
pub static SHORE_MIX: Switch = Switch::new(
    "shore_mix", "Vary the width of gravel and wet soil when the world loads",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_SHORE_MIX",
);
pub static ROCK_LEDGES: Switch = Switch::new(
    "rock_ledges",
    "Layer exposed cliffs with broad steps and fine seams when the world loads",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_ROCK_LEDGES",
);
pub static LITTER_MAPS: Switch = Switch::new(
    "litter_maps", "Mix the 2 x 2 variants in the maps of a terrain layer that has `variants: 4`",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_LITTER_MAPS",
);
pub static ROCK_DETAIL: Switch = Switch::new(
    "rock_detail", "Turn alternate patches of the steep rock scan and increase their scale",
    [0.0, 1.0, 1.0], 0.0, "TRIAL_ROCK_DETAIL",
);
pub static TURF_LAYER: Switch = Switch::new(
    "turf_layer", "Read a single projected grass layer directly where no other layer enters the blend",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_TURF_LAYER",
);
pub static LAYER_BOUNDS: Switch = Switch::new(
    "layer_bounds", "Skip terrain texture reads when even the highest possible texel cannot enter the blend",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_LAYER_BOUNDS",
);
pub static TUFT_WINDOWS: Switch = Switch::new(
    "tuft_windows", "Skip seeds and wave phases of tufts whose windows have zero weight",
    [0.0, 1.0, 1.0], 1.0, "TRIAL_TUFT_WINDOWS",
);
pub static MEADOW_COVER: Switch = Switch::new(
    "meadow_cover",
    "Keep grass cover when the filtered terrain map has traces of metal from compression. 0 requires exactly zero metal",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_MEADOW_COVER",
);
pub static LAYER_READS: Switch = Switch::new(
    "layer_reads",
    "1 drops negligible terrain layers and fades detail normals before their texture becomes unresolved",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_LAYER_READS",
);
pub static GRASS_PIXELS: Switch = Switch::new(
    "grass_pixels",
    "1 thins streamed roots as their blades fall below a pixel and widens the remaining strips",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_GRASS_PIXELS",
);
pub static CUTOUT_PX: Switch = Switch::new(
    "cutout_px",
    "Largest masked plant cluster in pixels for the software alpha test. 0 keeps these clusters on hardware",
    [0.0, 128.0, 1.0],
    48.0,
    "TRIAL_CUTOUT_PX",
);
pub static DISTANT_GRASS: Switch = Switch::new(
    "distant_grass",
    "Streamed meadows. 0 keeps blades and ground layers, 1 also draws distant tufts and shades the grass between them",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_DISTANT_GRASS",
);

pub static LEAF_LIGHT: Switch = Switch::new(
    "leaf_light",
    "Streamed leaves. 1 scatters sunlight through the blade, 0 transmits it equally in all directions",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_LEAF_LIGHT",
);
pub static SUN_SHAFTS: Switch = Switch::new(
    "sun_shafts",
    "Streamed mist. 1 resolves the sun through the crowns, 0 uses the broad scattering lobe alone",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SUN_SHAFTS",
);

pub static WATER_LAND: Switch = Switch::new(
    "water_land",
    "Streamed water. Reflect land beyond the screen and keep lake rays through river mouths",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_WATER_LAND",
);

pub static WATER_WIND: Switch = Switch::new(
    "water_wind",
    "Streamed water. Stir short waves with gusts and shelter them behind banks",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_WATER_WIND",
);

pub static WATER_DEPTH: Switch = Switch::new(
    "water_depth",
    "Streamed water. Let shallow banks show through to the waterline",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_WATER_DEPTH",
);

pub static SKY_FILL: Switch = Switch::new(
    "sky_fill",
    "Streamed daylight. Integrate the incident sky before the lens and include diffuse light under the stand",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SKY_FILL",
);

pub static CROWN_FILL: Switch = Switch::new(
    "crown_fill",
    "Return diffuse skylight through nearby crowns and soften the colour transmitted by their leaves",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_CROWN_FILL",
);

pub static BRANCH_LIGHT: Switch = Switch::new(
    "branch_light",
    "Shade bark inside distant crowns and transmit sunlight through their upper leaves",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_BRANCH_LIGHT",
);

pub static CROWN_RELIEF: Switch = Switch::new(
    "crown_relief",
    "Shade the hollows and lower branches of distant tree crowns",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_CROWN_RELIEF",
);

pub static HAIR: Switch = Switch::new(
    "hair",
    "Strands of hair on figures that have some. 0 shows their hair cards",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static HAIR_AMOUNT: Switch = Switch::new(
    "hair_amount",
    "Strands of hair for each pixel of height, as a share of the usual 33. Fewer are thicker",
    [0.1, 2.0, 0.05],
    1.0,
    "",
);
pub static HAIR_WIDTH: Switch = Switch::new(
    "hair_width",
    "How thick strands of hair are, as a share of what the figure says",
    [0.25, 4.0, 0.05],
    1.0,
    "",
);
pub static CROWN_NORMALS: Switch = Switch::new(
    "crown_normals",
    "Streamed trees. Shade leaves as part of their own crown, including trees in grouped meshes",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_CROWN_NORMALS",
);

pub static KERNELS: Switch = Switch::new(
    "kernels",
    "Relief, detail maps, weaves and layers of materials. 0 draws the material alone",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static RELIEF_STEPS: Switch = Switch::new(
    "relief_steps",
    "Samples of a height map along the view ray at a grazing angle. Seen straight on, half as many",
    [4.0, 64.0, 4.0],
    16.0,
    "TRIAL_RELIEF_STEPS",
);
pub static RESPONSES: Switch = Switch::new(
    "responses",
    "Light fabric, skin and brushed metal with their own response. 0 lights them as a standard surface",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static MICRO_SHADOW: Switch = Switch::new(
    "micro_shadow",
    "Strength of the shadows of the sun and of lamps in small gaps, from the occlusion map",
    [0.0, 1.0, 0.05],
    0.0,
    "TRIAL_MICRO_SHADOW",
);
pub static SMOOTH_GLOSS: Switch = Switch::new(
    "smooth_gloss",
    "Specular antialiasing from the normals of neighboring pixels",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SMOOTH_GLOSS",
);
pub static ROUGH_DIFFUSE: Switch = Switch::new(
    "rough_diffuse",
    "Energy-preserving Oren-Nayar diffuse (EON) in place of Lambert for direct light",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_ROUGH_DIFFUSE",
);

/// In the order a panel shows them.
pub static ALL: &[&Switch] = &[
    &KERNELS, &RELIEF_STEPS, &RESPONSES, &MICRO_SHADOW, &SMOOTH_GLOSS, &ROUGH_DIFFUSE,
    &NEAR_DETAIL, &BRICK_COVER, &CROWN_GAPS, &FOREST_FLOOR, &CANOPY_LEAF,
    &PLANT_HISTORY, &BRICK_DEPTH, &BRICK_READS, &BRICK_FRONT, &BRICK_RETRY, &SCENE_CLOCK, &BRICK_COUNTS,
    &TREE_PX, &GROVE_PX, &TIGHT_SWAY, &PARENT_SWAY, &LEAF_ERROR, &LEAF_BOUNDS, &LEAF_REPLAY, &GROVE_FIRST, &BRICK_EARLY, &SPLAT_DRAW, &BRICK_MIP, &BRICK_PACK, &GROVE_PERIOD, &GROVE_COMPACT, &GROVE_HALF,
    &FAR_CROWN, &SUN_FLAT, &GROVE_SHELTER, &GROVE_LATE, &GROVE_AUDIT, &GROVE_CHECK, &FOREST_CUT, &FOREST_FAR, &FOREST_PRESSURE, &NEAR_PRESSURE, &PLANT_SHADOW_M, &SWAY_EDGES,
    &GLOW_KEPT, &MOST_PX, &BRICK_PX, &CUBE_PX, &CUBE_LEAST, &PLANT_REACH, &SHARE, &SHARE_PART, &SHARE_AGE, &SHARE_EDGES, &PLANT_SHADOWS, &PLANT_SELF, &KEEP_SCENE, &TILE_AWAY, &LEAF_BITS, &LEAF_LAMPS, &SUN_TILES, &LAMP_ASKS, &BITS_APART, &SORT_TILES,
    &DAY_DRAW,
    &SHADE_FLOOR, &LIGHT_FLOOR, &SUN_CENSUS,
    &MATTE_LIGHT, &FAR_LAYERS,
    &FOREST_SUN, &FOREST_TILES, &FOREST_BITS, &SUN_STRIPS, &SUN_PAIR_BUDGET, &SUN_CROWNS, &SUN_PAGES, &SUN_WORK,
    &UPRIGHT_PLANTS, &CASTER_SHADOW_REST, &CASTER_PARTS, &UNDER_WAITS, &LONG_WAITS, &UNDER_PLACES, &SHADOW_WORK_PART, &PLANT_ORDER, &DEBRIS_SHADOW_PIXELS, &SHADOW_REDRAW_PAGES,
    &SHADOW_TURNS, &LIGHT_TURNS, &FILTER_PLACES, &HIDDEN_SUN, &SHARED_MASKS, &BEHIND_WALLS, &SUN_ONCE, &SUN_DRIFT, &WHOLE_SHADOWS, &UNIFORM_VIEWS, &QUICK_LAMPS, &DISCARD_OTHERS, &ONE_PANE, &PLAIN_TILES, &CLASSIFY_MOVES, &CHAINS_BY_TURNS,
    &CULL_CORNERS, &HZB_FOOTPRINT, &WINNER_QUADS, &GTAO_CENTRE, &TAA_CHANNELS, &FOG_COLUMNS,
    &GTAO_ONCE, &GTAO_OPEN, &ROUGH_HALF, &SOFT_REFLECTIONS, &REFLECT_TURNS, &SHOW_TURNS, &NEAR_MARKS, &MOVING_COARSER, &HIDDEN_CASTERS, &SHORT_PAIRS, &INSIDE_PAIRS, &PAIR_ROOM, &BY_PLACE, &FRAGMENT_MATERIAL, &LIGHTING_RATE, &FEW_PASSES, &CLOSE_APART, &FRAMES_AHEAD, &WHOLE_WALK, &POSES_AT_ONCE,
    &POSE_ROOMS, &BODY_ZONES, &PACKED_MESHES, &MIXED_BRICKS, &BRICK_STEPS, &BRICK_OFFSETS, &BRICK_FINE, &CUT_LEAVES, &LAST_BRICKS, &LAST_TRIANGLES, &SMALL_PAGES, &FADE, &FADE_NEAR, &FOLLOW, &SOUND_WALLS, &SOUND_ROOMS, &SOUND_RESERVE, &LOOK_AHEAD, &MAPS_ALONE, &EASE_MAPS, &OWN_PACE, &COUNTED, &CONE_SHADOW,
    &PLANT_TILES,
    &WIND_MOTION,
    &LAYER_READS, &MEADOW_COVER, &TURF_LAYER, &LAYER_BOUNDS, &TUFT_WINDOWS,
    &ROCK_LEDGES, &ROCK_DETAIL, &LITTER_MAPS, &SHORE_MIX,
    &GRASS_PIXELS,
    &HAIR, &HAIR_AMOUNT, &HAIR_WIDTH,
    &CUTOUT_PX,
    &FAR_OFFSET, &GRASS_SHADE, &FOG_BEHIND, &SMOKE_BEHIND, &GLASS_MOTION, &GLASS_SEEN, &LAMP_PLACES, &KNOWN_LISTS, &GRASS_ROOM, &GRASS_RINGS, &GRASS_KEPT, &GROUND_ONCE, &GRASS_AMOUNT, &GRASS_NEAR, &LOW_LEAVES, &FAR_GROUND,
    &WALK_FRAMES, &SHARP_PAST, &LEFT_TILES, &LEAVE_OUT, &LIGHT_COUNTS, &PARTICLE_SORT, &PARTICLE_PAST, &KEEP_UPLOADS, &CELL_PARTS, &CELL_BUDGET,
    &DRAW_FIRST, &COMPILE_BEHIND, &EVEN_PICTURE, &TRACKS, &WET_DARK, &WET_ROUGH, &WET_FILM, &WET_LEAF, &WET_BLADE, &BLADE_FILM, &PUDDLE_COVER, &PUDDLE_SIZE, &PUDDLE_SHORE,
    &PUDDLE_HOLLOW, &PUDDLE_DARK, &PUDDLE_ROUGH, &RING_STEEP, &DROP_SIZE, &DROP_MANY, &HEAP_AHEAD, &PROBE_FRONT, &NEAR_FIRST, &PROBE_OPEN,
    &TURN_READS, &PROBE_FIRST, &SHORT_ASK, &HAND_EARLY, &RAIN_DROPS, &RAIN_SIZE, &RAIN_LONG, &RAIN_BRIGHT, &STORM_DARK, &STORM_FOG, &AEROSOL, &CLOUD_BASE, &CLOUD_EDGE, &PLANT_SKY, &DISTANT_SUN, &SHARED_SUN, &CLOUD_TILES, &CANOPY_LIGHT, &AIR_PASS, &SHADE_ROLL, &AUTO_MIST, &LITTER_LIGHT, &VALLEY_HAZE, &FAIR_CLOUDS, &CLOUD_LIGHT, &DAYLIGHT_METER, &DAYLIGHT_STOPS, &DAYLIGHT_LAND, &SHADE_STOPS, &SHELTERED_SKY, &CASTER_FADE, &RIVER_CURRENT, &MEADOW_STRAW, &WATER_EDGES, &WOOD_LIGHT, &DAY_CLOUDS, &OPEN_WATER, &DISTANT_GRASS, &LEAF_LIGHT, &SUN_SHAFTS, &WATER_LAND, &WATER_WIND, &WATER_DEPTH, &SKY_FILL, &CROWN_FILL, &BRANCH_LIGHT, &CROWN_RELIEF, &CROWN_NORMALS,
];

/// Goes up with each change after which shaders have to be compiled again.
static SHADERS: AtomicU32 = AtomicU32::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
/// See [`begins_on`].
static ON_DX12: AtomicBool = AtomicBool::new(false);
/// Whether the scene has a landscape in cells.
static LANDSCAPE: AtomicBool = AtomicBool::new(false);
static FRAMES: AtomicU32 = AtomicU32::new(0);
/// Shaders from the disk, by the first line of the one in the program.
static TEXTS: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);
/// The text that was [set](set) last.
static GIVEN: Mutex<String> = Mutex::new(String::new());
static FILES: Mutex<Files> = Mutex::new(Files { settings: None, shaders: None, seen: String::new(), refused: None });

struct Files {
    settings: Option<PathBuf>,
    shaders: Option<PathBuf>,
    /// The settings as they were read last.
    seen: String,
    /// Shaders with a mistake, so that it's told once.
    refused: Option<HashMap<String, String>>,
}

/// Tells which backend draws, before the first shader is made and before [`look`] reads what is tried. A program has only one.
pub(crate) fn begins_on(backend: horizon_gpu::Backend) {
    if backend == horizon_gpu::Backend::Dx12 && !ON_DX12.swap(true, Relaxed) {
        let given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner);
        let now = numbers();
        ALL.iter().zip(moved_to_dx12(&now, &given)).for_each(|(switch, value)| switch.set(value));
    }
}

/// What the switches come to on DX12 if they are at `now` and `given` was set before. Meshes ask for the switches before there is a
/// renderer, so a number that somebody gave may be the usual one of the other backends, and it counts all the same.
fn moved_to_dx12(now: &[f32], given: &str) -> Vec<f32> {
    // It was fine when it was set.
    let wanted = wanted(given, true).unwrap_or_else(|_| now.to_vec());
    let moved = |((switch, now), wanted): ((&&Switch, &f32), f32)| if *now == switch.usual { wanted } else { *now };
    ALL.iter().zip(now).zip(wanted).map(moved).collect()
}

/// Where all switches stand now.
fn numbers() -> Vec<f32> {
    ALL.iter().map(|switch| switch.get()).collect()
}

/// Sets the switches in `text`, such as `tile_away=0, share=0`, and all others to what is usual. Lines are fine too, and
/// whatever follows a `#` is left out.
pub fn set(text: &str) -> Result<(), String> {
    let wanted = wanted(text, ON_DX12.load(Relaxed))?;
    ALL.iter().zip(wanted).for_each(|(switch, value)| switch.set(value));
    text.clone_into(&mut GIVEN.lock().unwrap_or_else(PoisonError::into_inner));
    Ok(())
}

/// A streamed player cooks its models before the first view can choose a
/// quality. All four presets share one cook and one daylight model. Keep the
/// ordinary defaults for programs without a streamed world. Explicit trials
/// are still applied afterwards for paired measurements.
fn streamed_default(switch: &Switch, usual: f32) -> f32 {
    let day = crate::Settings3D::STREAMED_DAY;
    match switch.name {
        "cull_corners" | "hzb_footprint" | "winner_quads" | "gtao_centre" | "taa_channels" | "fog_columns" | "fog_behind" | "crown_fill" | "crown_relief" | "branch_light" | "cloud_tiles" => 1.0,
        "day_clouds" | "open_water" | "forest_floor" | "litter_light" => 1.0,
        "caster_fade" | "wood_light" | "meadow_straw" | "canopy_light" => 1.0,
        "day_draw" => 2.0,
        "grove_compact" => 4.0,
        "grove_half" => 1.0,
        "aerosol" => day.aerosol,
        "cloud_edge" => day.cloud_edge,
        "plant_sky" => day.plant_sky,
        "sway_edges" => 1.0,
        "distant_sun" => day.distant_sun,
        _ => usual,
    }
}

/// Tells whether the scene that starts now has a landscape in cells. One that comes later has its own answer, so the switches
/// go back to what is usual without one. Those that were set to something else in between stay.
pub fn landscape(on: bool) {
    if LANDSCAPE.load(Relaxed) == on {
        return;
    }
    let given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner);
    let usual = || wanted(&given, ON_DX12.load(Relaxed)).unwrap_or_else(|_| numbers());
    let before = usual();
    LANDSCAPE.store(on, Relaxed);
    let now = numbers();
    ALL.iter().zip(followed(&now, &before, &usual())).for_each(|(switch, value)| switch.set(value));
}

/// The numbers in `now`, with those of `after` where nobody has changed what was in `before`.
fn followed(now: &[f32], before: &[f32], after: &[f32]) -> Vec<f32> {
    now.iter().zip(before).zip(after).map(|((now, before), after)| if now == before { *after } else { *now }).collect()
}

fn streaming() -> bool {
    LANDSCAPE.load(Relaxed) || std::env::var_os("HORIZON_STREAMING").is_some()
}

/// The number of each switch with `text`, which counts more than what is usual.
fn wanted(text: &str, dx12: bool) -> Result<Vec<f32>, String> {
    with_defaults(text, dx12, streaming())
}

fn with_defaults(text: &str, dx12: bool, streaming: bool) -> Result<Vec<f32>, String> {
    let mut wanted: Vec<f32> = ALL.iter().map(|switch| {
        let usual = switch.usual_on(dx12);
        if streaming { streamed_default(switch, usual) } else { usual }
    }).collect();
    let place = |name: &str| ALL.iter().position(|switch| switch.name == name);
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or(""));
    for one in lines.flat_map(|line| line.split(',')).map(str::trim).filter(|one| !one.is_empty()) {
        let (name, value) = one.split_once('=').ok_or_else(|| format!("`{one}` isn't a name and a number, as in `share=1`"))?;
        let at = place(name.trim()).ok_or_else(|| format!("no switch is called `{}`. There are {}", name.trim(), names()))?;
        let number = value.trim().parse().ok().filter(|number: &f32| number.is_finite());
        wanted[at] = number.ok_or_else(|| format!("`{}` isn't a number, in `{one}`", value.trim()))?;
    }
    Ok(wanted)
}

fn names() -> String {
    ALL.iter().map(|switch| switch.name).collect::<Vec<_>>().join(", ")
}

/// The switches that aren't at what is usual, as [`set`] takes them.
pub fn now() -> String {
    said(ALL.iter().copied())
}
fn said(switches: impl Iterator<Item = &'static Switch>) -> String {
    let other = switches.filter(|switch| switch.get() != switch.now_usual());
    other.map(|switch| format!("{}={}", switch.name, switch.get())).collect::<Vec<_>>().join(",")
}

/// The same, but only of those that change what light probes see. Their light is kept, and that of one setting is wrong for
/// another.
pub(crate) fn now_for_probes() -> String {
    said([&TILE_AWAY, &LEAF_BITS, &LEAF_LAMPS, &PROBE_FRONT, &PROBE_OPEN].into_iter())
}

/// Changes when shaders have to be compiled again.
pub(crate) fn shaders() -> u32 {
    SHADERS.load(Relaxed)
}

/// Whether this program knows all that `HORIZON_TRIAL` asks for. A renderer only warns of what it doesn't know and goes on, and then
/// whoever measures would compare the usual way with itself. So a tool that measures asks here first.
pub fn known() -> Result<(), String> {
    std::env::var("HORIZON_TRIAL").map_or(Ok(()), |given| is_known(&given))
}

/// Settings, or the name of a file with some.
fn is_known(given: &str) -> Result<(), String> {
    let text = if Path::new(given).is_file() { std::fs::read_to_string(given).map_err(|e| format!("{given}: {e}"))? } else { given.into() };
    wanted(&text, false).map(drop).map_err(|why| format!("HORIZON_TRIAL: {why}"))
}

/// Reads the settings if no renderer has done so yet. Meshes may be asked for before there is one.
pub fn begin() {
    if !STARTED.load(Relaxed) {
        look();
    }
}

/// Reads what is new in the files, at the start and then every few frames. Without the two variables it does nothing.
pub(crate) fn look() {
    let first = !STARTED.swap(true, Relaxed);
    if !first && FRAMES.fetch_add(1, Relaxed) % LOOKS != 0 {
        return;
    }
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if first {
        if streaming() {
            let _ = set("");
        }
        files.shaders = std::env::var_os("HORIZON_TRIAL_SHADERS").map(PathBuf::from);
        if let Ok(given) = std::env::var("HORIZON_TRIAL") {
            if Path::new(&given).is_file() {
                files.settings = Some(given.into());
            } else if let Err(why) = set(&given) {
                log_warning!("HORIZON_TRIAL: {why}. Nothing was changed.");
            }
        }
    }
    // A file that is being written can't be read for a moment, and the next look finds it.
    if let Some(text) = files.settings.as_ref().and_then(|file| std::fs::read_to_string(file).ok())
        && text != files.seen
    {
        match set(&text) {
            Ok(()) => log_info!("Trial: {}", now()),
            Err(why) => log_warning!("Trial: {why}. Nothing was changed."),
        }
        files.seen = text;
    }
    if let Some(folder) = files.shaders.clone() {
        let mut found = HashMap::new();
        read(&folder, &mut found);
        take(found, &mut files.refused);
    }
}

/// Tells whether any of `passes` is another shader than before.
pub(crate) fn print(passes: &[crate::pass::PassDesc]) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut print = DefaultHasher::new();
    passes.iter().for_each(|pass| pass.source().hash(&mut print));
    print.finish()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim_end()
}

fn read(folder: &Path, found: &mut HashMap<String, String>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            read(&path, found);
        } else if path.extension().is_some_and(|end| end == "wgsl")
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            found.insert(first_line(&text).to_string(), text);
        }
    }
}

/// Puts the shaders of the disk in the place of the program's own, if each pass can still be made of them.
fn take(found: HashMap<String, String>, refused: &mut Option<HashMap<String, String>>) {
    let before = TEXTS.read().unwrap_or_else(PoisonError::into_inner).clone();
    // An editor empties a file before it writes it.
    if before.as_ref() == Some(&found) || refused.as_ref() == Some(&found) || found.is_empty() {
        return;
    }
    let text = |texts: Option<&HashMap<String, String>>, pass: &crate::pass::PassDesc| {
        pass.shader.iter().map(|own| texts.and_then(|all| all.get(first_line(own))).map_or(*own, |text| text)).collect::<Vec<_>>().join("\n")
    };
    let mut changed = vec![];
    for pass in crate::frame::pass_table() {
        let new = text(Some(&found), pass);
        if new == text(before.as_ref(), pass) {
            continue;
        }
        if let Err(why) = check(&new) {
            log_warning!("Trial: {} stays as it was. {why}", pass.entry);
            *refused = Some(found);
            return;
        }
        changed.push(pass.entry);
    }
    *refused = None;
    *TEXTS.write().unwrap_or_else(PoisonError::into_inner) = Some(found);
    if !changed.is_empty() {
        log_info!("Trial: new shaders for {}", changed.join(", "));
        SHADERS.fetch_add(1, Relaxed);
    }
}

/// For a test that wants a shader with a fault. Its first line says which one it takes the place of, and the program's own text puts
/// that back.
#[cfg(test)]
pub(crate) fn try_shader(text: &str) {
    take(HashMap::from([(first_line(text).to_string(), text.to_string())]), &mut None);
}

#[cfg(not(target_arch = "wasm32"))]
fn check(source: &str) -> Result<(), String> {
    use horizon_gpu::naga::{front::wgsl, valid};
    let module = wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let mut validator = valid::Validator::new(valid::ValidationFlags::all(), valid::Capabilities::all());
    validator.validate(&module).map(drop).map_err(|e| e.emit_to_string(source))
}

/// A browser reads the shaders itself, and has no folder to take new ones from.
#[cfg(target_arch = "wasm32")]
fn check(_: &str) -> Result<(), String> {
    Ok(())
}

/// One module of a shader as it is to be compiled now: from the disk if it comes from there, with the numbers of the switches.
pub(crate) fn text(own: &str) -> Cow<'_, str> {
    let texts = TEXTS.read().unwrap_or_else(PoisonError::into_inner);
    let found = texts.as_ref().and_then(|texts| texts.get(first_line(own)));
    let mut text = found.map_or(Cow::Borrowed(own), |text| Cow::Owned(text.clone()));
    for switch in ALL.iter().filter(|switch| !switch.constant.is_empty() && switch.get() != switch.usual) {
        if let Some((from, to, number)) = number_of(&text, switch.constant) {
            let new = written(number, switch.get());
            text.to_mut().replace_range(from..to, &new);
        }
    }
    // The write and the reads are in separate dispatches. Keep the old
    // atomic declaration available for an otherwise identical comparison.
    if !BRICK_READS.on() && own.starts_with("// software.wgsl:") {
        let code = text.to_mut();
        *code = code.replace("var<storage, read> raster_list: array<u32>", "var<storage, read_write> raster_list: array<atomic<u32>>")
            .replace("return raster_list[index];", "return atomicLoad(&raster_list[index]);");
    }
    let ways = [(1.0, "", VIEW_LINES), (2.0, "// shadow_bits.wgsl", LAMP_LINES), (3.0, "// lighting.wgsl", LAMP_LINES)];
    for (least, shader, [stored, uniform]) in ways {
        // Other shaders have the same line for the lamps, and no place for the second one.
        let has = text.contains(stored) && (least < 2.0 || own.starts_with(shader));
        if has && UNIFORM_VIEWS.get() >= least {
            text = Cow::Owned(text.replacen(stored, uniform, 1));
        }
    }
    text
}

/// Where the number of a constant is in a text, and the number.
fn number_of<'a>(text: &'a str, constant: &str) -> Option<(usize, usize, &'a str)> {
    let head = format!("const {constant} = ");
    let from = text.find(&head)? + head.len();
    let to = from + text[from..].find(';')?;
    Some((from, to, &text[from..to]))
}

/// A number in the way that another one is written.
fn written(like: &str, value: f32) -> String {
    match like {
        _ if like.ends_with('u') => format!("{}u", value.max(0.0) as u32),
        _ if like.contains('.') => format!("{value:?}"),
        _ => format!("{}", value as i32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_census_pipeline_is_valid() {
        let mut source = crate::raster::vertex::PASSES[0].source();
        source.push_str(include_str!("renderer/hardware_counts.wgsl"));
        check(&source).unwrap();
    }

    #[test]
    fn a_landscape_has_the_light_under_trees_unless_a_trial_says_otherwise() {
        // The scene can change this while a renderer makes its pipelines.
        assert!(CANOPY_LIGHT.constant.is_empty());
        let index = ALL.iter().position(|s| s.name == CANOPY_LIGHT.name).unwrap();
        for dx12 in [false, true] {
            let value = |s, streaming| with_defaults(s, dx12, streaming).unwrap()[index];
            assert_eq!(value("", false), 0.0);
            assert_eq!(value("", true), 1.0);
            assert_eq!(value("canopy_light=0", true), 0.0);
            assert_eq!(value("canopy_light=1", false), 1.0);
        }
    }

    #[test]
    fn streamed_filter_controls_change_only_their_own_pass() {
        let usual = with_defaults("", false, true).unwrap();
        let ordinary = with_defaults("", false, false).unwrap();
        for switch in [&CULL_CORNERS, &HZB_FOOTPRINT, &WINNER_QUADS, &GTAO_CENTRE, &TAA_CHANNELS, &FOG_COLUMNS, &FOG_BEHIND, &SWAY_EDGES, &CROWN_FILL, &CROWN_RELIEF, &BRANCH_LIGHT, &CLOUD_TILES] {
            let index = ALL.iter().position(|s| s.name == switch.name).unwrap();
            assert_eq!((ordinary[index], usual[index]), (0.0, 1.0));
            let mut off = with_defaults(&format!("{}=0", switch.name), false, true).unwrap();
            assert_eq!(off[index], 0.0);
            off[index] = 1.0;
            assert_eq!(off, usual);
        }
    }

    #[test]
    fn cutouts_can_return_to_hardware_without_changing_the_other_bins() {
        let index = ALL.iter().position(|s| s.name == CUTOUT_PX.name).unwrap();
        let mut off = with_defaults("cutout_px=0", false, true).unwrap();
        assert_eq!(off[index], 0.0);
        off[index] = 48.0;
        assert_eq!(off, with_defaults("", false, true).unwrap());
    }

    #[test]
    fn shading_diagnostics_are_opt_in_and_can_be_combined() {
        for streaming in [false, true] {
            let usual = with_defaults("", false, streaming).unwrap();
            for (text, expected) in [
                ("shade_floor=1", [1.0, 0.0, 0.0]),
                ("shade_floor=2", [2.0, 0.0, 0.0]),
                ("shade_floor=3", [3.0, 0.0, 0.0]),
                ("shade_floor=4", [4.0, 0.0, 0.0]),
                ("shade_floor=5", [5.0, 0.0, 0.0]),
                ("shade_floor=6", [6.0, 0.0, 0.0]),
                ("shade_floor=7", [7.0, 0.0, 0.0]),
                ("light_floor=1", [0.0, 1.0, 0.0]),
                ("shade_floor=1,light_floor=1", [1.0, 1.0, 0.0]),
                ("sun_census=1", [0.0, 0.0, 1.0]),
            ] {
                let mut values = with_defaults(text, false, streaming).unwrap();
                for (switch, wanted) in [&SHADE_FLOOR, &LIGHT_FLOOR, &SUN_CENSUS].into_iter().zip(expected) {
                    let i = ALL.iter().position(|s| s.name == switch.name).unwrap();
                    assert_eq!(values[i], wanted);
                    values[i] = 0.0;
                }
                assert_eq!(values, usual);
            }
        }
    }

    #[test]
    fn compact_draw_and_depth_trials_are_independent() {
        for streaming in [false, true] {
            let usual = with_defaults("", false, streaming).unwrap();
            for (trial, draw, mip) in [("splat_draw=1", 1.0, 0.0), ("brick_mip=1", 0.0, 1.0),
                                        ("splat_draw=1,brick_mip=1", 1.0, 1.0)] {
                let mut actual = with_defaults(trial, false, streaming).unwrap();
                for (switch, expected) in [(&SPLAT_DRAW, draw), (&BRICK_MIP, mip)] {
                    let i = ALL.iter().position(|s| s.name == switch.name).unwrap();
                    assert_eq!(actual[i], expected);
                    actual[i] = 0.0;
                }
                assert_eq!(actual, usual);
            }
        }
    }

    #[test]
    fn a_landscape_has_its_own_defaults_until_the_next_scene() {
        let of = |streaming| with_defaults("river_current=0", false, streaming).unwrap();
        let (scene, landscape) = (of(false), of(true));
        let at = |switch: &Switch| ALL.iter().position(|other| other.name == switch.name).unwrap();
        for switch in [&CASTER_FADE, &WOOD_LIGHT, &MEADOW_STRAW] {
            assert_eq!((scene[at(switch)], landscape[at(switch)]), (0.0, 1.0), "{}", switch.name);
        }
        assert_eq!(landscape[at(&RIVER_CURRENT)], 0.0, "what somebody gave counts more");
        assert_eq!(landscape[at(&AUTO_MIST)], 0.0);

        let mut now = followed(&scene, &scene, &landscape);
        assert_eq!(now, landscape);
        now[at(&AUTO_MIST)] = 1.0;
        let back = followed(&now, &landscape, &scene);
        assert_eq!(back[at(&AUTO_MIST)], 1.0, "a change from the panel stays");
        assert_eq!(followed(&landscape, &landscape, &scene), scene);
    }

    #[test]
    fn streamed_groves_use_compact_lists_and_allow_full_shelter() {
        for dx12 in [false, true] {
            let index = |s: &Switch| ALL.iter().position(|other| other.name == s.name).unwrap();
            let pair = |trial, stream| {
                let v = with_defaults(trial, dx12, stream).unwrap();
                (v[index(&GROVE_COMPACT)], v[index(&GROVE_HALF)])
            };
            assert_eq!(pair("", false), (0.0, 0.0));
            assert_eq!(pair("", true), (4.0, 1.0));
            assert_eq!(pair("grove_half=0", true), (4.0, 0.0));
            assert_eq!(pair("grove_half=0,grove_compact=0", true), (0.0, 0.0));
        }
    }

    #[test]
    fn brick_and_light_trials_require_an_explicit_opt_in() {
        for dx12 in [false, true] {
            for stream in [false, true] {
                let mut expected = with_defaults("", dx12, stream).unwrap();
                for limit in [&FAR_CROWN, &SUN_FLAT] {
                    let i = ALL.iter().position(|s| s.name == limit.name).unwrap();
                    assert_eq!(expected[i], 0.0);
                    expected[i] = 1.0;
                    assert_eq!(with_defaults(&format!("{}=1", limit.name), dx12, stream).unwrap(), expected);
                    expected[i] = 0.0;
                }
            }
        }
    }

    #[test]
    fn daylight_draw_changes_only_its_own_switch() {
        for streaming in [false, true] {
            let usual = with_defaults("", false, streaming).unwrap();
            let index = ALL.iter().position(|s| s.name == DAY_DRAW.name).unwrap();
            assert_eq!(usual[index], if streaming { 2.0 } else { 0.0 });
            for mode in [0, 1, 2] {
                let mut changed = with_defaults(&format!("day_draw={mode}"), false, streaming).unwrap();
                assert_eq!(changed[index], mode as f32);
                changed[index] = usual[index];
                assert_eq!(changed, usual);
            }
        }
    }

    #[test]
    fn fixed_step_time_and_listed_model_choices_apply_before_the_first_view() {
        for switch in [&SCENE_CLOCK, &BRICK_STEPS, &BRICK_OFFSETS] {
            let index = ALL.iter().position(|s| s.name == switch.name).unwrap();
            for streaming in [false, true] {
                assert_eq!(with_defaults("", false, streaming).unwrap()[index], 1.0);
                assert_eq!(with_defaults(&format!("{}=0", switch.name), false, streaming).unwrap()[index], 0.0);
            }
        }
    }

    #[test]
    fn outdoor_changes_can_be_compared_separately() {
        for streaming in [false, true] {
            let usual = with_defaults("", false, streaming).unwrap();
            for switch in [
                &WOOD_LIGHT, &DAY_CLOUDS, &OPEN_WATER, &CASTER_FADE, &MEADOW_STRAW,
            ] {
                let index = ALL.iter().position(|s| s.name == switch.name).unwrap();
                let expected = if streaming { 1.0 } else { 0.0 };
                assert_eq!(usual[index], expected);
                let other = 1.0 - expected;
                let mut changed = with_defaults(&format!("{}={other}", switch.name), false, streaming).unwrap();
                assert_eq!(changed[index], other);
                changed[index] = expected;
                assert_eq!(changed, usual);
            }
        }
    }

    #[test]
    fn distant_shading_trials_are_independent() {
        for streaming in [false, true] {
            let usual = with_defaults("", false, streaming).unwrap();
            for switch in [&MATTE_LIGHT, &FAR_LAYERS] {
                let index = ALL.iter().position(|s| s.name == switch.name).unwrap();
                assert_eq!(usual[index], 1.0);
                let mut changed = with_defaults(&format!("{}=0", switch.name), false, streaming).unwrap();
                assert_eq!(changed[index], 0.0);
                changed[index] = 1.0;
                assert_eq!(changed, usual);
            }
        }
    }

    #[test]
    fn material_controls_can_be_measured_independently() {
        let usual = with_defaults("", false, true).unwrap();
        for switch in [&PLANT_TILES, &WIND_MOTION, &LAYER_READS, &MEADOW_COVER, &GRASS_PIXELS, &TURF_LAYER, &LAYER_BOUNDS, &TUFT_WINDOWS] {
            let index = ALL.iter().position(|s| s.name == switch.name).unwrap();
            let mut control = with_defaults(&format!("{}=0", switch.name), false, true).unwrap();
            assert_eq!(control[index], 0.0);
            control[index] = 1.0;
            assert_eq!(control, usual);
        }
    }

    #[test]
    fn distant_grass_keeps_the_same_blades_and_lighting() {
        let index = ALL.iter().position(|s| s.name == DISTANT_GRASS.name).unwrap();
        let mut after = with_defaults("distant_grass=0", false, true).unwrap();
        assert_eq!(after[index], 0.0);
        after[index] = 1.0;
        assert_eq!(after, with_defaults("", false, true).unwrap());
    }

    #[test]
    fn valley_haze_can_be_compared_without_changing_the_canopy_or_sky() {
        assert!(VALLEY_HAZE.constant.is_empty());
        let index = ALL.iter().position(|s| s.name == VALLEY_HAZE.name).unwrap();
        let mut after = with_defaults("valley_haze=0", false, true).unwrap();
        assert_eq!(after[index], 0.0);
        after[index] = 1.0;
        assert_eq!(after, with_defaults("", false, true).unwrap());
    }

    /// A switch that is left out of the list can't be set by anybody, and the compiler says nothing about it. That happens easily when
    /// two branches with new ones are merged.
    #[test]
    fn every_switch_is_in_the_list_once() {
        let source = include_str!("trial.rs");
        let list = source.split_once("\npub static ALL: ").unwrap().1.split_once("];").unwrap().0;
        let listed: Vec<&str> = list.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
        let made = source.lines().filter_map(|line| line.strip_prefix("pub static ")?.split_once(": Switch ="));
        let made: Vec<&str> = made.map(|(name, _)| name).collect();
        for name in &made {
            assert_eq!(listed.iter().filter(|other| *other == name).count(), 1, "{name} in ALL");
        }
        assert_eq!(made.len(), ALL.len());
    }

    /// A program that nobody tries anything with has to do what the switches call usual.
    #[test]
    fn shaders_hold_what_is_usual() {
        let table = crate::frame::pass_table();
        let shaders = || table.iter().flat_map(|pass| pass.shader);
        let mut wrong = std::collections::BTreeSet::new();
        for switch in ALL.iter().filter(|switch| !switch.constant.is_empty()) {
            let mut count = 0;
            for (.., number) in shaders().filter_map(|own| number_of(own, switch.constant)) {
                let usual = written(number, switch.usual);
                if number != usual {
                    wrong.insert(format!("{} is {number} in a shader and {usual} is usual", switch.constant));
                }
                count += 1;
            }
            if count == 0 {
                wrong.insert(format!("no shader has {}", switch.constant));
            }
        }
        // One that no switch names keeps its number whatever anybody tries.
        for line in shaders().flat_map(|own| own.lines()).filter_map(|line| line.strip_prefix("const TRIAL_")) {
            let name = line.split([' ', ':']).next().unwrap();
            if !ALL.iter().any(|switch| switch.constant.strip_prefix("TRIAL_") == Some(name)) {
                wrong.insert(format!("no switch has TRIAL_{name}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Each pass that asks for shadows can do so with both lines, and the uniform buffer has room for all views.
    #[test]
    fn views_can_be_read_in_both_ways() {
        let [stored, uniform] = VIEW_LINES;
        assert!(uniform.contains(&format!(", {}>", crate::shadow::VIEWS)));
        let passes: Vec<_> = crate::frame::pass_table().into_iter().filter(|pass| pass.shader.contains(&crate::shaders::SHADOW)).collect();
        assert!(passes.len() > 5);
        for pass in passes {
            let text = pass.shader.join("\n");
            assert!(text.contains(stored), "{}", pass.entry);
            let mut other = text.replacen(stored, uniform, 1);
            if ["cs_tile_bits", "vs_lighting", "cs_glass_over"].contains(&pass.entry) {
                let [stored, uniform] = LAMP_LINES;
                assert!(other.contains(stored) && uniform.contains(&format!(", {}>", crate::resources::MAX_LIGHTS)));
                other = other.replacen(stored, uniform, 1);
            }
            check(&other).unwrap_or_else(|why| panic!("{}: {why}", pass.entry));
            // Steps that only have the text in common with others, as those of the fog, read them in neither way.
            let has_place = pass.groups.get(3).is_none_or(|own| own.iter().any(|entry| entry.binding == 3));
            assert!(has_place, "{} has no place for them", pass.entry);
        }
    }

    /// A shader may compile with what is usual and not with another value of a switch. Whoever turned that switch would see nothing
    /// of the 3D scene any more. Every value of a switch with a few steps is tried and both ends of the others, each alone and then
    /// all that a shader has together.
    #[test]
    fn shaders_compile_with_every_value_of_a_switch() {
        let values = |switch: &Switch| -> Vec<f32> {
            let [least, most, step] = switch.range;
            let steps = ((most - least) / step).round() as u32;
            if steps > 4 { vec![least, most] } else { (0..=steps).map(|at| least + step * at as f32).collect() }
        };
        let mut shaders: Vec<String> = crate::frame::pass_table().iter().map(|pass| pass.source()).collect();
        shaders.sort_unstable();
        shaders.dedup();
        let mut tried = Vec::new();
        for own in &shaders {
            let in_it = |switch: &&Switch| !switch.constant.is_empty() && number_of(own, switch.constant).is_some();
            let switches: Vec<_> = ALL.iter().copied().filter(in_it).collect();
            let alone = switches.iter().flat_map(|switch| values(switch).into_iter().map(move |value| vec![(*switch, value)]));
            let together = (0..5).map(|at| {
                let value = |switch: &Switch| values(switch).get(at).or(values(switch).last()).copied().unwrap();
                switches.iter().map(|switch| (*switch, value(switch))).collect()
            });
            let given: Vec<Vec<(&Switch, f32)>> = alone.chain(together).collect();
            for given in given {
                let mut text = own.clone();
                for (switch, value) in &given {
                    let (from, to, number) = number_of(&text, switch.constant).unwrap();
                    let new = written(number, *value);
                    text.replace_range(from..to, &new);
                }
                // What is usual is checked with the layouts.
                if text != *own {
                    let given: Vec<_> = given.iter().map(|(switch, value)| format!("{}={value}", switch.name)).collect();
                    tried.push((text, given.join(", ")));
                }
            }
        }
        tried.sort_unstable();
        tried.dedup_by(|a, b| a.0 == b.0);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mine = std::iter::from_fn(|| tried.get(next.fetch_add(1, Relaxed)));
            mine.filter_map(|(text, given)| Some(format!("{given}: {}", check(text).err()?))).collect::<Vec<_>>()
        };
        let wrong: Vec<String> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
            threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
        });
        println!("{} shaders with other values", tried.len());
        assert!(tried.len() > 100 && wrong.is_empty(), "{} of them:\n{}", tried.len(), wrong.join("\n"));
    }

    /// A clamp lets one that is no number through, and a shader with it can't be compiled.
    #[test]
    fn what_is_no_number_is_refused() {
        for text in ["share=nan", "share=inf", "share=-inf", "share=", "share", "nothing=1"] {
            assert!(set(text).is_err(), "{text}");
        }
        assert_eq!(SHARE.get(), SHARE.usual);
    }

    /// Whoever measures a switch that this program doesn't have hears of it, by its name.
    #[test]
    fn a_tool_hears_of_a_switch_that_is_not_there() {
        assert_eq!([is_known(""), is_known("share=0, heap_ahead=1")], [Ok(()), Ok(())]);
        let file = std::env::temp_dir().join(format!("horizon_trial_{}.txt", std::process::id()));
        std::fs::write(&file, "share=0\nheap_abroad=1 # from another program\n").unwrap();
        for given in ["heap_abroad=1", file.to_str().unwrap()] {
            assert!(is_known(given).unwrap_err().contains("`heap_abroad`"), "{given}");
        }
        std::fs::remove_file(file).unwrap();
        assert_eq!(SHARE.get(), SHARE.usual, "asking changes nothing");
    }

    /// Only ways to read shadows are others on DX12, all other backends have what the shaders say, and whoever sets a switch gets
    /// it on both.
    #[test]
    fn each_backend_has_its_own_usual_ways() {
        const OTHERS: [(&str, f32); 2] = [("bits_apart", 2.0), ("filter_places", 1.0)];
        let [plain, dx12] = [false, true].map(|dx12| wanted("", dx12).unwrap());
        for ((switch, plain), dx12) in ALL.iter().zip(&plain).zip(&dx12) {
            let [least, most, step] = switch.range;
            let other = OTHERS.iter().find(|(name, _)| *name == switch.name);
            assert_eq!((*plain, *dx12), (switch.usual, other.map_or(switch.usual, |(_, value)| *value)), "{}", switch.name);
            assert!((least..=most).contains(dx12) && (other.is_none() || (dx12 - least) % step == 0.0), "{}", switch.name);
        }
        for (name, _) in OTHERS {
            let at = ALL.iter().position(|switch| switch.name == name).unwrap();
            assert_eq!(plain[at], 0.0, "{name}");
            for value in [0.0, 1.0] {
                let given = [false, true].map(|dx12| wanted(&format!("{name}={value}"), dx12).unwrap()[at]);
                assert_eq!(given, [value; 2], "{name}");
            }
        }
    }

    /// Programs that load a scene took `filter_places=0` on DX12 for a switch that nobody had touched, and set it to 1.
    #[test]
    fn what_is_given_before_the_backend_is_known_counts_on_it() {
        let at = |name: &str| ALL.iter().position(|switch| switch.name == name).unwrap();
        let begun = |given: &str| moved_to_dx12(&wanted(given, false).unwrap(), given);
        assert_eq!(begun(""), wanted("", true).unwrap());
        let some = begun("filter_places=0, uniform_views=1, share=0");
        assert_eq!(["filter_places", "uniform_views", "share", "bits_apart"].map(|name| some[at(name)]), [0.0, 1.0, 0.0, 2.0]);
        // One that a program sets by itself in between stays too.
        let mut now = wanted("", false).unwrap();
        now[at("bits_apart")] = 1.0;
        assert_eq!(moved_to_dx12(&now, "")[at("bits_apart")], 1.0);
    }

    #[test]
    fn numbers_are_written_like_the_ones_before() {
        assert_eq!((written("0u", 2.0), written("1.5", 3.0), written("4", 2.0)), ("2u".into(), "3.0".into(), "2".into()));
        assert_eq!(number_of("a\nconst TRIAL_X = 3u;\n", "TRIAL_X").map(|(.., number)| number), Some("3u"));
    }

    /// The disk's shaders are found by their first lines.
    #[test]
    fn no_two_shaders_begin_with_the_same_line() {
        let mut lines = HashMap::new();
        for own in crate::frame::pass_table().iter().flat_map(|pass| pass.shader).filter(|own| own.starts_with("//")) {
            let other = lines.insert(first_line(own), *own);
            assert!(other.is_none_or(|other| other == *own), "{}", first_line(own));
        }
    }
}
