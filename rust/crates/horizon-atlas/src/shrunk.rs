//! Optional cache of file-backed atlas parts. Memory sources can shrink without disk access.
#[cfg(not(target_arch = "wasm32"))]
use crate::AtlasImage;
use crate::{Error, RgbaImage};

impl RgbaImage {
    /// Area-average straight RGBA by coverage. Transparent neighbours do not darken edges.
    pub fn shrink_to_fit(&self, most: u32) -> Result<Self, Error> {
        if most == 0 || self.is_empty() || self.width.max(self.height) <= most {
            return Ok(self.clone());
        }
        let scale = most as f32 / self.width.max(self.height) as f32;
        let w = (self.width as f32 * scale).round_ties_even().max(1.) as u32;
        let h = (self.height as f32 * scale).round_ties_even().max(1.) as u32;
        let mut out = Self::clear(w, h)?;
        let edge = |a: u32, n: u32, d: u32| (u64::from(a) * u64::from(n) / u64::from(d)) as u32;
        for y in 0..h {
            let (y0, y1) = (edge(y, self.height, h), edge(y + 1, self.height, h));
            for x in 0..w {
                let (x0, x1) = (edge(x, self.width, w), edge(x + 1, self.width, w));
                let mut rgb = [0u64; 3];
                let mut alpha = 0u64;
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let p = self.pixel(sx, sy).ok_or(Error::ImageSizeOverflow)?;
                        alpha += p[3] as u64;
                        for k in 0..3 {
                            rgb[k] += p[k] as u64 * p[3] as u64;
                        }
                    }
                }
                let [r, g, b] = rgb.map(|v| (v / alpha.max(1)) as u8);
                out.set_pixel(
                    x,
                    y,
                    [
                        r,
                        g,
                        b,
                        (alpha / (u64::from(x1 - x0) * u64::from(y1 - y0))) as u8,
                    ],
                );
            }
        }
        Ok(out)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod files {
    use super::*;
    use std::{
        fs,
        hash::{Hash, Hasher},
        io::{Read, Write},
        path::Path,
    };
    const MAGIC: [u8; 4] = *b"HRG1";
    fn read(file: &Path, most: u32) -> Option<RgbaImage> {
        let mut input = fs::File::open(file).ok()?;
        let mut header = [0u8; 12];
        input.read_exact(&mut header).ok()?;
        if header[..4] != MAGIC {
            return None;
        }
        let w = u32::from_le_bytes(header[4..8].try_into().ok()?);
        let h = u32::from_le_bytes(header[8..].try_into().ok()?);
        let len = u64::from(w) * u64::from(h);
        if w == 0
            || h == 0
            || w.max(h) > most
            || len > 64 * 1024 * 1024
            || input.metadata().ok()?.len() != 12 + 4 * len
        {
            return None;
        }
        let mut data = vec![0; 4 * len as usize];
        input.read_exact(&mut data).ok()?;
        RgbaImage::new(w, h, data).ok()
    }
    fn keep(file: &Path, image: &RgbaImage) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension(format!(
            "{}-{}.tmp",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut output = fs::File::create_new(&tmp)?;
        let result = (|| {
            output.write_all(&MAGIC)?;
            output.write_all(&image.width.to_le_bytes())?;
            output.write_all(&image.height.to_le_bytes())?;
            output.write_all(&image.pixels)?;
            drop(output);
            fs::rename(&tmp, file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
    impl AtlasImage {
        /// Decode a crop of a local PNG/JPEG or the first frame of an Aseprite layer.
        /// Cache failure is nonfatal. The caller chooses a writable cache directory.
        pub fn from_file_part(
            name: impl Into<String>,
            path: &Path,
            crop: Option<[u32; 4]>,
            layer: Option<&str>,
            most: u32,
            cache: Option<&Path>,
        ) -> Result<Self, Error> {
            let file = cache.filter(|_| most > 0).and_then(|dir| {
                let metadata = path.metadata().ok()?;
                let mut hash = std::collections::hash_map::DefaultHasher::new();
                (
                    path.canonicalize().ok()?,
                    metadata.len(),
                    metadata.modified().ok()?,
                    crop,
                    layer,
                    most,
                    MAGIC,
                )
                    .hash(&mut hash);
                Some(dir.join(format!("{:016x}.rgba", hash.finish())))
            });
            if let Some(found) = file.as_deref().and_then(|f| read(f, most)) {
                return Ok(Self::new(name, found));
            }
            let ext = path
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let mut part = if matches!(ext.as_str(), "ase" | "aseprite") {
                let doc = crate::AsepriteFile::open(path)?;
                match layer {
                    Some(l) => doc.render_frame_layer(0, l)?,
                    None => doc.render_frame(0)?,
                }
            } else {
                let image = horizon_graphics::Image::decode(
                    &fs::read(path)?,
                    horizon_graphics::Filter::Nearest,
                )
                .map_err(|e| Error::Io(e.to_string()))?;
                RgbaImage::new(image.width(), image.height(), image.rgba())?
            };
            if let Some([x, y, w, h]) = crop {
                part = part.crop(x, y, w, h)?;
            }
            if most > 0 && part.width.max(part.height) > most {
                part = part.shrink_to_fit(most)?;
            }
            if let Some(file) = file {
                let _ = keep(&file, &part);
            }
            Ok(Self::new(name, part))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transparent_border_does_not_change_the_visible_colour() {
        let src = RgbaImage::new(2, 1, vec![250, 80, 12, 255, 0, 0, 0, 0]).unwrap();
        assert_eq!(
            src.shrink_to_fit(1).unwrap().pixel(0, 0),
            Some([250, 80, 12, 127])
        );
    }
}
