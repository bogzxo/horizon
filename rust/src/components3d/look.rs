//! The files that the look of a picture comes from: tables of colours, and masks with the dirt on a lens. A
//! [`WorldEnvironment3D`] and a [`Camera3D`] name them, and whoever cooks for the world reads them.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{AssetPath, Camera3D, WorldEnvironment3D};
use crate::graphics::{Filter, Image};
use crate::render3d::{ColorTable, DirtMask, Lens3D, Look3D, Mask, TableShare};
use crate::scene::{Entity, SeenChanges, World};

/// What a file is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LookKind {
    /// A `.cube` file.
    Table,
    /// A picture that is bright where the lens is dirty.
    Dirt,
}

#[derive(Clone, Debug)]
pub(crate) enum LookFile {
    Table(Arc<ColorTable>),
    Dirt(Mask),
}

impl LookFile {
    pub fn read(bytes: &[u8], kind: LookKind) -> Result<Self, String> {
        match kind {
            // Some programs write the title in the letters of their country, which nobody needs here.
            LookKind::Table => {
                let table = ColorTable::parse(&String::from_utf8_lossy(bytes));
                table.map(|table| Self::Table(Arc::new(table))).map_err(|why| why.to_string())
            }
            LookKind::Dirt => {
                let picture = Image::decode(bytes, Filter::Linear).map_err(|why| why.to_string())?;
                let size = [picture.width(), picture.height()];
                let brightest = |[r, g, b, _]: &[u8; 4]| *r.max(g).max(b);
                let shades = picture.rgba().as_chunks::<4>().0.iter().map(brightest).collect();
                let mask = DirtMask::new(size, shades);
                let mask = mask.ok_or_else(|| format!("a mask has at most 4096 pixels each way, and this one {} x {}", size[0], size[1]))?;
                Ok(Self::Dirt(Mask(Arc::new(mask))))
            }
        }
    }

    /// Whether it is the very same one, and not one with the same content.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Table(a), Self::Table(b)) => Arc::ptr_eq(a, b),
            (Self::Dirt(a), Self::Dirt(b)) => a == b,
            _ => false,
        }
    }
}

/// What the environments and cameras of a world name, by kind and path. `None` for a file that isn't there yet.
#[derive(Default)]
pub struct LookFiles3D {
    files: BTreeMap<(LookKind, AssetPath), Option<LookFile>>,
    /// Up to where the changes of the world are read.
    looked: SeenChanges,
}

/// The files that this entity names.
pub(crate) fn look_files(entity: &Entity) -> impl Iterator<Item = (LookKind, &AssetPath)> {
    let tables = entity.components::<WorldEnvironment3D>().map(|world| (LookKind::Table, &world.lut));
    let masks = entity.components::<Camera3D>().map(|camera| (LookKind::Dirt, &camera.lens_dirt_mask));
    tables.chain(masks).filter(|(_, path)| !path.is_empty())
}

impl LookFiles3D {
    /// Looks through what has changed in the world for files that are new, and gives all of them.
    pub(crate) fn wanted(&mut self, world: &World) -> impl Iterator<Item = (&(LookKind, AssetPath), &mut Option<LookFile>)> {
        let files = &mut self.files;
        let mut look = |entity: &Entity| {
            for (kind, path) in look_files(entity) {
                let key = (kind, path.clone());
                files.entry(key).or_insert(None);
            }
        };
        match world.changes_since(&mut self.looked) {
            Some(changes) => changes.filter_map(|slot| world.entity_in(slot)).for_each(|(_, entity)| look(entity)),
            None => world.iter().for_each(|(_, entity)| look(entity)),
        }
        self.files.iter_mut()
    }

    fn get(&self, kind: LookKind, path: &AssetPath) -> Option<&LookFile> {
        // Most scenes have none, and this is asked for each view.
        if path.is_empty() {
            return None;
        }
        self.files.get(&(kind, path.clone()))?.as_ref()
    }

    /// The table of a `.cube` file, once it is read.
    pub fn table(&self, path: &AssetPath) -> Option<Arc<ColorTable>> {
        match self.get(LookKind::Table, path)? {
            LookFile::Table(table) => Some(table.clone()),
            LookFile::Dirt(_) => None,
        }
    }

    /// The mask in a picture, once it is read.
    pub fn dirt(&self, path: &AssetPath) -> Option<Mask> {
        match self.get(LookKind::Dirt, path)? {
            LookFile::Dirt(mask) => Some(mask.clone()),
            LookFile::Table(_) => None,
        }
    }
}

impl WorldEnvironment3D {
    /// What it does to the finished colours. A table counts as soon as `files` has it.
    pub fn look(&self, files: Option<&LookFiles3D>) -> Look3D {
        let share = self.lut_amount.clamp(0.0, 1.0);
        let table = files.filter(|_| share > 0.0).and_then(|files| files.table(&self.lut));
        Look3D {
            lift: self.lift,
            // The renderer divides by it, and code can set what makes no sense.
            gamma: self.gamma.max(glam::Vec3::splat(0.01)),
            gain: self.gain.max(glam::Vec3::ZERO),
            saturation: self.saturation.max(0.0),
            contrast: self.contrast.max(0.0),
            tables: [table.map(|table| TableShare { table, share }), None],
        }
    }
}

impl Camera3D {
    /// What stands between the world and the picture. Until `files` has its mask the usual one is there.
    pub fn lens(&self, files: Option<&LookFiles3D>) -> Lens3D {
        let share = |value: f32| value.clamp(0.0, 1.0);
        Lens3D {
            vignette: share(self.vignette),
            aberration: share(self.chromatic_aberration),
            dirt: share(self.lens_dirt),
            dirt_mask: files.filter(|_| self.lens_dirt > 0.0).and_then(|files| files.dirt(&self.lens_dirt_mask)),
            aperture: self.aperture.max(0.0),
            focus_distance: self.focus_distance.max(0.01),
            blades: self.aperture_blades,
            motion_blur: share(self.motion_blur),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn an_environment_and_a_camera_that_say_nothing_leave_the_picture_as_it_is() {
        assert!(WorldEnvironment3D::default().look(None).is_neutral());
        let lens = Camera3D::default().lens(None);
        assert_eq!((lens.aperture, lens.motion_blur, lens.dirt), (0.0, 0.0, 0.0), "nothing that takes a pass of its own");
        assert_eq!((lens.vignette, lens.aberration), (0.15, 0.1));
        let plain = Camera3D { vignette: 0.0, chromatic_aberration: 0.0, ..Default::default() };
        assert_eq!(plain.lens(None), Lens3D::default());
    }

    #[test]
    fn the_files_of_a_world_are_found_and_used() {
        let mut world = World::new();
        let (sky, eye) = (world.spawn("Sky"), world.spawn("Eye"));
        let environment = WorldEnvironment3D { lut: AssetPath::new("warm.cube"), lut_amount: 0.5, saturation: 0.8, ..Default::default() };
        let camera = Camera3D { lens_dirt: 0.4, lens_dirt_mask: AssetPath::new("dust.png"), ..Default::default() };
        world.add(sky, environment.clone());
        world.add(eye, camera.clone());
        let mut files = LookFiles3D::default();
        assert_eq!(files.wanted(&world).count(), 2);
        assert_eq!(environment.look(Some(&files)).tables, [None, None], "it isn't read yet");
        assert_eq!(camera.lens(Some(&files)).dirt_mask, None);

        let cube = b"TITLE \"warm\"\nLUT_1D_SIZE 2\n0.1 0 0\n1 1 0.5\n";
        let mut picture = vec![];
        let pixels = image::RgbaImage::from_fn(2, 1, |x, _| image::Rgba([0, 200 * x as u8, 10, 255]));
        pixels.write_to(&mut std::io::Cursor::new(&mut picture), image::ImageFormat::Png).unwrap();
        for ((kind, _), file) in files.wanted(&world) {
            let bytes = if *kind == LookKind::Table { &cube[..] } else { &picture };
            *file = Some(LookFile::read(bytes, *kind).unwrap());
        }
        let look = environment.look(Some(&files));
        let one = look.tables[0].as_ref().unwrap();
        assert_eq!((one.share, look.saturation), (0.5, 0.8));
        assert!(one.table.at(Vec3::ZERO).distance(Vec3::new(0.1, 0.0, 0.0)) < 1e-6);
        assert_eq!(look, environment.look(Some(&files)), "the same table each time, so that it is baked once");
        let mask = camera.lens(Some(&files)).dirt_mask.unwrap();
        assert_eq!((mask.0.size(), mask.0.shades()), ([2, 1], &[10, 200][..]));
        assert!(LookFile::read(b"LUT_3D_SIZE 2\n0 0 0\n", LookKind::Table).is_err_and(|why| why.contains('8')));
        assert!(LookFile::read(b"no picture", LookKind::Dirt).is_err());
    }

    #[test]
    fn a_focal_length_goes_before_the_angle_of_view() {
        let camera = Camera3D { focal_length: 50.0, ..Default::default() };
        let crate::render3d::Projection3D::Perspective { fov } = camera.projection() else { panic!("a perspective") };
        assert!((fov - 26.99).abs() < 0.01, "{fov}");
        assert_eq!(Camera3D::default().projection(), crate::render3d::Projection3D::Perspective { fov: 70.0 });
    }
}
