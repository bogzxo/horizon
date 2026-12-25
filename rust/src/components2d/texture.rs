use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec2;

use crate::core::{Rect, shelf};
use crate::graphics::Image;

static NEXT_TEXTURE_ID: AtomicU64 = AtomicU64::new(1);

struct TextureData {
    image: Image,
    id: u64,
    #[cfg(feature = "effects")]
    silhouette: std::sync::Mutex<(u64, Vec<Rect>)>,
}

/// An [`Image`] with an identity the scene batcher can group by.
///
/// `Image` keeps its identity private, so every texture a sprite draws from is wrapped once,
/// and every clone of the wrapper shares that identity. Two sprites on the same
/// `SpriteTexture` land in one batch run, two wrappers around the same image do not.
#[derive(Clone)]
pub struct SpriteTexture(Arc<TextureData>);

impl SpriteTexture {
    pub fn new(image: Image) -> Self {
        Self(Arc::new(TextureData {
            image,
            id: NEXT_TEXTURE_ID.fetch_add(1, Ordering::Relaxed),
            #[cfg(feature = "effects")]
            silhouette: Default::default(),
        }))
    }

    /// Retain alpha runs with the source texture. Cropping happens per frame for atlas sprites.
    #[cfg(feature = "effects")]
    pub(super) fn shadows(
        &self,
        lights: &mut horizon_lighting::Lighting2D,
        source: Rect,
        dest: Rect,
        matrix: glam::Affine2,
        opacity: f32,
        height: f32,
    ) {
        if source.size().min_element() <= 0. || opacity <= 0. {
            return;
        }
        let image = self.image();
        let mut cache = self.0.silhouette.lock().unwrap_or_else(|e| e.into_inner());
        let revision = image.revision();
        if cache.0 != revision {
            let bytes = image.rgba();
            cache.1.clear();
            for (y, row) in bytes.chunks_exact(4 * image.width() as usize).enumerate() {
                let mut x = 0;
                while x < image.width() as usize {
                    if row[4 * x + 3] < 128 {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < image.width() as usize && row[4 * x + 3] >= 128 {
                        x += 1;
                    }
                    cache
                        .1
                        .push(Rect::new(start as f32, y as f32, (x - start) as f32, 1.));
                }
            }
            cache.0 = revision;
        }
        let scale = dest.size() / source.size();
        let mut last: Option<Rect> = None;
        let flush = |lights: &mut horizon_lighting::Lighting2D, r: Rect| {
            let p = matrix.transform_point2(dest.min() + (r.min() - source.min()) * scale);
            let x = matrix.transform_vector2(Vec2::X * r.width * scale.x);
            let y = matrix.transform_vector2(Vec2::Y * r.height * scale.y);
            lights.add_sprite_occluder(
                Rect::from_corners(
                    p + x.min(Vec2::ZERO) + y.min(Vec2::ZERO),
                    p + x.max(Vec2::ZERO) + y.max(Vec2::ZERO),
                ),
                opacity,
                height,
            );
        };
        let axis_aligned =
            matrix.matrix2.x_axis.y.abs() < 0.00001 || matrix.matrix2.x_axis.x.abs() < 0.00001;
        let first = cache.1.partition_point(|r| r.bottom() <= source.y);
        for run in &cache.1[first..] {
            if run.y >= source.bottom() {
                break;
            }
            let Some(r) = run.intersection(source) else {
                continue;
            };
            if !axis_aligned {
                // A long rotated run's AABB covers empty corners. Bound each covered texel instead.
                let mut x = r.x;
                while x < r.right() {
                    let end = (x.floor() + 1.).min(r.right());
                    if end <= x {
                        break;
                    }
                    flush(lights, Rect::new(x, r.y, end - x, r.height));
                    x = end;
                }
                continue;
            }
            if let Some(l) = last.as_mut()
                && l.x == r.x
                && l.width == r.width
                && l.bottom() == r.y
            {
                l.height += r.height;
            } else if let Some(old) = last.replace(r) {
                flush(lights, old);
            }
        }
        if let Some(r) = last {
            flush(lights, r);
        }
    }

    /// How many handles share this texture, for tests of who lets go of it when.
    #[cfg(test)]
    pub(super) fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    pub fn image(&self) -> &Image {
        &self.0.image
    }

    /// The identity used as `BatchTexture` id. Never zero, zero being the invalid texture.
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn size(&self) -> Vec2 {
        self.0.image.size()
    }

    /// Upload-independent picture shared by all clips of a grid sheet.
    #[cfg(feature = "assets")]
    pub fn from_grid(
        sheet: &crate::atlas::GridSpriteSheet,
    ) -> Result<Self, horizon_graphics::ImageError> {
        Image::from_rgba(
            sheet.width(),
            sheet.height(),
            sheet.image.pixels.clone(),
            horizon_graphics::Filter::Nearest,
        )
        .map(Self::new)
    }

    /// Wraps the page of an atlas, so frames cut from the atlas share a batch.
    #[cfg(feature = "assets")]
    pub fn from_atlas(atlas: &crate::atlas::SpriteAtlas) -> Self {
        Self::new(atlas.image().clone())
    }
}

impl From<Image> for SpriteTexture {
    fn from(image: Image) -> Self {
        Self::new(image)
    }
}

impl PartialEq for SpriteTexture {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}
impl Eq for SpriteTexture {}

impl fmt::Debug for SpriteTexture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpriteTexture")
            .field("id", &self.0.id)
            .field("size", &self.0.image.size())
            .finish()
    }
}

/// One picture of a sprite: a rectangle of a texture, in texels.
///
/// A frame cut out of a trimmed atlas knows where its pixels sat inside the frame they were
/// cut from (`offset`) and how big that frame was (`frame_size`). The renderer places the kept
/// pixels inside the full frame, so a pivot and a size mean the same for every frame of an
/// animation, trimmed or not.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpriteFrame {
    pub texture: SpriteTexture,
    /// The pixels to draw, in texels of the texture.
    pub source: Rect,
    /// Where the kept pixels sit in the original frame.
    pub offset: Vec2,
    /// Size of the original frame. The sprite's pivot and size refer to it.
    pub frame_size: Vec2,
}

impl SpriteFrame {
    pub fn new(texture: SpriteTexture, source: Rect) -> Self {
        Self {
            texture,
            source,
            offset: Vec2::ZERO,
            frame_size: source.size().abs(),
        }
    }

    /// The whole texture.
    pub fn whole(texture: SpriteTexture) -> Self {
        let size = texture.size();
        Self::new(texture, Rect::new(0.0, 0.0, size.x, size.y))
    }

    /// Pixels cut out of a larger frame, as a trimming packer leaves them.
    pub fn trimmed(texture: SpriteTexture, source: Rect, offset: Vec2, frame_size: Vec2) -> Self {
        Self {
            texture,
            source,
            offset,
            frame_size,
        }
    }

    /// Cuts a texture into equal cells, row by row from the top left, for sheets that were
    /// not packed into an atlas. Cells that would reach outside the texture are left out.
    pub fn grid(texture: &SpriteTexture, cell: Vec2, count: usize) -> Vec<Self> {
        let size = texture.size();
        if cell.x < 1.0 || cell.y < 1.0 {
            return Vec::new();
        }
        let columns = (size.x / cell.x).floor() as usize;
        let rows = (size.y / cell.y).floor() as usize;
        (0..columns * rows)
            .take(count)
            .map(|i| {
                let at = Vec2::new((i % columns) as f32, (i / columns) as f32) * cell;
                Self::new(texture.clone(), Rect::new(at.x, at.y, cell.x, cell.y))
            })
            .collect()
    }

    /// The kept pixels as an atlas packed them, with the trim it recorded.
    #[cfg(feature = "assets")]
    pub fn from_region(texture: &SpriteTexture, region: &crate::atlas::AtlasRegion) -> Self {
        Self {
            texture: texture.clone(),
            source: Rect::from_min_size(region.position, region.size),
            offset: region.offset,
            frame_size: region.frame_size,
        }
    }

    /// A named region of an atlas. `None` when the atlas has no such name.
    #[cfg(feature = "assets")]
    pub fn from_atlas(
        texture: &SpriteTexture,
        atlas: &crate::atlas::SpriteAtlas,
        name: &str,
    ) -> Option<Self> {
        atlas
            .region(name)
            .map(|region| Self::from_region(texture, &region))
    }
}


impl serde::Serialize for SpriteTexture {
    /// With a shelf it is this texture and what its picture is at the time.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match shelf::put(Arc::as_ptr(&self.0).addr(), || self.0.clone()) {
            Some(number) => (number, self.image()).serialize(serializer),
            None => self.image().serialize(serializer),
        }
    }
}

impl<'de> serde::Deserialize<'de> for SpriteTexture {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if !shelf::is_read() {
            return Image::deserialize(deserializer).map(Self::new);
        }
        let (number, image) = <(u32, Image)>::deserialize(deserializer)?;
        // The same one as long as it shows the same, so that sprites go on sharing a batch and the outline is known.
        let texture = shelf::get::<TextureData>(number).filter(|texture| texture.image.is_same(&image));
        Ok(texture.map_or_else(|| Self::new(image), Self))
    }
}
