//! BMFont (`.fnt` text descriptor + callback-loaded atlas pages) importer, text layout,
//! kerning, metrics, and WebGPU [`Canvas`] glyph drawing.
//!
//! Mirrors C# `Horizon.Rendering.Text.BMFontImporter` and `CharDefinition`, compatible with
//! bundled repo bitmap fonts such as `klaxon_mono.fnt` and `vcr_mono.fnt` while keeping
//! page image loading callback-driven for both native and `wasm32-unknown-unknown`.

use std::collections::HashMap;

use glam::Vec2;
use thiserror::Error;

use crate::{Canvas, Color, Image, Rect};

#[derive(Debug, Error)]
pub enum BitmapFontError {
    #[error("BMFont parse error: {0}")]
    Parse(String),
    #[error("BMFont contains no glyph definitions")]
    Empty,
    #[error("BMFont page {page} ('{file}') could not be loaded: {reason}")]
    MissingPage {
        page: u32,
        file: String,
        reason: String,
    },
    #[error("image error building font atlas: {0}")]
    Image(#[from] crate::ImageError),
}

/// Metadata parsed from the `info` header of an AngleCode `.fnt` asset.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BitmapFontInfo {
    pub face: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub padding: [i32; 4],
    pub spacing: [i32; 2],
}

/// Declared texture page entry (`page id=N file="..."`) inside a `.fnt` asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitmapFontPage {
    pub id: u32,
    pub file: String,
}

/// Single glyph entry from a `.fnt` file (`CharDefinition` equivalent).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BitmapGlyph {
    pub id: char,
    /// Top-left position in texels inside the source atlas page.
    pub position: Vec2,
    /// Source dimensions in texels inside the atlas page.
    pub texel_size: Vec2,
    /// Rendered quad size in logical pixels at native font scale.
    pub size: Vec2,
    /// Pen offset `(xoffset, yoffset)` in logical pixels at native font scale.
    pub offset: Vec2,
    /// Horizontal cursor advance in logical pixels at native font scale.
    pub x_advance: f32,
    /// Page index in [`BitmapFont::pages`].
    pub page: u32,
    /// Channel bitmask (`1=B`, `2=G`, `4=R`, `8=A`, `15=RGBA`).
    pub channel: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedBitmapGlyph {
    pub ch: char,
    pub glyph: BitmapGlyph,
    pub dest: Rect,
    pub source: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BitmapTextLayout {
    pub size: Vec2,
    pub line_count: usize,
    pub glyphs: Vec<PositionedBitmapGlyph>,
}

/// Parsed BMFont asset with kerning pairs, metrics, layout, and optional attached page images.
#[derive(Clone, Debug)]
pub struct BitmapFont {
    pub info: BitmapFontInfo,
    pub line_height: f32,
    pub base: f32,
    pub scale_w: u32,
    pub scale_h: u32,
    page_files: Vec<BitmapFontPage>,
    pages: Vec<Option<Image>>,
    pub glyphs: HashMap<char, BitmapGlyph>,
    pub kerning: HashMap<(char, char), f32>,
    fallback_advance: f32,
}

impl BitmapFont {
    /// Parses AngleCode text `.fnt` metadata without loading texture pages yet.
    pub fn parse_fnt(fnt_text: &str) -> Result<Self, BitmapFontError> {
        let mut info = BitmapFontInfo::default();
        let mut line_height = 0.0f32;
        let mut base = 0.0f32;
        let mut scale_w = 0u32;
        let mut scale_h = 0u32;
        let mut page_files = Vec::new();
        let mut glyphs = HashMap::new();
        let mut kerning = HashMap::new();
        let mut tallest = 0.0f32;

        for raw in fnt_text.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let Some((tag, rest)) = split_tag(line) else {
                continue;
            };
            match tag {
                "info" => {
                    for (k, v) in KeyValues::new(rest) {
                        match k {
                            "face" => info.face = v.to_owned(),
                            "size" => info.size = v.parse::<f32>().unwrap_or(0.0).abs(),
                            "bold" => info.bold = v == "1",
                            "italic" => info.italic = v == "1",
                            "padding" => info.padding = parse_quad_i32(v),
                            "spacing" => info.spacing = parse_pair_i32(v),
                            _ => {}
                        }
                    }
                }
                "common" => {
                    for (k, v) in KeyValues::new(rest) {
                        match k {
                            "lineHeight" => line_height = v.parse::<f32>().unwrap_or(0.0),
                            "base" => base = v.parse::<f32>().unwrap_or(0.0),
                            "scaleW" => scale_w = v.parse::<u32>().unwrap_or(0),
                            "scaleH" => scale_h = v.parse::<u32>().unwrap_or(0),
                            _ => {}
                        }
                    }
                }
                "page" => {
                    let mut id = page_files.len() as u32;
                    let mut file = String::new();
                    for (k, v) in KeyValues::new(rest) {
                        match k {
                            "id" => id = v.parse::<u32>().unwrap_or(id),
                            "file" => file = v.to_owned(),
                            _ => {}
                        }
                    }
                    if !file.is_empty() {
                        page_files.push(BitmapFontPage { id, file });
                    }
                }
                "char" => {
                    let Some(glyph) = parse_char_line(rest) else {
                        continue;
                    };
                    tallest = tallest.max(glyph.offset.y + glyph.size.y);
                    glyphs.insert(glyph.id, glyph);
                }
                "kerning" => {
                    let mut first: Option<char> = None;
                    let mut second: Option<char> = None;
                    let mut amount: f32 = 0.0;
                    for (k, v) in KeyValues::new(rest) {
                        match k {
                            "first" => first = v.parse::<u32>().ok().and_then(char::from_u32),
                            "second" => second = v.parse::<u32>().ok().and_then(char::from_u32),
                            "amount" => amount = v.parse::<f32>().unwrap_or(0.0),
                            _ => {}
                        }
                    }
                    if let (Some(a), Some(b)) = (first, second)
                        && amount != 0.0
                    {
                        kerning.insert((a, b), amount);
                    }
                }
                _ => {}
            }
        }

        if glyphs.is_empty() {
            return Err(BitmapFontError::Empty);
        }

        if line_height <= 0.0 {
            line_height = tallest.max(info.size).max(1.0);
        }
        // As the C# font: a font that does not say where its baseline is has it at the foot of the line, and a
        // baseline never sits below the line
        base = if base > 0.0 {
            base.min(line_height)
        } else {
            line_height
        };
        if info.size <= 0.0 {
            info.size = line_height;
        }

        let max_page = page_files
            .iter()
            .map(|p| p.id as usize + 1)
            .chain(glyphs.values().map(|g| g.page as usize + 1))
            .max()
            .unwrap_or(1);

        let fallback_advance = fallback_advance_of(&glyphs, line_height);

        Ok(Self {
            info,
            line_height,
            base,
            scale_w,
            scale_h,
            page_files,
            pages: vec![None; max_page],
            glyphs,
            kerning,
            fallback_advance,
        })
    }

    /// Parses a `.fnt` descriptor and loads every declared `page` via `load_page(filename)`.
    pub fn from_fnt_with_pages<E: std::fmt::Display>(
        fnt_text: &str,
        mut load_page: impl FnMut(&str) -> Result<Image, E>,
    ) -> Result<Self, BitmapFontError> {
        let mut font = Self::parse_fnt(fnt_text)?;
        let entries = font.page_files.clone();
        for page in entries {
            let img = load_page(&page.file).map_err(|err| BitmapFontError::MissingPage {
                page: page.id,
                file: page.file.clone(),
                reason: err.to_string(),
            })?;
            font.attach_page(page.id, img);
        }
        Ok(font)
    }

    /// Resolves and attaches a page texture after [`Self::parse_fnt`].
    pub fn attach_page(&mut self, page_id: u32, image: Image) {
        let idx = page_id as usize;
        if idx >= self.pages.len() {
            self.pages.resize_with(idx + 1, || None);
        }
        self.pages[idx] = Some(image);
    }

    #[must_use]
    pub fn page_files(&self) -> &[BitmapFontPage] {
        &self.page_files
    }

    #[must_use]
    pub fn page_image(&self, page_id: u32) -> Option<&Image> {
        self.pages.get(page_id as usize).and_then(Option::as_ref)
    }

    #[must_use]
    pub fn glyph(&self, ch: char) -> Option<&BitmapGlyph> {
        self.glyphs.get(&ch)
    }

    #[must_use]
    pub fn kerning_between(&self, first: char, second: char) -> f32 {
        self.kerning.get(&(first, second)).copied().unwrap_or(0.0)
    }

    /// Multiplier turning native glyph coordinates into `pixel_size` display pixels.
    #[must_use]
    pub fn scale_for_pixel_size(&self, pixel_size: f32) -> f32 {
        let denom = if self.info.size > 0.0 {
            self.info.size
        } else {
            self.line_height.max(1.0)
        };
        (pixel_size / denom).max(0.0)
    }

    /// Lays out `text` at `scale` (optional word-wrap at `max_width`).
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

    /// Lays out `text` scaled so `info.size` equals `pixel_size`.
    #[must_use]
    pub fn layout_text_px(
        &self,
        text: &str,
        pixel_size: f32,
        max_width: Option<f32>,
    ) -> BitmapTextLayout {
        self.layout_text(text, self.scale_for_pixel_size(pixel_size), max_width)
    }

    #[must_use]
    pub fn measure_text(&self, text: &str, scale: f32, max_width: Option<f32>) -> Vec2 {
        self.layout_text(text, scale, max_width).size
    }

    #[must_use]
    pub fn measure_text_px(&self, text: &str, pixel_size: f32, max_width: Option<f32>) -> Vec2 {
        self.layout_text_px(text, pixel_size, max_width).size
    }

    /// Draws `text` at `origin` with unit scale modifier `scale` into `canvas`.
    pub fn draw_text(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        color: Color,
    ) {
        self.draw_text_in(canvas, text, origin, scale, None, color);
    }

    /// Draws `text` with optional word wrap at `max_width` into `canvas`.
    pub fn draw_text_in(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        scale: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        let layout = self.layout_text(text, scale, max_width);
        self.draw_layout(canvas, &layout, origin, color);
    }

    /// Draws `text` scaled to `pixel_size` into `canvas`.
    pub fn draw_text_px(
        &self,
        canvas: &mut Canvas,
        text: &str,
        origin: Vec2,
        pixel_size: f32,
        max_width: Option<f32>,
        color: Color,
    ) {
        self.draw_text_in(
            canvas,
            text,
            origin,
            self.scale_for_pixel_size(pixel_size),
            max_width,
            color,
        );
    }

    /// Draws a precomputed [`BitmapTextLayout`] offset by `origin` into `canvas`.
    pub fn draw_layout(
        &self,
        canvas: &mut Canvas,
        layout: &BitmapTextLayout,
        origin: Vec2,
        color: Color,
    ) {
        for item in &layout.glyphs {
            if item.source.is_empty() || item.dest.is_empty() {
                continue;
            }
            let Some(page) = self.page_image(item.glyph.page) else {
                continue;
            };
            let dst = Rect::new(
                origin.x + item.dest.x,
                origin.y + item.dest.y,
                item.dest.width,
                item.dest.height,
            );
            canvas.sprite(page, item.source, dst, color);
        }
    }
}

/// How far a character moves the pen when the font has no glyph for it: the advance of a space, else of an
/// `n` (fonts are often exported without a space and any letter is a better guess than nothing), else half a
/// line. As C# `UIFont`.
pub(crate) fn fallback_advance_of(glyphs: &HashMap<char, BitmapGlyph>, line_height: f32) -> f32 {
    [' ', 'n']
        .into_iter()
        .find_map(|c| glyphs.get(&c).map(|g| g.x_advance).filter(|&a| a > 0.0))
        .unwrap_or(line_height * 0.5)
}

/// The glyph a character is drawn with. A character the font has none for is drawn as `?` where the font has
/// one, whitespace is not and only moves the pen by the fallback advance. As C# `UIFont.Resolve`.
pub(crate) fn resolve_glyph(glyphs: &HashMap<char, BitmapGlyph>, ch: char) -> Option<BitmapGlyph> {
    glyphs.get(&ch).copied().or_else(|| {
        (!ch.is_whitespace())
            .then(|| glyphs.get(&'?').copied())
            .flatten()
    })
}

/// Shared word-wrapping and kerning layout routine reused by [`BitmapFont`] and [`crate::DistanceFieldFont`].
pub(crate) fn layout_glyph_runs(
    text: &str,
    scale: f32,
    line_height: f32,
    fallback_advance: f32,
    max_width: Option<f32>,
    mut glyph_of: impl FnMut(char) -> Option<BitmapGlyph>,
    mut kern_of: impl FnMut(char, char) -> f32,
) -> BitmapTextLayout {
    if text.is_empty() || scale <= 0.0 || !scale.is_finite() {
        return BitmapTextLayout::default();
    }

    let scaled_line_h = line_height.max(1.0) * scale;
    let wrap_limit = max_width.filter(|w| w.is_finite() && *w > 0.0);
    let mut glyphs = Vec::with_capacity(text.len());
    let mut pen_x = 0.0f32;
    let mut pen_y = 0.0f32;
    let mut max_line_w = 0.0f32;
    let mut line_count = 1usize;
    let mut prev_char: Option<char> = None;

    for (idx, raw_line) in text.split('\n').enumerate() {
        if idx > 0 {
            pen_x = 0.0;
            pen_y += scaled_line_h;
            prev_char = None;
            line_count += 1;
        }
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if wrap_limit.is_none() {
            layout_single_segment(
                line,
                scale,
                fallback_advance,
                &mut pen_x,
                pen_y,
                &mut prev_char,
                &mut glyph_of,
                &mut kern_of,
                &mut glyphs,
            );
            max_line_w = max_line_w.max(pen_x);
        } else {
            let limit = wrap_limit.unwrap();
            let mut first_word = true;
            let mut after_wrap = false;
            for segment in split_words_preserving_spaces(line) {
                let seg_w = measure_segment(
                    segment,
                    scale,
                    fallback_advance,
                    if first_word { None } else { prev_char },
                    &mut glyph_of,
                    &mut kern_of,
                );
                let is_ws = segment.chars().all(char::is_whitespace);
                if !first_word && !is_ws && pen_x + seg_w > limit && pen_x > 0.0 {
                    max_line_w = max_line_w.max(pen_x);
                    pen_x = 0.0;
                    pen_y += scaled_line_h;
                    line_count += 1;
                    prev_char = None;
                    after_wrap = true;
                }
                if is_ws && after_wrap && pen_x == 0.0 {
                    first_word = false;
                    continue;
                }
                after_wrap = false;
                layout_single_segment(
                    segment,
                    scale,
                    fallback_advance,
                    &mut pen_x,
                    pen_y,
                    &mut prev_char,
                    &mut glyph_of,
                    &mut kern_of,
                    &mut glyphs,
                );
                max_line_w = max_line_w.max(pen_x);
                first_word = false;
            }
        }
    }

    let total_height = (line_count as f32) * scaled_line_h;

    BitmapTextLayout {
        size: Vec2::new(max_line_w, total_height),
        line_count,
        glyphs,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_single_segment(
    segment: &str,
    scale: f32,
    fallback_advance: f32,
    pen_x: &mut f32,
    pen_y: f32,
    prev_char: &mut Option<char>,
    glyph_of: &mut impl FnMut(char) -> Option<BitmapGlyph>,
    kern_of: &mut impl FnMut(char, char) -> f32,
    out: &mut Vec<PositionedBitmapGlyph>,
) {
    for ch in segment.chars() {
        if ch == '\t' {
            *pen_x += fallback_advance * 4.0 * scale;
            *prev_char = Some(' ');
            continue;
        }
        if let Some(prev) = *prev_char {
            *pen_x += kern_of(prev, ch) * scale;
        }
        if let Some(g) = glyph_of(ch) {
            let dest = Rect::new(
                *pen_x + g.offset.x * scale,
                pen_y + g.offset.y * scale,
                g.size.x * scale,
                g.size.y * scale,
            );
            let source = Rect::new(g.position.x, g.position.y, g.texel_size.x, g.texel_size.y);
            out.push(PositionedBitmapGlyph {
                ch,
                glyph: g,
                dest,
                source,
            });
            *pen_x += g.x_advance * scale;
        } else {
            *pen_x += fallback_advance * scale;
        }
        *prev_char = Some(ch);
    }
}

fn measure_segment(
    segment: &str,
    scale: f32,
    fallback_advance: f32,
    mut prev: Option<char>,
    glyph_of: &mut impl FnMut(char) -> Option<BitmapGlyph>,
    kern_of: &mut impl FnMut(char, char) -> f32,
) -> f32 {
    let mut w = 0.0f32;
    for ch in segment.chars() {
        if ch == '\t' {
            w += fallback_advance * 4.0 * scale;
            prev = Some(' ');
            continue;
        }
        if let Some(p) = prev {
            w += kern_of(p, ch) * scale;
        }
        w += glyph_of(ch).map_or(fallback_advance, |g| g.x_advance) * scale;
        prev = Some(ch);
    }
    w
}

fn split_words_preserving_spaces(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut prev_ws: Option<bool> = None;
    for (idx, ch) in line.char_indices() {
        let ws = ch.is_whitespace();
        if prev_ws.is_some_and(|p| p != ws) {
            out.push(&line[start..idx]);
            start = idx;
        }
        prev_ws = Some(ws);
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

fn parse_char_line(rest: &str) -> Option<BitmapGlyph> {
    let mut id: Option<char> = None;
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut width = 0.0f32;
    let mut height = 0.0f32;
    let mut x_offset = 0.0f32;
    let mut y_offset = 0.0f32;
    let mut x_advance = 0.0f32;
    let mut page = 0u32;
    let mut channel = 15u8;

    for (k, v) in KeyValues::new(rest) {
        match k {
            "id" => id = v.parse::<u32>().ok().and_then(char::from_u32),
            "x" => x = v.parse().unwrap_or(0.0),
            "y" => y = v.parse().unwrap_or(0.0),
            "width" => width = v.parse().unwrap_or(0.0),
            "height" => height = v.parse().unwrap_or(0.0),
            "xoffset" => x_offset = v.parse().unwrap_or(0.0),
            "yoffset" => y_offset = v.parse().unwrap_or(0.0),
            "xadvance" => x_advance = v.parse().unwrap_or(0.0),
            "page" => page = v.parse().unwrap_or(0),
            "chnl" => channel = v.parse().unwrap_or(15),
            _ => {}
        }
    }

    let id = id?;
    Some(BitmapGlyph {
        id,
        position: Vec2::new(x, y),
        texel_size: Vec2::new(width, height),
        size: Vec2::new(width, height),
        offset: Vec2::new(x_offset, y_offset),
        x_advance,
        page,
        channel,
    })
}

fn split_tag(line: &str) -> Option<(&str, &str)> {
    let end = line.find(char::is_whitespace).unwrap_or(line.len());
    let tag = &line[..end];
    let rest = line[end..].trim_start();
    (!tag.is_empty()).then_some((tag, rest))
}

struct KeyValues<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> KeyValues<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }
}

impl<'a> Iterator for KeyValues<'a> {
    type Item = (&'a str, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() && bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
        if self.pos >= bytes.len() {
            return None;
        }
        let eq = self.src[self.pos..].find('=')? + self.pos;
        let key = self.src[self.pos..eq].trim();
        let val_start = eq + 1;
        if val_start >= bytes.len() {
            self.pos = bytes.len();
            return Some((key, ""));
        }
        if bytes[val_start] == b'"' {
            let content_start = val_start + 1;
            let rel_end = self.src[content_start..].find('"')?;
            let val = &self.src[content_start..content_start + rel_end];
            self.pos = content_start + rel_end + 1;
            Some((key, val))
        } else {
            let rel_end = self.src[val_start..]
                .find(char::is_whitespace)
                .unwrap_or(self.src.len() - val_start);
            let val = &self.src[val_start..val_start + rel_end];
            self.pos = val_start + rel_end;
            Some((key, val))
        }
    }
}

fn parse_quad_i32(s: &str) -> [i32; 4] {
    let mut out = [0i32; 4];
    for (slot, part) in out.iter_mut().zip(s.split(',')) {
        *slot = part.trim().parse().unwrap_or(0);
    }
    out
}

fn parse_pair_i32(s: &str) -> [i32; 2] {
    let mut out = [0i32; 2];
    for (slot, part) in out.iter_mut().zip(s.split(',')) {
        *slot = part.trim().parse().unwrap_or(0);
    }
    out
}
