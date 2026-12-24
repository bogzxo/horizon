use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

use flate2::read::ZlibDecoder;
use horizon_core::{Color, Rect};

use crate::{Error, RgbaImage};

const FILE_MAGIC: u16 = 0xA5E0;
const FRAME_MAGIC: u16 = 0xF1FA;

const CHUNK_OLD_PALETTE_1: u16 = 0x0004;
const CHUNK_EXTERNAL_FILES: u16 = 0x2008;
const CHUNK_OLD_PALETTE_2: u16 = 0x0011;
const CHUNK_LAYER: u16 = 0x2004;
const CHUNK_CEL: u16 = 0x2005;
const CHUNK_CEL_EXTRA: u16 = 0x2006;
const CHUNK_COLOR_PROFILE: u16 = 0x2007;
const CHUNK_TAGS: u16 = 0x2018;
const CHUNK_PALETTE: u16 = 0x2019;
const CHUNK_USER_DATA: u16 = 0x2020;
const CHUNK_SLICE: u16 = 0x2022;
const CHUNK_TILESET: u16 = 0x2023;

const LAYER_VISIBLE: u16 = 1;
const LAYER_BACKGROUND: u16 = 8;
const LAYER_GROUP: u16 = 1;
const LAYER_TILEMAP: u16 = 2;

const CEL_RAW: u16 = 0;
const CEL_LINKED: u16 = 1;
const CEL_COMPRESSED: u16 = 2;
const CEL_COMPRESSED_TILEMAP: u16 = 3;

const TILESET_FLAG_EXTERNAL: u32 = 1;
const TILESET_FLAG_EMBEDDED: u32 = 2;
const TILESET_FLAG_ZERO_EMPTY: u32 = 4;

const MAX_DECODE_PIXELS: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsepriteBlendMode {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    Addition,
    Subtract,
    Divide,
    Unknown(u16),
}

impl AsepriteBlendMode {
    fn from_u16(value: u16) -> Self {
        match value {
            0 => Self::Normal,
            1 => Self::Multiply,
            2 => Self::Screen,
            3 => Self::Overlay,
            4 => Self::Darken,
            5 => Self::Lighten,
            6 => Self::ColorDodge,
            7 => Self::ColorBurn,
            8 => Self::HardLight,
            9 => Self::SoftLight,
            10 => Self::Difference,
            11 => Self::Exclusion,
            12 => Self::Hue,
            13 => Self::Saturation,
            14 => Self::Color,
            15 => Self::Luminosity,
            16 => Self::Addition,
            17 => Self::Subtract,
            18 => Self::Divide,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsepriteTagDirection {
    Forward,
    Reverse,
    PingPong,
    PingPongReverse,
    Unknown(u8),
}

impl AsepriteTagDirection {
    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Forward,
            1 => Self::Reverse,
            2 => Self::PingPong,
            3 => Self::PingPongReverse,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteTag {
    pub name: String,
    pub from_frame: u16,
    pub to_frame: u16,
    pub direction: AsepriteTagDirection,
    pub repeat: u16,
}

impl AsepriteTag {
    pub fn frame_count(&self) -> u16 {
        self.to_frame.saturating_sub(self.from_frame) + 1
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AsepriteLayer {
    pub name: String,
    pub visible: bool,
    pub own_visible: bool,
    pub is_group: bool,
    pub is_tilemap: bool,
    pub is_background: bool,
    pub tileset_index: Option<u32>,
    pub child_level: u16,
    pub blend_mode: AsepriteBlendMode,
    pub opacity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsepriteTilemapCel {
    pub bits_per_tile: u16,
    pub tile_id_mask: u32,
    pub x_flip_mask: u32,
    pub y_flip_mask: u32,
    pub rot90_mask: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteCel {
    pub layer_index: usize,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub opacity: u8,
    pub kind: u16,
    pub data_offset: usize,
    pub data_len: usize,
    pub linked_frame: Option<u16>,
    pub tilemap: Option<AsepriteTilemapCel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteTileset {
    pub id: u32,
    pub flags: u32,
    pub tile_count: u32,
    pub tile_width: u16,
    pub tile_height: u16,
    pub base_index: i16,
    pub name: String,
    pub external_file_id: Option<u32>,
    pub external_tileset_id: Option<u32>,
    pub data_offset: usize,
    pub data_len: usize,
}

impl AsepriteTileset {
    pub fn has_embedded_tiles(&self) -> bool {
        (self.flags & TILESET_FLAG_EMBEDDED) != 0 && self.data_len > 0
    }

    pub fn is_external(&self) -> bool {
        (self.flags & TILESET_FLAG_EXTERNAL) != 0
    }

    pub fn zero_is_empty(&self) -> bool {
        (self.flags & TILESET_FLAG_ZERO_EMPTY) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsepriteExternalFileKind {
    Palette,
    Tileset,
    ExtensionProperties,
    TileManagement,
    Unknown(u8),
}

impl AsepriteExternalFileKind {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Palette,
            1 => Self::Tileset,
            2 => Self::ExtensionProperties,
            3 => Self::TileManagement,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteExternalFile {
    pub id: u32,
    pub kind: AsepriteExternalFileKind,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AsepriteFrame {
    pub duration_ms: u16,
    pub cels: Vec<AsepriteCel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteSliceKey {
    pub frame: u32,
    pub bounds: RectI32,
    pub center: Option<RectI32>,
    pub pivot: Option<(i32, i32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI32 {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl RectI32 {
    pub fn to_rect(self) -> Rect {
        Rect::new(
            self.x as f32,
            self.y as f32,
            self.width as f32,
            self.height as f32,
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsepriteSlice {
    pub name: String,
    pub keys: Vec<AsepriteSliceKey>,
}

#[derive(Clone, Debug)]
pub struct AsepritePreview {
    pub width: u32,
    pub height: u32,
    pub color_depth: u16,
    pub frame_count: usize,
    pub frame0_duration_ms: u16,
    pub pixel_ratio: (u16, u16),
    pub layers: Vec<AsepriteLayer>,
    pub tags: Vec<AsepriteTag>,
    pub slices: Vec<AsepriteSlice>,
    pub tilesets: Vec<AsepriteTileset>,
    pub external_files: Vec<AsepriteExternalFile>,
    pub first_frame: RgbaImage,
}

#[derive(Clone, Debug)]
pub struct AsepriteFile {
    source_path: Option<String>,
    bytes: Vec<u8>,
    width: u16,
    height: u16,
    color_depth: u16,
    transparent_index: u8,
    palette: [u32; 256],
    layers: Vec<AsepriteLayer>,
    frames: Vec<AsepriteFrame>,
    tags: Vec<AsepriteTag>,
    slices: Vec<AsepriteSlice>,
    tilesets: Vec<AsepriteTileset>,
    external_files: Vec<AsepriteExternalFile>,
    pixel_ratio: (u16, u16),
}

/// Resolver callback shape shared by every external-file load in this module.
type ByteResolver<'a> = Option<&'a mut dyn FnMut(&str) -> Result<Vec<u8>, String>>;

/// Decoded tileset sheets of one document, keyed by tileset id. File-linked tilesets are
/// parsed once per document instead of once per tilemap cel, so rendering every frame (or
/// every layer) of a file with an external tileset reads the external file a single time.
#[derive(Default)]
pub(crate) struct TilesetSheetCache {
    sheets: HashMap<u32, Option<RgbaImage>>,
}

impl AsepriteFile {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path_ref = path.as_ref();
        let bytes = std::fs::read(path_ref)?;
        Self::parse_at(bytes, normalize_virtual_path(&path_ref.to_string_lossy()))
    }

    pub fn open_with_resolver<E: std::fmt::Display>(
        virtual_path: &str,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Self, Error> {
        let norm = normalize_virtual_path(virtual_path);
        let bytes = resolve_bytes(&norm).map_err(|e| Error::Io(format!("{norm}: {e}")))?;
        Self::parse_at(bytes, norm)
    }

    pub fn open_preview(path: impl AsRef<Path>) -> Result<AsepritePreview, Error> {
        let bytes = std::fs::read(path)?;
        Self::parse_preview(&bytes)
    }

    pub fn parse_preview(bytes: &[u8]) -> Result<AsepritePreview, Error> {
        let parsed = Self::parse_frames_limit(bytes.to_vec(), Some(1), None)?;
        let first_frame = parsed.render_frame(0)?;
        Ok(AsepritePreview {
            width: parsed.width(),
            height: parsed.height(),
            color_depth: parsed.color_depth,
            frame_count: parsed.frames.capacity().max(parsed.frames.len()),
            frame0_duration_ms: parsed.frames.first().map(|f| f.duration_ms).unwrap_or(100),
            pixel_ratio: parsed.pixel_ratio,
            layers: parsed.layers,
            tags: parsed.tags,
            slices: parsed.slices,
            tilesets: parsed.tilesets,
            external_files: parsed.external_files,
            first_frame,
        })
    }

    pub fn parse(bytes: Vec<u8>) -> Result<Self, Error> {
        Self::parse_frames_limit(bytes, None, None)
    }

    pub fn parse_at(bytes: Vec<u8>, source_path: impl Into<String>) -> Result<Self, Error> {
        Self::parse_frames_limit(
            bytes,
            None,
            Some(normalize_virtual_path(&source_path.into())),
        )
    }

    pub fn source_path(&self) -> Option<&str> {
        self.source_path.as_deref()
    }

    pub fn external_files(&self) -> &[AsepriteExternalFile] {
        &self.external_files
    }

    pub fn external_file(&self, id: u32) -> Option<&AsepriteExternalFile> {
        self.external_files.iter().find(|f| f.id == id)
    }

    fn parse_frames_limit(
        bytes: Vec<u8>,
        max_frames: Option<usize>,
        source_path: Option<String>,
    ) -> Result<Self, Error> {
        if bytes.len() < 128 {
            return Err(Error::InvalidHeader("file is smaller than 128-byte header"));
        }
        let magic = u16_le(&bytes, 4)?;
        if magic != FILE_MAGIC {
            return Err(Error::InvalidMagic(magic));
        }
        let frame_count = u16_le(&bytes, 6)? as usize;
        let width = u16_le(&bytes, 8)?;
        let height = u16_le(&bytes, 10)?;
        let color_depth = u16_le(&bytes, 12)?;
        if !matches!(color_depth, 32 | 16 | 8) {
            return Err(Error::UnsupportedColorDepth(color_depth));
        }
        if width == 0 || height == 0 || frame_count == 0 {
            return Err(Error::InvalidHeader(
                "width/height/frame count must be non-zero",
            ));
        }
        let canvas_pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(Error::ImageSizeOverflow)?;
        if canvas_pixels > MAX_DECODE_PIXELS {
            return Err(Error::UnsupportedFeature(format!(
                "canvas too large: {width}x{height}"
            )));
        }
        let _flags = u32_le(&bytes, 14)?;
        let transparent_index = bytes[28];
        let pixel_width = u16_le(&bytes, 30)?.max(1);
        let pixel_height = u16_le(&bytes, 32)?.max(1);

        let mut palette = [0u32; 256];
        for (i, p) in palette.iter_mut().enumerate() {
            let v = i as u8;
            *p = pack_rgba(v, v, v, 255);
        }

        let frames_to_parse = max_frames.map_or(frame_count, |limit| limit.min(frame_count));
        let mut layers = Vec::new();
        let mut frames = Vec::with_capacity(frame_count);
        let mut tags = Vec::new();
        let mut slices = Vec::new();
        let mut tilesets = Vec::new();
        let mut external_files = Vec::new();

        let mut offset = 128usize;
        for _frame_index in 0..frames_to_parse {
            if offset + 16 > bytes.len() {
                return Err(Error::UnexpectedEof("frame header"));
            }
            let frame_bytes = u32_le(&bytes, offset)? as usize;
            if u16_le(&bytes, offset + 4)? != FRAME_MAGIC {
                return Err(Error::InvalidChunk("frame magic mismatch"));
            }
            let old_chunk_count = u16_le(&bytes, offset + 6)? as usize;
            let duration_ms = u16_le(&bytes, offset + 8)?;
            let new_chunk_count = u32_le(&bytes, offset + 12)? as usize;
            let chunk_count = if new_chunk_count != 0 {
                new_chunk_count
            } else {
                old_chunk_count
            };
            let frame_end = offset
                .checked_add(frame_bytes.max(16))
                .ok_or(Error::InvalidChunk("frame size overflow"))?;
            if frame_end > bytes.len() {
                return Err(Error::UnexpectedEof("frame data"));
            }

            let mut cels = Vec::new();
            let mut at = offset + 16;
            for _ in 0..chunk_count {
                if at + 6 > frame_end {
                    return Err(Error::UnexpectedEof("chunk header"));
                }
                let chunk_size = u32_le(&bytes, at)? as usize;
                let chunk_type = u16_le(&bytes, at + 4)?;
                let chunk_end = at
                    .checked_add(chunk_size.max(6))
                    .ok_or(Error::InvalidChunk("chunk size overflow"))?;
                if chunk_end > frame_end {
                    return Err(Error::UnexpectedEof("chunk data"));
                }
                let body = at + 6;
                match chunk_type {
                    CHUNK_LAYER => read_layer(&bytes, body, chunk_end, &mut layers)?,
                    CHUNK_CEL => read_cel(&bytes, body, chunk_end, &mut cels)?,
                    CHUNK_TAGS => read_tags(&bytes, body, chunk_end, &mut tags)?,
                    CHUNK_PALETTE => read_palette(&bytes, body, chunk_end, &mut palette)?,
                    CHUNK_OLD_PALETTE_1 | CHUNK_OLD_PALETTE_2 => {
                        read_old_palette(&bytes, body, chunk_end, &mut palette)?
                    }
                    CHUNK_SLICE => read_slice(&bytes, body, chunk_end, &mut slices)?,
                    CHUNK_TILESET => read_tileset(&bytes, body, chunk_end, &mut tilesets)?,
                    CHUNK_EXTERNAL_FILES => {
                        read_external_files(&bytes, body, chunk_end, &mut external_files)?
                    }
                    CHUNK_CEL_EXTRA | CHUNK_COLOR_PROFILE | CHUNK_USER_DATA => {}
                    _ => {}
                }
                at = chunk_end;
            }

            frames.push(AsepriteFrame { duration_ms, cels });
            offset = frame_end;
        }

        for tag in &mut tags {
            let max = (frame_count - 1) as u16;
            tag.from_frame = tag.from_frame.min(max);
            tag.to_frame = tag.to_frame.min(max);
        }

        Ok(Self {
            source_path,
            bytes,
            width,
            height,
            color_depth,
            transparent_index,
            palette,
            layers,
            frames,
            tags,
            slices,
            tilesets,
            external_files,
            pixel_ratio: (pixel_width, pixel_height),
        })
    }

    pub fn width(&self) -> u32 {
        self.width as u32
    }
    pub fn height(&self) -> u32 {
        self.height as u32
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width(), self.height())
    }
    pub fn color_depth(&self) -> u16 {
        self.color_depth
    }
    pub fn pixel_ratio(&self) -> (u16, u16) {
        self.pixel_ratio
    }
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }
    pub fn frames(&self) -> &[AsepriteFrame] {
        &self.frames
    }
    pub fn tags(&self) -> &[AsepriteTag] {
        &self.tags
    }
    pub fn slices(&self) -> &[AsepriteSlice] {
        &self.slices
    }
    pub fn layers(&self) -> &[AsepriteLayer] {
        &self.layers
    }

    pub fn tilesets(&self) -> &[AsepriteTileset] {
        &self.tilesets
    }

    pub fn tileset(&self, index: usize) -> Option<&AsepriteTileset> {
        self.tilesets.get(index)
    }

    pub fn tileset_by_id(&self, id: u32) -> Option<&AsepriteTileset> {
        self.tilesets.iter().find(|t| t.id == id)
    }

    pub fn decode_tileset(&self, index: usize) -> Result<Option<RgbaImage>, Error> {
        let Some(ts) = self.tilesets.get(index) else {
            return Ok(None);
        };
        self.decode_tileset_image(ts)
    }

    /// Decodes a tileset sheet by index, resolving file-linked external `.aseprite` tilesets
    /// via `resolve_bytes` (normalizing relative paths against [`Self::source_path`]).
    pub fn decode_tileset_with_resolver<E: std::fmt::Display>(
        &self,
        index: usize,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Option<RgbaImage>, Error> {
        let Some(ts) = self.tilesets.get(index) else {
            return Ok(None);
        };
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        let mut opt: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>> = Some(&mut adapter);
        self.decode_tileset_image_with(ts, &mut opt, 0)
    }

    pub fn frame_duration_ms(&self, frame: usize) -> Option<u16> {
        self.frames.get(frame).map(|f| f.duration_ms)
    }

    pub fn frame_duration_seconds(&self, frame: usize) -> Option<f32> {
        self.frame_duration_ms(frame).map(|ms| ms as f32 / 1000.0)
    }

    pub fn tag(&self, name: &str) -> Option<&AsepriteTag> {
        self.tags.iter().find(|t| t.name == name)
    }

    pub fn top_level_layers(&self) -> impl Iterator<Item = &AsepriteLayer> {
        self.layers
            .iter()
            .filter(|l| l.child_level == 0 && !l.is_tilemap)
    }

    pub fn has_layer(&self, name: &str) -> bool {
        self.layers
            .iter()
            .any(|l| l.child_level == 0 && !l.is_tilemap && l.name == name)
    }

    pub fn render_frame(&self, frame: usize) -> Result<RgbaImage, Error> {
        self.render_frame_internal_with(frame, None, &mut None, &mut TilesetSheetCache::default())
    }

    pub fn render_frame_layer(&self, frame: usize, layer_name: &str) -> Result<RgbaImage, Error> {
        let included = self.layer_mask_by_name(layer_name)?;
        self.render_frame_internal_with(
            frame,
            Some(&included),
            &mut None,
            &mut TilesetSheetCache::default(),
        )
    }

    pub fn render_frame_with_tilemaps(&self, frame: usize) -> Result<RgbaImage, Error> {
        self.render_frame_internal_with(frame, None, &mut None, &mut TilesetSheetCache::default())
    }

    /// Renders `frame`, loading any external file-linked tilesets through `resolve_bytes`.
    pub fn render_frame_with_resolver<E: std::fmt::Display>(
        &self,
        frame: usize,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<RgbaImage, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        self.render_frame_internal_with(
            frame,
            None,
            &mut Some(&mut adapter),
            &mut TilesetSheetCache::default(),
        )
    }

    /// Renders every frame, loading each file-linked tileset through `resolve_bytes` once.
    pub fn render_frames_with_resolver<E: std::fmt::Display>(
        &self,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<Vec<RgbaImage>, Error> {
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        let mut cache = TilesetSheetCache::default();
        let mut frames = Vec::with_capacity(self.frames.len());
        for frame in 0..self.frames.len() {
            frames.push(self.render_frame_internal_with(
                frame,
                None,
                &mut Some(&mut adapter),
                &mut cache,
            )?);
        }
        Ok(frames)
    }

    /// Renders `frame` (optionally one layer) sharing `cache` with other renders of this file.
    pub(crate) fn render_frame_cached(
        &self,
        frame: usize,
        layer_name: Option<&str>,
        resolver: &mut ByteResolver<'_>,
        cache: &mut TilesetSheetCache,
    ) -> Result<RgbaImage, Error> {
        let included = match layer_name {
            Some(name) => Some(self.layer_mask_by_name(name)?),
            None => None,
        };
        self.render_frame_internal_with(frame, included.as_ref(), resolver, cache)
    }

    /// Renders `frame` for `layer_name`, resolving external file-linked tilesets via `resolve_bytes`.
    pub fn render_frame_layer_with_resolver<E: std::fmt::Display>(
        &self,
        frame: usize,
        layer_name: &str,
        mut resolve_bytes: impl FnMut(&str) -> Result<Vec<u8>, E>,
    ) -> Result<RgbaImage, Error> {
        let included = self.layer_mask_by_name(layer_name)?;
        let mut adapter = |path: &str| resolve_bytes(path).map_err(|e| e.to_string());
        self.render_frame_internal_with(
            frame,
            Some(&included),
            &mut Some(&mut adapter),
            &mut TilesetSheetCache::default(),
        )
    }

    fn layer_mask_by_name(
        &self,
        layer_name: &str,
    ) -> Result<std::collections::HashSet<usize>, Error> {
        let index = self
            .layers
            .iter()
            .position(|l| l.child_level == 0 && l.name == layer_name)
            .or_else(|| self.layers.iter().position(|l| l.name == layer_name))
            .ok_or(Error::InvalidChunk("requested layer not found"))?;
        let mut included = std::collections::HashSet::new();
        included.insert(index);
        if self.layers[index].is_group {
            let depth = self.layers[index].child_level;
            let mut hidden_depth: Option<u16> = None;
            for (i, layer) in self.layers.iter().enumerate().skip(index + 1) {
                if layer.child_level <= depth {
                    break;
                }
                if let Some(hd) = hidden_depth {
                    if layer.child_level <= hd {
                        hidden_depth = None;
                    } else {
                        continue;
                    }
                }
                if !layer.own_visible {
                    if layer.is_group {
                        hidden_depth = Some(layer.child_level);
                    }
                    continue;
                }
                included.insert(i);
            }
        }
        Ok(included)
    }

    fn render_frame_internal_with(
        &self,
        frame_index: usize,
        only: Option<&std::collections::HashSet<usize>>,
        resolver: &mut ByteResolver<'_>,
        cache: &mut TilesetSheetCache,
    ) -> Result<RgbaImage, Error> {
        let frame = self
            .frames
            .get(frame_index)
            .ok_or(Error::InvalidChunk("frame index out of range"))?;
        let mut canvas = RgbaImage::clear(self.width as u32, self.height as u32)?;

        for layer_index in 0..self.layers.len() {
            let Some(layer) = self.layers.get(layer_index) else {
                continue;
            };
            if layer.is_group {
                continue;
            }
            let include = match only {
                Some(set) => set.contains(&layer_index),
                None => layer.visible,
            };
            if !include {
                continue;
            }

            if let Some(cel) = frame.cels.iter().find(|c| c.layer_index == layer_index) {
                let Some((src, x, y, opacity)) =
                    self.resolve_cel_with(frame_index, cel, layer, resolver, cache)?
                else {
                    continue;
                };
                composite(&mut canvas, &src, x, y, opacity, layer.blend_mode);
            }
        }

        Ok(canvas)
    }

    fn resolve_cel_with(
        &self,
        _frame_index: usize,
        cel: &AsepriteCel,
        layer: &AsepriteLayer,
        resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
        cache: &mut TilesetSheetCache,
    ) -> Result<Option<(RgbaImage, i32, i32, u8)>, Error> {
        let opacity = ((cel.opacity as u16) * (layer.opacity as u16) / 255) as u8;
        match cel.kind {
            CEL_LINKED => {
                let linked = cel
                    .linked_frame
                    .ok_or(Error::InvalidChunk("linked cel missing frame"))?
                    as usize;
                let src_frame = self
                    .frames
                    .get(linked)
                    .ok_or(Error::InvalidChunk("linked cel frame out of range"))?;
                let Some(src) = src_frame
                    .cels
                    .iter()
                    .find(|c| c.layer_index == cel.layer_index && c.kind != CEL_LINKED)
                else {
                    return Ok(None);
                };
                let image = match src.kind {
                    CEL_COMPRESSED_TILEMAP => {
                        self.decode_tilemap_cel_with(src, layer, resolver, cache)?
                    }
                    _ => self.decode_cel_pixels(src, layer.is_background)?,
                };
                Ok(Some((image, src.x as i32, src.y as i32, opacity)))
            }
            CEL_RAW | CEL_COMPRESSED => {
                let image = self.decode_cel_pixels(cel, layer.is_background)?;
                Ok(Some((image, cel.x as i32, cel.y as i32, opacity)))
            }
            CEL_COMPRESSED_TILEMAP => {
                let image = self.decode_tilemap_cel_with(cel, layer, resolver, cache)?;
                Ok(Some((image, cel.x as i32, cel.y as i32, opacity)))
            }
            other => Err(Error::UnsupportedFeature(format!("cel type {other}"))),
        }
    }

    fn decode_tileset_image(&self, tileset: &AsepriteTileset) -> Result<Option<RgbaImage>, Error> {
        let mut no_resolver: Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>> = None;
        self.decode_tileset_image_with(tileset, &mut no_resolver, 0)
    }

    fn decode_tileset_image_with(
        &self,
        tileset: &AsepriteTileset,
        resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
        depth: usize,
    ) -> Result<Option<RgbaImage>, Error> {
        if tileset.has_embedded_tiles() {
            if tileset.tile_count == 0 || tileset.tile_width == 0 || tileset.tile_height == 0 {
                return Ok(None);
            }
            let tile_w = tileset.tile_width as usize;
            let tile_h = tileset.tile_height as usize;
            let sheet_h = tile_h
                .checked_mul(tileset.tile_count as usize)
                .ok_or(Error::ImageSizeOverflow)?;
            let total_pixels = tile_w
                .checked_mul(sheet_h)
                .ok_or(Error::ImageSizeOverflow)?;
            if total_pixels > MAX_DECODE_PIXELS {
                return Err(Error::UnsupportedFeature(format!(
                    "tileset too large: {tile_w}x{sheet_h}"
                )));
            }
            let bytes_per_pixel = (self.color_depth / 8) as usize;
            let expected = total_pixels
                .checked_mul(bytes_per_pixel)
                .ok_or(Error::ImageSizeOverflow)?;
            let end = tileset
                .data_offset
                .checked_add(tileset.data_len)
                .ok_or(Error::InvalidChunk("tileset data overflow"))?;
            if end > self.bytes.len() {
                return Err(Error::UnexpectedEof("tileset data"));
            }
            let raw = decompress_zlib_exact(
                &self.bytes[tileset.data_offset..end],
                expected,
                "compressed tileset exceeds expected size",
            )?;
            let pixels = self.raw_to_rgba(&raw, total_pixels, false)?;
            let sheet = RgbaImage::new(tileset.tile_width as u32, sheet_h as u32, pixels)?;
            return Ok(Some(sheet));
        }

        if tileset.is_external() && depth < 4 {
            let Some(file_id) = tileset.external_file_id else {
                return Ok(None);
            };
            let Some(ext) = self.external_file(file_id) else {
                return Ok(None);
            };
            let resolved_path = match self.source_path.as_deref() {
                Some(src) => join_virtual_path(parent_virtual_path(src), &ext.path),
                None => normalize_virtual_path(&ext.path),
            };
            let ext_bytes = if let Some(cb) = resolver.as_deref_mut() {
                cb(&resolved_path).map_err(|e| Error::Io(format!("{resolved_path}: {e}")))?
            } else {
                return Ok(None);
            };
            let ext_doc = Self::parse_at(ext_bytes, resolved_path)?;
            let target_ts = tileset
                .external_tileset_id
                .and_then(|id| ext_doc.tileset_by_id(id))
                .or_else(|| {
                    tileset
                        .external_tileset_id
                        .and_then(|idx| ext_doc.tileset(idx as usize))
                })
                .or_else(|| ext_doc.tileset(0));
            if let Some(ts) = target_ts {
                return ext_doc.decode_tileset_image_with(ts, resolver, depth + 1);
            }
        }

        Ok(None)
    }

    fn decode_tilemap_cel_with(
        &self,
        cel: &AsepriteCel,
        layer: &AsepriteLayer,
        resolver: &mut Option<&mut dyn FnMut(&str) -> Result<Vec<u8>, String>>,
        cache: &mut TilesetSheetCache,
    ) -> Result<RgbaImage, Error> {
        let tm = cel
            .tilemap
            .ok_or(Error::InvalidChunk("tilemap cel missing header"))?;
        let ts_idx = layer
            .tileset_index
            .ok_or(Error::InvalidChunk("tilemap layer missing tileset index"))?;
        let tileset = self
            .tilesets
            .get(ts_idx as usize)
            .or_else(|| self.tileset_by_id(ts_idx))
            .ok_or(Error::InvalidChunk("tilemap tileset not found"))?;
        let tw = tileset.tile_width as usize;
        let th = tileset.tile_height as usize;
        let map_w = cel.width as usize;
        let map_h = cel.height as usize;
        if tw == 0 || th == 0 || map_w == 0 || map_h == 0 {
            return RgbaImage::clear((map_w * tw).max(1) as u32, (map_h * th).max(1) as u32);
        }
        let out_w = map_w.checked_mul(tw).ok_or(Error::ImageSizeOverflow)?;
        let out_h = map_h.checked_mul(th).ok_or(Error::ImageSizeOverflow)?;
        let out_pixels = out_w.checked_mul(out_h).ok_or(Error::ImageSizeOverflow)?;
        if out_pixels > MAX_DECODE_PIXELS {
            return Err(Error::UnsupportedFeature(format!(
                "tilemap cel too large: {out_w}x{out_h}"
            )));
        }

        if !cache.sheets.contains_key(&tileset.id) {
            let decoded = self.decode_tileset_image_with(tileset, resolver, 0)?;
            cache.sheets.insert(tileset.id, decoded);
        }
        let Some(sheet) = cache.sheets.get(&tileset.id).and_then(Option::as_ref) else {
            return RgbaImage::clear(out_w as u32, out_h as u32);
        };

        let bytes_per_tile = match tm.bits_per_tile {
            8 => 1usize,
            16 => 2usize,
            32 => 4usize,
            other => {
                return Err(Error::UnsupportedFeature(format!(
                    "unsupported tilemap bits_per_tile: {other}"
                )));
            }
        };
        let tile_cells = map_w.checked_mul(map_h).ok_or(Error::ImageSizeOverflow)?;
        let expected = tile_cells
            .checked_mul(bytes_per_tile)
            .ok_or(Error::ImageSizeOverflow)?;
        let end = cel
            .data_offset
            .checked_add(cel.data_len)
            .ok_or(Error::InvalidChunk("tilemap data overflow"))?;
        if end > self.bytes.len() {
            return Err(Error::UnexpectedEof("compressed tilemap cel"));
        }
        let raw = decompress_zlib_exact(
            &self.bytes[cel.data_offset..end],
            expected,
            "compressed tilemap cel exceeds expected size",
        )?;

        let mut out = RgbaImage::clear(out_w as u32, out_h as u32)?;
        let id_shift = if tm.tile_id_mask != 0 {
            tm.tile_id_mask.trailing_zeros()
        } else {
            0
        };

        for row in 0..map_h {
            for col in 0..map_w {
                let idx = (row * map_w + col) * bytes_per_tile;
                let entry = match bytes_per_tile {
                    1 => raw.get(idx).copied().unwrap_or(0) as u32,
                    2 => u16_le(&raw, idx).unwrap_or(0) as u32,
                    _ => u32_le(&raw, idx).unwrap_or(0),
                };
                let tile_id = if tm.tile_id_mask != 0 {
                    (entry & tm.tile_id_mask) >> id_shift
                } else {
                    entry
                };
                if (tile_id == 0 && tileset.zero_is_empty()) || tile_id >= tileset.tile_count {
                    continue;
                }
                let x_flip = tm.x_flip_mask != 0 && (entry & tm.x_flip_mask) != 0;
                let y_flip = tm.y_flip_mask != 0 && (entry & tm.y_flip_mask) != 0;
                let rot90 = tm.rot90_mask != 0 && (entry & tm.rot90_mask) != 0;

                let tile_y_base = tile_id as usize * th;
                for py in 0..th {
                    for px in 0..tw {
                        let fx = if x_flip { tw - 1 - px } else { px };
                        let fy = if y_flip { th - 1 - py } else { py };
                        let (sx, sy) = if rot90 {
                            (fy, th.saturating_sub(1).saturating_sub(fx))
                        } else {
                            (fx, fy)
                        };
                        if sx >= tw || sy >= th {
                            continue;
                        }
                        if let Some(rgba) = sheet.pixel(sx as u32, (tile_y_base + sy) as u32) {
                            let dx = col * tw + px;
                            let dy = row * th + py;
                            let di = (dy * out_w + dx) * 4;
                            out.pixels[di..di + 4].copy_from_slice(&rgba);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    fn decode_cel_pixels(
        &self,
        cel: &AsepriteCel,
        is_background: bool,
    ) -> Result<RgbaImage, Error> {
        let width = cel.width as usize;
        let height = cel.height as usize;
        let pixel_count = width.checked_mul(height).ok_or(Error::ImageSizeOverflow)?;
        if pixel_count > MAX_DECODE_PIXELS {
            return Err(Error::UnsupportedFeature(format!(
                "cel too large: {width}x{height}"
            )));
        }
        let bytes_per_pixel = (self.color_depth / 8) as usize;
        let expected = pixel_count
            .checked_mul(bytes_per_pixel)
            .ok_or(Error::ImageSizeOverflow)?;

        let raw = match cel.kind {
            CEL_RAW => {
                let end = cel
                    .data_offset
                    .checked_add(expected)
                    .ok_or(Error::InvalidChunk("cel data overflow"))?;
                if end > self.bytes.len() {
                    return Err(Error::UnexpectedEof("raw cel"));
                }
                self.bytes[cel.data_offset..end].to_vec()
            }
            CEL_COMPRESSED => {
                let end = cel
                    .data_offset
                    .checked_add(cel.data_len)
                    .ok_or(Error::InvalidChunk("cel data overflow"))?;
                if end > self.bytes.len() {
                    return Err(Error::UnexpectedEof("compressed cel"));
                }
                decompress_zlib_exact(
                    &self.bytes[cel.data_offset..end],
                    expected,
                    "compressed cel exceeds expected size",
                )?
            }
            CEL_LINKED => return Err(Error::InvalidChunk("linked cel decoded directly")),
            _ => return Err(Error::UnsupportedFeature(format!("cel type {}", cel.kind))),
        };

        let pixels = self.raw_to_rgba(&raw, pixel_count, is_background)?;
        RgbaImage::new(cel.width as u32, cel.height as u32, pixels)
    }

    fn raw_to_rgba(
        &self,
        raw: &[u8],
        pixel_count: usize,
        is_background: bool,
    ) -> Result<Vec<u8>, Error> {
        let mut pixels = vec![0u8; pixel_count * 4];
        match self.color_depth {
            32 => {
                let copy_len = raw.len().min(pixels.len());
                pixels[..copy_len].copy_from_slice(&raw[..copy_len]);
            }
            16 => {
                for i in 0..pixel_count {
                    let v = raw.get(i * 2).copied().unwrap_or(0);
                    let a = if is_background {
                        255
                    } else {
                        raw.get(i * 2 + 1).copied().unwrap_or(0)
                    };
                    let o = i * 4;
                    pixels[o] = v;
                    pixels[o + 1] = v;
                    pixels[o + 2] = v;
                    pixels[o + 3] = a;
                }
            }
            8 => {
                for i in 0..pixel_count {
                    let index = raw.get(i).copied().unwrap_or(self.transparent_index);
                    let packed = if !is_background && index == self.transparent_index {
                        0
                    } else {
                        let c = self.palette[index as usize];
                        if is_background && (c & 0xFF) == 0 {
                            (c & !0xFF) | 0xFF
                        } else {
                            c
                        }
                    };
                    let o = i * 4;
                    pixels[o] = ((packed >> 24) & 0xFF) as u8;
                    pixels[o + 1] = ((packed >> 16) & 0xFF) as u8;
                    pixels[o + 2] = ((packed >> 8) & 0xFF) as u8;
                    pixels[o + 3] = (packed & 0xFF) as u8;
                }
            }
            _ => return Err(Error::UnsupportedColorDepth(self.color_depth)),
        }
        Ok(pixels)
    }

    pub fn to_sprite_sheet(&self, name: impl Into<String>) -> Result<crate::SpriteSheet, Error> {
        crate::SpriteSheet::from_aseprite(name, self)
    }

    pub fn pixels_rgba8(&self, frame: usize) -> Result<Vec<u8>, Error> {
        Ok(self.render_frame(frame)?.pixels)
    }

    pub fn palette_color(&self, index: u8) -> Color {
        let p = self.palette[index as usize];
        Color::rgba8(
            ((p >> 24) & 0xFF) as u8,
            ((p >> 16) & 0xFF) as u8,
            ((p >> 8) & 0xFF) as u8,
            (p & 0xFF) as u8,
        )
    }
}

fn read_layer(
    bytes: &[u8],
    at: usize,
    end: usize,
    layers: &mut Vec<AsepriteLayer>,
) -> Result<(), Error> {
    if end < at + 18 {
        return Err(Error::InvalidChunk("layer chunk too small"));
    }
    let flags = u16_le(bytes, at)?;
    let layer_type = u16_le(bytes, at + 2)?;
    let child_level = u16_le(bytes, at + 4)?;
    let blend_mode = AsepriteBlendMode::from_u16(u16_le(bytes, at + 10)?);
    let opacity = bytes[at + 12];
    let name_len = u16_le(bytes, at + 16)? as usize;
    let name_start = at + 18;
    let name_end = name_start + name_len;
    if name_end > end {
        return Err(Error::InvalidChunk("layer name out of bounds"));
    }
    let name = std::str::from_utf8(&bytes[name_start..name_end])
        .map_err(|_| Error::InvalidChunk("layer name is not utf-8"))?
        .to_owned();

    // Match C# visibility inheritance: a layer inside a hidden group is hidden.
    let own_visible = (flags & LAYER_VISIBLE) != 0;
    let mut visible = own_visible;
    if visible {
        let mut current_depth = child_level;
        for parent in layers.iter().rev() {
            if parent.child_level < current_depth && parent.is_group {
                if !parent.visible {
                    visible = false;
                    break;
                }
                current_depth = parent.child_level;
                if current_depth == 0 {
                    break;
                }
            }
        }
    }

    let is_tilemap = layer_type == LAYER_TILEMAP;
    let tileset_index = if is_tilemap && name_end + 4 <= end {
        Some(u32_le(bytes, name_end)?)
    } else {
        None
    };

    layers.push(AsepriteLayer {
        name,
        visible,
        own_visible,
        is_group: layer_type == LAYER_GROUP,
        is_tilemap,
        is_background: (flags & LAYER_BACKGROUND) != 0,
        tileset_index,
        child_level,
        blend_mode,
        opacity,
    });
    Ok(())
}

fn decompress_zlib_exact(
    compressed: &[u8],
    expected: usize,
    overrun_msg: &'static str,
) -> Result<Vec<u8>, Error> {
    let mut decoder = ZlibDecoder::new(compressed).take((expected as u64) + 1);
    let mut out = vec![0u8; expected];
    let mut read_total = 0usize;
    while read_total < expected {
        let n = decoder
            .read(&mut out[read_total..])
            .map_err(|e| Error::Decompression(e.to_string()))?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    let mut extra = [0u8; 1];
    if decoder.read(&mut extra).unwrap_or(0) > 0 {
        return Err(Error::Decompression(overrun_msg.to_owned()));
    }
    Ok(out)
}

fn read_tileset(
    bytes: &[u8],
    at: usize,
    end: usize,
    out: &mut Vec<AsepriteTileset>,
) -> Result<(), Error> {
    if end < at + 34 {
        return Err(Error::InvalidChunk("tileset chunk too small"));
    }
    let id = u32_le(bytes, at)?;
    let flags = u32_le(bytes, at + 4)?;
    let tile_count = u32_le(bytes, at + 8)?;
    let tile_width = u16_le(bytes, at + 12)?;
    let tile_height = u16_le(bytes, at + 14)?;
    let base_index = i16_le(bytes, at + 16)?;
    let name_len = u16_le(bytes, at + 32)? as usize;
    let name_start = at + 34;
    let name_end = name_start + name_len;
    if name_end > end {
        return Err(Error::InvalidChunk("tileset name out of bounds"));
    }
    let name = std::str::from_utf8(&bytes[name_start..name_end])
        .map_err(|_| Error::InvalidChunk("tileset name is not utf-8"))?
        .to_owned();

    let mut pos = name_end;
    let mut external_file_id = None;
    let mut external_tileset_id = None;
    if (flags & TILESET_FLAG_EXTERNAL) != 0 {
        if pos + 8 > end {
            return Err(Error::InvalidChunk(
                "tileset external reference out of bounds",
            ));
        }
        external_file_id = Some(u32_le(bytes, pos)?);
        external_tileset_id = Some(u32_le(bytes, pos + 4)?);
        pos += 8;
    }

    let mut data_offset = 0;
    let mut data_len = 0;
    if (flags & TILESET_FLAG_EMBEDDED) != 0 {
        if pos + 4 > end {
            return Err(Error::InvalidChunk("tileset data length missing"));
        }
        let compressed_len = u32_le(bytes, pos)? as usize;
        pos += 4;
        if pos + compressed_len > end {
            return Err(Error::InvalidChunk("tileset compressed data out of bounds"));
        }
        data_offset = pos;
        data_len = compressed_len;
    }

    out.push(AsepriteTileset {
        id,
        flags,
        tile_count,
        tile_width,
        tile_height,
        base_index,
        name,
        external_file_id,
        external_tileset_id,
        data_offset,
        data_len,
    });
    Ok(())
}

fn read_cel(bytes: &[u8], at: usize, end: usize, cels: &mut Vec<AsepriteCel>) -> Result<(), Error> {
    if end < at + 16 {
        return Err(Error::InvalidChunk("cel chunk too small"));
    }
    let layer_index = u16_le(bytes, at)? as usize;
    let x = i16_le(bytes, at + 2)?;
    let y = i16_le(bytes, at + 4)?;
    let opacity = bytes[at + 6];
    let kind = u16_le(bytes, at + 7)?;
    let body = at + 16;
    match kind {
        CEL_RAW | CEL_COMPRESSED => {
            if end < body + 4 {
                return Err(Error::InvalidChunk("cel bounds missing"));
            }
            let width = u16_le(bytes, body)?;
            let height = u16_le(bytes, body + 2)?;
            let data_offset = body + 4;
            if data_offset > end {
                return Err(Error::InvalidChunk("cel data offset out of bounds"));
            }
            cels.push(AsepriteCel {
                layer_index,
                x,
                y,
                width,
                height,
                opacity,
                kind,
                data_offset,
                data_len: end - data_offset,
                linked_frame: None,
                tilemap: None,
            });
        }
        CEL_LINKED => {
            if end < body + 2 {
                return Err(Error::InvalidChunk("linked cel missing frame"));
            }
            let linked_frame = u16_le(bytes, body)?;
            cels.push(AsepriteCel {
                layer_index,
                x,
                y,
                width: 0,
                height: 0,
                opacity,
                kind,
                data_offset: 0,
                data_len: 0,
                linked_frame: Some(linked_frame),
                tilemap: None,
            });
        }
        CEL_COMPRESSED_TILEMAP => {
            if end < body + 32 {
                return Err(Error::InvalidChunk("tilemap cel header missing"));
            }
            let width = u16_le(bytes, body)?;
            let height = u16_le(bytes, body + 2)?;
            let bits_per_tile = u16_le(bytes, body + 4)?;
            let tile_id_mask = u32_le(bytes, body + 6)?;
            let x_flip_mask = u32_le(bytes, body + 10)?;
            let y_flip_mask = u32_le(bytes, body + 14)?;
            let rot90_mask = u32_le(bytes, body + 18)?;
            let data_offset = body + 32;
            cels.push(AsepriteCel {
                layer_index,
                x,
                y,
                width,
                height,
                opacity,
                kind,
                data_offset,
                data_len: end - data_offset,
                linked_frame: None,
                tilemap: Some(AsepriteTilemapCel {
                    bits_per_tile,
                    tile_id_mask,
                    x_flip_mask,
                    y_flip_mask,
                    rot90_mask,
                }),
            });
        }
        _ => {}
    }
    Ok(())
}

fn read_tags(bytes: &[u8], at: usize, end: usize, out: &mut Vec<AsepriteTag>) -> Result<(), Error> {
    if end < at + 10 {
        return Err(Error::InvalidChunk("tags chunk too small"));
    }
    let count = u16_le(bytes, at)? as usize;
    let mut p = at + 10;
    for _ in 0..count {
        if end < p + 19 {
            return Err(Error::InvalidChunk("tag entry truncated"));
        }
        let from_frame = u16_le(bytes, p)?;
        let to_frame = u16_le(bytes, p + 2)?;
        let direction = AsepriteTagDirection::from_u8(bytes[p + 4]);
        let repeat = u16_le(bytes, p + 5)?;
        let name_len = u16_le(bytes, p + 17)? as usize;
        let name_start = p + 19;
        let name_end = name_start + name_len;
        if name_end > end {
            return Err(Error::InvalidChunk("tag name out of bounds"));
        }
        let name = std::str::from_utf8(&bytes[name_start..name_end])
            .map_err(|_| Error::InvalidChunk("tag name is not utf-8"))?
            .to_owned();
        out.push(AsepriteTag {
            name,
            from_frame,
            to_frame,
            direction,
            repeat,
        });
        p = name_end;
    }
    Ok(())
}

fn read_palette(
    bytes: &[u8],
    at: usize,
    end: usize,
    palette: &mut [u32; 256],
) -> Result<(), Error> {
    if end < at + 20 {
        return Err(Error::InvalidChunk("palette chunk too small"));
    }
    let _size = u32_le(bytes, at)? as usize;
    let first = u32_le(bytes, at + 4)? as usize;
    let last = u32_le(bytes, at + 8)? as usize;
    let mut p = at + 20;
    for i in first..=last {
        if p + 6 > end {
            break;
        }
        let flags = u16_le(bytes, p)?;
        let r = bytes[p + 2];
        let g = bytes[p + 3];
        let b = bytes[p + 4];
        let a = bytes[p + 5];
        if i < 256 {
            palette[i] = pack_rgba(r, g, b, a);
        }
        p += 6;
        if (flags & 1) != 0 {
            if p + 2 > end {
                break;
            }
            let name_len = u16_le(bytes, p)? as usize;
            p += 2 + name_len;
        }
    }
    Ok(())
}

fn read_old_palette(
    bytes: &[u8],
    at: usize,
    end: usize,
    palette: &mut [u32; 256],
) -> Result<(), Error> {
    if end < at + 2 {
        return Err(Error::InvalidChunk("old palette chunk too small"));
    }
    let packets = u16_le(bytes, at)? as usize;
    let mut p = at + 2;
    let mut index: usize = 0;
    for _ in 0..packets {
        if p + 2 > end {
            break;
        }
        let skip = bytes[p] as usize;
        let mut count = bytes[p + 1] as usize;
        if count == 0 {
            count = 256;
        }
        p += 2;
        index = index.saturating_add(skip);
        for j in 0..count {
            if p + 3 > end {
                return Ok(());
            }
            if index + j < 256 {
                palette[index + j] = pack_rgba(bytes[p], bytes[p + 1], bytes[p + 2], 255);
            }
            p += 3;
        }
        index += count;
    }
    Ok(())
}

fn read_slice(
    bytes: &[u8],
    at: usize,
    end: usize,
    out: &mut Vec<AsepriteSlice>,
) -> Result<(), Error> {
    if end < at + 10 {
        return Err(Error::InvalidChunk("slice chunk too small"));
    }
    let key_count = u32_le(bytes, at)? as usize;
    let flags = u32_le(bytes, at + 4)?;
    let _reserved = u32_le(bytes, at + 8)?;
    let name_len = u16_le(bytes, at + 12)? as usize;
    let name_start = at + 14;
    let name_end = name_start + name_len;
    if name_end > end {
        return Err(Error::InvalidChunk("slice name out of bounds"));
    }
    let name = std::str::from_utf8(&bytes[name_start..name_end])
        .map_err(|_| Error::InvalidChunk("slice name is not utf-8"))?
        .to_owned();
    let mut p = name_end;
    // A damaged file can name any number, and each key takes 20 bytes.
    let mut keys = Vec::with_capacity(key_count.min(end.saturating_sub(p) / 20));
    for _ in 0..key_count {
        if p + 20 > end {
            return Err(Error::InvalidChunk("slice key truncated"));
        }
        let frame = u32_le(bytes, p)?;
        let x = i32_le(bytes, p + 4)?;
        let y = i32_le(bytes, p + 8)?;
        let width = u32_le(bytes, p + 12)?;
        let height = u32_le(bytes, p + 16)?;
        p += 20;
        let center = if (flags & 1) != 0 {
            if p + 16 > end {
                return Err(Error::InvalidChunk("slice center truncated"));
            }
            let cx = i32_le(bytes, p)?;
            let cy = i32_le(bytes, p + 4)?;
            let cw = u32_le(bytes, p + 8)?;
            let ch = u32_le(bytes, p + 12)?;
            p += 16;
            Some(RectI32 {
                x: cx,
                y: cy,
                width: cw,
                height: ch,
            })
        } else {
            None
        };
        let pivot = if (flags & 2) != 0 {
            if p + 8 > end {
                return Err(Error::InvalidChunk("slice pivot truncated"));
            }
            let px = i32_le(bytes, p)?;
            let py = i32_le(bytes, p + 4)?;
            p += 8;
            Some((px, py))
        } else {
            None
        };
        keys.push(AsepriteSliceKey {
            frame,
            bounds: RectI32 {
                x,
                y,
                width,
                height,
            },
            center,
            pivot,
        });
    }
    out.push(AsepriteSlice { name, keys });
    Ok(())
}

fn composite(
    canvas: &mut RgbaImage,
    src: &RgbaImage,
    x: i32,
    y: i32,
    opacity: u8,
    blend: AsepriteBlendMode,
) {
    for row in 0..src.height as i32 {
        let dy = y + row;
        if dy < 0 || dy >= canvas.height as i32 {
            continue;
        }
        for col in 0..src.width as i32 {
            let dx = x + col;
            if dx < 0 || dx >= canvas.width as i32 {
                continue;
            }
            let Some(src_px) = src.pixel(col as u32, row as u32) else {
                continue;
            };
            let di = (((dy as u32) * canvas.width + dx as u32) * 4) as usize;
            blend_pixel(&mut canvas.pixels[di..di + 4], src_px, opacity, blend);
        }
    }
}

fn blend_pixel(dst: &mut [u8], src: [u8; 4], opacity: u8, mode: AsepriteBlendMode) {
    let sa = (src[3] as u16 * opacity as u16 / 255) as u8;
    if sa == 0 {
        return;
    }
    let da = dst[3] as u16;
    if da == 0 {
        dst.copy_from_slice(&[src[0], src[1], src[2], sa]);
        return;
    }
    let mut blended = [src[0], src[1], src[2], sa];
    let s = [
        src[0] as f32 / 255.0,
        src[1] as f32 / 255.0,
        src[2] as f32 / 255.0,
    ];
    let d = [
        dst[0] as f32 / 255.0,
        dst[1] as f32 / 255.0,
        dst[2] as f32 / 255.0,
    ];
    let mut out = s;
    match mode {
        AsepriteBlendMode::Normal => {}
        AsepriteBlendMode::Multiply => out = [s[0] * d[0], s[1] * d[1], s[2] * d[2]],
        AsepriteBlendMode::Screen => {
            out = [
                1.0 - (1.0 - s[0]) * (1.0 - d[0]),
                1.0 - (1.0 - s[1]) * (1.0 - d[1]),
                1.0 - (1.0 - s[2]) * (1.0 - d[2]),
            ]
        }
        AsepriteBlendMode::Overlay => {
            out = [
                if d[0] < 0.5 {
                    2.0 * s[0] * d[0]
                } else {
                    1.0 - 2.0 * (1.0 - s[0]) * (1.0 - d[0])
                },
                if d[1] < 0.5 {
                    2.0 * s[1] * d[1]
                } else {
                    1.0 - 2.0 * (1.0 - s[1]) * (1.0 - d[1])
                },
                if d[2] < 0.5 {
                    2.0 * s[2] * d[2]
                } else {
                    1.0 - 2.0 * (1.0 - s[2]) * (1.0 - d[2])
                },
            ]
        }
        AsepriteBlendMode::Darken => out = [s[0].min(d[0]), s[1].min(d[1]), s[2].min(d[2])],
        AsepriteBlendMode::Lighten => out = [s[0].max(d[0]), s[1].max(d[1]), s[2].max(d[2])],
        AsepriteBlendMode::ColorDodge => {
            out = [
                if s[0] >= 1.0 {
                    1.0
                } else {
                    (d[0] / (1.0 - s[0])).min(1.0)
                },
                if s[1] >= 1.0 {
                    1.0
                } else {
                    (d[1] / (1.0 - s[1])).min(1.0)
                },
                if s[2] >= 1.0 {
                    1.0
                } else {
                    (d[2] / (1.0 - s[2])).min(1.0)
                },
            ]
        }
        AsepriteBlendMode::ColorBurn => {
            out = [
                if s[0] <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - d[0]) / s[0]).min(1.0)
                },
                if s[1] <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - d[1]) / s[1]).min(1.0)
                },
                if s[2] <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - d[2]) / s[2]).min(1.0)
                },
            ]
        }
        AsepriteBlendMode::HardLight => {
            out = [
                if s[0] < 0.5 {
                    2.0 * s[0] * d[0]
                } else {
                    1.0 - 2.0 * (1.0 - s[0]) * (1.0 - d[0])
                },
                if s[1] < 0.5 {
                    2.0 * s[1] * d[1]
                } else {
                    1.0 - 2.0 * (1.0 - s[1]) * (1.0 - d[1])
                },
                if s[2] < 0.5 {
                    2.0 * s[2] * d[2]
                } else {
                    1.0 - 2.0 * (1.0 - s[2]) * (1.0 - d[2])
                },
            ]
        }
        AsepriteBlendMode::SoftLight => {
            out = [
                soft_light(s[0], d[0]),
                soft_light(s[1], d[1]),
                soft_light(s[2], d[2]),
            ]
        }
        AsepriteBlendMode::Difference => {
            out = [
                (d[0] - s[0]).abs(),
                (d[1] - s[1]).abs(),
                (d[2] - s[2]).abs(),
            ]
        }
        AsepriteBlendMode::Exclusion => {
            out = [
                d[0] + s[0] - 2.0 * d[0] * s[0],
                d[1] + s[1] - 2.0 * d[1] * s[1],
                d[2] + s[2] - 2.0 * d[2] * s[2],
            ]
        }
        AsepriteBlendMode::Addition => {
            out = [
                (s[0] + d[0]).min(1.0),
                (s[1] + d[1]).min(1.0),
                (s[2] + d[2]).min(1.0),
            ]
        }
        AsepriteBlendMode::Subtract => {
            out = [
                (d[0] - s[0]).max(0.0),
                (d[1] - s[1]).max(0.0),
                (d[2] - s[2]).max(0.0),
            ]
        }
        AsepriteBlendMode::Divide => {
            out = [
                if s[0] <= 0.0 {
                    1.0
                } else {
                    (d[0] / s[0]).min(1.0)
                },
                if s[1] <= 0.0 {
                    1.0
                } else {
                    (d[1] / s[1]).min(1.0)
                },
                if s[2] <= 0.0 {
                    1.0
                } else {
                    (d[2] / s[2]).min(1.0)
                },
            ]
        }
        AsepriteBlendMode::Hue => out = set_lum(set_sat(s, sat(d)), lum(d)),
        AsepriteBlendMode::Saturation => out = set_lum(set_sat(d, sat(s)), lum(d)),
        AsepriteBlendMode::Color => out = set_lum(s, lum(d)),
        AsepriteBlendMode::Luminosity => out = set_lum(d, lum(s)),
        AsepriteBlendMode::Unknown(_) => {
            out = s;
        }
    }
    let da_f = da as f32 / 255.0;
    for i in 0..3 {
        let mixed = (1.0 - da_f) * s[i] + da_f * out[i];
        blended[i] = (mixed.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    let sa16 = blended[3] as u16;
    let out_a = sa16 + da * (255 - sa16) / 255;
    if out_a == 0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    for c in 0..3 {
        let v = (blended[c] as u16 * sa16 + dst[c] as u16 * da * (255 - sa16) / 255) / out_a;
        dst[c] = v as u8;
    }
    dst[3] = out_a as u8;
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn clip_color(mut c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    if n < 0.0 && l != n {
        let scale = l / (l - n);
        for v in &mut c {
            *v = l + (*v - l) * scale;
        }
    }
    if x > 1.0 && x != l {
        let scale = (1.0 - l) / (x - l);
        for v in &mut c {
            *v = l + (*v - l) * scale;
        }
    }
    c
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mut order = [0usize, 1, 2];
    order.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
    let (min_i, mid_i, max_i) = (order[0], order[1], order[2]);
    let mut out = [0.0f32; 3];
    if c[max_i] > c[min_i] {
        out[mid_i] = ((c[mid_i] - c[min_i]) * s) / (c[max_i] - c[min_i]);
        out[max_i] = s;
    }
    out
}

fn soft_light(s: f32, d: f32) -> f32 {
    if s <= 0.5 {
        d - (1.0 - 2.0 * s) * d * (1.0 - d)
    } else {
        let dd = if d <= 0.25 {
            ((16.0 * d - 12.0) * d + 4.0) * d
        } else {
            d.sqrt()
        };
        d + (2.0 * s - 1.0) * (dd - d)
    }
}

fn read_external_files(
    bytes: &[u8],
    at: usize,
    end: usize,
    out: &mut Vec<AsepriteExternalFile>,
) -> Result<(), Error> {
    if end < at + 12 {
        return Err(Error::InvalidChunk("external files chunk too small"));
    }
    let count = u32_le(bytes, at)? as usize;
    let mut p = at + 12;
    for _ in 0..count {
        if end < p + 14 {
            return Err(Error::InvalidChunk("external file entry truncated"));
        }
        let id = u32_le(bytes, p)?;
        let kind = AsepriteExternalFileKind::from_u8(bytes[p + 4]);
        let name_len = u16_le(bytes, p + 12)? as usize;
        let name_start = p + 14;
        let name_end = name_start + name_len;
        if name_end > end {
            return Err(Error::InvalidChunk("external file path out of bounds"));
        }
        let raw_path = std::str::from_utf8(&bytes[name_start..name_end])
            .map_err(|_| Error::InvalidChunk("external file path is not utf-8"))?;
        out.push(AsepriteExternalFile {
            id,
            kind,
            path: normalize_virtual_path(raw_path),
        });
        p = name_end;
    }
    Ok(())
}

/// Normalizes a virtual content path (`\` -> `/`, collapses `.` and `..`) without touching the OS filesystem.
#[must_use]
pub fn normalize_virtual_path(path: &str) -> String {
    let forward = path.replace('\\', "/");
    let mut prefix = String::new();
    let mut rest = forward.as_str();

    if let Some(colon) = rest.find(':')
        && colon == 1
        && rest.as_bytes()[0].is_ascii_alphabetic()
    {
        if rest[2..].starts_with('/') {
            prefix.push_str(&rest[..3]);
            rest = &rest[3..];
        } else {
            prefix.push_str(&rest[..2]);
            rest = &rest[2..];
        }
    } else if let Some(stripped) = rest.strip_prefix('/') {
        prefix.push('/');
        rest = stripped;
    }

    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(stack.last(), Some(&last) if last != "..") {
                    stack.pop();
                } else if prefix.is_empty() {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }

    let joined = stack.join("/");
    if prefix.is_empty() {
        joined
    } else {
        format!("{prefix}{joined}")
    }
}

/// Returns the normalized virtual parent directory of `path` (or `""` if top-level).
#[must_use]
pub fn parent_virtual_path(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(idx) => &trimmed[..idx],
        None => "",
    }
}

/// Resolves `rel` against a virtual content `base_dir`, collapsing `..` cleanly.
#[must_use]
pub fn join_virtual_path(base_dir: &str, rel: &str) -> String {
    let rel_f = rel.replace('\\', "/");
    let is_abs = rel_f.starts_with('/')
        || (rel_f.len() >= 2
            && rel_f.as_bytes()[1] == b':'
            && rel_f.as_bytes()[0].is_ascii_alphabetic());
    if is_abs || base_dir.is_empty() || base_dir == "." {
        normalize_virtual_path(&rel_f)
    } else {
        let base_norm = normalize_virtual_path(base_dir);
        if base_norm.is_empty() {
            normalize_virtual_path(&rel_f)
        } else {
            normalize_virtual_path(&format!("{base_norm}/{rel_f}"))
        }
    }
}

fn pack_rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
    ((r as u32) << 24) | ((g as u32) << 16) | ((b as u32) << 8) | (a as u32)
}

fn u16_le(bytes: &[u8], at: usize) -> Result<u16, Error> {
    let s = bytes.get(at..at + 2).ok_or(Error::UnexpectedEof("u16"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}
fn u32_le(bytes: &[u8], at: usize) -> Result<u32, Error> {
    let s = bytes.get(at..at + 4).ok_or(Error::UnexpectedEof("u32"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn i16_le(bytes: &[u8], at: usize) -> Result<i16, Error> {
    Ok(u16_le(bytes, at)? as i16)
}
fn i32_le(bytes: &[u8], at: usize) -> Result<i32, Error> {
    Ok(u32_le(bytes, at)? as i32)
}
