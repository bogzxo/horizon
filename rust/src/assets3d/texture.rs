//! Pictures as the renderer's arrays want them: square, in one of four sizes, with all their mips.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{AssetPath, CookFailure, CookId, Mender, WearPart, WearRecipe};
use crate::render3d::api::CookedTexture;

/// The sizes the renderer has arrays for.
pub(super) const SIZES: [u32; 4] = [512, 1024, 2048, 4096];

/// Part of the cache keys of [`TextureKind::Holes`], whose mips keep their alpha coverage. Change it when they come out otherwise.
pub(super) const COVERAGE: &[u8] = b"coverage 2";

/// What the numbers of a picture mean, which decides how its mips are made and which array it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureKind {
    /// sRGB, for base colour and emission.
    Color,
    /// Directions, whose mips have to keep their length.
    Normal,
    /// Plain numbers, for occlusion, roughness and metallic.
    Data,
    /// sRGB for the base colour of leaves and of whatever else has holes where its alpha is low. What the picture has in the
    /// holes, which is black in many, never gets into the colour that is seen beside them.
    Holes,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextureSource {
    /// A `.png` or `.jpg`.
    File(AssetPath),
    /// The red channels of three pictures become one with occlusion in red, roughness in green and metallic in
    /// blue. An empty path stands for white, so that the material's own number counts.
    ///
    /// `normal` is the same as in [`Heights`](Self::Heights).
    Orm { occlusion: AssetPath, roughness: AssetPath, metallic: AssetPath, normal: AssetPath },
    /// The normals of the bumps in the red channel of a height map, brighter where it is higher. They are as steep as if the whole
    /// range were [`SLOPE_DEPTH`](Self::SLOPE_DEPTH) of the texture's width.
    Slopes(AssetPath),
    /// A picture with occlusion, roughness and metallic, and what else lies on the same surface.
    ///
    /// The red channel of `height` becomes its alpha, how high each spot of a layer of ground is. With one and without `orm`
    /// nothing is metal or in the shade.
    ///
    /// `normal` is the normal map of the same material. From afar its bumps are smaller than a pixel, and what they did to the
    /// light has to come from the roughness. [`Lost`] says where that is kept. An empty path stands for none.
    Heights { orm: AssetPath, height: AssetPath, normal: AssetPath },
    /// One of the others whose pictures hold 2 x 2 images each. It is cooked as they are, and a picture that can't be cut
    /// in the middle is refused.
    Variants(Box<TextureSource>),
    /// Scratches, rust and other wear, made from numbers. Only the masks of its effects are files.
    Wear { recipe: Arc<WearRecipe>, part: WearPart },
}

/// Where a cooked picture keeps how far the normals of a texel point apart. It is one less the root of what their mean lacks
/// to a length of 1, so 1 stands for a flat surface. The largest level always has 1, close by the normal map shows them itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lost {
    /// In alpha.
    Alpha,
    /// Alpha has heights, and the roughness in green is larger by it already.
    Roughness,
    /// Alpha has heights, and green has no roughness, so it is there.
    Green,
}

impl TextureSource {
    pub(crate) const SLOPE_DEPTH: f32 = 1.0 / 32.0;

    /// The source itself, whether its pictures hold several images or not.
    pub(super) fn whole(&self) -> &Self {
        match self {
            Self::Variants(source) => source.whole(),
            _ => self,
        }
    }

    /// `None` without a normal map.
    pub(crate) fn lost(&self) -> Option<Lost> {
        let (orm, height, normal) = match self.whole() {
            Self::Heights { orm, height, normal } => (orm, height, normal),
            Self::Orm { normal, .. } => return (!normal.is_empty()).then_some(Lost::Alpha),
            Self::File(_) | Self::Slopes(_) | Self::Variants(_) | Self::Wear { .. } => return None,
        };
        match (normal.is_empty(), height.is_empty(), orm.is_empty()) {
            (true, ..) => None,
            (false, true, _) => Some(Lost::Alpha),
            (false, false, false) => Some(Lost::Roughness),
            (false, false, true) => Some(Lost::Green),
        }
    }

    /// The picture for the surface of a material with these maps, `None` if it needs none.
    pub(crate) fn surface(orm: &AssetPath, height: &AssetPath, normal: &AssetPath) -> Option<Self> {
        match (orm.is_empty(), height.is_empty() && normal.is_empty()) {
            (true, true) => None,
            (false, true) => Some(Self::File(orm.clone())),
            _ => Some(Self::Heights { orm: orm.clone(), height: height.clone(), normal: normal.clone() }),
        }
    }
}

impl TextureSource {
    /// The pictures it is made of. The path of one that it does without is empty.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn files(&self) -> Vec<&AssetPath> {
        match self {
            Self::File(path) | Self::Slopes(path) => vec![path],
            Self::Orm { occlusion, roughness, metallic, normal } => vec![occlusion, roughness, metallic, normal],
            Self::Heights { orm, height, normal } => vec![orm, height, normal],
            Self::Variants(source) => source.files(),
            Self::Wear { recipe, .. } => recipe.masks().collect(),
        }
    }

    pub(crate) fn title(&self) -> String {
        match self {
            Self::File(path) => path.as_str().into(),
            Self::Slopes(path) => format!("{} (normals)", path.as_str()),
            Self::Orm { occlusion, roughness, metallic, .. } => {
                let named = [roughness, occlusion, metallic].into_iter().find(|path| !path.is_empty());
                format!("{} (occlusion, roughness, metallic)", named.map_or("white", AssetPath::as_str))
            }
            Self::Heights { orm, height, normal } => {
                let named = [orm, height, normal].into_iter().find(|path| !path.is_empty());
                let what = if height.is_empty() { "surface" } else { "with heights" };
                format!("{} ({what})", named.map_or("white", AssetPath::as_str))
            }
            Self::Variants(source) => source.title(),
            Self::Wear { recipe, part } => format!("wear of {} effects ({part:?})", recipe.effects.len()),
        }
    }
}

/// A cooked texture on the disk. Equal ids are equal textures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureFile {
    pub id: CookId,
    /// The picture it came from, for messages.
    pub name: Arc<str>,
    /// An ordinary PNG with the mips below each other, for a build to pack.
    pub file: PathBuf,
    /// Width and height of the largest mip.
    pub size: u32,
    pub kind: TextureKind,
    /// For when the file turns out to be damaged.
    pub mender: Mender,
}

/// Whether [`TextureFile::load_bc7`] can make blocks here. Telephones and browsers get their textures as they are.
pub const HAS_BC7: bool = cfg!(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")));

impl TextureFile {
    /// Reads all mips in BC7, or BC5 for a normal map, for a device that has them. The first time it makes them,
    /// which takes longer. Slow, so call it on a worker. Without [`HAS_BC7`] it is the same as [`load`](Self::load).
    pub fn load_bc7(&self) -> Result<CookedTexture, CookFailure> {
        self.load_bc7_from(self.size)
    }

    /// The same with the levels up to `largest` pixels only.
    pub fn load_bc7_from(&self, largest: u32) -> Result<CookedTexture, CookFailure> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        return super::blocks::load(self, largest);
        #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
        self.load_from(largest)
    }

    /// The file with every level in blocks. `None` as long as only the small ones are made, see
    /// [`load_bc7`](Self::load_bc7), or none can be made here.
    pub fn finished_blocks(&self) -> Option<PathBuf> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        return super::blocks::finished(self);
        #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
        None
    }

    /// Reads all mips, see [`load_from`](Self::load_from).
    pub fn load(&self) -> Result<CookedTexture, CookFailure> {
        self.load_from(self.size)
    }
}

/// The size nearest to the picture's longer side, counted in doublings.
pub(crate) fn size_for(width: u32, height: u32) -> u32 {
    let doublings = (width.max(height).max(1) as f32 / SIZES[0] as f32).log2().round();
    SIZES[(doublings.max(0.0) as usize).min(SIZES.len() - 1)]
}

#[cfg(target_arch = "wasm32")]
impl TextureFile {
    /// Nobody can wait for a file here, see [`fetch`](Self::fetch).
    pub fn load_from(&self, _largest: u32) -> Result<CookedTexture, CookFailure> {
        Err(CookFailure::NotBuilt)
    }

    /// Brings the levels up to `largest` over the network, in blocks or, for a device that can't read those, without.
    pub async fn fetch(&self, blocks: bool, largest: u32) -> Result<CookedTexture, CookFailure> {
        use super::levels::{checksums, ending, levels_of, unpacked, whole_from};
        let file = self.file.with_extension(ending(self.kind));
        let size = self.size.min(largest);
        let whole = whole_from(self.size) + checksums(self.size);
        let wanted = whole_from(size) + checksums(self.size);
        let failure = |why: &str| CookFailure::File { path: file.clone(), source: Arc::new(std::io::Error::other(why)) };
        // Bytes that were damaged on their way are worth another try.
        for anew in [false, true] {
            let part = super::kitchen::fetch(&file, (whole - wanted) as u64, wanted, anew).await?;
            if part.whole != whole as u64 {
                return Err(failure("mipmaps are missing"));
            }
            if let Some(levels) = levels_of(&part.bytes, self.kind, self.size, size) {
                return Ok(if blocks { levels } else { unpacked(&levels) });
            }
        }
        Err(failure("the file is damaged"))
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::{is_whole, keep_lost, mips, slopes, with_heights, write};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::Write;
    use std::path::Path;
    use std::sync::LazyLock;

    use fast_image_resize::images::TypedImage;
    use fast_image_resize::pixels::U16x4;
    use fast_image_resize::{FilterType, ImageView, ResizeAlg, ResizeOptions, Resizer};
    use image::codecs::png::{CompressionType, FilterType as Rows, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};

    use super::*;
    use crate::assets3d::cache::file_failure;
    use crate::render3d::api::TextureFormat3D;
    use crate::render3d::nanite::mesh3d::import::ImportedImage;

    /// Linear numbers. 16 bits are enough to give every sRGB value back as it was.
    type Picture = TypedImage<'static, U16x4>;

    fn to_linear(value: f32) -> f32 {
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    }

    fn to_srgb(value: f32) -> f32 {
        if value <= 0.003_130_8 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
    }

    static LINEAR: LazyLock<[u16; 256]> =
        LazyLock::new(|| std::array::from_fn(|i| (to_linear(i as f32 / 255.0) * 65535.0).round() as u16));
    static SRGB: LazyLock<Vec<u8>> =
        LazyLock::new(|| (0..=65535).map(|i| (to_srgb(i as f32 / 65535.0) * 255.0).round() as u8).collect());

    /// Every level down to one pixel, largest first. `check` can stop it between two.
    pub fn mips(
        image: &ImportedImage,
        size: u32,
        kind: TextureKind,
        check: &dyn Fn() -> Result<(), CookFailure>,
    ) -> Result<Vec<Vec<u8>>, CookFailure> {
        let failure = |e: &dyn std::fmt::Display| file_failure(Path::new(&image.name), e.to_string());
        let plain = |byte: u8| u16::from(byte) * 257;
        let texels = image.pixels.as_chunks::<4>().0.iter();
        let texels: Vec<U16x4> = match kind {
            TextureKind::Color | TextureKind::Holes => {
                let linear = &*LINEAR;
                let color = |byte: u8| linear[usize::from(byte)];
                texels.map(|[r, g, b, a]| U16x4::new([color(*r), color(*g), color(*b), plain(*a)])).collect()
            }
            _ => texels.map(|texel| U16x4::new(texel.map(plain))).collect(),
        };
        let mut level = Picture::from_pixels(image.width, image.height, texels).map_err(|e| failure(&e))?;
        let mut resizer = Resizer::new();
        // Alpha is a number like the others, unless it says how much of a colour is seen.
        let holes = kind == TextureKind::Holes && texels_seen(level.pixels());
        let mut resize = |from: &Picture, side: u32, filter: FilterType| {
            let mut to = Picture::new(side, side);
            let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)).use_alpha(holes);
            resizer.resize_typed(from, &mut to, &how).map_err(|e| failure(&e)).map(|()| to)
        };
        if (image.width, image.height) != (size, size) {
            level = resize(&level, size, FilterType::CatmullRom)?;
        }
        if holes {
            let mut levels = vec![level];
            for shift in 1..=size.ilog2() {
                check()?;
                levels.push(resize(&levels[levels.len() - 1], size >> shift, FilterType::Bilinear)?);
            }
            fill_holes(&mut levels);
            keep_coverage(&mut levels);
            return Ok(levels.iter().map(|level| narrow(level.pixels(), kind)).collect());
        }
        let mut mips = vec![narrow(level.pixels(), kind)];
        for shift in 1..=size.ilog2() {
            check()?;
            level = resize(&level, size >> shift, FilterType::Bilinear)?;
            mips.push(narrow(level.pixels(), kind));
        }
        Ok(mips)
    }

    /// With less alpha than this a texel is a hole. The colour of such a one is only a guess after its numbers were made smaller.
    const HOLE: u16 = 4 * 257;

    /// Whether a picture shows anything at all.
    fn texels_seen(texels: &[U16x4]) -> bool {
        texels.iter().any(|texel| texel.0[3] >= HOLE)
    }

    /// Gives every hole the colour of what is seen around it, from the coarser levels to the finer ones. A hole is never drawn, but
    /// a pixel beside it takes some of its colour, and so does a block of BC7.
    fn fill_holes(levels: &mut [Picture]) {
        for at in (0..levels.len().saturating_sub(1)).rev() {
            let (finer, coarser) = levels.split_at_mut(at + 1);
            let side = finer[at].width() as usize;
            let around = coarser[0].pixels();
            for (row, texels) in finer[at].pixels_mut().chunks_exact_mut(side).enumerate() {
                for (column, texel) in texels.iter_mut().enumerate().filter(|(_, texel)| texel.0[3] < HOLE) {
                    let [r, g, b, _] = around[row / 2 * (side / 2) + column / 2].0;
                    texel.0 = [r, g, b, texel.0[3]];
                }
            }
        }
    }

    /// The alpha from which on something is seen, as nearly every material with holes has it.
    const CUTOUT: u16 = 32_768;

    /// Gives every mip the alpha coverage of the largest one, which is the part of it that passes the alpha test. The mean of a
    /// thin leaf and the hole beside it is below the cutout, so the smaller the mip, the fewer leaves were left, and a crown got
    /// thin with the distance. After Castaño, "Computing Alpha Mipmaps" (2010).
    fn keep_coverage(levels: &mut [Picture]) {
        let Some((first, smaller)) = levels.split_first_mut() else { return };
        let seen = first.pixels().iter().filter(|texel| texel.0[3] >= CUTOUT).count();
        let wanted = seen as f64 / first.pixels().len() as f64;
        if seen == 0 || seen == first.pixels().len() {
            return;
        }
        let mut counts = vec![0u32; 1 << 16];
        for level in smaller {
            let side = level.width() as usize;
            // The GPU looks between the texels too, which counts more the fewer of them a leaf has.
            let steps = if side > 256 { 2 } else { 4 };
            counts.fill(0);
            let alpha = |x: usize, y: usize| f32::from(level.pixels()[y % side * side + x % side].0[3]);
            for (y, x) in (0..side * steps).flat_map(|y| (0..side * steps).map(move |x| (y, x))) {
                // Counted from the middle of the texel before, and a texture repeats.
                let [(x, right), (y, down)] = [x, y].map(|at| {
                    let at = (at as f32 + 0.5) / steps as f32 - 0.5 + side as f32;
                    (at as usize, at.fract())
                });
                let row = |y: usize| alpha(x, y) * (1.0 - right) + alpha(x + 1, y) * right;
                counts[(row(y) * (1.0 - down) + row(y + 1) * down) as usize] += 1;
            }
            // The alpha that the wanted part of the level is above. Of the places that have the same one half count as above it, and
            // between two that are met it lies as far from them as the wanted part does. Without that a level whose few alphas are
            // far apart came out up to a third too thin.
            let goal = wanted * (side * side * steps * steps) as f64;
            let (mut above, mut last, mut least) = (0.0, None, None);
            for (alpha, count) in counts.iter().enumerate().rev().filter(|(_, count)| **count > 0) {
                let (alpha, count) = (alpha as f64, f64::from(*count));
                let part = above + count * 0.5;
                if part >= goal {
                    least = last.map(|(before, less)| before + (alpha - before) * (goal - less) / (part - less));
                    break;
                }
                above += count;
                (last, least) = (Some((alpha, part)), Some(alpha));
            }
            let Some(least) = least.map(|least: f64| least.round().max(1.0) as u32) else { continue };
            for texel in level.pixels_mut() {
                let scaled = (u32::from(texel.0[3]) * u32::from(CUTOUT)).div_ceil(least);
                texel.0[3] = scaled.min(u32::from(u16::MAX)) as u16;
            }
        }
    }

    /// Writes how far the normals of each texel point apart into the levels of a picture that has the roughness.
    pub fn keep_lost(
        mips: &mut [Vec<u8>],
        size: u32,
        normals: &ImportedImage,
        lost: Lost,
        check: &dyn Fn() -> Result<(), CookFailure>,
    ) -> Result<(), CookFailure> {
        let failure = |e: &dyn std::fmt::Display| file_failure(Path::new(&normals.name), e.to_string());
        let mut resizer = Resizer::new();
        let mut resize = |from: &Picture, side: u32, filter: FilterType| {
            let mut to = Picture::new(side, side);
            let how = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter)).use_alpha(false);
            resizer.resize_typed(from, &mut to, &how).map_err(|e| failure(&e)).map(|()| to)
        };
        let read = |texel: &U16x4| glam::Vec3::from_slice(&texel.0.map(|v| f32::from(v) / 32767.5 - 1.0));
        let texels = normals.pixels.as_chunks::<4>().0.iter().map(|t| U16x4::new(t.map(|byte| u16::from(byte) * 257)));
        let mut level =
            Picture::from_pixels(normals.width, normals.height, texels.collect()).map_err(|e| failure(&e))?;
        let mut side = size_for(normals.width, normals.height);
        if (normals.width, normals.height) != (side, side) {
            level = resize(&level, side, FilterType::CatmullRom)?;
        }
        // Eight bits don't give a length of exactly 1, and none of that is a bump. From here on every level is the mean of the
        // one before, and isn't made longer again.
        let whole = level.pixels().iter().map(|texel| {
            let [x, y, z] = read(texel).try_normalize().unwrap_or(glam::Vec3::Z).to_array();
            U16x4::new([x, y, z, 1.0].map(|v| ((v + 1.0) * 32767.5).round() as u16))
        });
        level = Picture::from_pixels(side, side, whole.collect()).map_err(|e| failure(&e))?;
        while side > 1 {
            check()?;
            side /= 2;
            level = resize(&level, side, FilterType::Bilinear)?;
            if side >= size {
                continue;
            }
            let mip = &mut mips[(size / side).ilog2() as usize];
            for (texel, to) in level.pixels().iter().zip(mip.as_chunks_mut::<4>().0) {
                let gone = (1.0 - read(texel).length()).clamp(0.0, 1.0);
                let kept = ((1.0 - gone.sqrt()) * 255.0).round() as u8;
                match lost {
                    Lost::Alpha => to[3] = kept,
                    Lost::Green => to[1] = kept,
                    // As `widened` in shade.wgsl does it.
                    Lost::Roughness => {
                        let wide = (f32::from(to[1]) / 255.0).powi(4) + 2.0 * gone;
                        to[1] = (wide.powf(0.25).min(1.0) * 255.0).round() as u8;
                    }
                }
            }
        }
        Ok(())
    }

    fn narrow(level: &[U16x4], kind: TextureKind) -> Vec<u8> {
        // The nearest number of 8 bits.
        let plain = |value: u16| ((u32::from(value) + 128) / 257) as u8;
        let mut bytes = vec![0; level.len() * 4];
        let pixels = level.iter().map(|texel| texel.0).zip(bytes.as_chunks_mut::<4>().0);
        match kind {
            TextureKind::Color | TextureKind::Holes => {
                let srgb = &SRGB[..];
                pixels.for_each(|([r, g, b, a], to)| {
                    let [r, g, b] = [r, g, b].map(|v| srgb[usize::from(v)]);
                    *to = [r, g, b, plain(a)];
                });
            }
            TextureKind::Data => pixels.for_each(|(texel, to)| *to = texel.map(plain)),
            TextureKind::Normal => pixels.for_each(|([r, g, b, a], to)| {
                let direction = glam::Vec3::from_array([r, g, b].map(|v| f32::from(v) / 32767.5 - 1.0));
                let direction = direction.try_normalize().unwrap_or(glam::Vec3::Z);
                // Adding a half and cutting off is rounding here, where nothing is below 0.
                let [x, y, z] = direction.to_array().map(|v| ((v + 1.0) * 127.5 + 0.5) as u8);
                *to = [x, y, z, plain(a)];
            }),
        }
        bytes
    }

    /// One picture of the size of the larger, with occlusion, roughness and metallic of the one and the red of the other. White
    /// without either.
    pub fn with_heights(
        name: String,
        orm: Option<ImportedImage>,
        height: Option<ImportedImage>,
    ) -> Result<ImportedImage, CookFailure> {
        let failure = |e: &dyn std::fmt::Display| file_failure(Path::new(&name), e.to_string());
        let size = |image: &Option<ImportedImage>| image.as_ref().map_or((1, 1), |image| (image.width, image.height));
        let (a, b) = (size(&orm), size(&height));
        let (width, high) = if u64::from(a.0) * u64::from(a.1) >= u64::from(b.0) * u64::from(b.1) { a } else { b };
        let fitted = |image: Option<ImportedImage>| -> Result<Vec<u8>, CookFailure> {
            let Some(image) = image else { return Ok(vec![255; width as usize * high as usize * 4]) };
            if (image.width, image.height) == (width, high) {
                return Ok(image.pixels);
            }
            let from = image::RgbaImage::from_raw(image.width, image.height, image.pixels);
            let from = from.ok_or_else(|| failure(&"invalid size"))?;
            Ok(image::imageops::resize(&from, width, high, image::imageops::FilterType::Triangle).into_raw())
        };
        let (bare, flat) = (orm.is_none(), height.is_none());
        if bare && flat {
            return Ok(ImportedImage { name, width: 1, height: 1, pixels: vec![255; 4] });
        }
        let (mut pixels, height) = (fitted(orm)?, fitted(height)?);
        for (to, from) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(height.as_chunks::<4>().0) {
            to[3] = from[0];
            if bare {
                to[2] = 0;
            }
        }
        Ok(ImportedImage { name, width, height: high, pixels })
    }

    /// The normal map of a height map that repeats. Red is to the right and green to the top, as in a file.
    pub fn slopes(mut image: ImportedImage) -> ImportedImage {
        let (width, high) = (image.width as usize, image.height as usize);
        let heights: Vec<f32> = image.pixels.as_chunks::<4>().0.iter().map(|texel| f32::from(texel[0]) / 255.0).collect();
        let row = |y: usize| &heights[y * width..][..width];
        for (y, texels) in image.pixels.as_chunks_mut::<4>().0.chunks_exact_mut(width).enumerate() {
            let (above, here, below) = (row((y + high - 1) % high), row(y), row((y + 1) % high));
            for (x, texel) in texels.iter_mut().enumerate() {
                let (left, right) = ((x + width - 1) % width, (x + 1) % width);
                // Sobel's weights, which even out the 256 steps of a file.
                let across = |row: &[f32]| row[right] - row[left];
                let along = |column: usize| below[column] - above[column];
                let to_the_right = (across(above) + 2.0 * across(here) + across(below)) / 8.0 * width as f32;
                let down = (along(left) + 2.0 * along(x) + along(right)) / 8.0 * high as f32;
                let normal = glam::Vec3::new(-to_the_right, down, 1.0 / TextureSource::SLOPE_DEPTH).normalize();
                *texel = (normal * 0.5 + 0.5).extend(1.0).to_array().map(|part| (part * 255.0).round() as u8);
            }
        }
        image
    }

    /// Rows of all mips below each other.
    fn height(size: u32) -> u32 {
        2 * size - 1
    }

    /// Writes a PNG with the levels below each other, at the left edge. Any picture viewer shows it.
    ///
    /// Each row is kept as what it differs from the one above. The encoder's own way is to try all five filters for each row and
    /// to take the best, for a file that is a little smaller. Nobody but this program reads it, and only once more, for its
    /// blocks.
    pub fn write(size: u32, mips: &[Vec<u8>], out: &mut dyn Write) -> image::ImageResult<()> {
        let row = size as usize * 4;
        let mut sheet = vec![0; row * height(size) as usize];
        let mut rows = sheet.chunks_exact_mut(row);
        for (level, mip) in mips.iter().enumerate() {
            for (from, to) in mip.chunks_exact(row >> level).zip(&mut rows) {
                to[..from.len()].copy_from_slice(from);
            }
        }
        PngEncoder::new_with_quality(out, CompressionType::Fast, Rows::Up).write_image(&sheet, size, height(size), ExtendedColorType::Rgba8)
    }

    /// Whether the file is there and looks like a cooked texture, by its first bytes.
    pub fn is_whole(path: &Path, size: u32) -> bool {
        image::image_dimensions(path).is_ok_and(|found| found == (size, height(size)))
    }

    impl TextureFile {
        /// Reads the levels up to `largest` pixels, and cooks a damaged file again. Slow, so call it on a worker.
        pub fn load_from(&self, largest: u32) -> Result<CookedTexture, CookFailure> {
            // A PNG has checksums of its own.
            self.read(&self.file, largest).or_else(|why| {
                let again = self.mender.mend(&self.file);
                again.and_then(|file| self.read(&file, largest).ok()).ok_or(why)
            })
        }

        /// All rows have to be unpacked, because the small levels are at the end. But a sheet of 4096 pixels takes 134 MB, and
        /// some workers read one at the same time, so only what is wanted is kept.
        fn read(&self, file: &Path, largest: u32) -> Result<CookedTexture, CookFailure> {
            let failure = |e: png::DecodingError| file_failure(file, e);
            let other = || file_failure(file, "not the cooked texture");
            let bytes = crate::assets3d::shipped::read(file).map_err(|e| file_failure(file, e))?;
            let mut sheet = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().map_err(failure)?;
            let is_ours = sheet.info().size() == (self.size, height(self.size))
                && sheet.output_color_type() == (png::ColorType::Rgba, png::BitDepth::Eight);
            if !SIZES.contains(&self.size) || !is_ours {
                return Err(other());
            }
            let mut mips = vec![];
            for side in (0..=self.size.ilog2()).map(|level| self.size >> level) {
                let (width, is_wanted) = (side as usize * 4, side <= largest.max(1));
                let mut mip = Vec::with_capacity(if is_wanted { width * side as usize } else { 0 });
                for _ in 0..side {
                    let row = sheet.next_row().map_err(failure)?.ok_or_else(other)?;
                    if is_wanted {
                        mip.extend_from_slice(&row.data()[..width]);
                    }
                }
                if is_wanted {
                    mips.push(mip);
                }
            }
            // The last checksums come behind the last row.
            sheet.finish().map_err(failure)?;
            Ok(CookedTexture { format: TextureFormat3D::Rgba8, size: 1 << (mips.len() - 1), mips })
        }
    }
}
