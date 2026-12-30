//! A thumbnail of models, drawn by the processor, so it needs no renderer and no window. It is made from the file of a model as it
//! is, which waits for no cooking, or from the coarse level that the renderer has of a mesh that is cooked anyway, with small levels
//! of its textures.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use glam::{Affine3, Affine3A, Vec2, Vec3, Vec4};
use horizon_graphics::{Filter, Image};
use rayon::prelude::*;

use super::surface::{Files, Spot, Surface};
use crate::assets3d::{CookedMesh, TextureFile, flatten};
use crate::components3d::{GarmentFile, Material3D, Materials3D};
use crate::render3d::nanite::gpu::{CLUSTER_BRICKS, PAGE_BYTES};
use crate::render3d::nanite::mesh3d::import::{
    FolderFiles, ImportFiles, ImportedImage, ImportedMaterial, ImportedModel, import,
};
use crate::render3d::nanite::payload::ClusterReader;

/// How many samples a pixel has along each axis.
const SAMPLES: usize = 3;
/// The empty rim, in pixels.
const RIM: f32 = 2.0;
/// The largest level of a texture that is read for it, and how large one out of a file may stay. Thin leaves would go under in a
/// smaller one.
const TEXTURE: u32 = 256;
const OWN_TEXTURE: u32 = 512;

/// What a model without a color has here, as a screen shows it.
pub const GREY: [f32; 3] = [0.86, 0.87, 0.9];

/// From the light that a material sends back to what a screen shows.
pub fn shown(color: [f32; 4]) -> [f32; 3] {
    [color[0], color[1], color[2]].map(|part| part.clamp(0.0, 1.0).powf(1.0 / 2.2))
}

/// A small level of a texture, as a screen shows it.
struct Texels {
    wide: usize,
    high: usize,
    rgba: Vec<u8>,
}

impl Texels {
    fn read(file: &TextureFile) -> Option<Self> {
        let mut read = file.load_from(TEXTURE).ok()?;
        let (side, rgba) = (read.size as usize, read.mips.drain(..).next()?);
        (side > 0 && rgba.len() == side * side * 4).then_some(Self {
            wide: side,
            high: side,
            rgba,
        })
    }

    fn of(image: ImportedImage) -> Option<Self> {
        let image =
            Image::from_rgba(image.width, image.height, image.pixels, Filter::Linear).ok()?;
        let small = shrink(&image, OWN_TEXTURE);
        Some(Self {
            wide: small.width() as usize,
            high: small.height() as usize,
            rgba: small.rgba(),
        })
    }

    /// The color at a place, and how much of the surface is there.
    fn at(&self, uv: Vec2) -> (Vec3, f32) {
        // The texture goes on beside itself.
        let place = uv - uv.floor();
        let along = |at: f32, count: usize| ((at * count as f32) as usize).min(count - 1);
        self.texel(along(place.y, self.high) * self.wide + along(place.x, self.wide))
    }

    fn texel(&self, number: usize) -> (Vec3, f32) {
        let [red, green, blue, alpha] =
            [0, 1, 2, 3].map(|at| f32::from(self.rgba[number * 4 + at]) / 255.0);
        (Vec3::new(red, green, blue), alpha)
    }

    /// The color of all that isn't cut out.
    fn mean(&self, cutout: f32) -> Option<Vec3> {
        let there = (0..self.wide * self.high)
            .map(|at| self.texel(at))
            .filter(|(_, alpha)| *alpha >= cutout);
        let (sum, count) = there.fold((Vec3::ZERO, 0), |(sum, count), (color, _)| {
            (sum + color, count + 1)
        });
        (count > 0).then(|| sum / count as f32)
    }
}

/// What a triangle looks like.
#[derive(Clone, Copy)]
struct Paint {
    color: Vec3,
    /// One with a texture has the number of it, where its corners lie on it, and how much has to be there not to be a hole.
    texture: Option<(usize, [Vec2; 3], f32)>,
    /// Where its corners lie on the texture coordinates of a [`Surface`], which gives the color then.
    surface: Option<(usize, [Vec2; 3])>,
}

/// No triangle.
const NONE: u32 = u32::MAX;

/// All that is on one thumbnail: models, as [`Self::of_file`] reads one or [`Self::add_model`] adds them, and shapes of one color.
pub struct ThumbnailScene {
    side: usize,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    /// One for each triangle.
    paints: Vec<Paint>,
    textures: Vec<Texels>,
    /// With a surface: how the corners are turned, and what it is made of.
    normals: Vec<Vec3>,
    surfaces: Vec<Surface>,
    bone_weights: Vec<u8>,
    colors: Option<Vec<[u8; 4]>>,
    /// The way to the eye.
    back: Vec3,
    /// Whether a dark one gets more light, so that it can be seen on a dark card.
    brightens: bool,
}

enum ModelLook<'a> {
    Asset,
    Garment(Option<&'a Material3D>),
}

/// The files of a project, and which of them a model named.
struct Reader {
    files: FolderFiles,
    root: PathBuf,
    named: RefCell<Vec<PathBuf>>,
}

impl ImportFiles for Reader {
    fn folder(&self) -> &str {
        self.files.folder()
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        // Also one that isn't there, because it changes the thumbnail when it comes.
        self.named.borrow_mut().push(self.root.join(path));
        self.files.read(path)
    }
}

impl ThumbnailScene {
    /// For a thumbnail of `side` by `side` pixels.
    pub fn new(side: u32) -> Self {
        let side = side.max(1) as usize;
        Self {
            side,
            positions: Vec::new(),
            triangles: Vec::new(),
            paints: Vec::new(),
            textures: Vec::new(),
            normals: Vec::new(),
            surfaces: Vec::new(),
            bone_weights: Vec::new(),
            colors: None,
            back: Vec3::new(0.6, 0.5, 1.0).normalize(),
            brightens: true,
        }
    }

    /// A garment from the front, with its fabric on it. With it come the files it was made from, without the garment file itself. The
    /// fabric needs a material file that `materials` has. Without one the garment looks as its model has it.
    ///
    /// # Errors
    /// A sentence that says why the model can't be read.
    pub fn of_garment(
        side: u32,
        root: &Path,
        garment: &GarmentFile,
        materials: &Materials3D,
    ) -> Result<(Self, Vec<PathBuf>), String> {
        let fabric = materials.get(&garment.fabric);
        let (mut shape, mut named) = Self::load(side, root, garment.model.as_str(), ModelLook::Garment(fabric.map(|fabric| &**fabric)))?;
        let family = materials.family(&garment.fabric);
        named.extend(family.map(|path| root.join(path.as_str())));
        shape.back = (shape.back.with_y(0.0) + Vec3::Y * 0.12).normalize();
        shape.brightens = false;
        Ok((shape, named))
    }

    /// A ball of 30 cm with this material on it, in the light of a room. The material is as it looks, with the fields of its file, see
    /// [`Materials3D::get`]. With it come the textures it was made from. The weave, brushed metal and a layer aren't drawn.
    ///
    /// # Errors
    /// A sentence, if the folder of the project can't be read.
    pub fn of_material(side: u32, root: &Path, look: &Material3D) -> Result<(Self, Vec<PathBuf>), String> {
        const ROUND: u32 = 64;
        const UP: u32 = 32;
        const RADIUS: f32 = 0.15;
        let mut files = Files::new(root)?;
        let mut shape = Self::new(side);
        // The texture goes round twice, so a repeat is about square.
        let metres = std::f32::consts::PI * RADIUS;
        shape.surfaces.push(Surface::new(look.clone(), metres, &mut files, None));
        let uv = |x: u32, y: u32| Vec2::new(x as f32 * 2.0 / ROUND as f32, y as f32 / UP as f32);
        for y in 0..=UP {
            for x in 0..=ROUND {
                let (round, down) = (uv(x, y).x * std::f32::consts::PI, uv(x, y).y * std::f32::consts::PI);
                let normal = Vec3::new(round.sin() * down.sin(), down.cos(), round.cos() * down.sin());
                shape.normals.push(normal);
                shape.positions.push((normal * RADIUS).to_array());
            }
        }
        for (x, y) in (0..UP).flat_map(|y| (0..ROUND).map(move |x| (x, y))) {
            let corner = |right: u32, below: u32| ((y + below) * (ROUND + 1) + x + right, uv(x + right, y + below));
            for corners in [[corner(0, 0), corner(0, 1), corner(1, 1)], [corner(0, 0), corner(1, 1), corner(1, 0)]] {
                shape.triangles.push(corners.map(|(at, _)| at));
                let surface = Some((0, corners.map(|(_, uv)| uv)));
                shape.paints.push(Paint { color: Vec3::ONE, texture: None, surface });
            }
        }
        shape.back = Vec3::new(0.0, 0.18, 1.0).normalize();
        shape.brightens = false;
        Ok((shape, files.named))
    }

    /// A model as it is in its file, `name` from the folder of the project. It isn't cooked for that. With it come the files it was
    /// read from.
    pub fn of_file(side: u32, root: &Path, name: &str) -> Result<(Self, Vec<PathBuf>), String> {
        Self::load(side, root, name, ModelLook::Asset)
    }

    /// Garment slots use the same material preview as the ball, with the garment's fabric on the first slot.
    fn load(side: u32, root: &Path, name: &str, look: ModelLook<'_>) -> Result<(Self, Vec<PathBuf>), String> {
        let files =
            FolderFiles::in_project(root, name).map_err(|error| format!("{name}: {error}"))?;
        let reader = Reader {
            files,
            root: root.to_owned(),
            named: RefCell::default(),
        };
        let bytes = reader
            .read(name)
            .map_err(|error| format!("{name}: {error}"))?;
        let mut model = import(name, &bytes, &reader).map_err(|error| error.to_string())?;
        drop(bytes);
        let mut images: Vec<_> = std::mem::take(&mut model.images)
            .into_iter()
            .map(Some)
            .collect();
        let (mesh, slots) = flatten(&model).map_err(|error| format!("{name}: {error}"))?;

        let mut shape = Self::new(side);
        let mut named = reader.named.into_inner();
        let mut surface_slots = vec![None; slots.len()];
        if let ModelLook::Garment(fabric) = look {
            let uv = |at: u32| mesh.uvs.get(at as usize).copied().unwrap_or_default();
            let mut sizes = vec![(0.0, 0.0); slots.len()];
            for (&[a, b, c], &slot) in mesh.indices.iter().zip(&mesh.triangle_slots) {
                let [p, q, r] = [a, b, c].map(|at| mesh.positions[at as usize]);
                if let Some((area, on_texture)) = sizes.get_mut(usize::from(slot)) {
                    *area += (q - p).cross(r - p).length();
                    *on_texture += (uv(b) - uv(a)).perp_dot(uv(c) - uv(a)).abs();
                }
            }
            let mut files = Files::new(root)?;
            for (at, slot) in slots.iter().enumerate() {
                let imported = slot.and_then(|index| model.materials.get(index));
                let fabric = fabric.filter(|_| at == 0);
                if let Some(look) = fabric.cloned().or_else(|| imported.map(Material3D::from_model)) {
                    let (area, on_texture) = sizes[at];
                    let metres = if on_texture > 0.0 { (area / on_texture).sqrt() } else { 1.0 };
                    surface_slots[at] = Some(shape.surfaces.len());
                    shape.surfaces.push(Surface::new(look, metres, &mut files, imported.map(|of| (of, images.as_slice()))));
                }
            }
            named.append(&mut files.named);
            shape.normals = mesh.normals;
            shape.bone_weights = mesh.influences.iter().map(|influence| influence.weights.into_iter().max().unwrap_or(255)).collect();
            shape.back = front_of(&model);
        }
        let mut numbers = HashMap::new();
        let mut paint = |(at, slot): (usize, &Option<usize>)| {
            if surface_slots[at].is_some() {
                return None;
            }
            let material = model.materials.get((*slot)?)?;
            let texture = material.base_color_map.and_then(|map| {
                *numbers.entry(map).or_insert_with(|| {
                    shape
                        .textures
                        .push(Texels::of(images.get_mut(map)?.take()?)?);
                    Some(shape.textures.len() - 1)
                })
            });
            Some((material, texture))
        };
        let looks: Vec<_> = slots.iter().enumerate().map(&mut paint).collect();
        shape.positions = mesh.positions.iter().map(|at| at.to_array()).collect();
        for (number, triangle) in mesh.indices.iter().enumerate() {
            let corners = triangle.map(|at| at as usize);
            let slot = mesh
                .triangle_slots
                .get(number)
                .map_or(0, |slot| usize::from(*slot));
            let (material, texture) = looks.get(slot).copied().flatten().unzip();
            let uvs = corners.map(|at| mesh.uvs.get(at).copied().unwrap_or_default());
            let own = corners.map(|at| mesh.colors.as_ref()?.get(at).copied());
            let mut paint = painted(material, texture.flatten(), uvs, own);
            paint.surface = surface_slots.get(slot).copied().flatten().map(|surface| (surface, uvs));
            shape.paints.push(paint);
        }
        if !shape.surfaces.is_empty() {
            shape.colors = mesh.colors;
        }
        shape.triangles = mesh.indices;
        Ok((shape, named))
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// Shows how the surfaces look when they are wet and open to rain.
    pub fn in_rain(mut self) -> Self {
        for surface in &mut self.surfaces {
            surface.rain = true;
        }
        self
    }

    /// The corners of the box around everything that has a surface. `None` when nothing has one.
    pub fn span(&self) -> Option<[Vec3; 2]> {
        let corners = self.triangles.iter().flatten();
        let used = corners.filter_map(|at| self.positions.get(*at as usize));
        let used = used.map(|at| Vec3::from(*at)).filter(|at| at.is_finite());
        used.fold(None, |span, at| {
            let [low, high] = span.unwrap_or([at; 2]);
            Some([low.min(at), high.max(at)])
        })
    }

    /// Something in one color.
    pub fn add(
        &mut self,
        place: Affine3,
        positions: impl Iterator<Item = Vec3>,
        triangles: &[[u32; 3]],
        color: [f32; 3],
    ) {
        let first = self.positions.len() as u32;
        self.positions
            .extend(positions.map(|at| place.transform_point3(at).to_array()));
        self.triangles.extend(
            triangles
                .iter()
                .map(|triangle| triangle.map(|at| first.saturating_add(at))),
        );
        let paint = Paint {
            color: color.into(),
            texture: None,
            surface: None,
        };
        self.paints.resize(self.triangles.len(), paint);
    }

    /// A model with the colors and textures of its materials, or all of it in the color of the entity.
    pub fn add_model(&mut self, place: Affine3, cooked: &CookedMesh, color: Option<[f32; 3]>) {
        if self.add_level(place, cooked, color).is_some() {
            return;
        }
        // From afar a plant isn't made of triangles, and a damaged file has none. What physics uses is always there.
        let (mesh, first) = (&cooked.collision, self.triangles.len());
        self.add(
            place,
            mesh.positions.iter().map(|at| Vec3::from(*at)),
            &mesh.indices,
            color.unwrap_or(GREY),
        );
        if color.is_none() {
            let colors = mean_colors(cooked);
            for (number, paint) in self.paints[first..].iter_mut().enumerate() {
                let slot = mesh.slots.get(number).copied().unwrap_or(0);
                paint.color = colors
                    .get(usize::from(slot))
                    .copied()
                    .unwrap_or(GREY.into());
            }
        }
    }

    /// The level of the mesh whose mistakes are smaller than a sample. `None`, with nothing added, when it can't be had.
    fn add_level(
        &mut self,
        place: Affine3,
        cooked: &CookedMesh,
        color: Option<[f32; 3]>,
    ) -> Option<()> {
        let mesh = &cooked.mesh;
        let header = mesh.header();
        let size = Vec3::from(header.bounds_max) - Vec3::from(header.bounds_min);
        let error = size.max_element() / (self.side * SAMPLES) as f32;
        let seen = mesh
            .clusters()
            .iter()
            .filter(|cluster| cluster.self_error <= error && error < cluster.parent_error);
        let mut seen: Vec<_> = seen.collect();
        if seen.is_empty()
            || seen
                .iter()
                .any(|cluster| cluster.layout_bits & CLUSTER_BRICKS != 0)
        {
            return None;
        }
        seen.sort_by_key(|cluster| cluster.page);

        let mut part = Self::new(1);
        let mut numbers = HashMap::new();
        let (mut page, mut bytes, mut words) = (None, vec![0; PAGE_BYTES], Vec::new());
        for cluster in seen {
            if page != Some(cluster.page) {
                mesh.read_page(cluster.page, &mut bytes).ok()?;
                words.clear();
                words.extend(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|word| u32::from_le_bytes(*word)),
                );
                page = Some(cluster.page);
            }
            let read = ClusterReader::new(words.get(cluster.data_offset as usize..)?, cluster)
                .filter(ClusterReader::has_places)?;
            let first = part.positions.len() as u32;
            part.positions.extend(
                (0..read.vertex_count())
                    .map(|at| place.transform_point3(read.position(at)).to_array()),
            );
            for triangle in (0..read.triangle_count()).map(|at| read.triangle(at)) {
                let corners = triangle.vertices.map(usize::from);
                if corners.iter().any(|at| *at >= read.vertex_count()) {
                    return None;
                }
                part.triangles.push(corners.map(|at| first + at as u32));
                part.paints.push(match color {
                    Some(color) => Paint {
                        color: color.into(),
                        texture: None,
                        surface: None,
                    },
                    None => {
                        let slot = usize::from(triangle.material_slot);
                        let material = cooked.materials.get(slot).and_then(Option::as_ref);
                        let texture = *numbers.entry(slot).or_insert_with(|| {
                            let read =
                                Texels::read(cooked.textures.get(material?.base_color_map?)?)?;
                            part.textures.push(read);
                            Some(self.textures.len() + part.textures.len() - 1)
                        });
                        let own = corners.map(|at| read.color(at));
                        painted(material, texture, corners.map(|at| read.uv(at)), own)
                    }
                });
            }
        }

        let first = self.positions.len() as u32;
        self.positions.append(&mut part.positions);
        self.triangles.extend(
            part.triangles
                .iter()
                .map(|triangle| triangle.map(|at| first + at)),
        );
        self.paints.append(&mut part.paints);
        self.textures.append(&mut part.textures);
        Some(())
    }

    /// Everything from above and from one side, as large as fits. Nothing when there is no surface.
    pub fn draw(&self) -> Option<Image> {
        let (side, positions, triangles) = (self.side, &self.positions, &self.triangles);
        let back = self.back;
        let right = Vec3::Y.cross(back).normalize();
        let up = back.cross(right);
        let light = (up * 0.8 + back * 0.6 - right * 0.4).normalize();
        // Right, down, and towards the eye.
        let seen: Vec<Vec3> = positions
            .iter()
            .map(|at| Vec3::from(*at))
            .map(|at| Vec3::new(at.dot(right), -at.dot(up), at.dot(back)))
            .collect();
        let used = || {
            triangles
                .iter()
                .flatten()
                .filter_map(|at| seen.get(*at as usize))
                .filter(|at| at.is_finite())
        };
        let low = used().copied().reduce(Vec3::min)?;
        let high = used().copied().reduce(Vec3::max)?;
        let size = (high - low).truncate();
        let wide = side * SAMPLES;
        let room = wide as f32 - RIM * 2.0 * SAMPLES as f32;
        let scale = room / size.max_element().max(1e-6);
        let from = Vec2::splat(wide as f32 * 0.5) - (low + high).truncate() * 0.5 * scale;

        let mut depth = vec![f32::MIN; wide * wide];
        let mut shade = vec![Vec4::ZERO; wide * wide];
        // With a surface: the triangle at each sample, and how near its corners are.
        let mut hits = vec![(NONE, Vec3::ZERO); if self.surfaces.is_empty() { 0 } else { wide * wide }];
        for (number, triangle) in triangles.iter().enumerate() {
            let [Some(a), Some(b), Some(c)] =
                triangle.map(|at| seen.get(at as usize).filter(|at| at.is_finite()))
            else {
                continue;
            };
            let normal = {
                let [a, b, c] = triangle.map(|at| Vec3::from(positions[at as usize]));
                let normal = (b - a).cross(c - a).normalize_or_zero();
                // Both sides of a sheet are to be seen.
                if normal.dot(back) < 0.0 {
                    -normal
                } else {
                    normal
                }
            };
            let paint = self.paints[number];
            // The colors are as a screen shows them, so the light is too.
            let bright = (0.3 + 0.7 * normal.dot(light).max(0.0)).powf(1.0 / 2.2);
            let [p, q, r] = [a, b, c].map(|at| at.truncate() * scale + from);
            let area = (q - p).perp_dot(r - p);
            if area.abs() < 1e-9 {
                continue;
            }
            let least = p.min(q).min(r).floor().max(Vec2::ZERO).as_uvec2();
            let most = p
                .max(q)
                .max(r)
                .ceil()
                .min(Vec2::splat(wide as f32))
                .max(Vec2::ZERO)
                .as_uvec2();
            for y in least.y..most.y {
                for x in least.x..most.x {
                    let at = Vec2::new(x as f32, y as f32) + 0.5;
                    let (u, v, w) = (
                        (q - at).perp_dot(r - at) / area,
                        (r - at).perp_dot(p - at) / area,
                        (p - at).perp_dot(q - at) / area,
                    );
                    let place = y as usize * wide + x as usize;
                    let near = u * a.z + v * b.z + w * c.z;
                    if u < 0.0 || v < 0.0 || w < 0.0 || near <= depth[place] {
                        continue;
                    }
                    if let Some((surface, [a, b, c])) = paint.surface {
                        let surface = &self.surfaces[surface];
                        if !surface.is_hole(a * u + b * v + c * w) {
                            (depth[place], hits[place]) = (near, (number as u32, Vec3::new(u, v, w)));
                        }
                        continue;
                    }
                    let mut color = paint.color;
                    if let Some((texture, [a, b, c], cutout)) = paint.texture {
                        let (there, alpha) = self.textures[texture].at(a * u + b * v + c * w);
                        if alpha < cutout {
                            continue;
                        }
                        color *= there;
                    }
                    (depth[place], shade[place]) = (near, (color * bright).extend(1.0));
                    if let Some(hit) = hits.get_mut(place) {
                        hit.0 = NONE;
                    }
                }
            }
        }
        // Only what is seen in the end gets the light of its surface, which takes long.
        if !self.surfaces.is_empty() {
            let lamps = [(up * 0.75 + back * 0.65 - right * 0.55).normalize(), (up * 0.25 + back * 0.2 + right).normalize()];
            let lowest = positions.iter().map(|at| at[1]).fold(f32::INFINITY, f32::min);
            shade.par_iter_mut().zip(&hits).filter(|(_, (number, _))| *number != NONE).for_each(|(shade, (number, near))| {
                if let Some((surface, spot)) = self.spot(*number as usize, *near, scale.recip(), lowest) {
                    *shade = surface.seen(&spot, back, lamps);
                }
            });
        }

        // Dark clothes on a dark card were hardly to be seen, so a dark model gets more light.
        let drawn = || {
            depth
                .iter()
                .zip(&shade)
                .filter(|(near, _)| **near > f32::MIN)
                .map(|(_, color)| color.truncate().max_element())
        };
        let mean = drawn().sum::<f32>() / drawn().count().max(1) as f32;
        let gain = if self.brightens { (0.5 / mean.max(0.01)).clamp(1.0, 1.7) } else { 1.0 };

        let mut out = Vec::with_capacity(side * side * 4);
        for place in 0..side * side {
            let (x, y) = (place % side * SAMPLES, place / side * SAMPLES);
            let samples =
                (0..SAMPLES * SAMPLES).map(|i| (y + i / SAMPLES) * wide + x + i % SAMPLES);
            // One that hides less counts less for the color too.
            let sum = samples
                .filter(|at| depth[*at] > f32::MIN)
                .fold(Vec4::ZERO, |sum, at| {
                    sum + (shade[at].truncate() * shade[at].w).extend(shade[at].w)
                });
            let shown = sum.truncate() * gain / sum.w.max(1e-6);
            out.extend(shown.to_array().map(|part| (part * 255.0) as u8));
            out.push((sum.w * 255.0 / (SAMPLES * SAMPLES) as f32) as u8);
        }
        out.iter()
            .skip(3)
            .step_by(4)
            .any(|alpha| *alpha > 0)
            .then_some(())?;
        Image::from_rgba(side as u32, side as u32, out, Filter::Linear).ok()
    }

    /// The place on a triangle with a surface that a sample hit, `near` its corners. `wide` meters lie between two samples.
    fn spot(&self, number: usize, near: Vec3, wide: f32, lowest: f32) -> Option<(&Surface, Spot)> {
        let triangle = self.triangles.get(number)?;
        let (surface, uvs) = self.paints.get(number)?.surface?;
        let surface = &self.surfaces[surface];
        let [a, b, c] = triangle.map(|at| self.positions.get(at as usize).map_or(Vec3::ZERO, |at| Vec3::from(*at)));
        let flat = (b - a).cross(c - a).normalize_or_zero();
        let turned = triangle.map(|at| self.normals.get(at as usize).copied().unwrap_or(flat));
        let normal = (turned[0] * near.x + turned[1] * near.y + turned[2] * near.z).normalize_or(flat);
        let is_inside = flat.dot(self.back) < 0.0;
        let (right, down) = (uvs[1] - uvs[0], uvs[2] - uvs[0]);
        let area = right.perp_dot(down);
        let along = if area.abs() > 1e-12 {
            [((b - a) * down.y - (c - a) * right.y) / area, ((c - a) * right.x - (b - a) * down.x) / area]
        } else {
            [Vec3::ZERO; 2]
        };
        let at = a * near.x + b * near.y + c * near.z;
        let (edge, joint) = if surface.has_wear() {
            let bend = |edge: Vec3, from: usize, to: usize| {
                (turned[to] - turned[from]).dot(edge) / edge.length_squared().max(1e-10)
            };
            let edge = bend(b - a, 0, 1).max(bend(c - b, 1, 2)).max(bend(a - c, 2, 0));
            let weights = triangle.map(|at| f32::from(self.bone_weights.get(at as usize).copied().unwrap_or(255)) / 255.0);
            ((1.4 * edge * 0.02).clamp(0.0, 1.0), 1.0 - Vec3::from_array(weights).dot(near))
        } else {
            (0.0, 0.0)
        };
        let color = self.colors.as_ref().map_or(Vec3::ONE, |colors| {
            let [r, s, t] = triangle.map(|at| Vec4::from_array(colors[at as usize].map(|byte| f32::from(byte) / 255.0)).truncate());
            r * near.x + s * near.y + t * near.z
        });
        Some((surface, Spot {
            at,
            normal: if is_inside { -normal } else { normal },
            uv: uvs[0] * near.x + uvs[1] * near.y + uvs[2] * near.z,
            along,
            wide,
            above: at.y - lowest,
            edge,
            joint,
            color,
            is_inside,
        }))
    }
}

/// Which way the figure of a model looks, by its bones for the left and the right. One without them looks the way that figures do.
fn front_of(model: &ImportedModel) -> Vec3 {
    let mut places: Vec<Affine3A> = Vec::with_capacity(model.nodes.len());
    let mut sides = Vec3::ZERO;
    for node in &model.nodes {
        let parent = node.parent.and_then(|parent| places.get(parent)).copied().unwrap_or(Affine3A::IDENTITY);
        let place = parent * node.transform;
        let name = node.name.to_ascii_lowercase();
        if name.contains("left") || name.ends_with("_l") || name.ends_with(".l") {
            sides += Vec3::from(place.translation);
        } else if name.contains("right") || name.ends_with("_r") || name.ends_with(".r") {
            sides -= Vec3::from(place.translation);
        }
        places.push(place);
    }
    // The left is at X when it looks along Z.
    let front = sides.cross(Vec3::Y).with_y(0.0);
    front.try_normalize().filter(|_| sides.length() > 0.01).unwrap_or(Vec3::NEG_Z)
}

/// An image as it is if it fits, else averaged down to `side` with its aspect kept.
pub fn shrink(image: &Image, side: u32) -> Image {
    let (width, height) = (image.width(), image.height());
    if width <= side && height <= side {
        return image.clone();
    }
    let scale = side as f32 / width.max(height) as f32;
    let new_width = ((width as f32 * scale).round() as u32).clamp(1, side);
    let new_height = ((height as f32 * scale).round() as u32).clamp(1, side);
    let pixels = image.rgba();
    let mut out = vec![0u8; (new_width * new_height * 4) as usize];
    // The source texels of one destination texel along an axis.
    let span = |at: u32, from: u32, to: u32| {
        let first = (u64::from(at) * u64::from(from) / u64::from(to)) as u32;
        let end = (u64::from(at + 1) * u64::from(from) / u64::from(to)) as u32;
        first..end.clamp(first + 1, from)
    };
    for y in 0..new_height {
        for x in 0..new_width {
            let mut color = [0u64; 3];
            let (mut alpha, mut count) = (0u64, 0u64);
            for source_y in span(y, height, new_height) {
                for source_x in span(x, width, new_width) {
                    let at = ((source_y * width + source_x) * 4) as usize;
                    let texel = &pixels[at..at + 4];
                    // Weighted by coverage, so clear texels don't darken the edges.
                    for channel in 0..3 {
                        color[channel] += u64::from(texel[channel]) * u64::from(texel[3]);
                    }
                    alpha += u64::from(texel[3]);
                    count += 1;
                }
            }
            let at = ((y * new_width + x) * 4) as usize;
            if alpha > 0 {
                for channel in 0..3 {
                    out[at + channel] = (color[channel] / alpha) as u8;
                }
                out[at + 3] = (alpha / count.max(1)) as u8;
            }
        }
    }
    Image::from_rgba(new_width, new_height, out, Filter::Linear).unwrap_or_else(|_| image.clone())
}

/// What a triangle of a model looks like. `own` are the colors of its corners, for a mesh that has some.
fn painted(
    material: Option<&ImportedMaterial>,
    texture: Option<usize>,
    corners: [Vec2; 3],
    own: [Option<[u8; 4]>; 3],
) -> Paint {
    let mut color = material.map_or(Vec3::ONE, |material| {
        shown(material.base_color.to_array()).into()
    });
    if let [Some(a), Some(b), Some(c)] = own {
        let mean = [0, 1, 2]
            .map(|part| (f32::from(a[part]) + f32::from(b[part]) + f32::from(c[part])) / 765.0);
        color *= Vec3::from(shown([mean[0], mean[1], mean[2], 1.0]));
    }
    let scale = material.map_or(Vec2::ONE, |material| material.uv_scale);
    match texture {
        Some(texture) => {
            let cutout = material.map_or(0.0, |material| material.alpha_cutout);
            Paint {
                color,
                texture: Some((texture, corners.map(|at| at * scale), cutout)),
                surface: None,
            }
        }
        None => Paint {
            color: color * Vec3::from(GREY),
            texture: None,
            surface: None,
        },
    }
}

/// By material slot, the color of the whole material.
fn mean_colors(cooked: &CookedMesh) -> Vec<Vec3> {
    let one = |material: &Option<ImportedMaterial>| {
        let Some(material) = material else {
            return GREY.into();
        };
        let map = material
            .base_color_map
            .and_then(|map| Texels::read(cooked.textures.get(map)?)?.mean(material.alpha_cutout));
        Vec3::from(shown(material.base_color.to_array())) * map.unwrap_or(GREY.into())
    };
    cooked.materials.iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use glam::Vec3Swizzles;

    use super::super::tests::Folder;
    use super::*;
    use crate::assets3d::WearKind;
    use crate::components3d::{WearEffect3D, WearPreset3D};
    use crate::render3d::nanite::mesh3d::import::ImportedNode;

    const SIDE: usize = 184;

    #[test]
    fn a_triangle_has_the_color_of_its_material_and_of_its_corners() {
        let of = |red, green, blue| {
            let base_color = glam::Vec4::new(red, green, blue, 1.0);
            ImportedMaterial {
                base_color,
                uv_scale: Vec2::splat(2.0),
                alpha_cutout: 0.5,
                ..ImportedMaterial::default()
            }
        };
        let (corners, bare) = ([Vec2::ZERO, Vec2::X, Vec2::Y], [None; 3]);
        let copper = painted(Some(&of(0.95, 0.4, 0.2)), None, corners, bare).color;
        assert!(
            copper.x > copper.y + 0.15 && copper.y > copper.z + 0.1,
            "{copper}"
        );
        for none in [None, Some(&of(1.0, 1.0, 1.0))] {
            assert_eq!(painted(none, None, corners, bare).color, Vec3::from(GREY));
        }
        let red = painted(None, None, corners, [Some([255, 0, 0, 255]); 3]).color;
        assert!(red.x > 0.8 && red.yz() == Vec2::ZERO, "{red}");
        // With a texture it isn't the grey of the others, and the texture says the rest.
        let paint = painted(Some(&of(1.0, 1.0, 1.0)), Some(3), corners, bare);
        assert_eq!(paint.color, Vec3::ONE);
        assert_eq!(paint.texture, Some((3, corners.map(|at| at * 2.0), 0.5)));
    }

    #[test]
    fn a_texture_goes_on_beside_itself_and_its_holes_have_no_color() {
        let rgba = [
            [255, 0, 0, 255],
            [0, 0, 255, 255],
            [0, 255, 0, 0],
            [0, 255, 0, 0],
        ]
        .concat();
        let texels = Texels {
            wide: 2,
            high: 2,
            rgba,
        };
        for (x, color) in [
            (0.1, Vec3::X),
            (0.6, Vec3::Z),
            (1.1, Vec3::X),
            (-0.4, Vec3::Z),
        ] {
            assert_eq!(texels.at(Vec2::new(x, 0.2)), (color, 1.0), "{x}");
        }
        assert_eq!(texels.at(Vec2::new(0.1, 0.9)).1, 0.0);
        assert_eq!(texels.mean(0.5), Some(Vec3::new(0.5, 0.0, 0.5)));
        assert_eq!(texels.mean(2.0), None);
    }

    /// The left half of a board is red and the right one blue, by a texture that lies beside it.
    #[test]
    fn a_model_is_drawn_from_its_file_and_says_which_files_it_needs() {
        let folder = Folder::new("drawn");
        let root = folder.path();
        std::fs::create_dir_all(root.join("models")).unwrap();
        let half = |x: usize| {
            if x < 32 {
                [230, 20, 20, 255]
            } else {
                [20, 20, 230, 255]
            }
        };
        let pixels: Vec<[u8; 4]> = (0..64 * 16).map(|at| half(at % 64)).collect();
        let paint = crate::desktop::encode_png_rgba(64, 16, pixels.as_flattened()).unwrap();
        std::fs::write(root.join("models/paint.png"), paint).unwrap();
        std::fs::write(
            root.join("models/board.mtl"),
            "newmtl paint\nKd 1 1 1\nmap_Kd paint.png\n",
        )
        .unwrap();
        let board = "mtllib board.mtl\nusemtl paint\nv -1 0 0\nv 1 0 0\nv 1 2 0\nv -1 2 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\n\
                     f 1/1 2/2 3/3\nf 1/1 3/3 4/4\n";
        std::fs::write(root.join("models/board.obj"), board).unwrap();
        let (shape, mut files) =
            ThumbnailScene::of_file(SIDE as u32, root, "models/board.obj").unwrap();
        files.sort();
        assert_eq!(
            files,
            ["models/board.mtl", "models/board.obj", "models/paint.png"]
                .map(|name| root.join(name))
        );
        assert_eq!(shape.triangle_count(), 2);
        let picture = shape.draw().unwrap().rgba();
        let row = &picture.as_chunks::<4>().0[SIDE * SIDE / 2..][..SIDE];
        let there: Vec<_> = row.iter().filter(|pixel| pixel[3] == 255).collect();
        let (left, right) = (there[there.len() / 4], there[there.len() * 3 / 4]);
        assert!(
            left[0] > left[2] + 60 && right[2] > right[0] + 60,
            "{left:?} {right:?}"
        );

        std::fs::write(root.join("models/broken.gltf"), "nothing").unwrap();
        for name in ["models/broken.gltf", "models/missing.glb"] {
            assert!(
                ThumbnailScene::of_file(8, root, name)
                    .err()
                    .is_some_and(|why| why.contains(name)),
                "{name}"
            );
        }
    }

    /// The mean of what is opaque, and how many pixels that are.
    fn mean(image: &Image) -> (Vec3, usize) {
        let pixels = image.rgba();
        let there = pixels.as_chunks::<4>().0.iter().filter(|pixel| pixel[3] == 255);
        let (sum, count) = there.fold((Vec3::ZERO, 0), |(sum, count), [r, g, b, _]| (sum + Vec3::new(f32::from(*r), f32::from(*g), f32::from(*b)), count + 1));
        (sum / count.max(1) as f32, count)
    }

    #[test]
    fn a_ball_shows_what_its_material_is() {
        let folder = Folder::new("ball");
        let draw = |look: &Material3D| ThumbnailScene::of_material(96, folder.path(), look).unwrap().0.draw().unwrap();
        let red = Material3D { base_color: Vec4::new(0.6, 0.03, 0.03, 1.0), roughness: 0.6, ..Default::default() };
        let (color, count) = mean(&draw(&red));
        // Three quarters of the square is the ball.
        assert!(color.x > color.y + 40.0 && (5500..8000).contains(&count), "{color} {count}");
        // A solid unlit material keeps its document color through the lighting color space.
        let dark = Material3D {
            base_color: Vec4::new(42.0, 34.0, 30.0, 255.0) / 255.0,
            unlit: true,
            ..Default::default()
        };
        let dark = draw(&dark).rgba();
        let center = &dark[(48 * 96 + 48) * 4..][..4];
        for (&pixel, target) in center.iter().zip([42u8, 34, 30, 255]) {
            assert!(pixel.abs_diff(target) <= 1, "{center:?}");
        }

        let brightest = |look: &Material3D| draw(look).rgba().as_chunks::<4>().0.iter().filter(|pixel| pixel[3] == 255).map(|pixel| pixel[1]).max().unwrap();
        // Something smooth mirrors the lamp, something rough doesn't.
        let smooth = Material3D { roughness: 0.1, ..red.clone() };
        let (smooth_peak, rough_peak) = (brightest(&smooth), brightest(&red));
        println!("Lamp highlight: smooth {smooth_peak}, rough {rough_peak}");
        assert!(i16::from(smooth_peak) - i16::from(rough_peak) > 40, "{smooth_peak} {rough_peak}");
        // One sees through sheer fabric, less at its outline.
        let mut sheer = red.clone();
        sheer.sheer.denier = 15.0;
        let sheer = draw(&sheer).rgba();
        let middle = sheer[(96 * 48 + 48) * 4 + 3];
        assert!((40..120).contains(&middle), "{middle}");
        // Rust takes the place of the color.
        let mut worn = Material3D { base_color: Vec4::new(0.05, 0.2, 0.6, 1.0), roughness: 0.4, ..Default::default() };
        let new = mean(&draw(&worn)).0;
        worn.wear.effects = vec![WearEffect3D::of(WearKind::Rust, WearPreset3D::Old)];
        let old = mean(&draw(&worn)).0;
        assert!(old.x > new.x + 10.0 && old.z < new.z - 20.0, "{new} {old}");
        worn.wear.amount = 0.0;
        assert_eq!(mean(&draw(&worn)).0, new);
    }

    /// The model is grey, and its fabric is a material file that builds on another one.
    #[test]
    fn a_garment_has_its_fabric_and_names_all_its_files() {
        let folder = Folder::new("garment");
        let root = folder.path();
        std::fs::write(root.join("coat.obj"), "v -1 0 0\nv 1 0 0\nv 1 2 0\nv -1 2 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3\nf 1/1 3/3 4/4\n").unwrap();
        let paint = crate::desktop::encode_png_rgba(2, 1, &[230, 230, 230, 255, 230, 230, 230, 255]).unwrap();
        std::fs::write(root.join("weave.png"), paint).unwrap();
        let texts = [
            ("wool.material.hor", "material Wool { base_color: 0x208040, maps: { base_color: \"weave.png\" } }"),
            ("wet.material.hor", "material Wet: materials.wool { roughness: 0.3 }"),
        ];
        let documents = texts.map(|(path, _)| path.to_owned());
        let file = |path: &str| texts.iter().find(|(own, _)| *own == path).map(|(_, text)| (*text).to_owned()).ok_or_else(String::new);
        let (materials, wrong) = Materials3D::load(&documents, file);
        assert!(wrong.is_empty(), "{wrong:?}");
        let garment = GarmentFile::read("let garment = { slot: \"outer\", model: \"coat.obj\", fabric: \"wet.material.hor\" };").unwrap();
        let (shape, mut files) = ThumbnailScene::of_garment(96, root, &garment, &materials).unwrap();
        files.sort();
        files.dedup();
        assert_eq!(files, ["coat.obj", "weave.png", "wet.material.hor", "wool.material.hor"].map(|name| root.join(name)));
        let (green, _) = mean(&shape.draw().unwrap());
        assert!(green.y > green.x + 30.0 && green.y > green.z + 20.0, "{green}");
        // Without a fabric it is as its model.
        let bare = GarmentFile { fabric: Default::default(), ..garment };
        let (grey, _) = mean(&ThumbnailScene::of_garment(96, root, &bare, &materials).unwrap().0.draw().unwrap());
        assert!((grey.x - grey.y).abs() < 12.0, "{grey}");
    }

    #[test]
    fn a_dark_garment_keeps_its_color_and_its_fabric_map() {
        let folder = Folder::new("dark-garment");
        let root = folder.path();
        let model = "mtllib coat.mtl\nusemtl weave\nv -1 0 0\nv 1 0 0\nv 1 2 0\nv -1 2 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\nf 1/1 2/2 3/3\nf 1/1 3/3 4/4\n";
        std::fs::write(root.join("coat.obj"), model).unwrap();
        std::fs::write(root.join("coat.mtl"), "newmtl weave\nKd 1 1 1\nmap_Kd weave.png\n").unwrap();
        let map = crate::desktop::encode_png_rgba(1, 1, &[128, 255, 128, 255]).unwrap();
        std::fs::write(root.join("weave.png"), map).unwrap();
        let (materials, wrong) = Materials3D::load(&["brown.material.hor".into()], |_| {
            Ok("material Brown { base_color: 0x2a221e, maps: { base_color: \"weave.png\" }, unlit: true }".into())
        });
        assert!(wrong.is_empty(), "{wrong:?}");
        let garment = GarmentFile::read("let garment = { slot: \"outer\", model: \"coat.obj\", fabric: \"brown.material.hor\" };").unwrap();
        let (shape, files) = ThumbnailScene::of_garment(96, root, &garment, &materials).unwrap();
        for name in ["coat.obj", "brown.material.hor", "weave.png"] {
            assert!(files.contains(&root.join(name)), "missing {name} in {files:?}");
        }
        let pixels = shape.draw().unwrap().rgba();
        let center = &pixels[(48 * 96 + 48) * 4..][..4];
        assert!(center.iter().zip([16, 34, 9, 255]).all(|(&channel, want)| channel.abs_diff(want) <= 1), "{center:?}");
    }

    /// Draws every garment and material of a project into a folder, for whoever changes the light:
    /// `HORIZON_THUMBNAILS="<project>|<folder>" cargo test -p horizon --lib draws_a_project -- --ignored`.
    #[test]
    #[ignore = "it needs a project"]
    fn draws_a_project() {
        let told = std::env::var("HORIZON_THUMBNAILS").unwrap();
        let (root, out) = told.split_once('|').map(|(root, out)| (Path::new(root), Path::new(out))).unwrap();
        std::fs::create_dir_all(out).unwrap();
        let mut documents = vec![];
        let mut folders = vec![root.to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    documents.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let text = |path: &str| std::fs::read_to_string(root.join(path)).map_err(|why| why.to_string());
        let (materials, wrong) = Materials3D::load(&documents, text);
        println!("{wrong:?}");
        let write = |name: &str, (shape, _): (ThumbnailScene, Vec<PathBuf>)| {
            let started = std::time::Instant::now();
            let image = shape.draw().unwrap();
            println!("{name}: {:.0?}", started.elapsed());
            let png = crate::desktop::encode_png_rgba(image.width(), image.height(), &image.rgba()).unwrap();
            std::fs::write(out.join(format!("{}.png", name.rsplit('/').next().unwrap())), png).unwrap();
        };
        for path in &documents {
            if let Some(material) = materials.get(&crate::assets3d::AssetPath::new(path)) {
                write(path, ThumbnailScene::of_material(SIDE as u32, root, material).unwrap());
            } else if path.ends_with(".garment.hor") {
                let garment = GarmentFile::read(&text(path).unwrap()).unwrap();
                write(path, ThumbnailScene::of_garment(SIDE as u32, root, &garment, &materials).unwrap());
            }
        }
    }

    #[test]
    fn a_garment_is_seen_from_where_its_figure_looks() {
        let model = |bones: &[(&str, f32)]| {
            let node = |(name, x): &(&str, f32)| ImportedNode {
                name: (*name).to_owned(), parent: None, transform: Affine3A::from_translation(Vec3::new(*x, 1.4, 0.0)), mesh: None, skin: None,
            };
            ImportedModel { nodes: bones.iter().map(node).collect(), ..Default::default() }
        };
        assert_eq!(front_of(&model(&[("LeftHand", 0.5), ("RightHand", -0.5)])), Vec3::Z);
        assert_eq!(front_of(&model(&[("hand_l", -0.5), ("hand_r", 0.5)])), Vec3::NEG_Z);
        assert_eq!(front_of(&model(&[("Hat", 0.0)])), Vec3::NEG_Z);
    }

    #[test]
    fn a_box_fills_its_picture_and_has_three_shades() {
        let corners: Vec<[f32; 3]> = (0..8)
            .map(|i| [i & 1, i >> 1 & 1, i >> 2 & 1].map(|x| x as f32 * 2.0))
            .collect();
        let sides = [
            [0, 1, 3, 2],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
            [0, 2, 6, 4],
            [1, 3, 7, 5],
        ];
        let triangles: Vec<[u32; 3]> = sides
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect();
        let draw_in = |triangles: &[[u32; 3]], color| {
            let mut shape = ThumbnailScene::new(SIDE as u32);
            shape.add(
                Affine3::IDENTITY,
                corners.iter().map(|at| Vec3::from(*at)),
                triangles,
                color,
            );
            shape.draw()
        };
        let draw = |triangles: &[[u32; 3]]| draw_in(triangles, GREY);
        let picture = draw(&triangles).unwrap();
        let pixels: Vec<[u8; 4]> = picture.rgba().as_chunks::<4>().0.to_vec();
        assert_eq!(pixels.len(), SIDE * SIDE);
        assert_eq!(pixels[0][3], 0);
        assert_eq!(pixels[SIDE * SIDE / 2 + SIDE / 2][3], 255);
        let whole = pixels.iter().filter(|pixel| pixel[3] == 255);
        let mut shades: Vec<u8> = whole.map(|pixel| pixel[0]).collect();
        shades.sort_unstable();
        shades.dedup();
        assert!(shades.len() >= 3, "{shades:?}");
        // A dark one gets more light and stays darker than the others. Its sides are 0.12 to 0.2 without that.
        let dark = draw_in(&triangles, [0.2; 3]).unwrap();
        let brightest = |pixels: &[u8]| pixels.iter().step_by(4).copied().max().unwrap();
        let (dark, usual) = (brightest(&dark.rgba()), brightest(&picture.rgba()));
        assert!((70..120).contains(&dark) && usual > 180, "{dark} {usual}");
        assert!(draw(&[]).is_none());
        // Numbers of vertices that don't exist are left out.
        assert!(draw(&[[0, 1, 99]]).is_none());
    }
}
