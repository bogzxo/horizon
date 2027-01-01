//! What can be seen from a point, in the six faces of a cube (plan sections 7.3 and 7.4). Each face goes through the same
//! passes as a view of the world.
//!
//! Faces are submitted in front of the frame. So they may use the lists that all views share, and the frame that is being
//! recorded finds them as if nothing had happened. Those of one place share a submission: it costs the processor as much as
//! some passes, and other programs come between two of them.

use bytemuck::{Pod, Zeroable};
use glam::{Mat3, Quat, Vec2, Vec3};
use horizon_core::diagnostics::SlowRender;
use horizon_nanite::gpu::{GpuEnvironment, GpuLight, GpuView, VIEW_OF_PROBE};
use horizon_gpu::{BindingResource, ShaderStages, TextureViewDimension};

use crate::at_once::join;
use crate::frame::{ArgsStep, Commands, FrameContext, Occlusion, Passes, Step};
use crate::gi::shares::{self, Held, PARTS};
use crate::glass::panes::{self, Panes, no_depth};
use crate::parts::mark;
use crate::pass::*;
use crate::resources::{Gpu, MAX_LIGHTS, SceneResources, ViewResources, storage_buffer, uniform_buffer};
use crate::shaders::{COMMON, GEOMETRY, GUSTS, RESOLVE, TYPES, WIND};
use crate::sky::{GpuSkyLight, SKY_LIGHT, SkyMaps, bind, filtering, texture_smooth};
use crate::view::{ViewInputs, gpu_view};
use crate::{Camera, GiMode, HardwareRaster, LightShares, Projection3D, RenderWorld3D, Settings3D, SoftwareRaster, View3D};

const C: ShaderStages = ShaderStages::COMPUTE;
/// Pixels a side of a face for the light probes, `SIDE` in face.wgsl.
pub const SIDE: u32 = 64;
pub const FACES: u32 = 6;
const PIXELS: u64 = (SIDE * SIDE * FACES) as u64;
/// The distance of every pixel, 8 words for each block of 4 x 4 of them, and the distance of the nearest pane in every pixel. Then
/// three words for each block in every part of the light but the first.
const FACE_WORDS: u64 = PIXELS * 5 / 2 + PIXELS / 16 * 3 * (PARTS as u64 - 1);
/// Metres. A probe has to stand farther than this from everything.
pub const NEAR: f32 = 0.02;
/// Bytes for the data of a few faces, most of it the views of the shadows.
const BELT: u64 = 512 << 10;

/// How many texels of a sun's shadow go into a pixel of a face, along each side. A larger face needs no finer shadows.
pub fn finer_shadows(side: u32) -> f32 {
    8.0 * SIDE as f32 / side as f32
}

/// Goes into the group of materials, behind the two that resolve.wgsl declares.
pub const FACE: PassDesc = PassDesc {
    entry: "cs_face",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 8,
    shader: &[COMMON, TYPES, GEOMETRY, GUSTS, WIND, RESOLVE, SKY_LIGHT, include_str!("face.wgsl")],
    groups: &[
        &[
            uniform::<GpuView>(0, C),
            texture_uint(1, C),
            texture_load(2, C),
            texture_smooth(3, C, TextureViewDimension::D2),
            filtering(4, C),
            uniform::<GpuFace>(5, C),
            texture_depth(6, C),
            texture_load(7, C),
        ],
        &[storage(0, C), storage(1, C), storage(2, C), storage(3, C), storage(4, C)],
        &[storage(0, C), storage(1, C), storage_mut(2, C)],
    ],
};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuFace {
    number: u32,
    part: u32,
    whole: u32,
    pad: u32,
}

/// How a face is lit.
#[derive(Clone, Copy)]
pub enum Lit<'a> {
    /// Not at all, only its shape is asked for.
    Not,
    /// As a view sees it.
    AsSeen,
    /// Once for each part of the light that is held, by surroundings of a fixed strength, see [`Held::fixed`]. With `whole` all of it
    /// is in the first part, by the surroundings as they are, which tests compare the parts with.
    InParts { held: Held, environment: &'a GpuEnvironment, whole: bool },
}

/// The numbers of the sky for the parts: none at all, only those of the sun, and only those of the sky.
struct Skies([SkyMaps; 3]);

impl Skies {
    fn new(gpu: &Gpu) -> Self {
        Self([0; 3].map(|_| SkyMaps::empty(gpu)))
    }

    /// Takes over the numbers of this sky.
    fn follow(&self, encoder: &mut horizon_gpu::CommandEncoder, sky: &SkyMaps) {
        use std::mem::offset_of;
        let (sun, ground) = (offset_of!(GpuSkyLight, sun), offset_of!(GpuSkyLight, ground));
        let (outer, sh) = (offset_of!(GpuSkyLight, outer), offset_of!(GpuSkyLight, sh));
        for (to, from, until) in [(1, sun, ground), (1, outer, sh), (2, ground, outer), (2, sh, size_of::<GpuSkyLight>())] {
            encoder.copy_buffer_to_buffer(&sky.light, from as u64, &self.0[to].light, from as u64, (until - from) as u64);
        }
    }

    fn of(&self, part: usize, sky: &SkyMaps) -> SkyMaps {
        let number = match part {
            shares::SUN => 1,
            shares::SKY => 2,
            _ => 0,
        };
        sky.variant(number as u64, &self.0[number], number != 2)
    }
}

/// The steps of a frame that a face takes. Nothing is hidden in the first pass of culling when nothing is known of the last
/// frame, so there is no second one. The sky comes from its map, without the sun, which is not indirect light.
const STEPS: &[Step] = &[
    Step::ResetArguments,
    Step::InstanceCull(Occlusion::First),
    Step::NodeCull(Occlusion::First),
    Step::MakeArgs(ArgsStep::FirstNodes),
    Step::ClusterCull(Occlusion::First),
    Step::MakeArgs(ArgsStep::FirstClusters),
    Step::HardwareRaster(Occlusion::First),
    Step::ShadowPages,
    Step::LightMasks,
    Step::Classify,
    Step::Shade,
    Step::Gi,
    Step::Lighting,
];
/// So many of them come before the light. The others are taken once for each part of it.
const SURFACE: usize = 11;
/// So many of them give the shape of what is around, without any light.
const SHAPE: usize = 7;

/// Views that a folder keeps something for: those of the world, and behind them the faces, if there are any.
pub fn view_slots(ctx: &FrameContext<'_>) -> usize {
    let faces = match ctx.world {
        world if !world.probes.is_empty() => 2,
        world => usize::from(!world.light_probes.is_empty()),
    };
    (ctx.world.views.len() + faces).max(ctx.view_index + 1)
}

/// Whether faces have shadows of the sun, those of the light probes in slot 0 and those of the reflection probes in slot 1.
/// Without them the sun would shine into every room.
pub fn has_room(world: &RenderWorld3D, slot: usize) -> bool {
    world.views.len() + slot < crate::shadow::CAMERAS
}

/// The shader that draws the backs of surfaces too. Something that stands inside a wall has to see that it does.
pub fn both_sides(source: &str) -> String {
    const ONE: &str = "const BOTH_SIDES = false;";
    debug_assert_eq!(source.matches(ONE).count(), 1);
    source.replace(ONE, "const BOTH_SIDES = true;")
}

/// The camera of a face. They look along +x, -x, +y, -y, +z and -z, as `forward_of` and `up_of` in gather.wgsl know.
pub fn face_rotation(face: u32) -> Quat {
    let mut ahead = Vec3::ZERO;
    ahead[face as usize / 2] = if face.is_multiple_of(2) { 1.0 } else { -1.0 };
    let up = if face / 2 == 1 { Vec3::Z } else { Vec3::Y };
    Quat::from_mat3(&Mat3::from_cols(ahead.cross(up), up, -ahead))
}

/// What faces are drawn with, all of it borrowed from the renderer.
pub struct Studio<'a> {
    pub gpu: &'a Gpu,
    pub scene: &'a mut SceneResources,
    pub passes: &'a mut Passes,
    pub world: &'a RenderWorld3D,
    /// The lamps of the world as they light the faces.
    pub lamps: &'a [GpuLight],
    pub frame: u32,
}

/// The pipelines of the faces for the light probes. They stay when the scene is another one.
#[derive(Clone)]
pub struct Gather {
    layouts: Vec<horizon_gpu::BindGroupLayout>,
    pipeline: horizon_gpu::ComputePipeline,
    /// Made without waiting for the first pane. A probe that doesn't know of one keeps the light of the room behind it.
    panes: panes::Stages,
}

impl Gather {
    pub fn new(gpu: &Gpu) -> Self {
        let pass = &FACE;
        let layouts = pass.bind_group_layouts(&gpu.device);
        let gather = || {
            let module = gpu.device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some(pass.entry),
                source: horizon_gpu::ShaderSource::Wgsl(pass.source().into()),
            });
            gpu.device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
                label: Some(pass.entry),
                layout: Some(&pass.pipeline_layout(&gpu.device, &layouts)),
                module: &module,
                entry_point: Some(pass.entry),
                compilation_options: Default::default(),
                cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            })
        };
        let (pipeline, panes) = join(gather, || panes::Stages::new(gpu));
        Self { layouts, pipeline, panes }
    }
}

pub struct Capture {
    /// Behind the views of the world.
    slot: usize,
    /// Only the light probes want to know what `cs_face` finds.
    gather: Option<Gather>,
    targets: ViewResources,
    /// The faces that are not submitted yet.
    encoder: Option<horizon_gpu::CommandEncoder>,
    face: horizon_gpu::Buffer,
    /// What `cs_face` leaves of all six faces.
    pub faces: horizon_gpu::Buffer,
    lights: Vec<GpuLight>,
    /// Where the window panes are, once a world has glass, and what stands for them before.
    panes: Option<Panes>,
    no_panes: horizon_gpu::TextureView,
    skies: Option<Skies>,
    /// With the generations of the scene, the targets and the sky, and whether there are panes.
    groups: Option<([u64; 4], [horizon_gpu::BindGroup; 3])>,
    /// Gets a mark ahead of the next face, which is the first of a frame, and one behind each submission. Then the first one is there.
    pub marks: Option<(horizon_gpu::QuerySet, bool)>,
}

impl Capture {
    /// For the light probes.
    pub fn new(gpu: &Gpu, gather: &Gather) -> Self {
        Self { gather: Some(gather.clone()), faces: storage_buffer(gpu, "cube faces", FACE_WORDS * 4), ..Self::plain(gpu, SIDE, 0) }
    }

    /// For somebody who takes the light and the depth of a face themselves. Each has a slot of its own.
    pub fn plain(gpu: &Gpu, side: u32, slot: usize) -> Self {
        // No view of the world ever has this generation.
        let mut targets = ViewResources::new(gpu, [side; 2], (1 << 63) + ((slot as u64) << 32));
        targets.capture = true;
        targets.belt = Some(horizon_gpu::util::StagingBelt::new(gpu.device.clone(), BELT));
        Self {
            slot,
            gather: None,
            targets,
            encoder: None,
            face: uniform_buffer(gpu, "cube face", size_of::<GpuFace>() as u64),
            faces: storage_buffer(gpu, "no cube faces", 4),
            lights: Vec::with_capacity(MAX_LIGHTS as usize),
            panes: None,
            no_panes: no_depth(gpu),
            skies: None,
            groups: None,
            marks: None,
        }
    }

    /// Draws one face from a place in the world and leaves what it shows in `faces`, lit as `lit` says.
    /// `finish` may add commands that read it, what the passes left in the scene, or the images of the face. All of it waits
    /// for [`submit`](Self::submit). Until then every face has to be drawn from the same place.
    pub fn draw(
        &mut self,
        studio: &mut Studio<'_>,
        place: Vec3,
        face: u32,
        lit: Lit<'_>,
        finish: impl FnOnce(&mut horizon_gpu::CommandEncoder, &SceneResources, &ViewResources),
    ) {
        let side = self.targets.size[0];
        let Studio { gpu, scene, passes, world, lamps, frame } = studio;
        let camera = Camera {
            position: place,
            rotation: face_rotation(face),
            projection: Projection3D::Perspective { fov: 90.0 },
            near: NEAR,
        };
        let settings = Settings3D {
            // Pixels are 3 cm wide a metre away, and walls have to stay where they are.
            threshold_px: 0.125 * side as f32 / SIDE as f32,
            gi: GiMode::Probes,
            occlusion_culling: false,
            sw_max_px: Some(0.0),
            gtao: false,
            taa: false,
            bloom: false,
            ..Settings3D::default()
        };
        let view = View3D { extent: [side; 2], camera, previous: camera, cut: true, settings, ..View3D::default() };
        let inputs = ViewInputs {
            frame: *frame,
            instance_count: scene.instances_of(world),
            page_capacity: scene.capacity.virtual_pages,
            size: [side; 2],
            jitter: Vec2::ZERO,
            previous_jitter: Vec2::ZERO,
            hzb_valid: false,
            sw_max_px: 0.0,
        };
        // The parts of the light are kept without the shares of the moment.
        let shares = if matches!(lit, Lit::AsSeen) { world.shares } else { LightShares::ALL };
        let given = gpu_view(&view, &inputs);
        let uniform = GpuView { glow: [shares.glow(), 0.0, 0.0, 0.0], flags: given.flags | VIEW_OF_PROBE, ..given };
        // With a frame number that stays, the noise of the shadows is the same in every face.
        let still = GpuView { frame: 0, ..uniform };
        let label = Some("cube faces");
        let new = || gpu.device.create_command_encoder(&horizon_gpu::CommandEncoderDescriptor { label });
        let mut encoder = self.encoder.take().unwrap_or_else(new);
        if let Some((queries, began)) = &mut self.marks
            && !std::mem::replace(began, true)
        {
            mark(&mut encoder, queries, 0);
        }
        self.lights.clear();
        self.lights.extend(scene.lamps.of(lamps).map(|light| GpuLight {
            position: (Vec3::from(light.position) - place).into(),
            color: shares.of_lamp(&light),
            ..light
        }));
        if !self.lights.is_empty() {
            gpu.queue.write_buffer(&scene.lights, 0, bytemuck::cast_slice(&self.lights));
        }

        let view_uniform = self.targets.uniform.clone();
        let mut ctx = FrameContext {
            gpu,
            encoder: Commands::new(gpu, &mut encoder),
            scene,
            targets: &mut self.targets,
            world,
            view: &view,
            view_index: world.views.len() + self.slot,
            frame: *frame,
            bvh_levels: passes.stream.bvh_levels(),
            hardware: HardwareRaster::VertexPulling,
            software: SoftwareRaster::Off,
        };
        ctx.write(&view_uniform, bytemuck::bytes_of(&uniform));
        ctx.write(&self.face, bytemuck::bytes_of(&GpuFace { number: face, part: 0, whole: 0, pad: 0 }));
        if let Lit::InParts { environment, .. } = lit {
            ctx.targets.environment = Some(*environment);
        }
        let steps = match lit {
            Lit::Not => &STEPS[..SHAPE],
            Lit::AsSeen => STEPS,
            Lit::InParts { .. } => &STEPS[..SURFACE],
        };
        for step in steps {
            if *step == Step::ShadowPages {
                ctx.write(&view_uniform, bytemuck::bytes_of(&still));
            }
            passes.step(*step, &mut ctx);
        }
        if let Some(gather) = self.gather.as_ref().filter(|_| !matches!(lit, Lit::Not)) {
            if !Panes::is_needed(world) {
                self.panes = None;
            } else {
                self.panes.get_or_insert_with(|| Panes::new(gpu, side, &gather.panes)).record(&mut ctx);
            }
        }
        if let Some(Gather { layouts, pipeline, .. }) = &self.gather {
            let made_for =
                [ctx.scene.generation(), ctx.targets.generation(), ctx.scene.sky.generation(), u64::from(self.panes.is_some())];
            // The light of the parts may give the targets another generation, but none of the images that are read here.
            if self.groups.as_ref().is_none_or(|(old, _)| *old != made_for) {
                let panes = self.panes.as_ref().map_or(&self.no_panes, |panes| &panes.depth);
                self.groups = Some((made_for, groups_of(gpu, layouts, ctx.scene, ctx.targets, [&self.face, &self.faces], panes)));
            }
            let Some((_, groups)) = &self.groups else { return };
            let show = |ctx: &mut FrameContext<'_>| {
                let pass = ctx.encoder.compute("what a face shows");
                pass.set_pipeline(pipeline);
                for (at, group) in (0..).zip(groups) {
                    pass.set_bind_group(at, group, &[]);
                }
                pass.dispatch_workgroups(SIDE / 8, SIDE / 8, 1);
            };
            if let Lit::InParts { held, environment, whole } = lit {
                let sky = ctx.scene.sky.clone();
                let skies = self.skies.get_or_insert_with(|| Skies::new(gpu));
                skies.follow(&mut ctx.encoder, &sky);
                let surroundings = ctx.scene.environment.clone();
                for part in held.all() {
                    // What glows is in the image, and belongs to the first part.
                    if part != shares::LAMPS {
                        clear(&mut ctx);
                    }
                    let only = if whole { *environment } else { Held::only(part, environment) };
                    ctx.scene.sky = if whole { sky.clone() } else { skies.of(part, &sky) };
                    (ctx.targets.environment, ctx.targets.part) = (Some(only), Some(part));
                    ctx.write(&surroundings, bytemuck::bytes_of(&only));
                    let what = GpuFace { number: face, part: part as u32, whole: whole.into(), pad: 0 };
                    ctx.write(&self.face, bytemuck::bytes_of(&what));
                    STEPS[SURFACE..].iter().for_each(|step| passes.step(*step, &mut ctx));
                    show(&mut ctx);
                }
                // As the views find them.
                ctx.scene.sky = sky;
                (ctx.targets.environment, ctx.targets.part) = (None, None);
                ctx.write(&surroundings, bytemuck::bytes_of(&ctx.seen_environment()));
            } else {
                show(&mut ctx);
            }
        }
        // Closes the last pass.
        drop(ctx);
        finish(&mut encoder, scene, &self.targets);
        self.encoder = Some(encoder);
    }

    /// Hands the faces to the card. What was written to the queue until now is there before the first of them.
    pub fn submit(&mut self, gpu: &Gpu) {
        let Some(mut encoder) = self.encoder.take() else { return };
        if let Some((queries, true)) = &self.marks {
            mark(&mut encoder, queries, 1);
        }
        let _slow = SlowRender::scope("faces of light probes", "submit");
        if let Some(belt) = &mut self.targets.belt {
            belt.finish_and_recall_on_submit(&encoder);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// For every frame, since faces are only drawn now and then. What is bound stays in memory, so the buffers that the scene
    /// has replaced since the last face would stay as well, such as a geometry heap that became too small.
    pub fn let_go(&mut self, scene: &SceneResources) {
        self.groups.take_if(|(made_for, _)| made_for[0] != scene.generation());
        if let Some(panes) = &mut self.panes {
            panes.let_go(scene);
        }
    }
}

/// The bind groups of `cs_face`.
fn groups_of(
    gpu: &Gpu,
    layouts: &[horizon_gpu::BindGroupLayout],
    scene: &SceneResources,
    targets: &ViewResources,
    [face, faces]: [&horizon_gpu::Buffer; 2],
    panes: &horizon_gpu::TextureView,
) -> [horizon_gpu::BindGroup; 3] {
    use BindingResource::{Sampler, TextureView};
    let make = |group: usize, entries: &[(u32, BindingResource<'_>)]| bind(gpu, "cube face", &layouts[group], entries);
    let geometry = [&scene.instances, &scene.headers, &scene.page_table, &scene.geometry_heap, &scene.visible_clusters];
    let geometry: Vec<_> = (0..).zip(geometry).map(|(at, b)| (at, b.as_entire_binding())).collect();
    [
        make(
            0,
            &[
                (0, targets.uniform.as_entire_binding()),
                (1, TextureView(&targets.visibility.view)),
                (2, TextureView(&targets.hdr.view)),
                (3, TextureView(&scene.sky.sky_map)),
                (4, Sampler(&scene.sky.sampler)),
                (5, face.as_entire_binding()),
                (6, TextureView(panes)),
                (7, TextureView(&targets.gb_color.view)),
            ],
        ),
        make(1, &geometry),
        make(
            2,
            &[
                (0, scene.materials.as_entire_binding()),
                (1, scene.instance_materials.as_entire_binding()),
                (2, faces.as_entire_binding()),
            ],
        ),
    ]
}

/// Makes the image of a face black before it is lit by the next part.
fn clear(ctx: &mut FrameContext<'_>) {
    ctx.encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
        label: Some("no light"),
        color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
            view: &ctx.targets.hdr.view,
            depth_slice: None,
            resolve_target: None,
            ops: horizon_gpu::Operations { load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT), store: horizon_gpu::StoreOp::Store },
        })],
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shape_is_there_before_the_light() {
        assert_eq!(STEPS[SHAPE - 1], Step::HardwareRaster(Occlusion::First));
        assert_eq!(STEPS[SURFACE..], [Step::Gi, Step::Lighting]);
    }

    #[test]
    fn six_faces_see_every_direction_once() {
        for face in 0..FACES {
            let turn = face_rotation(face);
            let ahead = turn * Vec3::NEG_Z;
            assert!((ahead[face as usize / 2] - if face % 2 == 0 { 1.0 } else { -1.0 }).abs() < 1e-6, "{face}: {ahead}");
            let up = if face / 2 == 1 { Vec3::Z } else { Vec3::Y };
            assert!((turn * Vec3::Y - up).length() < 1e-6 && (turn * Vec3::X - ahead.cross(up)).length() < 1e-6);
        }
    }
}
