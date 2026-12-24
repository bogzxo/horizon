//! Things that can be done in more than one way, tried on one build. Compiling takes many minutes, so all the ways go into one
//! program and are chosen while it runs.
//!
//! A [`Switch`] has a name and a number. Rust reads the number with [`Switch::get`]. A shader has a line such as
//! `const TRIAL_TILE_LAMPS = 0u;`, whose number is put in when the shader is compiled, so a way that isn't chosen costs nothing.
//!
//! `HORIZON_TRIAL` sets them at the start, as `tile_lamps=1,share=2`, or names a file with such lines, which is read again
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
    /// What a program does that nobody tries anything with.
    pub usual: f32,
    /// The constant in the shaders, or nothing for one that only Rust reads.
    constant: &'static str,
    now: AtomicU32,
}

impl Switch {
    const fn new(name: &'static str, says: &'static str, range: [f32; 3], usual: f32, constant: &'static str) -> Self {
        Self { name, says, range, usual, constant, now: AtomicU32::new(usual.to_bits()) }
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
    0.0,
    "",
);
pub static SHARE_PART: Switch =
    Switch::new("share_part", "With share, one of how many pixels asks in a frame", [2.0, 4.0, 2.0], 4.0, "TRIAL_SHARE_PART");
pub static SHARE_AGE: Switch =
    Switch::new("share_age", "With share, frames after which light is too old", [4.0, 15.0, 1.0], 8.0, "TRIAL_SHARE_AGE");
pub static SHARE_EDGES: Switch = Switch::new(
    "share_edges",
    "With share, 1 lets pixels beside the edge of something ask in every frame, 0 leaves dark dots there",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_SHARE_EDGES",
);
pub static FIRST_LIGHT: Switch = Switch::new(
    "first_light",
    "While a scene begins and the probes have no light, shadows are 0 black, 1 as bright as without probes",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static PLANT_SELF: Switch = Switch::new(
    "plant_self",
    "With plant_shadows, a plant throws no shadow on what is nearer to it than this part of the way the wind moves it. With 0 trees have dark patches of their own that come and go, and with much more than 1 shadows end before they reach the plant",
    [0.0, 2.0, 0.05],
    0.75,
    "TRIAL_PLANT_SELF",
);
pub static PLANT_SHADOWS: Switch =
    Switch::new("plant_shadows", "Shadows of plants. 0 they stand still, 1 they move in the wind", [0.0, 1.0, 1.0], 1.0, "");
pub static SOFT_LAMPS: Switch = Switch::new(
    "soft_lamps",
    "For how many of the lamps that light a pixel most the soft edge of a shadow is read three times. The others have one read",
    [0.0, 2.0, 1.0],
    0.0,
    "TRIAL_SOFT_LAMPS",
);
pub static LAMP_CONTACT: Switch = Switch::new(
    "lamp_contact",
    "With soft_lamps, small things close to a surface throw a shadow on it. 0 no, 1 yes",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_LAMP_CONTACT",
);
pub static ONE_READ: Switch = Switch::new(
    "one_read",
    "1 is one read of the shadows for each lamp and four for the sun, which is the fastest. soft_lamps, lamp_contact, soft_tiles, light_turns, tile_lamps and shared_lamps need 0, and a list with one of them gives 0 by itself",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_ONE_READ",
);
pub static SOFT_TILES: Switch = Switch::new(
    "soft_tiles",
    "Soft edges of lamps for less. 1 looks for highlights and small things only in the 8 x 8 pixels where there are some, in fewer steps far away",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SOFT_TILES",
);
pub static LIGHT_TURNS: Switch = Switch::new(
    "light_turns",
    "Light of the sun and the lamps with their shadows. 0 every pixel asks in every frame, else one of 2, 4 or 8, and all of them where something changes",
    [0.0, 8.0, 2.0],
    0.0,
    "TRIAL_LIGHT_TURNS",
);
pub static TILE_LAMPS: Switch = Switch::new(
    "tile_lamps",
    "Lamps that lighting goes over. 0 all that reach a froxel, 160 pixels wide, 1 those whose light can arrive in 8 x 8 pixels",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_TILE_LAMPS",
);
pub static TILE_LIST: Switch = Switch::new(
    "tile_list",
    "The lamps of 8 x 8 pixels, with one_read and without near_things. 0 every pixel goes over all that reach a froxel, 160 pixels wide, 1 the tile finds the few whose light can arrive in it. The picture is the same",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_TILE_LIST",
);
pub static TILE_READS: Switch = Switch::new(
    "tile_reads",
    "With tile_list, how many of the 64 pixels of a tile ask for the shadow of a lamp first. Only where they don't agree every pixel asks. 0 every pixel asks for every lamp",
    [0.0, 16.0, 8.0],
    0.0,
    "TRIAL_TILE_READS",
);
pub static TILE_CAREFUL: Switch = Switch::new(
    "tile_careful",
    "With tile_reads, every pixel asks also where one of the first found something close to the edge of the shadow. 0 only where they don't agree",
    [0.0, 1.0, 1.0],
    1.0,
    "TRIAL_TILE_CAREFUL",
);
pub static MORE_SLOTS: Switch = Switch::new(
    "more_slots",
    "With tile_list, how many lamps with shadows may reach the same place before the next one has to read its shadow while shading, with up to 25 reads. 0 is 28 of them, 1 is 58, and cones count with the room they shine into only",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_MORE_SLOTS",
);
pub static TILE_EDGES: Switch = Switch::new(
    "tile_edges",
    "With tile_list, 1 lets lighting look at the pixels around one only where the edge of a shadow is near. 0 always. The picture is the same",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_TILE_EDGES",
);
pub static WEAK_LAMPS: Switch = Switch::new(
    "weak_lamps",
    "With tile_reads, a lamp that gives less than this part of the brightest light of a pixel has the edge of its shadow in steps of 2 pixels, for a quarter of the reads. 0 none, 1 all",
    [0.0, 1.0, 0.01],
    0.0,
    "TRIAL_WEAK_LAMPS",
);
pub static SHARED_LAMPS: Switch = Switch::new(
    "shared_lamps",
    "1 lets two neighbouring pixels share the shadows of the lamps with less than a tenth of the light. 0 each asks for all",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_SHARED_LAMPS",
);
pub static LEAF_LIGHT: Switch = Switch::new(
    "leaf_light",
    "Shadow on the far side of a leaf that light comes through. 0 up to 25 reads, 1 up to 7",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_LEAF_LIGHT",
);
pub static LIGHT_KINDS: Switch = Switch::new(
    "light_kinds",
    "1 sorts the picture into tiles without lamps, without edges of shadows, without leaves and coats, and lights each kind by a shorter shader. Best with tile_lamps",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);
pub static PLAIN_TILES: Switch = Switch::new(
    "plain_tiles",
    "1 fills the surfaces of tiles without bricks, wind, bones, painted vertices and materials from three sides by a shorter shader",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_PLAIN_TILES",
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
pub static CUT_LEAVES: Switch = Switch::new(
    "cut_leaves",
    "From the next cook on. 1 cuts leaves on cards out along their outline, so that small ones need no pixel shader, 0 leaves the cards",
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
pub static FOLLOW: Switch = Switch::new(
    "follow",
    "Light that never rests, as the sun of a day that passes. 1 draws the probes by the camera more often and lets it in evenly",
    [0.0, 1.0, 1.0],
    1.0,
    "",
);
pub static WIND_STRENGTH: Switch =
    Switch::new("wind_strength", "The wind is this many times as strong as the scene says", [0.0, 3.0, 0.05], 1.0, "");
pub static WIND_TREMBLE: Switch =
    Switch::new("wind_tremble", "Stems, branches and leaves go to and fro this many times as fast", [0.0, 3.0, 0.05], 1.0, "");
pub static GUST_SPEED: Switch =
    Switch::new("gust_speed", "Gusts travel over the land this many times as fast", [0.0, 3.0, 0.05], 1.0, "");
pub static GUST_SIZE: Switch = Switch::new("gust_size", "Metres from a gust to the calm beside it", [4.0, 100.0, 1.0], 24.0, "");
pub static GUST_CONTRAST: Switch = Switch::new(
    "gust_contrast",
    "How much a gust differs from the calm between two of them. 0 is the same wind everywhere",
    [0.0, 1.0, 0.05],
    1.0,
    "",
);
pub static GUST_TURN: Switch =
    Switch::new("gust_turn", "Degrees by which the wind goes another way in some places, at most", [0.0, 45.0, 1.0], 28.0, "");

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

pub static NEAR_THINGS: Switch = Switch::new(
    "near_things",
    "Shadows of plates and cutlery under lamps, with one_read. 1 follows the light of the strongest lamp through the depth of the picture for up to 5 cm",
    [0.0, 1.0, 1.0],
    0.0,
    "TRIAL_NEAR_THINGS",
);
pub static CONE_SHADOW: Switch = Switch::new(
    "cone_shadow",
    "The same for next to nothing: how much of a lamp is lost where GTAO says that its way is closed. 0 none, 1 all",
    [0.0, 1.0, 0.05],
    0.0,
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

pub static COUNTED: Switch = Switch::new(
    "counted",
    "From the next start on. 1 puts wgpu's counters into the loops of glass, shading, soft shading, reflections and shadow pages, as it was",
    [0.0, 1.0, 1.0],
    0.0,
    "",
);

/// A module of one of our own shaders whose loops are known to end, see `own_shader`. The counters cost 28 % of the raster in
/// a forest on DX12. What they cost in the passes that come here is still to be measured, with [`COUNTED`].
pub(crate) fn our_module(device: &wgpu::Device, shader: wgpu::ShaderModuleDescriptor<'_>) -> wgpu::ShaderModule {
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

/// In the order a panel shows them.
pub static ALL: [&Switch; 67] = [&SHARE, &SHARE_PART, &SHARE_AGE, &SHARE_EDGES, &FIRST_LIGHT, &PLANT_SHADOWS, &PLANT_SELF, &SOFT_LAMPS, &LAMP_CONTACT, &ONE_READ, &SOFT_TILES, &LIGHT_TURNS, &TILE_LAMPS, &TILE_LIST, &TILE_READS, &TILE_CAREFUL, &MORE_SLOTS, &TILE_EDGES, &WEAK_LAMPS, &SHARED_LAMPS, &LEAF_LIGHT, &LIGHT_KINDS, &PLAIN_TILES, &GTAO_ONCE, &GTAO_OPEN, &ROUGH_HALF, &NEAR_MARKS, &MOVING_COARSER, &HIDDEN_CASTERS, &FRAMES_AHEAD, &WHOLE_WALK, &PACKED_MESHES, &MIXED_BRICKS, &CUT_LEAVES, &SMALL_PAGES, &FADE, &FADE_NEAR, &FOLLOW, &SOUND_WALLS, &SOUND_ROOMS, &WIND_STRENGTH,
    &WIND_TREMBLE, &GUST_SPEED, &GUST_SIZE, &GUST_CONTRAST, &GUST_TURN, &LOOK_AHEAD, &MAPS_ALONE, &EASE_MAPS, &OWN_PACE, &COUNTED, &NEAR_THINGS, &CONE_SHADOW, &FAR_OFFSET, &GRASS_SHADE, &SMOKE_BEHIND, &GLASS_MOTION, &GLASS_SEEN, &LAMP_PLACES, &KNOWN_LISTS, &GRASS_ROOM, &WALK_FRAMES, &SHARP_PAST, &LEAVE_OUT, &LIGHT_COUNTS, &PARTICLE_SORT, &PARTICLE_PAST];

/// Goes up with each change after which shaders have to be compiled again.
static SHADERS: AtomicU32 = AtomicU32::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);
static FRAMES: AtomicU32 = AtomicU32::new(0);
/// Shaders from the disk, by the first line of the one in the program.
static TEXTS: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);
static FILES: Mutex<Files> = Mutex::new(Files { settings: None, shaders: None, seen: String::new(), refused: None });

struct Files {
    settings: Option<PathBuf>,
    shaders: Option<PathBuf>,
    /// The settings as they were read last.
    seen: String,
    /// Shaders with a mistake, so that it's told once.
    refused: Option<HashMap<String, String>>,
}

/// Those that do something only without [`ONE_READ`].
static MORE_READS: [&Switch; 5] = [&SOFT_LAMPS, &SOFT_TILES, &LIGHT_TURNS, &TILE_LAMPS, &SHARED_LAMPS];

/// Sets the switches in `text`, such as `tile_lamps=1, share=2`, and all others to what is usual. Lines are fine too, and
/// whatever follows a `#` is left out. [`ONE_READ`] goes off with any of [`MORE_READS`], unless `text` names it, because
/// whoever tries one of them would otherwise see and measure nothing of it.
pub fn set(text: &str) -> Result<(), String> {
    let mut wanted: Vec<f32> = ALL.iter().map(|switch| switch.usual).collect();
    let place = |name: &str| ALL.iter().position(|switch| switch.name == name);
    let mut says_reads = false;
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or(""));
    for one in lines.flat_map(|line| line.split(',')).map(str::trim).filter(|one| !one.is_empty()) {
        let (name, value) = one.split_once('=').ok_or_else(|| format!("`{one}` isn't a name and a number, as in `share=1`"))?;
        let at = place(name.trim()).ok_or_else(|| format!("no switch is called `{}`. There are {}", name.trim(), names()))?;
        let number = value.trim().parse().ok().filter(|number: &f32| number.is_finite());
        wanted[at] = number.ok_or_else(|| format!("`{}` isn't a number, in `{one}`", value.trim()))?;
        says_reads |= name.trim() == ONE_READ.name;
    }
    if !says_reads && MORE_READS.iter().any(|switch| place(switch.name).is_some_and(|at| wanted[at] != 0.0)) {
        wanted[place(ONE_READ.name).expect("all switches are in the list")] = 0.0;
    }
    ALL.iter().zip(wanted).for_each(|(switch, value)| switch.set(value));
    Ok(())
}

fn names() -> String {
    ALL.map(|switch| switch.name).join(", ")
}

/// The switches that aren't at what is usual, as [`set`] takes them.
pub fn now() -> String {
    said(ALL.into_iter())
}
fn said(switches: impl Iterator<Item = &'static Switch>) -> String {
    let other = switches.filter(|switch| switch.get() != switch.usual);
    other.map(|switch| format!("{}={}", switch.name, switch.get())).collect::<Vec<_>>().join(",")
}

/// The same, but only of those that change what light probes see. Their light is kept, and that of one setting is wrong for
/// another.
pub(crate) fn now_for_probes() -> String {
    said([&SOFT_LAMPS, &LAMP_CONTACT, &ONE_READ, &NEAR_THINGS, &SOFT_TILES, &LEAF_LIGHT, &TILE_READS, &TILE_CAREFUL, &MORE_SLOTS, &WEAK_LAMPS].into_iter())
}

/// Changes when shaders have to be compiled again.
pub(crate) fn shaders() -> u32 {
    SHADERS.load(Relaxed)
}

/// Reads what is new in the files, at the start and then every few frames. Without the two variables it does nothing.
pub(crate) fn look() {
    let first = !STARTED.swap(true, Relaxed);
    if !first && FRAMES.fetch_add(1, Relaxed) % LOOKS != 0 {
        return;
    }
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    if first {
        files.shaders = std::env::var_os("HORIZON_TRIAL_SHADERS").map(PathBuf::from);
        if let Ok(given) = std::env::var("HORIZON_TRIAL") {
            if Path::new(&given).is_file() {
                files.settings = Some(given.into());
            } else if let Err(why) = set(&given) {
                log_warning!("HORIZON_TRIAL: {why}.");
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

#[cfg(not(target_arch = "wasm32"))]
fn check(source: &str) -> Result<(), String> {
    use wgpu::naga::{front::wgsl, valid};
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

    /// A program that nobody tries anything with has to do what the switches call usual.
    #[test]
    fn shaders_hold_what_is_usual() {
        for switch in ALL.iter().filter(|switch| !switch.constant.is_empty()) {
            let mut count = 0;
            for own in crate::frame::pass_table().iter().flat_map(|pass| pass.shader) {
                if let Some((.., number)) = number_of(own, switch.constant) {
                    assert_eq!(number, written(number, switch.usual), "{}", switch.constant);
                    count += 1;
                }
            }
            assert!(count > 0, "no shader has {}", switch.constant);
        }
    }

    /// A clamp lets one that is no number through, and a shader with it can't be compiled.
    #[test]
    fn what_is_no_number_is_refused() {
        for text in ["share=nan", "share=inf", "share=-inf", "share=", "share", "nothing=1"] {
            assert!(set(text).is_err(), "{text}");
        }
        assert_eq!(SHARE.get(), SHARE.usual);
    }

    /// Whoever tries soft edges gets the shader that can do them.
    #[test]
    fn soft_edges_take_the_fast_way_back() {
        for (text, reads) in [("light_turns=4", 0.0), ("soft_lamps=2, one_read=1", 1.0), ("soft_lamps=0", 1.0), ("one_read=0", 0.0), ("", 1.0)] {
            set(text).unwrap();
            assert_eq!(ONE_READ.get(), reads, "{text}");
        }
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
