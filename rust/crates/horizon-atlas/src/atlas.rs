use glam::Vec2;

use crate::{Error, RgbaImage};

#[derive(Clone, Debug, PartialEq)]
pub struct AtlasImage {
    pub name: String,
    pub image: RgbaImage,
}

impl AtlasImage {
    pub fn new(name: impl Into<String>, image: RgbaImage) -> Self {
        Self {
            name: name.into(),
            image,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasRegion {
    /// Position of the kept pixels in the atlas page, in pixels.
    pub position: Vec2,
    /// Size of the kept pixels in the atlas page.
    pub size: Vec2,
    /// Offset of the kept pixels inside the original source frame.
    pub offset: Vec2,
    /// Original source frame size.
    pub frame_size: Vec2,
}

impl AtlasRegion {
    pub fn new(position: Vec2, size: Vec2) -> Self {
        Self {
            position,
            size,
            offset: Vec2::ZERO,
            frame_size: size,
        }
    }

    pub fn trimmed(&self) -> bool {
        self.offset != Vec2::ZERO || self.size != self.frame_size
    }

    pub fn uv_min(&self, atlas_width: u32, atlas_height: u32) -> Vec2 {
        Vec2::new(
            self.position.x / atlas_width as f32,
            self.position.y / atlas_height as f32,
        )
    }

    pub fn uv_max(&self, atlas_width: u32, atlas_height: u32) -> Vec2 {
        let max = self.position + self.size;
        Vec2::new(max.x / atlas_width as f32, max.y / atlas_height as f32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagedRegion {
    pub page_index: usize,
    pub region: AtlasRegion,
}

impl PagedRegion {
    pub const fn new(page_index: usize, region: AtlasRegion) -> Self {
        Self { page_index, region }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AtlasPlacement {
    pub name: String,
    pub region: AtlasRegion,
    pub page_index: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AtlasSourcePlacement {
    pub name: String,
    pub page_index: usize,
    pub region: AtlasRegion,
}

#[derive(Clone, Debug)]
pub struct AtlasPage {
    pub width: u32,
    pub height: u32,
    pub pixels: RgbaImage,
    pub placements: Vec<AtlasPlacement>,
}

impl AtlasPage {
    pub fn find(&self, name: &str) -> Option<PagedRegion> {
        self.placements
            .iter()
            .find(|p| p.name == name)
            .map(|p| PagedRegion::new(p.page_index, p.region))
    }

    pub fn placements_with_prefix(&self, prefix: &str) -> Vec<&AtlasPlacement> {
        self.placements
            .iter()
            .filter(|p| p.name.starts_with(prefix))
            .collect()
    }

    pub fn source_layout(&self) -> Vec<AtlasSourcePlacement> {
        self.placements
            .iter()
            .map(|p| AtlasSourcePlacement {
                name: p.name.clone(),
                page_index: p.page_index,
                region: p.region,
            })
            .collect()
    }
}

pub fn find_paged_region(pages: &[AtlasPage], name: &str) -> Option<PagedRegion> {
    pages.iter().find_map(|p| p.find(name))
}

/// Something run over the pixels of every part before it is placed, RGBA a byte each and the
/// rows one after the other with nothing between them (`TextureAtlas.Recolour`). A palette swap
/// of the same art is one of these.
#[derive(Clone)]
pub struct AtlasRecolour(std::sync::Arc<dyn Fn(&mut [u8]) + Send + Sync>);

impl std::fmt::Debug for AtlasRecolour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AtlasRecolour(..)")
    }
}

/// The name a part of an image goes by when nobody gives it one, `TextureAtlas.KeyFor`.
/// The same part asked for twice is only put in once under it.
pub fn key_for(
    image_path: &str,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    layer: Option<&str>,
) -> String {
    match layer {
        None => format!("{image_path}|{x},{y},{width},{height}"),
        Some(layer) => format!("{image_path}|{layer}|{x},{y},{width},{height}"),
    }
}

#[derive(Clone, Debug)]
pub struct AtlasBuilder {
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
    padding: u32,
    trim: bool,
    grow: bool,
    recolour: Option<AtlasRecolour>,
}

impl Default for AtlasBuilder {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 256,
            max_width: 16384,
            max_height: 16384,
            padding: 2,
            trim: false,
            grow: true,
            recolour: None,
        }
    }
}

impl AtlasBuilder {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            ..Self::default()
        }
    }

    pub fn padding(mut self, padding: u32) -> Self {
        self.padding = padding;
        self
    }

    pub fn trim(mut self, trim: bool) -> Self {
        self.trim = trim;
        self
    }

    pub fn max_width(mut self, max_width: u32) -> Self {
        self.max_width = max_width.max(1);
        self
    }

    pub fn max_height(mut self, max_height: u32) -> Self {
        self.max_height = max_height.max(1);
        self
    }

    pub fn grow(mut self, grow: bool) -> Self {
        self.grow = grow;
        self
    }

    /// Runs `recolour` over the (trimmed) pixels of every part before it goes into a page.
    pub fn recolour(mut self, recolour: impl Fn(&mut [u8]) + Send + Sync + 'static) -> Self {
        self.recolour = Some(AtlasRecolour(std::sync::Arc::new(recolour)));
        self
    }

    fn trimmed_bounds(&self, image: &RgbaImage) -> (u32, u32, u32, u32) {
        if self.trim {
            opaque_bounds(image).unwrap_or((0, 0, 1, 1))
        } else {
            (0, 0, image.width.max(1), image.height.max(1))
        }
    }

    fn sorted_indices(&self, images: &[AtlasImage]) -> Vec<usize> {
        let mut order: Vec<usize> = (0..images.len()).collect();
        order.sort_by(|&a, &b| {
            let (_, _, wa, ha) = self.trimmed_bounds(&images[a].image);
            let (_, _, wb, hb) = self.trimmed_bounds(&images[b].image);
            hb.cmp(&ha).then_with(|| wb.cmp(&wa))
        });
        order
    }

    fn pack_page(
        &self,
        images: &[AtlasImage],
        order: &[usize],
        page_index: usize,
        allow_spill: bool,
    ) -> Result<(AtlasPage, Vec<usize>), Error> {
        let mut page_width = self.width.max(1).min(self.max_width);
        let mut page_height = self.height.max(1).min(self.max_height);
        if self.grow && !allow_spill {
            for &idx in order {
                let (_, _, w, h) = self.trimmed_bounds(&images[idx].image);
                let needed_w = w.saturating_add(self.padding);
                let needed_h = h.saturating_add(self.padding);
                if page_width < needed_w {
                    page_width = (page_width * 2)
                        .min(self.max_width)
                        .max(needed_w.min(self.max_width));
                }
                if page_height < needed_h {
                    page_height = (page_height * 2)
                        .min(self.max_height)
                        .max(needed_h.min(self.max_height));
                }
            }
        }

        let mut skyline = vec![Segment {
            x: 0,
            y: 0,
            width: page_width,
        }];
        let mut placements: Vec<(usize, AtlasPlacement)> = Vec::new();
        let mut packed_pixels: Vec<PackedPixels> = Vec::new();
        let mut spilled = Vec::new();

        for &idx in order {
            let entry = &images[idx];
            let frame_w = entry.image.width;
            let frame_h = entry.image.height;
            let (left, top, w, h) = self.trimmed_bounds(&entry.image);

            match place_rect(
                &mut skyline,
                &mut page_width,
                &mut page_height,
                self.max_width,
                self.max_height,
                self.padding,
                self.grow,
                w,
                h,
            ) {
                Ok((x, y)) => {
                    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
                    for row in 0..h {
                        let src_start = (((top + row) * frame_w + left) * 4) as usize;
                        let dst_start = ((row * w) * 4) as usize;
                        let len = (w * 4) as usize;
                        pixels[dst_start..dst_start + len]
                            .copy_from_slice(&entry.image.pixels[src_start..src_start + len]);
                    }
                    if let Some(recolour) = &self.recolour {
                        (recolour.0)(&mut pixels);
                    }
                    placements.push((
                        idx,
                        AtlasPlacement {
                            name: entry.name.clone(),
                            region: AtlasRegion {
                                position: Vec2::new(x as f32, y as f32),
                                size: Vec2::new(w as f32, h as f32),
                                offset: Vec2::new(left as f32, top as f32),
                                frame_size: Vec2::new(frame_w as f32, frame_h as f32),
                            },
                            page_index,
                        },
                    ));
                    packed_pixels.push(PackedPixels {
                        x,
                        y,
                        width: w,
                        height: h,
                        pixels,
                    });
                }
                Err(err) => {
                    if !allow_spill {
                        return Err(err);
                    }
                    spilled.push(idx);
                }
            }
        }

        if placements.is_empty() && !order.is_empty() {
            return Err(Error::AtlasFull {
                width: page_width,
                height: page_height,
            });
        }

        // Back in the order the images were given, by index rather than by looking every name up.
        placements.sort_by_key(|(idx, _)| *idx);
        let placements: Vec<AtlasPlacement> = placements.into_iter().map(|(_, p)| p).collect();

        let mut page = RgbaImage::clear(page_width, page_height)?;
        for p in packed_pixels {
            for row in 0..p.height {
                let src_start = ((row * p.width) * 4) as usize;
                let dst_start = (((p.y + row) * page_width + p.x) * 4) as usize;
                let len = (p.width * 4) as usize;
                page.pixels[dst_start..dst_start + len]
                    .copy_from_slice(&p.pixels[src_start..src_start + len]);
            }
        }

        Ok((
            AtlasPage {
                width: page_width,
                height: page_height,
                pixels: page,
                placements,
            },
            spilled,
        ))
    }

    pub fn build_paged(&self, images: Vec<AtlasImage>) -> Result<Vec<AtlasPage>, Error> {
        let mut order = self.sorted_indices(&images);
        let mut pages = Vec::new();
        while !order.is_empty() {
            let (page, spilled) = self.pack_page(&images, &order, pages.len(), true)?;
            pages.push(page);
            order = spilled;
        }
        Ok(pages)
    }

    pub fn build(&self, images: Vec<AtlasImage>) -> Result<AtlasPage, Error> {
        let order = self.sorted_indices(&images);
        let (page, _) = self.pack_page(&images, &order, 0, false)?;
        Ok(page)
    }
}

#[derive(Clone, Debug)]
struct PackedPixels {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    x: u32,
    y: u32,
    width: u32,
}

fn place_rect(
    skyline: &mut Vec<Segment>,
    page_width: &mut u32,
    page_height: &mut u32,
    max_width: u32,
    max_height: u32,
    padding: u32,
    grow: bool,
    width: u32,
    height: u32,
) -> Result<(u32, u32), Error> {
    let padded_w = width.saturating_add(padding);
    let padded_h = height.saturating_add(padding);
    if padded_w > *page_width {
        if !grow || padded_w > max_width {
            return Err(Error::AtlasFull {
                width: *page_width,
                height: *page_height,
            });
        }
        let new_width = padded_w.next_power_of_two().min(max_width).max(padded_w);
        let extra = new_width - *page_width;
        if extra > 0 {
            let old_width = *page_width;
            *page_width = new_width;
            if let Some(last) = skyline.last_mut()
                && last.y == 0
            {
                last.width += extra;
            } else {
                skyline.push(Segment {
                    x: old_width,
                    y: 0,
                    width: extra,
                });
            }
        }
    }

    loop {
        if let Some((x, y)) = find_position(skyline, *page_width, *page_height, padded_w, padded_h)
        {
            raise_skyline(skyline, x, y + padded_h, padded_w);
            return Ok((x, y));
        }
        if !grow || *page_height >= max_height {
            return Err(Error::AtlasFull {
                width: *page_width,
                height: *page_height,
            });
        }
        let new_height = (*page_height * 2).min(max_height).max(*page_height + 1);
        if new_height == *page_height {
            return Err(Error::AtlasFull {
                width: *page_width,
                height: *page_height,
            });
        }
        *page_height = new_height;
    }
}

fn find_position(
    skyline: &[Segment],
    page_width: u32,
    page_height: u32,
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    let mut best: Option<(u32, u32)> = None;
    for i in 0..skyline.len() {
        let x = skyline[i].x;
        if x + width > page_width {
            break;
        }
        let mut y = 0u32;
        let mut covered = 0u32;
        let mut j = i;
        while j < skyline.len() && covered < width {
            y = y.max(skyline[j].y);
            covered += skyline[j].width;
            j += 1;
        }
        if covered < width {
            continue;
        }
        if y + height > page_height {
            continue;
        }
        match best {
            None => best = Some((x, y)),
            Some((_, best_y)) if y < best_y || (y == best_y && x < best.unwrap().0) => {
                best = Some((x, y))
            }
            _ => {}
        }
    }
    best
}

fn raise_skyline(skyline: &mut Vec<Segment>, x: u32, top: u32, width: u32) {
    let right = x + width;
    let mut new_segments: Vec<Segment> = Vec::with_capacity(skyline.len() + 2);
    let mut placed = false;
    for &seg in skyline.iter() {
        let seg_right = seg.x + seg.width;
        if seg_right <= x || seg.x >= right {
            if seg.x >= right && !placed {
                new_segments.push(Segment { x, y: top, width });
                placed = true;
            }
            new_segments.push(seg);
            continue;
        }
        if seg.x < x {
            new_segments.push(Segment {
                x: seg.x,
                y: seg.y,
                width: x - seg.x,
            });
        }
        if !placed {
            new_segments.push(Segment { x, y: top, width });
            placed = true;
        }
        if seg_right > right {
            new_segments.push(Segment {
                x: right,
                y: seg.y,
                width: seg_right - right,
            });
        }
    }
    if !placed {
        new_segments.push(Segment { x, y: top, width });
    }

    skyline.clear();
    for seg in new_segments {
        if let Some(last) = skyline.last_mut() {
            if last.y == seg.y && last.x + last.width == seg.x {
                last.width += seg.width;
                continue;
            }
        }
        skyline.push(seg);
    }
}

fn opaque_bounds(image: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let mut min_x = image.width;
    let mut min_y = image.height;
    let mut max_x: u32 = 0;
    let mut max_y: u32 = 0;
    let mut any = false;
    for y in 0..image.height {
        for x in 0..image.width {
            let idx = ((y * image.width + x) * 4 + 3) as usize;
            if image.pixels[idx] != 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    Some((min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}
