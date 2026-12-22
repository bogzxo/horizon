//! CPU sprite/atlas utilities for Horizon.
//!
//! This crate handles Aseprite import, atlas packing, sprite-sheet metadata,
//! animation playback data, and nine-slice geometry. It intentionally contains no
//! renderer code and outputs raw RGBA8 pixels ready for upload by a caller.

mod aseprite;
mod atlas;
mod definition;
mod draw;
mod grid_sheet;
mod shrunk;
#[cfg(feature = "content")]
mod source;
mod spritesheet;

pub use aseprite::{
    AsepriteBlendMode, AsepriteCel, AsepriteExternalFile, AsepriteExternalFileKind, AsepriteFile,
    AsepriteFrame, AsepriteLayer, AsepritePreview, AsepriteSlice, AsepriteSliceKey, AsepriteTag,
    AsepriteTagDirection, AsepriteTilemapCel, AsepriteTileset, join_virtual_path,
    normalize_virtual_path, parent_virtual_path,
};
pub use atlas::{
    AtlasBuilder, AtlasImage, AtlasPage, AtlasPlacement, AtlasRecolour, AtlasRegion,
    AtlasSourcePlacement, PagedRegion, find_paged_region, key_for,
};
pub use definition::{AnimationDefinition, SpriteDefinition, SpriteSheetDefinition};
pub use draw::{
    AnimatedSprite, PagedAnimatedSprite, PagedSpriteAtlas, PagedSpriteDraw, SpriteAtlas,
    SpriteBatch, SpriteDraw, SpriteFlip, SpriteSnapshot, gpu_image_from_rgba, nine_slice_insets,
};
pub use grid_sheet::{
    GridAnimation, GridAnimationDefinition, GridAnimationManager, GridFrame, GridSheetDefinition,
    GridSpriteSheet, MissingAnimation, decode_grid_image, load_grid_sheet,
};
pub use spritesheet::{
    Animation, AnimationDirection, AnimationFrame, AnimationPlayback, NineSlice, PagedSprite,
    PagedSpriteFrame, PagedSpriteSheet, Sprite, SpriteFrame, SpriteSheet,
};

/// RGBA8 image pixels in row-major order, top-left origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, Error> {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::ImageSizeOverflow)?;
        if pixels.len() != expected {
            return Err(Error::InvalidPixelBuffer {
                width,
                height,
                len: pixels.len(),
                expected,
            });
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn clear(width: u32, height: u32) -> Result<Self, Error> {
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(Error::ImageSizeOverflow)?;
        Ok(Self {
            width,
            height,
            pixels: vec![0; len],
        })
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        Some([
            self.pixels[idx],
            self.pixels[idx + 1],
            self.pixels[idx + 2],
            self.pixels[idx + 3],
        ])
    }

    pub fn set_pixel(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        self.pixels[idx..idx + 4].copy_from_slice(&rgba);
    }

    pub fn blit(&mut self, src: &RgbaImage, dst_x: i32, dst_y: i32) {
        for y in 0..src.height as i32 {
            let dy = dst_y + y;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for x in 0..src.width as i32 {
                let dx = dst_x + x;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let Some(src_px) = src.pixel(x as u32, y as u32) else {
                    continue;
                };
                let di = (((dy as u32) * self.width + dx as u32) * 4) as usize;
                blend_normal(&mut self.pixels[di..di + 4], src_px, 255);
            }
        }
    }

    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self, Error> {
        if x.checked_add(width).is_none_or(|r| r > self.width)
            || y.checked_add(height).is_none_or(|b| b > self.height)
        {
            return Err(Error::CropOutOfBounds {
                x,
                y,
                width,
                height,
                src_width: self.width,
                src_height: self.height,
            });
        }
        let mut out = Self::clear(width, height)?;
        for row in 0..height {
            let src_start = (((y + row) * self.width + x) * 4) as usize;
            let dst_start = ((row * width) * 4) as usize;
            let len = (width * 4) as usize;
            out.pixels[dst_start..dst_start + len]
                .copy_from_slice(&self.pixels[src_start..src_start + len]);
        }
        Ok(out)
    }
}

fn blend_normal(dst: &mut [u8], src: [u8; 4], opacity: u8) {
    let sa = (src[3] as u16 * opacity as u16 / 255) as u8;
    if sa == 0 {
        return;
    }
    let sa = sa as u16;
    let da = dst[3] as u16;
    let out_a = sa + da * (255 - sa) / 255;
    if out_a == 0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    for c in 0..3 {
        let v = (src[c] as u16 * sa + dst[c] as u16 * da * (255 - sa) / 255) / out_a;
        dst[c] = v as u8;
    }
    dst[3] = out_a as u8;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidMagic(u16),
    UnsupportedColorDepth(u16),
    InvalidHeader(&'static str),
    UnexpectedEof(&'static str),
    InvalidChunk(&'static str),
    UnsupportedFeature(String),
    Decompression(String),
    ImageSizeOverflow,
    InvalidPixelBuffer {
        width: u32,
        height: u32,
        len: usize,
        expected: usize,
    },
    CropOutOfBounds {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        src_width: u32,
        src_height: u32,
    },
    AtlasFull {
        width: u32,
        height: u32,
    },
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::InvalidMagic(m) => write!(f, "not an Aseprite file (magic 0x{m:04X})"),
            Error::UnsupportedColorDepth(d) => write!(f, "unsupported Aseprite color depth: {d}"),
            Error::InvalidHeader(msg) => write!(f, "invalid Aseprite header: {msg}"),
            Error::UnexpectedEof(msg) => write!(f, "unexpected end of Aseprite data: {msg}"),
            Error::InvalidChunk(msg) => write!(f, "invalid Aseprite chunk: {msg}"),
            Error::UnsupportedFeature(msg) => write!(f, "unsupported Aseprite feature: {msg}"),
            Error::Decompression(msg) => write!(f, "failed to decompress Aseprite data: {msg}"),
            Error::ImageSizeOverflow => write!(f, "image size overflow"),
            Error::InvalidPixelBuffer {
                width,
                height,
                len,
                expected,
            } => write!(
                f,
                "invalid pixel buffer for {width}x{height}: got {len} bytes, expected {expected}"
            ),
            Error::CropOutOfBounds {
                x,
                y,
                width,
                height,
                src_width,
                src_height,
            } => write!(
                f,
                "crop {x},{y} {width}x{height} is outside {src_width}x{src_height} image"
            ),
            Error::AtlasFull { width, height } => {
                write!(f, "atlas {width}x{height} has no room for region")
            }
            Error::Io(msg) => write!(f, "i/o error: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Error::Io(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_core::Rect;
    use std::path::PathBuf;

    fn asset(path: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Horizon/Assets/uix")
            .join(path)
    }

    #[test]
    fn parses_real_aseprite_and_renders_frames() {
        let path = asset("dead_revolver/buttons.aseprite");
        let ase = AsepriteFile::open(&path).expect("dead_revolver/buttons.aseprite should parse");
        assert!(ase.width() > 0);
        assert!(ase.height() > 0);
        assert!(ase.frame_count() > 0);

        let frame0 = ase.render_frame(0).expect("frame 0 renders");
        assert_eq!(frame0.width, ase.width());
        assert_eq!(frame0.height, ase.height());
        assert_eq!(
            frame0.pixels.len(),
            (ase.width() * ase.height() * 4) as usize
        );
        assert!(
            frame0.pixels.iter().any(|&b| b != 0),
            "rendered frame should contain visible pixels"
        );

        // UI sprite-sheet assets may be single-frame/layer-based with no tags; tags are validated in synthetic tests.
    }

    #[test]
    fn renders_named_layer_from_real_asset() {
        let path = asset("dead_revolver/buttons.aseprite");
        let ase = AsepriteFile::open(&path).expect("parse");
        let layer = ase
            .top_level_layers()
            .next()
            .expect("at least one top-level layer");
        let img = ase
            .render_frame_layer(0, &layer.name)
            .expect("layer renders");
        assert_eq!(img.width, ase.width());
        assert_eq!(img.height, ase.height());
        assert_eq!(img.pixels.len(), (ase.width() * ase.height() * 4) as usize);
    }

    #[test]
    fn builds_sprite_sheet_and_atlas_from_real_asset() {
        let path = asset("dead_revolver/panels.aseprite");
        let ase = AsepriteFile::open(&path).expect("parse panels");
        let sheet = SpriteSheet::from_aseprite("panels", &ase).expect("sprite sheet");
        assert!(!sheet.sprites.is_empty());
        assert!(!sheet.animations.is_empty());
        assert!(sheet.page.width > 0);
        assert!(sheet.page.height > 0);
        assert_eq!(sheet.page.pixels.width, sheet.page.width);
        assert_eq!(sheet.page.pixels.height, sheet.page.height);
        assert_eq!(
            sheet.page.pixels.pixels.len(),
            (sheet.page.width * sheet.page.height * 4) as usize
        );
        for anim in &sheet.animations {
            assert!(
                !anim.frames.is_empty(),
                "animation {} has frames",
                anim.name
            );
            for frame in &anim.frames {
                assert!(frame.frame_index < ase.frame_count());
                assert!(frame.duration_seconds >= 0.0);
            }
        }
        assert!(!sheet.page.placements.is_empty());
    }

    #[test]
    fn atlas_packer_trims_and_reports_regions() {
        let mut pixels = vec![0u8; 8 * 8 * 4];
        for y in 4..6 {
            for x in 3..5 {
                let i = ((y * 8 + x) * 4) as usize;
                pixels[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let img = RgbaImage::new(8, 8, pixels).unwrap();
        let page = AtlasBuilder::new(64, 32)
            .trim(true)
            .padding(1)
            .build(vec![AtlasImage::new("r", img)])
            .unwrap();
        assert_eq!(page.placements.len(), 1);
        let r = page.placements[0].region;
        assert_eq!(r.frame_size, glam::Vec2::new(8.0, 8.0));
        assert_eq!(r.offset, glam::Vec2::new(3.0, 4.0));
        assert_eq!(r.size, glam::Vec2::new(2.0, 2.0));
        assert!(r.trimmed());
        let p = page
            .pixels
            .pixel(r.position.x as u32, r.position.y as u32)
            .unwrap();
        assert_eq!(p, [255, 0, 0, 255]);
    }

    #[test]
    fn nine_slice_geometry_splits_into_9_parts() {
        let nine = NineSlice::new(2.0, 3.0, 4.0, 5.0);
        let slices = nine.slices(
            Rect::new(10.0, 20.0, 100.0, 50.0),
            Rect::new(0.0, 0.0, 16.0, 16.0),
        );
        assert_eq!(slices[0].0, Rect::new(10.0, 20.0, 2.0, 3.0));
        assert_eq!(slices[0].1, Rect::new(0.0, 0.0, 2.0, 3.0));
        assert_eq!(slices[4].0, Rect::new(12.0, 23.0, 94.0, 42.0));
        assert_eq!(slices[4].1, Rect::new(2.0, 3.0, 10.0, 8.0));
        assert_eq!(slices[8].0, Rect::new(106.0, 65.0, 4.0, 5.0));
        assert_eq!(slices[8].1, Rect::new(12.0, 11.0, 4.0, 5.0));
    }

    #[test]
    fn animation_playback_advances_deterministically() {
        let anim = Animation {
            name: "test".into(),
            frames: vec![
                AnimationFrame {
                    frame_index: 10,
                    duration_seconds: 0.1,
                },
                AnimationFrame {
                    frame_index: 11,
                    duration_seconds: 0.2,
                },
            ],
            direction: AnimationDirection::Forward,
            repeat: 0,
        };
        let mut p = AnimationPlayback::new(&anim);
        assert_eq!(p.current_frame_index(), Some(10));
        p.advance(0.05);
        assert_eq!(p.current_frame_index(), Some(10));
        p.advance(0.05);
        assert_eq!(p.current_frame_index(), Some(11));
        p.advance(0.2);
        assert_eq!(p.current_frame_index(), Some(10));
        assert!(!p.is_finished());
    }

    #[test]
    fn parses_multiple_real_uix_assets() {
        let files = [
            "dead_revolver/cursors.aseprite",
            "adventure/art.aseprite",
            "kenney/art.aseprite",
            "scifi/art.aseprite",
        ];
        let mut found = 0;
        for rel in files {
            let path = asset(rel);
            if !path.exists() {
                continue;
            }
            found += 1;
            let ase = AsepriteFile::open(&path).unwrap_or_else(|e| panic!("{rel}: {e}"));
            let img = ase
                .render_frame(0)
                .unwrap_or_else(|e| panic!("{rel} frame0: {e}"));
            assert_eq!(img.pixels.len(), (img.width * img.height * 4) as usize);
            let sheet = SpriteSheet::from_aseprite(rel, &ase)
                .unwrap_or_else(|e| panic!("{rel} sheet: {e}"));
            assert!(!sheet.page.placements.is_empty());
        }
        assert!(found > 0, "no fixture files found; checked uix assets path");
    }

    #[test]
    fn real_asset_exposes_layers_and_palette() {
        let ase = AsepriteFile::open(asset("dead_revolver/buttons.aseprite")).expect("parse");
        let layers: Vec<_> = ase.top_level_layers().map(|l| l.name.clone()).collect();
        assert!(!layers.is_empty(), "expected top-level layers");
        // Layer render should differ from or equal full render but be valid.
        let full = ase.render_frame(0).unwrap();
        let layer = ase.render_frame_layer(0, &layers[0]).unwrap();
        assert_eq!(full.pixels.len(), layer.pixels.len());
        // Palette API is always safe.
        let c = ase.palette_color(0);
        assert!(c.r >= 0.0 && c.r <= 1.0);
    }

    #[test]
    fn rejects_invalid_magic() {
        let err = AsepriteFile::parse(vec![0u8; 128]).unwrap_err();
        match err {
            Error::InvalidMagic(_) => {}
            other => panic!("unexpected error: {other}"),
        }
    }
}
