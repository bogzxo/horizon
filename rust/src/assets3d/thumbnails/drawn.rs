//! A thumbnail of models, drawn by the processor, so it needs no renderer and no window. It is made from the file of a model as it
//! is, which waits for no cooking, or from the coarse level that the renderer has of a mesh that is cooked anyway, with small levels
//! of its textures.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use glam::{Affine3, Vec2, Vec3};
use horizon_graphics::{Filter, Image};

use crate::assets3d::{CookedMesh, TextureFile, flatten};
use crate::render3d::nanite::gpu::{CLUSTER_BRICKS, PAGE_BYTES};
use crate::render3d::nanite::mesh3d::import::{
    FolderFiles, ImportFiles, ImportedImage, ImportedMaterial, import,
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
}

/// All that is on one thumbnail: models, as [`Self::of_file`] reads one or [`Self::add_model`] adds them, and shapes of one color.
pub struct ThumbnailScene {
    side: usize,
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
    /// One for each triangle.
    paints: Vec<Paint>,
    textures: Vec<Texels>,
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
        }
    }

    /// A model as it is in its file, `name` from the folder of the project. It isn't cooked for that. With it come the files it was
    /// read from.
    pub fn of_file(side: u32, root: &Path, name: &str) -> Result<(Self, Vec<PathBuf>), String> {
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
        let mut numbers = HashMap::new();
        let mut look = |slot: &Option<usize>| {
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
        let looks: Vec<_> = slots.iter().map(&mut look).collect();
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
            shape
                .paints
                .push(painted(material, texture.flatten(), uvs, own));
        }
        shape.triangles = mesh.indices;
        Ok((shape, reader.named.into_inner()))
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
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
        let back = Vec3::new(0.6, 0.5, 1.0).normalize();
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
        let mut shade = vec![Vec3::ZERO; wide * wide];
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
                    let mut color = paint.color;
                    if let Some((texture, [a, b, c], cutout)) = paint.texture {
                        let (there, alpha) = self.textures[texture].at(a * u + b * v + c * w);
                        if alpha < cutout {
                            continue;
                        }
                        color *= there;
                    }
                    (depth[place], shade[place]) = (near, color * bright);
                }
            }
        }

        // Dark clothes on a dark card were hardly to be seen, so a dark model gets more light.
        let drawn = || {
            depth
                .iter()
                .zip(&shade)
                .filter(|(near, _)| **near > f32::MIN)
                .map(|(_, color)| color.max_element())
        };
        let mean = drawn().sum::<f32>() / drawn().count().max(1) as f32;
        let gain = (0.5 / mean.max(0.01)).clamp(1.0, 1.7);

        let mut out = Vec::with_capacity(side * side * 4);
        for place in 0..side * side {
            let (x, y) = (place % side * SAMPLES, place / side * SAMPLES);
            let samples =
                (0..SAMPLES * SAMPLES).map(|i| (y + i / SAMPLES) * wide + x + i % SAMPLES);
            let (sum, count) = samples
                .filter(|at| depth[*at] > f32::MIN)
                .fold((Vec3::ZERO, 0), |(sum, count), at| {
                    (sum + shade[at], count + 1)
                });
            let shown = if count == 0 {
                Vec3::ZERO
            } else {
                sum * gain / count as f32
            };
            out.extend(shown.to_array().map(|part| (part * 255.0) as u8));
            out.push((count * 255 / (SAMPLES * SAMPLES)) as u8);
        }
        out.iter()
            .skip(3)
            .step_by(4)
            .any(|alpha| *alpha > 0)
            .then_some(())?;
        Image::from_rgba(side as u32, side as u32, out, Filter::Linear).ok()
    }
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
            }
        }
        None => Paint {
            color: color * Vec3::from(GREY),
            texture: None,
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
