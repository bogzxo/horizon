use horizon_core::{Color, shelf};
use std::io::Read;
use std::sync::{Arc, RwLock};
use thiserror::Error;

mod exr;
mod inflate;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Filter {
    Nearest,
    #[default]
    Linear,
}

/// Longest edge accepted when decoding linear-light (HDR/EXR) pictures.
pub const MAX_IMAGE_EDGE: u32 = 65_536;

/// Most encoded bytes [`Image::decode_reader`] reads from one stream.
pub const MAX_ENCODED_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum ImageError {
    #[error("an RGBA image of {0} × {1} requires 4 bytes per pixel and a size above 0")]
    Dimensions(u32, u32),
    #[error("the image update is outside of the target")]
    Bounds,
    #[error("image decoding failed: {0}")]
    Decode(#[from] image::ImageError),
    #[error("image size {0} × {1} is outside of 1 to {2}")]
    DimensionsOutOfRange(u32, u32, u32),
    #[error("unsupported {format} image: {detail}")]
    Unsupported {
        format: &'static str,
        detail: String,
    },
    #[error("corrupt {format} image: {detail}")]
    Corrupt {
        format: &'static str,
        detail: String,
    },
    #[error("tone mapping exposure must be 0 or more, got {0}")]
    Exposure(f32),
    #[error("the image file exceeds {0} bytes")]
    StreamTooLarge(u64),
    #[error("the decoded image exceeds {0} bytes")]
    DecodedTooLarge(u64),
    #[error("can't read the image file: {0}")]
    Io(#[from] std::io::Error),
}

/// CPU pixels are shared between cloned image handles. GPU copies are made lazily
/// per device, so the same asset also survives device recreation.
#[derive(Clone, Debug)]
pub struct Image(pub(crate) Arc<ImageData>);
/// What a surface made by [`Image::pbr_surface`] has besides its normals.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PbrMaps {
    /// Whether the image itself holds normals, or only carries the maps below.
    normals: bool,
    /// Occlusion, roughness and metalness in red, green and blue, the albedo's coverage in alpha.
    orm: Option<Image>,
    /// The light the surface gives off, and the albedo's coverage in alpha.
    emissive: Option<Image>,
}

#[derive(Debug)]
pub(crate) struct ImageData {
    // Companion metadata is attached once when packing, never to the shared albedo.
    specular: Option<Image>,
    shine_only: bool,
    pbr: Option<PbrMaps>,
    pub width: u32,
    pub height: u32,
    pub filter: Filter,
    pub pixels: RwLock<Pixels>,
}

/// How many recent updates are remembered so a GPU copy that is only a few revisions
/// behind can upload just the texels that changed.
const HISTORY: usize = 32;

/// What a GPU copy at some revision has to upload to match the pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dirty {
    Nothing,
    /// `[x0, y0, x1, y1]`, end exclusive.
    Region([u32; 4]),
    Everything,
}

#[derive(Debug)]
pub(crate) struct Pixels {
    /// Snapshots of a game hold on to it. The first write after one makes a copy.
    pub rgba: Arc<Vec<u8>>,
    pub revision: u64,
    /// The region every update wrote and the revision it published, oldest first.
    history: Vec<(u64, [u32; 4])>,
    /// Every update newer than this revision is in `history`.
    floor: u64,
}
impl Pixels {
    /// The texels a copy of the image at `seen` is missing. A copy that never uploaded
    /// (revision 0) or fell further behind than the history reaches gets everything.
    pub fn dirty_since(&self, seen: u64) -> Dirty {
        if seen == self.revision {
            return Dirty::Nothing;
        }
        if seen < self.floor || seen > self.revision {
            return Dirty::Everything;
        }
        let mut region: Option<[u32; 4]> = None;
        for &(revision, r) in &self.history {
            if revision > seen {
                region = Some(match region {
                    None => r,
                    Some(u) => [
                        u[0].min(r[0]),
                        u[1].min(r[1]),
                        u[2].max(r[2]),
                        u[3].max(r[3]),
                    ],
                });
            }
        }
        region.map_or(Dirty::Everything, Dirty::Region)
    }
    fn record(&mut self, region: [u32; 4]) {
        self.revision = self.revision.wrapping_add(1);
        if self.history.len() == HISTORY {
            self.floor = self.history.remove(0).0;
        }
        self.history.push((self.revision, region));
    }
}

impl Image {
    pub fn from_rgba(
        width: u32,
        height: u32,
        rgba: impl Into<Vec<u8>>,
        filter: Filter,
    ) -> Result<Self, ImageError> {
        let rgba = rgba.into();
        Self::validate(width, height, rgba.len())?;
        Ok(Self::of_colors(width, height, Arc::new(rgba), filter))
    }

    /// `rgba` has as many bytes as the size needs.
    fn of_colors(width: u32, height: u32, rgba: Arc<Vec<u8>>, filter: Filter) -> Self {
        Self(Arc::new(ImageData {
            specular: None,
            shine_only: false,
            pbr: None,
            width,
            height,
            filter,
            pixels: RwLock::new(Pixels { rgba, revision: 1, history: Vec::new(), floor: 1 }),
        }))
    }
    pub fn decode(bytes: &[u8], filter: Filter) -> Result<Self, ImageError> {
        if exr::has_magic(bytes) {
            return FloatImage::decode_exr(bytes)?.tone_map(1.0, filter);
        }
        if has_hdr_magic(bytes) {
            return FloatImage::decode_hdr(bytes)?.tone_map(1.0, filter);
        }
        let rgba = decode_bounded(bytes, None, 4)?.into_rgba8();
        Self::from_rgba(rgba.width(), rgba.height(), rgba.into_raw(), filter)
    }
    /// Decode an HDR/EXR picture into linear-light pixels, keeping every value
    /// outside 8-bit range. Ordinary encoded pictures become `0..=1` floats.
    pub fn decode_float(bytes: &[u8], extension: &str) -> Result<FloatImage, ImageError> {
        FloatImage::decode(bytes, extension)
    }
    /// Decode an encoded picture read from a stream. Streams larger than
    /// [`MAX_ENCODED_BYTES`] are refused before decoding.
    pub fn decode_reader(reader: impl Read, filter: Filter) -> Result<Self, ImageError> {
        Self::decode(&read_bounded(reader)?, filter)
    }
    /// Decode linear-light pixels read from a stream.
    pub fn decode_float_reader(
        reader: impl Read,
        extension: &str,
    ) -> Result<FloatImage, ImageError> {
        FloatImage::decode(&read_bounded(reader)?, extension)
    }
    /// Read and decode an encoded picture from disk.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: impl AsRef<std::path::Path>, filter: Filter) -> Result<Self, ImageError> {
        Self::decode_reader(std::fs::File::open(path)?, filter)
    }
    /// Read and decode linear-light pixels from disk.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_float(path: impl AsRef<std::path::Path>) -> Result<FloatImage, ImageError> {
        let path = path.as_ref();
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        Self::decode_float_reader(std::fs::File::open(path)?, extension)
    }
    /// Whether a path names a Radiance HDR or OpenEXR picture.
    pub fn is_hdr_path(path: &str) -> bool {
        let path = path.trim();
        if path.is_empty() {
            return false;
        }
        let extension = path.rsplit_once('.').map_or("", |(_, extension)| extension);
        extension.eq_ignore_ascii_case("hdr") || extension.eq_ignore_ascii_case("exr")
    }
    pub fn solid(color: Color) -> Self {
        Self::from_rgba(1, 1, color.to_rgba8(), Filter::Nearest).expect("one RGBA pixel")
    }
    fn validate(width: u32, height: u32, n: usize) -> Result<(), ImageError> {
        if n == 0
            || (width as usize)
                .checked_mul(height as usize)
                .and_then(|v| v.checked_mul(4))
                != Some(n)
        {
            return Err(ImageError::Dimensions(width, height));
        }
        Ok(())
    }
    pub fn width(&self) -> u32 {
        self.0.width
    }
    pub fn height(&self) -> u32 {
        self.0.height
    }
    pub fn size(&self) -> glam::Vec2 {
        glam::Vec2::new(self.width() as f32, self.height() as f32)
    }
    pub fn filter(&self) -> Filter {
        self.0.filter
    }
    /// Monotonic version of the shared pixel buffer.
    pub fn revision(&self) -> u64 {
        self.0
            .pixels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .revision
    }

    /// Pack aligned tangent-space normal and ambient openness maps with this image's coverage.
    pub fn surface_map(
        &self,
        normal: Option<&Image>,
        ao: Option<&Image>,
        strength: f32,
    ) -> Result<Self, ImageError> {
        let mut pixels = self.rgba();
        let n = normal.map(Image::rgba);
        let a = ao.map(Image::rgba);
        for (i, p) in pixels.chunks_exact_mut(4).enumerate() {
            let sample = |map: &Image, data: &[u8], channel: usize| {
                let x = (i % self.width() as usize) * map.width() as usize / self.width() as usize;
                let y =
                    (i / self.width() as usize) * map.height() as usize / self.height() as usize;
                data[(y * map.width() as usize + x) * 4 + channel]
            };
            p[0] = normal
                .zip(n.as_ref())
                .map_or(128, |(map, data)| sample(map, data, 0));
            p[1] = normal
                .zip(n.as_ref())
                .map_or(128, |(map, data)| sample(map, data, 1));
            p[2] = ao.zip(a.as_ref()).map_or(255, |(map, data)| {
                (255. - (255. - sample(map, data, 0) as f32) * strength.clamp(0., 1.)).round() as u8
            });
        }
        Self::from_rgba(self.width(), self.height(), pixels, self.filter())
    }
    /// Build aligned deferred maps, keeping albedo coverage even when the
    /// specular artwork itself is opaque. Only its red channel encodes shine.
    pub fn surface_map_with_specular(
        &self,
        normal: Option<&Image>,
        ao: Option<&Image>,
        strength: f32,
        specular: &Image,
    ) -> Result<Self, ImageError> {
        let mut packed = self.rgba();
        let data = specular.rgba();
        let width = self.width() as usize;
        for (i, p) in packed.chunks_exact_mut(4).enumerate() {
            let x = (i % width) * specular.width() as usize / width;
            let y = (i / width) * specular.height() as usize / self.height() as usize;
            p[0] = data[(y * specular.width() as usize + x) * 4];
            p[1] = 102;
            p[2] = 0;
        }
        let mut shine = Self::from_rgba(self.width(), self.height(), packed, self.filter())?;
        if normal.is_none() && ao.is_none() {
            Arc::get_mut(&mut shine.0).unwrap().shine_only = true;
            return Ok(shine);
        }
        let mut surface = self.surface_map(normal, ao, strength)?;
        Arc::get_mut(&mut surface.0).unwrap().specular = Some(shine);
        Ok(surface)
    }

    /// Packs the maps of a physically based material with this image's coverage, for
    /// [`Canvas::pbr_surface`](crate::Canvas::pbr_surface). All of them span the whole picture
    /// and may each have a size of their own.
    ///
    /// `normal` is a tangent space normal map with green up (OpenGL), `orm` has the ambient
    /// occlusion in red, the roughness in green and the metalness in blue (glTF), `emissive` is
    /// the colour the surface gives off. `None` when there is no map at all.
    pub fn pbr_surface(
        &self,
        normal: Option<&Image>,
        orm: Option<&Image>,
        emissive: Option<&Image>,
    ) -> Result<Option<Self>, ImageError> {
        if normal.is_none() && orm.is_none() && emissive.is_none() {
            return Ok(None);
        }
        let albedo = self.rgba();
        let pack = |map: &Image, texel: fn(&[u8]) -> [u8; 3]| -> Result<Image, ImageError> {
            let (across, up) = (self.width() as usize, self.height() as usize);
            let width = map.width().max(self.width());
            let height = map.height().max(self.height());
            let source = map.rgba();
            let mut packed = Vec::with_capacity(width as usize * height as usize * 4);
            for y in 0..height as usize {
                let map_row = y * map.height() as usize / height as usize * map.width() as usize;
                let row = y * up / height as usize * across;
                for x in 0..width as usize {
                    let at = (map_row + x * map.width() as usize / width as usize) * 4;
                    packed.extend_from_slice(&texel(&source[at..at + 4]));
                    packed.push(albedo[(row + x * across / width as usize) * 4 + 3]);
                }
            }
            Self::from_rgba(width, height, packed, self.filter())
        };
        let maps = PbrMaps {
            normals: normal.is_some(),
            orm: orm.map(|map| pack(map, |t| [t[0], t[1], t[2]])).transpose()?,
            // What a transparent texel of the map says does not count.
            emissive: emissive
                .map(|map| {
                    pack(map, |t| {
                        let weigh = |v: u8| ((v as u16 * t[3] as u16 + 127) / 255) as u8;
                        [weigh(t[0]), weigh(t[1]), weigh(t[2])]
                    })
                })
                .transpose()?,
        };
        // A blue of 255 is fully open, the occlusion of this material is in its own map.
        let mut surface = match normal {
            Some(map) => pack(map, |t| [t[0], t[1], 255])?,
            None => Self::from_rgba(1, 1, vec![128, 128, 255, 255], self.filter())?,
        };
        Arc::get_mut(&mut surface.0)
            .expect("nobody else has the image yet")
            .pbr = Some(maps);
        Ok(Some(surface))
    }

    pub fn orm_map(&self) -> Option<&Self> {
        self.0.pbr.as_ref()?.orm.as_ref()
    }

    pub(crate) fn emissive_map(&self) -> Option<&Self> {
        self.0.pbr.as_ref()?.emissive.as_ref()
    }

    pub(crate) fn specular_map(&self) -> Option<&Self> {
        if self.0.shine_only {
            Some(self)
        } else {
            self.0.specular.as_ref()
        }
    }

    pub(crate) fn has_surface(&self) -> bool {
        match &self.0.pbr {
            Some(maps) => maps.normals,
            None => !self.0.shine_only,
        }
    }

    pub fn rgba(&self) -> Vec<u8> {
        self.0
            .pixels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .rgba
            .to_vec()
    }
    /// Red, green, blue and alpha of the pixel in a column and a row, if the image has it.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let pixels = self.0.pixels.read().unwrap_or_else(|e| e.into_inner());
        let at = (y as usize * self.width() as usize + x as usize) * 4;
        pixels.rgba.get(at..at + 4)?.try_into().ok()
    }

    /// The same colors with another filter. They share their pixels until one of them is updated.
    #[must_use]
    pub fn with_filter(&self, filter: Filter) -> Self {
        let pixels = Arc::clone(&self.0.pixels.read().unwrap_or_else(|e| e.into_inner()).rgba);
        Self::of_colors(self.width(), self.height(), pixels, filter)
    }

    /// The colors of the image turned by a quarter clockwise.
    #[must_use]
    pub fn quarter_turned(&self) -> Self {
        let (width, height) = (self.width() as usize, self.height() as usize);
        let from = Arc::clone(&self.0.pixels.read().unwrap_or_else(|e| e.into_inner()).rgba);
        let mut turned = Vec::with_capacity(from.len());
        // A row of the new image is a column of the old one, from the bottom up.
        for x in 0..width {
            for y in (0..height).rev() {
                turned.extend_from_slice(&from[(y * width + x) * 4..][..4]);
            }
        }
        Self::of_colors(self.height(), self.width(), Arc::new(turned), self.filter())
    }

    /// Whether both are handles of the same pixels, and not only equal ones.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn key(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    /// Replace a rectangular region in all shared handles. One revision is published per update.
    pub fn update(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), ImageError> {
        Self::validate(width, height, rgba.len())?;
        if width > self.width()
            || height > self.height()
            || x > self.width() - width
            || y > self.height() - height
        {
            return Err(ImageError::Bounds);
        }
        let mut p = self.0.pixels.write().unwrap_or_else(|e| e.into_inner());
        let pixels = Arc::make_mut(&mut p.rgba);
        for (row, data) in rgba.chunks_exact(width as usize * 4).enumerate() {
            let start = ((y as usize + row) * self.width() as usize + x as usize) * 4;
            pixels[start..start + data.len()].copy_from_slice(data)
        }
        p.record([x, y, x + width, y + height]);
        Ok(())
    }
}

/// A picture as linear-light `RGBA32F` pixels, four floats a pixel, the top row
/// first. HDR/EXR sources keep values above one and below zero.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatImage {
    width: u32,
    height: u32,
    rgba: Vec<f32>,
}

impl FloatImage {
    pub fn from_rgba(
        width: u32,
        height: u32,
        rgba: impl Into<Vec<f32>>,
    ) -> Result<Self, ImageError> {
        let rgba = rgba.into();
        if width == 0 || height == 0 || width > MAX_IMAGE_EDGE || height > MAX_IMAGE_EDGE {
            return Err(ImageError::DimensionsOutOfRange(
                width,
                height,
                MAX_IMAGE_EDGE,
            ));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if expected != Some(rgba.len()) {
            return Err(ImageError::Dimensions(width, height));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
    /// Decode linear-light pixels. `.exr` selects the OpenEXR reader, Radiance
    /// magic selects the HDR reader, and anything else decodes as an ordinary
    /// encoded picture with channels scaled to `0..=1` (no transfer function).
    pub fn decode(bytes: &[u8], extension: &str) -> Result<Self, ImageError> {
        let extension = extension.trim();
        let extension = extension.strip_prefix('.').unwrap_or(extension);
        if extension.eq_ignore_ascii_case("exr") || (extension.is_empty() && exr::has_magic(bytes))
        {
            return Self::decode_exr(bytes);
        }
        if has_hdr_magic(bytes) {
            return Self::decode_hdr(bytes);
        }
        let rgba = decode_bounded(bytes, None, 16)?.into_rgba32f();
        Self::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
    }
    pub fn decode_hdr(bytes: &[u8]) -> Result<Self, ImageError> {
        use image::ImageDecoder;
        // The strict decoder recognizes only the longer Radiance signature.
        // Substitute that header on the reader without copying the payload.
        let rgba = if let Some(rest) = bytes.strip_prefix(b"#?RGBE") {
            check_encoded(bytes)?;
            if !rest.starts_with(b"\n") && !rest.starts_with(b"\r\n") {
                return Err(ImageError::Corrupt {
                    format: "RGBE",
                    detail: "invalid signature".into(),
                });
            }
            let input = std::io::BufReader::new(b"#?RADIANCE".as_slice().chain(rest));
            let decoder = image::codecs::hdr::HdrDecoder::new(input)?;
            let (w, h) = decoder.dimensions();
            check_output(w, h, 16)?;
            image::DynamicImage::from_decoder(decoder)?.into_rgba32f()
        } else {
            decode_bounded(bytes, Some(image::ImageFormat::Hdr), 16)?.into_rgba32f()
        };
        Self::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
    }
    pub fn decode_exr(bytes: &[u8]) -> Result<Self, ImageError> {
        check_encoded(bytes)?;
        exr::decode(bytes)
    }
    /// Reinhard tone map (`linear / (1 + linear)`) and sRGB encode to 8-bit RGBA.
    /// Alpha is quantized without exposure or transfer function.
    pub fn tone_map(&self, exposure: f32, filter: Filter) -> Result<Image, ImageError> {
        if !exposure.is_finite() || exposure < 0.0 {
            return Err(ImageError::Exposure(exposure));
        }
        let mut rgba = Vec::with_capacity(self.rgba.len());
        for pixel in self.rgba.chunks_exact(4) {
            rgba.push(tone_map_channel(pixel[0] * exposure));
            rgba.push(tone_map_channel(pixel[1] * exposure));
            rgba.push(tone_map_channel(pixel[2] * exposure));
            rgba.push(tone_map_alpha(pixel[3]));
        }
        Image::from_rgba(self.width, self.height, rgba, filter)
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn size(&self) -> glam::Vec2 {
        glam::Vec2::new(self.width as f32, self.height as f32)
    }
    pub fn rgba(&self) -> &[f32] {
        &self.rgba
    }
    pub fn into_rgba(self) -> Vec<f32> {
        self.rgba
    }
}

/// Maximum output bytes per decoded picture, excluding codec workspace.
pub const MAX_DECODED_BYTES: u64 = 256 * 1024 * 1024;

fn check_encoded(bytes: &[u8]) -> Result<(), ImageError> {
    if bytes.len() as u64 > MAX_ENCODED_BYTES {
        return Err(ImageError::StreamTooLarge(MAX_ENCODED_BYTES));
    }
    Ok(())
}
fn check_output(w: u32, h: u32, bpp: u64) -> Result<(), ImageError> {
    if w == 0 || h == 0 || w > MAX_IMAGE_EDGE || h > MAX_IMAGE_EDGE {
        return Err(ImageError::DimensionsOutOfRange(w, h, MAX_IMAGE_EDGE));
    }
    if u64::from(w) * u64::from(h) > MAX_DECODED_BYTES / bpp {
        return Err(ImageError::DecodedTooLarge(MAX_DECODED_BYTES));
    }
    Ok(())
}
fn decode_bounded(
    bytes: &[u8],
    format: Option<image::ImageFormat>,
    bpp: u64,
) -> Result<image::DynamicImage, ImageError> {
    use image::ImageDecoder;
    check_encoded(bytes)?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    reader.set_format(match format {
        Some(f) => f,
        None => image::guess_format(bytes)?,
    });
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    check_output(w, h, bpp)?;
    if decoder.total_bytes() > MAX_DECODED_BYTES {
        return Err(ImageError::DecodedTooLarge(MAX_DECODED_BYTES));
    }
    Ok(image::DynamicImage::from_decoder(decoder)?)
}

fn has_hdr_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(b"#?RADIANCE") || bytes.starts_with(b"#?RGBE")
}

fn read_bounded(reader: impl Read) -> Result<Vec<u8>, ImageError> {
    let mut bytes = Vec::new();
    let mut limited = reader.take(MAX_ENCODED_BYTES + 1);
    limited.read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ENCODED_BYTES {
        return Err(ImageError::StreamTooLarge(MAX_ENCODED_BYTES));
    }
    Ok(bytes)
}

/// C# `ImageFile.ToneMapChannel`: invalid or nonpositive light is black.
fn tone_map_channel(linear: f32) -> u8 {
    if !linear.is_finite() || linear <= 0.0 {
        return 0;
    }
    crate::linear_to_srgb_byte(linear / (1.0 + linear))
}

/// C# `ImageFile.ToneMapRange` alpha: finite clamp, ties to even.
fn tone_map_alpha(alpha: f32) -> u8 {
    if !alpha.is_finite() || alpha <= 0.0 {
        0
    } else if alpha >= 1.0 {
        255
    } else {
        (alpha * 255.0).round_ties_even() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_is_bounded_and_shared() {
        let a = Image::from_rgba(2, 2, [0; 16], Filter::Nearest).unwrap();
        let b = a.clone();
        b.update(1, 0, 1, 2, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!(a.rgba(), [0, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0, 0, 5, 6, 7, 8]);
        assert!(a.update(u32::MAX, 0, 1, 1, &[0; 4]).is_err());
        assert!(Image::from_rgba(u32::MAX, u32::MAX, [0; 4], Filter::Linear).is_err());
    }

    /// On Windows another crate brought this format along, so it was missing on Linux and macOS alone.
    #[test]
    fn a_bitmap_is_read_on_every_system() {
        let mut file = b"BM".to_vec();
        file.extend([58_u32, 0, 54, 40, 1, 1].map(u32::to_le_bytes).concat());
        file.extend([1_u16, 24].map(u16::to_le_bytes).concat());
        file.extend([0; 24]);
        file.extend([30, 20, 10, 0]);
        let image = Image::decode(&file, Filter::Nearest).unwrap();
        assert_eq!((image.width(), image.height(), image.rgba()), (1, 1, vec![10, 20, 30, 255]));
    }

    #[test]
    fn a_quarter_turn_puts_the_left_column_on_top() {
        let of = |letters: &str, width: u32| {
            let pixels: Vec<u8> = letters.bytes().flat_map(|letter| [letter, 0, 0, 255]).collect();
            Image::from_rgba(width, letters.len() as u32 / width, pixels, Filter::Nearest).unwrap()
        };
        let image = of("abcdef", 3);
        let turned = image.quarter_turned();
        assert_eq!((turned.width(), turned.rgba()), (2, of("daebfc", 2).rgba()));
        assert_eq!(turned.pixel(1, 0), Some([b'a', 0, 0, 255]));
        assert_eq!((turned.pixel(2, 0), turned.pixel(0, 3)), (None, None));
        let back = turned.quarter_turned().quarter_turned().quarter_turned();
        assert_eq!((back.width(), back.rgba()), (3, image.rgba()));
    }

    #[test]
    fn another_filter_keeps_the_pixels_of_its_own_time() {
        let image = Image::from_rgba(1, 1, [1, 2, 3, 4], Filter::Linear).unwrap();
        let sharp = image.with_filter(Filter::Nearest);
        assert_eq!((sharp.filter(), sharp.rgba()), (Filter::Nearest, image.rgba()));
        image.update(0, 0, 1, 1, &[9; 4]).unwrap();
        assert_eq!((image.rgba()[0], sharp.rgba()[0]), (9, 1));
    }

    #[test]
    fn tone_map_matches_the_csharp_reference() {
        let hdr =
            FloatImage::from_rgba(1, 2, vec![1.0, 3.0, 0.25, 0.5, 0.0, 1.0, 3.0, 0.25]).unwrap();
        assert_eq!(
            hdr.tone_map(1.0, Filter::Linear).unwrap().rgba(),
            [188, 225, 124, 128, 0, 188, 225, 64]
        );
        assert_eq!(
            hdr.tone_map(0.0, Filter::Linear).unwrap().rgba(),
            [0, 0, 0, 128, 0, 0, 0, 64]
        );
        assert_eq!(hdr.tone_map(4.0, Filter::Linear).unwrap().rgba()[2], 188);
        assert_eq!(hdr.rgba(), [1.0, 3.0, 0.25, 0.5, 0.0, 1.0, 3.0, 0.25]);
    }

    #[test]
    fn tone_map_clips_invalid_channels_and_high_luminance() {
        let hdr = FloatImage::from_rgba(
            2,
            2,
            vec![
                f32::NAN,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::INFINITY,
                -1.0,
                f32::MAX,
                0.0,
                -1.0,
                0.0,
                0.0,
                0.0,
                2.0,
                0.0,
                0.0,
                0.0,
                2.5 / 255.0,
            ],
        )
        .unwrap();
        assert_eq!(
            hdr.tone_map(2.0, Filter::Linear).unwrap().rgba(),
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 2]
        );

        let bright =
            FloatImage::from_rgba(2, 1, vec![1e6, 0.0, 1e-30, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();
        let mapped = bright.tone_map(1.0, Filter::Nearest).unwrap();
        assert_eq!((mapped.rgba()[0], mapped.rgba()[4]), (255, 0));
        assert_eq!(mapped.rgba()[3], 255);
    }

    #[test]
    fn tone_map_and_dimensions_reject_invalid_input() {
        let valid = FloatImage::from_rgba(1, 1, vec![0.0; 4]).unwrap();
        for exposure in [-1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(matches!(
                valid.tone_map(exposure, Filter::Linear),
                Err(ImageError::Exposure(_))
            ));
        }
        assert!(FloatImage::from_rgba(0, 1, Vec::new()).is_err());
        assert!(FloatImage::from_rgba(1, 0, Vec::new()).is_err());
        assert!(FloatImage::from_rgba(1, 1, vec![0.0; 3]).is_err());
        assert!(FloatImage::from_rgba(1, 1, vec![0.0; 5]).is_err());

        let wide = MAX_IMAGE_EDGE + 1;
        assert!(matches!(
            FloatImage::from_rgba(wide, 1, vec![0.0; wide as usize * 4]),
            Err(ImageError::DimensionsOutOfRange(_, 1, MAX_IMAGE_EDGE))
        ));
    }
}


#[derive(serde::Serialize, serde::Deserialize)]
struct PixelsState {
    width: u32,
    height: u32,
    filter: Filter,
    rgba: Vec<u8>,
    revision: u64,
}

impl From<&Image> for PixelsState {
    fn from(image: &Image) -> Self {
        let data = &image.0;
        let pixels = data.pixels.read().unwrap_or_else(|error| error.into_inner());
        Self {
            width: data.width,
            height: data.height,
            filter: data.filter,
            rgba: pixels.rgba.to_vec(),
            revision: pixels.revision,
        }
    }
}

impl PixelsState {
    fn into_image(self) -> Result<Image, ImageError> {
        let mut result = Image::from_rgba(self.width, self.height, self.rgba, self.filter)?;
        let data = Arc::get_mut(&mut result.0).unwrap();
        let pixels = data.pixels.get_mut().unwrap_or_else(|error| error.into_inner());
        pixels.revision = self.revision;
        pixels.floor = self.revision;
        Ok(result)
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ImageState {
    surface: PixelsState,
    specular: Option<PixelsState>,
    shine_only: bool,
    pbr: Option<PbrMaps>,
}

/// An image as it was at the end of a tick, for the shelf of a kept world. It has the pixels of that tick by themselves, as
/// those of the image may be written to afterwards.
struct Picture {
    image: Image,
    pixels: Arc<Vec<u8>>,
    revision: u64,
    /// Of the images that belong to it, in the order of [`Image::companions`].
    companions: Vec<Picture>,
}

impl Image {
    fn companions(&self) -> impl Iterator<Item = &Self> {
        let maps = self.0.pbr.iter().flat_map(|maps| [&maps.orm, &maps.emissive]);
        self.0.specular.iter().chain(maps.flatten())
    }
}

impl Picture {
    fn of(image: &Image) -> Self {
        let pixels = image.0.pixels.read().unwrap_or_else(|error| error.into_inner());
        Self {
            image: image.clone(),
            pixels: pixels.rgba.clone(),
            revision: pixels.revision,
            companions: image.companions().map(Self::of).collect(),
        }
    }

    fn is_current(&self) -> bool {
        let pixels = self.image.0.pixels.read().unwrap_or_else(|error| error.into_inner());
        pixels.revision == self.revision && self.companions.iter().all(Self::is_current)
    }

    /// The very same image, so that the graphics card has it already, unless it was written to since.
    fn image(&self) -> Image {
        if self.is_current() {
            return self.image.clone();
        }
        let data = &*self.image.0;
        let mut companions = self.companions.iter().map(Self::image);
        let mut next = |was: &Option<Image>| was.as_ref().and_then(|_| companions.next());
        let specular = next(&data.specular);
        let pbr = data.pbr.as_ref().map(|maps| PbrMaps {
            normals: maps.normals,
            orm: next(&maps.orm),
            emissive: next(&maps.emissive),
        });
        Image(Arc::new(ImageData {
            specular,
            shine_only: data.shine_only,
            pbr,
            width: data.width,
            height: data.height,
            filter: data.filter,
            pixels: RwLock::new(Pixels {
                rgba: self.pixels.clone(),
                revision: self.revision,
                history: Vec::new(),
                floor: self.revision,
            }),
        }))
    }
}

impl serde::Serialize for Image {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(number) = shelf::put(self.key(), || Arc::new(Picture::of(self))) {
            return number.serialize(serializer);
        }
        ImageState {
            surface: self.into(),
            specular: self.0.specular.as_ref().map(PixelsState::from),
            shine_only: self.0.shine_only,
            pbr: self.0.pbr.clone(),
        }.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Image {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if shelf::is_read() {
            return shelf::take::<Picture, D>(deserializer).map(|picture| picture.image());
        }
        let state = ImageState::deserialize(deserializer)?;
        let mut image = state.surface.into_image().map_err(serde::de::Error::custom)?;
        let data = Arc::get_mut(&mut image.0).unwrap();
        data.shine_only = state.shine_only;
        data.pbr = state.pbr;
        data.specular = state.specular.map(PixelsState::into_image).transpose()
            .map_err(serde::de::Error::custom)?;
        Ok(image)
    }
}
