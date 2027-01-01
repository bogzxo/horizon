//! Reflection probes: boxes that know a picture of what is around their middle, for what rays over the screen don't find.
//!
//! A picture takes some frames, a face or a level of it in each, and is made in an image that nobody sees yet. It is made
//! again when the light changes, when a mesh was loaded or when the box moves. What walks through the room is in none of
//! them, unless a box asks for a new picture all the time.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use horizon_nanite::gpu::{GpuEnvironment, GpuLight, GpuView};
use horizon_gpu::{BindGroupLayoutEntry, BindingResource, ShaderStages, TextureUsages, TextureViewDimension};

use crate::at_once::at_once;
use crate::capture::{Capture, FACES, Lit, Studio};
use crate::gi::shares::{Factors, Held};
use crate::frame::Passes;
use crate::late::{First, Late};
use crate::pass::*;
use crate::inputs::Input;
use crate::resources::{Gpu, HDR_FORMAT, SceneResources, uniform_buffer};
use crate::shaders::{COMMON, TYPES};
use crate::sky::atmosphere::linear_sampler;
use crate::sky::{bind, filtering, texture_smooth};
use crate::{ReflectionProbe, RenderWorld3D};

/// Boxes that count, as `boxes.wgsl` knows it. In a scene with more they are those around the cameras.
pub const MOST: usize = 16;
/// Texels a side of a face.
const SIDE: u32 = 256;
/// The last one has 4 texels a side.
const LEVELS: u32 = 7;
/// Of a picture: its faces, and then its levels.
const STEPS: u32 = FACES + LEVELS;
/// Frames over which a new box comes in.
const FADE: f32 = 30.0;
/// Frames that a new picture waits for the light probes, which light what it shows.
const PATIENCE: u32 = 600;
/// Frames without a new mesh before a picture is worth its time.
const CALM: u32 = 4;
/// The part of itself by which light has to be another one, and for how many frames, before the pictures are taken again for it.
const FAR: f32 = 0.1;
const LONG: u32 = 30;
/// Places of `Fill` in their buffer.
const STRIDE: u64 = 256;

const C: ShaderStages = ShaderStages::COMPUTE;
const FILL: &str = include_str!("fill.wgsl");
/// Group 0 of a pass with [`LOOKUP`] has these two, see [`entries`].
pub const LOOKUP: &str = include_str!("boxes.wgsl");
pub const fn bindings() -> [BindGroupLayoutEntry; 2] {
    [uniform::<GpuBoxes>(30, C), texture_smooth(31, C, TextureViewDimension::CubeArray)]
}

const FACE: usize = 0;
const SHRINK: usize = 1;
const BLUR: usize = 2;
const WRITTEN: BindGroupLayoutEntry = storage_texture(3, C, horizon_gpu::StorageTextureAccess::WriteOnly, HDR_FORMAT);

const fn pass(entry: &'static str, max_storage: u32, groups: &'static [&'static [BindGroupLayoutEntry]]) -> PassDesc {
    PassDesc { entry, also: &[], kind: PassKind::Compute, max_storage, shader: &[COMMON, TYPES, FILL], groups }
}
pub const PASSES: [PassDesc; 3] = [
    pass(
        "cs_box_face",
        1,
        &[&[
            texture_load(0, C),
            texture_depth(1, C),
            uniform::<GpuFill>(2, C),
            WRITTEN,
            texture_uint(8, C),
            uniform::<GpuView>(9, C),
            storage(10, C),
        ]],
    ),
    pass("cs_box_shrink", 0, &[&[WRITTEN, texture_load(4, C)]]),
    pass("cs_box_blur", 0, &[&[uniform::<GpuFill>(2, C), WRITTEN, filtering(5, C), texture_smooth(6, C, TextureViewDimension::Cube)]]),
];

/// `Fill` in fill.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuFill {
    face: u32,
    side: u32,
    roughness: f32,
    texels: f32,
    lamps: u32,
    pad: [u32; 3],
}

/// `ReflectionBox` in boxes.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuBox {
    to_box: [[f32; 4]; 3],
    half: [f32; 3],
    blend: f32,
    center: [f32; 3],
    layer: u32,
    share: f32,
    pad: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuBoxes {
    count: u32,
    pad: [u32; 3],
    boxes: [GpuBox; MOST],
}

/// What a pass with [`LOOKUP`] binds.
pub struct Shown {
    uniform: Input,
    images: horizon_gpu::TextureView,
    /// There are none.
    empty: bool,
}
pub fn entries(shown: &Shown) -> [(u32, BindingResource<'_>); 2] {
    [(30, shown.uniform.binding()), (31, BindingResource::TextureView(&shown.images))]
}

impl Shown {
    /// No boxes at all.
    pub fn new(gpu: &Gpu) -> Self {
        let uniform = Input::of::<GpuBoxes>(gpu);
        Self { uniform, images: whole(&cubes(gpu, "no reflection probes", 1, 1, 1)), empty: true }
    }
}

fn cubes(gpu: &Gpu, label: &str, side: u32, levels: u32, count: u32) -> horizon_gpu::Texture {
    gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: count * FACES },
        mip_level_count: levels,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING | TextureUsages::COPY_SRC | TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}
fn whole(texture: &horizon_gpu::Texture) -> horizon_gpu::TextureView {
    let dimension = Some(TextureViewDimension::CubeArray);
    texture.create_view(&horizon_gpu::TextureViewDescriptor { dimension, ..Default::default() })
}
fn part(texture: &horizon_gpu::Texture, layer: u32, level: u32) -> horizon_gpu::TextureView {
    texture.create_view(&horizon_gpu::TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2),
        base_array_layer: layer,
        array_layer_count: Some(1),
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

/// The pipelines, which stay when a world without boxes lets go of everything else.
#[derive(Clone)]
struct Stages {
    layouts: Vec<Vec<horizon_gpu::BindGroupLayout>>,
    pipelines: Vec<horizon_gpu::ComputePipeline>,
}

struct Kit {
    stages: Stages,
    sampler: horizon_gpu::Sampler,
    /// The picture that is being made, before it is blurred.
    sharp: horizon_gpu::Texture,
    /// By level, and in it by face.
    fills: horizon_gpu::Buffer,
}

impl Stages {
    fn new(gpu: &Gpu) -> Self {
        let layouts: Vec<_> = PASSES.iter().map(|pass| pass.bind_group_layouts(&gpu.device)).collect();
        let pipelines = at_once(PASSES.len(), |at| {
            let (pass, layouts) = (&PASSES[at], &layouts[at]);
            let source = horizon_gpu::ShaderSource::Wgsl(pass.source().into());
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, layouts)),
                module: &gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor { label: Some(pass.entry), source }),
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        });
        Self { layouts, pipelines }
    }
}

impl Kit {
    fn new(gpu: &Gpu, stages: &Stages) -> Self {
        let fills = uniform_buffer(gpu, "faces of a reflection probe", STRIDE * u64::from(LEVELS * FACES));
        for level in 0..LEVELS {
            for face in 0..FACES {
                let roughness = level as f32 / (LEVELS - 1) as f32;
                let fill = GpuFill { face, side: SIDE >> level, roughness, texels: SIDE as f32, lamps: 0, pad: [0; 3] };
                gpu.queue.write_buffer(&fills, STRIDE * u64::from(level * FACES + face), bytemuck::bytes_of(&fill));
            }
        }
        Self {
            stages: stages.clone(),
            sampler: linear_sampler(gpu),
            sharp: cubes(gpu, "reflection probe in the making", SIDE, LEVELS, 1),
            fills,
        }
    }

    fn fill(&self, level: u32, face: u32) -> BindingResource<'_> {
        BindingResource::Buffer(horizon_gpu::BufferBinding {
            buffer: &self.fills,
            offset: STRIDE * u64::from(level * FACES + face),
            size: std::num::NonZeroU64::new(size_of::<GpuFill>() as u64),
        })
    }

    fn run(&self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, stage: usize, entries: &[(u32, BindingResource<'_>)], side: u32) {
        let group = bind(gpu, PASSES[stage].entry, &self.stages.layouts[stage][0], entries);
        let mut pass = encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor { label: Some("reflection probe"), timestamp_writes: None });
        pass.set_pipeline(&self.stages.pipelines[stage]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(side.div_ceil(8), side.div_ceil(8), 1);
    }

    /// The levels of the sharp picture, once it has all its faces.
    fn shrink(&self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder) {
        for level in 1..LEVELS {
            for face in 0..FACES {
                let (from, to) = (part(&self.sharp, face, level - 1), part(&self.sharp, face, level));
                let entries = [(3, BindingResource::TextureView(&to)), (4, BindingResource::TextureView(&from))];
                self.run(gpu, encoder, SHRINK, &entries, SIDE >> level);
            }
        }
    }

    fn blur(&self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder, images: &horizon_gpu::Texture, layer: u32, level: u32) {
        let cube = self.sharp.create_view(&horizon_gpu::TextureViewDescriptor {
            dimension: Some(TextureViewDimension::Cube),
            ..Default::default()
        });
        for face in 0..FACES {
            let to = part(images, layer * FACES + face, level);
            let entries = [
                (2, self.fill(level, face)),
                (3, BindingResource::TextureView(&to)),
                (5, BindingResource::Sampler(&self.sampler)),
                (6, BindingResource::TextureView(&cube)),
            ];
            self.run(gpu, encoder, BLUR, &entries, SIDE >> level);
        }
    }
}

struct Images {
    texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
    count: u32,
}

/// What a box knows.
struct Known {
    probe: ReflectionProbe,
    /// Its picture, and from where that was taken.
    picture: Option<(u32, Vec3)>,
    share: f32,
    /// There is something new to see, since this many frames.
    old: Option<u32>,
}

/// The light a picture was made in.
#[derive(Default)]
struct Seen {
    environment: GpuEnvironment,
    lights: Vec<GpuLight>,
    meshes: u32,
    /// The light probes still changed.
    probes_change: bool,
    /// What the parts of the light counted for, and the frames since they have been far from that.
    factors: Factors,
    apart: u32,
}

/// A picture that is being made.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Making {
    /// Whose it is, and from where it is taken.
    entity: u32,
    from: Vec3,
    /// The image it goes to. It stays the same until the picture is done, whichever others become free meanwhile.
    layer: u32,
    /// What comes next.
    step: u32,
}

#[derive(Default)]
pub struct Boxes {
    stages: Late<Stages>,
    kit: Option<Kit>,
    capture: Option<Capture>,
    images: Option<Images>,
    /// The first one has the highest priority.
    known: Vec<Known>,
    current: Option<Making>,
    /// The last one that got a picture.
    turn: usize,
    seen: Seen,
    calm: u32,
}

/// Goes on with the pictures of the reflection probes, a step in each frame, and more until every box has one. It submits its
/// work itself, like the light probes, and has to come after them.
pub fn draw_boxes(passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
    let mut boxes = std::mem::take(&mut passes.probe.boxes);
    boxes.draw(passes, gpu, scene, world, frame);
    passes.probe.boxes = boxes;
}

impl Boxes {
    /// The next world is another one, whose boxes may have the same numbers. The pipelines and images stay.
    pub fn forget(&mut self) {
        self.known.clear();
        (self.current, self.turn, self.seen, self.calm) = (None, 0, Seen::default(), 0);
    }

    /// The pipelines, ahead of the first box if there are any.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, first: First) {
        self.stages.prepare(first.needs(!world.probes.is_empty()), || Stages::new(gpu));
    }

    pub fn is_making(&self) -> bool {
        self.stages.is_making()
    }

    /// Boxes that wait for a picture.
    pub fn left(&self) -> u32 {
        self.known.iter().filter(|known| known.old.is_some()).count() as u32
    }

    fn draw(&mut self, passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
        if world.probes.is_empty() {
            *self = Self { stages: std::mem::take(&mut self.stages), ..Self::default() };
            return;
        }
        let eyes: Vec<_> = world.views.iter().map(|view| view.camera.position).collect();
        self.meet(&world.probes, &eyes);
        self.look(passes, world);
        // A box waits for these with what is seen without it, as it does for its picture. Both begin to be made in the same frame.
        let ready = [self.stages.get(gpu, Stages::new).is_some(), passes.draws_faces(gpu)];
        // The settings of the light probes say whether anything may be drawn ahead of a frame.
        let allowed = world.views.iter().any(|view| view.settings.light_probe_faces > 0 || view.settings.gi != crate::GiMode::Probes);
        if ready != [true; 2] || !allowed || passes.stream.is_waiting() || self.calm < CALM || !crate::capture::has_room(world, 1) {
            return;
        }
        let first = self.known.iter().any(|known| known.picture.is_none());
        self.make_room(gpu);
        for _ in 0..if first { 2 } else { 1 } {
            if self.current.is_none() {
                self.current = self.choose();
            }
            let Some(making) = self.current else { return };
            self.step(passes, gpu, scene, world, frame, making);
        }
    }

    /// Takes over what is known of the boxes that are still there. A box that got too far away gives its place to another,
    /// and is captured anew when somebody comes back.
    fn meet(&mut self, probes: &[ReflectionProbe], eyes: &[Vec3]) {
        let away = |at: usize| {
            let probe = &probes[at];
            let metres = crate::nearest::to_nearest(eyes, |eye| {
                let inside = probe.rotation.inverse() * (eye - probe.position);
                (inside.abs() - probe.half_extent).max(Vec3::ZERO).length()
            });
            (metres, self.known.iter().any(|known| known.probe.entity == probe.entity))
        };
        let mut chosen = crate::nearest::first(probes.len(), MOST, away);
        chosen.truncate(MOST);
        let probes = || chosen.iter().map(|at| &probes[*at]);
        let same = self.known.len() == chosen.len()
            && probes().all(|probe| self.known.iter().any(|known| known.probe == *probe));
        if same {
            return;
        }
        let mut old = std::mem::take(&mut self.known);
        self.known.extend(probes().map(|probe| {
            let Some(at) = old.iter().position(|known| known.probe.entity == probe.entity) else {
                return Known { probe: *probe, picture: None, share: 0.0, old: Some(0) };
            };
            let mut known = old.swap_remove(at);
            if known.probe.position != probe.position {
                known.old.get_or_insert(0);
            }
            known.probe = *probe;
            known
        }));
        // A small box inside of a large one knows more of its place.
        let size = |known: &Known| known.probe.half_extent.element_product();
        self.known.sort_by(|a, b| b.probe.priority.cmp(&a.probe.priority).then(size(a).total_cmp(&size(b))));
        if let Some(making) = self.current
            && !self.known.iter().any(|known| known.probe.entity == making.entity)
        {
            self.current = None;
        }
    }

    fn look(&mut self, passes: &Passes, world: &RenderWorld3D) {
        // Clouds and the colour of the sun go on all the time. A picture is taken again when they have been far from what it shows for
        // a while, and a flash is over before that.
        let environment = Held::by(&world.environment).fixed(&world.environment);
        let factors = Factors::of(&world.environment, &world.shares);
        let is_far = factors.is_apart(&self.seen.factors, FAR);
        self.seen.apart = if is_far { self.seen.apart + 1 } else { 0 };
        let other_light = self.seen.apart >= LONG;
        let meshes = passes.stream.loaded();
        let probes_change = passes.gi.counts()[1] > 0;
        let seen = &mut self.seen;
        self.calm = if seen.meshes == meshes { self.calm.saturating_add(1) } else { 0 };
        let changed = other_light
            || seen.environment != environment
            || seen.lights != world.lights
            || seen.meshes != meshes
            || seen.probes_change && !probes_change;
        (seen.environment, seen.meshes, seen.probes_change) = (environment, meshes, probes_change);
        if changed {
            (seen.factors, seen.apart) = (factors, 0);
            seen.lights.clone_from(&world.lights);
        }
        for known in &mut self.known {
            match &mut known.old {
                Some(frames) => *frames += 1,
                None if changed || known.probe.always => known.old = Some(0),
                None => {}
            }
            if known.picture.is_some() {
                known.share = (known.share + 1.0 / FADE).min(1.0);
            }
        }
    }

    /// One image for each box, and one that is being made.
    fn make_room(&mut self, gpu: &Gpu) {
        let count = self.known.len() as u32 + 1;
        if self.images.as_ref().is_some_and(|images| images.count >= count) {
            return;
        }
        let texture = cubes(gpu, "reflection probes", SIDE, LEVELS, count);
        if let Some(old) = &self.images {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            for level in 0..LEVELS {
                let from = horizon_gpu::TexelCopyTextureInfo { mip_level: level, ..old.texture.as_image_copy() };
                let to = horizon_gpu::TexelCopyTextureInfo { mip_level: level, ..texture.as_image_copy() };
                let size = horizon_gpu::Extent3d { width: SIDE >> level, height: SIDE >> level, depth_or_array_layers: old.count * FACES };
                encoder.copy_texture_to_texture(from, to, size);
            }
            gpu.queue.submit([encoder.finish()]);
        }
        self.images = Some(Images { view: whole(&texture), texture, count });
    }

    /// The next box that has something new to show. Those without a picture come first.
    fn choose(&mut self) -> Option<Making> {
        // The image that belongs to no box.
        let taken = |layer: u32| self.known.iter().any(|known| known.picture.is_some_and(|(own, _)| own == layer));
        let layer = (0..=self.known.len() as u32).find(|layer| !taken(*layer))?;
        let count = self.known.len();
        let waits_for_light = self.seen.probes_change;
        let ready = |known: &Known| known.old.is_some_and(|frames| !waits_for_light || frames > PATIENCE);
        let mut next = (1..=count).map(|i| (self.turn + i) % count).filter(|at| ready(&self.known[*at]));
        let at = next.clone().find(|at| self.known[*at].picture.is_none()).or_else(|| next.next())?;
        self.turn = at;
        let known = &mut self.known[at];
        known.old = None;
        Some(Making { entity: known.probe.entity, from: known.probe.position, layer, step: 0 })
    }

    #[allow(clippy::too_many_arguments)]
    fn step(
        &mut self,
        passes: &mut Passes,
        gpu: &Gpu,
        scene: &mut SceneResources,
        world: &RenderWorld3D,
        frame: u32,
        making: Making,
    ) {
        let Making { entity, from, layer, step } = making;
        let (Some(images), Some(stages)) = (&self.images, self.stages.made()) else { return };
        let kit = self.kit.get_or_insert_with(|| Kit::new(gpu, stages));
        if step < FACES {
            let lamps = scene.lamps.now(world).len() as u32;
            let at = STRIDE * u64::from(step) + std::mem::offset_of!(GpuFill, lamps) as u64;
            gpu.queue.write_buffer(&kit.fills, at, bytemuck::bytes_of(&lamps));
            let lights = scene.lights.clone();
            let mut studio = Studio { gpu, scene, passes, world, lamps: &world.lights, frame };
            let capture = self.capture.get_or_insert_with(|| Capture::plain(gpu, SIDE, 1));
            capture.draw(&mut studio, from, step, Lit::AsSeen, |encoder, _, targets| {
                let to = part(&kit.sharp, step, 0);
                let entries = [
                    (0, BindingResource::TextureView(&targets.hdr.view)),
                    (1, BindingResource::TextureView(&targets.depth.view)),
                    (2, kit.fill(0, step)),
                    (3, BindingResource::TextureView(&to)),
                    (8, BindingResource::TextureView(&targets.gb_normal.view)),
                    (9, targets.uniform.as_entire_binding()),
                    (10, lights.as_entire_binding()),
                ];
                kit.run(gpu, encoder, FACE, &entries, SIDE);
            });
            capture.submit(gpu);
        } else {
            let mut encoder = gpu.device.create_command_encoder(&horizon_gpu::CommandEncoderDescriptor { label: Some("reflection probe") });
            if step == FACES {
                kit.shrink(gpu, &mut encoder);
            }
            kit.blur(gpu, &mut encoder, &images.texture, layer, step - FACES);
            gpu.queue.submit([encoder.finish()]);
        }
        self.current = Some(Making { step: step + 1, ..making });
        if step + 1 == STEPS {
            self.current = None;
            if let Some(known) = self.known.iter_mut().find(|known| known.probe.entity == entity) {
                known.picture = Some((layer, from));
            }
        }
    }

    /// Whether a view has the images that there are now.
    pub fn fits(&self, shown: &Shown) -> bool {
        self.images.as_ref().map_or(shown.empty, |images| images.view == shown.images)
    }
    pub fn shown(&self, gpu: &Gpu) -> Shown {
        let none = Shown::new(gpu);
        match &self.images {
            Some(images) => Shown { images: images.view.clone(), empty: false, ..none },
            None => none,
        }
    }

    /// Writes what a view sees of the boxes, and says how many there are.
    pub fn show(&self, shown: &Shown, eye: Vec3) -> u32 {
        if shown.empty {
            return 0;
        }
        let mut all = GpuBoxes::zeroed();
        for known in &self.known {
            let Some((layer, from)) = known.picture.filter(|_| known.share > 0.0) else { continue };
            let ReflectionProbe { position, rotation, half_extent, blend, .. } = known.probe;
            all.boxes[all.count as usize] = GpuBox {
                to_box: to_box(position - eye, rotation),
                half: half_extent.into(),
                blend,
                center: (from - eye).into(),
                layer,
                share: known.share,
                pad: [0.0; 3],
            };
            all.count += 1;
        }
        shown.uniform.write(0, bytemuck::bytes_of(&all));
        all.count
    }
}

fn to_box(position: Vec3, rotation: Quat) -> [[f32; 4]; 3] {
    let to = Mat4::from_rotation_translation(rotation.normalize(), position).inverse();
    [0, 1, 2].map(|row| to.row(row).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smaller_box_and_a_higher_priority_come_first() {
        let probe = |entity: u32, half: f32, priority: i32| ReflectionProbe {
            entity,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            half_extent: Vec3::splat(half),
            blend: 0.5,
            priority,
            always: false,
        };
        let mut boxes = Boxes::default();
        boxes.meet(&[probe(1, 9.0, 0), probe(2, 1.0, 0), probe(3, 20.0, 5)], &[]);
        assert_eq!(boxes.known.iter().map(|k| k.probe.entity).collect::<Vec<_>>(), [3, 2, 1]);
        boxes.known[1].picture = Some((4, Vec3::ZERO));
        boxes.known[1].old = None;
        // It keeps its picture while others go, and wants a new one when it moves.
        boxes.meet(&[probe(2, 1.0, 0)], &[]);
        assert_eq!((boxes.known.len(), boxes.known[0].picture, boxes.known[0].old), (1, Some((4, Vec3::ZERO)), None));
        boxes.meet(&[ReflectionProbe { position: Vec3::X, ..probe(2, 1.0, 0) }], &[]);
        assert!(boxes.known[0].picture.is_some() && boxes.known[0].old.is_some());
        // Forty rooms in a row: whoever walks through them has the ones around.
        let many: Vec<_> = (0..40).map(|i| ReflectionProbe { position: Vec3::X * (i * 10) as f32, ..probe(i, 5.0, 0) }).collect();
        let mut rooms = |x: f32| {
            boxes.meet(&many, &[Vec3::X * x]);
            let mut all: Vec<_> = boxes.known.iter().map(|k| k.probe.entity).collect();
            all.sort_unstable();
            all
        };
        assert_eq!(rooms(0.0), (0..16).collect::<Vec<_>>());
        assert_eq!(rooms(390.0), (24..40).collect::<Vec<_>>());
        // Between two rooms nothing comes and goes.
        let there = rooms(204.0);
        assert!(there.contains(&20) && (0..20).all(|step| rooms(204.0 + (step % 2) as f32) == there));
    }

    #[test]
    fn a_picture_stays_in_its_image_until_it_is_done() {
        let probe = |entity: u32| ReflectionProbe {
            entity,
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            half_extent: Vec3::splat(1.0 + entity as f32),
            blend: 0.5,
            priority: 0,
            always: false,
        };
        let mut boxes = Boxes::default();
        boxes.meet(&[probe(1), probe(2), probe(3)], &[]);
        for (at, known) in boxes.known.iter_mut().enumerate().take(2) {
            (known.picture, known.old) = (Some((at as u32, Vec3::ZERO)), None);
        }
        let making = boxes.choose().unwrap();
        assert_eq!((making.entity, making.layer), (3, 2));
        boxes.current = Some(Making { step: FACES + 2, ..making });
        // The first image is free now, and has nothing of the picture.
        boxes.meet(&[probe(2), probe(3)], &[]);
        assert_eq!(boxes.current.map(|making| (making.layer, making.step)), Some((2, FACES + 2)));
        // Another scene has a box with the same number.
        boxes.forget();
        boxes.meet(&[probe(2)], &[]);
        assert!(boxes.current.is_none() && boxes.known[0].picture.is_none() && boxes.left() == 1);
    }

    #[test]
    fn a_turned_box_knows_its_places() {
        let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let rows = to_box(Vec3::new(1.0, 2.0, 3.0), turn).map(glam::Vec4::from);
        let place = Vec3::new(1.0, 2.0, 3.0) + turn * Vec3::new(0.5, 0.25, -0.125);
        let at = rows.map(|row| row.dot(place.extend(1.0)));
        assert!((Vec3::from(at) - Vec3::new(0.5, 0.25, -0.125)).length() < 1e-6, "{at:?}");
        assert_eq!(size_of::<GpuBoxes>(), 16 + MOST * 96);
    }
}
