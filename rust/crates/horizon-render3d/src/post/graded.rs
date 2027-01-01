//! The tone map of a view with a look or a lens, see look.wgsl and seen.wgsl. The other views keep the plain one.

use std::sync::Arc;

use horizon_gpu::{BindGroup, BindingResource, TextureFormat, TextureUsages, TextureView};

use super::passes::*;
use super::{BLURRED, Post, Stage, View, curve, draw_stage, white};
use crate::Settings3D;
use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::look::{ColorTable, DirtMask, Look3D, Mask, TableShare};
use crate::resources::{Gpu, HDR_FORMAT, LAYER_FORMAT, Target};
use crate::sky::bind;

/// Steps each way of the table that all of a look goes into. See look_steps.wgsl for how near that comes.
const STEPS: u32 = 48;
/// How far red and blue lie from green at most, of the way from the middle to a corner. Together that is 1.2 %.
const APART: f32 = 0.006;

/// Whether the tone map has to do more than the plain one.
pub(super) fn is_wanted(settings: &Settings3D) -> bool {
    let lens = &settings.lens;
    !settings.look.is_neutral() || lens.vignette > 0.0 || lens.aberration > 0.0 || shows_dirt(settings)
}
fn shows_dirt(settings: &Settings3D) -> bool {
    settings.lens.dirt > 0.0 && super::blooms(settings)
}

/// What all views share.
pub(super) struct Graded {
    bake: Stage,
    layout: horizon_gpu::BindGroupLayout,
    draw: horizon_gpu::RenderPipeline,
    /// Every table and mask that somebody still has.
    tables: Vec<(Arc<ColorTable>, TextureView)>,
    masks: Vec<(Mask, TextureView)>,
    /// One texel for whatever there is none of.
    no_table: TextureView,
    no_dirt: TextureView,
}

impl Graded {
    pub fn new(gpu: &Gpu) -> Self {
        let (layout, draw) = draw_stage(gpu, &PASSES[SEEN], LAYER_FORMAT.into());
        Self {
            bake: Stage::new(gpu, &PASSES[LOOK], false),
            layout,
            draw,
            tables: vec![],
            masks: vec![],
            no_table: cube(gpu, "no table", 1, TextureUsages::empty()).create_view(&Default::default()),
            no_dirt: Target::new(gpu, "no dirt", [1, 1], 1, TextureFormat::R8Unorm, TextureUsages::empty()).view,
        }
    }

    /// Puts a table on the card once. Those that only this list still has go.
    fn table(&mut self, gpu: &Gpu, one: &Arc<ColorTable>) -> TextureView {
        if let Some((_, view)) = self.tables.iter().find(|(table, _)| Arc::ptr_eq(table, one)) {
            return view.clone();
        }
        self.tables.retain(|(table, _)| Arc::strong_count(table) > 1);
        let side = one.size();
        let texture = cube(gpu, "table of colours", side, TextureUsages::COPY_DST);
        let half = |value: f32| half::f16::from_f32(value).to_bits();
        let texels: Vec<[u16; 4]> = one.colors().iter().map(|[r, g, b]| [half(*r), half(*g), half(*b), half(1.0)]).collect();
        gpu.queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(&texels),
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * 8), rows_per_image: Some(side) },
            texture.size(),
        );
        let view = texture.create_view(&Default::default());
        self.tables.push((one.clone(), view.clone()));
        view
    }

    fn mask(&mut self, gpu: &Gpu, one: &Mask) -> TextureView {
        if let Some((_, view)) = self.masks.iter().find(|(mask, _)| mask == one) {
            return view.clone();
        }
        self.masks.retain(|(mask, _)| Arc::strong_count(&mask.0) > 1);
        let size = one.0.size();
        let made = Target::new(gpu, "dirt on the lens", size, 1, TextureFormat::R8Unorm, TextureUsages::COPY_DST);
        gpu.queue.write_texture(
            made.texture.as_image_copy(),
            one.0.shades(),
            horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0]), rows_per_image: Some(size[1]) },
            made.texture.size(),
        );
        self.masks.push((one.clone(), made.view.clone()));
        made.view
    }
}

fn cube(gpu: &Gpu, label: &str, side: u32, usage: TextureUsages) -> horizon_gpu::Texture {
    gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d { width: side, height: side, depth_or_array_layers: side },
        mip_level_count: 1,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D3,
        format: HDR_FORMAT,
        usage: usage | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// What the table of a view was made of.
#[derive(Clone, PartialEq)]
struct Made {
    look: Look3D,
    /// Temperature and tint.
    white: [f32; 2],
    curve: u32,
}

/// What a view keeps for it.
pub(super) struct GradedView {
    seen: Input,
    look: Input,
    table: Option<(TextureView, Made)>,
    /// With the mask and whether there was a table.
    groups: Option<(Option<Mask>, bool, [Option<BindGroup>; BLURRED + 1])>,
}

impl GradedView {
    pub fn new(gpu: &Gpu) -> Self {
        Self { seen: Input::of::<Seen>(gpu), look: Input::of::<Look>(gpu), table: None, groups: None }
    }
    /// Something that the bind groups name was replaced.
    pub fn forget_groups(&mut self) {
        self.groups = None;
    }
}

impl Post {
    /// Draws the layer with the look and the lens of a view. Says no while the pipelines are still being made.
    pub(super) fn draw_graded(&mut self, ctx: &mut FrameContext<'_>) -> bool {
        let Some(kit) = self.graded.get(ctx.gpu, |gpu| Box::new(Graded::new(gpu))) else { return false };
        let kit = &mut **kit;
        let Some(view) = self.views.get_mut(ctx.view_index) else { return false };
        let from = Self::picture(view, ctx.frame);
        let View { images: Some(images), graded, inputs, counted, lens, .. } = view else { return false };
        let graded = &mut **graded.get_or_insert_with(|| Box::new(GradedView::new(ctx.gpu)));
        let settings = &ctx.view.settings;

        let grades = !settings.look.is_neutral();
        if grades {
            let made = Made {
                look: settings.look.clone(),
                white: [settings.white_temperature, settings.white_tint],
                curve: curve(ctx.environment().tone_map) as u32,
            };
            if graded.table.as_ref().is_none_or(|(_, was)| *was != made) {
                let tables = made.look.tables.each_ref().map(|one| match one {
                    Some(one) => kit.table(ctx.gpu, &one.table),
                    None => kit.no_table.clone(),
                });
                graded.look.write(0, bytemuck::bytes_of(&look_inputs(&made)));
                let view = match graded.table.take() {
                    Some((view, _)) => view,
                    None => {
                        graded.groups = None;
                        cube(ctx.gpu, "look", STEPS, TextureUsages::STORAGE_BINDING).create_view(&Default::default())
                    }
                };
                use BindingResource::TextureView as Texture;
                let entries =
                    [(0, graded.look.binding()), (1, Texture(&tables[0])), (2, Texture(&tables[1])), (3, Texture(&view))];
                let group = bind(ctx.gpu, "look", &kit.bake.layout, &entries);
                let pass = ctx.encoder.compute("look");
                pass.set_pipeline(&kit.bake.pipeline);
                pass.set_bind_group(0, &group, &[]);
                let groups = STEPS.div_ceil(4);
                pass.dispatch_workgroups(groups, groups, groups);
                graded.table = Some((view, made));
            }
        }

        let dirt = shows_dirt(settings);
        let [width, height] = ctx.targets.size.map(|side| side as f32);
        let corner = width.hypot(height);
        let seen = Seen {
            vignette: settings.lens.vignette.clamp(0.0, 1.0),
            aberration: settings.lens.aberration.clamp(0.0, 1.0) * APART,
            dirt: if dirt { settings.lens.dirt.clamp(0.0, 1.0) } else { 0.0 },
            graded: grades.into(),
            corner: [width / corner, height / corner],
            pad: [0.0; 2],
        };
        graded.seen.write(0, bytemuck::bytes_of(&seen));

        let mask = dirt.then(|| settings.lens.dirt_mask.clone().unwrap_or_else(DirtMask::usual));
        if graded.groups.as_ref().is_none_or(|(was, table, _)| *was != mask || *table != grades) {
            graded.groups = Some((mask.clone(), grades, Default::default()));
        }
        let Some((.., groups)) = &mut graded.groups else { return false };
        let group = groups[from].get_or_insert_with(|| {
            use BindingResource::{Sampler, TextureView as Texture};
            let picture = lens.picture(from).or(images.picture(from)).unwrap_or(&ctx.targets.hdr.view);
            let dirty = match &mask {
                Some(mask) => kit.mask(ctx.gpu, mask),
                None => kit.no_dirt.clone(),
            };
            let table = graded.table.as_ref().filter(|_| grades).map_or(&kit.no_table, |(view, _)| view);
            let entries = [
                (0, inputs.binding()),
                (1, counted.as_entire_binding()),
                (2, Texture(picture)),
                (3, Texture(images.glow().unwrap_or(&self.black.view))),
                (4, Sampler(&self.sampler)),
                (5, graded.seen.binding()),
                (6, Texture(table)),
                (7, Texture(&dirty)),
            ];
            bind(ctx.gpu, "tone map with a look", &kit.layout, &entries)
        });
        super::draw_layer(ctx, &kit.draw, group);
        true
    }
}

fn look_inputs(made: &Made) -> Look {
    let look = &made.look;
    // A table with a share of 0 isn't read.
    let table = |one: &Option<TableShare>| {
        one.as_ref().map_or(LookTable::default(), |TableShare { table, share }| {
            let [from, to] = table.range();
            LookTable { from: from.to_array(), share: share.clamp(0.0, 1.0), over: (to - from).recip().to_array(), pad: 0.0 }
        })
    };
    let [white, tint] = made.white;
    Look {
        white: white::balance(white, tint).to_cols_array_2d().map(|[r, g, b]| [r, g, b, 0.0]),
        gain: look.gain.max(glam::Vec3::ZERO).to_array(),
        saturation: look.saturation.max(0.0),
        lift: look.lift.min(glam::Vec3::splat(0.99)).to_array(),
        contrast: look.contrast.max(0.0),
        power: look.gamma.max(glam::Vec3::splat(0.01)).recip().to_array(),
        curve: made.curve,
        tables: look.tables.each_ref().map(table),
    }
}
