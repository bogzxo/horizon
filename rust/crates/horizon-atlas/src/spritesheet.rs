use std::collections::HashMap;

use glam::Vec2;
use horizon_core::Rect;

use crate::aseprite::TilesetSheetCache;
use crate::{
    AsepriteFile, AsepriteTagDirection, AtlasBuilder, AtlasImage, AtlasPage, AtlasRegion, Error,
    PagedRegion, RgbaImage, SpriteSheetDefinition,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationDirection {
    #[default]
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
}

impl From<AsepriteTagDirection> for AnimationDirection {
    fn from(value: AsepriteTagDirection) -> Self {
        match value {
            AsepriteTagDirection::Forward => Self::Forward,
            AsepriteTagDirection::Reverse => Self::Reverse,
            AsepriteTagDirection::PingPong => Self::PingPong,
            AsepriteTagDirection::PingPongReverse => Self::PingPongReverse,
            AsepriteTagDirection::Unknown(_) => Self::Forward,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AnimationFrame {
    pub frame_index: usize,
    pub duration_seconds: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Animation {
    pub name: String,
    pub frames: Vec<AnimationFrame>,
    pub direction: AnimationDirection,
    pub repeat: u16,
}

impl Animation {
    pub fn total_duration_seconds(&self) -> f32 {
        self.frames
            .iter()
            .map(|f| f.duration_seconds.max(0.0))
            .sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NineSlice {
    /// Left, top, right, bottom border in source pixels.
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl NineSlice {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn from_center(bounds: Rect, center: Rect) -> Self {
        let left = (center.x - bounds.x).max(0.0);
        let top = (center.y - bounds.y).max(0.0);
        let right = (bounds.right() - center.right()).max(0.0);
        let bottom = (bounds.bottom() - center.bottom()).max(0.0);
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn is_zero(&self) -> bool {
        self.left == 0.0 && self.top == 0.0 && self.right == 0.0 && self.bottom == 0.0
    }

    /// Returns 9 destination/source rects (row-major: top-left..bottom-right).
    /// Degenerate middle slices are returned with zero size when borders consume the whole area.
    pub fn slices(&self, destination: Rect, source: Rect) -> [(Rect, Rect); 9] {
        let dl = self.left.min(destination.width);
        let dr = self.right.min((destination.width - dl).max(0.0));
        let dt = self.top.min(destination.height);
        let db = self.bottom.min((destination.height - dt).max(0.0));
        let dw = (destination.width - dl - dr).max(0.0);
        let dh = (destination.height - dt - db).max(0.0);

        let sl = self.left.min(source.width);
        let sr = self.right.min((source.width - sl).max(0.0));
        let st = self.top.min(source.height);
        let sb = self.bottom.min((source.height - st).max(0.0));
        let sw = (source.width - sl - sr).max(0.0);
        let sh = (source.height - st - sb).max(0.0);

        let dx = [destination.x, destination.x + dl, destination.x + dl + dw];
        let dy = [destination.y, destination.y + dt, destination.y + dt + dh];
        let dws = [dl, dw, dr];
        let dhs = [dt, dh, db];

        let sx = [source.x, source.x + sl, source.x + sl + sw];
        let sy = [source.y, source.y + st, source.y + st + sh];
        let sws = [sl, sw, sr];
        let shs = [st, sh, sb];

        let mut out = [(Rect::ZERO, Rect::ZERO); 9];
        let mut i = 0;
        for row in 0..3 {
            for col in 0..3 {
                out[i] = (
                    Rect::new(dx[col], dy[row], dws[col], dhs[row]),
                    Rect::new(sx[col], sy[row], sws[col], shs[row]),
                );
                i += 1;
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SpriteFrame {
    pub name: String,
    pub source_index: usize,
    pub duration_seconds: f32,
    pub region: AtlasRegion,
    pub pivot: Option<Vec2>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sprite {
    pub name: String,
    pub frames: Vec<SpriteFrame>,
    pub nine_slice: Option<NineSlice>,
}

impl Sprite {
    pub fn frame(&self, index: usize) -> Option<&SpriteFrame> {
        self.frames.get(index)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PagedSpriteFrame {
    pub name: String,
    pub source_index: usize,
    pub duration_seconds: f32,
    pub paged: PagedRegion,
    pub pivot: Option<Vec2>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PagedSprite {
    pub name: String,
    pub frames: Vec<PagedSpriteFrame>,
    pub nine_slice: Option<NineSlice>,
}

impl PagedSprite {
    pub fn frame(&self, index: usize) -> Option<&PagedSpriteFrame> {
        self.frames.get(index)
    }
}

#[derive(Clone, Debug)]
pub struct PagedSpriteSheet {
    pub name: String,
    pub pages: Vec<AtlasPage>,
    pub sprites: Vec<PagedSprite>,
    pub animations: Vec<Animation>,
    pub frame_size: (u32, u32),
}

impl PagedSpriteSheet {
    pub fn from_aseprite(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
    ) -> Result<Self, Error> {
        Self::from_aseprite_internal(name, ase, builder, None)
    }

    /// Builds a paged sprite sheet from an Aseprite file, resolving external file-linked
    /// tilesets via `resolve_bytes`.
    pub fn from_aseprite_with_resolver<E: std::fmt::Display>(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Self, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        Self::from_aseprite_internal(name, ase, builder, Some(&mut adapter))
    }

    fn from_aseprite_internal(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        resolver: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
    ) -> Result<Self, Error> {
        let name = name.into();
        let images = render_aseprite_frame_images_with(&name, ase, resolver)?;
        let pages = builder.build_paged(images)?;
        let mut frames = Vec::with_capacity(ase.frame_count());
        for i in 0..ase.frame_count() {
            let key = format!("{name}#frame{i}");
            let paged = pages
                .iter()
                .find_map(|p| p.find(&key))
                .ok_or(Error::InvalidChunk("atlas placement missing for frame"))?;
            frames.push(PagedSpriteFrame {
                name: format!("frame_{i}"),
                source_index: i,
                duration_seconds: ase.frame_duration_seconds(i).unwrap_or(0.1),
                paged,
                pivot: None,
            });
        }
        let (sprites, animations) = build_aseprite_tags_and_animations(
            &name,
            ase,
            &frames,
            |f, tag_frames, anim_frames| {
                tag_frames.push(f.clone());
                anim_frames.push(AnimationFrame {
                    frame_index: f.source_index,
                    duration_seconds: f.duration_seconds,
                });
            },
            |tag_name, tag_frames, nine_slice| PagedSprite {
                name: tag_name,
                frames: tag_frames,
                nine_slice,
            },
        );
        Ok(Self {
            name,
            pages,
            sprites,
            animations,
            frame_size: ase.size(),
        })
    }

    /// Packs a [`SpriteSheetDefinition`] into a multi-page atlas without touching `std::fs`,
    /// decoding PNG/JPEG and Aseprite assets (including `themes: "layers"` and external
    /// tilesets) through `resolve_bytes`.
    pub fn from_definition_with_bytes<E: std::fmt::Display>(
        def: &SpriteSheetDefinition,
        builder: AtlasBuilder,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Self, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        let prepared = prepare_definition_atlas_inputs(def, &mut adapter)?;
        let pages = builder.build_paged(prepared.images)?;
        let mut sprites = Vec::with_capacity(prepared.entries.len());
        let mut animations = Vec::new();
        for entry in prepared.entries {
            let mut frames = Vec::with_capacity(entry.frame_keys.len());
            let mut anim_frames = Vec::with_capacity(entry.frame_keys.len());
            for (idx, (key, dur)) in entry.frame_keys.iter().enumerate() {
                let paged = pages
                    .iter()
                    .find_map(|p| p.find(key))
                    .ok_or(Error::InvalidChunk("atlas placement missing for frame"))?;
                frames.push(PagedSpriteFrame {
                    name: format!("frame_{idx}"),
                    source_index: entry.frame_indices.get(idx).copied().unwrap_or(idx),
                    duration_seconds: *dur,
                    paged,
                    pivot: None,
                });
                anim_frames.push(AnimationFrame {
                    frame_index: idx,
                    duration_seconds: *dur,
                });
            }
            if frames.len() > 1 || def.animations.contains_key(&entry.name) {
                animations.push(Animation {
                    name: entry.name.clone(),
                    frames: anim_frames,
                    direction: entry.direction,
                    repeat: entry.repeat,
                });
            }
            sprites.push(PagedSprite {
                name: entry.name,
                frames,
                nine_slice: entry.nine_slice,
            });
        }
        Ok(Self {
            name: def.path.clone(),
            pages,
            sprites,
            animations,
            frame_size: prepared.frame_size,
        })
    }

    pub fn sprite(&self, name: &str) -> Option<&PagedSprite> {
        self.sprites.iter().find(|s| s.name == name)
    }

    pub fn animation(&self, name: &str) -> Option<&Animation> {
        self.animations.iter().find(|a| a.name == name)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }
}

#[derive(Clone, Debug)]
pub struct SpriteSheet {
    pub name: String,
    pub page: AtlasPage,
    pub sprites: Vec<Sprite>,
    pub animations: Vec<Animation>,
    pub frame_size: (u32, u32),
}

impl SpriteSheet {
    pub fn from_aseprite(name: impl Into<String>, ase: &AsepriteFile) -> Result<Self, Error> {
        Self::from_aseprite_with_builder(name, ase, AtlasBuilder::default())
    }

    pub fn from_aseprite_with_builder(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
    ) -> Result<Self, Error> {
        Self::from_aseprite_internal(name, ase, builder, None)
    }

    /// Builds a single-page sprite sheet from an Aseprite file, resolving external
    /// file-linked tilesets via `resolve_bytes`.
    pub fn from_aseprite_with_resolver<E: std::fmt::Display>(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Self, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        Self::from_aseprite_internal(name, ase, builder, Some(&mut adapter))
    }

    fn from_aseprite_internal(
        name: impl Into<String>,
        ase: &AsepriteFile,
        builder: AtlasBuilder,
        resolver: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
    ) -> Result<Self, Error> {
        let name = name.into();
        let images = render_aseprite_frame_images_with(&name, ase, resolver)?;
        let page = builder.build(images)?;

        let mut frames = Vec::with_capacity(ase.frame_count());
        for i in 0..ase.frame_count() {
            let key = format!("{name}#frame{i}");
            let paged = page
                .find(&key)
                .ok_or(Error::InvalidChunk("atlas placement missing for frame"))?;
            frames.push(SpriteFrame {
                name: format!("frame_{i}"),
                source_index: i,
                duration_seconds: ase.frame_duration_seconds(i).unwrap_or(0.1),
                region: paged.region,
                pivot: None,
            });
        }

        let (sprites, animations) = build_aseprite_tags_and_animations(
            &name,
            ase,
            &frames,
            |f, tag_frames, anim_frames| {
                tag_frames.push(f.clone());
                anim_frames.push(AnimationFrame {
                    frame_index: f.source_index,
                    duration_seconds: f.duration_seconds,
                });
            },
            |tag_name, tag_frames, nine_slice| Sprite {
                name: tag_name,
                frames: tag_frames,
                nine_slice,
            },
        );

        Ok(Self {
            name,
            page,
            sprites,
            animations,
            frame_size: ase.size(),
        })
    }

    /// Packs a [`SpriteSheetDefinition`] into a single-page atlas without touching `std::fs`.
    pub fn from_definition_with_bytes<E: std::fmt::Display>(
        def: &SpriteSheetDefinition,
        builder: AtlasBuilder,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Self, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        let prepared = prepare_definition_atlas_inputs(def, &mut adapter)?;
        let page = builder.build(prepared.images)?;
        let mut sprites = Vec::with_capacity(prepared.entries.len());
        let mut animations = Vec::new();
        for entry in prepared.entries {
            let mut frames = Vec::with_capacity(entry.frame_keys.len());
            let mut anim_frames = Vec::with_capacity(entry.frame_keys.len());
            for (idx, (key, dur)) in entry.frame_keys.iter().enumerate() {
                let paged = page
                    .find(key)
                    .ok_or(Error::InvalidChunk("atlas placement missing for frame"))?;
                frames.push(SpriteFrame {
                    name: format!("frame_{idx}"),
                    source_index: entry.frame_indices.get(idx).copied().unwrap_or(idx),
                    duration_seconds: *dur,
                    region: paged.region,
                    pivot: None,
                });
                anim_frames.push(AnimationFrame {
                    frame_index: idx,
                    duration_seconds: *dur,
                });
            }
            if frames.len() > 1 || def.animations.contains_key(&entry.name) {
                animations.push(Animation {
                    name: entry.name.clone(),
                    frames: anim_frames,
                    direction: entry.direction,
                    repeat: entry.repeat,
                });
            }
            sprites.push(Sprite {
                name: entry.name,
                frames,
                nine_slice: entry.nine_slice,
            });
        }
        Ok(Self {
            name: def.path.clone(),
            page,
            sprites,
            animations,
            frame_size: prepared.frame_size,
        })
    }

    pub fn sprite(&self, name: &str) -> Option<&Sprite> {
        self.sprites.iter().find(|s| s.name == name)
    }

    pub fn animation(&self, name: &str) -> Option<&Animation> {
        self.animations.iter().find(|a| a.name == name)
    }
}

enum CachedSourceAsset {
    Rgba(RgbaImage),
    Aseprite(AsepriteFile, TilesetSheetCache),
}

struct PreparedSpriteEntry {
    name: String,
    frame_keys: Vec<(String, f32)>,
    frame_indices: Vec<usize>,
    direction: AnimationDirection,
    repeat: u16,
    nine_slice: Option<NineSlice>,
}

struct PreparedDefinitionInputs {
    images: Vec<AtlasImage>,
    entries: Vec<PreparedSpriteEntry>,
    frame_size: (u32, u32),
}

fn prepare_definition_atlas_inputs(
    def: &SpriteSheetDefinition,
    resolve_bytes: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<PreparedDefinitionInputs, Error> {
    let mut cache: HashMap<String, CachedSourceAsset> = HashMap::new();
    let mut rendered_ase_cache: HashMap<(String, Option<String>), RgbaImage> = HashMap::new();
    let mut images = Vec::new();
    let mut entries = Vec::with_capacity(def.sprites.len());
    let mut frame_size = (0u32, 0u32);

    for (sprite_name, sprite) in &def.sprites {
        let norm_path = crate::aseprite::normalize_virtual_path(&sprite.image_path);
        if !cache.contains_key(&norm_path) {
            let bytes =
                resolve_bytes(&norm_path).map_err(|e| Error::Io(format!("{norm_path}: {e}")))?;
            let lower = norm_path.to_ascii_lowercase();
            let asset = if lower.ends_with(".ase") || lower.ends_with(".aseprite") {
                CachedSourceAsset::Aseprite(
                    AsepriteFile::parse_at(bytes, &norm_path)?,
                    TilesetSheetCache::default(),
                )
            } else {
                let decoded =
                    horizon_graphics::Image::decode(&bytes, horizon_graphics::Filter::Nearest)
                        .map_err(|e| Error::Io(format!("{norm_path}: {e}")))?;
                CachedSourceAsset::Rgba(RgbaImage::new(
                    decoded.width(),
                    decoded.height(),
                    decoded.rgba(),
                )?)
            };
            cache.insert(norm_path.clone(), asset);
        }

        let count = sprite.frame_count().max(1);
        // Each gets a picture of its own, also those that lie beside the source.
        if count > MOST_FRAMES {
            return Err(Error::UnsupportedFeature(format!("{sprite_name} has {count} frames, and {MOST_FRAMES} are the most")));
        }
        let w = sprite.width.max(1) as u32;
        let h = sprite.height.max(1) as u32;
        if frame_size == (0, 0) {
            frame_size = (w, h);
        }
        let mut frame_keys = Vec::with_capacity(count as usize);
        let mut frame_indices = Vec::with_capacity(count as usize);

        for frame_i in 0..count {
            let (sx, sy) = sprite.frame_at(frame_i);
            let sub = match cache.get_mut(&norm_path) {
                Some(CachedSourceAsset::Rgba(img)) => crop_rgba_region(img, sx, sy, w, h)?,
                Some(CachedSourceAsset::Aseprite(ase, tilesets)) => {
                    let cache_key = (norm_path.clone(), sprite.layer.clone());
                    if !rendered_ase_cache.contains_key(&cache_key) {
                        let rendered = ase.render_frame_cached(
                            0,
                            sprite.layer.as_deref(),
                            &mut Some(&mut *resolve_bytes),
                            tilesets,
                        )?;
                        rendered_ase_cache.insert(cache_key.clone(), rendered);
                    }
                    crop_rgba_region(&rendered_ase_cache[&cache_key], sx, sy, w, h)?
                }
                None => RgbaImage::clear(w, h)?,
            };
            let key = format!("{sprite_name}#frame{frame_i}");
            let dur = sprite.frame_duration_seconds(frame_i as usize);
            frame_keys.push((key.clone(), dur));
            frame_indices.push(sprite.frame_index_at(frame_i));
            images.push(AtlasImage::new(key, sub));
        }

        let border = sprite.border;
        let nine_slice = if border != [0.0; 4] {
            Some(NineSlice::new(border[0], border[1], border[2], border[3]))
        } else {
            None
        };
        entries.push(PreparedSpriteEntry {
            name: sprite_name.clone(),
            frame_keys,
            frame_indices,
            direction: sprite.direction,
            repeat: sprite.repeat,
            nine_slice,
        });
    }

    Ok(PreparedDefinitionInputs {
        images,
        entries,
        frame_size,
    })
}

/// Of one sprite. No atlas has room for more.
const MOST_FRAMES: u32 = 1 << 16;

fn crop_rgba_region(src: &RgbaImage, x: i32, y: i32, w: u32, h: u32) -> Result<RgbaImage, Error> {
    let mut out = RgbaImage::clear(w, h)?;
    let sw = src.width as i32;
    let sh = src.height as i32;
    for row in 0..h as i32 {
        let sy = y + row;
        if sy < 0 || sy >= sh {
            continue;
        }
        for col in 0..w as i32 {
            let sx = x + col;
            if sx < 0 || sx >= sw {
                continue;
            }
            let si = ((sy as u32 * src.width + sx as u32) * 4) as usize;
            let di = ((row as u32 * w + col as u32) * 4) as usize;
            out.pixels[di..di + 4].copy_from_slice(&src.pixels[si..si + 4]);
        }
    }
    Ok(out)
}

fn render_aseprite_frame_images_with(
    name: &str,
    ase: &AsepriteFile,
    mut resolver: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
) -> Result<Vec<AtlasImage>, Error> {
    let mut images = Vec::with_capacity(ase.frame_count());
    let mut tilesets = TilesetSheetCache::default();
    for i in 0..ase.frame_count() {
        let image = ase.render_frame_cached(i, None, &mut resolver, &mut tilesets)?;
        images.push(AtlasImage::new(format!("{name}#frame{i}"), image));
    }
    Ok(images)
}

fn build_aseprite_tags_and_animations<F: Clone, S>(
    sheet_name: &str,
    ase: &AsepriteFile,
    frames: &[F],
    mut push_frame: impl FnMut(&F, &mut Vec<F>, &mut Vec<AnimationFrame>),
    mut make_sprite: impl FnMut(String, Vec<F>, Option<NineSlice>) -> S,
) -> (Vec<S>, Vec<Animation>) {
    let mut sprites = Vec::new();
    let mut animations = Vec::new();
    let nine_slice = nine_slice_for_aseprite(ase);

    if ase.tags().is_empty() {
        let mut tag_frames = Vec::with_capacity(frames.len());
        let mut anim_frames = Vec::with_capacity(frames.len());
        for f in frames {
            push_frame(f, &mut tag_frames, &mut anim_frames);
        }
        sprites.push(make_sprite(sheet_name.to_owned(), tag_frames, nine_slice));
        animations.push(Animation {
            name: sheet_name.to_owned(),
            frames: anim_frames,
            direction: AnimationDirection::Forward,
            repeat: 0,
        });
    } else {
        for tag in ase.tags() {
            let mut tag_frames = Vec::new();
            let mut anim_frames = Vec::new();
            let from = tag.from_frame as usize;
            let to = tag.to_frame as usize;
            if from <= to {
                for i in from..=to {
                    if let Some(f) = frames.get(i) {
                        push_frame(f, &mut tag_frames, &mut anim_frames);
                    }
                }
            } else {
                for i in (to..=from).rev() {
                    if let Some(f) = frames.get(i) {
                        push_frame(f, &mut tag_frames, &mut anim_frames);
                    }
                }
            }
            sprites.push(make_sprite(tag.name.clone(), tag_frames, nine_slice));
            animations.push(Animation {
                name: tag.name.clone(),
                frames: anim_frames,
                direction: tag.direction.into(),
                repeat: tag.repeat,
            });
        }
    }

    (sprites, animations)
}

fn nine_slice_for_aseprite(ase: &AsepriteFile) -> Option<NineSlice> {
    // Use the first slice with a 9-slice center, if present.
    let slice = ase
        .slices()
        .iter()
        .find(|s| s.keys.iter().any(|k| k.center.is_some()))?;
    let key = slice
        .keys
        .iter()
        .find(|k| k.center.is_some())
        .or_else(|| slice.keys.first())?;
    let center = key.center?;
    let bounds = key.bounds.to_rect();
    let center_rect = Rect::new(
        (key.bounds.x + center.x) as f32,
        (key.bounds.y + center.y) as f32,
        center.width as f32,
        center.height as f32,
    );
    let nine = NineSlice::from_center(bounds, center_rect);
    if nine.is_zero() { None } else { Some(nine) }
}

/// Deterministic CPU animation playback state.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationPlayback<'a> {
    animation: &'a Animation,
    local_frame: usize,
    elapsed_seconds: f32,
    direction: i8,
    completed_repeats: u16,
    finished: bool,
}

impl<'a> AnimationPlayback<'a> {
    pub fn new(animation: &'a Animation) -> Self {
        let direction = match animation.direction {
            AnimationDirection::Reverse | AnimationDirection::PingPongReverse => -1,
            _ => 1,
        };
        let local_frame = if direction < 0 {
            animation.frames.len().saturating_sub(1)
        } else {
            0
        };
        Self {
            animation,
            local_frame,
            elapsed_seconds: 0.0,
            direction,
            completed_repeats: 0,
            finished: animation.frames.is_empty(),
        }
    }

    pub fn animation(&self) -> &'a Animation {
        self.animation
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    pub fn completed_repeats(&self) -> u16 {
        self.completed_repeats
    }
    pub fn local_frame(&self) -> usize {
        self.local_frame
    }

    pub fn current_frame(&self) -> Option<&AnimationFrame> {
        self.animation.frames.get(self.local_frame)
    }

    pub fn current_frame_index(&self) -> Option<usize> {
        self.current_frame().map(|f| f.frame_index)
    }

    pub fn advance(&mut self, delta_seconds: f32) {
        if self.finished || self.animation.frames.is_empty() || delta_seconds <= 0.0 {
            return;
        }
        self.elapsed_seconds += delta_seconds;
        let mut guard = 0;
        while guard < 1024 {
            guard += 1;
            let Some(frame) = self.animation.frames.get(self.local_frame) else {
                self.finished = true;
                return;
            };
            let duration = frame.duration_seconds.max(0.001);
            if self.elapsed_seconds < duration {
                return;
            }
            self.elapsed_seconds -= duration;
            self.step();
            if self.finished {
                return;
            }
        }
    }

    fn finish_cycle(&mut self, clamp_frame: usize) -> bool {
        if self.animation.repeat > 0 {
            self.completed_repeats = self.completed_repeats.saturating_add(1);
            if self.completed_repeats >= self.animation.repeat {
                self.local_frame = clamp_frame;
                self.finished = true;
                return true;
            }
        }
        false
    }

    fn step(&mut self) {
        let len = self.animation.frames.len();
        if len <= 1 {
            self.finish_cycle(0);
            return;
        }
        match self.animation.direction {
            AnimationDirection::Forward => {
                if self.local_frame + 1 < len {
                    self.local_frame += 1;
                } else if !self.finish_cycle(len - 1) {
                    self.local_frame = 0;
                }
            }
            AnimationDirection::Reverse => {
                if self.local_frame > 0 {
                    self.local_frame -= 1;
                } else if !self.finish_cycle(0) {
                    self.local_frame = len - 1;
                }
            }
            AnimationDirection::PingPong | AnimationDirection::PingPongReverse => {
                let next = self.local_frame as isize + self.direction as isize;
                if next >= len as isize {
                    let starts_forward =
                        matches!(self.animation.direction, AnimationDirection::PingPong);
                    if !starts_forward && self.finish_cycle(len - 1) {
                        return;
                    }
                    self.direction = -1;
                    self.local_frame = len.saturating_sub(2);
                } else if next < 0 {
                    let starts_forward =
                        matches!(self.animation.direction, AnimationDirection::PingPong);
                    if starts_forward && self.finish_cycle(0) {
                        return;
                    }
                    self.direction = 1;
                    self.local_frame = 1.min(len - 1);
                } else {
                    self.local_frame = next as usize;
                }
            }
        }
    }
}
