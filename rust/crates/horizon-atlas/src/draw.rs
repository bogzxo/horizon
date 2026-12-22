use glam::Vec2;
use horizon_core::{Color, Insets, Rect};
use horizon_graphics::{Canvas, Filter, Image as GpuImage};

pub use horizon_graphics::batch as low_level;

use crate::{
    Animation, AnimationDirection, AtlasPage, AtlasRegion, Error, NineSlice, PagedRegion,
    PagedSpriteSheet, RgbaImage, SpriteSheet,
};
pub use low_level::{
    BatchControls, BatchItem, BatchTexture, SortMode, SpriteBatch2D, SpriteSnapshot,
};

/// A multi-page GPU-uploadable atlas collection plus named paged regions.
#[derive(Clone, Debug)]
pub struct PagedSpriteAtlas {
    pages: Vec<GpuImage>,
    regions: Vec<(String, PagedRegion)>,
}

impl PagedSpriteAtlas {
    pub fn from_pages(pages: &[AtlasPage], filter: Filter) -> Result<Self, Error> {
        let mut gpu_pages = Vec::with_capacity(pages.len());
        let mut regions = Vec::new();
        for (page_index, page) in pages.iter().enumerate() {
            gpu_pages.push(gpu_image_from_rgba(&page.pixels, filter)?);
            for placement in &page.placements {
                regions.push((
                    placement.name.clone(),
                    PagedRegion::new(page_index, placement.region),
                ));
            }
        }
        Ok(Self {
            pages: gpu_pages,
            regions,
        })
    }

    pub fn from_sprite_sheet(sheet: &SpriteSheet, filter: Filter) -> Result<Self, Error> {
        Self::from_pages(std::slice::from_ref(&sheet.page), filter)
    }

    pub fn from_paged_sprite_sheet(
        sheet: &PagedSpriteSheet,
        filter: Filter,
    ) -> Result<Self, Error> {
        Self::from_pages(&sheet.pages, filter)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn pages(&self) -> &[GpuImage] {
        &self.pages
    }

    pub fn page(&self, page_index: usize) -> Option<&GpuImage> {
        self.pages.get(page_index)
    }

    pub fn region(&self, name: &str) -> Option<PagedRegion> {
        self.regions
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| *r)
    }

    pub fn regions(&self) -> &[(String, PagedRegion)] {
        &self.regions
    }

    pub fn animation_frames(
        &self,
        sheet: &PagedSpriteSheet,
        animation_name: &str,
    ) -> Option<Vec<PagedRegion>> {
        let anim = sheet.animation(animation_name)?;
        let mut out = Vec::with_capacity(anim.frames.len());
        for f in &anim.frames {
            let name = format!("{}#frame{}", sheet.name, f.frame_index);
            out.push(self.region(&name)?);
        }
        Some(out)
    }

    /// Returns the paged atlas regions for all frames of a named sprite in `sheet`,
    /// falling back gracefully between packed sprite keys (`sprite#frame i`) and
    /// whole-sheet keys (`sheet#frame i`).
    pub fn sprite_frames(
        &self,
        sheet: &PagedSpriteSheet,
        sprite_name: &str,
    ) -> Option<Vec<PagedRegion>> {
        let sprite = sheet.sprite(sprite_name)?;
        Some(sprite.frames.iter().map(|f| f.paged).collect())
    }
}

/// A GPU-uploadable atlas texture plus named regions.
#[derive(Clone, Debug)]
pub struct SpriteAtlas {
    image: GpuImage,
    regions: Vec<(String, AtlasRegion)>,
}

impl SpriteAtlas {
    pub fn from_page(page: &AtlasPage, filter: Filter) -> Result<Self, Error> {
        let image = gpu_image_from_rgba(&page.pixels, filter)?;
        let regions = page
            .placements
            .iter()
            .map(|p| (p.name.clone(), p.region))
            .collect();
        Ok(Self { image, regions })
    }

    pub fn from_rgba(
        image: &RgbaImage,
        regions: Vec<(String, AtlasRegion)>,
        filter: Filter,
    ) -> Result<Self, Error> {
        Ok(Self {
            image: gpu_image_from_rgba(image, filter)?,
            regions,
        })
    }

    pub fn from_sprite_sheet(sheet: &SpriteSheet, filter: Filter) -> Result<Self, Error> {
        Self::from_page(&sheet.page, filter)
    }

    pub fn image(&self) -> &GpuImage {
        &self.image
    }

    pub fn region(&self, name: &str) -> Option<AtlasRegion> {
        self.regions
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, r)| *r)
    }

    pub fn regions(&self) -> &[(String, AtlasRegion)] {
        &self.regions
    }

    pub fn animation_frames(
        &self,
        sheet: &SpriteSheet,
        animation_name: &str,
    ) -> Option<Vec<AtlasRegion>> {
        let anim = sheet.animation(animation_name)?;
        let mut out = Vec::with_capacity(anim.frames.len());
        for f in &anim.frames {
            let name = format!("{}#frame{}", sheet.name, f.frame_index);
            out.push(self.region(&name)?);
        }
        Some(out)
    }
}

pub fn gpu_image_from_rgba(image: &RgbaImage, filter: Filter) -> Result<GpuImage, Error> {
    GpuImage::from_rgba(image.width, image.height, image.pixels.clone(), filter)
        .map_err(|e| Error::Io(e.to_string()))
}

/// CPU sprite animation state.
#[derive(Clone, Debug)]
pub struct AnimatedSprite {
    pub frames: Vec<AtlasRegion>,
    pub frame_durations: Vec<f32>,
    pub current_frame: usize,
    pub elapsed: f32,
    pub looping: bool,
    pub playing: bool,
    pub direction: i8,
    pub ping_pong: bool,
}

impl AnimatedSprite {
    pub fn new(frames: Vec<AtlasRegion>, frame_duration_seconds: f32) -> Self {
        let len = frames.len();
        Self {
            frames,
            frame_durations: vec![frame_duration_seconds.max(0.001); len],
            current_frame: 0,
            elapsed: 0.0,
            looping: true,
            playing: true,
            direction: 1,
            ping_pong: false,
        }
    }

    pub fn with_durations(frames: Vec<AtlasRegion>, frame_durations: Vec<f32>) -> Self {
        let mut d = frame_durations;
        if d.len() != frames.len() {
            d.resize(frames.len(), 0.1);
        }
        for v in &mut d {
            if *v <= 0.0 {
                *v = 0.001;
            }
        }
        Self {
            frames,
            frame_durations: d,
            current_frame: 0,
            elapsed: 0.0,
            looping: true,
            playing: true,
            direction: 1,
            ping_pong: false,
        }
    }

    pub fn current_region(&self) -> Option<AtlasRegion> {
        self.frames.get(self.current_frame).copied()
    }

    pub fn advance(&mut self, dt_seconds: f32) {
        if !self.playing || self.frames.is_empty() || dt_seconds <= 0.0 {
            return;
        }
        self.elapsed += dt_seconds;
        let mut guard = 0;
        while guard < 1024 {
            guard += 1;
            let dur = self
                .frame_durations
                .get(self.current_frame)
                .copied()
                .unwrap_or(0.1)
                .max(0.001);
            if self.elapsed < dur {
                break;
            }
            self.elapsed -= dur;
            let last = self.frames.len().saturating_sub(1);
            if last == 0 {
                if !self.looping {
                    self.playing = false;
                }
                break;
            }
            let next = self.current_frame as isize + self.direction as isize;
            if self.ping_pong {
                if next > last as isize {
                    self.direction = -1;
                    self.current_frame = last.saturating_sub(1);
                } else if next < 0 {
                    self.direction = 1;
                    self.current_frame = 1.min(last);
                } else {
                    self.current_frame = next as usize;
                }
            } else if next > last as isize || next < 0 {
                if self.looping {
                    self.current_frame = if self.direction >= 0 { 0 } else { last };
                } else {
                    self.current_frame = if self.direction >= 0 { last } else { 0 };
                    self.playing = false;
                    break;
                }
            } else {
                self.current_frame = next as usize;
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct PagedAnimatedSprite {
    pub frames: Vec<PagedRegion>,
    pub frame_durations: Vec<f32>,
    pub current_frame: usize,
    pub elapsed: f32,
    pub direction: i8,
    pub ping_pong: bool,
    pub repeat: u16,
    pub completed_repeats: u16,
    pub playing: bool,
}

impl PagedAnimatedSprite {
    pub fn new(frames: Vec<PagedRegion>, frame_duration_seconds: f32) -> Self {
        let len = frames.len();
        Self {
            frames,
            frame_durations: vec![frame_duration_seconds.max(0.001); len],
            current_frame: 0,
            elapsed: 0.0,
            direction: 1,
            ping_pong: false,
            repeat: 0,
            completed_repeats: 0,
            playing: len > 0,
        }
    }

    pub fn from_paged_sprite(sprite: &crate::PagedSprite, animation: Option<&Animation>) -> Self {
        let frames: Vec<PagedRegion> = sprite.frames.iter().map(|f| f.paged).collect();
        let frame_durations: Vec<f32> = sprite
            .frames
            .iter()
            .map(|f| f.duration_seconds.max(0.001))
            .collect();
        let (direction, ping_pong, repeat) = match animation.map(|a| (a.direction, a.repeat)) {
            Some((AnimationDirection::Reverse, r)) => (-1, false, r),
            Some((AnimationDirection::PingPong, r)) => (1, true, r),
            Some((AnimationDirection::PingPongReverse, r)) => (-1, true, r),
            Some((AnimationDirection::Forward, r)) => (1, false, r),
            None => (1, false, 0),
        };
        let current_frame = if direction < 0 {
            frames.len().saturating_sub(1)
        } else {
            0
        };
        Self {
            playing: !frames.is_empty(),
            frames,
            frame_durations,
            current_frame,
            elapsed: 0.0,
            direction,
            ping_pong,
            repeat,
            completed_repeats: 0,
        }
    }

    pub fn current_paged_region(&self) -> Option<PagedRegion> {
        self.frames.get(self.current_frame).copied()
    }

    pub fn advance(&mut self, dt_seconds: f32) {
        if !self.playing || self.frames.is_empty() || dt_seconds <= 0.0 {
            return;
        }
        self.elapsed += dt_seconds;
        let mut guard = 0;
        while guard < 1024 {
            guard += 1;
            let dur = self
                .frame_durations
                .get(self.current_frame)
                .copied()
                .unwrap_or(0.1)
                .max(0.001);
            if self.elapsed < dur {
                break;
            }
            self.elapsed -= dur;
            let last = self.frames.len().saturating_sub(1);
            if last == 0 {
                if self.repeat > 0 {
                    self.completed_repeats = self.completed_repeats.saturating_add(1);
                    if self.completed_repeats >= self.repeat {
                        self.playing = false;
                    }
                }
                break;
            }
            let next = self.current_frame as isize + self.direction as isize;
            if self.ping_pong {
                if next > last as isize {
                    self.direction = -1;
                    self.current_frame = last.saturating_sub(1);
                } else if next < 0 {
                    if self.repeat > 0 {
                        self.completed_repeats = self.completed_repeats.saturating_add(1);
                        if self.completed_repeats >= self.repeat {
                            self.current_frame = 0;
                            self.playing = false;
                            break;
                        }
                    }
                    self.direction = 1;
                    self.current_frame = 1.min(last);
                } else {
                    self.current_frame = next as usize;
                }
            } else if next > last as isize || next < 0 {
                if self.repeat > 0 {
                    self.completed_repeats = self.completed_repeats.saturating_add(1);
                    if self.completed_repeats >= self.repeat {
                        self.current_frame = if self.direction >= 0 { last } else { 0 };
                        self.playing = false;
                        break;
                    }
                }
                self.current_frame = if self.direction >= 0 { 0 } else { last };
            } else {
                self.current_frame = next as usize;
            }
        }
    }

    pub fn draw_on(&self, batch: &mut SpriteBatch, position: Vec2, size: Vec2) {
        if let Some(paged) = self.current_paged_region() {
            batch.draw_paged(paged, position, size);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpriteFlip {
    pub x: bool,
    pub y: bool,
}

impl SpriteFlip {
    pub const NONE: Self = Self { x: false, y: false };
}

#[derive(Clone, Copy, Debug)]
pub struct SpriteDraw {
    pub region: AtlasRegion,
    /// Destination top-left in canvas coordinates (before pivot).
    pub position: Vec2,
    /// Destination size of the logical frame. If zero, uses frame_size.
    pub size: Vec2,
    pub pivot: Vec2,
    pub scale: Vec2,
    pub rotation: f32,
    pub tint: Color,
    pub flip: SpriteFlip,
    pub z: f32,
    pub order: u32,
}

impl Default for SpriteDraw {
    fn default() -> Self {
        Self {
            region: AtlasRegion::new(Vec2::ZERO, Vec2::ZERO),
            position: Vec2::ZERO,
            size: Vec2::ZERO,
            pivot: Vec2::ZERO,
            scale: Vec2::ONE,
            rotation: 0.0,
            tint: Color::WHITE,
            flip: SpriteFlip::NONE,
            z: 0.0,
            order: 0,
        }
    }
}

impl SpriteDraw {
    pub fn new(region: AtlasRegion, position: Vec2) -> Self {
        Self {
            region,
            position,
            size: region.frame_size,
            ..Self::default()
        }
    }

    pub fn destination_rect(&self) -> Rect {
        let frame_size = if self.size.x > 0.0 && self.size.y > 0.0 {
            self.size
        } else {
            self.region.frame_size
        };
        let size = frame_size * self.scale;
        let origin = self.position - self.pivot * size;
        // Apply source trim: place trimmed sub-rect inside the logical frame.
        let scale = Vec2::new(
            size.x / self.region.frame_size.x.max(0.0001),
            size.y / self.region.frame_size.y.max(0.0001),
        );
        Rect::new(
            origin.x + self.region.offset.x * scale.x,
            origin.y + self.region.offset.y * scale.y,
            self.region.size.x * scale.x,
            self.region.size.y * scale.y,
        )
    }

    pub fn source_rect(&self) -> Rect {
        let min = self.region.position;
        let size = self.region.size;
        let (x, w) = if self.flip.x {
            (min.x + size.x, -size.x)
        } else {
            (min.x, size.x)
        };
        let (y, h) = if self.flip.y {
            (min.y + size.y, -size.y)
        } else {
            (min.y, size.y)
        };
        Rect::new(x, y, w, h)
    }
}

/// A draw with previous/current snapshots for interpolation.
#[derive(Clone, Copy, Debug)]
pub struct InterpolatedSpriteDraw {
    pub previous: SpriteSnapshot,
    pub current: SpriteSnapshot,
    pub region: AtlasRegion,
    pub size: Vec2,
    pub pivot: Vec2,
    pub flip: SpriteFlip,
    pub z: f32,
    pub order: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct PagedSpriteDraw {
    pub page_index: usize,
    pub draw: SpriteDraw,
}

impl PagedSpriteDraw {
    pub fn new(paged: PagedRegion, position: Vec2) -> Self {
        Self {
            page_index: paged.page_index,
            draw: SpriteDraw::new(paged.region, position),
        }
    }
}

/// 2D sprite batch compatible with Canvas drawing order and z sorting.
/// Integrates low-level batch controls/sorting from `horizon-graphics::batch`.
#[derive(Debug)]
pub struct SpriteBatch {
    draws: Vec<SpriteDraw>,
    interpolated: Vec<InterpolatedSpriteDraw>,
    paged_draws: Vec<PagedSpriteDraw>,
    next_order: u32,
    controls: BatchControls,
}

impl Default for SpriteBatch {
    fn default() -> Self {
        Self {
            draws: Vec::new(),
            interpolated: Vec::new(),
            paged_draws: Vec::new(),
            next_order: 0,
            controls: BatchControls {
                sort: SortMode::ZOrder,
                merge_runs: true,
                max_quads_per_run: 8192,
            },
        }
    }
}

impl SpriteBatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn controls(&self) -> BatchControls {
        self.controls
    }

    pub fn set_controls(&mut self, controls: BatchControls) {
        self.controls = controls;
        self.controls.max_quads_per_run = self.controls.max_quads_per_run.max(1);
    }

    pub fn clear(&mut self) {
        self.draws.clear();
        self.interpolated.clear();
        self.paged_draws.clear();
        self.next_order = 0;
    }

    pub fn push(&mut self, mut draw: SpriteDraw) {
        draw.order = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        self.draws.push(draw);
    }

    pub fn push_paged(&mut self, mut paged: PagedSpriteDraw) {
        paged.draw.order = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        self.paged_draws.push(paged);
    }

    pub fn push_interpolated(&mut self, mut draw: InterpolatedSpriteDraw) {
        draw.order = self.next_order;
        self.next_order = self.next_order.wrapping_add(1);
        self.interpolated.push(draw);
    }

    pub fn draw(&mut self, region: AtlasRegion, position: Vec2, size: Vec2) {
        self.push(SpriteDraw {
            region,
            position,
            size,
            ..SpriteDraw::default()
        });
    }

    pub fn draw_paged(&mut self, paged: PagedRegion, position: Vec2, size: Vec2) {
        self.push_paged(PagedSpriteDraw {
            page_index: paged.page_index,
            draw: SpriteDraw {
                region: paged.region,
                position,
                size,
                ..SpriteDraw::default()
            },
        });
    }

    pub fn len(&self) -> usize {
        self.draws.len() + self.interpolated.len() + self.paged_draws.len()
    }

    pub fn is_empty(&self) -> bool {
        self.draws.is_empty() && self.interpolated.is_empty() && self.paged_draws.is_empty()
    }

    pub fn flush(&mut self, canvas: &mut Canvas, atlas: &SpriteAtlas) {
        self.flush_with_alpha(canvas, atlas, 1.0);
    }

    pub fn flush_paged(&mut self, canvas: &mut Canvas, atlas: &PagedSpriteAtlas) {
        self.flush_paged_with_alpha(canvas, atlas, 1.0);
    }

    fn collect_sorted_draws(&self, alpha: f32) -> Vec<(usize, SpriteDraw)> {
        let mut items: Vec<(usize, SpriteDraw)> = Vec::with_capacity(self.len());
        for draw in &self.draws {
            items.push((0, *draw));
        }
        for paged in &self.paged_draws {
            items.push((paged.page_index, paged.draw));
        }
        for draw in &self.interpolated {
            let snap = draw.previous.lerp(draw.current, alpha);
            items.push((
                0,
                SpriteDraw {
                    region: draw.region,
                    position: snap.position,
                    size: if draw.size.x > 0.0 || draw.size.y > 0.0 {
                        draw.size
                    } else {
                        draw.region.frame_size
                    },
                    pivot: draw.pivot,
                    scale: snap.scale,
                    rotation: snap.rotation,
                    tint: snap.color,
                    flip: draw.flip,
                    z: draw.z,
                    order: draw.order,
                },
            ));
        }

        match self.controls.sort {
            SortMode::Deferred => {}
            SortMode::ZOrder => {
                items.sort_by(|a, b| a.1.z.total_cmp(&b.1.z).then(a.1.order.cmp(&b.1.order)))
            }
            SortMode::Texture => items.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.1.z.total_cmp(&b.1.z))
                    .then_with(|| a.1.order.cmp(&b.1.order))
            }),
            SortMode::BackToFront => {
                items.sort_by(|a, b| b.1.z.total_cmp(&a.1.z).then(a.1.order.cmp(&b.1.order)))
            }
        }
        items
    }

    /// Flushes draws against a single-page atlas. `alpha` interpolates previous->current snapshots.
    pub fn flush_with_alpha(&mut self, canvas: &mut Canvas, atlas: &SpriteAtlas, alpha: f32) {
        let items = self.collect_sorted_draws(alpha);
        let max = self.controls.max_quads_per_run.max(1);
        let mut emitted = 0usize;
        for (_, draw) in items {
            if emitted >= max && self.controls.max_quads_per_run != usize::MAX {
                break;
            }
            if emit_sprite_draw(canvas, atlas.image(), &draw) {
                emitted += 1;
            }
        }
        self.clear();
    }

    /// Flushes draws against a multi-page atlas using `SpriteBatch2D` run grouping.
    pub fn flush_paged_with_alpha(
        &mut self,
        canvas: &mut Canvas,
        atlas: &PagedSpriteAtlas,
        alpha: f32,
    ) {
        let items = self.collect_sorted_draws(alpha);
        let mut low = SpriteBatch2D::with_controls(self.controls);
        let mut valid_draws: Vec<(usize, SpriteDraw)> = Vec::with_capacity(items.len());
        for (page_index, draw) in items {
            let dst = draw.destination_rect();
            if dst.is_empty() || atlas.page(page_index).is_none() {
                continue;
            }
            let local_idx = valid_draws.len() as u32;
            valid_draws.push((page_index, draw));
            low.push(BatchItem {
                texture: BatchTexture::for_page(1, page_index),
                source: draw.source_rect(),
                destination: dst,
                color: draw.tint,
                rotation: draw.rotation,
                pivot: draw.pivot,
                z: draw.z,
                order: local_idx,
            });
        }
        low.prepare();
        for run in low.runs() {
            let page_index = run.texture.id.saturating_sub(1) as usize;
            let Some(image) = atlas.page(page_index) else {
                continue;
            };
            for item in low.run_items(run) {
                if let Some((_, draw)) = valid_draws.get(item.order as usize) {
                    emit_sprite_draw(canvas, image, draw);
                }
            }
        }
        self.clear();
    }

    /// Draws a nine-slice using atlas texels as source.
    pub fn draw_nine_slice(
        canvas: &mut Canvas,
        atlas: &SpriteAtlas,
        region: AtlasRegion,
        destination: Rect,
        border: Insets,
        tint: Color,
    ) {
        let source = Rect::new(
            region.position.x,
            region.position.y,
            region.size.x,
            region.size.y,
        );
        canvas.nine_slice(atlas.image(), source, destination, border, tint);
    }

    /// Draws a nine-slice using a multi-page atlas texel region as source.
    pub fn draw_paged_nine_slice(
        canvas: &mut Canvas,
        atlas: &PagedSpriteAtlas,
        paged: PagedRegion,
        destination: Rect,
        border: Insets,
        tint: Color,
    ) {
        let Some(image) = atlas.page(paged.page_index) else {
            return;
        };
        let source = Rect::new(
            paged.region.position.x,
            paged.region.position.y,
            paged.region.size.x,
            paged.region.size.y,
        );
        canvas.nine_slice(image, source, destination, border, tint);
    }
}

fn emit_sprite_draw(canvas: &mut Canvas, image: &GpuImage, draw: &SpriteDraw) -> bool {
    let dst = draw.destination_rect();
    if dst.is_empty() {
        return false;
    }
    let src = draw.source_rect();
    if draw.rotation.abs() > 0.0001 {
        canvas.transformed(
            glam::Affine2::from_angle_translation(draw.rotation, draw.position),
            |c| {
                let local = Rect::new(
                    dst.x - draw.position.x,
                    dst.y - draw.position.y,
                    dst.width,
                    dst.height,
                );
                c.sprite(image, src, local, draw.tint);
            },
        );
    } else {
        canvas.sprite(image, src, dst, draw.tint);
    }
    true
}

pub fn nine_slice_insets(nine: NineSlice) -> Insets {
    Insets::new(nine.left, nine.top, nine.right, nine.bottom)
}
