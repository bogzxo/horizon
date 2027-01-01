//! Depth of field and motion blur, see focus.wgsl and blur.wgsl. A view without them has none of their images, and as long as no
//! view has them, their pipelines aren't made either.

use horizon_gpu::{BindGroup, BindingResource, TextureUsages, TextureView};

use super::passes::*;
use super::{BLURRED, FOCUSED, HDR, Post, Stage, View};
use crate::at_once::at_once;
use crate::frame::FrameContext;
use crate::inputs::Input;
use crate::look::{FILM_HEIGHT, focal_length_of};
use crate::resources::{Gpu, HDR_FORMAT, Target};
use crate::sky::bind;
use crate::view::ORTHO_FAR;
use crate::{Projection3D, View3D};

/// The largest blur of a point, as a radius: a share of the height of the picture, and in pixels. The tiles in focus.wgsl don't
/// look further.
const WIDEST: f32 = 0.025;
const WIDEST_PIXELS: f32 = 64.0;
/// The longest way that motion blur draws. Those in blur.wgsl reach 32 pixels to each side.
const LONGEST_WAY: f32 = 0.03;
const LONGEST_PIXELS: f32 = 64.0;

/// Of the picture of half the size, see cs_focus_half.
const LEVELS: u32 = 3;
/// Pixels of the shorter side. Depth of field leaves smaller views alone, which have no room for the levels.
const SMALLEST: u32 = 16;

/// Their places behind [`LENS_FIRST`].
const HALF: usize = 0;
const GATHER: usize = 1;
const LAY: usize = 2;
const TILES: usize = 3;
const WAY: usize = 4;

/// All five, for [`Late`](crate::late::Late).
pub(super) fn stages(gpu: &Gpu) -> Vec<Stage> {
    at_once(COUNT_LIT - LENS_FIRST, |at| Stage::new(gpu, &PASSES[LENS_FIRST + at], false))
}

/// Orthographic views have no lens that could be out of focus.
pub(super) fn focuses(view: &View3D) -> bool {
    view.settings.lens.aperture > 0.0 && matches!(view.camera.projection, Projection3D::Perspective { .. })
}
pub(super) fn blurs(view: &View3D) -> bool {
    view.settings.lens.motion_blur > 0.0
}

/// What a view keeps for its lens.
#[derive(Default)]
pub(super) struct LensView {
    size: [u32; 2],
    inputs: Option<Input>,
    pub focus: Option<Focus>,
    pub blur: Option<Blur>,
    /// The last frames in which there was a picture with them.
    pub focused: Option<u32>,
    pub blurred: Option<u32>,
}

pub(super) struct Focus {
    /// With two smaller ones as its mips, and each of the three by itself.
    half: Target,
    levels: [TextureView; LEVELS as usize],
    tiles: Target,
    behind: Target,
    before: Target,
    pub whole: Target,
    /// By where the picture was before, see `Post::picture`.
    groups: [Option<[BindGroup; 3]>; HDR + 1],
}

pub(super) struct Blur {
    tiles: Target,
    pub whole: Target,
    groups: [Option<[BindGroup; 2]>; FOCUSED + 1],
}

impl LensView {
    /// Makes and drops images. Says whether anything has changed, as others have bind groups with them.
    pub fn fit(&mut self, gpu: &Gpu, size: [u32; 2], focuses: bool, blurs: bool) -> bool {
        let focuses = focuses && size[0].min(size[1]) >= SMALLEST;
        if self.size == size && self.focus.is_some() == focuses && self.blur.is_some() == blurs {
            return false;
        }
        if self.size != size {
            (self.focus, self.blur, self.size) = (None, None, size);
        }
        let new = |label, size, format| Target::new(gpu, label, size, 1, format, TextureUsages::STORAGE_BINDING);
        let half = size.map(|side| side.div_ceil(2));
        if !focuses {
            self.focus = None;
        } else if self.focus.is_none() {
            let whole = Target::new(gpu, "depth of field, half", half, LEVELS, HDR_FORMAT, TextureUsages::STORAGE_BINDING);
            let level = |base_mip_level| horizon_gpu::TextureViewDescriptor {
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            };
            self.focus = Some(Focus {
                levels: [0, 1, 2].map(|at| whole.texture.create_view(&level(at))),
                half: whole,
                tiles: new("depth of field, tiles", half.map(|side| side.div_ceil(8)), PAIR_FORMAT),
                behind: new("depth of field, behind", half, HDR_FORMAT),
                before: new("depth of field, in front", half, HDR_FORMAT),
                whole: new("depth of field", size, HDR_FORMAT),
                groups: Default::default(),
            });
        }
        if !blurs {
            self.blur = None;
        } else if self.blur.is_none() {
            self.blur = Some(Blur {
                tiles: new("motion blur, tiles", half.map(|side| side.div_ceil(8)), PAIR_FORMAT),
                whole: new("motion blur", size, HDR_FORMAT),
                groups: Default::default(),
            });
        }
        if !focuses && !blurs {
            self.inputs = None;
        }
        true
    }

    /// The picture at one of the places that this makes.
    pub fn picture(&self, at: usize) -> Option<&TextureView> {
        match at {
            FOCUSED => self.focus.as_ref().map(|focus| &focus.whole.view),
            BLURRED => self.blur.as_ref().map(|blur| &blur.whole.view),
            _ => None,
        }
    }

    /// Something that the bind groups name was replaced.
    pub fn forget_groups(&mut self) {
        if let Some(focus) = &mut self.focus {
            focus.groups = Default::default();
        }
        if let Some(blur) = &mut self.blur {
            blur.groups = Default::default();
        }
    }
}

impl Post {
    /// Blurs what isn't in focus. The history of TAA stays sharp.
    pub fn focus(&mut self, ctx: &mut FrameContext<'_>) {
        if !focuses(ctx.view) {
            return;
        }
        self.prepare(ctx);
        let Some(stages) = self.lens.get(ctx.gpu, stages) else { return };
        let Some(view) = self.views.get_mut(ctx.view_index) else { return };
        let from = Self::picture(view, ctx.frame);
        let View { images, lens, counted, .. } = view;
        let lens = &mut **lens;
        let inputs = lens.inputs.get_or_insert_with(|| Input::of::<LensInputs>(ctx.gpu));
        inputs.write(0, bytemuck::bytes_of(&lens_inputs(ctx)));
        let (Some(images), Some(focus)) = (images, &mut lens.focus) else { return };
        // Nothing but TAA or the picture itself comes before it.
        let Some(place) = focus.groups.get_mut(from) else { return };
        let groups = match place {
            Some(groups) => groups,
            None => {
                use BindingResource::{Sampler, TextureView as Texture};
                let picture = images.picture(from).unwrap_or(&ctx.targets.hdr.view);
                let make = |at: usize, entries: &[(u32, BindingResource<'_>)]| {
                    bind(ctx.gpu, PASSES[LENS_FIRST + at].entry, &stages[at].layout, entries)
                };
                let given = [(0, ctx.targets.uniform.as_entire_binding()), (1, inputs.binding())];
                let seen = [(2, Texture(picture)), (3, Texture(&ctx.targets.depth.view))];
                let half: Vec<_> = given
                    .iter()
                    .chain(&seen)
                    .cloned()
                    .chain([
                        (9, Texture(&focus.levels[0])),
                        (11, Texture(&focus.tiles.view)),
                        (12, counted.as_entire_binding()),
                        (13, Texture(&focus.levels[1])),
                        (14, Texture(&focus.levels[2])),
                    ])
                    .collect();
                let gather = [
                    (1, inputs.binding()),
                    (4, Sampler(&self.sampler)),
                    (5, Texture(&focus.half.view)),
                    (6, Texture(&focus.tiles.view)),
                    (9, Texture(&focus.behind.view)),
                    (10, Texture(&focus.before.view)),
                ];
                let lay: Vec<_> = given
                    .into_iter()
                    .chain(seen)
                    .chain([
                        (4, Sampler(&self.sampler)),
                        (7, Texture(&focus.behind.view)),
                        (8, Texture(&focus.before.view)),
                        (9, Texture(&focus.whole.view)),
                    ])
                    .collect();
                place.insert([make(HALF, &half), make(GATHER, &gather), make(LAY, &lay)])
            }
        };
        let (size, half) = (ctx.targets.resolution.output, ctx.targets.resolution.output.map(|side| side.div_ceil(2)));
        let pass = ctx.encoder.compute("depth of field");
        for (at, size) in [(HALF, half), (GATHER, half), (LAY, size)] {
            stages[at].run(pass, &groups[at], size);
        }
        lens.focused = Some(ctx.frame);
    }

    /// Blurs what moves. Nothing in a frame whose motion leads nowhere.
    pub fn motion_blur(&mut self, ctx: &mut FrameContext<'_>) {
        if !blurs(ctx.view) {
            return;
        }
        self.prepare(ctx);
        let Some(stages) = self.lens.get(ctx.gpu, stages) else { return };
        let Some(view) = self.views.get_mut(ctx.view_index) else { return };
        if !view.goes_on {
            return;
        }
        let from = Self::picture(view, ctx.frame);
        let View { images, lens, .. } = view;
        let lens = &mut **lens;
        let inputs = lens.inputs.get_or_insert_with(|| Input::of::<LensInputs>(ctx.gpu));
        inputs.write(0, bytemuck::bytes_of(&lens_inputs(ctx)));
        let (Some(images), Some(blur)) = (images, &mut lens.blur) else { return };
        let Some(place) = blur.groups.get_mut(from) else { return };
        let groups = match place {
            Some(groups) => groups,
            None => {
                use BindingResource::TextureView as Texture;
                let focused = lens.focus.as_ref().filter(|_| from == FOCUSED).map(|focus| &focus.whole.view);
                let picture = focused.or(images.picture(from)).unwrap_or(&ctx.targets.hdr.view);
                let make = |at: usize, entries: &[(u32, BindingResource<'_>)]| {
                    bind(ctx.gpu, PASSES[LENS_FIRST + at].entry, &stages[at].layout, entries)
                };
                let (uniform, motion) = (ctx.targets.uniform.as_entire_binding(), Texture(&ctx.targets.motion.view));
                let tiles = [
                    (0, uniform.clone()),
                    (1, inputs.binding()),
                    (5, motion.clone()),
                    (11, Texture(&blur.tiles.view)),
                ];
                let way = [
                    (0, uniform),
                    (1, inputs.binding()),
                    (2, Texture(picture)),
                    (3, Texture(&ctx.targets.depth.view)),
                    (5, motion),
                    (6, Texture(&blur.tiles.view)),
                    (9, Texture(&blur.whole.view)),
                ];
                place.insert([make(TILES, &tiles), make(WAY, &way)])
            }
        };
        let size = ctx.targets.resolution.output;
        let pass = ctx.encoder.compute("motion blur");
        // A tile has 16 pixels, and a group looks at every second one.
        stages[TILES].run(pass, &groups[0], size.map(|side| side.div_ceil(2)));
        stages[WAY].run(pass, &groups[1], size);
        lens.blurred = Some(ctx.frame);
    }
}

fn lens_inputs(ctx: &FrameContext<'_>) -> LensInputs {
    let (view, height) = (ctx.view, ctx.targets.resolution.output[1] as f32);
    let lens = &view.settings.lens;
    let (widest, focus) = ((height * WIDEST).min(WIDEST_PIXELS), lens.focus_distance);
    let (spread, focus, far) = match view.camera.projection {
        Projection3D::Perspective { fov } => {
            let (spread, focus) = blur_at_infinity(fov, lens.aperture, focus);
            (spread * height, focus, 0.0)
        }
        Projection3D::Orthographic { .. } => (0.0, focus, ORTHO_FAR),
    };
    LensInputs {
        spread,
        widest,
        focus,
        blades: if lens.blades < 5 { 0.0 } else { lens.blades.min(12) as f32 },
        shutter: lens.motion_blur.clamp(0.0, 1.0),
        longest: (height * LONGEST_WAY).min(LONGEST_PIXELS),
        // In tiles of eight pixels of the picture of half the size.
        reach: (widest * 0.5 / 8.0).ceil().clamp(1.0, 4.0) as u32,
        frame: ctx.frame,
        far,
        pad: [0.0, 1.0 / ctx.targets.resolution.output[0] as f32, 1.0 / height],
    }
}

/// The radius of the disc that a point infinitely far away becomes, as a share of the height of the picture, and the distance that
/// is in focus. By the thin lens: a disc on the film is f² / (N (S - f)) wide, times how far it is from the focus against its own
/// distance.
fn blur_at_infinity(fov: f32, aperture: f32, focus: f32) -> (f32, f32) {
    if aperture <= 0.0 {
        return (0.0, focus.max(0.01));
    }
    let length = focal_length_of(fov) * 0.001;
    // A lens can't focus on what is closer than this, and the formula ends there.
    let focus = focus.max(length * 2.0);
    (length * length / (aperture * (focus - length)) / FILM_HEIGHT * 0.5, focus)
}

#[cfg(test)]
mod numbers {
    use super::*;
    use crate::look::fov_of;

    /// By the tables for photographers the hyperfocal distance of 50 mm at f/2 is 41.7 m. In focus there, a point infinitely far
    /// away is a disc of 0.03 mm.
    #[test]
    fn a_lens_blurs_as_its_tables_say() {
        let disc = |millimetres: f32, aperture, focus| {
            blur_at_infinity(fov_of(millimetres), aperture, focus).0 * 2.0 * FILM_HEIGHT * 1000.0
        };
        assert!((disc(50.0, 2.0, 41.72) - 0.03).abs() < 1.0e-4, "{}", disc(50.0, 2.0, 41.72));
        // A stop more halves it nearly, and a wide lens blurs little.
        assert!((disc(50.0, 2.0, 10.0) / disc(50.0, 4.0, 10.0) - 2.0).abs() < 1.0e-4);
        assert!(disc(24.0, 2.0, 10.0) < disc(50.0, 2.0, 10.0) * 0.25);
        assert_eq!(blur_at_infinity(60.0, 0.0, 10.0), (0.0, 10.0));
        // Closer than a lens can go it stays a number.
        let (spread, focus) = blur_at_infinity(20.0, 1.4, 0.0);
        assert!(spread.is_finite() && spread > 0.0 && focus > 0.0);
    }
}
