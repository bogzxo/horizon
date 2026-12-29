//! Signed distance field (`SDF`) and multi-channel signed distance field (`MSDF`)
//! bitmap font generation, sampling, layout, outline effects, and WebGPU [`Canvas`] rendering.
//!
//! Mirrors C# `Horizon.Rendering.Text.DistanceFieldFont`, kept cleanly separate from [`crate::Font`]
//! (FreeType/fontdue/rustybuzz outline text). Uses the Felzenszwalb–Huttenlocher parabolic
//! distance transform over BMFont glyph pages so the bitmap fonts of pixel-art skins
//! scale crisply without mipmap blur.

use std::collections::HashMap;
use std::sync::Mutex;

use glam::Vec2;

use crate::bitmap_font::{
    BitmapFont, BitmapFontError, BitmapGlyph, BitmapTextLayout, fallback_advance_of,
    layout_glyph_runs, resolve_glyph,
};
use crate::{Canvas, Color, Filter, Image, ImageError, Rect};

/// Default em size matching C# `DistanceFieldFont.DEFAULT_EM`.
pub const DEFAULT_EM: u32 = 96;
/// Rasterization em size matching C# `DistanceFieldFont.FIELD_EM`.
pub const FIELD_EM: u32 = 48;
/// Default edge spread in field texels (`DistanceFieldFont.SPREAD`).
pub const SPREAD: u32 = 6;

const MAX_BAKED_SCALES: usize = 4;

/// Distance encoding stored in a [`DistanceFieldFont`]'s atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FieldKind {
    /// Single-channel signed distance field (`128` on contour, `>128` inside, `<128` outside).
    Sdf,
    /// Multi-channel signed distance field (`RGB` channels decoded via `median(r, g, b)`).
    Msdf,
}

/// Signed/multi-channel distance field font with kerning, layout, CPU sampling, and [`Canvas`] drawing.
#[derive(Debug)]
pub struct DistanceFieldFont {
    kind: FieldKind,
    width: u32,
    height: u32,
    /// Single-channel `R8` field for [`FieldKind::Sdf`] or RGBA texels for [`FieldKind::Msdf`].
    field_texels: Vec<u8>,
    /// Raw GPU/Canvas image holding `[255, 255, 255, dist]` (SDF) or MSDF RGBA channels.
    raw_image: Image,
    pub glyphs: HashMap<char, BitmapGlyph>,
    pub kerning: HashMap<(char, char), f32>,
    pub line_height: f32,
    pub base: f32,
    pub em_size: u32,
    pub spread: f32,
    fallback_advance: f32,
    /// Quantized-scale crisp alpha atlases so unmodified `Canvas::sprite` draws sharp glyphs.
    baked_cache: Mutex<Vec<(u32, Image)>>,
}

impl Clone for DistanceFieldFont {
    fn clone(&self) -> Self {
        Self {
            kind: self.kind,
            width: self.width,
            height: self.height,
            field_texels: self.field_texels.clone(),
            raw_image: self.raw_image.clone(),
            glyphs: self.glyphs.clone(),
            kerning: self.kerning.clone(),
            line_height: self.line_height,
            base: self.base,
            em_size: self.em_size,
            spread: self.spread,
            fallback_advance: self.fallback_advance,
            baked_cache: Mutex::new(Vec::new()),
        }
    }
}

impl DistanceFieldFont {
    /// Builds an SDF font directly from a loaded [`BitmapFont`] page using the exact Euclidean transform.
    pub fn from_bitmap_font(bitmap: &BitmapFont, page_id: u32) -> Result<Self, BitmapFontError> {
        let Some(page_img) = bitmap.page_image(page_id) else {
            return Err(BitmapFontError::MissingPage {
                page: page_id,
                file: bitmap
                    .page_files()
                    .iter()
                    .find(|p| p.id == page_id)
                    .map(|p| p.file.clone())
                    .unwrap_or_default(),
                reason: "the page image isn't attached to the BitmapFont".into(),
            });
        };

        let mut width = page_img.width();
        let mut height = page_img.height();
        let rgba = page_img.rgba();
        let inside: Vec<bool> = rgba.chunks_exact(4).map(|px| px[3] > 127).collect();

        let mut spread_i = if bitmap.line_height > 0.0 {
            ((bitmap.line_height / 12.0) as u32).max(2)
        } else {
            SPREAD
        };
        let mut field = signed_distance_field(&inside, width, height, spread_i);
        let mut shrink = 1u32;
        if width > 1024 {
            let (hw, hh, halved) = halve_field(&field, width, height);
            width = hw;
            height = hh;
            field = halved;
            shrink = 2;
            spread_i = (spread_i / 2).max(1);
        }

        let inv_shrink = 1.0 / shrink as f32;
        let mut glyphs = HashMap::with_capacity(bitmap.glyphs.len());
        let mut tallest = 0.0f32;
        for (&ch, g) in &bitmap.glyphs {
            if g.page != page_id {
                continue;
            }
            let updated = BitmapGlyph {
                position: g.position * inv_shrink,
                texel_size: g.texel_size * inv_shrink,
                page: 0,
                ..*g
            };
            tallest = tallest.max(updated.offset.y + updated.size.y);
            glyphs.insert(ch, updated);
        }

        let line_height = if bitmap.line_height > 0.0 {
            bitmap.line_height
        } else {
            tallest.max(1.0)
        };
        let base = if bitmap.base > 0.0 {
            bitmap.base.min(line_height)
        } else {
            line_height
        };
        let em_size = if bitmap.info.size > 0.0 {
            bitmap.info.size.round() as u32
        } else {
            DEFAULT_EM
        };
        let spread = (spread_i * shrink) as f32;

        Self::from_sdf_bytes(
            width,
            height,
            field,
            glyphs,
            bitmap.kerning.clone(),
            line_height,
            base,
            em_size.max(8),
            spread,
        )
        .map_err(BitmapFontError::Image)
    }

    /// Creates a single-channel [`FieldKind::Sdf`] font from `R8` field texels (`width * height` bytes).
    #[allow(clippy::too_many_arguments)]
    pub fn from_sdf_bytes(
        width: u32,
        height: u32,
        field: Vec<u8>,
        glyphs: HashMap<char, BitmapGlyph>,
        kerning: HashMap<(char, char), f32>,
        line_height: f32,
        base: f32,
        em_size: u32,
        spread: f32,
    ) -> Result<Self, ImageError> {
        let expected = (width as usize).saturating_mul(height as usize);
        if width == 0 || height == 0 || field.len() != expected {
            return Err(ImageError::Dimensions(width, height));
        }

        let mut rgba = Vec::with_capacity(expected * 4);
        for &d in &field {
            rgba.extend_from_slice(&[255, 255, 255, d]);
        }
        let raw_image = Image::from_rgba(width, height, rgba, Filter::Linear)?;
        let fallback_advance = fallback_advance_of(&glyphs, line_height);

        Ok(Self {
            kind: FieldKind::Sdf,
            width,
            height,
            field_texels: field,
            raw_image,
            glyphs,
            kerning,
            line_height,
            base,
            em_size: em_size.max(8),
            spread: spread.max(1.0),
            fallback_advance,
            baked_cache: Mutex::new(Vec::new()),
        })
    }

    /// Creates a [`FieldKind::Msdf`] font backed by an existing RGB/RGBA multi-channel SDF atlas image.
    pub fn from_msdf_image(
        image: Image,
        glyphs: HashMap<char, BitmapGlyph>,
        kerning: HashMap<(char, char), f32>,
        line_height: f32,
        base: f32,
        em_size: u32,
        spread: f32,
    ) -> Self {
        let width = image.width();
        let height = image.height();
        let field_texels = image.rgba();
        let fallback_advance = fallback_advance_of(&glyphs, line_height);

        Self {
            kind: FieldKind::Msdf,
            width,
            height,
            field_texels,
            raw_image: image,
            glyphs,
            kerning,
            line_height,
            base,
            em_size: em_size.max(8),
            spread: spread.max(1.0),
            fallback_advance,
            baked_cache: Mutex::new(Vec::new()),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> FieldKind {
        self.kind
    }

    #[must_use]
    pub const fn atlas_dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Raw SDF (`R8` replicated into alpha) or MSDF (`RGBA`) [`Image`] ready for a GPU shader SDF pass.
    #[must_use]
    pub fn raw_field_image(&self) -> &Image {
        &self.raw_image
    }

    #[must_use]
    pub fn field_texels(&self) -> &[u8] {
        &self.field_texels
    }

    #[must_use]
    pub fn kerning_between(&self, first: char, second: char) -> f32 {
        self.kerning.get(&(first, second)).copied().unwrap_or(0.0)
    }

    #[must_use]
    pub fn scale_for_pixel_size(&self, pixel_size: f32) -> f32 {
        (pixel_size / self.em_size.max(1) as f32).max(0.0)
    }

    /// Bilinearly samples the signed distance at normalized texture coordinates `u, v` (`0.5` on edge).
    #[must_use]
    pub fn sample_distance(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 || self.field_texels.is_empty() {
            return 0.0;
        }
        let fx = u.clamp(0.0, 1.0) * (self.width - 1) as f32;
        let fy = v.clamp(0.0, 1.0) * (self.height - 1) as f32;
        let x0 = (fx.floor() as u32).min(self.width - 1);
        let y0 = (fy.floor() as u32).min(self.height - 1);
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;

        let d00 = self.sample_texel_distance(x0, y0);
        let d10 = self.sample_texel_distance(x1, y0);
        let d01 = self.sample_texel_distance(x0, y1);
        let d11 = self.sample_texel_distance(x1, y1);

        let top = d00 + (d10 - d00) * tx;
        let bot = d01 + (d11 - d01) * tx;
        top + (bot - top) * ty
    }

    /// Evaluates antialiased coverage `[0..1]` at `u, v` for a draw scale factor `scale`.
    #[must_use]
    pub fn sample_alpha(&self, u: f32, v: f32, scale: f32) -> f32 {
        let d = self.sample_distance(u, v);
        let px_range = (scale.max(0.01) * self.spread).max(0.5);
        let w = (0.5 / px_range).clamp(0.005, 0.45);
        smoothstep(0.5 - w, 0.5 + w, d)
    }

    /// Evaluates `(fill_alpha, outline_alpha)` at `u, v`, growing the outline outward by `outline_px`.
    #[must_use]
    pub fn sample_outline(&self, u: f32, v: f32, scale: f32, outline_px: f32) -> (f32, f32) {
        let d = self.sample_distance(u, v);
        let px_range = (scale.max(0.01) * self.spread).max(0.5);
        let w = (0.5 / px_range).clamp(0.005, 0.45);
        let fill = smoothstep(0.5 - w, 0.5 + w, d);
        let shift = (outline_px.max(0.0) / (2.0 * px_range)).clamp(0.0, 0.48);
        let outer_edge = (0.5 - shift).max(w);
        let outline = smoothstep(outer_edge - w, outer_edge + w, d);
        (fill, outline)
    }

    /// Materializes a thresholded crisp RGBA atlas (`[255, 255, 255, alpha]`) for `scale`
    /// so standard `Canvas::sprite` draws razor-sharp scaled glyphs without an SDF shader branch.
    pub fn bake_alpha_image(&self, scale: f32) -> Result<Image, ImageError> {
        let px_range = (scale.max(0.01) * self.spread).max(0.5);
        let w = (0.5 / px_range).clamp(0.005, 0.45);
        let lo = 0.5 - w;
        let hi = 0.5 + w;
        let total = (self.width as usize).saturating_mul(self.height as usize);
        let mut rgba = Vec::with_capacity(total * 4);
        for y in 0..self.height {
            for x in 0..self.width {
                let d = self.sample_texel_distance(x, y);
                let a = (smoothstep(lo, hi, d) * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba.extend_from_slice(&[255, 255, 255, a]);
            }
        }
        Image::from_rgba(self.width, self.height, rgba, Filter::Linear)
    }

    /// Lays out `text` using native metrics scaled by `scale` (optional word wrap at `max_width`).
    #[must_use]
    pub fn layout_text(&self, text: &str, scale: f32, max_width: Option<f32>) -> BitmapTextLayout {
        layout_glyph_runs(
            text,
            scale,
            self.line_height,
            self.fallback_advance,
            max_width,
            |ch| resolve_glyph(&self.glyphs, ch),
            |a, b| self.kerning_between(a, b),
        )
    }

    #[must_use]
    pub fn measure_text(&self, text: &str, scale: f32, max_width: Option<f32>) -> Vec2 {
        self.layout_text(text, scale, max_width).size
    }

    /// Draws crisp GPU SDF/MSDF glyphs through [`Canvas::sdf_sprite`] (uses `median` for MSDF,
    /// screen-space UV derivatives for arbitrary scale sharpness, and preserves `BlendMode` + sRGB).
    pub fn draw_text(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        self.draw_text_biased(canvas, text, origin, scale, max_width, color, 0.0);
    }

    /// Draws GPU SDF/MSDF text scaled so `em_size` equals `pixel_size`.
    pub fn draw_text_px(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        pixel_size: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        self.draw_text(
            canvas,
            text,
            origin,
            self.scale_for_pixel_size(pixel_size),
            max_width,
            color,
        );
    }

    /// Draws an offset shadow or GPU-biased concentric outline followed by crisp GPU SDF/MSDF fill glyphs.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_outlined(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        fill: Color,
        outline: Color,
        outline_offset: Vec2,
    ) {
        if outline.a > 0.0 {
            let bias = (0.5 / self.spread.max(1.0)).clamp(0.05, 0.35);
            self.draw_text_biased(
                canvas,
                text,
                origin + outline_offset,
                scale,
                max_width,
                outline,
                bias,
            );
        }
        self.draw_text(canvas, text, origin, scale, max_width, fill);
    }

    /// Draws GPU SDF/MSDF glyphs directly from [`Self::raw_field_image`] via [`Canvas::sdf_sprite`].
    pub fn draw_text_raw_field(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        self.draw_text_biased(canvas, text, origin, scale, max_width, color, 0.0);
    }

    /// CPU coverage fallback: draws thresholded glyphs via a bounded quantized-scale baked atlas.
    pub fn draw_text_cached(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        let layout = self.layout_text(text, scale, max_width);
        if layout.glyphs.is_empty() {
            return;
        }
        let Some(atlas) = self.cached_baked_image(scale) else {
            return;
        };
        for g in &layout.glyphs {
            if g.source.is_empty() || g.dest.is_empty() {
                continue;
            }
            let dst = Rect::new(
                origin.x + g.dest.x,
                origin.y + g.dest.y,
                g.dest.width,
                g.dest.height,
            );
            canvas.sprite(&atlas, g.source, dst, color);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_biased(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        color: Color,
        threshold_bias: f32,
    ) {
        let layout = self.layout_text(text, scale, max_width);
        let is_msdf = self.kind == FieldKind::Msdf;
        for g in &layout.glyphs {
            if g.source.is_empty() || g.dest.is_empty() {
                continue;
            }
            let dst = Rect::new(
                origin.x + g.dest.x,
                origin.y + g.dest.y,
                g.dest.width,
                g.dest.height,
            );
            canvas.sdf_sprite_with_bias(
                &self.raw_image,
                g.source,
                dst,
                color,
                self.spread,
                is_msdf,
                threshold_bias,
            );
        }
    }

    fn cached_baked_image(&self, scale: f32) -> Option<Image> {
        let key = ((scale.max(0.05) * 64.0).round() as u32).max(1);
        let mut cache = self.baked_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, img)) = cache.iter().find(|(k, _)| *k == key) {
            return Some(img.clone());
        }
        let baked = self.bake_alpha_image(key as f32 / 64.0).ok()?;
        if cache.len() >= MAX_BAKED_SCALES {
            cache.remove(0);
        }
        cache.push((key, baked.clone()));
        Some(baked)
    }

    #[inline]
    fn sample_texel_distance(&self, x: u32, y: u32) -> f32 {
        let idx = (y as usize) * (self.width as usize) + (x as usize);
        match self.kind {
            FieldKind::Sdf => self.field_texels[idx] as f32 / 255.0,
            FieldKind::Msdf => {
                let p = idx * 4;
                median(
                    self.field_texels[p] as f32 / 255.0,
                    self.field_texels[p + 1] as f32 / 255.0,
                    self.field_texels[p + 2] as f32 / 255.0,
                )
            }
        }
    }
}

/// Chlumsky multi-channel SDF median filter (`max(min(r, g), min(max(r, g), b))`).
#[inline]
#[must_use]
pub fn median(a: f32, b: f32, c: f32) -> f32 {
    a.min(b).max(a.max(b).min(c))
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1.0e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Computes an exact 2D signed distance field (`128` on contour, `[0..255]`) using the
/// Felzenszwalb & Huttenlocher squared Euclidean distance transform.
#[must_use]
pub fn signed_distance_field(inside: &[bool], width: u32, height: u32, spread: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let len = w.saturating_mul(h);
    if len == 0 || inside.len() != len {
        return Vec::new();
    }

    let to_ink = transform_2d(inside, w, h, true);
    let to_air = transform_2d(inside, w, h, false);
    let inv_spread = 128.0 / spread.max(1) as f32;

    let mut field = Vec::with_capacity(len);
    for i in 0..len {
        let distance = if inside[i] {
            -(to_air[i].sqrt() - 0.5)
        } else {
            to_ink[i].sqrt() - 0.5
        };
        let encoded = (128.0 - distance * inv_spread).round().clamp(0.0, 255.0) as u8;
        field.push(encoded);
    }
    field
}

/// Downsamples a single-channel field by 2x using 4-tap rounding average (`DistanceFieldFont.Halve`).
#[must_use]
pub fn halve_field(field: &[u8], width: u32, height: u32) -> (u32, u32, Vec<u8>) {
    let w_in = width as usize;
    let h_in = height as usize;
    if w_in == 0 || h_in == 0 || field.len() != w_in * h_in {
        return (0, 0, Vec::new());
    }
    let w = (w_in / 2).max(1);
    let h = (h_in / 2).max(1);
    let mut small = vec![0u8; w * h];
    for y in 0..h {
        let y0 = (2 * y).min(h_in - 1);
        let y1 = (2 * y + 1).min(h_in - 1);
        for x in 0..w {
            let x0 = (2 * x).min(w_in - 1);
            let x1 = (2 * x + 1).min(w_in - 1);
            let sum = field[y0 * w_in + x0] as u32
                + field[y0 * w_in + x1] as u32
                + field[y1 * w_in + x0] as u32
                + field[y1 * w_in + x1] as u32;
            small[y * w + x] = ((sum + 2) / 4) as u8;
        }
    }
    (w as u32, h as u32, small)
}

fn transform_2d(inside: &[bool], width: usize, height: usize, to_inside: bool) -> Vec<f32> {
    const FAR: f32 = 1.0e12;
    let mut f: Vec<f32> = inside
        .iter()
        .map(|&ins| if ins == to_inside { 0.0 } else { FAR })
        .collect();

    let longest = width.max(height);
    let mut line = vec![0.0f32; longest];
    let mut d = vec![0.0f32; longest];
    let mut v = vec![0usize; longest];
    let mut z = vec![0.0f32; longest + 1];

    for x in 0..width {
        for y in 0..height {
            line[y] = f[y * width + x];
        }
        envelope(
            &line[..height],
            height,
            &mut d[..height],
            &mut v[..height],
            &mut z[..=height],
        );
        for y in 0..height {
            f[y * width + x] = d[y];
        }
    }

    for y in 0..height {
        let row = y * width;
        line[..width].copy_from_slice(&f[row..row + width]);
        envelope(
            &line[..width],
            width,
            &mut d[..width],
            &mut v[..width],
            &mut z[..=width],
        );
        f[row..row + width].copy_from_slice(&d[..width]);
    }

    f
}

fn envelope(f: &[f32], n: usize, d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;

    for q in 1..n {
        let mut s;
        loop {
            let p = v[k];
            let qf = q as f32;
            let pf = p as f32;
            s = ((f[q] + qf * qf) - (f[p] + pf * pf)) / (2.0 * (qf - pf));
            if s > z[k] || k == 0 {
                break;
            }
            k -= 1;
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }

    k = 0;
    for q in 0..n {
        let qf = q as f32;
        while z[k + 1] < qf {
            k += 1;
        }
        let dx = qf - v[k] as f32;
        d[q] = dx * dx + f[v[k]];
    }
}
