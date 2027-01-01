use crate::{Color, GpuLayer, Image, Insets, Rect, Vertex2D};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Vec2};
use std::f32::consts::TAU;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// How a draw is composed with what is already in the target. The order of the variants
/// indexes the renderer's pipelines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum BlendMode {
    /// Straight alpha over what is there.
    #[default]
    Alpha,
    /// Straight alpha scales the color that is added.
    Additive,
    /// The source overwrites the target without blending.
    Replace,
    /// Tints and texels are already multiplied by their alpha, which analytic shapes then
    /// scale as a whole, so an edge fades instead of brightening.
    Premultiplied,
    /// Multiply destination RGB by the source, weighted by source alpha.
    Multiply,
    /// First pass of ClearType RGB subpixel text: erases destination RGB per channel by
    /// coverage while leaving destination alpha unchanged.
    SubpixelErase,
    /// Second pass of ClearType RGB subpixel text: adds premultiplied ink RGB weighted by
    /// per-channel subpixel coverage.
    SubpixelInk,
}

/// Position and axes in logical pixels, followed by local size, normalized texture
/// coordinates, colors and the analytic shape parameters. Keep in sync with canvas.wgsl.
///
/// Style is the corner radius, the outline thickness, the flags (1 gradient runs across,
/// 2 the edge is smoothed because the quad is turned) and the shadow blur.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Quad {
    origin: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
    size: [f32; 2],
    uv: [f32; 4],
    start: [f32; 4],
    end: [f32; 4],
    style: [f32; 4],
}

impl Quad {
    /// GPU layers always have white tint and full texture coordinates. Reuse
    /// those instance fields for the late projection, leaving the common
    /// vertex stride and all fragment inputs unchanged.
    pub(crate) fn project(mut self, transform: glam::Mat3) -> Self {
        self.start = transform.x_axis.extend(0.).to_array();
        self.end = transform.y_axis.extend(0.).to_array();
        self.uv = transform.z_axis.extend(0.).to_array();
        self.style = [0., 0., (1u32 << 19) as f32, 0.];
        self
    }
}

/// A colored/textured vertex for arbitrary triangle mesh drawing.
/// Keep in sync with the mesh vertex layout in canvas.wgsl.
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct MeshVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

/// How strongly a quad's material shows, per run of quads that share it. The factors scale the
/// maps of [`Image::pbr_surface`] and stand on their own where there is no map.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SurfaceFactors {
    /// 0 is a mirror, 1 is chalk and has no highlight at all.
    pub roughness: f32,
    /// 0 is a dielectric, 1 is bare metal, whose highlights take its colour.
    pub metallic: f32,
    /// How far the normals lean, 1 as they were drawn.
    pub normal: f32,
    /// How bright the emissive map is, up to [`SurfaceFactors::MOST_EMISSIVE`].
    pub emissive: f32,
}

impl Default for SurfaceFactors {
    /// The plain surface everything has that says nothing about itself.
    fn default() -> Self {
        Self {
            roughness: 1.0,
            metallic: 0.0,
            normal: 1.0,
            emissive: 1.0,
        }
    }
}

impl SurfaceFactors {
    /// The brightest an emissive map gets, four times the white of the display.
    pub const MOST_EMISSIVE: f32 = 4.0;

    fn clamped(self) -> Self {
        let clean = |value: f32, most: f32, plain: f32| {
            if value.is_finite() {
                value.clamp(0.0, most)
            } else {
                plain
            }
        };
        Self {
            roughness: clean(self.roughness, 1.0, 1.0),
            metallic: clean(self.metallic, 1.0, 0.0),
            normal: clean(self.normal, 8.0, 1.0),
            emissive: clean(self.emissive, Self::MOST_EMISSIVE, 1.0),
        }
    }

    fn is_shaded(self) -> bool {
        self.roughness < 1.0 || self.metallic > 0.0
    }
}

// What an auxiliary pass of a quad writes, on top of bit 4, see canvas.wgsl.
const AUXILIARY: u32 = 1 << 4;
const MAPPED: u32 = 1 << 5;
const MATERIAL_PASS: u32 = 1 << 15;
const PBR_PASS: u32 = 1 << 16;
const EMISSIVE_PASS: u32 = 1 << 17;
/// Above the bits of the emission, which any quad may carry.
const GLYPH_GRAY: u32 = 1 << 18;

#[derive(Clone, Debug)]
pub(crate) enum Draw {
    Quads(Range<u32>),
    Mesh(Range<u32>),
}

#[derive(Clone, Debug)]
pub(crate) struct Batch {
    pub fade: usize,
    pub image: Option<Image>,
    /// Drawn instead of the image, from the layers the renderer is given.
    pub layer: Option<GpuLayer>,
    pub clip: Option<Rect>,
    pub blend: BlendMode,
    pub draw: Draw,
    pub mask: (usize, bool),
    surface: Option<Image>,
    factors: SurfaceFactors,
    pub depth: u8,
    pub pop: bool,
}

#[derive(Clone, Copy, Default, Debug)]
struct State {
    fade_clip: bool,
    fade: usize,
    opacity: Option<f32>,
    clip: Option<Rect>,
    transform: Affine2,
    blend: BlendMode,
    mask: (usize, bool),
    depth: u8,
    /// Set only while `Canvas::gpu_layer` records its quad.
    layer: Option<GpuLayer>,
}

/// Inverse-transform row and distances in local UI units. Zero is the root
/// sentinel, positive indices point into the canvas's one-based fade table.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VerticalFade {
    pub parent: usize,
    pub row: [f32; 4],
    pub lengths: [f32; 4],
}

#[derive(Clone, Debug)]
struct QuadRun {
    range: Range<u32>,
    key: u64,
    first: u32,
}

/// A page of the glyph atlas, where on it a letter is, where it goes, and its colour.
pub(crate) type GlyphSprite = (Image, Rect, Rect, Color);

/// The pieces of a [`Canvas::text_row`] that wait to be drawn together.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct GlyphRow {
    /// Around all their letters, `None` as long as there are none.
    pub area: Option<Rect>,
}

/// A reusable ordered list of 2D drawing operations. Adjacent primitives with the
/// same clip, image and blend mode form one draw. Overlap order is never changed.
#[derive(Clone, Default, Debug)]
pub struct Canvas {
    pub(crate) fades: Vec<VerticalFade>,
    pub(crate) quads: Vec<Quad>,
    pub(crate) mesh_vertices: Vec<MeshVertex>,
    pub(crate) batches: Vec<Batch>,
    glass: Vec<(usize, crate::effects::GlassParams)>,
    state: State,
    quad_scope: Option<(u64, u32)>,
    quad_runs: Vec<QuadRun>,
    mask_count: usize,
    // Batch-local material identity keeps sprites using different maps independent.
    surface: Option<Image>,
    factors: SurfaceFactors,
    has_pbr: bool,
    has_glow: bool,
    emission: f32,
    has_emission: bool,
    caster: bool,
    has_caster: bool,
    has_shine: bool,
    geometry: Option<Box<Canvas>>,
    /// Points and triangulation work space, kept between shapes so they do not allocate.
    pub(crate) points: Vec<Vec2>,
    triangles: Vec<usize>,
    ring: Vec<usize>,
    /// The LCD glyphs of the text being drawn, kept between texts like the points. Empty in between, unless a
    /// [`Canvas::text_row`] is being drawn.
    pub(crate) glyph_run: Vec<GlyphSprite>,
    /// Set while a [`Canvas::text_row`] is drawn.
    pub(crate) glyph_row: Option<GlyphRow>,
    /// Display density multiplier used by `Canvas::text` and `Canvas::text_with` (`0.0` = `1.0`).
    pixel_scale: f32,
}

fn fade(color: &mut [f32; 4], blend: BlendMode, opacity: f32) {
    if blend == BlendMode::Premultiplied {
        for c in color {
            *c *= opacity;
        }
    } else {
        color[3] *= opacity;
    }
}

#[cfg(test)]
#[test]
fn a_canvas_draws_the_same_until_something_in_it_is_another() {
    let image = Image::solid(Color::WHITE);
    let paint = |left: f32, tint: Color| {
        let mut canvas = Canvas::new();
        canvas.fill_rect(Rect::new(left, 0., 10., 10.), Color::BLACK);
        canvas.clipped(Rect::new(0., 0., 50., 50.), |c| c.image(&image, Rect::new(1., 2., 3., 4.), tint));
        canvas.circle(Vec2::splat(20.), 5., Color::WHITE);
        canvas
    };
    let first = paint(1., Color::WHITE);
    assert!(first.draws_the_same(&paint(1., Color::WHITE)));
    assert!(!first.draws_the_same(&paint(1.25, Color::WHITE)));
    assert!(!first.draws_the_same(&paint(1., Color::WHITE.with_alpha(0.5))));
    let mut more = paint(1., Color::WHITE);
    more.fill_rect(Rect::new(0., 0., 1., 1.), Color::WHITE);
    assert!(!first.draws_the_same(&more));

    let before = first.images_revision();
    assert_eq!(before, paint(1., Color::WHITE).images_revision());
    image.update(0, 0, 1, 1, &[10, 20, 30, 255]).unwrap();
    assert_ne!(before, first.images_revision());

    let mut layer = Canvas::new();
    layer.gpu_layer(GpuLayer(1), Rect::new(0., 0., 9., 9.));
    assert!(!layer.draws_the_same(&layer.clone()), "nobody knows what is on it");
}
#[cfg(test)]
#[test]
fn held_canvas_keeps_the_same_live_image_after_source_clear() {
    let image = Image::solid(Color::WHITE);
    let weak = std::sync::Arc::downgrade(&image.0);
    let mut source = Canvas::new();
    source.image(&image, Rect::new(1., 2., 3., 4.), Color::WHITE);
    let held = source.clone();
    source.clear();
    image.update(0, 0, 1, 1, &[10, 20, 30, 255]).unwrap();
    drop(image);
    assert_eq!(
        held.batches[0].image.as_ref().unwrap().rgba(),
        [10, 20, 30, 255]
    );
    drop(held);
    assert!(weak.upgrade().is_none());
}
impl Canvas {
    /// Diagnostic snapshot in command order, including each distinct texture's
    /// contents once. Resource numbers follow first use, never pointer values.
    /// This reads CPU pixels and allocates, so keep it outside frame timings.
    pub fn render_snapshots<'a>(frames: impl IntoIterator<Item = &'a Self>) -> Vec<Vec<String>> {
        // An atlas can grow while canvases are inspected. Observe each shared
        // image once per comparison, then discard the cache before the next frame.
        let mut pixels = std::collections::HashMap::new();
        frames
            .into_iter()
            .map(|frame| frame.snapshot(&mut pixels))
            .collect()
    }

    fn snapshot(&self, pixels: &mut std::collections::HashMap<usize, u64>) -> Vec<String> {
        fn image(
            i: Option<&Image>,
            ids: &mut std::collections::HashMap<usize, usize>,
            records: &mut Vec<String>,
            pixels: &mut std::collections::HashMap<usize, u64>,
        ) -> Option<usize> {
            let i = i?;
            if let Some(id) = ids.get(&i.key()) {
                return Some(*id);
            }
            let id = ids.len();
            ids.insert(i.key(), id);
            let spec = image(i.specular_map(), ids, records, pixels);
            let maps = (
                image(i.orm_map(), ids, records, pixels),
                image(i.emissive_map(), ids, records, pixels),
            );
            let digest = pixels.entry(i.key()).or_insert_with(|| {
                let mut hash = DefaultHasher::new();
                i.rgba().hash(&mut hash);
                hash.finish()
            });
            records.push(format!(
                "image {id} {}x{} {:?} {} {spec:?} {maps:?} {:x}",
                i.width(),
                i.height(),
                i.filter(),
                i.has_surface(),
                digest
            ));
            Some(id)
        }
        let mut ids = std::collections::HashMap::new();
        let mut records = vec![format!(
            "masks {} emission {} caster {} shine {}",
            self.mask_count, self.has_emission, self.has_caster, self.has_shine
        )];
        for b in &self.batches {
            let texture = image(b.image.as_ref(), &mut ids, &mut records, pixels);
            let surface = image(b.surface.as_ref(), &mut ids, &mut records, pixels);
            records.push(format!(
                "batch {texture:?} {surface:?} {:?} {:?} {:?} {:?} {} {:?} {} {}",
                b.factors, b.clip, b.blend, b.draw, b.fade, b.mask, b.depth, b.pop
            ));
            if let Some(layer) = b.layer {
                records.push(format!("{layer:?}"));
            }
        }
        macro_rules! add {
            ($field:ident) => {
                records.extend(
                    self.$field
                        .iter()
                        .map(|item| format!("{} {item:?}", stringify!($field))),
                )
            };
        }
        add!(fades);
        add!(quads);
        add!(mesh_vertices);
        add!(quad_runs);
        add!(glass);
        if let Some(g) = &self.geometry {
            records.push("geometry".into());
            records.extend(g.snapshot(pixels));
        }
        records
    }

    pub fn new() -> Self {
        Self::default()
    }
    pub fn clear(&mut self) {
        self.glass.clear();
        self.fades.clear();
        self.quads.clear();
        self.quad_runs.clear();
        self.mesh_vertices.clear();
        self.batches.clear();
        self.state = State::default();
        self.mask_count = 0;
        self.geometry = None;
        self.surface = None;
        self.factors = SurfaceFactors::default();
        self.has_pbr = false;
        self.has_glow = false;
        self.emission = 0.;
        self.has_emission = false;
        self.caster = false;
        self.has_caster = false;
        self.has_shine = false;
    }
    /// Identify a logical run (for example document line and first column).
    /// Use the same seed and quad order across paints. Nested scopes are
    /// independent. Put decorations such as selection fills outside the run.
    /// Scope restoration covers unwinding. CPU run storage is sparse and
    /// retained on clear. Reserve it up front for allocation-free recording.
    pub fn with_quad_key(&mut self, key: u64, draw: impl FnOnce(&mut Self)) {
        struct Restore<'a>(&'a mut Canvas, Option<(u64, u32)>);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.quad_scope = self.1;
            }
        }
        let previous = self.quad_scope.replace((key, 0));
        let restore = Restore(self, previous);
        draw(restore.0);
    }

    /// Reserve additional contiguous keyed runs without affecting GPU buffers.
    pub fn reserve_quad_runs(&mut self, additional: usize) {
        self.quad_runs.reserve(additional);
    }

    fn record_run(&mut self, range: Range<u32>, key: u64, first: u32) {
        if let Some(last) = self.quad_runs.last_mut()
            && last.range.end == range.start
            && last.key == key
            && last.first + last.range.len() as u32 == first
        {
            last.range.end = range.end;
        } else {
            self.quad_runs.push(QuadRun { range, key, first });
        }
    }

    fn inherit_run(&mut self, range: Range<u32>) {
        if !range.is_empty()
            && let Some((key, first)) = self.quad_scope
        {
            self.quad_scope = Some((key, first + range.len() as u32));
            self.record_run(range, key, first);
        }
    }

    /// Recorded color quads in paint order, with full transformed logical bounds.
    /// Skips fully scissored quads and stencil writers. Does not simulate stencil,
    /// fragment coverage or occlusion. The process-local fingerprint includes
    /// live image identity, UV, size, material and optional scoped occurrence,
    /// excluding position, tint and batch. Identical unscoped glyphs can repeat.
    /// Changing atlas or omitting leading glyphs before submission can change
    /// keys. Seed each independently culled run with its document coordinates.
    pub fn quad_geometry(&self) -> impl Iterator<Item = (u64, Rect)> + '_ {
        self.batches.iter().flat_map(move |batch| {
            let range = match &batch.draw {
                Draw::Quads(r) if !batch.pop && !batch.mask.1 => r.start..r.end,
                _ => 0..0,
            };
            range.filter_map(move |i| {
                let q = &self.quads[i as usize];
                let origin = Vec2::from_array(q.origin);
                let x = Vec2::from_array(q.x);
                let y = Vec2::from_array(q.y);
                let bounds = Rect::from_corners(
                    origin + x.min(Vec2::ZERO) + y.min(Vec2::ZERO),
                    origin + x.max(Vec2::ZERO) + y.max(Vec2::ZERO),
                );
                if batch.clip.is_some_and(|clip| !clip.intersects(bounds)) {
                    return None;
                }
                let mut hash = DefaultHasher::new();
                let slot = self.quad_runs.partition_point(|r| r.range.end <= i);
                if let Some(run) = self.quad_runs.get(slot).filter(|r| r.range.contains(&i)) {
                    run.key.hash(&mut hash);
                    (run.first + (i - run.range.start)).hash(&mut hash);
                }
                batch.image.as_ref().map(Image::key).hash(&mut hash);
                batch.surface.as_ref().map(Image::key).hash(&mut hash);
                if let Some(layer) = batch.layer {
                    layer.hash(&mut hash);
                }
                let f = batch.factors;
                [f.roughness, f.metallic, f.normal, f.emissive]
                    .map(f32::to_bits)
                    .hash(&mut hash);
                batch.blend.hash(&mut hash);
                q.uv.map(f32::to_bits).hash(&mut hash);
                q.size.map(f32::to_bits).hash(&mut hash);
                q.style.map(f32::to_bits).hash(&mut hash);
                Some((hash.finish().max(1), bounds))
            })
        })
    }

    pub fn len(&self) -> usize {
        self.quads.len()
    }
    pub fn is_empty(&self) -> bool {
        self.quads.is_empty() && self.mesh_vertices.is_empty() && self.glass.is_empty()
    }
    /// Insert a pane immediately before subsequent UI content, in local coordinates.
    /// Stencil groups stay atomic. A pane in one starts behind the entire group.
    pub fn mark_glass(&mut self, mut pane: crate::effects::GlassParams) {
        let transform = self.state.transform;
        let bounds = |r: Rect| {
            let a = Rect::from_corners(
                transform.transform_point2(r.min()),
                transform.transform_point2(r.max()),
            );
            let b = Rect::from_corners(
                transform.transform_point2(Vec2::new(r.right(), r.y)),
                transform.transform_point2(Vec2::new(r.x, r.bottom())),
            );
            Rect::from_corners(a.min().min(b.min()), a.max().max(b.max()))
        };
        pane.rect = bounds(pane.rect);
        pane.clip = pane.clip.map(bounds);
        pane.pointer = pane.pointer.map(|p| transform.transform_point2(p));
        pane.radius *= self.scale_hint();
        self.record_glass(pane, true);
    }
    fn record_glass(&mut self, mut pane: crate::effects::GlassParams, apply_clip: bool) {
        if apply_clip && let Some(clip) = self.state.clip {
            pane.clip = match pane.clip {
                Some(c) => c.intersection(clip),
                None => Some(clip),
            };
            if pane.clip.is_none() {
                return;
            }
        }
        pane.opacity *= self.state.opacity.unwrap_or(1.);
        if pane.opacity <= 0.
            || pane.rect.is_empty()
            || pane
                .clip
                .is_some_and(|c| c.intersection(pane.rect).is_none())
        {
            return;
        }
        let mut at = self.batches.len();
        if self.state.depth > 0 {
            while at > 0 && self.batches[at - 1].mask.0 == self.state.mask.0 {
                at -= 1;
            }
        }
        self.glass.push((at, pane));
    }
    /// Pane order, indexed by the number of preceding batches.
    pub fn glass_markers(&self) -> &[(usize, crate::effects::GlassParams)] {
        &self.glass
    }
    pub fn glass_count(&self) -> usize {
        self.glass.len()
    }
    fn glass_boundary(&self) -> bool {
        self.glass
            .last()
            .is_some_and(|(index, _)| *index == self.batches.len())
    }
    /// Ordered UI fragments, each followed by its pane, with a final foreground fragment.
    /// Returns None without allocating on a canvas with no panes.
    pub fn glass_layers(&self) -> Option<Vec<(Self, Option<crate::effects::GlassParams>)>> {
        if self.glass.is_empty() {
            return None;
        }
        let mut parts = Vec::with_capacity(self.glass.len() + 1);
        let mut start = 0;
        for (end, pane) in self
            .glass
            .iter()
            .map(|&(i, p)| (i, Some(p)))
            .chain(std::iter::once((self.batches.len(), None)))
        {
            let mut part = Self {
                fades: self.fades.clone(),
                ..Self::default()
            };
            for original in &self.batches[start..end] {
                let mut batch = original.clone();
                match &mut batch.draw {
                    Draw::Quads(range) => {
                        let base = part.quads.len() as u32;
                        part.quads.extend_from_slice(
                            &self.quads[range.start as usize..range.end as usize],
                        );
                        *range = base..part.quads.len() as u32;
                    }
                    Draw::Mesh(range) => {
                        let base = part.mesh_vertices.len() as u32;
                        part.mesh_vertices.extend_from_slice(
                            &self.mesh_vertices[range.start as usize..range.end as usize],
                        );
                        *range = base..part.mesh_vertices.len() as u32;
                    }
                }
                part.mask_count = part.mask_count.max(batch.mask.0);
                part.batches.push(batch);
            }
            parts.push((part, pane));
            start = end;
        }
        Some(parts)
    }
    /// Whether `other` comes out pixel for pixel like this one, as long as no image of theirs was updated in between, which
    /// [`images_revision`](Self::images_revision) tells. Two that show a [`gpu_layer`](Self::gpu_layer) are never the same,
    /// nobody here knows what is on it. It compares the memory of both and allocates nothing.
    #[must_use]
    pub fn draws_the_same(&self, other: &Canvas) -> bool {
        let same_image = |a: &Option<Image>, b: &Option<Image>| a.as_ref().map(Image::key) == b.as_ref().map(Image::key);
        let same_batch = |(a, b): (&Batch, &Batch)| {
            let drawn = match (&a.draw, &b.draw) {
                (Draw::Quads(a), Draw::Quads(b)) | (Draw::Mesh(a), Draw::Mesh(b)) => a == b,
                _ => false,
            };
            drawn
                && a.layer.is_none()
                && b.layer.is_none()
                && (a.fade, a.clip, a.blend, a.mask, a.depth, a.pop) == (b.fade, b.clip, b.blend, b.mask, b.depth, b.pop)
                && a.factors == b.factors
                && same_image(&a.image, &b.image)
                && same_image(&a.surface, &b.surface)
        };
        self.quads.len() == other.quads.len()
            && self.batches.len() == other.batches.len()
            && self.mesh_vertices.len() == other.mesh_vertices.len()
            && self.fades.len() == other.fades.len()
            && self.mask_count == other.mask_count
            && self.glass == other.glass
            && self.batches.iter().zip(&other.batches).all(same_batch)
            && self
                .fades
                .iter()
                .zip(&other.fades)
                .all(|(a, b)| (a.parent, a.row, a.lengths) == (b.parent, b.row, b.lengths))
            && bytemuck::cast_slice::<_, u8>(&self.quads) == bytemuck::cast_slice::<_, u8>(&other.quads)
            && bytemuck::cast_slice::<_, u8>(&self.mesh_vertices) == bytemuck::cast_slice::<_, u8>(&other.mesh_vertices)
            && match (&self.geometry, &other.geometry) {
                (None, None) => true,
                (Some(a), Some(b)) => a.draws_the_same(b),
                _ => false,
            }
    }

    /// A number that is another once one of the images in here was updated in place.
    #[must_use]
    pub fn images_revision(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        let mut previous = None;
        for batch in &self.batches {
            for image in batch.image.iter().chain(&batch.surface) {
                // Neighbours mostly share one, such as the page with the letters.
                if previous.replace(image.key()) != Some(image.key()) {
                    image.revision().hash(&mut hash);
                }
            }
        }
        hash.finish()
    }

    pub fn batch_count(&self) -> usize {
        self.batches.len()
    }
    pub fn mesh_vertex_count(&self) -> usize {
        self.mesh_vertices.len()
    }
    pub fn clip(&self) -> Option<Rect> {
        self.state.clip
    }

    /// Whether what another canvas drew looks the same when it is appended here: nothing is moved or turned, nothing is a
    /// mask or casts a shadow, and it goes over what is there as usual.
    pub fn takes_copies(&self) -> bool {
        self.state.transform == Affine2::IDENTITY
            && !self.state.mask.1
            && self.state.blend == BlendMode::default()
            && !self.caster
    }

    /// Appends everything drawn into `other` after what this canvas holds, in order and
    /// as `other` drew it: its colours, clips, blend modes, images and transforms were
    /// applied when each shape was recorded, so the current transform, clip and blend
    /// of `self` do not change it. Nothing is drawn twice: `other` keeps what it has,
    /// and can be appended again, which is how a UI that did not change is shown without
    /// painting it again. Quad and mesh ranges are remapped, and neighbouring batches
    /// that draw alike are merged.
    ///
    /// See [`Self::takes_copies`] for whether that would look the same.
    pub fn append(&mut self, other: &Canvas) {
        if let Some(g) = &other.geometry {
            self.geometry.get_or_insert_with(Default::default).append(g);
        }
        self.has_emission |= other.has_emission;
        self.has_caster |= other.has_caster;
        self.has_shine |= other.has_shine;
        self.has_pbr |= other.has_pbr;
        self.has_glow |= other.has_glow;
        let quad_base = self.quads.len() as u32;
        let mesh_base = self.mesh_vertices.len() as u32;
        self.quads.extend_from_slice(&other.quads);
        if self.quad_scope.is_some() || !other.quad_runs.is_empty() {
            let mut cursor = quad_base;
            for run in &other.quad_runs {
                let shifted = quad_base + run.range.start..quad_base + run.range.end;
                self.inherit_run(cursor..shifted.start);
                cursor = shifted.end;
                self.record_run(shifted, run.key, run.first);
            }
            self.inherit_run(cursor..self.quads.len() as u32);
        }
        self.mesh_vertices.extend_from_slice(&other.mesh_vertices);
        assert!(
            !self.state.mask.1 || other.mask_count == 0,
            "mask geometry cannot contain a stencil group"
        );
        let fade_base = self.fades.len();
        let outer = self.state.fade;
        let remap = |id| if id == 0 { outer } else { fade_base + id };
        self.fades.extend(other.fades.iter().map(|f| VerticalFade {
            parent: remap(f.parent),
            ..*f
        }));
        let mask_base = self.mask_count;
        self.mask_count += other.mask_count;
        let mut nested = Vec::new();
        let mut previous = 0;
        let mut panes = other.glass.iter().peekable();
        for (index, batch) in other.batches.iter().enumerate() {
            while let Some(&&(_, pane)) = panes.peek().filter(|(at, _)| *at == index) {
                self.record_glass(pane, false);
                panes.next();
            }
            if self.state.depth > 0 && previous != batch.mask.0 {
                self.batches.append(&mut nested);
                previous = batch.mask.0;
            }
            let mask = if batch.mask.0 == 0 {
                self.state.mask
            } else if self.state.depth > 0 {
                (self.state.mask.0, batch.mask.1)
            } else {
                (mask_base + batch.mask.0, batch.mask.1)
            };
            let depth = self
                .state
                .depth
                .checked_add(batch.depth)
                .expect("stencil depth exceeds 255");
            let draw = match &batch.draw {
                Draw::Quads(r) => Draw::Quads(quad_base + r.start..quad_base + r.end),
                Draw::Mesh(r) => Draw::Mesh(mesh_base + r.start..mesh_base + r.end),
            };
            if let Some(alpha) = self.state.opacity
                && alpha < 1.
                && !mask.1
                && batch.layer.is_none()
            {
                match &draw {
                    Draw::Quads(r) => {
                        for q in &mut self.quads[r.start as usize..r.end as usize] {
                            fade(&mut q.start, batch.blend, alpha);
                            fade(&mut q.end, batch.blend, alpha);
                        }
                    }
                    Draw::Mesh(r) => {
                        for v in &mut self.mesh_vertices[r.start as usize..r.end as usize] {
                            fade(&mut v.color, batch.blend, alpha);
                        }
                    }
                }
            }
            let restore = self.state.depth > 0 && batch.depth == 1 && batch.mask.1;
            let fade = if mask.1 || batch.layer.is_some() {
                0
            } else {
                remap(batch.fade)
            };
            let clip = if self.state.fade_clip {
                match (self.state.clip, batch.clip) {
                    (Some(a), Some(b)) => Some(a.intersection(b).unwrap_or_default()),
                    (a, b) => a.or(b),
                }
            } else {
                batch.clip
            };
            let can_merge = !self.glass_boundary()
                && !restore
                && self.batches.last().is_some_and(|last| {
                    last.clip == clip
                        && last.fade == fade
                        && last.mask == mask
                        && last.depth == depth
                        && last.pop == batch.pop
                        && last.surface.as_ref().map(Image::key)
                            == batch.surface.as_ref().map(Image::key)
                        && last.factors == batch.factors
                        && last.blend == batch.blend
                        && last.layer == batch.layer
                        && last.image.as_ref().map(Image::key)
                            == batch.image.as_ref().map(Image::key)
                        && match (&last.draw, &draw) {
                            (Draw::Quads(l), Draw::Quads(n)) => l.end == n.start,
                            (Draw::Mesh(l), Draw::Mesh(n)) => l.end == n.start,
                            _ => false,
                        }
                });
            if can_merge {
                let last = self.batches.last_mut().unwrap();
                match (&mut last.draw, draw) {
                    (Draw::Quads(l), Draw::Quads(n)) => l.end = n.end,
                    (Draw::Mesh(l), Draw::Mesh(n)) => l.end = n.end,
                    _ => {}
                }
            } else {
                self.batches.push(Batch {
                    image: batch.image.clone(),
                    layer: batch.layer,
                    surface: batch.surface.clone(),
                    factors: batch.factors,
                    depth,
                    pop: batch.pop,
                    clip,
                    fade,
                    blend: batch.blend,
                    mask,
                    draw,
                });
                if restore {
                    let mut pop = self.batches.last().unwrap().clone();
                    pop.pop = true;
                    nested.push(pop);
                }
            }
        }
        self.batches.append(&mut nested);
        for &(_, pane) in panes {
            self.record_glass(pane, false);
        }
    }
    /// Attach packed tangent XY, ambient openness and albedo alpha to textured quads.
    /// Emission is independent of whether a normal map exists.
    pub fn surface(&mut self, map: Option<&Image>, emission: f32, paint: impl FnOnce(&mut Self)) {
        self.sprite_surface(map, emission, false, paint);
    }

    /// Record sprite receiver coverage separately from emissive tint. Like
    /// SpriteItem.ShadowFlag, caster metadata travels on each quad, not the run.
    pub fn sprite_surface(
        &mut self,
        map: Option<&Image>,
        emission: f32,
        caster: bool,
        paint: impl FnOnce(&mut Self),
    ) {
        let old_caster = std::mem::replace(&mut self.caster, caster);
        let old = std::mem::replace(&mut self.surface, map.cloned());
        let prev = std::mem::replace(&mut self.emission, emission.clamp(0., 1.));
        paint(self);
        self.surface = old;
        self.emission = prev;
        self.caster = old_caster;
    }

    /// Add a world-space openness texture to the deferred material pass only.
    pub fn geometry_occlusion(&mut self, image: &Image, destination: Rect) {
        let g = self.geometry.get_or_insert_with(Default::default);
        g.state = self.state;
        g.state.blend = BlendMode::Multiply;
        g.image(image, destination, Color::WHITE);
    }

    /// As [`sprite_surface`](Self::sprite_surface), with a physically based material: `map` is
    /// what [`Image::pbr_surface`] made, or none, and `factors` scale it.
    pub fn pbr_surface(
        &mut self,
        map: Option<&Image>,
        factors: SurfaceFactors,
        emission: f32,
        caster: bool,
        paint: impl FnOnce(&mut Self),
    ) {
        let old = std::mem::replace(&mut self.factors, factors.clamped());
        self.sprite_surface(map, emission, caster, paint);
        self.factors = old;
    }

    // Auxiliary passes need the painter stream, not the geometry target, pane
    // history or triangulation scratch buffers from the source canvas. The
    // vectors of `pass` keep their memory, so a held one costs no allocation.
    fn copy_painter_stream(&self, pass: &mut Self) {
        pass.clear();
        pass.fades.clone_from(&self.fades);
        pass.quads.clone_from(&self.quads);
        pass.mesh_vertices.clone_from(&self.mesh_vertices);
        pass.batches.clone_from(&self.batches);
        pass.mask_count = self.mask_count;
    }

    /// Replays the painter order into `pass` for one auxiliary target. `quads` says what a run
    /// draws instead of its picture (the map, and the colour its quads are given) and may keep
    /// the colour of each quad, `mesh` is the marker meshes are told by. Stencil writes keep
    /// their original texture and alpha.
    fn auxiliary_pass(
        &self,
        pass: &mut Self,
        output: u32,
        mesh: f32,
        quads: impl Fn(&Batch) -> (Option<Image>, bool, Option<[f32; 3]>),
    ) {
        self.copy_painter_stream(pass);
        for batch in &mut pass.batches {
            if batch.mask.1 {
                continue;
            }
            if batch.blend != BlendMode::Replace {
                batch.blend = BlendMode::Alpha;
            }
            // A layer has no material: it covers the ones below as a plain surface.
            batch.layer = None;
            match &batch.draw {
                Draw::Quads(r) => {
                    let (map, mapped, color) = quads(batch);
                    if map.is_some() {
                        batch.image = map;
                    }
                    for q in &mut pass.quads[r.start as usize..r.end as usize] {
                        q.style[2] = (q.style[2] as u32
                            | AUXILIARY
                            | output
                            | if mapped { MAPPED } else { 0 }) as f32;
                        if let Some(color) = color {
                            q.start[..3].copy_from_slice(&color);
                            q.end[..3].copy_from_slice(&color);
                        }
                    }
                }
                Draw::Mesh(r) => {
                    for v in &mut pass.mesh_vertices[r.start as usize..r.end as usize] {
                        v.color[0] = mesh;
                    }
                }
            }
        }
    }

    /// Replay the same painter order and stencil groups into a linear RGBA8 target.
    /// Unlit material defaults to a flat normal, fully open, zero self-light.
    pub fn surface_canvas(&self) -> Option<Self> {
        let mut pass = Self::default();
        self.surface_pass(true, &mut pass).then_some(pass)
    }

    /// As [`surface_canvas`](Self::surface_canvas) into a canvas that is kept between frames.
    /// `false` when the frame has no surface and the pass can be left out. Without `normals`
    /// every surface is flat and only the self-light of the sprites is recorded.
    pub fn surface_pass(&self, normals: bool, pass: &mut Self) -> bool {
        let mapped = |b: &Batch| normals && b.surface.as_ref().is_some_and(Image::has_surface);
        if !self.has_emission && !self.batches.iter().any(mapped) {
            return false;
        }
        self.auxiliary_pass(pass, 0, -2., |batch| {
            let mapped = mapped(batch);
            let map = if mapped { batch.surface.clone() } else { None };
            (map, mapped, Some([batch.factors.normal, 0., 0.]))
        });
        // The self-light is a quad's own, the blue of its colour carries it.
        for batch in &pass.batches {
            if let (false, Draw::Quads(r)) = (batch.mask.1, &batch.draw) {
                for q in &mut pass.quads[r.start as usize..r.end as usize] {
                    q.start[2] = (((q.style[2] as u32) >> 6) & 255) as f32 / 255.;
                    q.end[2] = q.start[2];
                }
            }
        }
        true
    }

    /// Replay the visible material in painter order. Flat shapes and meshes
    /// overwrite earlier receivers where they cover them. Stencil writes keep
    /// their original texture and alpha. Skip the pass for ordinary scenes.
    pub fn material_canvas_for(&self, receiver_ao: bool, highlights: bool) -> Option<Self> {
        let mut pass = Self::default();
        self.material_pass(receiver_ao, highlights, &mut pass)
            .then_some(pass)
    }

    /// As [`material_canvas_for`](Self::material_canvas_for) into a canvas that is kept between
    /// frames. `false` when nothing would be recorded.
    pub fn material_pass(&self, receivers: bool, highlights: bool, pass: &mut Self) -> bool {
        if !(highlights && self.has_shine || receivers && self.has_caster) {
            return false;
        }
        self.auxiliary_pass(pass, MATERIAL_PASS, -3., |batch| {
            let shine = batch.surface.as_ref().and_then(Image::specular_map);
            (shine.cloned(), shine.is_some(), None)
        });
        true
    }

    /// Records the physically based material of the frame: roughness, metalness and openness in
    /// red, green and blue, to be drawn over a target cleared to [`Canvas::PBR_CLEAR`]. `false`
    /// when every surface is plain.
    pub fn pbr_pass(&self, pass: &mut Self) -> bool {
        if !self.has_pbr {
            return false;
        }
        self.auxiliary_pass(pass, PBR_PASS, -4., |batch| {
            let orm = batch.surface.as_ref().and_then(Image::orm_map);
            let f = batch.factors;
            (orm.cloned(), orm.is_some(), Some([f.roughness, f.metallic, 0.]))
        });
        true
    }

    /// Records the light the emissive maps of the frame give off, over a target cleared to
    /// black. It is stored as `sqrt(light / 4)` so that eight bits hold it. `false` when there
    /// is none.
    pub fn emissive_pass(&self, pass: &mut Self) -> bool {
        if !self.has_glow {
            return false;
        }
        self.auxiliary_pass(pass, EMISSIVE_PASS, -5., |batch| {
            let glow = batch.surface.as_ref().and_then(Image::emissive_map);
            (glow.cloned(), glow.is_some(), Some([batch.factors.emissive, 0., 0.]))
        });
        true
    }

    /// What a target of [`pbr_pass`](Self::pbr_pass) is cleared to: chalk, no metal, open.
    pub const PBR_CLEAR: Color = Color::rgba(1., 0., 1., 1.);

    /// Geometry is independent of sprite emission so it cannot dim unlit pixels.
    pub fn geometry_canvas(&self) -> Option<&Self> {
        self.geometry.as_deref()
    }

    /// Record a stencil group. Nontransparent mask fragments form the union
    /// through which the second callback draws. Nested paint scopes intersect.
    pub fn masked(&mut self, mask: impl FnOnce(&mut Self), paint: impl FnOnce(&mut Self)) {
        assert!(
            !self.state.mask.1,
            "mask geometry cannot contain a stencil group"
        );
        let old = self.state;
        if old.depth == 0 {
            self.mask_count += 1;
        }
        let depth = old.depth.checked_add(1).expect("stencil depth exceeds 255");
        let group = if old.depth == 0 {
            self.mask_count
        } else {
            old.mask.0
        };
        self.state.depth = depth;
        self.state.mask = (group, true);
        let start = self.batches.len();
        mask(self);
        let end = self.batches.len();
        self.state = old;
        self.state.depth = depth;
        self.state.mask = (group, false);
        paint(self);
        self.state = old;
        if old.depth > 0 {
            // Reuse the original vertex ranges and restore only pixels written at this depth.
            for i in start..end {
                let mut pop = self.batches[i].clone();
                pop.pop = true;
                self.batches.push(pop);
            }
        }
    }

    fn paint_fade(&self) -> usize {
        if self.state.mask.1 {
            0
        } else {
            self.state.fade
        }
    }

    /// Clip to bounds and multiply paint coverage by linear ramps at the local
    /// top and bottom. Nonpositive lengths disable that edge. Nested scopes
    /// multiply coverage, including for retained paint, without fading stencil writes.
    pub fn with_vertical_fade(
        &mut self,
        bounds: Rect,
        top: f32,
        bottom: f32,
        paint: impl FnOnce(&mut Self),
    ) {
        let length = |v: f32| if v.is_finite() { v.max(0.) } else { 0. };
        let (top, bottom) = (length(top), length(bottom));
        let transform = self.state.transform;
        if transform.matrix2.determinant() == 0. {
            return;
        }
        let inv = transform.inverse();
        if !inv.is_finite() {
            return;
        }
        struct Restore<'a>(&'a mut Canvas, State);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.state = self.1;
            }
        }
        let old = self.state;
        let guard = Restore(self, old);
        guard.0.clipped(bounds, |c| {
            c.state.fade_clip = true;
            if top > 0. || bottom > 0. {
                c.fades.push(VerticalFade {
                    parent: c.state.fade,
                    row: [
                        inv.matrix2.x_axis.y,
                        inv.matrix2.y_axis.y,
                        inv.translation.y - bounds.y,
                        bounds.height,
                    ],
                    lengths: [top, bottom, 0., 0.],
                });
                c.state.fade = c.fades.len();
            }
            paint(c);
        });
    }

    /// Scale paint coverage, including retained lists. Mask geometry keeps its own alpha.
    /// Premultiplied paint scales all four components. A scope never mutates its source lists.
    pub fn with_opacity(&mut self, opacity: f32, draw: impl FnOnce(&mut Self)) {
        struct Restore<'a>(&'a mut Canvas, State);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                self.0.state = self.1;
            }
        }
        let old = self.state;
        let factor = if opacity.is_finite() {
            opacity.clamp(0., 1.)
        } else {
            0.
        };
        self.state.opacity = Some(old.opacity.unwrap_or(1.) * factor);
        let guard = Restore(self, old);
        draw(guard.0);
    }

    /// Apply a transform in the current coordinate system, restoring it after the callback.
    pub fn transformed(&mut self, matrix: Affine2, draw: impl FnOnce(&mut Self)) {
        let old = self.state;
        self.state.transform *= matrix;
        draw(self);
        self.state = old;
    }
    pub fn blended(&mut self, mode: BlendMode, draw: impl FnOnce(&mut Self)) {
        let old = self.state;
        self.state.blend = mode;
        draw(self);
        self.state = old;
    }
    /// Scissors stay axis aligned. A transformed rectangle clips to its screen bounds.
    /// A clip that leaves nothing, or that no finite transform can place, draws nothing.
    pub fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        if rect.is_empty() {
            return;
        }
        let old = self.state;
        let m = old.transform;
        let bounds = if m == Affine2::IDENTITY {
            rect
        } else {
            let a = Rect::from_corners(
                m.transform_point2(rect.min()),
                m.transform_point2(rect.max()),
            );
            let b = Rect::from_corners(
                m.transform_point2(Vec2::new(rect.right(), rect.y)),
                m.transform_point2(Vec2::new(rect.x, rect.bottom())),
            );
            Rect::from_corners(a.min().min(b.min()), a.max().max(b.max()))
        };
        if !(bounds.min().is_finite() && bounds.max().is_finite()) {
            return;
        }
        let clip = match old.clip {
            Some(c) => c.intersection(bounds),
            None => Some(bounds),
        };
        if let Some(c) = clip.filter(|c| !c.is_empty()) {
            self.state.clip = Some(c);
            draw(self);
            self.state = old;
        }
    }
    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.rounded_rect(rect, 0., color)
    }
    pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        let rect = self.snap_ui_rect(rect);
        self.push(rect, None, [0.; 4], color, color, [radius, 0., 0., 0.]);
    }
    /// Draws a filled rectangle with independent `[top_left, top_right, bottom_right, bottom_left]` corner radii.
    /// When all four radii match, uses the single analytic rounded-rect quad fast path.
    pub fn rounded_rect_corners(&mut self, rect: Rect, radii: [f32; 4], color: Color) {
        if rect.is_empty() || color.a <= 0.0 {
            return;
        }
        let r = clamp_corner_radii(rect, radii);
        if (r[0] - r[1]).abs() <= 1e-3
            && (r[1] - r[2]).abs() <= 1e-3
            && (r[2] - r[3]).abs() <= 1e-3
        {
            self.rounded_rect(rect, r[0], color);
            return;
        }
        let pts = rounded_corner_points(rect, r, |rad| self.circle_segments(rad).max(8));
        self.fill_convex_polygon(&pts, color);
    }
    /// Draws an outline rectangle with independent `[top_left, top_right, bottom_right, bottom_left]` corner radii.
    /// When all four radii match, uses the single analytic stroke-rect quad fast path.
    pub fn stroke_rect_corners(&mut self, rect: Rect, radii: [f32; 4], width: f32, color: Color) {
        if rect.is_empty() || width <= 0.0 || color.a <= 0.0 {
            return;
        }
        let r = clamp_corner_radii(rect, radii);
        if (r[0] - r[1]).abs() <= 1e-3
            && (r[1] - r[2]).abs() <= 1e-3
            && (r[2] - r[3]).abs() <= 1e-3
        {
            self.stroke_rect(rect, r[0], width, color);
            return;
        }
        let half = width * 0.5;
        let inset_rect = Rect::new(
            rect.x + half,
            rect.y + half,
            (rect.width - width).max(0.0),
            (rect.height - width).max(0.0),
        );
        let ir = clamp_corner_radii(inset_rect, r.map(|v| (v - half).max(0.0)));
        let pts = rounded_corner_points(inset_rect, ir, |rad| self.circle_segments(rad).max(8));
        self.stroke_polyline(&pts, width, color, true);
    }
    pub fn stroke_rect(&mut self, rect: Rect, radius: f32, thickness: f32, color: Color) {
        if thickness > 0. {
            let (rect, thickness) = self.snap_ui_stroke(rect, thickness);
            self.push(
                rect,
                None,
                [0.; 4],
                color,
                color,
                [radius, thickness, 0., 0.],
            );
        }
    }
    pub fn gradient(
        &mut self,
        rect: Rect,
        radius: f32,
        start: Color,
        end: Color,
        horizontal: bool,
    ) {
        self.push(
            rect,
            None,
            [0.; 4],
            start,
            end,
            [radius, 0., horizontal as u8 as f32, 0.],
        );
    }
    pub fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, color: Color) {
        if blur > 0. {
            self.push(
                rect.expand(blur),
                None,
                [0.; 4],
                color,
                color,
                [radius + blur, 0., 0., blur],
            );
        }
    }
    pub fn circle(&mut self, center: Vec2, radius: f32, color: Color) {
        self.rounded_rect(
            Rect::from_min_size(center - Vec2::splat(radius), Vec2::splat(radius * 2.)),
            radius,
            color,
        );
    }
    pub fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        let delta = to - from;
        if delta.length_squared() <= f32::EPSILON || width <= 0. {
            return;
        }
        self.transformed(
            Affine2::from_angle_translation(delta.to_angle(), from),
            |c| c.fill_rect(Rect::new(0., -0.5 * width, delta.length(), width), color),
        );
    }
    pub fn polyline(&mut self, points: &[Vec2], width: f32, color: Color) {
        self.stroke_polyline(points, width, color, false);
    }
    /// Strokes a polyline. When `closed` is true, the last point connects to the first.
    /// Round joins/caps are added to avoid gaps between segments.
    pub fn stroke_polyline(&mut self, points: &[Vec2], width: f32, color: Color, closed: bool) {
        if points.len() < 2 || width <= 0.0 {
            return;
        }
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, color);
        }
        if closed && points.len() > 2 {
            if let (Some(&last), Some(&first)) = (points.last(), points.first()) {
                self.line(last, first, width, color);
            }
        }
        let radius = width * 0.5;
        for (i, &p) in points.iter().enumerate() {
            let is_end = !closed && (i == 0 || i + 1 == points.len());
            let is_join = closed || (i > 0 && i + 1 < points.len());
            if is_join || is_end {
                self.circle(p, radius, color);
            }
        }
    }
    pub fn image(&mut self, image: &Image, rect: Rect, tint: Color) {
        self.push(rect, Some(image), [0., 0., 1., 1.], tint, tint, [0.; 4])
    }
    /// Source coordinates are texels. A negative source size mirrors the sprite.
    /// Draws a texture that is rendered on the GPU, such as a 3D view, stretched over `rect`. The
    /// canvas records only its name: the texture is looked up when
    /// [`Renderer2D::draw_with_layers`](crate::Renderer2D::draw_with_layers) draws, and a layer that is
    /// missing there draws nothing.
    ///
    /// It takes its place in the order of the canvas, and its texels replace what is there. Transforms,
    /// clips and masks apply. Blend modes, opacity, vertical fades and materials do not.
    pub fn gpu_layer(&mut self, layer: GpuLayer, rect: Rect) {
        let state = self.state;
        let surface = self.surface.take();
        let factors = std::mem::take(&mut self.factors);
        let emission = std::mem::take(&mut self.emission);
        let caster = std::mem::take(&mut self.caster);
        self.state.layer = Some(layer);
        self.state.blend = BlendMode::Replace;
        self.state.opacity = None;
        self.state.fade = 0;
        let before = self.quads.len();
        self.push(rect, None, [0., 0., 1., 1.], Color::WHITE, Color::WHITE, [0.; 4]);
        // A smoothed edge would store its coverage as alpha, as nothing is blended.
        if let Some(quad) = self.quads.get_mut(before) {
            quad.style = [0.; 4];
        }
        self.state = state;
        self.surface = surface;
        self.factors = factors;
        self.emission = emission;
        self.caster = caster;
    }
    pub fn sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color) {
        let a = source.min() / image.size();
        let b = source.max() / image.size();
        self.push(rect, Some(image), [a.x, a.y, b.x, b.y], tint, tint, [0.; 4]);
    }
    /// Draws `uv_min..uv_max` (normalized texture coordinates) of `image` into `rect`: `uv_min` lands
    /// on the rect's top left and `uv_max` on its bottom right, so swapped components mirror it.
    pub fn sprite_uv(
        &mut self,
        image: &Image,
        uv_min: Vec2,
        uv_max: Vec2,
        rect: Rect,
        tint: Color,
    ) {
        if !(uv_min.is_finite() && uv_max.is_finite()) {
            return;
        }
        self.push(
            rect,
            Some(image),
            [uv_min.x, uv_min.y, uv_max.x, uv_max.y],
            tint,
            tint,
            [0.; 4],
        );
    }
    /// Draws a grayscale coverage glyph quad with DirectWrite contrast and luminance-adaptive
    /// sRGB gamma compensation (`GLYPH_GRAY` in `canvas.wgsl`).
    pub(crate) fn glyph_sprite(&mut self, image: &Image, source: Rect, rect: Rect, tint: Color) {
        let a = source.min() / image.size();
        let b = source.max() / image.size();
        self.push(
            rect,
            Some(image),
            [a.x, a.y, b.x, b.y],
            tint,
            tint,
            [0.0, 0.0, GLYPH_GRAY as f32, 0.0],
        );
    }
    /// Draws a batch of ClearType RGB subpixel glyphs as exactly 2 passes:
    /// `SubpixelErase` for all glyphs followed by `SubpixelInk` for all glyphs.
    pub(crate) fn subpixel_glyph_batch(&mut self, glyphs: &[GlyphSprite]) {
        if glyphs.is_empty() {
            return;
        }
        let prev = self.state.blend;
        self.state.blend = BlendMode::SubpixelErase;
        for (image, source, rect, tint) in glyphs {
            let a = source.min() / image.size();
            let b = source.max() / image.size();
            self.push(*rect, Some(image), [a.x, a.y, b.x, b.y], *tint, *tint, [0.0; 4]);
        }
        self.state.blend = BlendMode::SubpixelInk;
        for (image, source, rect, tint) in glyphs {
            let a = source.min() / image.size();
            let b = source.max() / image.size();
            self.push(*rect, Some(image), [a.x, a.y, b.x, b.y], *tint, *tint, [0.0; 4]);
        }
        self.state.blend = prev;
    }

    /// Draws the pieces of a row of text, one for each colour, which `draw` gives to [`Canvas::draw_text`]. Text with
    /// subpixels takes two passes, and pieces drawn alone take two draws each, some thirty for a line of code. Together
    /// they take two. The result is the same to the pixel, because a piece with a letter that reaches into one before it
    /// is drawn after that one is finished.
    ///
    /// `draw` may draw nothing but text and leaves the clip, the transform and the opacity as they are.
    pub fn text_row(&mut self, draw: impl FnOnce(&mut Self)) {
        if self.glyph_row.is_some() {
            return draw(self);
        }
        self.glyph_row = Some(GlyphRow::default());
        draw(self);
        self.glyph_row = None;
        let mut waiting = std::mem::take(&mut self.glyph_run);
        self.subpixel_glyph_batch(&waiting);
        waiting.clear();
        self.glyph_run = waiting;
    }

    /// Draws the first `count` letters that wait in a row, before something that has to go over them.
    pub(crate) fn finish_glyphs(&mut self, waiting: &mut Vec<GlyphSprite>, count: &mut usize) {
        self.subpixel_glyph_batch(&waiting[..*count]);
        waiting.drain(..*count);
        *count = 0;
        if let Some(row) = &mut self.glyph_row {
            row.area = None;
        }
    }

    /// Sets the display pixel scale (e.g. `1.0`, `1.25`, `2.0`) used by [`Canvas::text`] and
    /// [`Canvas::text_with`] when rasterizing glyphs.
    pub fn set_pixel_scale(&mut self, scale: f32) {
        self.pixel_scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
    }
    /// Display pixel scale used by [`Canvas::text`] and [`Canvas::text_with`].
    pub fn pixel_scale(&self) -> f32 {
        if self.pixel_scale.is_finite() && self.pixel_scale > 0.0 {
            self.pixel_scale
        } else {
            1.0
        }
    }
    /// The device pixels to a unit of text drawn now: the display's pixel scale with the scale of
    /// the current transform, never under one. It is the `density` [`Canvas::draw_text`] wants.
    pub fn text_density(&self) -> f32 {
        (self.pixel_scale() * self.scale_hint()).max(1.0)
    }
    /// How far the current transform moves what is drawn.
    pub(crate) fn translation(&self) -> Vec2 {
        self.state.transform.translation
    }
    /// Draws a signed distance field (`msdf = false`) or multi-channel SDF (`msdf = true`) glyph
    /// quad from `source` texels in `image` into `rect`, using screen-space derivatives in `canvas.wgsl`.
    pub fn sdf_sprite(
        &mut self,
        image: &Image,
        source: Rect,
        rect: Rect,
        tint: Color,
        spread: f32,
        msdf: bool,
    ) {
        self.sdf_sprite_with_bias(image, source, rect, tint, spread, msdf, 0.0);
    }
    /// Draws an SDF/MSDF glyph quad with an additive contour `threshold_bias` in `[0.0..0.48]`
    /// (positive bias expands strokes outward for GPU outlines/bolding).
    #[allow(clippy::too_many_arguments)]
    pub fn sdf_sprite_with_bias(
        &mut self,
        image: &Image,
        source: Rect,
        rect: Rect,
        tint: Color,
        spread: f32,
        msdf: bool,
        threshold_bias: f32,
    ) {
        let a = source.min() / image.size();
        let b = source.max() / image.size();
        let flag = if msdf { 8.0 } else { 4.0 };
        let px_range = (spread.max(0.5) * 2.0).max(1.0);
        let bias = if threshold_bias.is_finite() {
            threshold_bias.clamp(-0.48, 0.48)
        } else {
            0.0
        };
        self.push(
            rect,
            Some(image),
            [a.x, a.y, b.x, b.y],
            tint,
            tint,
            [0.0, bias, flag, px_range],
        );
    }
    pub fn nine_slice(
        &mut self,
        image: &Image,
        source: Rect,
        rect: Rect,
        border: Insets,
        tint: Color,
    ) {
        fn cuts(a: f32, len: f32, start: f32, end: f32) -> [f32; 4] {
            let l = start.max(0.);
            let r = end.max(0.);
            let scale = (len / (l + r).max(f32::EPSILON)).min(1.);
            [a, a + l * scale, a + len - r * scale, a + len]
        }
        let grid = |r: Rect| {
            (
                cuts(r.x, r.width, border.left, border.right),
                cuts(r.y, r.height, border.top, border.bottom),
            )
        };
        let (u, v) = grid(source);
        let (x, y) = grid(rect);
        if rect.is_empty() || source.is_empty() {
            return;
        }
        for j in 0..3 {
            for i in 0..3 {
                let src = Rect::new(u[i], v[j], u[i + 1] - u[i], v[j + 1] - v[j]);
                if !src.is_empty() {
                    self.sprite(
                        image,
                        src,
                        Rect::new(x[i], y[j], x[i + 1] - x[i], y[j + 1] - y[j]),
                        tint,
                    );
                }
            }
        }
    }

    /// Fills a triangle with a solid color.
    pub fn fill_triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, color: Color) {
        self.fill_triangle_gradient(a, color, b, color, c, color);
    }

    /// Fills a triangle with per-vertex colors (linear in screen space after transform).
    pub fn fill_triangle_gradient(
        &mut self,
        a: Vec2,
        ca: Color,
        b: Vec2,
        cb: Color,
        c: Vec2,
        cc: Color,
    ) {
        let Some((a, b, c)) = self.transform_points(a, b, c) else {
            return;
        };
        if !self.points_visible([a, b, c]) {
            return;
        }
        self.push_mesh(None, |v| {
            for (p, color) in [(a, ca), (b, cb), (c, cc)] {
                v.push(MeshVertex {
                    position: p.to_array(),
                    uv: [0.0, 0.0],
                    color: color.to_array(),
                });
            }
        });
    }

    /// Fills indexed triangles sampling `image` at each vertex's normalized `uv`, the sampled texel
    /// multiplied by the vertex color and then by `tint` (per channel; pass `Color::WHITE` for none).
    ///
    /// Positions go through the current transform, and the clip, blend mode and `image` filter apply
    /// like any other primitive, so a premultiplied texture under [`BlendMode::Premultiplied`] needs
    /// premultiplied vertex colors and tint. Triangles go out in index order and join the batch before
    /// them when its image, clip and blend mode are the same. A triangle with an index out of range,
    /// a non-finite position or uv, no area, or none of it inside the clip is skipped. Distance field
    /// atlases are drawn by [`Self::sdf_sprite`], not here.
    pub fn fill_textured_triangles(
        &mut self,
        image: &Image,
        vertices: &[Vertex2D],
        indices: &[u32],
        tint: Color,
    ) {
        self.emit_triangles(Some(image), vertices, indices, tint);
    }

    /// Fills indexed triangles with the per-vertex colors of `vertices` multiplied by `tint`; their
    /// uvs are ignored. Skips triangles the way [`Self::fill_textured_triangles`] does.
    pub fn fill_triangles(&mut self, vertices: &[Vertex2D], indices: &[u32], tint: Color) {
        self.emit_triangles(None, vertices, indices, tint);
    }

    fn emit_triangles(
        &mut self,
        image: Option<&Image>,
        vertices: &[Vertex2D],
        indices: &[u32],
        tint: Color,
    ) {
        if vertices.is_empty() || indices.len() < 3 {
            return;
        }
        let tint = tint.to_array();
        if !tint.iter().all(|c| c.is_finite()) {
            return;
        }
        let m = self.state.transform;
        let clip = self.state.clip;
        // With plain alpha or additive blending, a transparent triangle changes nothing.
        let invisible_skippable =
            matches!(self.state.blend, BlendMode::Alpha | BlendMode::Additive);
        self.push_mesh(image, |out| {
            out.reserve(indices.len() - indices.len() % 3);
            for tri in indices.chunks_exact(3) {
                let Some(v) = tri_vertices(vertices, tri) else {
                    continue;
                };
                let p = v.map(|v| m.transform_point2(Vec2::from_array(v.position)));
                if !p.iter().all(|p| p.is_finite())
                    || !v.iter().all(|v| Vec2::from_array(v.uv).is_finite())
                {
                    continue;
                }
                let ab = p[1] - p[0];
                let ac = p[2] - p[0];
                if ab.x * ac.y - ab.y * ac.x == 0. {
                    continue;
                }
                if let Some(clip) = clip {
                    let lo = p[0].min(p[1]).min(p[2]);
                    let hi = p[0].max(p[1]).max(p[2]);
                    if !Rect::from_corners(lo, hi).intersects(clip) {
                        continue;
                    }
                }
                let colors = v.map(|v| {
                    [
                        v.color[0] * tint[0],
                        v.color[1] * tint[1],
                        v.color[2] * tint[2],
                        v.color[3] * tint[3],
                    ]
                });
                if invisible_skippable && colors.iter().all(|c| !(c[3] > 0.)) {
                    continue;
                }
                for k in 0..3 {
                    out.push(MeshVertex {
                        position: p[k].to_array(),
                        uv: v[k].uv,
                        color: colors[k],
                    });
                }
            }
        });
    }

    /// Fills an arbitrary simple polygon (convex or concave, non-self-intersecting)
    /// using ear clipping.
    pub fn fill_polygon(&mut self, points: &[Vec2], color: Color) {
        if points.len() < 3 {
            return;
        }
        let mut transformed = std::mem::take(&mut self.points);
        if self.transform_all(points, &mut transformed)
            && self.points_visible_iter(transformed.iter().copied())
        {
            let mut triangles = std::mem::take(&mut self.triangles);
            let mut ring = std::mem::take(&mut self.ring);
            earclip_into(&transformed, &mut triangles, &mut ring);
            if !triangles.is_empty() {
                let col = color.to_array();
                self.push_mesh(None, |v| {
                    v.reserve(triangles.len());
                    for &i in &triangles {
                        v.push(MeshVertex {
                            position: transformed[i].to_array(),
                            uv: [0.0, 0.0],
                            color: col,
                        });
                    }
                });
            }
            self.triangles = triangles;
            self.ring = ring;
        }
        self.points = transformed;
    }

    /// Fills a convex polygon using a triangle fan.
    pub fn fill_convex_polygon(&mut self, points: &[Vec2], color: Color) {
        if points.len() < 3 {
            return;
        }
        let mut transformed = std::mem::take(&mut self.points);
        if self.transform_all(points, &mut transformed)
            && self.points_visible_iter(transformed.iter().copied())
        {
            let col = color.to_array();
            self.push_mesh(None, |v| {
                emit_fan(v, transformed[0], &transformed[1..], col);
            });
        }
        self.points = transformed;
    }

    /// Fills a circular sector (pie slice). Angles are radians.
    pub fn fill_sector(
        &mut self,
        center: Vec2,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
        color: Color,
    ) {
        if radius <= 0.0 || !radius.is_finite() {
            return;
        }
        let sweep = end_angle - start_angle;
        if !sweep.is_finite() || sweep.abs() <= f32::EPSILON {
            return;
        }
        let segments = ((self.circle_segments(radius) as f32) * (sweep.abs() / TAU))
            .ceil()
            .max(1.0) as usize;
        let center_t = self.state.transform.transform_point2(center);
        if !center_t.is_finite() {
            return;
        }
        let mut arc = std::mem::take(&mut self.points);
        crate::shapes::arc_points_into(&mut arc, center, radius, start_angle, end_angle, segments);
        let m = self.state.transform;
        let mut finite = true;
        for p in &mut arc {
            *p = m.transform_point2(*p);
            finite &= p.is_finite();
        }
        if finite && self.points_visible_iter(std::iter::once(center_t).chain(arc.iter().copied()))
        {
            let col = color.to_array();
            self.push_mesh(None, |v| emit_fan(v, center_t, &arc, col));
        }
        self.points = arc;
    }

    /// Fills a wedge between two radii (like a sector but no center point fill requirement beyond geometry).
    /// This is an alias for `fill_sector` for API clarity.
    pub fn fill_wedge(
        &mut self,
        center: Vec2,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
        color: Color,
    ) {
        self.fill_sector(center, radius, start_angle, end_angle, color);
    }

    /// Current accumulated opacity from active [`with_opacity`](Self::with_opacity) scopes.
    pub(crate) fn current_opacity(&self) -> f32 {
        self.state.opacity.unwrap_or(1.0)
    }

    /// Snaps an axis-aligned UI rectangle to whole physical device pixels when a live pixel
    /// scale has been configured (`pixel_scale > 0.0`), eliminating half-pixel border smearing on
    /// fractional 4K scales (`125%`, `150%`, `175%`, `200%`).
    #[inline]
    fn snap_ui_rect(&self, rect: Rect) -> Rect {
        if self.pixel_scale <= 0.0 || rect.is_empty() || !self.is_axis_aligned_1x() {
            return rect;
        }
        let d = self.pixel_scale;
        // Where it lands on the display counts, so it is snapped with what moves it, as text is.
        let shift = self.translation();
        let snap = |at: f32, shift: f32| ((at + shift) * d).round() / d - shift;
        let (x0, x1) = (snap(rect.x, shift.x), snap(rect.x + rect.width, shift.x));
        let (y0, y1) = (snap(rect.y, shift.y), snap(rect.y + rect.height, shift.y));
        let min_step = 1.0 / d;
        Rect::new(x0, y0, (x1 - x0).max(min_step), (y1 - y0).max(min_step))
    }

    #[inline]
    fn snap_ui_stroke(&self, rect: Rect, thickness: f32) -> (Rect, f32) {
        if self.pixel_scale <= 0.0 || rect.is_empty() || !self.is_axis_aligned_1x() {
            return (rect, thickness);
        }
        let d = self.pixel_scale;
        let phys_t = (thickness * d).round().max(1.0);
        (self.snap_ui_rect(rect), phys_t / d)
    }

    /// True when the current transform is pure translation (no rotation, skew, or scaling).
    pub(crate) fn is_axis_aligned_1x(&self) -> bool {
        let m = self.state.transform.matrix2;
        (m.x_axis.x - 1.0).abs() <= 1.0e-4
            && m.x_axis.y.abs() <= 1.0e-4
            && m.y_axis.x.abs() <= 1.0e-4
            && (m.y_axis.y - 1.0).abs() <= 1.0e-4
    }

    /// The pixels of the display to one here, one at least. [`Self::text`] draws at it, and it is what
    /// [`Self::draw_text`] takes.
    pub fn density(&self) -> f32 {
        (self.pixel_scale() * self.scale_hint()).max(1.0)
    }

    /// How many output pixels one unit of the current coordinate system spans at most, which
    /// shapes use to tessellate a curve finely enough where it is drawn large.
    pub(crate) fn scale_hint(&self) -> f32 {
        let m = self.state.transform.matrix2;
        let s = m.x_axis.length().max(m.y_axis.length());
        if s.is_finite() { s.max(1.0e-3) } else { 1. }
    }

    /// Segments of a full circle that keep a chord within a quarter pixel at this scale.
    pub(crate) fn circle_segments(&self, radius: f32) -> usize {
        crate::shapes::tessellation_segments_for_radius(radius * self.scale_hint())
    }

    fn transform_points(&self, a: Vec2, b: Vec2, c: Vec2) -> Option<(Vec2, Vec2, Vec2)> {
        let m = self.state.transform;
        let a = m.transform_point2(a);
        let b = m.transform_point2(b);
        let c = m.transform_point2(c);
        if a.is_finite() && b.is_finite() && c.is_finite() {
            Some((a, b, c))
        } else {
            None
        }
    }

    /// Transforms `points` into `out`. False when any of them ends up not finite.
    fn transform_all(&self, points: &[Vec2], out: &mut Vec<Vec2>) -> bool {
        let m = self.state.transform;
        out.clear();
        out.reserve(points.len());
        for &p in points {
            let p = m.transform_point2(p);
            if !p.is_finite() {
                return false;
            }
            out.push(p);
        }
        true
    }

    fn points_visible(&self, points: [Vec2; 3]) -> bool {
        self.points_visible_iter(points)
    }

    fn points_visible_iter(&self, points: impl IntoIterator<Item = Vec2>) -> bool {
        let Some(clip) = self.state.clip else {
            return true;
        };
        let mut it = points.into_iter();
        let Some(first) = it.next() else {
            return false;
        };
        let mut min = first;
        let mut max = first;
        for p in it {
            min = min.min(p);
            max = max.max(p);
        }
        Rect::from_corners(min, max).intersects(clip)
    }

    fn push_mesh(&mut self, image: Option<&Image>, emit: impl FnOnce(&mut Vec<MeshVertex>)) {
        let start = self.mesh_vertices.len() as u32;
        emit(&mut self.mesh_vertices);
        if let Some(alpha) = self.state.opacity
            && alpha < 1.
            && !self.state.mask.1
        {
            for v in &mut self.mesh_vertices[start as usize..] {
                fade(&mut v.color, self.state.blend, alpha);
            }
        }
        let end = self.mesh_vertices.len() as u32;
        if end == start {
            return;
        }
        let paint_fade = self.paint_fade();
        if !self.glass_boundary()
            && let Some(last) = self.batches.last_mut()
            && last.clip == self.state.clip
            && last.fade == paint_fade
            && last.mask == self.state.mask
            && last.depth == self.state.depth
            && !last.pop
            && last.surface.as_ref().map(Image::key) == self.surface.as_ref().map(Image::key)
            && last.factors == self.factors
            && last.blend == self.state.blend
            && last.layer == self.state.layer
            && matches!(&last.draw, Draw::Mesh(r) if r.end == start)
            && last.image.as_ref().map(Image::key) == image.map(Image::key)
        {
            if let Draw::Mesh(r) = &mut last.draw {
                r.end = end;
            }
            return;
        }
        self.batches.push(Batch {
            image: image.cloned(),
            layer: self.state.layer,
            surface: self.surface.clone(),
            factors: self.factors,
            depth: self.state.depth,
            pop: false,
            clip: self.state.clip,
            fade: paint_fade,
            blend: self.state.blend,
            mask: self.state.mask,
            draw: Draw::Mesh(start..end),
        });
    }

    fn push(
        &mut self,
        rect: Rect,
        image: Option<&Image>,
        uv: [f32; 4],
        start: Color,
        end: Color,
        mut style: [f32; 4],
    ) {
        if rect.is_empty() {
            return;
        }
        let m = self.state.transform;
        let x = m.transform_vector2(Vec2::new(rect.width, 0.));
        let y = m.transform_vector2(Vec2::new(0., rect.height));
        let origin = m.transform_point2(rect.min());
        if !(x.is_finite() && y.is_finite() && origin.is_finite()) {
            return;
        }
        if let Some(clip) = self.state.clip {
            let lo = origin + x.min(Vec2::ZERO) + y.min(Vec2::ZERO);
            let hi = origin + x.max(Vec2::ZERO) + y.max(Vec2::ZERO);
            if !Rect::from_corners(lo, hi).intersects(clip) {
                // Clipped prefixes must not renumber the rest of the run.
                if let Some((_, ordinal)) = &mut self.quad_scope {
                    *ordinal += 1;
                }
                return;
            }
        }
        let is_dist_field = ((style[2] as u32) & 12) != 0;
        if !is_dist_field {
            style[0] = style[0].clamp(0., rect.size().min_element() * 0.5);
        }
        // An axis aligned edge lands between pixels the way the raster decides and stays
        // exact, a turned one needs coverage to not step.
        if !axis_aligned(x, y) {
            style[2] = ((style[2] as u32) | 2) as f32;
        }
        if !self.state.mask.1 {
            if self.caster {
                style[2] = (style[2] as u32 | (1 << 14)) as f32;
                self.has_caster = true;
            }
            if self.factors.is_shaded() {
                self.has_pbr = true;
            }
            if let Some(map) = &self.surface {
                self.has_pbr |= map.orm_map().is_some();
                self.has_glow |= map.emissive_map().is_some() && self.factors.emissive > 0.;
            }
            self.has_shine |= self
                .surface
                .as_ref()
                .and_then(Image::specular_map)
                .is_some();
        }
        // Keep emission per quad so a particle gradient does not break texture runs.
        if self.emission > 0. {
            style[2] = ((style[2] as u32) | (((self.emission * 255.).round() as u32) << 6)) as f32;
            self.has_emission = true;
        }
        let index = self.quads.len() as u32;
        let (mut start, mut end) = (start.to_array(), end.to_array());
        if let Some(alpha) = self.state.opacity
            && alpha < 1.
            && !self.state.mask.1
        {
            fade(&mut start, self.state.blend, alpha);
            fade(&mut end, self.state.blend, alpha);
        }
        if self.quad_scope.is_some() {
            self.inherit_run(index..index + 1);
        }
        self.quads.push(Quad {
            origin: origin.to_array(),
            x: x.to_array(),
            y: y.to_array(),
            size: rect.size().to_array(),
            uv,
            start,
            end,
            style,
        });
        let paint_fade = self.paint_fade();
        if !self.glass_boundary()
            && let Some(last) = self.batches.last_mut()
            && last.clip == self.state.clip
            && last.fade == paint_fade
            && last.mask == self.state.mask
            && last.depth == self.state.depth
            && !last.pop
            && last.surface.as_ref().map(Image::key) == self.surface.as_ref().map(Image::key)
            && last.factors == self.factors
            && last.blend == self.state.blend
            && last.layer == self.state.layer
            && matches!(&last.draw, Draw::Quads(r) if r.end == index)
            && last.image.as_ref().map(Image::key) == image.map(Image::key)
        {
            if let Draw::Quads(r) = &mut last.draw {
                r.end = index + 1;
            }
            return;
        }
        self.batches.push(Batch {
            image: image.cloned(),
            layer: self.state.layer,
            surface: self.surface.clone(),
            factors: self.factors,
            depth: self.state.depth,
            pop: false,
            clip: self.state.clip,
            fade: paint_fade,
            blend: self.state.blend,
            mask: self.state.mask,
            draw: Draw::Quads(index..index + 1),
        });
    }
}

/// Whether both axes of a quad lie along the output's, a quarter turn included.
fn axis_aligned(x: Vec2, y: Vec2) -> bool {
    let tolerance = 1.0e-4 * (x.length() + y.length()).max(1.);
    (x.y.abs() <= tolerance && y.x.abs() <= tolerance)
        || (x.x.abs() <= tolerance && y.y.abs() <= tolerance)
}

/// CSS border-radius clamping so adjacent corner arcs never overlap.
fn clamp_corner_radii(rect: Rect, radii: [f32; 4]) -> [f32; 4] {
    let mut r = radii.map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 });
    let w = rect.width.max(0.0);
    let h = rect.height.max(0.0);
    let mut k = 1.0f32;
    for (sum, side) in [(r[0] + r[1], w), (r[1] + r[2], h), (r[2] + r[3], w), (r[3] + r[0], h)] {
        if sum > side && sum > 0.0 {
            k = k.min(side / sum);
        }
    }
    if k < 1.0 {
        for v in &mut r {
            *v *= k;
        }
    }
    r
}

fn rounded_corner_points(rect: Rect, r: [f32; 4], segs_for: impl Fn(f32) -> usize) -> Vec<Vec2> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let corners = [
        (Vec2::new(rect.x + r[0], rect.y + r[0]), r[0], PI, PI + FRAC_PI_2),
        (Vec2::new(rect.right() - r[1], rect.y + r[1]), r[1], PI + FRAC_PI_2, TAU),
        (Vec2::new(rect.right() - r[2], rect.bottom() - r[2]), r[2], 0.0, FRAC_PI_2),
        (Vec2::new(rect.x + r[3], rect.bottom() - r[3]), r[3], FRAC_PI_2, PI),
    ];
    let mut pts = Vec::with_capacity(32);
    for (center, rad, a0, a1) in corners {
        if rad <= 0.01 {
            pts.push(center);
        } else {
            let steps = (segs_for(rad) / 4).max(3);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = a0 + (a1 - a0) * t;
                pts.push(center + Vec2::new(a.cos(), a.sin()) * rad);
            }
        }
    }
    pts
}

/// The three vertices an index triple names, or `None` when one is out of range.
fn tri_vertices<'a>(vertices: &'a [Vertex2D], tri: &[u32]) -> Option<[&'a Vertex2D; 3]> {
    Some([
        vertices.get(tri[0] as usize)?,
        vertices.get(tri[1] as usize)?,
        vertices.get(tri[2] as usize)?,
    ])
}

/// Triangles from `hub` to every neighbouring pair of `ring`.
fn emit_fan(v: &mut Vec<MeshVertex>, hub: Vec2, ring: &[Vec2], color: [f32; 4]) {
    v.reserve(ring.len().saturating_sub(1) * 3);
    for pair in ring.windows(2) {
        for p in [hub, pair[0], pair[1]] {
            v.push(MeshVertex {
                position: p.to_array(),
                uv: [0.0, 0.0],
                color,
            });
        }
    }
}

fn signed_area(points: &[Vec2]) -> f32 {
    let mut area = 0.0;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        area += a.x * b.y - b.x * a.y;
    }
    area * 0.5
}

fn point_in_tri(p: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let ab = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
    let bc = (c.x - b.x) * (p.y - b.y) - (c.y - b.y) * (p.x - b.x);
    let ca = (a.x - c.x) * (p.y - c.y) - (a.y - c.y) * (p.x - c.x);
    let has_neg = ab < 0.0 || bc < 0.0 || ca < 0.0;
    let has_pos = ab > 0.0 || bc > 0.0 || ca > 0.0;
    !(has_neg && has_pos)
}

fn is_ear(points: &[Vec2], indices: &[usize], prev: usize, curr: usize, next: usize) -> bool {
    let a = points[indices[prev]];
    let b = points[indices[curr]];
    let c = points[indices[next]];
    let cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if cross <= 1.0e-5 {
        return false;
    }
    for (k, &idx) in indices.iter().enumerate() {
        if k == prev || k == curr || k == next {
            continue;
        }
        if point_in_tri(points[idx], a, b, c) {
            return false;
        }
    }
    true
}

/// Ear-clips a simple polygon into triangle indices.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn earclip_indices(points: &[Vec2]) -> Vec<usize> {
    let mut out = Vec::new();
    earclip_into(points, &mut out, &mut Vec::new());
    out
}

/// Ear clipping into `out`, with `ring` as the work space. The scan carries on from the
/// vertex it clipped rather than from the start, so a polygon costs a few passes over its
/// vertices instead of one pass per ear.
fn earclip_into(points: &[Vec2], out: &mut Vec<usize>, ring: &mut Vec<usize>) {
    out.clear();
    let n = points.len();
    if n < 3 {
        return;
    }
    ring.clear();
    ring.extend(0..n);
    if signed_area(points) < 0.0 {
        ring.reverse();
    }
    out.reserve((n - 2) * 3);
    let mut at = 0;
    let mut misses = 0;
    while ring.len() > 3 {
        let m = ring.len();
        let prev = (at + m - 1) % m;
        let next = (at + 1) % m;
        if is_ear(points, ring, prev, at, next) {
            out.extend_from_slice(&[ring[prev], ring[at], ring[next]]);
            ring.remove(at);
            misses = 0;
            // The vertex before the cut has a new neighbour, look at it again.
            at = if at == 0 { ring.len() - 1 } else { at - 1 };
        } else {
            misses += 1;
            if misses >= m {
                // Degenerate/floating-point fallback: fan triangulation.
                let first = ring[0];
                for pair in ring[1..].windows(2) {
                    out.extend_from_slice(&[first, pair[0], pair[1]]);
                }
                return;
            }
            at = (at + 1) % m;
        }
    }
    if ring.len() == 3 {
        out.extend_from_slice(ring);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boxes_that_are_moved_land_on_whole_device_pixels() {
        for density in [1.0_f32, 1.25, 1.5, 2.0] {
            let mut canvas = Canvas::new();
            canvas.set_pixel_scale(density);
            canvas.transformed(Affine2::from_translation(Vec2::new(10.3, 7.45)), |canvas| {
                canvas.rounded_rect(Rect::new(4.1, 9.7, 40., 20.), 4., Color::WHITE);
                canvas.stroke_rect(Rect::new(4.1, 9.7, 40., 20.), 4., 1., Color::WHITE);
            });
            let boxes: Vec<Rect> = canvas.quad_geometry().map(|(_, bounds)| bounds).collect();
            assert_eq!(boxes.len(), 2);
            for edge in boxes.iter().flat_map(|b| [b.x, b.y, b.right(), b.bottom()]) {
                let pixels = edge * density;
                assert!((pixels - pixels.round()).abs() < 1.0e-2, "{edge} at {density}");
            }
        }
    }
    #[test]
    fn quad_geometry_tracks_repeated_glyphs_across_scroll_selection_and_cache() {
        let font = crate::Font::ui();
        let paint = |scroll: f32, selected: bool| {
            let mut cache = Canvas::new();
            cache.clipped(Rect::new(0., 0., 400., 220.), |c| {
                for line in 0..14 {
                    let y = 20. * line as f32 - scroll;
                    if selected {
                        c.fill_rect(Rect::new(0., y, 320., 20.), Color::WHITE);
                    }
                    c.with_quad_key(line, |c| {
                        c.text(
                            &font,
                            "aaaaaaaaaaaaaaaaaaaa",
                            Vec2::new(10., y),
                            16.,
                            if selected { Color::BLACK } else { Color::WHITE },
                        );
                    });
                }
            });
            let mut frame = Canvas::new();
            frame.append(&cache);
            frame
                .quad_geometry()
                .filter(|(_, r)| r.width < 300.)
                .collect::<std::collections::HashMap<_, _>>()
        };
        let first = paint(0., false);
        let second = paint(20., true);
        let mut matched = 0;
        for (key, a) in first {
            if let Some(b) = second.get(&key) {
                assert_eq!(a.min() - b.min(), Vec2::new(0., 20.));
                assert_eq!(a.size(), b.size());
                matched += 1;
            }
        }
        assert!(matched > 100, "only {matched} matching quads");
    }

    #[test]
    fn quad_geometry_scopes_restore_and_skip_stencil() {
        assert_eq!(std::mem::size_of::<Quad>(), 96);
        let fill = |c: &mut Canvas| c.fill_rect(Rect::new(1., 2., 3., 4.), Color::WHITE);
        let mut unit = Canvas::new();
        fill(&mut unit);
        let mut frame = Canvas::new();
        frame.with_quad_key(4, |c| {
            fill(c);
            c.with_quad_key(5, fill);
            c.append(&unit);
        });
        frame.masked(fill, fill);
        let keys: Vec<_> = frame.quad_geometry().map(|q| q.0).collect();
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[3], unit.quad_geometry().next().unwrap().0);
        frame.clear();
        frame.with_quad_key(4, |c| {
            fill(c);
            fill(c)
        });
        assert_eq!(
            frame.quad_geometry().map(|q| q.0).collect::<Vec<_>>(),
            [keys[0], keys[2]]
        );
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn cached_stencil_groups_remap_on_append_and_release_after_paint() {
        let mut unit = Canvas::new();
        unit.fill_rect(Rect::new(0., 0., 4., 4.), Color::WHITE);
        let mut group = Canvas::new();
        group.masked(|c| c.append(&unit), |c| c.append(&unit));
        let mut frame = Canvas::new();
        frame.append(&group);
        frame.append(&group);
        frame.append(&unit);
        assert_eq!(
            frame.batches.iter().map(|b| b.mask).collect::<Vec<_>>(),
            [(1, true), (1, false), (2, true), (2, false), (0, false)]
        );
        frame.clear();
        frame.append(&group);
        assert_eq!(frame.batches[0].mask, (1, true));
    }

    #[test]
    fn nested_cached_mask_restores_parent_reference() {
        let rect = Rect::new(0., 0., 4., 4.);
        let paint = |c: &mut Canvas| c.fill_rect(rect, Color::WHITE);
        let mut child = Canvas::new();
        child.masked(paint, paint);
        let mut c = Canvas::new();
        c.masked(paint, |c| {
            c.append(&child);
            paint(c)
        });
        assert_eq!(
            c.batches
                .iter()
                .map(|b| (b.depth, b.mask.1, b.pop))
                .collect::<Vec<_>>(),
            [
                (1, true, false),
                (2, true, false),
                (2, false, false),
                (2, true, true),
                (1, false, false)
            ]
        );
    }

    #[test]
    fn a_self_lit_picture_is_not_taken_for_a_glyph() {
        let r = Rect::new(0., 0., 8., 8.);
        for level in 0..=255u32 {
            let mut c = Canvas::new();
            c.sprite_surface(None, level as f32 / 255., true, |c| c.fill_rect(r, Color::WHITE));
            let flags = c.quads[0].style[2] as u32;
            assert_eq!(flags & (GLYPH_GRAY | AUXILIARY | MAPPED | 15), 0, "{level}");
            assert_eq!((flags >> 6) & 255, level);
        }
        let shader = include_str!("canvas.wgsl");
        assert!(shader.contains(&format!("const GLYPH_GRAY: u32 = {GLYPH_GRAY}u;")));
    }

    #[test]
    fn deferred_receivers_are_optional_per_quad_and_survive_append() {
        let r = Rect::new(0., 0., 8., 8.);
        let mut source = Canvas::new();
        source.fill_rect(r, Color::WHITE);
        assert!(source.material_canvas_for(true, true).is_none());
        source.sprite_surface(None, 0.5, true, |c| c.fill_rect(r, Color::WHITE));
        assert_eq!(source.batch_count(), 1);
        assert!(source.material_canvas_for(false, true).is_none());
        let mut c = Canvas::new();
        c.append(&source);
        let receivers = c.material_canvas_for(true, true).unwrap();
        assert_eq!(receivers.quads[0].style[2] as u32 & (1 << 14), 0);
        assert_ne!(receivers.quads[1].style[2] as u32 & (1 << 14), 0);
        assert_eq!(c.surface_canvas().unwrap().quads[1].start[2], 128. / 255.);
        assert_eq!(source.quads[1].style[2] as u32 & (1 << 15), 0);
        c.clear();
        assert!(c.material_canvas_for(true, true).is_none());
    }

    #[test]
    fn shine_uses_albedo_coverage_and_needs_no_dummy_normal_pass() {
        let art = Image::from_rgba(
            2,
            1,
            vec![0, 0, 0, 37, 0, 0, 0, 255],
            crate::Filter::Nearest,
        )
        .unwrap();
        let shine = Image::from_rgba(1, 1, vec![217, 0, 0, 0], crate::Filter::Nearest).unwrap();
        for normal in [None, Some(&art)] {
            let map = art
                .surface_map_with_specular(normal, None, 1., &shine)
                .unwrap();
            let mut c = Canvas::new();
            c.surface(Some(&map), 0., |c| {
                c.image(&art, Rect::new(0., 0., 2., 1.), Color::WHITE)
            });
            assert_eq!(c.surface_canvas().is_some(), normal.is_some());
            let mat = c.material_canvas_for(false, true).unwrap();
            assert_eq!(
                mat.batches[0].image.as_ref().unwrap().rgba(),
                [217, 102, 0, 37, 217, 102, 0, 255]
            );
        }
    }

    #[test]
    fn pbr_maps_keep_albedo_coverage_and_scale_by_their_factors() {
        let near = crate::Filter::Nearest;
        let art = Image::from_rgba(2, 1, vec![9, 9, 9, 37, 9, 9, 9, 255], near).unwrap();
        let normal = Image::from_rgba(1, 1, vec![200, 90, 255, 255], near).unwrap();
        let orm = Image::from_rgba(4, 1, [10, 20, 30, 255].repeat(4), near).unwrap();
        let glow = Image::from_rgba(1, 1, vec![255, 100, 0, 255], near).unwrap();
        assert!(art.pbr_surface(None, None, None).unwrap().is_none());
        let map = art
            .pbr_surface(Some(&normal), Some(&orm), Some(&glow))
            .unwrap()
            .unwrap();
        assert_eq!(map.rgba(), [200, 90, 255, 37, 200, 90, 255, 255]);
        // A map finer than the albedo keeps its detail.
        assert_eq!(map.orm_map().unwrap().size(), Vec2::new(4., 1.));

        let factors = SurfaceFactors {
            roughness: 0.5,
            metallic: 0.25,
            normal: 2.,
            emissive: 3.,
        };
        let r = Rect::new(0., 0., 2., 1.);
        let mut c = Canvas::new();
        c.image(&art, r, Color::WHITE);
        let mut pass = Canvas::new();
        assert!(!c.pbr_pass(&mut pass) && !c.emissive_pass(&mut pass));
        c.pbr_surface(Some(&map), factors, 0., false, |c| c.image(&art, r, Color::WHITE));
        c.pbr_surface(None, factors, 0., false, |c| c.image(&art, r, Color::WHITE));
        // Runs that differ in material alone do not merge, and survive an append.
        let mut held = Canvas::new();
        held.append(&c);
        assert_eq!(held.batch_count(), 3);

        assert!(held.surface_pass(true, &mut pass));
        assert_eq!(pass.quads[1].start[0], 2.);
        assert_ne!(pass.quads[1].style[2] as u32 & MAPPED, 0);
        assert!(!held.surface_pass(false, &mut pass), "flat without normals");
        assert!(held.pbr_pass(&mut pass));
        assert_eq!(pass.quads[0].start[..3], [1., 0., 0.], "plain by default");
        assert_eq!(pass.quads[1].start[..3], [0.5, 0.25, 0.]);
        assert_eq!(pass.quads[2].style[2] as u32 & (PBR_PASS | MAPPED), PBR_PASS);
        assert!(held.emissive_pass(&mut pass));
        assert_eq!(pass.quads[1].start[0], 3.);
        assert_eq!(pass.batches[1].image.as_ref().unwrap().rgba()[..4], [255, 100, 0, 37]);
        held.clear();
        assert!(!held.pbr_pass(&mut pass) && !held.emissive_pass(&mut pass));
    }

    #[test]
    fn per_quad_emission_keeps_one_texture_run() {
        let mut c = Canvas::new();
        for i in 0..8 {
            c.surface(None, i as f32 / 7., |c| {
                c.fill_rect(Rect::new(i as f32, 0., 1., 1.), Color::WHITE)
            });
        }
        assert_eq!(c.batch_count(), 1);
        let material = c.surface_canvas().unwrap();
        assert_eq!(material.quads[0].start[2], 0.);
        assert_eq!(material.quads[7].start[2], 1.);
        c.clear();
        assert!(c.surface_canvas().is_none());
    }

    #[test]
    fn vertical_fade_remaps_nested_retained_paint_and_preserves_stencil() {
        let r = Rect::new(0., 0., 10., 10.);
        let mut src = Canvas::new();
        src.with_vertical_fade(r, 2., 3., |c| {
            c.masked(
                |c| c.fill_rect(r, Color::WHITE),
                |c| c.fill_triangle(Vec2::ZERO, Vec2::X, Vec2::Y, Color::WHITE),
            )
        });
        let mut out = Canvas::new();
        let visible = Rect::new(2., 1., 4., 5.);
        out.clipped(visible, |c| {
            c.with_vertical_fade(r, 1., 0., |c| c.append(&src))
        });
        out.fill_rect(r, Color::WHITE);
        assert_eq!(out.batches[0].fade, 0);
        assert_eq!(out.batches[1].fade, 2);
        assert_eq!(out.batches[1].clip, Some(visible));
        assert_eq!(out.fades[1].parent, 1);
        assert_eq!(out.batches[2].fade, 0);
        assert_eq!(src.fades[0].parent, 0);
        out.clear();
        out.with_vertical_fade(visible, 0., 0., |c| c.append(&src));
        assert_eq!(out.fades.len(), 1);
        assert_eq!(out.batches[1].clip, Some(visible));
    }

    #[test]
    fn vertical_fade_applies_to_replayed_and_baked_glyphs() {
        use crate::{Draw2D, DrawList, Font, draw_list::Replay};
        let font = Font::from_bytes(
            &include_bytes!("../../../../Horizon/Assets/fonts/inter/inter.ttf")[..],
        )
        .unwrap();
        let list = DrawList::record(|d| {
            d.text(&font, "Hi", Vec2::ZERO, 16., Color::WHITE);
        });
        let baked = list.bake();
        let mut c = Canvas::new();
        let bounds = Rect::new(0., 0., 80., 40.);
        c.with_vertical_fade(bounds, 4., 4., |c| {
            c.replay(&list, &Replay::translated(Vec2::Y));
            let count = c.len();
            assert!(count > 0);
            c.append_baked(&baked);
            assert_eq!(c.len(), count * 2);
        });
        assert!(
            c.batches
                .iter()
                .all(|b| b.fade == 1 && b.clip == Some(bounds))
        );
        c.append_baked(&baked);
        assert_eq!(c.batches.last().unwrap().fade, 0);
    }

    #[test]
    fn vertical_fade_tracks_local_y_through_rotation_and_nonuniform_scale() {
        let mut c = Canvas::new();
        let r = Rect::new(1., 4., 12., 8.);
        let transform =
            Affine2::from_scale_angle_translation(Vec2::new(2., 3.), 0.7, Vec2::new(12., 11.));
        c.transformed(transform, |c| {
            c.with_vertical_fade(r, 4., 0., |c| c.fill_rect(r, Color::WHITE))
        });
        let [x, y, bias, height] = c.fades[0].row;
        let p = transform.transform_point2(Vec2::new(4., 6.));
        assert!((p.dot(Vec2::new(x, y)) + bias - 2.).abs() < 0.00001);
        assert_eq!(height, 8.);
        assert_eq!(c.clip(), None);
    }

    #[test]
    fn opacity_scales_retained_paint_and_preserves_mask_and_outer_state() {
        let mut src = Canvas::new();
        let r = Rect::new(0., 0., 10., 10.);
        src.masked(
            |c| c.fill_rect(r, Color::WHITE),
            |c| {
                c.image(&Image::solid(Color::WHITE), r, Color::WHITE);
                c.blended(BlendMode::Premultiplied, |c| {
                    c.fill_triangle(Vec2::ZERO, Vec2::X, Vec2::Y, Color::WHITE)
                });
            },
        );
        let mut c = Canvas::new();
        c.with_opacity(0.5, |c| {
            c.with_opacity(0.5, |c| c.append(&src));
            c.fill_rect(r, Color::WHITE);
        });
        c.fill_rect(r, Color::WHITE);
        assert_eq!(c.quads[0].start, [1.; 4]);
        assert_eq!(c.quads[1].end, [1., 1., 1., 0.25]);
        assert_eq!(c.mesh_vertices[0].color, [0.25; 4]);
        assert_eq!(c.quads[2].start[3], 0.5);
        assert_eq!(c.quads[3].start[3], 1.);
        assert_eq!(src.quads[1].start, [1.; 4]);
        assert_eq!(src.mesh_vertices[0].color, [1.; 4]);
    }

    #[test]
    fn order_and_nested_clips() {
        let mut c = Canvas::new();
        let r = Rect::new(1., 1., 10., 20.);
        c.fill_rect(r, Color::RED);
        c.circle(r.center(), 2., Color::BLUE);
        assert_eq!(c.batch_count(), 1);
        c.clipped(r, |c| {
            c.clipped(Rect::new(17., 1., 4., 1.), |_| panic!("disjoint clip"));
            c.fill_rect(Rect::new(16., 0., 1., 1.), Color::RED);
            c.fill_rect(r, Color::GREEN);
        });
        c.fill_rect(r, Color::WHITE);
        assert_eq!((c.len(), c.batch_count()), (4, 3));
        assert_eq!(c.quads[0].x, [10., 0.]);
        assert_eq!(c.clip(), None);
    }

    #[test]
    fn earclip_concave_polygon() {
        let points = vec![
            Vec2::new(0.0, 0.0),
            Vec2::new(4.0, 0.0),
            Vec2::new(4.0, 4.0),
            Vec2::new(2.0, 2.0),
            Vec2::new(0.0, 4.0),
        ];
        let idx = earclip_indices(&points);
        assert_eq!(idx.len(), 9); // 5-2 triangles
    }

    #[test]
    fn fill_triangle_and_polygon_emit_mesh_vertices() {
        let mut c = Canvas::new();
        c.fill_triangle(
            Vec2::ZERO,
            Vec2::new(10.0, 0.0),
            Vec2::new(0.0, 10.0),
            Color::RED,
        );
        c.fill_polygon(
            &[
                Vec2::new(0.0, 0.0),
                Vec2::new(4.0, 0.0),
                Vec2::new(4.0, 4.0),
                Vec2::new(2.0, 2.0),
                Vec2::new(0.0, 4.0),
            ],
            Color::BLUE,
        );
        assert_eq!(c.len(), 0);
        assert_eq!(c.mesh_vertex_count(), 12); // 1 + 3 triangles
        assert_eq!(c.batch_count(), 1); // same clip/blend/image
    }
}

#[cfg(test)]
mod glass_tests {
    use super::*;
    #[test]
    fn retained_glass_survives_empty_adjacent_and_transformed_draws() {
        let mut layer = Canvas::new();
        let rect = Rect::new(1., 2., 3., 4.);
        let pane = crate::effects::GlassParams {
            rect,
            opacity: 1.,
            ..Default::default()
        };
        layer.transformed(Affine2::from_translation(Vec2::X), |c| {
            c.clipped(rect, |c| c.mark_glass(pane))
        });
        assert!(!layer.is_empty());
        layer.mark_glass(pane);
        layer.fill_rect(rect, Color::WHITE);
        layer.mark_glass(pane);
        layer.fill_rect(rect, Color::WHITE);
        let mut retained = Canvas::new();
        retained.with_opacity(0.5, |c| c.append(&layer));
        let parts = retained.glass_layers().unwrap();
        assert_eq!(
            parts.iter().map(|(c, _)| c.len()).collect::<Vec<_>>(),
            [0, 0, 1, 1]
        );
        let first = parts[0].1.unwrap();
        assert_eq!(first.rect, rect.translate(Vec2::X));
        assert_eq!(first.clip, Some(first.rect));
        assert_eq!(first.opacity, 0.5);
        retained.clear();
        assert!(retained.is_empty());
    }
}
