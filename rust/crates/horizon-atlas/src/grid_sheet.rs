//! Sprite sheets that are a grid of equal cells with named animations running along it.
//!
//! This is the older of the two ways to describe sprites, `SpriteSheet.LoadSpriteSheetFromDirectory`
//! and `SpriteSheetAnimationManager` in C#. A folder holds a `definition.hor` that names the
//! picture, the size of one cell and where every animation starts:
//!
//! ```text
//! let sprite = {
//!     sprite_file: "blob.png",
//!     sprite_size: { w: 16, h: 16 },
//!     grid_size: { w: 8, h: 3 },
//!     animations: {
//!         idle: { x: 0, y: 0, length: 4, time: 0.18 },
//!         hop:  { x: 0, y: 1, length: 6, time: 0.1 },
//!         big:  { x: 0, y: 2, length: 2, span: 1 }
//!     }
//! };
//! ```
//!
//! `x` and `y` are cells of the grid, the frames of an animation follow each other to the right
//! and a frame with a `span` is that many cells wider than one.
//!
//! Nothing here draws or owns a texture. [`GridSpriteSheet`] holds the decoded picture, and
//! [`GridAnimationManager`] holds the clocks of the animations, so a renderer, the engine's
//! animator or a test can take what it needs: [`GridAnimation::advance`] is one clock on its
//! own, [`GridSpriteSheet::frame_regions`] hands the frames of an animation over as atlas
//! regions.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec2;
use horizon_hidl::Value;

use crate::{
    AsepriteFile, AtlasRegion, Error, RgbaImage, join_virtual_path, normalize_virtual_path,
};

/// Where the first frame of an animation is. `SpriteDefinition` in C#.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GridFrame {
    /// The cell of the grid the first frame starts at, column and row.
    pub position: Vec2,
    /// The size of one cell in pixels.
    pub size: Vec2,
    /// How many more cells to the right than one the frame takes up.
    pub span: u32,
}

impl GridFrame {
    /// The pixels of frame `index` of an animation that starts here, top left and bottom right.
    /// The frames follow each other to the right, each as wide as the first.
    pub fn pixel_rect(&self, index: u32) -> (Vec2, Vec2) {
        let size = self.size * Vec2::new(1.0 + self.span as f32, 1.0);
        let min = self.position * self.size + Vec2::new(size.x * index as f32, 0.0);
        (min, min + size)
    }
}

/// One animation and its clock. `SpriteAnimationDefinition` in C#.
#[derive(Clone, Debug, PartialEq)]
pub struct GridAnimation {
    pub first_frame: GridFrame,
    /// How many frames it has. An animation of none stays on frame 0.
    pub length: u32,
    /// Seconds a frame is shown.
    pub frame_time: f32,
    /// Seconds into the frame it is on, whatever went over is carried into the next.
    pub timer: f32,
    pub index: u32,
    /// What the time that passes is multiplied by, between 0.8 and 1.0, so that animations that
    /// were started together drift apart a little instead of beating in step.
    pub fuzz: f32,
}

impl GridAnimation {
    /// Moves the clock on by `dt` seconds, as `SpriteSheetAnimationManager.UpdateState` does for
    /// each of its animations.
    ///
    /// Whatever the update went over the end of the frame by carries on into the next, so the
    /// animation does not run slow by the overshoot of every update, and a long update moves it
    /// along as many frames as it took.
    pub fn advance(&mut self, dt: f32) {
        if self.length < 1 {
            self.index = 0;
            return;
        }
        self.timer += dt * self.fuzz;
        if self.timer < self.frame_time {
            return;
        }
        let steps = if self.frame_time > 0.0 {
            (self.timer / self.frame_time) as u32
        } else {
            1
        };
        self.timer = if self.frame_time > 0.0 {
            self.timer - steps as f32 * self.frame_time
        } else {
            0.0
        };
        self.index = self.index.wrapping_add(steps) % self.length;
    }

    /// The pixels of the frame it is showing.
    pub fn current_pixel_rect(&self) -> (Vec2, Vec2) {
        self.first_frame.pixel_rect(self.index)
    }
}

/// The name of an animation that there is none by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingAnimation(pub String);

impl std::fmt::Display for MissingAnimation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "There is no animation '{}'.", self.0)
    }
}

impl std::error::Error for MissingAnimation {}

/// Where the fuzz of the animations comes from, a splitmix64 generator so that a seed gives
/// the same fuzz on every platform. C# draws it from `Random.Shared`.
#[derive(Clone, Debug)]
struct FuzzSource(u64);

impl FuzzSource {
    fn next_unit(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        // 24 bits, what a float holds exactly, so the result is in [0, 1).
        (z >> 40) as f32 / 16_777_216.0
    }

    fn next_fuzz(&mut self) -> f32 {
        self.next_unit() * 0.2 + 0.8
    }
}

static NEXT_SEED: AtomicU64 = AtomicU64::new(0x853C_49E6_748F_EA9B);

/// The animations of a sprite that is drawn out of a sheet, moved along with the updates.
/// `SpriteSheetAnimationManager` in C#.
#[derive(Clone, Debug)]
pub struct GridAnimationManager {
    /// Whether [`update`](Self::update) moves the animations. Off for a sprite whose frames
    /// are picked with [`set_frame`](Self::set_frame).
    pub animate_frames: bool,
    /// Whether it updates at all.
    pub enabled: bool,
    /// The size of one cell, which is what an animation added without its own size gets.
    pub sprite_size: Vec2,
    animations: Vec<(String, GridAnimation)>,
    by_name: HashMap<String, usize>,
    missing: HashSet<String>,
    fuzz: FuzzSource,
}

impl GridAnimationManager {
    /// A manager whose fuzz is seeded from a process-wide counter: different from manager to
    /// manager, and the same from run to run. Use [`with_seed`](Self::with_seed) to pick it.
    pub fn new(sprite_size: Vec2) -> Self {
        let seed = NEXT_SEED.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
        Self::with_seed(sprite_size, seed)
    }

    pub fn with_seed(sprite_size: Vec2, seed: u64) -> Self {
        Self {
            animate_frames: true,
            enabled: true,
            sprite_size,
            animations: Vec::new(),
            by_name: HashMap::new(),
            missing: HashSet::new(),
            fuzz: FuzzSource(seed),
        }
    }

    /// Adds an animation whose first frame is at cell `position`. One that is there already
    /// stands and this one is not added, which is `false`.
    pub fn add_animation(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        length: u32,
        frame_time: f32,
        size: Option<Vec2>,
        span: u32,
    ) -> bool {
        let fuzz = self.fuzz.next_fuzz();
        self.add_animation_with_fuzz(name, position, length, frame_time, size, span, fuzz)
    }

    /// As [`add_animation`](Self::add_animation) with the fuzz given, so a test or a replay
    /// does not depend on the generator.
    pub fn add_animation_with_fuzz(
        &mut self,
        name: impl Into<String>,
        position: Vec2,
        length: u32,
        frame_time: f32,
        size: Option<Vec2>,
        span: u32,
        fuzz: f32,
    ) -> bool {
        let name = name.into();
        if self.by_name.contains_key(&name) {
            return false;
        }
        self.by_name.insert(name.clone(), self.animations.len());
        self.animations.push((
            name,
            GridAnimation {
                first_frame: GridFrame {
                    position,
                    size: size.unwrap_or(self.sprite_size),
                    span,
                },
                length,
                frame_time,
                timer: 0.0,
                index: 0,
                fuzz,
            },
        ));
        true
    }

    pub fn len(&self) -> usize {
        self.animations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.animations.is_empty()
    }

    /// The animations in the order they were added.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &GridAnimation)> {
        self.animations.iter().map(|(n, a)| (n.as_str(), a))
    }

    pub fn animation(&self, name: &str) -> Option<&GridAnimation> {
        self.by_name.get(name).map(|&i| &self.animations[i].1)
    }

    pub fn animation_mut(&mut self, name: &str) -> Option<&mut GridAnimation> {
        let i = *self.by_name.get(name)?;
        Some(&mut self.animations[i].1)
    }

    /// The first frame of an animation and the frame it is on.
    pub fn frame(&self, name: &str) -> Option<(GridFrame, u32)> {
        self.animation(name).map(|a| (a.first_frame, a.index))
    }

    /// As [`frame`](Self::frame), the default for an animation there is none of, which is what
    /// the C# indexer hands back. The name is noted, see [`note_missing`](Self::note_missing).
    pub fn frame_or_default(&mut self, name: &str) -> (GridFrame, u32) {
        match self.frame(name) {
            Some(found) => found,
            None => {
                self.note_missing(name);
                (GridFrame::default(), 0)
            }
        }
    }

    /// How many frames an animation has, 0 for one there is none of.
    pub fn frame_count(&self, name: &str) -> u32 {
        self.animation(name).map_or(0, |a| a.length)
    }

    /// As [`frame_count`](Self::frame_count), noting the name when there is no such animation.
    pub fn frame_count_or_zero(&mut self, name: &str) -> u32 {
        match self.animation(name) {
            Some(a) => a.length,
            None => {
                self.note_missing(name);
                0
            }
        }
    }

    /// Remembers a name that was asked for and there is no animation by. It is `true` the first
    /// time only, so a caller logs each name once instead of every tick it is drawn.
    pub fn note_missing(&mut self, name: &str) -> bool {
        if self.missing.contains(name) {
            return false;
        }
        self.missing.insert(name.to_string());
        true
    }

    /// The names that were asked for and are not animations.
    pub fn missing_names(&self) -> impl Iterator<Item = &str> {
        self.missing.iter().map(String::as_str)
    }

    /// Moves every animation along by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        if !self.enabled || !self.animate_frames {
            return;
        }
        for (_, animation) in &mut self.animations {
            animation.advance(dt);
        }
    }

    /// Goes to the next frame, round to the first after the last. `(true, index)` when it was on
    /// the last, or has no frames.
    pub fn increment_frame(&mut self, name: &str) -> Result<(bool, u32), MissingAnimation> {
        let animation = self
            .animation_mut(name)
            .ok_or_else(|| MissingAnimation(name.to_string()))?;
        if animation.length < 1 {
            animation.index = 0;
            return Ok((true, 0));
        }
        let finished = animation.index + 1 >= animation.length;
        animation.index = (animation.index + 1) % animation.length;
        Ok((finished, animation.index))
    }

    /// Picks the frame, counted from the end with `invert`. It is `true` when that is the last
    /// frame or past it.
    pub fn set_frame(
        &mut self,
        name: &str,
        index: u32,
        invert: bool,
    ) -> Result<bool, MissingAnimation> {
        let animation = self
            .animation_mut(name)
            .ok_or_else(|| MissingAnimation(name.to_string()))?;
        if animation.length < 1 {
            animation.index = 0;
            return Ok(true);
        }
        animation.index = if invert {
            animation.length.wrapping_sub(index).wrapping_sub(1)
        } else {
            index
        };
        Ok(animation.index >= animation.length - 1)
    }
}

/// An animation as `definition.hor` writes it.
#[derive(Clone, Debug, PartialEq)]
pub struct GridAnimationDefinition {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub length: u32,
    pub time: f32,
    pub span: u32,
}

/// What a `definition.hor` says, before any picture is read.
#[derive(Clone, Debug, PartialEq)]
pub struct GridSheetDefinition {
    /// The picture, relative to the folder of the definition.
    pub sprite_file: String,
    /// Whether the file said which picture, or it is the default `spritesheet.png`.
    pub names_sprite_file: bool,
    pub sprite_size: Vec2,
    pub grid_size: Vec2,
    pub animations: Vec<GridAnimationDefinition>,
}

fn property<'a>(object: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    object.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn number_of(object: &[(String, Value)], key: &str) -> Option<f32> {
    match property(object, key) {
        Some(Value::Number(n)) => Some(*n as f32),
        _ => None,
    }
}

/// A `{ w, h }` object that has to be there. `at` is what the diagnostic calls it, like
/// `definition.hor: sprite.grid_size`.
fn size_property(
    object: &[(String, Value)],
    key: &str,
    name: &str,
    example: &str,
) -> Result<Vec2, Error> {
    let at = format!("{name}: sprite.{key}");
    match property(object, key) {
        None => Err(Error::Io(format!("{at} is missing, it needs {example}"))),
        Some(Value::Object(size)) => {
            let side = |side: &str| match property(size, side) {
                None => Err(Error::Io(format!(
                    "{at}.{side} is missing, it needs a number"
                ))),
                Some(Value::Number(n)) => Ok(*n as f32),
                Some(_) => Err(Error::Io(format!("{at}.{side} is not a number"))),
            };
            Ok(Vec2::new(side("w")?, side("h")?))
        }
        Some(_) => Err(Error::Io(format!(
            "{at} is not an object, it needs {example}"
        ))),
    }
}

impl GridSheetDefinition {
    /// Reads a `definition.hor`, the way `SpriteSheet.LoadSpriteSheetFromDirectory` does.
    ///
    /// Strict, as the C# is: the `sprite` object needs `sprite_size` and `grid_size`, each a
    /// `{ w, h }` of numbers, and an `animations` object, and every animation needs its `x` and
    /// `y`. Each of them has to be written, but `grid_size: { w: 0, h: 0 }` and
    /// `animations: {}` are fine, a sheet of one picture with nothing to play. A missing one is an
    /// error (C# throws `KeyNotFoundException` on the lookup) and so is one of the wrong kind
    /// (C# skips a `grid_size` or `animations` that is not an object without a word, which
    /// leaves a sheet that half works; this does not). Left as in C#: `sprite_file` that is not
    /// a string means the default picture, an animation that is not an object is left out, and
    /// a `time` or `span` that is not a number is its default.
    ///
    /// The errors say what is wrong as `definition.hor: sprite.animations.idle.x is missing`.
    pub fn parse(source: &str) -> Result<Self, Error> {
        Self::parse_named(source, "definition.hor")
    }

    /// As [`parse`](Self::parse), with the path of the file for the errors to name.
    pub(crate) fn parse_named(source: &str, name: &str) -> Result<Self, Error> {
        let globals = horizon_hidl::run_with_host_and_resolver(
            source,
            |_name, _args| Err("host calls are not supported in a sprite definition".to_string()),
            |path| {
                Err(format!(
                    "{path}: includes are not supported in a sprite definition"
                ))
            },
        )
        .map_err(|e| Error::Io(format!("{name}: malformed sprite definition: {e}")))?;
        let sprite = match globals.into_iter().find(|(k, _)| k == "sprite") {
            Some((_, Value::Object(sprite))) => sprite,
            Some(_) => {
                return Err(Error::Io(format!("{name}: 'sprite' is not an object")));
            }
            None => {
                return Err(Error::Io(format!(
                    "{name}: there is no 'sprite' object (let sprite = {{ ... }})"
                )));
            }
        };

        let (sprite_file, names_sprite_file) = match property(&sprite, "sprite_file") {
            Some(Value::String(file)) => (file.clone(), true),
            _ => ("spritesheet.png".to_string(), false),
        };
        let size_example = "{ w: <number>, h: <number> }";
        let sprite_size = size_property(&sprite, "sprite_size", name, size_example)?;
        let grid_size = size_property(&sprite, "grid_size", name, size_example)?;

        let list = match property(&sprite, "animations") {
            Some(Value::Object(list)) => list,
            Some(_) => {
                return Err(Error::Io(format!(
                    "{name}: sprite.animations is not an object, it needs {{ name: {{ x, y, length }}, .. }} (or {{}} for none)"
                )));
            }
            None => {
                return Err(Error::Io(format!(
                    "{name}: sprite.animations is missing, it needs {{ name: {{ x, y, length }}, .. }} (or {{}} for none)"
                )));
            }
        };
        let mut animations = Vec::new();
        for (anim_name, value) in list {
            let Value::Object(anim) = value else { continue };
            let at = format!("{name}: sprite.animations.{anim_name}");
            let offset = |key: &str| match property(anim, key) {
                None => Err(Error::Io(format!(
                    "{at}.{key} is missing, it needs a number"
                ))),
                Some(Value::Number(n)) => Ok(*n as f32),
                Some(_) => Err(Error::Io(format!("{at}.{key} is not a number"))),
            };
            let x = offset("x")?;
            let y = offset("y")?;
            let length = match property(anim, "length") {
                None => 1,
                Some(Value::Number(n)) => *n as u32,
                Some(_) => return Err(Error::Io(format!("{at}.length is not a number"))),
            };
            animations.push(GridAnimationDefinition {
                name: anim_name.clone(),
                x,
                y,
                length,
                time: number_of(anim, "time").unwrap_or(0.1),
                span: number_of(anim, "span").map_or(0, |s| s as u32),
            });
        }
        Ok(Self {
            sprite_file,
            names_sprite_file,
            sprite_size,
            grid_size,
            animations,
        })
    }

    /// The animations of the definition on a manager for a sheet of cells `sprite_size` big.
    /// The fuzz comes from `seed`, which is what makes a loaded sheet repeatable.
    pub fn animation_manager(&self, seed: Option<u64>) -> GridAnimationManager {
        let mut manager = match seed {
            Some(seed) => GridAnimationManager::with_seed(self.sprite_size, seed),
            None => GridAnimationManager::new(self.sprite_size),
        };
        for a in &self.animations {
            manager.add_animation(
                a.name.clone(),
                Vec2::new(a.x, a.y),
                a.length,
                a.time,
                Some(self.sprite_size),
                a.span,
            );
        }
        manager
    }
}

/// A picture cut into cells of one size. `SpriteSheet` in C#, with the pixels where that has a
/// texture.
#[derive(Clone, Debug, PartialEq)]
pub struct GridSpriteSheet {
    pub image: RgbaImage,
    /// The size of one cell in pixels.
    pub sprite_size: Vec2,
    /// The size of one cell as a share of the picture, which is a cell in texture coordinates.
    pub single_sprite_size: Vec2,
}

impl GridSpriteSheet {
    /// A sheet over a picture that is already there. `SpriteSheet.FromTexture`.
    pub fn from_image(image: RgbaImage, sprite_size: Vec2) -> Self {
        let single_sprite_size =
            sprite_size / Vec2::new(image.width.max(1) as f32, image.height.max(1) as f32);
        Self {
            image,
            sprite_size,
            single_sprite_size,
        }
    }

    pub fn width(&self) -> u32 {
        self.image.width
    }

    pub fn height(&self) -> u32 {
        self.image.height
    }

    pub fn is_valid(&self) -> bool {
        !self.image.is_empty()
    }

    /// The texture coordinates of the frame an animation is on, top left and bottom right.
    pub fn frame_uv(&self, animation: &GridAnimation) -> (Vec2, Vec2) {
        let (min, max) = animation.current_pixel_rect();
        let tex = Vec2::new(
            self.image.width.max(1) as f32,
            self.image.height.max(1) as f32,
        );
        (min / tex, max / tex)
    }

    /// Every frame of an animation as a region of the picture, for something that wants the
    /// frames up front, like the engine's animator clip.
    pub fn frame_regions(&self, animation: &GridAnimation) -> Vec<AtlasRegion> {
        (0..animation.length)
            .map(|index| {
                let (min, max) = animation.first_frame.pixel_rect(index);
                AtlasRegion::new(min, max - min)
            })
            .collect()
    }
}

/// Reads a picture for a sheet: a PNG or JPEG, or the first frame of an `.aseprite` file.
pub fn decode_grid_image(path: &str, bytes: Vec<u8>) -> Result<RgbaImage, Error> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".ase") || lower.ends_with(".aseprite") {
        return AsepriteFile::parse_at(bytes, normalize_virtual_path(path))?.render_frame(0);
    }
    let image = horizon_graphics::Image::decode(&bytes, horizon_graphics::Filter::Nearest)
        .map_err(|e| Error::Io(format!("{path}: {e}")))?;
    RgbaImage::new(image.width(), image.height(), image.rgba())
}

/// `SpriteSheet.LoadSpriteSheetFromDirectory` over a function that reads bytes: the folder
/// `dir` holds `def_file` (`definition.hor` is the usual name) and the picture it names.
///
/// Gives the sheet and the manager of its animations. The fuzz of the animations comes from
/// `seed` when there is one, so the same call gives the same manager. A definition that does not
/// read, a picture that is not there and one that does not decode are all errors, where C# logs
/// and returns `false`.
pub fn load_grid_sheet<R>(
    dir: &str,
    def_file: &str,
    seed: Option<u64>,
    mut read_bytes: R,
) -> Result<(GridSpriteSheet, GridAnimationManager), Error>
where
    R: FnMut(&str) -> Result<Vec<u8>, String>,
{
    let def_path = join_virtual_path(dir, def_file);
    let text = read_bytes(&def_path)
        .map_err(|e| Error::Io(format!("Failed to find '{def_path}' to load sprite: {e}")))?;
    let text = String::from_utf8(text)
        .map_err(|e| Error::Io(format!("{def_path}: invalid UTF-8: {e}")))?;
    let definition = GridSheetDefinition::parse_named(&text, &def_path)?;
    let image_path = join_virtual_path(dir, &definition.sprite_file);
    let bytes = read_bytes(&image_path).map_err(|e| {
        Error::Io(format!(
            "Failed to load spritesheet or definition! {image_path}: {e}"
        ))
    })?;
    let image = decode_grid_image(&image_path, bytes)?;
    let sheet = GridSpriteSheet::from_image(image, definition.sprite_size);
    let manager = definition.animation_manager(seed);
    Ok((sheet, manager))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn animation(length: u32, frame_time: f32, fuzz: f32) -> GridAnimation {
        GridAnimation {
            first_frame: GridFrame {
                position: Vec2::new(1.0, 2.0),
                size: Vec2::new(16.0, 16.0),
                span: 0,
            },
            length,
            frame_time,
            timer: 0.0,
            index: 0,
            fuzz,
        }
    }

    #[test]
    fn overshoot_is_carried_into_the_next_frame() {
        let mut a = animation(4, 0.1, 1.0);
        a.advance(0.25);
        assert_eq!(a.index, 2);
        assert!((a.timer - 0.05).abs() < 1e-6);
    }

    #[test]
    fn same_seed_same_fuzz() {
        let mut one = GridAnimationManager::with_seed(Vec2::splat(8.0), 7);
        let mut two = GridAnimationManager::with_seed(Vec2::splat(8.0), 7);
        for name in ["a", "b", "c"] {
            one.add_animation(name, Vec2::ZERO, 2, 0.1, None, 0);
            two.add_animation(name, Vec2::ZERO, 2, 0.1, None, 0);
        }
        let fuzz = |m: &GridAnimationManager| m.iter().map(|(_, a)| a.fuzz).collect::<Vec<_>>();
        assert_eq!(fuzz(&one), fuzz(&two));
        assert!(fuzz(&one).iter().all(|f| (0.8..=1.0).contains(f)));
    }
}
