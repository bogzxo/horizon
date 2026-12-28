//! Textures of a model: found, decoded to 8-bit RGBA and put together the way the renderer wants them.

use std::collections::HashMap;
use std::io::Cursor;

use image::{ImageFormat, ImageReader, Limits};

use super::files::inside;
use super::{ImageIndex, ImportError, ImportFiles, ImportedImage, ImportedModel, NoFiles};

/// The longest side of a texture.
const MAX_SIDE: u32 = 16_384;
/// A picture of one colour is small in a file and large in memory. All pictures of a model together may
/// take this many pixels, and [`PIXELS_PER_BYTE`] more for each byte they have in the file.
const FREE_PIXELS: u64 = 256 << 20;
const PIXELS_PER_BYTE: u64 = 64;
/// Neither PNG nor JPEG can pack more pixels than this into a byte, so a header that says so is a lie.
const MOST_PIXELS_PER_BYTE: u64 = 9_000;

/// Decodes one PNG or JPEG, with the limits that hold for the textures of a model.
pub fn read_image(name: &str, bytes: &[u8]) -> Result<ImportedImage, ImportError> {
    let mut model = ImportedModel::default();
    Images::new(name, &NoFiles).decode(name, bytes, &mut model)?;
    let message = |model: &mut ImportedModel| model.warnings.pop().unwrap_or_else(|| "no image".into());
    model.images.pop().ok_or_else(|| ImportError::Damaged { name: name.into(), message: message(&mut model) })
}

/// Puts the red channels of an occlusion, a roughness and a metallic map into one picture of the size of the
/// largest. A map that is missing counts as white. `None` if all are.
pub fn pack_orm(name: &str, maps: [Option<ImportedImage>; 3]) -> Result<Option<ImportedImage>, ImportError> {
    let mut model = ImportedModel::default();
    let channels = maps.map(|map| {
        model.images.push(map?);
        Some((model.images.len() - 1, 0))
    });
    let packed = Images::new(name, &NoFiles).combine(channels, &mut model)?;
    Ok(packed.map(|at| ImportedImage { name: name.into(), ..model.images.swap_remove(at) }))
}

/// Which picture gives a channel, and which of its channels.
pub type Channel = Option<(ImageIndex, usize)>;

/// The pictures of one import. Each is decoded once, however often it is named.
pub struct Images<'a> {
    model: &'a str,
    files: &'a dyn ImportFiles,
    by_path: HashMap<String, Option<ImageIndex>>,
    /// Pictures inside the model, by the number they have there.
    by_place: HashMap<usize, Option<ImageIndex>>,
    combined: HashMap<[Channel; 3], ImageIndex>,
    pixels: u64,
    bytes: u64,
}

impl<'a> Images<'a> {
    pub fn new(model: &'a str, files: &'a dyn ImportFiles) -> Self {
        Self {
            model,
            files,
            by_path: HashMap::new(),
            by_place: HashMap::new(),
            combined: HashMap::new(),
            pixels: 0,
            bytes: 0,
        }
    }

    pub fn model(&self) -> &'a str {
        self.model
    }

    /// Where the model lies, for [`inside`].
    pub fn folder(&self) -> &'a str {
        self.files.folder()
    }

    fn damaged(&self, message: impl Into<String>) -> ImportError {
        ImportError::Damaged { name: self.model.into(), message: message.into() }
    }

    /// A picture in a file of its own. If it is missing or can't be decoded, the model is still worth
    /// having: that gives a warning and no picture. A path that leads too far up is an error.
    pub fn file(&mut self, path: &str, into: &mut ImportedModel) -> Result<Option<ImageIndex>, ImportError> {
        let path = inside(self.files.folder(), path).map_err(|e| self.damaged(e))?;
        if let Some(known) = self.by_path.get(&path) {
            return Ok(*known);
        }
        let index = match self.files.read(&path) {
            Ok(bytes) => self.decode(&path, &bytes, into)?,
            Err(error) => {
                into.warnings.push(format!("Texture {path} cannot be read: {error}."));
                None
            }
        };
        self.by_path.insert(path, index);
        Ok(index)
    }

    /// A picture inside the model. `place` is its number there.
    pub fn embedded(
        &mut self,
        place: usize,
        name: &str,
        bytes: &[u8],
        into: &mut ImportedModel,
    ) -> Result<Option<ImageIndex>, ImportError> {
        if let Some(known) = self.by_place.get(&place) {
            return Ok(*known);
        }
        let index = self.decode(name, bytes, into)?;
        self.by_place.insert(place, index);
        Ok(index)
    }

    /// Decodes a PNG or JPEG.
    fn decode(
        &mut self,
        name: &str,
        bytes: &[u8],
        into: &mut ImportedModel,
    ) -> Result<Option<ImageIndex>, ImportError> {
        let Some(format @ (ImageFormat::Png | ImageFormat::Jpeg)) = image::guess_format(bytes).ok() else {
            into.warnings.push(format!("Texture {name} isn't a PNG or JPEG file."));
            return Ok(None);
        };
        // The header alone gives the size, so a lie about it is found before it costs memory.
        let (width, height) = match ImageReader::with_format(Cursor::new(bytes), format).into_dimensions() {
            Ok(size) => size,
            Err(error) => {
                into.warnings.push(format!("Texture {name} cannot be decoded: {error}."));
                return Ok(None);
            }
        };
        let pixels = u64::from(width) * u64::from(height);
        if pixels == 0 || width.max(height) > MAX_SIDE || pixels > bytes.len() as u64 * MOST_PIXELS_PER_BYTE {
            into.warnings.push(format!("Texture {name} has an invalid size: {width} x {height} pixels."));
            return Ok(None);
        }
        self.pixels += pixels;
        self.bytes += bytes.len() as u64;
        if self.pixels > FREE_PIXELS + self.bytes * PIXELS_PER_BYTE {
            return Err(self.damaged(format!("the decoded size of the textures with {name} exceeds the limit for their file size")));
        }
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        // The widest format has 8 bytes a pixel, and decoders need some room of their own.
        limits.max_alloc = Some(pixels * 16 + (16 << 20));
        reader.limits(limits);
        let pixels = match reader.decode() {
            Ok(picture) if (picture.width(), picture.height()) == (width, height) => picture.into_rgba8().into_raw(),
            Ok(_) => {
                into.warnings.push(format!("Texture {name} is damaged."));
                return Ok(None);
            }
            Err(error) => {
                into.warnings.push(format!("Texture {name} cannot be decoded: {error}."));
                return Ok(None);
            }
        };
        into.images.push(ImportedImage { name: name.into(), width, height, pixels });
        Ok(Some(into.images.len() - 1))
    }

    /// Occlusion, roughness and metallic in one picture. A channel nobody gives is 1 everywhere, so the
    /// material's own number counts.
    pub fn combine(
        &mut self,
        channels: [Channel; 3],
        into: &mut ImportedModel,
    ) -> Result<Option<ImageIndex>, ImportError> {
        let size =
            |axis: fn(&ImportedImage) -> u32| channels.iter().flatten().map(|(i, _)| axis(&into.images[*i])).max();
        let (Some(width), Some(height)) = (size(|i| i.width), size(|i| i.height)) else { return Ok(None) };
        if let Some(known) = self.combined.get(&channels) {
            return Ok(Some(*known));
        }
        if let [Some((r, 0)), Some((g, 1)), Some((b, 2))] = channels
            && r == g
            && g == b
        {
            return Ok(Some(r));
        }
        // Each combination is one more picture of the size of its parts, and a file could name very many.
        self.pixels += u64::from(width) * u64::from(height);
        if self.pixels > FREE_PIXELS + self.bytes * PIXELS_PER_BYTE {
            return Err(self.damaged("the combined textures of the materials exceed the limit for their file size"));
        }
        let mut pixels = vec![255; width as usize * height as usize * 4];
        for (to, channel) in channels.iter().enumerate() {
            let Some((image, from)) = channel else { continue };
            let image = &into.images[*image];
            let (w, h) = (image.width as usize, image.height as usize);
            for (y, row) in pixels.chunks_exact_mut(width as usize * 4).enumerate() {
                let line = y * h / height as usize * w;
                for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    pixel[to] = image.pixels[(line + x * w / width as usize) * 4 + from];
                }
            }
        }
        let names: Vec<_> = channels.iter().flatten().map(|(i, _)| into.images[*i].name.as_str()).collect();
        let name = format!("{} (occlusion, roughness, metallic)", names.first().copied().unwrap_or_default());
        into.images.push(ImportedImage { name, width, height, pixels });
        self.combined.insert(channels, into.images.len() - 1);
        Ok(Some(into.images.len() - 1))
    }
}
