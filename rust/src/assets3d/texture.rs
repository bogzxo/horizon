//! Pictures as the renderer's arrays want them: square, in one of four sizes, with all their mips.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{AssetPath, CookFailure, CookId};
use crate::render3d::api::CookedTexture;

/// The sizes the renderer has arrays for.
pub(super) const SIZES: [u32; 4] = [512, 1024, 2048, 4096];

/// What the numbers of a picture mean, which decides how its mips are made and which array it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureKind {
    /// sRGB, for base colour and emission.
    Color,
    /// Directions, whose mips have to keep their length.
    Normal,
    /// Plain numbers, for occlusion, roughness and metallic.
    Data,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TextureSource {
    /// A `.png` or `.jpg`.
    File(AssetPath),
    /// The red channels of three pictures become one with occlusion in red, roughness in green and metallic in
    /// blue. An empty path stands for white, so that the material's own number counts.
    Orm { occlusion: AssetPath, roughness: AssetPath, metallic: AssetPath },
}

impl TextureSource {
    pub(super) fn title(&self) -> String {
        match self {
            Self::File(path) => path.as_str().into(),
            Self::Orm { occlusion, roughness, metallic } => {
                let named = [roughness, occlusion, metallic].into_iter().find(|path| !path.is_empty());
                format!("{} (occlusion, roughness, metallic)", named.map_or("white", AssetPath::as_str))
            }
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
    /// Whether the numbers are used as they are. Otherwise they are sRGB.
    pub linear: bool,
}

/// Whether [`TextureFile::load_bc7`] can make BC7 here. Telephones and browsers get their textures as they are.
pub const HAS_BC7: bool = cfg!(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")));

impl TextureFile {
    /// Reads all mips in BC7, for a device that has it. The first time it makes them, which takes longer. Slow, so
    /// call it on a worker. Without [`HAS_BC7`] it is the same as [`load`](Self::load).
    pub fn load_bc7(&self) -> Result<CookedTexture, CookFailure> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        return super::bc7::load(self);
        #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
        self.load()
    }
}

/// Makes what a graphics card reads of a texture that was just cooked to `file`. Without [`HAS_BC7`] that is the
/// texture itself.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn prepare(file: &std::path::Path, texture: &CookedTexture, live: &super::service::Live) {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    super::bc7::make(file, texture, live);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = (file, texture, live);
}

#[cfg(target_arch = "wasm32")]
impl TextureFile {
    /// Reads all mips. Slow, so call it on a worker.
    pub fn load(&self) -> Result<CookedTexture, CookFailure> {
        Err(CookFailure::NotBuilt)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) use native::{is_whole, mips, size_for, write};

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::io::Write;
    use std::path::Path;
    use std::sync::LazyLock;

    use image::codecs::png::PngEncoder;
    use image::imageops::{self, FilterType};
    use image::{ExtendedColorType, ImageBuffer, ImageEncoder, ImageReader, Rgba};

    use super::*;
    use crate::assets3d::cache::file_failure;
    use crate::render3d::api::TextureFormat3D;
    use crate::render3d::nanite::mesh3d::import::ImportedImage;

    /// Linear numbers. 16 bits are enough to give every sRGB value back as it was.
    type Picture = ImageBuffer<Rgba<u16>, Vec<u16>>;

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

    /// The size nearest to the picture's longer side, counted in doublings.
    pub fn size_for(width: u32, height: u32) -> u32 {
        let doublings = (width.max(height).max(1) as f32 / SIZES[0] as f32).log2().round();
        SIZES[(doublings.max(0.0) as usize).min(SIZES.len() - 1)]
    }

    /// Every level down to one pixel, largest first. `check` can stop it between two.
    pub fn mips(
        image: &ImportedImage,
        size: u32,
        kind: TextureKind,
        check: &dyn Fn() -> Result<(), CookFailure>,
    ) -> Result<Vec<Vec<u8>>, CookFailure> {
        let wide = |(at, byte): (usize, &u8)| match kind {
            TextureKind::Color if at % 4 < 3 => LINEAR[usize::from(*byte)],
            _ => u16::from(*byte) * 257,
        };
        let pixels: Vec<u16> = image.pixels.iter().enumerate().map(wide).collect();
        let Some(mut level) = Picture::from_raw(image.width, image.height, pixels) else {
            return Err(file_failure(Path::new(&image.name), "the picture has too few pixels for its size"));
        };
        if level.dimensions() != (size, size) {
            level = imageops::resize(&level, size, size, FilterType::CatmullRom);
        }
        let mut mips = vec![narrow(&level, kind)];
        while level.width() > 1 {
            check()?;
            level = imageops::resize(&level, level.width() / 2, level.height() / 2, FilterType::Triangle);
            mips.push(narrow(&level, kind));
        }
        Ok(mips)
    }

    fn narrow(level: &Picture, kind: TextureKind) -> Vec<u8> {
        let plain = |value: u16| (f32::from(value) / 257.0).round() as u8;
        let pixel = |[r, g, b, a]: &[u16; 4]| match kind {
            TextureKind::Color => {
                let [r, g, b] = [r, g, b].map(|v| SRGB[usize::from(*v)]);
                [r, g, b, plain(*a)]
            }
            TextureKind::Data => [r, g, b, a].map(|v| plain(*v)),
            TextureKind::Normal => {
                let direction = glam::Vec3::from_array([r, g, b].map(|v| f32::from(*v) / 32767.5 - 1.0));
                let direction = direction.try_normalize().unwrap_or(glam::Vec3::Z);
                let [x, y, z] = direction.to_array().map(|v| ((v + 1.0) * 127.5).round() as u8);
                [x, y, z, plain(*a)]
            }
        };
        level.as_raw().as_chunks::<4>().0.iter().flat_map(pixel).collect()
    }

    /// Rows of all mips below each other.
    fn height(size: u32) -> u32 {
        2 * size - 1
    }

    /// Writes a PNG with the levels below each other, at the left edge. Any picture viewer shows it.
    pub fn write(size: u32, mips: &[Vec<u8>], out: &mut dyn Write) -> image::ImageResult<()> {
        let row = size as usize * 4;
        let mut sheet = vec![0; row * height(size) as usize];
        let mut rows = sheet.chunks_exact_mut(row);
        for (level, mip) in mips.iter().enumerate() {
            for (from, to) in mip.chunks_exact(row >> level).zip(&mut rows) {
                to[..from.len()].copy_from_slice(from);
            }
        }
        PngEncoder::new(out).write_image(&sheet, size, height(size), ExtendedColorType::Rgba8)
    }

    /// Whether the file is there and looks like a cooked texture, by its first bytes.
    pub fn is_whole(path: &Path, size: u32) -> bool {
        image::image_dimensions(path).is_ok_and(|found| found == (size, height(size)))
    }

    impl TextureFile {
        /// Reads all mips. Slow, so call it on a worker.
        pub fn load(&self) -> Result<CookedTexture, CookFailure> {
            let failure = |e: image::ImageError| file_failure(&self.file, e);
            let reader = ImageReader::open(&self.file).map_err(|e| file_failure(&self.file, e))?;
            let sheet = reader.decode().map_err(failure)?.into_rgba8();
            if !SIZES.contains(&self.size) || sheet.dimensions() != (self.size, height(self.size)) {
                return Err(file_failure(&self.file, "this is not the texture that was cooked"));
            }
            let row = self.size as usize * 4;
            let mut rows = sheet.as_raw().chunks_exact(row);
            let mips = (0..=self.size.ilog2())
                .map(|level| {
                    let (rows, width) = (rows.by_ref().take(self.size as usize >> level), row >> level);
                    let mut mip = Vec::with_capacity(width * (self.size as usize >> level));
                    rows.for_each(|row| mip.extend_from_slice(&row[..width]));
                    mip
                })
                .collect();
            Ok(CookedTexture { format: TextureFormat3D::Rgba8, size: self.size, mips })
        }
    }
}
