//! Glyph outlines, metrics and coverage read from the font file when a glyph is first asked for.
//!
//! The flattening and the coverage accumulation are an altered, safe version of fontdue 0.9
//! (<https://github.com/mooman219/fontdue>), which keeps every glyph of a font flattened in memory for as long
//! as the font lives. This one keeps the character map and the metrics that were asked for, and flattens an
//! outline each time it is rasterized; the atlas keeps the picture, so that is once per size. The results are
//! byte for byte those of fontdue, which the tests at the end of this file check for the shipped fonts.
//!
//! fontdue is Copyright (c) 2019 Joe C (mooman219), under the MIT, Apache 2.0 or Zlib license. This software is
//! provided 'as-is', without any express or implied warranty. In no event will the authors be held liable for
//! any damages arising from the use of this software.
use super::{HashMap, Mutex, locked};
use horizon_core::OutlineStep;
use rustybuzz::ttf_parser::{
    self as ttf, GlyphId, OutlineBuilder, Tag,
    gsub::{SingleSubstitution, SubstitutionSubtable},
    opentype_layout::Coverage,
};

/// The size in pixels per em outlines are flattened for.
const FLATTEN_PX: f32 = 40.;
/// How far a flattened curve may be from the exact one, in pixels at [`FLATTEN_PX`].
const FLATTEN_ERROR: f32 = 3.;
/// Units per em of a font that the program made of outlines.
const DRAWN_UNITS: f32 = 1000.;

#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub(super) struct OutlineBounds {
    pub xmin: f32,
    pub ymin: f32,
    pub width: f32,
    pub height: f32,
}
/// Where a glyph's bitmap goes and how far the pen moves, in pixels.
#[derive(Copy, Clone, PartialEq, Debug, Default)]
pub(super) struct Metrics {
    pub xmin: i32,
    pub ymin: i32,
    pub width: usize,
    pub height: usize,
    pub advance_width: f32,
    pub bounds: OutlineBounds,
}
#[derive(Copy, Clone, PartialEq, Debug)]
pub(super) struct LineMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub new_line_size: f32,
}

/// What is known of a glyph without its outline, in font units.
#[derive(Copy, Clone, Default)]
struct GlyphBox {
    advance_width: f32,
    bounds: OutlineBounds,
}

/// The parts of a font file the engine reads often. The file itself is passed to the calls that need it.
pub(super) struct FontRaster {
    units_per_em: f32,
    line: LineMetrics,
    /// Sorted by character.
    chars: Box<[(char, u16)]>,
    /// One bit per glyph that a character or a substitution can produce. The others have no outline.
    reachable: Box<[u64]>,
    glyph_count: u16,
    boxes: Mutex<HashMap<u16, GlyphBox>>,
    /// The glyphs of a font that the program made of outlines, in em with y down. Empty for a font file.
    drawn: Box<[Box<[OutlineStep]>]>,
}

impl FontRaster {
    /// A font without a file and without characters, whose glyphs are `outlines`.
    pub fn of_outlines(outlines: Box<[Box<[OutlineStep]>]>) -> Self {
        let (ascent, descent) = (DRAWN_UNITS * 0.8, DRAWN_UNITS * -0.2);
        Self {
            units_per_em: DRAWN_UNITS,
            line: LineMetrics {
                ascent,
                descent,
                line_gap: 0.,
                new_line_size: ascent - descent,
            },
            chars: Box::default(),
            reachable: Box::default(),
            glyph_count: 0,
            boxes: Mutex::new(HashMap::new()),
            drawn: outlines,
        }
    }
    pub fn drawn(&self) -> &[Box<[OutlineStep]>] {
        &self.drawn
    }
    pub fn new(face: &ttf::Face) -> Result<Self, &'static str> {
        let glyph_count = face.number_of_glyphs();
        let mut reachable = Reachable {
            bits: vec![0u64; usize::from(glyph_count).div_ceil(64)],
            glyph_count,
            outside: false,
        };
        reachable.insert(0);
        let mut chars = Vec::new();
        if let Some(cmap) = face.tables().cmap {
            for subtable in cmap.subtables {
                subtable.codepoints(|codepoint| {
                    if let Some(glyph) = subtable.glyph_index(codepoint)
                        && glyph.0 != 0
                        && let Some(c) = char::from_u32(codepoint)
                    {
                        reachable.insert(glyph.0);
                        chars.push((c, glyph.0));
                    }
                });
            }
        }
        // The last subtable that has a character decides its glyph. The sort is stable, so of equal
        // characters the last stays last.
        chars.sort_by_key(|(c, _)| *c);
        chars.reverse();
        chars.dedup_by_key(|(c, _)| *c);
        chars.reverse();
        add_substitutes(face, &mut reachable);
        if reachable.outside {
            return Err("Attempted to map a codepoint out of bounds.");
        }
        let (ascent, descent, gap) = (
            i32::from(face.ascender()),
            i32::from(face.descender()),
            i32::from(face.line_gap()),
        );
        Ok(Self {
            units_per_em: f32::from(face.units_per_em()),
            line: LineMetrics {
                ascent: ascent as f32,
                descent: descent as f32,
                line_gap: gap as f32,
                new_line_size: (ascent - descent + gap) as f32,
            },
            chars: chars.into_boxed_slice(),
            reachable: reachable.bits.into_boxed_slice(),
            glyph_count,
            boxes: Mutex::new(HashMap::new()),
            drawn: Box::default(),
        })
    }
    /// The glyph of a character, 0 when the font has none.
    pub fn lookup_glyph_index(&self, c: char) -> u16 {
        self.chars
            .binary_search_by_key(&c, |(c, _)| *c)
            .map_or(0, |i| self.chars[i].1)
    }
    pub fn horizontal_line_metrics(&self, px: f32) -> LineMetrics {
        let scale = px / self.units_per_em;
        LineMetrics {
            ascent: self.line.ascent * scale,
            descent: self.line.descent * scale,
            line_gap: self.line.line_gap * scale,
            new_line_size: self.line.new_line_size * scale,
        }
    }
    pub fn metrics(&self, file: File, index: u16, px: f32) -> Metrics {
        let known = locked(&self.boxes).get(&index).copied();
        let glyph = known.unwrap_or_else(|| self.outline(file, index, 0.).0);
        place(&glyph, px / self.units_per_em).0
    }
    /// Coverage of each pixel, top row first. The outline leans to the right by `slant` per unit of height.
    pub fn rasterize(&self, file: File, index: u16, px: f32, slant: f32) -> (Metrics, Vec<u8>) {
        self.rasterize_wide(file, index, px, 1, slant)
    }
    /// Coverage of each third of a pixel, top row first.
    pub fn rasterize_subpixel(&self, file: File, index: u16, px: f32, slant: f32) -> (Metrics, Vec<u8>) {
        self.rasterize_wide(file, index, px, 3, slant)
    }
    fn rasterize_wide(&self, file: File, index: u16, px: f32, columns: usize, slant: f32) -> (Metrics, Vec<u8>) {
        if px <= 0. {
            return (Metrics::default(), Vec::new());
        }
        let (glyph, outline) = self.outline(file, index, slant);
        let scale = px / self.units_per_em;
        let (metrics, offset_x, offset_y) = place(&glyph, scale);
        let mut cells = Cells::new(metrics.width * columns, metrics.height);
        let scale_x = if columns == 1 { scale } else { scale * columns as f32 };
        cells.draw(&outline, [scale_x, scale], [offset_x, offset_y]);
        (metrics, cells.coverage())
    }
    fn outline(&self, file: File, index: u16, slant: f32) -> (GlyphBox, Outline) {
        let mut outline = Outline::new(self.units_per_em);
        let mut glyph = GlyphBox::default();
        if let Some(steps) = self.drawn.get(usize::from(index)) {
            walk(steps, &mut Slanted { outline: &mut outline, slant });
        }
        let reachable = index < self.glyph_count
            && self.reachable[usize::from(index) / 64] >> (index % 64) & 1 != 0;
        if reachable && let Ok(face) = ttf::Face::parse(file.bytes, file.index) {
            glyph.advance_width = face.glyph_hor_advance(GlyphId(index)).map_or(0., f32::from);
            if slant == 0. {
                face.outline_glyph(GlyphId(index), &mut outline);
            } else {
                let outline = &mut outline;
                face.outline_glyph(GlyphId(index), &mut Slanted { outline, slant });
            }
        }
        glyph.bounds = outline.finish();
        // The metrics are those of the upright glyph.
        if slant == 0. {
            locked(&self.boxes).insert(index, glyph);
        }
        (glyph, outline)
    }
}

/// Hands an outline in em with y down on in font units with y up. A contour that isn't closed is closed.
fn walk(steps: &[OutlineStep], outline: &mut Slanted) {
    let units = |p: glam::Vec2| (p.x * DRAWN_UNITS, -p.y * DRAWN_UNITS);
    for step in steps {
        match *step {
            OutlineStep::Move(to) => {
                outline.close();
                let (x, y) = units(to);
                outline.move_to(x, y);
            }
            OutlineStep::Line(to) => {
                let (x, y) = units(to);
                outline.line_to(x, y);
            }
            OutlineStep::Quad { control, to } => {
                let ((x1, y1), (x, y)) = (units(control), units(to));
                outline.quad_to(x1, y1, x, y);
            }
            OutlineStep::Cubic { from_control, to_control, to } => {
                let ((x1, y1), (x2, y2), (x, y)) = (units(from_control), units(to_control), units(to));
                outline.curve_to(x1, y1, x2, y2, x, y);
            }
            OutlineStep::Close => outline.close(),
        }
    }
    outline.close();
}

/// The font file a [`FontRaster`] was made from.
#[derive(Copy, Clone)]
pub(super) struct File<'a> {
    pub bytes: &'a [u8],
    pub index: u32,
}

struct Reachable {
    bits: Vec<u64>,
    glyph_count: u16,
    outside: bool,
}
impl Reachable {
    fn insert(&mut self, glyph: u16) {
        if glyph < self.glyph_count {
            self.bits[usize::from(glyph) / 64] |= 1 << (glyph % 64);
        } else {
            self.outside = true;
        }
    }
}

/// The glyphs a substitution table can put in place of others.
fn add_substitutes(face: &ttf::Face, reachable: &mut Reachable) {
    let Some(gsub) = face.tables().gsub else {
        return;
    };
    for lookup in gsub.lookups {
        for table in lookup.subtables.into_iter::<SubstitutionSubtable>() {
            match table {
                SubstitutionSubtable::Single(SingleSubstitution::Format1 { coverage, delta }) => {
                    let mut add = |glyph: u16| {
                        reachable.insert((i32::from(glyph) + i32::from(delta)) as u16);
                    };
                    match coverage {
                        Coverage::Format1 { glyphs } => glyphs.into_iter().for_each(|g| add(g.0)),
                        // The end is left out, as fontdue does.
                        Coverage::Format2 { records } => records
                            .into_iter()
                            .for_each(|r| (r.start.0..r.end.0).for_each(&mut add)),
                    }
                }
                SubstitutionSubtable::Single(SingleSubstitution::Format2 { substitutes, .. }) => {
                    substitutes.into_iter().for_each(|g| reachable.insert(g.0));
                }
                SubstitutionSubtable::Multiple(multiple) => {
                    for sequence in multiple.sequences {
                        sequence
                            .substitutes
                            .into_iter()
                            .for_each(|g| reachable.insert(g.0));
                    }
                }
                SubstitutionSubtable::Alternate(alternate) => {
                    for set in alternate.alternate_sets {
                        set.alternates.into_iter().for_each(|g| reachable.insert(g.0));
                    }
                }
                SubstitutionSubtable::Ligature(ligature) => {
                    for set in ligature.ligature_sets {
                        set.into_iter().for_each(|l| reachable.insert(l.glyph.0));
                    }
                }
                SubstitutionSubtable::ReverseChainSingle(chain) => {
                    chain.substitutes.into_iter().for_each(|g| reachable.insert(g.0));
                }
                _ => {}
            }
        }
    }
}

/// The pairs of the first horizontal subtable of the `kern` table, in font units.
pub(super) fn horizontal_kerns(face: &ttf::Face) -> Option<HashMap<(u16, u16), i16>> {
    let table = face.raw_face().table(Tag::from_bytes(b"kern"))?;
    let u16_at = |at: usize| Some(u16::from_be_bytes([*table.get(at)?, *table.get(at + 1)?]));
    let i16_at = |at: usize| u16_at(at).map(|v| v as i16);
    let u32_at = |at: usize| Some(u32::from(u16_at(at)?) << 16 | u32::from(u16_at(at + 2)?));
    let apple = match u16_at(0)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let (count, mut at) = if apple { (u32_at(4)?, 8) } else { (u32::from(u16_at(2)?), 4) };
    for _ in 0..count {
        let start = at;
        let (length, format, horizontal);
        if apple {
            length = u32_at(at)? as usize;
            horizontal = table.get(at + 4)? & 0x80 == 0;
            format = *table.get(at + 5)?;
            at += 8;
        } else {
            length = usize::from(u16_at(at + 2)?);
            format = *table.get(at + 4)?;
            horizontal = table.get(at + 5)? & 1 != 0;
            at += 6;
        }
        let mut pairs = HashMap::new();
        match (format, horizontal) {
            (0, true) => {
                let count = usize::from(u16_at(at)?);
                for pair in 0..count {
                    let at = at + 8 + pair * 6;
                    pairs.insert((u16_at(at)?, u16_at(at + 2)?), i16_at(at + 4)?);
                }
                return Some(pairs);
            }
            (3, true) => {
                let glyphs = u16_at(at)?;
                let values = usize::from(*table.get(at + 2)?);
                let (lefts, rights) = (*table.get(at + 3)?, *table.get(at + 4)?);
                let left_at = at + 6 + values * 2;
                let right_at = left_at + usize::from(glyphs);
                let index_at = right_at + usize::from(glyphs);
                let indices = usize::from(lefts) * usize::from(rights);
                table.get(at..index_at + indices)?;
                for left in 0..glyphs {
                    for right in 0..glyphs {
                        let l = table[left_at + usize::from(left)];
                        let r = table[right_at + usize::from(right)];
                        if l > lefts || r > rights {
                            continue;
                        }
                        let index = usize::from(l) * usize::from(rights) + usize::from(r);
                        if index >= indices {
                            return None;
                        }
                        let value = usize::from(table[index_at + index]);
                        if value >= values {
                            return None;
                        }
                        pairs.insert((left, right), i16_at(at + 6 + value * 2)?);
                    }
                }
                return Some(pairs);
            }
            (0 | 3, false) => {}
            _ => at = start + length,
        }
    }
    None
}

/// The bitmap a glyph needs at a scale, and where in it the outline starts.
fn place(glyph: &GlyphBox, scale: f32) -> (Metrics, f32, f32) {
    let bounds = OutlineBounds {
        xmin: glyph.bounds.xmin * scale,
        ymin: glyph.bounds.ymin * scale,
        width: glyph.bounds.width * scale,
        height: glyph.bounds.height * scale,
    };
    let mut offset_x = fract(bounds.xmin);
    let mut offset_y = fract(1. - fract(bounds.height) - fract(bounds.ymin));
    if offset_x.is_sign_negative() {
        offset_x += 1.;
    }
    if offset_y.is_sign_negative() {
        offset_y += 1.;
    }
    let metrics = Metrics {
        xmin: bounds.xmin.floor() as i32,
        ymin: bounds.ymin.floor() as i32,
        width: (bounds.width + offset_x).ceil() as i32 as usize,
        height: (bounds.height + offset_y).ceil() as i32 as usize,
        advance_width: scale * glyph.advance_width,
        bounds,
    };
    (metrics, offset_x, offset_y)
}
fn trunc(v: f32) -> f32 {
    v as i32 as f32
}
fn fract(v: f32) -> f32 {
    v - trunc(v)
}

#[derive(Copy, Clone, PartialEq, Default)]
struct Point {
    x: f32,
    y: f32,
}

/// An outline flattened to lines. Horizontal lines cover nothing and are left out.
struct Outline {
    vertical: Vec<(Point, Point)>,
    slanted: Vec<(Point, Point)>,
    /// xmin, xmax, ymin, ymax.
    extent: [f32; 4],
    start: Point,
    previous: Point,
    area: f32,
    /// Twice the area of the triangle a flattened piece of a curve may leave out.
    max_area: f32,
}
impl Outline {
    fn new(units_per_em: f32) -> Self {
        Self {
            vertical: Vec::new(),
            slanted: Vec::new(),
            extent: [f32::MAX, f32::MIN, f32::MAX, f32::MIN],
            start: Point::default(),
            previous: Point::default(),
            area: 0.,
            max_area: FLATTEN_ERROR * 2. * (units_per_em / FLATTEN_PX),
        }
    }
    fn push(&mut self, a: Point, b: Point) {
        if a.y.to_bits() == b.y.to_bits() {
            return;
        }
        self.area += (b.y - a.y) * (b.x + a.x);
        if a.x.to_bits() == b.x.to_bits() {
            self.vertical.push((a, b));
        } else {
            self.slanted.push((a, b));
        }
        for p in [a, b] {
            let [xmin, xmax, ymin, ymax] = &mut self.extent;
            if p.x < *xmin {
                *xmin = p.x;
            }
            if p.x > *xmax {
                *xmax = p.x;
            }
            if p.y < *ymin {
                *ymin = p.y;
            }
            if p.y > *ymax {
                *ymax = p.y;
            }
        }
    }
    fn curve(&mut self, end: Point, at: impl Fn(f32) -> Point) {
        let mut stack = vec![(self.previous, 0., end, 1.)];
        while let Some((a, ta, c, tc)) = stack.pop() {
            let tb = (ta + tc) * 0.5;
            let b = at(tb);
            let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            if area.abs() > self.max_area {
                stack.push((a, ta, b, tb));
                stack.push((b, tb, c, tc));
            } else {
                self.push(a, c);
            }
        }
        self.previous = end;
    }
    /// Move the lines to the top left corner, y down and turning one way, and give their extent.
    fn finish(&mut self) -> OutlineBounds {
        if self.vertical.is_empty() && self.slanted.is_empty() {
            return OutlineBounds::default();
        }
        let [xmin, xmax, ymin, ymax] = self.extent;
        let reverse = self.area > 0.;
        for (a, b) in self.vertical.iter_mut().chain(&mut self.slanted) {
            if reverse {
                std::mem::swap(a, b);
            }
            for p in [a, b] {
                p.x -= xmin;
                p.y = (p.y - ymax).abs();
            }
        }
        OutlineBounds {
            xmin,
            ymin,
            width: xmax - xmin,
            height: ymax - ymin,
        }
    }
}
/// Hands an outline on with every point moved to the right by its height above the baseline times `slant`. Curves stay
/// the curves of their moved points, so the glyph is as sharp as the upright one.
struct Slanted<'a> {
    outline: &'a mut Outline,
    slant: f32,
}
impl OutlineBuilder for Slanted<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.outline.move_to(x + self.slant * y, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.outline.line_to(x + self.slant * y, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.outline.quad_to(x1 + self.slant * y1, y1, x + self.slant * y, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let slant = self.slant;
        self.outline.curve_to(x1 + slant * y1, y1, x2 + slant * y2, y2, x + slant * y, y);
    }
    fn close(&mut self) {
        self.outline.close();
    }
}
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = Point { x, y };
        self.previous = self.start;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let next = Point { x, y };
        self.push(self.previous, next);
        self.previous = next;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p, end) = (self.previous, Point { x, y });
        self.curve(end, |t| {
            let tm = 1. - t;
            let (a, b, c) = (tm * tm, 2. * tm * t, t * t);
            Point {
                x: a * p.x + b * x1 + c * x,
                y: a * p.y + b * y1 + c * y,
            }
        });
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (p, end) = (self.previous, Point { x, y });
        self.curve(end, |t| {
            let tm = 1. - t;
            let (a, b) = (tm * tm * tm, 3. * (tm * tm) * t);
            let (c, d) = (3. * tm * (t * t), t * t * t);
            Point {
                x: a * p.x + b * x1 + c * x2 + d * x,
                y: a * p.y + b * y1 + c * y2 + d * y,
            }
        });
    }
    fn close(&mut self) {
        if self.start != self.previous {
            self.push(self.previous, self.start);
        }
        self.previous = self.start;
    }
}

/// Signed coverage changes along each row, summed up into a bitmap at the end.
struct Cells {
    w: usize,
    h: usize,
    cells: Vec<f32>,
}
/// A line in cells, with the cells it starts and ends in and the first borders it crosses.
struct Walk {
    a: Point,
    b: Point,
    first: [f32; 2],
    last: [f32; 2],
    target: [f32; 2],
}
impl Walk {
    fn new(a: Point, b: Point, scale: [f32; 2], offset: [f32; 2]) -> Self {
        // A line that goes down in x or y and starts or ends on a border belongs to the cell before it, which
        // is found by going to the next smaller number before the fraction is dropped.
        let cell = |v: f32, before: bool| trunc(f32::from_bits(v.to_bits().wrapping_sub(u32::from(before))));
        let to = |p: Point| Point {
            x: p.x * scale[0] + offset[0],
            y: p.y * scale[1] + offset[1],
        };
        let (from, end) = (to(a), to(b));
        let first = [cell(from.x, b.x < a.x), cell(from.y, b.y < a.y)];
        Self {
            first,
            last: [cell(end.x, b.x > a.x), cell(end.y, b.y > a.y)],
            target: [
                first[0] + if b.x >= a.x { 1. } else { 0. },
                first[1] + if b.y >= a.y { 1. } else { 0. },
            ],
            a: from,
            b: end,
        }
    }
}
impl Cells {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            cells: vec![0.; w * h + 3],
        }
    }
    fn draw(&mut self, outline: &Outline, scale: [f32; 2], offset: [f32; 2]) {
        for &(a, b) in &outline.vertical {
            self.vertical(&Walk::new(a, b, scale, offset));
        }
        let inverse = [1. / scale[0], 1. / scale[1]];
        for &(a, b) in &outline.slanted {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            // A narrow line can have become vertical when it was moved.
            let per_x = if dx == 0. { f32::MAX } else { 1. / dx };
            self.slanted(
                &Walk::new(a, b, scale, offset),
                [per_x * inverse[0], 1. / dy * inverse[1]],
                [dx * scale[0], dy * scale[1]],
            );
        }
    }
    fn add(&mut self, index: i32, height: f32, mid_x: f32) {
        let m = height * mid_x;
        let index = index as usize;
        if let Some([a, b]) = self.cells.get_mut(index..index.saturating_add(2)) {
            *a += height - m;
            *b += m;
        }
    }
    fn vertical(&mut self, line: &Walk) {
        let w = self.w as f32;
        let mut target_y = line.target[1];
        let step = 1f32.copysign(line.b.y - line.a.y);
        let mut y = line.a.y;
        let mut index = (line.first[0] + line.first[1] * w) as i32;
        let row = w.copysign(step) as i32;
        let mid_x = fract(line.a.x);
        for _ in 0..(line.first[1] - line.last[1]).abs() as i32 {
            self.add(index, y - target_y, mid_x);
            index += row;
            y = target_y;
            target_y += step;
        }
        self.add((line.last[0] + line.last[1] * w) as i32, y - line.b.y, mid_x);
    }
    fn slanted(&mut self, line: &Walk, [tdx, tdy]: [f32; 2], [dx, dy]: [f32; 2]) {
        let w = self.w as f32;
        let (a, b) = (line.a, line.b);
        let [mut target_x, mut target_y] = line.target;
        let (sx, sy) = (1f32.copysign(tdx), 1f32.copysign(tdy));
        let mut next_x = tdx * (target_x - a.x);
        let mut next_y = tdy * (target_y - a.y);
        let (tdx, tdy) = (tdx.abs(), tdy.abs());
        let mut at = a;
        let mut index = (line.first[0] + line.first[1] * w) as i32;
        let (column, row) = (sx as i32, w.copysign(sy) as i32);
        let borders = (line.first[0] - line.last[0]).abs() + (line.first[1] - line.last[1]).abs();
        for _ in 0..borders as i32 {
            let cell = index;
            let to;
            if next_x < next_y {
                to = Point {
                    x: target_x,
                    y: next_x * dy + a.y,
                };
                next_x += tdx;
                target_x += sx;
                index += column;
            } else {
                to = Point {
                    x: next_y * dx + a.x,
                    y: target_y,
                };
                next_y += tdy;
                target_y += sy;
                index += row;
            }
            self.add(cell, at.y - to.y, fract((at.x + to.x) / 2.));
            at = to;
        }
        self.add(
            (line.last[0] + line.last[1] * w) as i32,
            at.y - b.y,
            fract((at.x + b.x) / 2.),
        );
    }
    /// The running sums as bytes. fontdue adds four at a time with SSE, and rounding depends on the order of
    /// the additions, so this adds in the order fontdue has on the same processor.
    fn coverage(&self) -> Vec<u8> {
        let length = self.w * self.h;
        let byte = |sum: f32| (sum * 255.9).abs() as u8;
        let mut out = Vec::with_capacity(length.next_multiple_of(4));
        let mut sum = 0f32;
        if cfg!(any(target_arch = "x86", target_arch = "x86_64")) {
            for four in self.cells[..length.next_multiple_of(4)].chunks_exact(4) {
                let pairs = [four[0], four[1] + four[0], four[2] + four[1], four[3] + four[2]];
                let sums = [pairs[0], pairs[1], pairs[2] + pairs[0], pairs[3] + pairs[1]].map(|v| v + sum);
                out.extend(sums.map(byte));
                sum = sums[3];
            }
            out.truncate(length);
        } else {
            out.extend(self.cells[..length].iter().map(|cell| {
                sum += cell;
                (sum.abs() * 255.9).clamp(0., 255.) as u8
            }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: [(&str, &[u8]); 5] = [
        ("inter", include_bytes!("../../../../Horizon/Assets/fonts/inter/inter.ttf")),
        ("hack", include_bytes!("../../../../Horizon/Assets/fonts/hack/hack.ttf")),
        (
            "cascadia_mono",
            include_bytes!("../../../../Horizon/Assets/fonts/cascadia_mono/cascadia_mono.ttf"),
        ),
        ("codicon", include_bytes!("../../../../Horizon/Assets/fonts/codicons/codicon.ttf")),
        ("devicon", include_bytes!("../../../../Horizon/Assets/fonts/devicon/devicon.ttf")),
    ];

    fn same(name: &str, bytes: &[u8], sizes: &[f32], step: usize) {
        let theirs = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).unwrap();
        let face = ttf::Face::parse(bytes, 0).unwrap();
        let ours = FontRaster::new(&face).unwrap();
        let file = File { bytes, index: 0 };
        assert_eq!(ours.glyph_count, theirs.glyph_count(), "{name}");
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert_eq!(ours.lookup_glyph_index(c), theirs.lookup_glyph_index(c), "{name} {c:?}");
        }
        for &px in sizes {
            let (a, b) = (ours.horizontal_line_metrics(px), theirs.horizontal_line_metrics(px).unwrap());
            assert_eq!(
                [a.ascent, a.descent, a.line_gap, a.new_line_size],
                [b.ascent, b.descent, b.line_gap, b.new_line_size]
            );
            for index in (0..ours.glyph_count).step_by(step) {
                let check = |m: Metrics, t: fontdue::Metrics| {
                    assert_eq!(
                        (m.xmin, m.ymin, m.width, m.height, m.advance_width.to_bits()),
                        (t.xmin, t.ymin, t.width, t.height, t.advance_width.to_bits()),
                        "{name} glyph {index} at {px}"
                    );
                    assert_eq!(
                        [m.bounds.xmin, m.bounds.ymin, m.bounds.width, m.bounds.height],
                        [t.bounds.xmin, t.bounds.ymin, t.bounds.width, t.bounds.height]
                    );
                };
                check(ours.metrics(file, index, px), theirs.metrics_indexed(index, px));
                let (m, pixels) = ours.rasterize(file, index, px, 0.);
                let (t, expected) = theirs.rasterize_indexed(index, px);
                check(m, t);
                assert!(pixels == expected, "{name} glyph {index} at {px}: other coverage");
                let (m, cells) = ours.rasterize_subpixel(file, index, px, 0.);
                let (t, expected) = theirs.rasterize_indexed_subpixel(index, px);
                check(m, t);
                assert!(cells == expected, "{name} glyph {index} at {px}: other subpixel coverage");
            }
        }
    }

    #[test]
    fn every_glyph_of_the_shipped_fonts_is_the_one_fontdue_draws() {
        for (name, bytes) in FONTS {
            same(name, bytes, &[13.], 1);
            same(name, bytes, &[9.5, 11., 16., 21.3, 48.], 7);
            same(name, bytes, &[96., 0.7], 41);
        }
    }

    #[test]
    fn a_colour_emoji_font_is_read_the_same() {
        let Some(dir) = std::env::var_os("WINDIR") else {
            return;
        };
        let fonts = std::path::Path::new(&dir).join("Fonts");
        for file in ["seguiemj.ttf", "arial.ttf", "times.ttf", "consola.ttf"] {
            if let Ok(bytes) = std::fs::read(fonts.join(file)) {
                same(file, &bytes, &[17.], 13);
            }
        }
    }

    #[test]
    fn kerning_pairs_are_the_same() {
        for (name, bytes) in FONTS {
            let theirs = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).unwrap();
            let face = ttf::Face::parse(bytes, 0).unwrap();
            let ours = horizontal_kerns(&face);
            for left in 0..face.number_of_glyphs().min(400) {
                for right in 0..face.number_of_glyphs().min(400) {
                    let expected = theirs.horizontal_kern_indexed(left, right, theirs.units_per_em());
                    let pair = ours.as_ref().and_then(|k| k.get(&(left, right)));
                    assert_eq!(pair.map(|v| f32::from(*v)), expected, "{name}");
                }
            }
        }
    }
}
