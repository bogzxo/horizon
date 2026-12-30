//! The files that the look of a picture comes from: tables of colours, masks with the dirt on a lens, strands of hair and what is
//! painted on models. An [`Environment3D`], a [`Camera3D`], a [`Hair3D`] and a [`Growth3D`] name them, and whoever cooks for the world
//! reads them.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{AssetPath, Camera3D, Environment3D, EnvironmentPresets3D, Growth3D, GrowthFile3D, Hair3D, painted_parts};
use crate::graphics::{Filter, Image};
use crate::render3d::hair::Groom;
use crate::render3d::{ColorTable, DirtMask, Lens3D, Look3D, Mask, Settings3D, TableShare, mix_kelvin};
use crate::scene::{Entity, SeenChanges, World};

/// What a file is read as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LookKind {
    /// A `.cube` file.
    Table,
    /// A picture that is bright where the lens is dirty.
    Dirt,
    /// A `.groom` file.
    Groom,
    /// A `.growth` file.
    Growth,
}

#[derive(Clone, Debug)]
pub(crate) enum LookFile {
    Table(Arc<ColorTable>),
    Dirt(Mask),
    Groom(Arc<Groom>),
    Growth {
        paint: Arc<GrowthFile3D>,
        stamp: Option<(Option<std::time::SystemTime>, u64)>,
    },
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
                let mask = mask.ok_or_else(|| format!("a mask can have at most 4096 pixels per side, this one has {} x {}", size[0], size[1]))?;
                Ok(Self::Dirt(Mask(Arc::new(mask))))
            }
            LookKind::Growth => GrowthFile3D::read(bytes).map(|growth| Self::Growth { paint: Arc::new(growth), stamp: None }),
            LookKind::Groom => Groom::read(bytes).map(|groom| Self::Groom(Arc::new(groom))).map_err(|why| why.to_string()),
        }
    }

    /// Whether it is the very same one, and not one with the same content.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Table(a), Self::Table(b)) => Arc::ptr_eq(a, b),
            (Self::Dirt(a), Self::Dirt(b)) => a == b,
            (Self::Groom(a), Self::Groom(b)) => Arc::ptr_eq(a, b),
            (Self::Growth { paint: a, .. }, Self::Growth { paint: b, .. }) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// What the environments, cameras and figures of a world name, by kind and path. `None` for a file that isn't there yet.
#[derive(Default)]
pub struct LookFiles3D {
    files: BTreeMap<(LookKind, AssetPath), Option<LookFile>>,
    /// Up to where the changes of the world are read.
    looked: SeenChanges,
    /// Grooms that are being read for the first time. A scene counts as loaded only when its figures have their hair.
    pub(crate) grooms_to_come: usize,
    pub(crate) growth_to_come: bool,
    /// Grooms that can't be read, each with one sentence about why. The figures keep their cards.
    pub(crate) lost_grooms: BTreeMap<AssetPath, String>,
}

/// The files that this entity names.
pub(crate) fn look_files(entity: &Entity) -> impl Iterator<Item = (LookKind, AssetPath)> {
    let tables = entity.components::<Environment3D>().flat_map(|world| {
        let before = world.grading.lut_before.iter().map(|(path, _)| path);
        before.chain([&world.grading.lut]).map(|path| (LookKind::Table, path))
    });
    let masks = entity.components::<Camera3D>().map(|camera| (LookKind::Dirt, &camera.lens_dirt_texture));
    // A browser draws the cards.
    let grooms = entity.components::<Hair3D>().filter(|_| cfg!(not(target_arch = "wasm32"))).map(|hair| (LookKind::Groom, &hair.groom));
    let growths = entity.components::<Growth3D>().map(|growth| (LookKind::Growth, painted_parts(&growth.painted).0));
    tables.chain(masks).chain(grooms).map(|(kind, path)| (kind, path.clone())).chain(growths.map(|(kind, path)| (kind, AssetPath::new(path)))).filter(|(_, path)| !path.is_empty())
}

impl LookFiles3D {
    /// Looks through what has changed in the world for files that are new, and gives all of them.
    pub(crate) fn wanted(&mut self, world: &World) -> impl Iterator<Item = (&(LookKind, AssetPath), &mut Option<LookFile>)> {
        let files = &mut self.files;
        // Volumes and scripts go over to those of the presets, and nobody wants to see one come in late.
        let presets = world.resources.get::<EnvironmentPresets3D>();
        for path in presets.into_iter().flat_map(EnvironmentPresets3D::tables) {
            let key = (LookKind::Table, path.clone());
            files.entry(key).or_insert(None);
        }
        let mut look = |entity: &Entity| {
            for key in look_files(entity) {
                files.entry(key).or_insert(None);
            }
        };
        match world.changes_since(&mut self.looked) {
            Some(changes) => changes.filter_map(|slot| world.entity_in(slot)).for_each(|(_, entity)| look(entity)),
            None => world.iter().for_each(|(_, entity)| look(entity)),
        }
        self.files.iter_mut()
    }

    /// Notes whether a groom can be read, and says so in the log when that is new.
    pub(crate) fn note_groom(&mut self, path: &AssetPath, fault: Option<String>) {
        let fault = fault.map(|why| format!("The hair cards of a figure are drawn in place of its strands, because the file can't be read: {why}"));
        match fault {
            None => {
                self.lost_grooms.remove(path);
            }
            Some(fault) if self.lost_grooms.get(path) == Some(&fault) => {}
            Some(fault) => {
                crate::core::log_error!("{fault}.");
                self.lost_grooms.insert(path.clone(), fault);
            }
        }
    }

    /// Why a figure still goes without the strands of this file, if nothing is wrong with it.
    pub(crate) fn awaits_groom(&self, path: &AssetPath) -> Option<&'static str> {
        match self.files.get(&(LookKind::Groom, path.clone())) {
            _ if self.lost_grooms.contains_key(path) => None,
            Some(Some(_)) => None,
            Some(None) => Some("is still being read"),
            None => Some("hasn't been requested"),
        }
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
            _ => None,
        }
    }

    /// The mask in a picture, once it is read.
    pub fn dirt(&self, path: &AssetPath) -> Option<Mask> {
        match self.get(LookKind::Dirt, path)? {
            LookFile::Dirt(mask) => Some(mask.clone()),
            _ => None,
        }
    }

    /// The strands of a `.groom` file, once they are read.
    pub fn groom(&self, path: &AssetPath) -> Option<Arc<Groom>> {
        match self.get(LookKind::Groom, path)? {
            LookFile::Groom(groom) => Some(groom.clone()),
            _ => None,
        }
    }

    /// Whether a requested growth paint file is still being read.
    pub fn awaits_growth(&self) -> bool {
        self.growth_to_come
    }

    /// What is painted in a `.growth` file, once it is read.
    pub fn growth(&self, path: &AssetPath) -> Option<&Arc<GrowthFile3D>> {
        match self.get(LookKind::Growth, path)? {
            LookFile::Growth { paint, .. } => Some(paint),
            _ => None,
        }
    }
}

impl Environment3D {
    /// What it does to the finished colours. A table counts as soon as `files` has it.
    pub fn look(&self, files: Option<&LookFiles3D>) -> Look3D {
        let grading = &self.grading;
        let table = |path: &AssetPath, share: f32| {
            let share = share.clamp(0.0, 1.0);
            let table = files.filter(|_| share > 0.0)?.table(path)?;
            Some(TableShare { table, share })
        };
        let before = grading.lut_before.as_ref().and_then(|(path, share)| table(path, *share));
        Look3D {
            lift: grading.lift,
            // The renderer divides by it, and code can set what makes no sense.
            gamma: grading.gamma.max(glam::Vec3::splat(0.01)),
            gain: grading.gain.max(glam::Vec3::ZERO),
            saturation: grading.saturation.max(0.0),
            contrast: grading.contrast.max(0.0),
            tables: [table(&grading.lut, grading.lut_intensity), before],
        }
    }
}

/// Makes the colors of a view duller and cooler by the weather. `response` is what the scene says about it, and `gloom` how dark the
/// weather is.
pub(crate) fn answer_the_storm(settings: &mut Settings3D, response: f32, gloom: f32) {
    let share = (response.clamp(0.0, 1.0) * gloom.clamp(0.0, 1.0)).max(0.0);
    if share > 0.0 {
        settings.look.saturation *= 1.0 - 0.4 * share;
        settings.look.contrast *= 1.0 - 0.06 * share;
        settings.white_temperature = mix_kelvin(settings.white_temperature, settings.white_temperature * 0.86, share);
    }
}

/// How dark the weather is, from 0 to 1. A sky that is half open doesn't count, and a cloudburst counts more than the clouds alone.
pub(crate) fn gloom(clouds: f32, rain: f32) -> f32 {
    let covered = ((clouds - 0.5) * 2.0).clamp(0.0, 1.0);
    (covered * covered * 0.45 + rain.clamp(0.0, 1.0) * 0.55).min(1.0)
}

impl Camera3D {
    /// What stands between the world and the picture. Until `files` has its mask the usual one is there.
    pub fn lens(&self, files: Option<&LookFiles3D>) -> Lens3D {
        let share = |value: f32| value.clamp(0.0, 1.0);
        Lens3D {
            vignette: share(self.vignette),
            aberration: share(self.chromatic_aberration),
            dirt: share(self.lens_dirt_intensity),
            dirt_mask: files.filter(|_| self.lens_dirt_intensity > 0.0).and_then(|files| files.dirt(&self.lens_dirt_texture)),
            aperture: self.aperture.unwrap_or(0.0).max(0.0),
            focus_distance: self.focus_distance.max(0.01),
            blades: self.bokeh_blades,
            motion_blur: share(self.motion_blur),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::EnvironmentGrading3D;
    use glam::Vec3;

    #[test]
    fn an_environment_and_a_camera_that_say_nothing_leave_the_picture_as_it_is() {
        assert!(Environment3D::default().look(None).is_neutral());
        assert_eq!(Camera3D::default().lens(None), Lens3D::default());
    }

    #[test]
    fn a_storm_takes_color_away_and_a_scene_can_refuse() {
        let seen = |response, clouds, rain| {
            let mut settings = Settings3D::default();
            answer_the_storm(&mut settings, response, gloom(clouds, rain));
            (settings.look.saturation, settings.white_temperature)
        };
        let clear = seen(1.0, 0.4, 0.0);
        assert_eq!(clear, (1.0, Settings3D::default().white_temperature));
        assert_eq!(seen(0.0, 1.0, 1.0), clear);
        let (overcast, half, whole) = (seen(1.0, 1.0, 0.0), seen(0.5, 1.0, 1.0), seen(1.0, 1.0, 1.0));
        assert!((whole.0 - 0.6).abs() < 1e-5 && (half.0 - 0.8).abs() < 1e-5, "{half:?} {whole:?}");
        assert!(clear.1 > overcast.1 && overcast.1 > whole.1 && whole.1 > 5000.0, "{overcast:?} {whole:?}");
        assert_eq!(seen(f32::NAN, 1.0, 1.0), clear);
    }

    #[test]
    fn the_files_of_a_world_are_found_and_used() {
        let mut world = World::new();
        let (sky, eye) = (world.spawn("Sky"), world.spawn("Eye"));
        let lut = AssetPath::new("warm.cube");
        let grading = EnvironmentGrading3D { lut, lut_intensity: 0.5, saturation: 0.8, ..Default::default() };
        let environment = Environment3D { grading, ..Default::default() };
        let camera = Camera3D { lens_dirt_intensity: 0.4, lens_dirt_texture: AssetPath::new("dust.png"), ..Default::default() };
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
        // On the way to a scene without one, half of it is left.
        let grading = EnvironmentGrading3D { lut_before: Some((AssetPath::new("warm.cube"), 0.25)), ..Default::default() };
        let look = Environment3D { grading, ..Default::default() }.look(Some(&files));
        assert_eq!((look.tables[0].is_none(), look.tables[1].as_ref().unwrap().share), (true, 0.25));
        assert!(LookFile::read(b"LUT_3D_SIZE 2\n0 0 0\n", LookKind::Table).is_err_and(|why| why.contains('8')));
        assert!(LookFile::read(b"no picture", LookKind::Dirt).is_err());
    }

    #[test]
    fn a_focal_length_goes_before_the_angle_of_view() {
        let camera = Camera3D { focal_length: Some(50.0), ..Default::default() };
        let crate::render3d::Projection3D::Perspective { fov } = camera.projection() else { panic!("a perspective") };
        assert!((fov - 26.99).abs() < 0.01, "{fov}");
        assert_eq!(Camera3D::default().projection(), crate::render3d::Projection3D::Perspective { fov: 70.0 });
    }
}
