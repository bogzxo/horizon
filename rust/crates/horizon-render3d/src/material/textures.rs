//! The maps of all materials in twelve texture arrays: four sizes, each for colours, for plain numbers and for
//! normals (plan section 6.3). A material names a map by a handle, and [`MapArrays::upload`] brings its texels.

use horizon_gpu::{BindGroupLayoutEntry, ShaderStages, TextureFormat, TextureSampleType, TextureViewDimension};

use crate::pass::{texture, uniform};
use crate::resources::{Gpu, uniform_buffer};
use crate::{CookedTexture, TEXTURE_ARRAYS as ARRAYS, TextureFormat3D, TexturePart};

/// Layers every WebGPU device has, and the most `maps_ready` in `resolve.wgsl` has bits for.
pub const MAX_LAYERS: u32 = 256;
/// Layers of an array of each size when its first texture arrives, 5 MiB in blocks or one layer. An `Rgba8` layer of
/// 4096 px takes 85 MiB with its levels.
pub const FIRST_LAYERS: [u32; 4] = [16, 4, 1, 1];
/// An array doubles until it grows by this many layers, which take 21 MiB in blocks, and after that by as many or an
/// eighth. So one texture more than there is room for never costs much, and nothing is copied often.
const STEP: [u32; 4] = [64, 16, 4, 1];
const LAYER_BITS: u32 = 11;

/// What the numbers of a map are, which decides its array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapKind {
    /// sRGB, for base colour and emission.
    Color,
    /// Occlusion, roughness and metallic.
    Data,
    /// Shaders read red and green only.
    Normal,
}

/// The handle of a map. The size is one of 512, 1024, 2048 and 4096.
pub const fn map_handle(size: u32, kind: MapKind, layer: u32) -> u16 {
    assert!(size.is_power_of_two() && size >= 512 && size <= 4096 && layer < 1 << LAYER_BITS);
    let class = size.ilog2() - 9 + 4 * kind as u32;
    (1 << 15 | class << LAYER_BITS | layer) as u16
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MapError {
    #[error("texture {handle:#06x}: invalid handle. Bit 15 must be set, and there are 12 arrays")]
    NotAHandle { handle: u16 },
    #[error("texture {handle:#06x} has {size} px, but its array requires {expected} px")]
    WrongSize { handle: u16, expected: u32, size: u32 },
    #[error("texture {handle:#06x}: missing mip level or wrong length")]
    WrongLevels { handle: u16 },
    #[error("texture {handle:#06x}: the GPU doesn't support block compression")]
    NoBlocks { handle: u16 },
    #[error("texture {handle:#06x} has the format {format:?}, but its array has another")]
    MixedFormats { handle: u16, format: TextureFormat3D },
    #[error("texture {handle:#06x} exceeds the limit of {layers} layers per texture array")]
    NoLayer { handle: u16, layers: u32 },
}

const fn map(binding: u32, stages: ShaderStages) -> BindGroupLayoutEntry {
    texture(binding, stages, TextureSampleType::Float { filterable: true }, TextureViewDimension::D2Array)
}

/// Group 3 as `resolve.wgsl` declares it.
pub const fn map_bindings(stages: ShaderStages) -> [BindGroupLayoutEntry; ARRAYS + 2] {
    [
        map(0, stages),
        map(1, stages),
        map(2, stages),
        map(3, stages),
        map(4, stages),
        map(5, stages),
        map(6, stages),
        map(7, stages),
        map(8, stages),
        map(9, stages),
        map(10, stages),
        map(11, stages),
        BindGroupLayoutEntry {
            binding: ARRAYS as u32,
            visibility: stages,
            ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
            count: None,
        },
        uniform::<[u32; WORDS]>(ARRAYS as u32 + 1, stages),
    ]
}

const READY_WORDS: usize = ARRAYS * MAX_LAYERS as usize / 32;
/// Four bits a layer in fifths of a level, and four words of which the first says whether any of them isn't 0.
const EASE_WORDS: usize = ARRAYS * MAX_LAYERS as usize / 8;
const WORDS: usize = READY_WORDS + EASE_WORDS + 4;
const FIFTHS: f32 = 5.0;

/// What a pass needs to read maps. Cheap to clone.
#[derive(Clone)]
pub struct Maps {
    generation: u64,
    views: [horizon_gpu::TextureView; ARRAYS],
    nothing: horizon_gpu::TextureView,
    sampler: horizon_gpu::Sampler,
    ready: horizon_gpu::Buffer,
}

impl Maps {
    /// Without any map: every handle is neutral.
    pub fn empty(gpu: &Gpu) -> Self {
        let nothing = array_texture(gpu, "no maps", 1, 1, 1, TextureFormat::Rgba8Unorm);
        let view = view_of(&nothing);
        Self {
            generation: 0,
            views: std::array::from_fn(|_| view.clone()),
            nothing: view,
            sampler: gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
                label: Some("material maps"),
                address_mode_u: horizon_gpu::AddressMode::Repeat,
                address_mode_v: horizon_gpu::AddressMode::Repeat,
                mag_filter: horizon_gpu::FilterMode::Linear,
                min_filter: horizon_gpu::FilterMode::Linear,
                mipmap_filter: horizon_gpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..Default::default()
            }),
            ready: uniform_buffer(gpu, "maps that have arrived", WORDS as u64 * 4),
        }
    }

    /// A bind group has to be made again when this changes.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// For a layout of [`map_bindings`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reflected_colors(&self, gpu: &Gpu, layout: &horizon_gpu::BindGroupLayout) -> horizon_gpu::BindGroup {
        use horizon_gpu::BindingResource::{Sampler, TextureView};
        // Only sRGB albedo and emission are read by the reflection hit.
        crate::sky::bind(gpu, "Reflected material maps", layout, &[
            (0, TextureView(&self.views[0])), (1, TextureView(&self.views[1])),
            (2, TextureView(&self.views[2])), (3, TextureView(&self.views[3])),
            (12, Sampler(&self.sampler)), (13, self.ready.as_entire_binding()),
        ])
    }

    pub fn bind_group(&self, gpu: &Gpu, layout: &horizon_gpu::BindGroupLayout) -> horizon_gpu::BindGroup {
        use horizon_gpu::BindingResource::{Sampler, TextureView};
        let views = self.views.iter().map(TextureView);
        let rest = [Sampler(&self.sampler), self.ready.as_entire_binding()];
        let entries = (0..).zip(views.chain(rest)).map(|(binding, resource)| horizon_gpu::BindGroupEntry { binding, resource });
        gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("material maps"),
            layout,
            entries: &entries.collect::<Vec<_>>(),
        })
    }
}

fn array_texture(gpu: &Gpu, label: &str, size: u32, layers: u32, mips: u32, format: TextureFormat) -> horizon_gpu::Texture {
    use horizon_gpu::TextureUsages as U;
    gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
        mip_level_count: mips,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format,
        usage: U::TEXTURE_BINDING | U::COPY_DST | U::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn view_of(texture: &horizon_gpu::Texture) -> horizon_gpu::TextureView {
    texture.create_view(&horizon_gpu::TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// Where a handle leads.
#[derive(Clone, Copy)]
struct Place {
    handle: u16,
    array: usize,
    layer: u32,
}

impl Place {
    fn of(handle: u16) -> Result<Self, MapError> {
        let word = u32::from(handle);
        let place = Self { handle, array: (word >> LAYER_BITS & 15) as usize, layer: word & ((1 << LAYER_BITS) - 1) };
        if word >> 15 == 0 || place.array >= ARRAYS { Err(MapError::NotAHandle { handle }) } else { Ok(place) }
    }
    fn size(self) -> u32 {
        512 << (self.array & 3)
    }
}

fn gpu_format(format: TextureFormat3D, linear: bool) -> TextureFormat {
    match (format, linear) {
        (TextureFormat3D::Bc5, _) => TextureFormat::Bc5RgUnorm,
        (TextureFormat3D::Rgba8, false) => TextureFormat::Rgba8UnormSrgb,
        (TextureFormat3D::Rgba8, true) => TextureFormat::Rgba8Unorm,
        (TextureFormat3D::Bc7, false) => TextureFormat::Bc7RgbaUnormSrgb,
        (TextureFormat3D::Bc7, true) => TextureFormat::Bc7RgbaUnorm,
    }
}

/// Bytes of a row of blocks, rows of blocks, and texels each way, of a square level.
pub(crate) fn level_layout(format: TextureFormat3D, size: u32) -> (u32, u32, u32) {
    match format {
        TextureFormat3D::Rgba8 => (size * 4, size, size),
        TextureFormat3D::Bc7 | TextureFormat3D::Bc5 => (size.div_ceil(4) * 16, size.div_ceil(4), size.next_multiple_of(4)),
    }
}

/// Whether a texture fits its handle, on a device with `layers` layers.
fn check(place: Place, texture: &CookedTexture, blocks: bool, layers: u32) -> Result<(), MapError> {
    let (handle, expected, size) = (place.handle, place.size(), texture.size);
    if size != expected {
        return Err(MapError::WrongSize { handle, expected, size });
    }
    if texture.format != TextureFormat3D::Rgba8 && !blocks {
        return Err(MapError::NoBlocks { handle });
    }
    if place.layer >= layers {
        return Err(MapError::NoLayer { handle, layers });
    }
    let whole = texture.mips.iter().enumerate().all(|(level, bytes)| {
        let (row, rows, _) = level_layout(texture.format, (size >> level).max(1));
        bytes.len() == row as usize * rows as usize
    });
    if texture.mips.len() as u32 != size.ilog2() + 1 || !whole {
        return Err(MapError::WrongLevels { handle });
    }
    Ok(())
}

/// Layers for an array of the size with this index that has `have` and needs `needed`, of which there can be `most`.
pub fn grown(size: usize, have: u32, needed: u32, most: u32) -> u32 {
    let mut layers = have.max(FIRST_LAYERS[size]);
    while layers < needed {
        layers += layers.min(STEP[size]).max(layers / 8);
    }
    layers.min(most)
}

/// Frames in which the same texture may come once more because nobody knew yet that it had arrived.
const SENT_AGAIN: u32 = 4;

/// The textures behind [`Maps`].
pub struct MapArrays {
    maps: Maps,
    /// None is made before its first texture arrives.
    arrays: [Option<(horizon_gpu::Texture, TextureFormat3D)>; ARRAYS],
    /// What the uniform buffer holds, as `maps_ready` in `resolve.wgsl` says.
    ready: [u32; WORDS],
    /// Handles of maps that took the place of a blurrier one, by how many levels, and the frames since.
    eases: Vec<(Place, u8, u32)>,
    /// How many layers each array has to have, see [`expect`](Self::expect).
    expected: Option<[u16; ARRAYS]>,
}

impl MapArrays {
    pub fn new(gpu: &Gpu) -> Self {
        Self { maps: Maps::empty(gpu), arrays: Default::default(), ready: [0; WORDS], eases: vec![], expected: None }
    }

    pub fn maps(&self) -> &Maps {
        &self.maps
    }

    /// How many layers each array has to have from the next [`upload`](Self::upload) on, by whoever gives them out. 0
    /// everywhere if nobody knows: then an array grows with the textures that arrive.
    pub fn expect(&mut self, layers: [u16; ARRAYS]) {
        self.expected = Some(layers).filter(|layers| *layers != [0; ARRAYS]);
    }

    /// Once a frame, after [`upload`](Self::upload). `sharper` names the maps that came in this frame for ones with so many
    /// levels less. They get sharp over some frames.
    pub fn ease(&mut self, gpu: &Gpu, sharper: &[(u16, u8)]) {
        if self.eases.is_empty() && sharper.is_empty() {
            return;
        }
        let frames = crate::trial::EASE_MAPS.get() as u32;
        self.eases.retain_mut(|(_, _, age)| {
            *age += 1;
            *age < frames
        });
        for (handle, levels) in sharper {
            let Ok(place) = Place::of(*handle) else { continue };
            // A frame that wasn't drawn brings the same ones again.
            if frames > 0 && !self.eases.iter().any(|(known, ..)| known.handle == *handle) {
                self.eases.push((place, *levels, 0));
            }
        }
        let words = &mut self.ready[READY_WORDS..];
        words.fill(0);
        for (place, levels, age) in &self.eases {
            let fifths = f32::from(*levels) * FIFTHS * (1.0 - *age as f32 / frames as f32);
            let at = place.array * MAX_LAYERS as usize + place.layer as usize;
            words[at / 8] |= (fifths.ceil() as u32).min(15) << (at % 8 * 4);
        }
        words[EASE_WORDS] = u32::from(!self.eases.is_empty());
        gpu.queue.write_buffer(&self.maps.ready, 0, bytemuck::cast_slice(&self.ready));
    }

    /// Whether a map is still getting sharp.
    pub fn is_easing(&self) -> bool {
        !self.eases.is_empty()
    }

    /// Layers of each array now.
    pub fn layers(&self) -> [u32; ARRAYS] {
        self.arrays.each_ref().map(|array| array.as_ref().map_or(0, |(texture, _)| texture.depth_or_array_layers()))
    }

    /// Takes in new textures, or parts of them, and replaces those whose handle is in use. The good ones are used even if others
    /// are not, and the answer names each that isn't.
    pub fn upload(&mut self, gpu: &Gpu, textures: &[TexturePart]) -> Vec<MapError> {
        let mut errors = vec![];
        if textures.is_empty() && self.expected.is_none_or(|expected| self.layers().iter().zip(expected).all(|(have, expected)| *have <= expected.into())) {
            return errors;
        }
        let most = gpu.device.limits().max_texture_array_layers.min(MAX_LAYERS);
        let mut good = vec![];
        let mut needed = [0; ARRAYS];
        let mut formats = std::array::from_fn::<_, ARRAYS, _>(|i| self.arrays[i].as_ref().map(|(_, format)| *format));
        for part in textures {
            let (handle, texture) = (&part.handle, &part.texture);
            let checked = Place::of(*handle).and_then(|place| {
                check(place, texture, gpu.caps.bc, most)?;
                let format = *formats[place.array].get_or_insert(texture.format);
                if format != texture.format {
                    return Err(MapError::MixedFormats { handle: *handle, format: texture.format });
                }
                Ok(place)
            });
            match checked {
                Ok(place) => {
                    needed[place.array] = needed[place.array].max(place.layer + 1);
                    good.push((place, part));
                }
                Err(error) => errors.push(error),
            }
        }

        // Every array gets another size once at most, before anything is written to it.
        for array in 0..ARRAYS {
            if let Some(format) = formats[array] {
                self.resize(gpu, array, format, needed[array], most);
            }
        }
        for (place, part) in good {
            let texture = &part.texture;
            let Some((array, _)) = &self.arrays[place.array] else { continue };
            for (level, part, bytes) in texture.levels(part.rows.clone()) {
                let (row, rows, texels) = level_layout(texture.format, (texture.size >> level).max(1));
                let (high, count) = (texels / rows, part.end - part.start);
                gpu.queue.write_texture(
                    horizon_gpu::TexelCopyTextureInfo {
                        texture: array,
                        mip_level: level,
                        origin: horizon_gpu::Origin3d { x: 0, y: part.start * high, z: place.layer },
                        aspect: horizon_gpu::TextureAspect::All,
                    },
                    bytes,
                    horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(count) },
                    horizon_gpu::Extent3d { width: texels, height: count * high, depth_or_array_layers: 1 },
                );
            }
            let bit = place.array * MAX_LAYERS as usize + place.layer as usize;
            if part.is_last() {
                self.ready[bit / 32] |= 1 << (bit % 32);
            }
        }
        // Something else may lie there now. Whoever knows better says so with [`ease`](Self::ease).
        self.eases.retain(|(place, _, age)| {
            let came = textures.iter().any(|part| part.handle == place.handle);
            !came || *age < SENT_AGAIN
        });
        gpu.queue.write_buffer(&self.maps.ready, 0, bytemuck::cast_slice(&self.ready));
        errors
    }

    /// `needed` layers are written to now.
    fn resize(&mut self, gpu: &Gpu, array: usize, format: TextureFormat3D, needed: u32, most: u32) {
        let have = self.arrays[array].as_ref().map_or(0, |(texture, _)| texture.depth_or_array_layers());
        let layers = match self.expected {
            // Growing waits until there is something to put there.
            Some(expected) if needed > 0 || u32::from(expected[array]) < have => u32::from(expected[array]).min(most),
            _ => have,
        };
        let layers = if needed > layers { grown(array & 3, layers, needed, most) } else { layers };
        if layers == have {
            return;
        }
        for layer in layers..have {
            let bit = array * MAX_LAYERS as usize + layer as usize;
            self.ready[bit / 32] &= !(1 << (bit % 32));
        }
        self.maps.generation += 1;
        if layers == 0 {
            self.arrays[array] = None;
            self.maps.views[array] = self.maps.nothing.clone();
            return;
        }
        let (size, linear) = (512u32 << (array & 3), array >= 4);
        let label = format!("{} maps of {size} px", ["sRGB", "linear", "normal"][array / 4]);
        let mips = size.ilog2() + 1;
        let other = array_texture(gpu, &label, size, layers, mips, gpu_format(format, linear));
        if let Some((old, _)) = &self.arrays[array] {
            let mut encoder = gpu.device.create_command_encoder(&horizon_gpu::CommandEncoderDescriptor { label: Some(&label) });
            for mip_level in 0..mips {
                let (_, _, texels) = level_layout(format, (size >> mip_level).max(1));
                let from = horizon_gpu::TexelCopyTextureInfo { mip_level, ..old.as_image_copy() };
                let to = horizon_gpu::TexelCopyTextureInfo { mip_level, ..other.as_image_copy() };
                let extent = horizon_gpu::Extent3d { width: texels, height: texels, depth_or_array_layers: have.min(layers) };
                encoder.copy_texture_to_texture(from, to, extent);
            }
            // Texels that were written to the old array before this and not yet submitted go first.
            gpu.queue.submit([encoder.finish()]);
        }
        self.maps.views[array] = view_of(&other);
        self.arrays[array] = Some((other, format));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cooked(format: TextureFormat3D, size: u32) -> CookedTexture {
        let mips = (0..=size.ilog2()).map(|level| {
            let (row, rows, _) = level_layout(format, size >> level);
            vec![0; row as usize * rows as usize]
        });
        CookedTexture { format, size, mips: mips.collect() }
    }

    #[test]
    fn a_handle_names_its_array_and_layer() {
        for (size, kind, layer, class) in [
            (512, MapKind::Color, 0, 0),
            (4096, MapKind::Color, 255, 3),
            (512, MapKind::Data, 7, 4),
            (2048, MapKind::Data, 9, 6),
            (4096, MapKind::Normal, 2047, 11),
        ] {
            let handle = map_handle(size, kind, layer);
            assert_eq!(u32::from(handle), 1 << 15 | class << 11 | layer);
            let place = Place::of(handle).unwrap();
            assert_eq!((place.size(), place.array, place.layer), (size, class as usize, layer));
        }
        for handle in [0, 0xe000] {
            assert_eq!(Place::of(handle).err(), Some(MapError::NotAHandle { handle }));
        }
    }

    #[test]
    fn textures_that_do_not_fit_are_named() {
        let handle = map_handle(1024, MapKind::Color, 20);
        let place = Place::of(handle).unwrap();
        for format in [TextureFormat3D::Bc7, TextureFormat3D::Bc5] {
            let good = cooked(format, 1024);
            assert_eq!(good.mips.iter().rev().map(Vec::len).take(4).collect::<Vec<_>>(), [16, 16, 16, 64]);
            assert_eq!(check(place, &good, true, 256), Ok(()));
            assert_eq!(check(place, &good, false, 256), Err(MapError::NoBlocks { handle }));
        }
        let good = cooked(TextureFormat3D::Bc7, 1024);
        assert_eq!(check(place, &good, true, 20), Err(MapError::NoLayer { handle, layers: 20 }));
        assert!(MapError::NoLayer { handle, layers: 20 }.to_string().contains("0x8814"));
        let wrong = cooked(TextureFormat3D::Rgba8, 512);
        assert_eq!(check(place, &wrong, true, 256), Err(MapError::WrongSize { handle, expected: 1024, size: 512 }));
        let changes: [fn(&mut CookedTexture); 3] =
            [|t| drop(t.mips.pop()), |t| t.mips[3].truncate(7), |t| t.mips.push(vec![0; 4])];
        for change in changes {
            let mut texture = cooked(TextureFormat3D::Rgba8, 1024);
            change(&mut texture);
            assert_eq!(check(place, &texture, true, 256), Err(MapError::WrongLevels { handle }));
        }
    }

    /// Every byte goes once, in the order of the levels, and no part is larger than it may be.
    #[test]
    fn a_large_texture_goes_in_parts() {
        for (format, most) in [(TextureFormat3D::Bc7, 300_000), (TextureFormat3D::Rgba8, 1 << 20), (TextureFormat3D::Bc5, 1)] {
            let mut texture = cooked(format, 1024);
            let mut number = 0u32;
            texture.mips.iter_mut().flatten().for_each(|byte| (*byte, number) = ((number % 251) as u8, number + 1));
            let whole: Vec<u8> = texture.mips.concat();
            let (mut row, mut sent) = (0, vec![]);
            while row < texture.rows() {
                let (end, bytes) = texture.part(row, most);
                let before = sent.len();
                for (level, rows, bytes) in texture.levels(row..end) {
                    let (wide, count, _) = level_layout(format, 1024 >> level);
                    assert!(rows.end <= count && bytes.len() as u32 == (rows.end - rows.start) * wide);
                    sent.extend_from_slice(bytes);
                }
                assert_eq!((sent.len() - before) as u64, bytes);
                assert!(end > row && (bytes <= most || end == row + 1), "{format:?}: {row}..{end} has {bytes}");
                row = end;
            }
            assert!(sent == whole && row == texture.rows(), "{format:?}");
            assert_eq!(texture.part(0, u64::MAX), (row, whole.len() as u64));
        }
    }

    #[test]
    fn arrays_start_small_and_grow_by_no_more_than_a_step() {
        let sizes = [
            vec![(0, 1, 16), (0, 17, 32), (16, 17, 32), (16, 100, 128), (128, 129, 192), (192, 200, 256)],
            vec![(0, 1, 4), (16, 17, 32), (64, 65, 80), (128, 129, 144), (240, 256, 256)],
            // The 129th texture of 2048 px costs as much as sixteen of them.
            vec![(0, 1, 1), (0, 3, 4), (4, 5, 8), (16, 17, 20), (32, 33, 36), (128, 129, 144), (240, 250, 256)],
            vec![(0, 1, 1), (0, 3, 3), (1, 2, 2), (4, 5, 5), (16, 17, 18)],
        ];
        for (size, cases) in sizes.iter().enumerate() {
            for (have, needed, layers) in cases {
                assert_eq!(grown(size, *have, *needed, 256), *layers, "{} px: {have}, {needed}", 512 << size);
            }
        }
        assert_eq!(grown(2, 96, 99, 100), 100);
    }
}
