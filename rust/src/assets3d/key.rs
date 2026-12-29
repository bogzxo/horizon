//! Names and checksums of cooked files, which a browser needs as well, though it has no disk to keep them on.

use glam::IVec2;
use twox_hash::XxHash3_64;

use super::{AssetPath, CookId};
use crate::render3d::nanite::{BUILDER_VERSION, CookOptions, HMESH_VERSION};
use crate::terrain::{Area, Part, tile_name};

/// Goes up when the same source gives another record, triangle mesh or texture than before. The cooker of the
/// meshes has a number of its own, [`BUILDER_VERSION`].
const SERVICE_VERSION: u32 = 3;

/// See [`RECORD`](super::cache::RECORD). A texture in blocks lies beside its picture, with its number in the extension.
pub const BC7: &str = "2.bc7";
pub const BC5: &str = "2.bc5";

/// What the mask of a ground is called among the cooked files of a finished game, which reads it as it is.
pub(crate) fn shipped_mask(path: &AssetPath) -> String {
    format!("mask-{}.png", Key::new("mask").part(path.as_str().as_bytes()).finish())
}

/// What a tile of heights is called there.
pub(crate) fn shipped_tile(folder: &AssetPath, tile: IVec2) -> String {
    format!("terrain-{}-{}", Key::new("terrain").part(folder.as_str().as_bytes()).finish(), tile_name(tile))
}

/// Stands for a piece of a terrain. The same ground has the same one.
pub(crate) fn part_key(part: &Part) -> CookId {
    let Area { min, max } = part.area();
    let key = [min.x, min.y, max.x, max.y].into_iter().fold(Key::new("piece of a terrain"), |key, number| key.number(number as u32));
    key.number(part.cell().to_bits()).part(bytemuck::cast_slice(part.numbers())).finish()
}

/// What a table of colours or a mask for the lens is called there, which are read as they are too.
pub(crate) fn shipped_look(path: &AssetPath) -> String {
    format!("look-{}", Key::new("look").part(path.as_str().as_bytes()).finish())
}

/// Collects what goes into a cooked file. Every part has its length in front, so parts cannot run together.
pub struct Key(blake3::Hasher);

impl Key {
    pub fn new(kind: &str) -> Self {
        Self(blake3::Hasher::new()).part(kind.as_bytes()).number(SERVICE_VERSION)
    }

    pub fn part(mut self, bytes: &[u8]) -> Self {
        self.0.update(&(bytes.len() as u64).to_le_bytes());
        self.0.update(bytes);
        self
    }

    pub fn number(self, number: u32) -> Self {
        self.part(&number.to_le_bytes())
    }

    /// The cooked file cannot tell with which options it was made, so its name has to.
    pub fn cooker(self, options: &CookOptions) -> Self {
        // Nothing is made with `sdf_resolution` yet, and until then it must not cook a mesh twice. `plant_sky` is in the mesh itself.
        let CookOptions { collision_error, sdf_resolution: _, min_grid_step, plant, packed, mixed_bricks, bricks, cut_leaves, last_bricks, last_triangles, whole_shells, finest_only, plant_sky: _ } = options;
        let key = self.number(BUILDER_VERSION)
            .number(HMESH_VERSION)
            .number(collision_error.to_bits())
            .number(min_grid_step.to_bits())
            .number(plant.map_or(0, |plant| plant.number()));
        let key = if *packed { key.number(1) } else { key };
        let key = if *mixed_bricks { key.number(2) } else { key };
        let key = if *cut_leaves { key.number(3) } else { key };
        let key = if *last_bricks { key.number(4) } else { key };
        let key = if *last_triangles { key.number(5) } else { key };
        let key = if *finest_only { key.number(6) } else { key };
        let key = if *whole_shells { key.number(8) } else { key };
        if *bricks == Default::default() {
            key
        } else {
            key.number(7).number(bricks.gaps.into()).number(bricks.fine_mm.into()).number(bricks.offsets.into())
        }
    }

    pub fn finish(self) -> CookId {
        CookId(self.0.finalize().into())
    }
}

/// A checksum for what is read back from the cache. It finds what a disk did to a file, and doesn't protect from anybody who
/// wants to change one.
pub fn checksum(bytes: &[u8]) -> [u8; 8] {
    XxHash3_64::oneshot(bytes).to_le_bytes()
}

/// The content of a file with its checksum behind it, `None` if it is another one now.
pub fn opened(mut bytes: Vec<u8>) -> Option<Vec<u8>> {
    let end = bytes.len().checked_sub(8)?;
    let seal = bytes.split_off(end);
    (checksum(&bytes)[..] == seal).then_some(bytes)
}
