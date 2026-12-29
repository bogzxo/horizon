//! Scalable text: shaping with OpenType kerning and ligatures, bidirectional
//! reordering, font fallback, wrapping, caret and selection metrics, and a
//! bounded glyph atlas shared by every font.

use crate::{Canvas, Color, Filter, Image, OutlineStep, Rect};
use glam::Vec2;
use horizon_core::shelf;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};
use unicode_bidi::{BidiInfo, Level};
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

/// Texels per atlas page edge.
const PAGE: u32 = 512;
/// Pages kept before the least recently used one is replaced.
const MAX_PAGES: usize = 8;
/// Glyphs are never rasterized above this many pixels per em, larger text is scaled.
const MAX_RASTER: f32 = 256.;
/// Horizontal glyph positions per device pixel (quarter-pixel phases matching C# `GlyphAtlas.PHASES`).
const PHASES: i32 = 4;
/// Text drawn larger than this many device pixels per em is drawn crisp from a distance field
/// instead of a coverage picture, the `GlyphAtlas.LARGEST` of the C# engine.
const LARGEST_BITMAP: f32 = 96.;
/// Above this pixel density, x-height hinting is skipped: up to 200 % display scaling stems are
/// still few enough pixels wide to need it.
const HINT_MAX_DENSITY: f32 = 2.0;
/// Above this display-pixel size (or below 1.0 factor), ClearType LCD falls back to grayscale.
const SUBPIXEL_MAX_PX: f32 = 72.0;
/// Above this pixel density, `TextSmoothing::Auto` falls back to grayscale.
const SUBPIXEL_MAX_DENSITY: f32 = 2.0;
/// A glyph of more pixels isn't drawn. It would push all others out of the pages.
const LARGEST_CUT: usize = 4 * (PAGE * PAGE) as usize;
const LAYOUT_CACHE_ENTRIES: usize = 1024;
const LAYOUT_CACHE_TEXT: usize = 2048;
const LAYOUT_TLS_INITIAL: usize = 64;
const LAYOUT_TLS_MAX: usize = 1024;
const LAYOUT_TLS_TEXT: usize = 256;
const MEASURE_CACHE_INITIAL: usize = 64;
const MEASURE_CACHE_MAX: usize = 512;
const MEASURE_CACHE_TEXT: usize = 128;

struct LayoutTlsSlot {
    key: u64,
    font_uid: u64,
    px_bits: u32,
    text: Box<str>,
    layout: Arc<TextLayout>,
}

struct MeasureSlot {
    key: u64,
    font_uid: u64,
    px_bits: u32,
    text: Box<str>,
    size: Vec2,
}

/// How many slots an entry can be in. Two texts whose keys fall together would take turns in a single one, and
/// be laid out again on every frame that shows both.
const CACHE_WAYS: usize = 4;

/// What was worked out lately, by key: groups of [`CACHE_WAYS`] slots, more of them as they fill up.
struct GrowCache<T> {
    slots: Vec<Option<T>>,
    /// Which slot of a full group is replaced next.
    turn: usize,
}

impl<T> Default for GrowCache<T> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            turn: 0,
        }
    }
}

impl<T> GrowCache<T> {
    /// The slots a key can be in. The low bits of the key alone hardly tell texts that differ in their first
    /// letters apart, so all of it is mixed in.
    fn group(&self, key: u64) -> Range<usize> {
        let mixed = (key ^ (key >> 29)).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
        let start = (mixed as usize) & (self.slots.len() - 1) & !(CACHE_WAYS - 1);
        start..start + CACHE_WAYS
    }

    fn get_slot(&self, key: u64, key_of: impl Fn(&T) -> u64) -> Option<&T> {
        if self.slots.is_empty() {
            return None;
        }
        self.slots[self.group(key)]
            .iter()
            .flatten()
            .find(|slot| key_of(slot) == key)
    }

    /// The slot of a key in its group: the one it has, else an empty one, else the one whose turn it is.
    fn place(&mut self, key: u64, entry: T, key_of: &impl Fn(&T) -> u64) {
        let group = self.group(key);
        let slots = &self.slots[group.clone()];
        let at = slots
            .iter()
            .position(|slot| slot.as_ref().is_some_and(|slot| key_of(slot) == key))
            .or_else(|| slots.iter().position(Option::is_none))
            .unwrap_or_else(|| {
                self.turn = self.turn.wrapping_add(1);
                self.turn % CACHE_WAYS
            });
        self.slots[group.start + at] = Some(entry);
    }

    fn insert(&mut self, key: u64, entry: T, initial: usize, max: usize, key_of: impl Fn(&T) -> u64) {
        if self.slots.is_empty() {
            self.slots.resize_with(initial, || None);
        }
        // A full group makes room by growing, which cuts every group in two, for as long as it may.
        while self.slots.len() < max
            && self.slots[self.group(key)]
                .iter()
                .all(|slot| slot.as_ref().is_some_and(|slot| key_of(slot) != key))
        {
            let new_len = (self.slots.len() * 2).min(max);
            let old = std::mem::replace(&mut self.slots, (0..new_len).map(|_| None).collect());
            for item in old.into_iter().flatten() {
                self.place(key_of(&item), item, &key_of);
            }
        }
        self.place(key, entry, &key_of);
    }
}

thread_local! {
    static LAYOUT_TLS_CACHE: std::cell::RefCell<GrowCache<LayoutTlsSlot>> =
        std::cell::RefCell::new(GrowCache::default());
    static MEASURE_CACHE: std::cell::RefCell<GrowCache<MeasureSlot>> =
        std::cell::RefCell::new(GrowCache::default());
    static TEXT_WORK: std::cell::Cell<TextWork> = const { std::cell::Cell::new(TextWork { asked: 0, shaped: 0, rastered: 0 }) };
}

/// What this thread did for text since it began, see [`Font::text_work`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextWork {
    /// How often a layout was asked for, also when it was there already.
    pub asked: u64,
    /// Layouts made anew, which is what costs time.
    pub shaped: u64,
    /// Glyphs whose image was made for the atlas.
    pub rastered: u64,
}

fn count_text(add: impl FnOnce(&mut TextWork)) {
    let mut work = TEXT_WORK.get();
    add(&mut work);
    TEXT_WORK.set(work);
}

fn measure_cache_key(font_uid: u64, px_bits: u32, text: &str) -> u64 {
    let mut h = font_uid.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (px_bits as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_1B3);
    }
    h
}

/// How text coverage is anti-aliased when rasterizing glyphs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextSmoothing {
    /// Query the OS (ClearType RGB/BGR on Windows below 1.5x density, grayscale otherwise).
    #[default]
    Auto,
    /// Force 5-tap LCD subpixel rendering (RGB stripe order) on axis-aligned 1:1 text.
    Subpixel,
    /// Force grayscale coverage anti-aliasing everywhere.
    Grayscale,
}

static TEXT_SMOOTHING: AtomicU32 = AtomicU32::new(0);
/// The font of the interface in place of the one that is shipped, and whether there is one, which nearly nobody has.
static OTHER_UI: RwLock<Option<Font>> = RwLock::new(None);
static HAS_OTHER_UI: AtomicBool = AtomicBool::new(false);
/// Set while the window presents to a translucent (acrylic/mica) surface: LCD text is two blended
/// passes over the backdrop, which only reads right over opaque pixels, so it is off there.
static TRANSLUCENT_SURFACE: AtomicU32 = AtomicU32::new(0);

#[cfg(target_os = "windows")]
fn system_lcd_order() -> u8 {
    // Workspace forbids `unsafe_code`, so default to Windows standard ClearType RGB order
    // (with optional `HORIZON_TEXT_SMOOTHING` env override or `Font::set_smoothing`).
    static ORDER: OnceLock<u8> = OnceLock::new();
    *ORDER.get_or_init(|| match std::env::var("HORIZON_TEXT_SMOOTHING").as_deref() {
        Ok("grayscale") | Ok("gray") | Ok("off") | Ok("0") => 0,
        Ok("bgr") => 2,
        _ => 1,
    })
}

#[cfg(not(target_os = "windows"))]
fn system_lcd_order() -> u8 {
    0
}

/// Whether text on a display that isn't scaled is drawn with the subpixels.
pub(crate) fn may_draw_subpixels() -> bool {
    active_lcd_order(1.0) != 0
}

/// Returns `0` for grayscale, `1` for RGB ClearType, `2` for BGR ClearType.
fn active_lcd_order(density: f32) -> u8 {
    if TRANSLUCENT_SURFACE.load(Ordering::Relaxed) != 0 {
        return 0;
    }
    match Font::smoothing() {
        TextSmoothing::Grayscale => 0,
        TextSmoothing::Subpixel => {
            if density <= SUBPIXEL_MAX_DENSITY {
                1
            } else {
                0
            }
        }
        TextSmoothing::Auto => {
            if density <= SUBPIXEL_MAX_DENSITY {
                system_lcd_order()
            } else {
                0
            }
        }
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------
// Options and results
// ---------------------------------------------------------------------------------------------

/// How text is cut into lines once it is wider than [`TextOptions::max_width`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TextWrap {
    /// One line per paragraph.
    None,
    /// Break where Unicode allows (UAX 14), a word wider than the box is cut where it runs out.
    #[default]
    Word,
    /// Break between any two clusters.
    Anywhere,
}

/// Where a line sits in the box, relative to the paragraph's direction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TextAlign {
    /// Left for left-to-right paragraphs, right for right-to-left ones.
    #[default]
    Start,
    Center,
    End,
}

/// The base direction of a paragraph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TextDirection {
    /// First strong character decides, left to right when there is none.
    #[default]
    Auto,
    Ltr,
    Rtl,
}

/// Which side of a line break an index at a wrap point belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Affinity {
    /// The start of the line that follows.
    #[default]
    Downstream,
    /// The end of the line that precedes.
    Upstream,
}

/// OpenType features a font shapes with. The default is what the font always did: ligatures,
/// contextual alternates and kerning on, discretionary ligatures off. An editor that wants one
/// glyph per character takes [`FontFeatures::plain`] through [`Font::with_features`], and turns
/// ligatures on for the code it shows with [`FontFeatures::ligated`]. This is the C#
/// `OpenTypeLigatureFeatures` (`Liga`, `Calt`, `Dlig`) plus kerning and free tags.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct FontFeatures {
    /// Standard ligatures, `liga` and `clig`: `fi`, `ffi`.
    pub ligatures: bool,
    /// Contextual alternates, `calt`: the programming ligatures of Cascadia such as `=>`.
    pub contextual: bool,
    /// Discretionary ligatures, `dlig`, off unless asked for.
    pub discretionary: bool,
    /// Pair kerning, `kern`.
    pub kerning: bool,
    /// Further features as a four byte tag and a value, applied after the flags above. The
    /// value 0 turns a feature off, 1 on, larger numbers pick an alternate.
    pub custom: Vec<([u8; 4], u32)>,
}
impl Default for FontFeatures {
    fn default() -> Self {
        Self::ligated()
    }
}
impl FontFeatures {
    /// Ligatures, contextual alternates and kerning on. What a [`Font`] does without being asked.
    pub fn ligated() -> Self {
        Self {
            ligatures: true,
            contextual: true,
            discretionary: false,
            kerning: true,
            custom: Vec::new(),
        }
    }
    /// One glyph per character: no ligatures of any kind. Kerning stays.
    pub fn plain() -> Self {
        Self {
            ligatures: false,
            contextual: false,
            ..Self::ligated()
        }
    }
    /// Whether any feature that can join characters into one glyph is on.
    pub fn joins_characters(&self) -> bool {
        self.ligatures
            || self.contextual
            || self.discretionary
            || self.custom.iter().any(|(tag, value)| {
                *value != 0 && matches!(tag, b"liga" | b"clig" | b"calt" | b"dlig")
            })
    }
    /// The features as the shaper takes them. Only what differs from the shaper's own defaults is
    /// listed, so the default features shape exactly as a call with no features does.
    fn buzz(&self) -> Vec<rustybuzz::Feature> {
        let mut out = Vec::new();
        let global = |tag: &[u8; 4], value: u32| rustybuzz::Feature {
            tag: rustybuzz::ttf_parser::Tag::from_bytes(tag),
            value,
            start: 0,
            end: u32::MAX,
        };
        if !self.ligatures {
            out.push(global(b"liga", 0));
            out.push(global(b"clig", 0));
        }
        if !self.contextual {
            out.push(global(b"calt", 0));
        }
        if self.discretionary {
            out.push(global(b"dlig", 1));
        }
        if !self.kerning {
            out.push(global(b"kern", 0));
        }
        for (tag, value) in &self.custom {
            out.push(global(tag, *value));
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TextOptions {
    /// Width of the box in logical pixels. Enables wrapping and gives alignment its container.
    pub max_width: Option<f32>,
    pub wrap: TextWrap,
    pub align: TextAlign,
    pub direction: TextDirection,
    /// Multiplier of the natural line height, the extra space is split above and below.
    pub line_spacing: f32,
    /// How far apart the tab stops are, in space characters of the primary font. A tab reaches to the next one.
    pub tab_width: f32,
}
impl Default for TextOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            wrap: TextWrap::Word,
            align: TextAlign::Start,
            direction: TextDirection::Auto,
            line_spacing: 1.,
            tab_width: 4.,
        }
    }
}
impl TextOptions {
    fn sanitized(mut self) -> Self {
        self.max_width = self.max_width.filter(|w| w.is_finite() && *w >= 0.);
        if !(self.line_spacing.is_finite() && self.line_spacing > 0.) {
            self.line_spacing = 1.;
        }
        if !(self.tab_width.is_finite() && self.tab_width >= 0.) {
            self.tab_width = 4.;
        }
        self
    }
    fn hash_into(&self, hasher: &mut impl Hasher) {
        self.max_width.map(f32::to_bits).hash(hasher);
        (self.wrap as u8).hash(hasher);
        (self.align as u8).hash(hasher);
        (self.direction as u8).hash(hasher);
        self.line_spacing.to_bits().hash(hasher);
        self.tab_width.to_bits().hash(hasher);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PositionedGlyph {
    pub index: u16,
    /// Start byte of the glyph's cluster in the original UTF-8 string.
    pub cluster: usize,
    pub baseline: Vec2,
    pub advance: f32,
    /// Face of the font chain the glyph comes from, 0 is the primary font.
    pub font: u16,
    pub line: u32,
    /// Whether the glyph belongs to a right-to-left run.
    pub rtl: bool,
}

/// One laid out line.
#[derive(Clone, Debug, PartialEq)]
pub struct LineMetrics {
    /// Source bytes of the line, without its newline.
    pub range: Range<usize>,
    /// Indices into [`TextLayout::glyphs`], in visual order.
    pub glyphs: Range<usize>,
    /// Indices into [`TextLayout::clusters`], in logical order.
    pub clusters: Range<usize>,
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
    /// Left edge of the line's ink box, after alignment.
    pub x: f32,
    /// Width of the line without its trailing whitespace.
    pub width: f32,
    pub rtl: bool,
}

/// A caret stop of the layout: one user perceived character (grapheme cluster). A ligature
/// is split between the characters it replaces by the widths those characters have on their
/// own in the face, so a caret in `fi` or `->` sits where its letters would be.
#[derive(Clone, Debug, PartialEq)]
pub struct ClusterMetrics {
    pub range: Range<usize>,
    pub line: usize,
    pub x: f32,
    pub width: f32,
    pub rtl: bool,
    /// Whether the stop is one of several that share one glyph, the part of a ligature.
    pub ligature: bool,
    /// The bytes of every stop that shares this stop's glyph, a ligature as a whole. The same
    /// as `range` when the stop is alone.
    pub joined: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Caret {
    /// Horizontal position and top of the line.
    pub position: Vec2,
    pub height: f32,
    pub line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    pub affinity: Affinity,
}

#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    pub size: Vec2,
    pub glyphs: Vec<PositionedGlyph>,
    pub line_height: f32,
    pub lines: Vec<LineMetrics>,
    pub clusters: Vec<ClusterMetrics>,
    /// Length in bytes of the laid out text.
    pub text_len: usize,
    /// Whether the first paragraph runs right to left.
    pub rtl: bool,
}

impl TextLayout {
    /// The line that holds a byte index. At a wrap point the line that follows, unless upstream.
    pub fn line_of(&self, index: usize, affinity: Affinity) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let index = index.min(self.text_len);
        let mut line = self
            .lines
            .partition_point(|l| l.range.start <= index)
            .saturating_sub(1);
        if affinity == Affinity::Upstream
            && line > 0
            && self.lines[line].range.start == index
            && self.lines[line - 1].range.end == index
            && !self.lines[line - 1].range.is_empty()
        {
            line -= 1;
        }
        line
    }
    fn line_clusters(&self, line: usize) -> &[ClusterMetrics] {
        &self.clusters[self.lines[line].clusters.clone()]
    }
    /// Where a caret at a byte index is drawn. Indices inside a cluster snap to its start.
    pub fn caret(&self, index: usize) -> Caret {
        self.caret_at(index, Affinity::Downstream)
    }
    pub fn caret_at(&self, index: usize, affinity: Affinity) -> Caret {
        if self.lines.is_empty() {
            return Caret {
                position: Vec2::ZERO,
                height: self.line_height,
                line: 0,
            };
        }
        let index = index.min(self.text_len);
        let l = self.line_of(index, affinity);
        let line = &self.lines[l];
        let cl = self.line_clusters(l);
        let p = cl.partition_point(|c| c.range.start <= index);
        // Upstream at the start of a stop is the far edge of the stop before it, which is not
        // where the start of this one is where the directions of two runs meet.
        let before = match p.checked_sub(1).map(|i| &cl[i]) {
            Some(c) if affinity == Affinity::Upstream && c.range.start == index && p >= 2 => {
                cl.get(p - 2).filter(|b| b.range.end == index)
            }
            _ => None,
        };
        let x = match before.or(p.checked_sub(1).map(|i| &cl[i])) {
            Some(c) if before.is_none() && index < c.range.end => {
                if c.rtl {
                    c.x + c.width
                } else {
                    c.x
                }
            }
            Some(c) => {
                if c.rtl {
                    c.x
                } else {
                    c.x + c.width
                }
            }
            None if line.rtl => line.x + line.width,
            None => line.x,
        };
        Caret {
            position: Vec2::new(x, line.top),
            height: line.height,
            line: l,
        }
    }
    /// The line a vertical offset falls on, the first above the layout and the last below it.
    pub fn line_at_y(&self, y: f32) -> usize {
        if self.lines.is_empty() || y <= 0. {
            return 0;
        }
        self.lines.partition_point(|l| l.top <= y).saturating_sub(1)
    }
    /// The nearest caret stop to a point in layout space.
    pub fn hit(&self, point: Vec2) -> Hit {
        self.hit_on_line(self.line_at_y(point.y), point.x)
    }
    /// The nearest caret stop to a horizontal offset on one line, the same stop [`TextLayout::hit`]
    /// finds for any point on that line. The affinity tells the two places apart that one index
    /// has where a wrap or the meeting of two directions makes it: the end of the line before
    /// or the start of the stop after.
    pub fn hit_on_line(&self, line: usize, x: f32) -> Hit {
        let none = Hit {
            index: 0,
            affinity: Affinity::Downstream,
        };
        let Some(metrics) = self.lines.get(line) else {
            return none;
        };
        let clusters = self.line_clusters(line);
        let distance = |c: &ClusterMetrics| {
            if x < c.x {
                c.x - x
            } else if x > c.x + c.width {
                x - (c.x + c.width)
            } else {
                0.
            }
        };
        let Some((at, c)) = clusters
            .iter()
            .enumerate()
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
        else {
            return Hit {
                index: metrics.range.start,
                ..none
            };
        };
        let left = x < c.x + c.width / 2.;
        let end = left == c.rtl;
        let index = if end { c.range.end } else { c.range.start };
        let wrapped = line + 1 < self.lines.len()
            && index == metrics.range.end
            && self.lines[line + 1].range.start == index;
        // The far edge of a stop that another stop follows in the text, but not on screen.
        let seam = end
            && clusters
                .iter()
                .skip(at + 1)
                .find(|n| n.range.start == index)
                .is_some_and(|n| (Self::leading_edge(n) - Self::trailing_edge(c)).abs() > 0.01);
        Hit {
            index,
            affinity: if wrapped || seam {
                Affinity::Upstream
            } else {
                Affinity::Downstream
            },
        }
    }
    fn leading_edge(c: &ClusterMetrics) -> f32 {
        if c.rtl { c.x + c.width } else { c.x }
    }
    fn trailing_edge(c: &ClusterMetrics) -> f32 {
        if c.rtl { c.x } else { c.x + c.width }
    }
    /// Horizontal offset of the caret at a byte index on its line. For an index that two places
    /// share (see [`Affinity`]) the one the affinity names. Indices inside a stop snap to its
    /// start, and [`TextLayout::snap_to_boundary`] says where that is.
    pub fn x_at(&self, index: usize, affinity: Affinity) -> f32 {
        self.caret_at(index, affinity).position.x
    }
    /// Whether an index is a place the caret can stand: the ends of the text, the ends of a
    /// line and the edges of every grapheme, those inside a ligature included.
    pub fn is_boundary(&self, index: usize) -> bool {
        if index == 0 || index == self.text_len {
            return true;
        }
        if index > self.text_len {
            return false;
        }
        let p = self.clusters.partition_point(|c| c.range.start < index);
        if self.clusters.get(p).is_some_and(|c| c.range.start == index)
            || p.checked_sub(1)
                .is_some_and(|i| self.clusters[i].range.end == index)
        {
            return true;
        }
        let l = self.line_of(index, Affinity::Downstream);
        self.lines
            .get(l)
            .is_some_and(|line| line.range.start == index || line.range.end == index)
    }
    /// The caret place at or after an index when `forward`, otherwise at or before it. An index
    /// that is a boundary is returned as it is.
    pub fn snap_to_boundary(&self, index: usize, forward: bool) -> usize {
        let index = index.min(self.text_len);
        if self.is_boundary(index) {
            index
        } else if forward {
            self.next_boundary(index)
        } else {
            self.prev_boundary(index)
        }
    }
    /// The bytes of the ligature whose glyph a caret at an index would cut, if there is one.
    /// The rule of the C# editor: a ligature is cut when the caret is on any of its characters,
    /// from its first to its last, not once the caret is past its end.
    pub fn ligature_at(&self, index: usize) -> Option<Range<usize>> {
        let p = self.clusters.partition_point(|c| c.range.start <= index);
        self.clusters[..p]
            .iter()
            .rev()
            .take_while(|c| c.joined.end > index)
            .find(|c| c.ligature && c.joined.start <= index && index < c.joined.end)
            .map(|c| c.joined.clone())
    }
    /// Byte index nearest to a point, see [`TextLayout::hit`].
    pub fn hit_test(&self, point: Vec2) -> usize {
        self.hit(point).index
    }
    /// Boxes covering a byte range, one run per line with touching boxes merged. Bidirectional
    /// text can make one logical range several runs on a line.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let mut out = Vec::new();
        if range.is_empty() {
            return out;
        }
        for (l, line) in self.lines.iter().enumerate() {
            if line.range.end < range.start || line.range.start >= range.end {
                continue;
            }
            let mut spans: Vec<(f32, f32)> = self
                .line_clusters(l)
                .iter()
                .filter(|c| c.range.start < range.end && c.range.end > range.start)
                .map(|c| (c.x, c.x + c.width))
                .collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut spans = spans.into_iter();
            let Some(mut run) = spans.next() else {
                continue;
            };
            for (a, b) in spans {
                if a <= run.1 + 0.01 {
                    run.1 = run.1.max(b);
                } else {
                    out.push(Rect::new(run.0, line.top, run.1 - run.0, line.height));
                    run = (a, b);
                }
            }
            out.push(Rect::new(run.0, line.top, run.1 - run.0, line.height));
        }
        out
    }
    /// The next caret stop after an index in logical order, across line breaks.
    pub fn next_boundary(&self, index: usize) -> usize {
        let p = self.clusters.partition_point(|c| c.range.start <= index);
        match p.checked_sub(1).map(|i| &self.clusters[i]) {
            Some(c) if index < c.range.end => c.range.end,
            _ => self
                .clusters
                .get(p)
                .map_or(self.text_len, |c| c.range.start),
        }
    }
    /// The previous caret stop before an index in logical order, across line breaks.
    pub fn prev_boundary(&self, index: usize) -> usize {
        let q = self.clusters.partition_point(|c| c.range.start < index);
        match q.checked_sub(1).map(|i| &self.clusters[i]) {
            Some(c) if index > c.range.end => c.range.end,
            Some(c) => c.range.start,
            None => 0,
        }
    }
    /// The bytes of each line, with the whitespace a wrap left at its end removed.
    pub fn line_ranges(&self, text: &str) -> Vec<Range<usize>> {
        self.lines
            .iter()
            .map(|l| {
                let end = l.range.start + text[l.range.clone()].trim_end().len();
                l.range.start..end
            })
            .collect()
    }
}

/// Builds a layout step by step, usable without naming the option types.
pub struct TextBuilder<'a> {
    font: &'a Font,
    text: &'a str,
    px: f32,
    options: TextOptions,
}
impl TextBuilder<'_> {
    pub fn max_width(mut self, width: f32) -> Self {
        self.options.max_width = Some(width);
        self
    }
    pub fn wrap(mut self, wrap: TextWrap) -> Self {
        self.options.wrap = wrap;
        self
    }
    pub fn no_wrap(self) -> Self {
        self.wrap(TextWrap::None)
    }
    pub fn wrap_anywhere(self) -> Self {
        self.wrap(TextWrap::Anywhere)
    }
    pub fn align(mut self, align: TextAlign) -> Self {
        self.options.align = align;
        self
    }
    pub fn center(self) -> Self {
        self.align(TextAlign::Center)
    }
    pub fn align_end(self) -> Self {
        self.align(TextAlign::End)
    }
    pub fn direction(mut self, direction: TextDirection) -> Self {
        self.options.direction = direction;
        self
    }
    pub fn ltr(self) -> Self {
        self.direction(TextDirection::Ltr)
    }
    pub fn rtl(self) -> Self {
        self.direction(TextDirection::Rtl)
    }
    pub fn line_spacing(mut self, multiplier: f32) -> Self {
        self.options.line_spacing = multiplier;
        self
    }
    pub fn tab_width(mut self, spaces: f32) -> Self {
        self.options.tab_width = spaces;
        self
    }
    pub fn options(&self) -> TextOptions {
        self.options
    }
    pub fn build(self) -> TextLayout {
        self.font.layout_with(self.text, self.px, &self.options)
    }
    pub fn build_shared(self) -> Arc<TextLayout> {
        self.font.layout_shared(self.text, self.px, &self.options)
    }
}

// ---------------------------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------------------------

static NEXT_FACE: AtomicU32 = AtomicU32::new(1);
static NEXT_FONT_UID: AtomicU64 = AtomicU64::new(1);

#[path = "emoji.rs"]
mod emoji;
#[path = "font_raster.rs"]
mod font_raster;
#[path = "glyph_outline.rs"]
mod glyph_outline;
pub use glyph_outline::{GlyphCoverage, GlyphStyle};
struct Face {
    color: bool,
    id: u32,
    /// Which font of a collection (`.ttc`) the face is, 0 for a plain font file.
    index: u32,
    bytes: FontBytes,
    raster: font_raster::FontRaster,
}
/// A font file: part of the program, or read by it.
#[derive(Clone)]
enum FontBytes {
    Program(&'static [u8]),
    Shared(Arc<[u8]>),
}
impl std::ops::Deref for FontBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Program(bytes) => bytes,
            Self::Shared(bytes) => bytes,
        }
    }
}
impl Face {
    fn has(&self, c: char) -> bool {
        self.raster.lookup_glyph_index(c) != 0
    }
    fn metrics(&self, px: f32) -> FaceMetrics {
        let m = self.raster.horizontal_line_metrics(px);
        FaceMetrics {
            ascent: m.ascent,
            descent: -m.descent,
            gap: m.line_gap,
        }
    }
    fn file(&self) -> font_raster::File<'_> {
        font_raster::File {
            bytes: &self.bytes,
            index: self.index,
        }
    }
    fn char_metrics(&self, c: char, px: f32) -> font_raster::Metrics {
        self.glyph_metrics(self.raster.lookup_glyph_index(c), px)
    }
    fn glyph_metrics(&self, index: u16, px: f32) -> font_raster::Metrics {
        self.raster.metrics(self.file(), index, px)
    }
    /// Whether a glyph has more pixels than the atlas takes, which is known before any of them is drawn.
    fn is_too_large(&self, index: u16, px: f32) -> bool {
        let m = self.glyph_metrics(index, px);
        m.width.saturating_mul(m.height) > LARGEST_CUT
    }
    fn rasterize(&self, index: u16, px: f32, slanted: bool) -> (font_raster::Metrics, Vec<u8>) {
        self.raster.rasterize(self.file(), index, px, if slanted { SLANT } else { 0. })
    }
    fn rasterize_subpixel(&self, index: u16, px: f32, slanted: bool) -> (font_raster::Metrics, Vec<u8>) {
        self.raster.rasterize_subpixel(self.file(), index, px, if slanted { SLANT } else { 0. })
    }
}
#[derive(Clone, Copy)]
struct FaceMetrics {
    ascent: f32,
    descent: f32,
    gap: f32,
}
impl FaceMetrics {
    fn natural(self) -> f32 {
        self.ascent + self.descent + self.gap
    }
}

/// A scalable font: a primary face followed by fallback faces for characters it lacks.
/// Shaping uses OpenType advances, kerning, ligatures and offsets, glyphs are rasterized
/// on demand into one bounded atlas shared by all fonts.
#[derive(Clone)]
pub struct Font(Arc<FontData>);
struct FontData {
    uid: u64,
    faces: Vec<Arc<Face>>,
    features: FontFeatures,
    /// Synthetic horizontal bolding in `em` units (`0.0` normal, `0.028` semibold, `0.048` bold).
    weight_em: f32,
    /// The glyphs lean to the right, as those of an italic face do. Their widths are the upright ones.
    slanted: bool,
    /// Letters keep the size they were asked for, see [`Font::exact`].
    exact: bool,
    /// When true, the OS colour emoji font (`seguiemj.ttf` / `NotoColorEmoji.ttf`) is loaded
    /// lazily only if a grapheme with codepoint `>= 0x2000` (outside PUA) misses every face.
    lazy_emoji: bool,
    layouts: Mutex<LayoutCache>,
    /// Fonts made of this one with other features or another weight, the last used at the end, so that asking
    /// again gives the same font with the layouts it has.
    derived: Mutex<Vec<Font>>,
}
/// How far a slanted glyph leans to the right for each unit of its height, about eleven degrees.
const SLANT: f32 = 0.2;
/// How many derived fonts a font remembers.
const DERIVED_FONTS: usize = 8;

struct CacheEntry {
    text: Box<str>,
    px: u32,
    options: TextOptions,
    splits: Box<[Range<usize>]>,
    layout: Arc<TextLayout>,
}
#[derive(Default)]
struct LayoutCache {
    current: HashMap<u64, Arc<CacheEntry>>,
    previous: HashMap<u64, Arc<CacheEntry>>,
}
impl LayoutCache {
    fn get(
        &mut self,
        key: u64,
        text: &str,
        px: u32,
        options: &TextOptions,
        splits: &[Range<usize>],
    ) -> Option<Arc<TextLayout>> {
        let matches = |e: &CacheEntry| {
            &*e.text == text && e.px == px && e.options == *options && &*e.splits == splits
        };
        if let Some(e) = self.current.get(&key).filter(|e| matches(e)) {
            return Some(e.layout.clone());
        }
        let e = self.previous.get(&key).filter(|e| matches(e))?.clone();
        let layout = e.layout.clone();
        self.insert(key, e);
        Some(layout)
    }
    fn insert(&mut self, key: u64, entry: Arc<CacheEntry>) {
        if self.current.len() >= LAYOUT_CACHE_ENTRIES {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key, entry);
    }
}

impl Font {
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self, &'static str> {
        Self::from_collection(bytes, 0)
    }
    /// One font of a font collection (`.ttc`, `.otc`), the one at `index`. A plain font file is a
    /// collection of one, so index 0 is [`Font::from_bytes`]. Shaping, measuring and drawing all
    /// use the font picked here, where the C# reader takes the first font of a collection only.
    pub fn from_collection(bytes: impl Into<Arc<[u8]>>, index: u32) -> Result<Self, &'static str> {
        Self::from_file(FontBytes::Shared(bytes.into()), index)
    }
    /// A font that is part of the program, which is read in place.
    pub fn from_program(bytes: &'static [u8]) -> Result<Self, &'static str> {
        Self::from_file(FontBytes::Program(bytes), 0)
    }
    /// A font whose glyphs are `outlines`, filled, in em with y down and the baseline at 0. It has no characters. Its
    /// glyphs are drawn by their number with a [`TextLayout`] that the caller puts together, and they're as sharp as
    /// letters at every size. This is for signs that are made while the program runs, such as a brace that is as wide
    /// as what it embraces. The font keeps to exact sizes, see [`Font::exact`].
    pub fn from_outlines(outlines: impl IntoIterator<Item = Box<[OutlineStep]>>) -> Self {
        let outlines = outlines.into_iter().take(usize::from(u16::MAX)).collect();
        let face = Face {
            id: NEXT_FACE.fetch_add(1, Ordering::Relaxed),
            index: 0,
            color: false,
            bytes: FontBytes::Program(&[]),
            raster: font_raster::FontRaster::of_outlines(outlines),
        };
        Self::chain(vec![Arc::new(face)], FontFeatures::default()).exact()
    }
    fn from_file(bytes: FontBytes, index: u32) -> Result<Self, &'static str> {
        let face = rustybuzz::Face::from_slice(&bytes, index).ok_or("the font has no OpenType face")?;
        let tables = face.tables();
        let color = tables.colr.is_some() || tables.cbdt.is_some() || tables.sbix.is_some();
        let raster = font_raster::FontRaster::new(&face)?;
        Ok(Self::chain(
            vec![Arc::new(Face {
                id: NEXT_FACE.fetch_add(1, Ordering::Relaxed),
                index,
                color,
                bytes,
                raster,
            })],
            FontFeatures::default(),
        ))
    }
    /// How many fonts a file holds: the number in a collection, 1 for a plain font, 0 when
    /// the bytes are no font.
    pub fn collection_len(bytes: &[u8]) -> u32 {
        match rustybuzz::ttf_parser::fonts_in_collection(bytes) {
            Some(n) => n,
            None => u32::from(rustybuzz::Face::from_slice(bytes, 0).is_some()),
        }
    }
    fn chain(faces: Vec<Arc<Face>>, features: FontFeatures) -> Self {
        Self::chain_styled(faces, features, 0.0, false, false, false)
    }
    fn chain_styled(
        faces: Vec<Arc<Face>>,
        features: FontFeatures,
        weight_em: f32,
        slanted: bool,
        exact: bool,
        lazy_emoji: bool,
    ) -> Self {
        Self(Arc::new(FontData {
            uid: NEXT_FONT_UID.fetch_add(1, Ordering::Relaxed),
            faces,
            features,
            weight_em: if weight_em.is_finite() {
                weight_em.clamp(0.0, 0.25)
            } else {
                0.0
            },
            slanted,
            exact,
            lazy_emoji,
            layouts: Mutex::new(LayoutCache::default()),
            derived: Mutex::default(),
        }))
    }
    fn derive(&self, features: &FontFeatures, weight_em: f32, slanted: bool, exact: bool) -> Font {
        let mut derived = locked(&self.0.derived);
        if let Some(at) = derived.iter().position(|font| {
            font.0.weight_em.to_bits() == weight_em.to_bits()
                && font.0.slanted == slanted
                && font.0.exact == exact
                && font.0.features == *features
        }) {
            derived[at..].rotate_left(1);
        } else {
            if derived.len() == DERIVED_FONTS {
                derived.remove(0);
            }
            derived.push(Self::chain_styled(
                self.0.faces.clone(),
                features.clone(),
                weight_em,
                slanted,
                exact,
                self.0.lazy_emoji,
            ));
        }
        derived[derived.len() - 1].clone()
    }
    /// The same faces shaped with other features. The result is a font of its own, with its own
    /// layouts and its own [`Font::id`], so what is keyed by the id (laid out or baked text) cannot
    /// mix two shape modes. Asking for the features a font has gives the font itself back.
    /// Asking again for the last few feature sets gives the same font, with the layouts it has.
    pub fn with_features(&self, features: FontFeatures) -> Font {
        if features == self.0.features {
            return self.clone();
        }
        self.derive(&features, self.0.weight_em, self.0.slanted, self.0.exact)
    }
    /// Returns a derived font with synthetic horizontal ink weight (`extra_em`, e.g. `0.028` for
    /// SemiBold, `0.048` for Bold), widening glyph advances and emboldening rasterized outlines.
    pub fn with_weight(&self, extra_em: f32) -> Font {
        let clamped = if extra_em.is_finite() {
            extra_em.clamp(0.0, 0.25)
        } else {
            0.0
        };
        if (clamped - self.0.weight_em).abs() <= 1.0e-5 {
            return self.clone();
        }
        self.derive(&self.0.features, clamped, self.0.slanted, self.0.exact)
    }
    /// Synthetic SemiBold weight (`0.028 em`).
    pub fn semibold(&self) -> Font {
        self.with_weight(0.028)
    }
    /// Synthetic Bold weight (`0.048 em`).
    pub fn bold(&self) -> Font {
        self.with_weight(0.048)
    }
    /// The same font with its glyphs leaning to the right, for text that a family without an italic face has to show in
    /// italics. The outlines lean before they're drawn, so the text is as sharp as the upright one, and it takes the
    /// same place. The top of the last letter reaches past its width by up to a fifth of its height.
    pub fn slanted(&self) -> Font {
        if self.0.slanted {
            return self.clone();
        }
        self.derive(&self.0.features, self.0.weight_em, true, self.0.exact)
    }
    /// The same font with its glyphs drawn at the size that was asked for, to a quarter of a pixel. Text of an
    /// interface is drawn at whole pixels and its height is fitted to them, which makes each line even, but letters of
    /// different sizes that belong together, as those of a formula do, would no longer fit each other.
    pub fn exact(&self) -> Font {
        if self.0.exact {
            return self.clone();
        }
        self.derive(&self.0.features, self.0.weight_em, self.0.slanted, true)
    }
    /// Synthetic horizontal ink weight in `em` units (`0.0` for regular).
    pub fn weight_em(&self) -> f32 {
        self.0.weight_em
    }
    /// Global text smoothing mode (`Auto` by default).
    pub fn smoothing() -> TextSmoothing {
        match TEXT_SMOOTHING.load(Ordering::Relaxed) {
            1 => TextSmoothing::Subpixel,
            2 => TextSmoothing::Grayscale,
            _ => TextSmoothing::Auto,
        }
    }
    /// Override global text smoothing mode (`Auto`, `Subpixel`, or `Grayscale`).
    pub fn set_smoothing(mode: TextSmoothing) {
        let val = match mode {
            TextSmoothing::Auto => 0,
            TextSmoothing::Subpixel => 1,
            TextSmoothing::Grayscale => 2,
        };
        TEXT_SMOOTHING.store(val, Ordering::Relaxed);
    }
    /// Tells the text engine whether the surface it draws to is translucent; LCD text is grayscale there.
    pub fn set_translucent_surface(translucent: bool) {
        TRANSLUCENT_SURFACE.store(u32::from(translucent), Ordering::Relaxed);
    }
    /// The features this font shapes with.
    pub fn features(&self) -> &FontFeatures {
        &self.0.features
    }
    pub fn inter() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            Self::from_program(
                &include_bytes!("../../../../Horizon/Assets/fonts/inter/inter.ttf")[..],
            )
            .expect("shipped Inter")
        })
        .clone()
    }
    pub fn mono() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            Self::from_program(&include_bytes!("../../../../Horizon/Assets/fonts/hack/hack.ttf")[..])
                .expect("shipped Hack")
        })
        .clone()
    }
    /// Cascadia Mono, the code font of the C# editor. The shipped file has no programming ligatures
    /// (Cascadia Code does, Cascadia Mono does not), so `=>` or `->` shape as separate glyphs here. A
    /// font that does join characters is shaped into one glyph whose caret stops stay one per character (see
    /// [`ClusterMetrics::ligature`] and [`FontFeatures`]). The font is only linked into programs that call this.
    pub fn cascadia_mono() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            Self::from_program(
                &include_bytes!("../../../../Horizon/Assets/fonts/cascadia_mono/cascadia_mono.ttf")
                    [..],
            )
            .expect("shipped Cascadia Mono")
        })
        .clone()
    }
    pub fn icons() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            Self::from_program(
                &include_bytes!("../../../../Horizon/Assets/fonts/codicons/codicon.ttf")[..],
            )
            .expect("shipped Codicons")
        })
        .clone()
    }
    /// The Devicon logo font (languages and tools); glyphs by name through [`crate::devicon_char`].
    pub fn devicons() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            Self::from_program(
                &include_bytes!("../../../../Horizon/Assets/fonts/devicon/devicon.ttf")[..],
            )
            .expect("shipped Devicon")
        })
        .clone()
    }
    /// Inter with Codicons for icon code points and Hack for symbols Inter lacks.
    /// The OS colour emoji font (`seguiemj.ttf` / `NotoColorEmoji.ttf`) is attached lazily
    /// only when a non-PUA symbol/emoji (`>= 0x2000`) misses every loaded face.
    ///
    /// Another one that was chosen with [`Font::set_ui`] comes before Inter.
    pub fn ui() -> Self {
        if HAS_OTHER_UI.load(Ordering::Acquire)
            && let Some(font) = &*OTHER_UI.read().unwrap_or_else(PoisonError::into_inner)
        {
            return font.clone();
        }
        Self::shipped_ui()
    }
    /// Another font for all of the interface, `None` for the usual one. What it has no glyph for comes from the usual one. It
    /// holds for the whole process and from the next [`Font::ui`] on, so a program that changes it while it runs gives its
    /// interfaces their theme again.
    pub fn set_ui(font: Option<&Font>) {
        let font = font.map(|font| font.with_fallback(&Self::shipped_ui()));
        let mut other = OTHER_UI.write().unwrap_or_else(PoisonError::into_inner);
        HAS_OTHER_UI.store(font.is_some(), Ordering::Release);
        *other = font;
    }
    fn shipped_ui() -> Self {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| {
            let base = Self::inter()
                .with_fallback(&Self::icons())
                .with_fallback(&Self::mono());
            Self::chain_styled(base.0.faces.clone(), base.0.features.clone(), base.0.weight_em, false, false, true)
        })
        .clone()
    }
    /// Returns whether the system colour emoji font has been loaded yet.
    pub fn system_emoji_loaded() -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            emoji::system_loaded()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    /// This font followed by the faces of another, which are tried in order for any character
    /// the faces before them have no glyph for.
    pub fn with_fallback(&self, fallback: &Font) -> Font {
        let mut faces = self.0.faces.clone();
        for face in &fallback.0.faces {
            if !faces.iter().any(|f| f.id == face.id) {
                faces.push(face.clone());
            }
        }
        Self::chain_styled(
            faces,
            self.0.features.clone(),
            self.0.weight_em,
            self.0.slanted,
            self.0.exact,
            self.0.lazy_emoji || fallback.0.lazy_emoji,
        )
    }
    /// A number that tells fonts apart for as long as any clone of the font is alive, for
    /// keys of things drawn with it.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }
    /// How many faces the chain holds, the primary font included.
    pub fn face_count(&self) -> usize {
        self.0.faces.len()
    }
    /// Whether any face of the chain has a glyph for a character.
    pub fn has_glyph(&self, c: char) -> bool {
        if self.0.faces.iter().any(|f| f.has(c)) {
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.0.lazy_emoji && emoji::is_emoji_candidate(c) {
            return emoji::system_face().is_some_and(|f| f.has(c));
        }
        false
    }
    /// The glyph of a character, for a [`PositionedGlyph`] that the caller places itself: the face of the chain it comes
    /// from and its number there.
    pub fn glyph_of(&self, c: char) -> Option<(u16, u16)> {
        let at = self.face_of(c)?;
        let index = self.0.faces.get(at)?.raster.lookup_glyph_index(c);
        Some((at as u16, index))
    }
    /// The box around the ink of a character, from the left end of its baseline with y down. `None` when no face has the
    /// character or it has no outline, like a space or a colored emoji.
    pub fn ink_of(&self, c: char, px: f32) -> Option<Rect> {
        let (at, index) = self.glyph_of(c)?;
        let ink = self.0.faces.get(usize::from(at))?.glyph_metrics(index, px).bounds;
        (ink.width > 0. && ink.height > 0.)
            .then(|| Rect::new(ink.xmin, -(ink.ymin + ink.height), ink.width, ink.height))
    }
    fn primary(&self) -> &Face {
        &self.0.faces[0]
    }
    pub fn line_height(&self, px: f32) -> f32 {
        self.primary()
            .raster
            .horizontal_line_metrics(px)
            .new_line_size
    }
    /// Distance from the top of a line to its baseline in the primary font.
    pub fn ascent(&self, px: f32) -> f32 {
        self.primary().metrics(px).ascent
    }
    /// Distance from the baseline to the bottom of a line in the primary font.
    pub fn descent(&self, px: f32) -> f32 {
        self.primary().metrics(px).descent
    }
    pub fn layout(&self, text: &str, px: f32) -> TextLayout {
        self.layout_with(text, px, &TextOptions::default())
    }
    pub fn layout_with(&self, text: &str, px: f32, options: &TextOptions) -> TextLayout {
        (*self.layout_shared(text, px, options)).clone()
    }
    /// Layouts of recent calls are kept, so measuring and then drawing the same label
    /// shapes it once.
    pub fn layout_shared(&self, text: &str, px: f32, options: &TextOptions) -> Arc<TextLayout> {
        count_text(|work| work.asked += 1);
        if *options == TextOptions::default()
            && text.len() <= LAYOUT_TLS_TEXT
            && px.is_finite()
            && px > 0.
        {
            let font_uid = self.0.uid;
            let px_bits = px.to_bits();
            let key = measure_cache_key(font_uid, px_bits, text);
            let cached = LAYOUT_TLS_CACHE.with(|cache| {
                let borrow = cache.borrow();
                borrow.get_slot(key, |s| s.key).and_then(|s| {
                    (s.key == key
                        && s.font_uid == font_uid
                        && s.px_bits == px_bits
                        && &*s.text == text)
                        .then(|| s.layout.clone())
                })
            });
            if let Some(layout) = cached {
                return layout;
            }
            let layout = self.layout_split(text, px, options, &[]);
            LAYOUT_TLS_CACHE.with(|cache| {
                cache.borrow_mut().insert(
                    key,
                    LayoutTlsSlot {
                        key,
                        font_uid,
                        px_bits,
                        text: text.into(),
                        layout: layout.clone(),
                    },
                    LAYOUT_TLS_INITIAL,
                    LAYOUT_TLS_MAX,
                    |s| s.key,
                );
            });
            return layout;
        }
        self.layout_split(text, px, options, &[])
    }
    /// The layout of a text with the caret of an editor in it. A ligature the caret is on (see
    /// [`TextLayout::ligature_at`]) is shaped as its separate characters so the caret and what is
    /// typed can be seen, like the `SplitLigaturesAtCaret` of the C# editor. Without a caret, or
    /// with the caret clear of every ligature, this is [`Font::layout_shared`] and the very same
    /// layout. Measuring, hit testing and drawing the result agree, it is a layout like any other.
    pub fn layout_at_caret(
        &self,
        text: &str,
        px: f32,
        options: &TextOptions,
        caret: Option<usize>,
    ) -> Arc<TextLayout> {
        let plain = self.layout_shared(text, px, options);
        let Some(joined) = caret.and_then(|c| plain.ligature_at(c)) else {
            return plain;
        };
        self.layout_split(text, px, options, &[joined])
    }
    /// A layout with the ligatures over the given byte ranges of the text shaped apart. The
    /// ranges are part of the key a layout is cached under, so the same split is shaped once.
    fn layout_split(
        &self,
        text: &str,
        px: f32,
        options: &TextOptions,
        splits: &[Range<usize>],
    ) -> Arc<TextLayout> {
        let options = options.sanitized();
        if !px.is_finite() || px <= 0. {
            return Arc::new(TextLayout::default());
        }
        if text.len() > LAYOUT_CACHE_TEXT {
            return Arc::new(self.build(text, px, &options, splits));
        }
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        px.to_bits().hash(&mut hasher);
        options.hash_into(&mut hasher);
        splits.hash(&mut hasher);
        let key = hasher.finish();
        if let Some(hit) = locked(&self.0.layouts).get(key, text, px.to_bits(), &options, splits) {
            return hit;
        }
        let layout = Arc::new(self.build(text, px, &options, splits));
        locked(&self.0.layouts).insert(
            key,
            Arc::new(CacheEntry {
                text: text.into(),
                px: px.to_bits(),
                options,
                splits: splits.into(),
                layout: layout.clone(),
            }),
        );
        layout
    }
    /// Start a layout with options set by chained calls.
    pub fn shape<'a>(&'a self, text: &'a str, px: f32) -> TextBuilder<'a> {
        TextBuilder {
            font: self,
            text,
            px,
            options: TextOptions::default(),
        }
    }
    /// The size of the box a text takes up, nothing for an empty text like `UIFont.Measure`.
    /// A layout of an empty text still has its one line, which a caret in it needs.
    pub fn measure(&self, text: &str, px: f32) -> Vec2 {
        if text.is_empty() || !px.is_finite() || px <= 0. {
            return Vec2::ZERO;
        }
        if text.len() <= MEASURE_CACHE_TEXT {
            let font_uid = self.0.uid;
            let px_bits = px.to_bits();
            let key = measure_cache_key(font_uid, px_bits, text);
            let cached = MEASURE_CACHE.with(|cache| {
                let borrow = cache.borrow();
                borrow.get_slot(key, |s| s.key).and_then(|s| {
                    (s.key == key
                        && s.font_uid == font_uid
                        && s.px_bits == px_bits
                        && &*s.text == text)
                        .then_some(s.size)
                })
            });
            if let Some(size) = cached {
                return size;
            }
            let size = self.layout_shared(text, px, &TextOptions::default()).size;
            MEASURE_CACHE.with(|cache| {
                cache.borrow_mut().insert(
                    key,
                    MeasureSlot {
                        key,
                        font_uid,
                        px_bits,
                        text: text.into(),
                        size,
                    },
                    MEASURE_CACHE_INITIAL,
                    MEASURE_CACHE_MAX,
                    |s| s.key,
                );
            });
            return size;
        }
        self.layout_shared(text, px, &TextOptions::default()).size
    }
    /// Cuts text into lines no wider than a width, breaking between words, and cutting a
    /// word that is wider than the width by itself where it runs out. Each range is the
    /// bytes of a line without the whitespace the break left at its end.
    pub fn wrap(&self, text: &str, px: f32, max_width: f32) -> Vec<Range<usize>> {
        let options = TextOptions {
            max_width: Some(max_width),
            ..TextOptions::default()
        };
        self.layout_shared(text, px, &options).line_ranges(text)
    }
    /// The byte index of the caret stop closest to a horizontal offset of the first line.
    pub fn index_at_x(&self, text: &str, x: f32, px: f32) -> usize {
        let options = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };
        self.layout_shared(text, px, &options)
            .hit_test(Vec2::new(x, 0.))
    }
    /// The horizontal offset of a byte index on the first line.
    pub fn offset_of(&self, text: &str, index: usize, px: f32) -> f32 {
        let options = TextOptions {
            wrap: TextWrap::None,
            ..TextOptions::default()
        };
        self.layout_shared(text, px, &options)
            .caret(index)
            .position
            .x
    }
    /// Characters of a text that no face of the chain has a glyph for, each once, in the
    /// order they first appear. What would be drawn as the missing glyph. Joiners and
    /// variation selectors are not counted, they have no glyph to draw.
    pub fn missing_chars(&self, text: &str) -> Vec<char> {
        let mut out: Vec<char> = Vec::new();
        for c in text.chars() {
            if !c.is_control() && !is_invisible(c) && !self.has_glyph(c) && !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }
    /// The index in the chain of the first face that has a glyph for a character.
    pub fn face_of(&self, c: char) -> Option<usize> {
        self.0.faces.iter().position(|f| f.has(c))
    }
    /// A number that changes whenever the glyph atlas retires a page. Something that keeps
    /// glyph quads it baked (see `DrawList::bake`) holds the retired page alive, so it can
    /// compare this to know when to bake again.
    pub fn atlas_generation() -> u64 {
        locked(atlas()).evictions
    }
    /// What this thread has done for text so far. The difference of two calls is what lies between them, and a UI
    /// that doesn't change shapes and rasters nothing.
    pub fn text_work() -> TextWork {
        TEXT_WORK.get()
    }
    /// What the shared glyph atlas holds right now.
    pub fn atlas_stats() -> AtlasStats {
        let a = locked(atlas());
        AtlasStats {
            pages: a.pages.len(),
            max_pages: MAX_PAGES,
            glyphs: a.glyphs.values().flatten().count(),
            bytes: a.pages.len() * (PAGE * PAGE * 4) as usize,
            evictions: a.evictions,
        }
    }
}
impl std::fmt::Debug for Font {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Font")
            .field("uid", &self.0.uid)
            .field("faces", &self.0.faces.len())
            .finish_non_exhaustive()
    }
}
impl Default for Font {
    fn default() -> Self {
        Self::ui()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasStats {
    pub pages: usize,
    pub max_pages: usize,
    pub glyphs: usize,
    pub bytes: usize,
    /// How many times the oldest page was replaced to make room.
    pub evictions: u64,
}

// ---------------------------------------------------------------------------------------------
// Shaping and layout
// ---------------------------------------------------------------------------------------------

struct RawGlyph {
    index: u16,
    face: u16,
    x_offset: f32,
    y_offset: f32,
    advance: f32,
}
/// A shaped cluster in the logical order of its paragraph.
struct Unit {
    range: Range<usize>,
    glyphs: Range<usize>,
    advance: f32,
    level: u8,
    face: u16,
    space: bool,
    breakable: bool,
}
struct Para {
    start: usize,
    units: Vec<Unit>,
    glyphs: Vec<RawGlyph>,
    rtl: bool,
}
struct PendingLine {
    para: usize,
    units: Range<usize>,
    content: f32,
    trailing: f32,
    ascent: f32,
    descent: f32,
    gap: f32,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum AtomKind {
    Text,
    Tab,
    Control,
}
struct Atom {
    range: Range<usize>,
    level: u8,
    kind: AtomKind,
    script: Script,
    face: usize,
}

struct Shaper<'f> {
    faces: &'f [Arc<Face>],
    features: Vec<rustybuzz::Feature>,
    /// Byte ranges of the whole text in which ligatures are shaped apart.
    splits: &'f [Range<usize>],
    px: f32,
    weight_px: f32,
    buzz: Vec<Option<rustybuzz::Face<'f>>>,
    metrics: Vec<FaceMetrics>,
    buffer: Option<rustybuzz::UnicodeBuffer>,
    space: f32,
}
impl<'f> Shaper<'f> {
    fn new(
        faces: &'f [Arc<Face>],
        features: &FontFeatures,
        splits: &'f [Range<usize>],
        px: f32,
        weight_em: f32,
    ) -> Self {
        let space = faces[0]
            .char_metrics(' ', px)
            .advance_width
            .max(0.)
            .max(if faces[0].has(' ') { 0. } else { px * 0.5 });
        Self {
            faces,
            features: features.buzz(),
            splits,
            px,
            weight_px: px * weight_em,
            buzz: (0..faces.len()).map(|_| None).collect(),
            metrics: faces.iter().map(|f| f.metrics(px)).collect(),
            buffer: None,
            space,
        }
    }
    /// The face that draws a grapheme. Whitespace and controls stay in the face before them
    /// when it has them. Otherwise the first face that has every character that is drawn
    /// (joiners and variation selectors are not) wins, so a base letter and its marks, or the
    /// parts of an emoji sequence, are not split between faces. When no face has them all
    /// the one with the most of them is used, the earliest on a tie, and a grapheme no face
    /// has anything of is drawn by the primary face as its missing glyph.
    fn pick_face(&self, grapheme: &str, previous: Option<usize>) -> usize {
        let Some(first) = grapheme.chars().next() else {
            return 0;
        };
        if let Some(p) = previous
            && (first.is_whitespace() || first.is_control())
            && self.faces[p].has(first)
        {
            return p;
        }
        let drawn = || grapheme.chars().filter(|c| !is_invisible(*c));
        if drawn().next().is_none() {
            return previous.unwrap_or(0);
        }
        if let Some(all) = self.faces.iter().position(|f| drawn().all(|c| f.has(c))) {
            return all;
        }
        let mut best = (0, 0usize);
        for (i, f) in self.faces.iter().enumerate() {
            let covered = drawn().filter(|c| f.has(*c)).count();
            if covered > best.1 {
                best = (i, covered);
            }
        }
        best.0
    }

    fn atoms(&self, para: &str, levels: Option<&[Level]>) -> Vec<Atom> {
        let mut atoms: Vec<Atom> = Vec::new();
        let mut previous_face = None;
        for (at, g) in para.grapheme_indices(true) {
            let c = g.chars().next().unwrap_or(' ');
            let kind = if c == '\t' {
                AtomKind::Tab
            } else if c.is_control() {
                AtomKind::Control
            } else {
                AtomKind::Text
            };
            let face = self.pick_face(g, previous_face);
            if kind == AtomKind::Text {
                previous_face = Some(face);
            }
            atoms.push(Atom {
                range: at..at + g.len(),
                level: levels.map_or(0, |l| l[at].number()),
                kind,
                script: c.script(),
                face,
            });
        }
        // Common and inherited characters take the script they sit in, leading ones the first
        // script that follows, so a run is cut only where a script really changes.
        let first = atoms
            .iter()
            .map(|a| a.script)
            .find(|s| !matches!(s, Script::Common | Script::Inherited | Script::Unknown));
        let mut current = first.unwrap_or(Script::Common);
        for atom in &mut atoms {
            if matches!(
                atom.script,
                Script::Common | Script::Inherited | Script::Unknown
            ) {
                atom.script = current;
            } else {
                current = atom.script;
            }
        }
        atoms
    }

    fn shape_paragraph(
        &mut self,
        text: &str,
        range: Range<usize>,
        options: &TextOptions,
        wrapping: bool,
    ) -> Para {
        let para_text = &text[range.clone()];
        let mut para = Para {
            start: range.start,
            units: Vec::new(),
            glyphs: Vec::new(),
            rtl: options.direction == TextDirection::Rtl,
        };
        if para_text.is_empty() {
            return para;
        }
        let info;
        let levels: Option<&[Level]> =
            if options.direction != TextDirection::Rtl && para_text.is_ascii() {
                None
            } else {
                let base = match options.direction {
                    TextDirection::Auto => None,
                    TextDirection::Ltr => Some(Level::ltr()),
                    TextDirection::Rtl => Some(Level::rtl()),
                };
                info = BidiInfo::new(para_text, base);
                para.rtl = info.paragraphs.first().is_some_and(|p| p.level.is_rtl());
                Some(&info.levels)
            };
        let atoms = self.atoms(para_text, levels);
        let tab = f64::from(options.tab_width * self.space);
        // How far the text reaches that is summed up, and how many units that are.
        let (mut reached, mut summed) = (0f64, 0);
        let mut i = 0;
        while i < atoms.len() {
            let first = &atoms[i];
            if first.kind != AtomKind::Text {
                let advance = if first.kind == AtomKind::Tab && tab > 0. {
                    reached += para.units[summed..].iter().map(|unit| f64::from(unit.advance)).sum::<f64>();
                    summed = para.units.len();
                    // Text that ends at a stop can come out a hair before it.
                    let next = (reached / tab + 0.01).floor() + 1.;
                    (next * tab - reached) as f32
                } else {
                    0.
                };
                let at = para.glyphs.len();
                para.units.push(Unit {
                    range: range.start + first.range.start..range.start + first.range.end,
                    glyphs: at..at,
                    advance,
                    level: first.level,
                    face: 0,
                    space: true,
                    breakable: false,
                });
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while j < atoms.len()
                && atoms[j].kind == AtomKind::Text
                && atoms[j].level == first.level
                && atoms[j].face == first.face
                && atoms[j].script == first.script
            {
                j += 1;
            }
            let run = first.range.start..atoms[j - 1].range.end;
            self.shape_run(
                para_text,
                run,
                range.start,
                first.level,
                first.face,
                &mut para,
            );
            i = j;
        }
        let breaks: Vec<usize> = if wrapping && options.wrap == TextWrap::Word {
            unicode_linebreak::linebreaks(para_text)
                .filter(|(_, o)| *o == unicode_linebreak::BreakOpportunity::Allowed)
                .map(|(at, _)| at)
                .collect()
        } else {
            Vec::new()
        };
        for unit in &mut para.units {
            unit.breakable = match options.wrap {
                TextWrap::Anywhere => true,
                TextWrap::Word => breaks
                    .binary_search(&(unit.range.end - range.start))
                    .is_ok(),
                TextWrap::None => false,
            };
        }
        para
    }

    /// Shape one run of a single script, direction and face and append its clusters, in
    /// logical order, to the paragraph.
    fn shape_run(
        &mut self,
        para_text: &str,
        run: Range<usize>,
        base: usize,
        level: u8,
        face: usize,
        para: &mut Para,
    ) {
        if self.buzz[face].is_none() {
            self.buzz[face] =
                rustybuzz::Face::from_slice(&self.faces[face].bytes, self.faces[face].index);
        }
        let Some(rb) = self.buzz[face].as_ref() else {
            return;
        };
        let rtl = level % 2 == 1;
        let scale = self.px / rb.units_per_em() as f32;
        let mut input = self.buffer.take().unwrap_or_default();
        input.push_str(&para_text[run.clone()]);
        input.set_direction(if rtl {
            rustybuzz::Direction::RightToLeft
        } else {
            rustybuzz::Direction::LeftToRight
        });
        input.guess_segment_properties();
        let mut features = std::mem::take(&mut self.features);
        let global = features.len();
        // A split turns the joining features off over its bytes. Clusters of the input are its
        // byte offsets and the end of a feature range is exclusive.
        let at = base + run.start;
        for split in self.splits {
            let (from, to) = (split.start.max(at), split.end.min(at + run.len()));
            if from < to {
                for tag in [b"liga", b"clig", b"calt", b"dlig"] {
                    features.push(rustybuzz::Feature {
                        tag: rustybuzz::ttf_parser::Tag::from_bytes(tag),
                        value: 0,
                        start: (from - at) as u32,
                        end: (to - at) as u32,
                    });
                }
            }
        }
        let shaped = rustybuzz::shape(rb, &features, input);
        features.truncate(global);
        self.features = features;
        let infos = shaped.glyph_infos();
        let positions = shaped.glyph_positions();
        // Runs of glyphs with one cluster value, the clusters of a right-to-left run come
        // in reverse so they are put in logical order here.
        let mut groups: Vec<(u32, Range<usize>)> = Vec::new();
        for (i, info) in infos.iter().enumerate() {
            match groups.last_mut() {
                Some((cluster, glyphs)) if *cluster == info.cluster => glyphs.end = i + 1,
                _ => groups.push((info.cluster, i..i + 1)),
            }
        }
        groups.sort_by_key(|(cluster, _)| *cluster);
        let first_unit = para.units.len();
        for (g, (cluster, glyphs)) in groups.iter().enumerate() {
            let end = groups
                .get(g + 1)
                .map_or(run.len() as u32, |(next, _)| *next);
            let first = para.glyphs.len();
            let mut advance = 0.;
            let extra_w = if self.faces[face].color {
                0.0
            } else {
                self.weight_px
            };
            for i in glyphs.clone() {
                let p = &positions[i];
                let raw_a = p.x_advance as f32 * scale;
                let a = if raw_a > 0.0 { raw_a + extra_w } else { raw_a };
                advance += a;
                para.glyphs.push(RawGlyph {
                    index: infos[i].glyph_id as u16,
                    face: face as u16,
                    x_offset: p.x_offset as f32 * scale,
                    y_offset: p.y_offset as f32 * scale,
                    advance: a,
                });
            }
            let start = run.start + *cluster as usize;
            let stop = (run.start + end as usize).max(start);
            para.units.push(Unit {
                range: base + start..base + stop,
                glyphs: first..para.glyphs.len(),
                advance,
                level,
                face: face as u16,
                space: para_text[start..stop].chars().all(char::is_whitespace),
                breakable: false,
            });
        }
        self.buffer = Some(shaped.clear());
        merge_split_graphemes(para, first_unit, para_text, &run, base, level);
    }
}

/// Puts back together a grapheme that shaping split. A face with no glyph for an emoji sequence or for a
/// base letter with its marks shapes each character on its own, and a caret stop or a wrap point between
/// them would cut one user perceived character in two. The units of a run from `first_unit` on that do not
/// start on a grapheme boundary are joined to the unit before them, their glyphs put in visual order.
fn merge_split_graphemes(
    para: &mut Para,
    first_unit: usize,
    para_text: &str,
    run: &Range<usize>,
    base: usize,
    level: u8,
) {
    if para.units.len() <= first_unit + 1 {
        return;
    }
    let starts: Vec<usize> = para_text[run.clone()]
        .grapheme_indices(true)
        .map(|(at, _)| at)
        .collect();
    let mut k = first_unit + 1;
    while k < para.units.len() {
        let relative = para.units[k].range.start - base - run.start;
        if starts.binary_search(&relative).is_ok() {
            k += 1;
            continue;
        }
        let joined = para.units.remove(k);
        let prev = &mut para.units[k - 1];
        debug_assert_eq!(prev.glyphs.end, joined.glyphs.start);
        let prev_len = prev.glyphs.len();
        if level % 2 == 1 {
            // Right to left: the character that comes later is the one on the left
            para.glyphs[prev.glyphs.start..joined.glyphs.end].rotate_left(prev_len);
        }
        prev.glyphs.end = joined.glyphs.end;
        prev.advance += joined.advance;
        prev.range.end = prev.range.end.max(joined.range.end);
        prev.space &= joined.space;
    }
}

/// Greedy line breaking. A line takes units until one that is not whitespace no longer fits,
/// then ends at the last break opportunity, or before that unit if there is none. Whitespace
/// at the end of a line hangs outside the box.
fn break_lines(units: &[Unit], max: f32) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < units.len() {
        let mut total = 0.;
        let mut last_break = None;
        let mut end = units.len();
        for (i, u) in units.iter().enumerate().skip(start) {
            let after = total + u.advance;
            if !u.space {
                if after > max && i > start {
                    end = last_break.unwrap_or(i);
                    break;
                }
            }
            total = after;
            if u.breakable {
                last_break = Some(i + 1);
            }
        }
        lines.push(start..end);
        start = end;
    }
    lines
}

/// Visual order of a line's units, rule L2 of the bidirectional algorithm: from the highest
/// level down to the lowest odd one, every run at or above that level is reversed.
fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let max = levels.iter().copied().max().unwrap_or(0);
    let Some(min_odd) = levels.iter().copied().filter(|l| l % 2 == 1).min() else {
        return order;
    };
    for level in (min_odd..=max).rev() {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] >= level {
                let s = i;
                while i < order.len() && levels[order[i]] >= level {
                    i += 1;
                }
                order[s..i].reverse();
            } else {
                i += 1;
            }
        }
    }
    order
}

/// Characters that take no room of their own and so do not decide which face draws a
/// grapheme: joiners, variation selectors, bidirectional controls and tags.
fn is_invisible(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x034F | 0x061C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164
        | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xE0001 | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}

/// The shares of a ligature's advance its characters take, in logical order: the width each
/// has alone in the face. Even shares when the face has no widths to go by.
fn ligature_shares(face: &Face, px: f32, graphemes: &[&str]) -> Vec<f32> {
    let widths: Vec<f32> = graphemes
        .iter()
        .map(|g| {
            g.chars()
                .find(|c| !is_invisible(*c))
                .map_or(0., |c| face.char_metrics(c, px).advance_width.max(0.))
        })
        .collect();
    let total: f32 = widths.iter().sum();
    if total <= f32::EPSILON {
        return vec![1. / graphemes.len() as f32; graphemes.len()];
    }
    widths.into_iter().map(|w| w / total).collect()
}

/// Add the caret stops of one shaped cluster. A cluster that stands for several characters,
/// a ligature, is divided between them by `face`'s own widths, evenly without a face.
fn push_clusters(
    out: &mut Vec<ClusterMetrics>,
    text: &str,
    range: Range<usize>,
    x: f32,
    advance: f32,
    rtl: bool,
    line: usize,
    face: Option<(&Face, f32)>,
) {
    let slice = &text[range.clone()];
    let n = if slice.len() <= 1 {
        slice.len()
    } else {
        slice.graphemes(true).count()
    };
    if n == 0 {
        return;
    }
    if n == 1 {
        out.push(ClusterMetrics {
            joined: range.clone(),
            range,
            line,
            x,
            width: advance,
            rtl,
            ligature: false,
        });
        return;
    }
    let graphemes: Vec<&str> = slice.graphemes(true).collect();
    let shares = match face {
        Some((face, px)) => ligature_shares(face, px, &graphemes),
        None => vec![1. / n as f32; n],
    };
    // Offsets of each part from the logical start of the cluster, which is the right edge
    // of a right-to-left one.
    let mut start = 0.;
    let mut at = 0;
    for (g, share) in graphemes.iter().zip(shares) {
        let w = advance * share;
        let cx = if rtl {
            x + advance - start - w
        } else {
            x + start
        };
        out.push(ClusterMetrics {
            range: range.start + at..range.start + at + g.len(),
            line,
            x: cx,
            width: w,
            rtl,
            ligature: true,
            joined: range.clone(),
        });
        start += w;
        at += g.len();
    }
}

impl Font {
    fn build(
        &self,
        text: &str,
        px: f32,
        options: &TextOptions,
        splits: &[Range<usize>],
    ) -> TextLayout {
        count_text(|work| work.shaped += 1);
        let mut extra_faces: Option<Vec<Arc<Face>>> = None;
        #[cfg(not(target_arch = "wasm32"))]
        if self.0.lazy_emoji
            && !text.is_ascii()
            && text.chars().any(|c| {
                emoji::is_emoji_candidate(c) && !self.0.faces.iter().any(|f| f.has(c))
            })
            && let Some(emoji) = emoji::system_face()
            && !self.0.faces.iter().any(|f| f.id == emoji.id)
        {
            let mut v = Vec::with_capacity(self.0.faces.len() + 1);
            v.extend(self.0.faces.iter().cloned());
            v.push(emoji);
            extra_faces = Some(v);
        }
        let faces: &[Arc<Face>] = extra_faces.as_deref().unwrap_or(&self.0.faces);
        let mut shaper = Shaper::new(
            faces,
            &self.0.features,
            splits,
            px,
            self.0.weight_em,
        );
        let primary = shaper.metrics[0];
        let wrapping = options.max_width.is_some() && options.wrap != TextWrap::None;
        let max = options.max_width.unwrap_or(f32::INFINITY);

        // Shape every paragraph and cut it into lines.
        let mut paras: Vec<Para> = Vec::new();
        let mut pending: Vec<PendingLine> = Vec::new();
        let mut offset = 0;
        for raw in text.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let para = shaper.shape_paragraph(text, offset..offset + line.len(), options, wrapping);
            let spans = if wrapping {
                break_lines(&para.units, max)
            } else {
                vec![0..para.units.len()]
            };
            for units in spans {
                let slice = &para.units[units.clone()];
                let trailing_from = slice
                    .iter()
                    .rposition(|u| !u.space)
                    .map_or(0, |last| last + 1);
                // In f32 the width of a line with tens of thousands of letters would be off by whole letters.
                let sum = |units: &[Unit]| units.iter().map(|u| f64::from(u.advance)).sum::<f64>() as f32;
                let (content, trailing) = (sum(&slice[..trailing_from]), sum(&slice[trailing_from..]));
                let mut m = primary;
                for u in slice.iter().filter(|u| !u.glyphs.is_empty()) {
                    let f = shaper.metrics[u.face as usize];
                    m.ascent = m.ascent.max(f.ascent);
                    m.descent = m.descent.max(f.descent);
                    m.gap = m.gap.max(f.gap);
                }
                pending.push(PendingLine {
                    para: paras.len(),
                    units,
                    content,
                    trailing,
                    ascent: m.ascent,
                    descent: m.descent,
                    gap: m.gap,
                });
            }
            paras.push(para);
            offset += raw.len() + 1;
        }

        // Place the lines.
        let widest = pending.iter().map(|l| l.content).fold(0., f32::max);
        let container = options.max_width.unwrap_or(widest);
        let mut result = TextLayout {
            line_height: primary.natural() * options.line_spacing,
            text_len: text.len(),
            rtl: paras.first().is_some_and(|p| p.rtl),
            ..Default::default()
        };
        let mut y = 0.;
        for (line_index, line) in pending.iter().enumerate() {
            let para = &paras[line.para];
            let units = &para.units[line.units.clone()];
            let natural = line.ascent + line.descent + line.gap;
            let height = natural * options.line_spacing;
            let baseline = y + (height - natural) / 2. + line.ascent;
            let free = (container - line.content).max(0.);
            let x = match (options.align, para.rtl) {
                (TextAlign::Center, _) => free / 2.,
                (TextAlign::Start, false) | (TextAlign::End, true) => 0.,
                (TextAlign::Start, true) | (TextAlign::End, false) => free,
            };
            // Trailing whitespace takes the paragraph's direction and hangs outside the box.
            let trailing_from = units
                .iter()
                .rposition(|u| !u.space)
                .map_or(0, |last| last + 1);
            let para_level = u8::from(para.rtl);
            let levels: Vec<u8> = units
                .iter()
                .enumerate()
                .map(|(i, u)| {
                    if i >= trailing_from {
                        para_level
                    } else {
                        u.level
                    }
                })
                .collect();
            let mut pen = f64::from(if para.rtl { x - line.trailing } else { x });
            let glyph_start = result.glyphs.len();
            let cluster_start = result.clusters.len();
            for i in visual_order(&levels) {
                let u = &units[i];
                let rtl = levels[i] % 2 == 1;
                push_clusters(
                    &mut result.clusters,
                    text,
                    u.range.clone(),
                    pen as f32,
                    u.advance,
                    rtl,
                    line_index,
                    (!u.glyphs.is_empty()).then(|| (&*faces[u.face as usize], px)),
                );
                let mut gx = pen as f32;
                for g in &para.glyphs[u.glyphs.clone()] {
                    result.glyphs.push(PositionedGlyph {
                        index: g.index,
                        cluster: u.range.start,
                        baseline: Vec2::new(gx + g.x_offset, baseline - g.y_offset),
                        advance: g.advance,
                        font: g.face,
                        line: line_index as u32,
                        rtl,
                    });
                    gx += g.advance;
                }
                pen += f64::from(u.advance);
            }
            result.clusters[cluster_start..].sort_by_key(|c| c.range.start);
            let range = match (units.first(), units.last()) {
                (Some(a), Some(b)) => a.range.start..b.range.end,
                _ => para.start..para.start,
            };
            result.lines.push(LineMetrics {
                range,
                glyphs: glyph_start..result.glyphs.len(),
                clusters: cluster_start..result.clusters.len(),
                top: y,
                height,
                baseline,
                x,
                width: line.content,
                rtl: para.rtl,
            });
            y += height;
        }
        let boxed =
            options.max_width.is_some() && (options.align != TextAlign::Start || result.rtl);
        result.size = Vec2::new(if boxed { container.max(widest) } else { widest }, y);
        result
    }
}

// ---------------------------------------------------------------------------------------------
// Glyph atlas
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: u32,
    index: u16,
    /// Pixels per em in quarter pixels.
    size: u16,
    /// Pen position inside the device pixel, in quarters (`0..4`).
    phase: u8,
    /// Whether x-height pixel-row hinting was applied (`0` or `1`).
    hint: u8,
    /// Synthetic horizontal bolding in eighth pixels.
    weight: u8,
    slanted: bool,
    /// `0` = grayscale, `1` = RGB ClearType LCD, `2` = BGR ClearType LCD.
    lcd: u8,
}
#[derive(Clone, Copy)]
struct Slot {
    color: bool,
    subpixel: bool,
    page: usize,
    source: Rect,
    offset: Vec2,
}
/// The picture of a glyph with its places in the pages.
enum Pieces {
    /// A glyph without ink.
    None,
    One(Image, Slot),
    Many(Vec<(Image, Slot)>),
}
impl Pieces {
    fn each(self, mut paint: impl FnMut(Image, Slot)) {
        match self {
            Self::None => {}
            Self::One(image, slot) => paint(image, slot),
            Self::Many(pieces) => pieces.into_iter().for_each(|(image, slot)| paint(image, slot)),
        }
    }
}
struct Page {
    image: Image,
    filter: Filter,
    last_use: u64,
}
#[derive(Default)]
struct Atlas {
    pages: Vec<Page>,
    /// A glyph without ink, like a space, is remembered as None.
    glyphs: HashMap<GlyphKey, Option<Slot>>,
    /// The pieces of glyphs that are larger than a page, such as a wide brace.
    cut: HashMap<GlyphKey, Box<[Slot]>>,
    clock: u64,
    evictions: u64,
    cursor_linear: Option<usize>,
    x_linear: u32,
    y_linear: u32,
    row_linear: u32,
    cursor_nearest: Option<usize>,
    x_nearest: u32,
    y_nearest: u32,
    row_nearest: u32,
}
fn atlas() -> &'static Mutex<Atlas> {
    static ATLAS: OnceLock<Mutex<Atlas>> = OnceLock::new();
    ATLAS.get_or_init(|| Mutex::new(Atlas::default()))
}

/// Resample a coverage bitmap rasterized at 3× horizontal subpixel resolution with a
/// fractional `phase / PHASES` pixel right shift, optional synthetic horizontal bolding
/// (`bold_px` in device pixels), and either grayscale box averaging (`lcd == 0`) or
/// FreeType's 5-tap `[8, 77, 86, 77, 8]` ClearType LCD filter (`lcd == 1` RGB, `2` BGR).
fn resample_subpixel_glyph(
    cells: &[u8],
    width: usize,
    height: usize,
    phase: usize,
    bold_px: f32,
    lcd: u8,
) -> (i32, usize, Vec<u8>) {
    let shift = (phase as f32) / (PHASES as f32);
    let pad = i32::from(lcd != 0);
    let extra_right = (shift + bold_px).ceil() as i32;
    let out_left = -pad;
    let out_width = (width as i32 + extra_right + pad - out_left).max(0) as usize;
    let bold_sub = bold_px.max(0.0) * 3.0;
    let bold_steps = bold_sub.ceil() as usize;
    let offset = (shift - out_left as f32) * 3.0;

    let mut row = vec![0u8; out_width * 3];
    let mut out = Vec::with_capacity(out_width * height * if lcd != 0 { 4 } else { 1 });

    for y in 0..height {
        let src = &cells[y * width * 3..(y + 1) * width * 3];
        let sample = |x: f32| -> f32 {
            let i = x.floor() as i32;
            let t = x - i as f32;
            let at = |idx: i32| -> f32 {
                if idx < 0 {
                    0.0
                } else {
                    src.get(idx as usize).copied().unwrap_or(0) as f32
                }
            };
            at(i) * (1.0 - t) + at(i + 1) * t
        };
        for (i, v) in row.iter_mut().enumerate() {
            let x = i as f32 - offset;
            let mut value = sample(x);
            for k in 1..=bold_steps {
                value = value.max(sample(x - (k as f32).min(bold_sub)));
            }
            *v = value.round().clamp(0.0, 255.0) as u8;
        }
        if lcd != 0 {
            const WEIGHTS: [u32; 5] = [8, 77, 86, 77, 8];
            for i in 0..out_width {
                let mut rgb = [0u8; 3];
                for (k, ch) in rgb.iter_mut().enumerate() {
                    let mut sum = 0u32;
                    for (j, &w) in WEIGHTS.iter().enumerate() {
                        let idx = (i * 3 + k + j).wrapping_sub(2);
                        sum += w * row.get(idx).copied().unwrap_or(0) as u32;
                    }
                    *ch = ((sum + 128) >> 8) as u8;
                }
                if lcd == 2 {
                    rgb.reverse();
                }
                let a = rgb[0].max(rgb[1]).max(rgb[2]);
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
            }
        } else {
            for p in row.chunks_exact(3) {
                out.push(((p[0] as u32 + p[1] as u32 + p[2] as u32 + 1) / 3) as u8);
            }
        }
    }
    (out_left, out_width, out)
}

/// X-height pixel-row hinting matching C# `GlyphOutlines.cs`: snaps the `'x'` glyph height
/// to the nearest whole pixel row so horizontal stems stay razor-sharp at low DPI.
fn hinted_px(face: &Face, px: f32, hint: bool) -> f32 {
    if !hint || face.color || !face.has('x') {
        return px;
    }
    let tall = face.char_metrics('x', px).bounds.height;
    if tall >= 3.0 {
        let snapped = (tall + 0.15).round();
        let ratio = (snapped / tall).clamp(0.88, 1.12);
        px * ratio
    } else {
        px
    }
}

impl Atlas {
    fn new_page(&mut self, filter: Filter) -> usize {
        let image = Image::from_rgba(PAGE, PAGE, vec![0; (PAGE * PAGE * 4) as usize], filter)
            .expect("atlas page dimensions");
        let page = Page {
            image,
            filter,
            last_use: self.clock,
        };
        let index = if self.pages.len() < MAX_PAGES {
            self.pages.push(page);
            self.pages.len() - 1
        } else {
            // Prefer replacing the oldest page with the same filter; otherwise replace global oldest.
            let oldest = (0..self.pages.len())
                .filter(|&i| self.pages[i].filter == filter)
                .min_by_key(|&i| self.pages[i].last_use)
                .or_else(|| (0..self.pages.len()).min_by_key(|&i| self.pages[i].last_use))
                .unwrap_or(0);
            self.pages[oldest] = page;
            self.glyphs
                .retain(|_, s| s.is_some_and(|s| s.page != oldest));
            self.cut
                .retain(|_, slots| slots.iter().all(|slot| slot.page != oldest));
            if self.cursor_linear == Some(oldest) {
                self.cursor_linear = None;
            }
            if self.cursor_nearest == Some(oldest) {
                self.cursor_nearest = None;
            }
            self.evictions += 1;
            oldest
        };
        match filter {
            Filter::Linear => {
                self.cursor_linear = Some(index);
                self.x_linear = 1;
                self.y_linear = 1;
                self.row_linear = 0;
            }
            Filter::Nearest => {
                self.cursor_nearest = Some(index);
                self.x_nearest = 1;
                self.y_nearest = 1;
                self.row_nearest = 0;
            }
        }
        index
    }
    fn place(&mut self, w: u32, h: u32, filter: Filter) -> Option<(usize, u32, u32)> {
        if w + 2 > PAGE || h + 2 > PAGE {
            return None;
        }
        let cursor = match filter {
            Filter::Linear => self.cursor_linear,
            Filter::Nearest => self.cursor_nearest,
        };
        let mut page = match cursor {
            Some(idx) if idx < self.pages.len() && self.pages[idx].filter == filter => idx,
            _ => self.new_page(filter),
        };
        let (cx, cy, crow) = match filter {
            Filter::Linear => (&mut self.x_linear, &mut self.y_linear, &mut self.row_linear),
            Filter::Nearest => (&mut self.x_nearest, &mut self.y_nearest, &mut self.row_nearest),
        };
        if *cx + w + 1 > PAGE {
            *cx = 1;
            *cy += *crow + 2;
            *crow = 0;
        }
        if *cy + h + 1 > PAGE {
            page = self.new_page(filter);
            let (cx, cy, crow) = match filter {
                Filter::Linear => (&mut self.x_linear, &mut self.y_linear, &mut self.row_linear),
                Filter::Nearest => (&mut self.x_nearest, &mut self.y_nearest, &mut self.row_nearest),
            };
            let at = (page, *cx, *cy);
            *cx += w + 2;
            *crow = (*crow).max(h);
            return Some(at);
        }
        let at = (page, *cx, *cy);
        *cx += w + 2;
        *crow = (*crow).max(h);
        Some(at)
    }
    /// Puts a picture into the pages, in pieces if it is larger than one, and remembers it.
    fn keep(&mut self, key: GlyphKey, w: usize, h: usize, rgba: &[u8], subpixel: bool, offset: Vec2) -> Pieces {
        let filter = if subpixel { Filter::Nearest } else { Filter::Linear };
        if w == 0 || h == 0 || w * h > LARGEST_CUT {
            self.glyphs.insert(key, None);
            return Pieces::None;
        }
        if let Some((page, x, y)) = self.place(w as u32, h as u32, filter) {
            let image = self.pages[page].image.clone();
            image
                .update(x, y, w as u32, h as u32, rgba)
                .expect("glyph region fits in its page");
            let source = Rect::new(x as f32, y as f32, w as f32, h as f32);
            let slot = Slot { color: false, subpixel, page, source, offset };
            self.pages[page].last_use = self.clock;
            self.glyphs.insert(key, Some(slot));
            return Pieces::One(image, slot);
        }
        let most = PAGE as usize - 2;
        let mut slots = Vec::with_capacity(w.div_ceil(most) * h.div_ceil(most));
        for top in (0..h).step_by(most) {
            for left in (0..w).step_by(most) {
                let (width, height) = ((w - left).min(most), (h - top).min(most));
                let Some((page, x, y)) = self.place(width as u32, height as u32, filter) else {
                    continue;
                };
                // With a border of what lies next to it, so that nothing shows between two pieces that are sampled
                // between their pixels.
                let mut pixels = Vec::with_capacity((width + 2) * (height + 2) * 4);
                for row in top as isize - 1..=(top + height) as isize {
                    for column in left as isize - 1..=(left + width) as isize {
                        let inside = (0..h as isize).contains(&row) && (0..w as isize).contains(&column);
                        let at = (row.max(0) as usize * w + column.max(0) as usize) * 4;
                        let pixel = rgba.get(at..at + 4).filter(|_| inside);
                        pixels.extend_from_slice(pixel.unwrap_or(&[0; 4]));
                    }
                }
                self.pages[page]
                    .image
                    .update(x - 1, y - 1, width as u32 + 2, height as u32 + 2, &pixels)
                    .expect("glyph region fits in its page");
                self.pages[page].last_use = self.clock;
                slots.push(Slot {
                    color: false,
                    subpixel,
                    page,
                    source: Rect::new(x as f32, y as f32, width as f32, height as f32),
                    offset: offset + Vec2::new(left as f32, top as f32),
                });
            }
        }
        self.cut.insert(key, slots.into());
        self.known(&key).unwrap_or(Pieces::None)
    }
    /// What was kept for a key.
    fn known(&mut self, key: &GlyphKey) -> Option<Pieces> {
        if let Some(entry) = self.glyphs.get(key) {
            let Some(slot) = *entry else {
                return Some(Pieces::None);
            };
            self.pages[slot.page].last_use = self.clock;
            return Some(Pieces::One(self.pages[slot.page].image.clone(), slot));
        }
        let slots = self.cut.get(key)?;
        let mut pieces = Vec::with_capacity(slots.len());
        for slot in slots {
            let page = &mut self.pages[slot.page];
            page.last_use = self.clock;
            pieces.push((page.image.clone(), *slot));
        }
        Some(Pieces::Many(pieces))
    }
    /// The distance field of a glyph for text larger than [`LARGEST_BITMAP`]: rasterized once at the
    /// field size of the HUD fonts and shared by every size above it, so large text costs a quad
    /// per glyph, stays sharp at any size and is not limited by the page.
    fn field_glyph(&mut self, face: &Face, index: u16, slanted: bool) -> Pieces {
        use crate::distance_field::{FIELD_EM, SPREAD};
        self.clock += 1;
        let key = GlyphKey {
            face: face.id,
            index,
            size: 0,
            phase: 0,
            hint: 0,
            weight: 0,
            slanted,
            lcd: 0,
        };
        if let Some(known) = self.known(&key) {
            return known;
        }
        if face.is_too_large(index, FIELD_EM as f32) {
            self.glyphs.insert(key, None);
            return Pieces::None;
        }
        let (m, coverage) = face.rasterize(index, FIELD_EM as f32, slanted);
        if m.width == 0 || m.height == 0 {
            self.glyphs.insert(key, None);
            return Pieces::None;
        }
        let pad = SPREAD as usize;
        let (w, h) = (m.width + 2 * pad, m.height + 2 * pad);
        let mut inside = vec![false; w * h];
        for (i, alpha) in coverage.iter().enumerate() {
            inside[(i / m.width + pad) * w + pad + i % m.width] = *alpha >= 128;
        }
        let field = crate::signed_distance_field(&inside, w as u32, h as u32, SPREAD);
        if field.len() != w * h {
            return Pieces::None;
        }
        let mut rgba = Vec::with_capacity(field.len() * 4);
        for d in &field {
            rgba.extend_from_slice(&[255, 255, 255, *d]);
        }
        let offset = Vec2::new(
            m.xmin as f32 - pad as f32,
            -(m.ymin as f32 + m.height as f32 + pad as f32),
        );
        self.keep(key, w, h, &rgba, false, offset)
    }
    /// The picture of a glyph, rasterized the first time it is wanted.
    #[allow(clippy::too_many_arguments)]
    fn glyph(
        &mut self,
        face: &Face,
        index: u16,
        size: u16,
        phase: u8,
        hint: bool,
        weight: u8,
        slanted: bool,
        lcd: u8,
    ) -> Pieces {
        self.clock += 1;
        let use_lcd = if face.color { 0 } else { lcd };
        let use_hint = !face.color && hint;
        let use_weight = if face.color { 0 } else { weight };
        let key = GlyphKey {
            face: face.id,
            index,
            size,
            phase,
            hint: u8::from(use_hint),
            weight: use_weight,
            slanted: slanted && !face.color,
            lcd: use_lcd,
        };
        if let Some(known) = self.known(&key) {
            return known;
        }
        count_text(|work| work.rastered += 1);
        let base_px = size as f32 / 4.;
        if let Some((w, h, offset, pixels)) = emoji::raster(face, index, base_px) {
            let Some((page, x, y)) = self.place(w, h, Filter::Linear) else {
                return Pieces::None;
            };
            let image = self.pages[page].image.clone();
            if image.update(x, y, w, h, &pixels).is_err() {
                return Pieces::None;
            }
            let slot = Slot {
                page,
                source: Rect::new(x as f32, y as f32, w as f32, h as f32),
                offset,
                color: true,
                subpixel: false,
            };
            self.pages[page].last_use = self.clock;
            self.glyphs.insert(key, Some(slot));
            return Pieces::One(image, slot);
        }
        let px = hinted_px(face, base_px, use_hint);
        if face.is_too_large(index, px) {
            self.glyphs.insert(key, None);
            return Pieces::None;
        }
        let bold_px = use_weight as f32 / 8.0;
        let (m, left_adj, w, rgba) = if phase == 0 && bold_px == 0.0 && use_lcd == 0 {
            let (m, c) = face.rasterize(index, px, slanted);
            let mut rgba = Vec::with_capacity(c.len() * 4);
            for a in &c {
                rgba.extend_from_slice(&[255, 255, 255, *a]);
            }
            (m, 0i32, m.width, rgba)
        } else {
            let (m, cells) = face.rasterize_subpixel(index, px, slanted);
            if m.width == 0 || m.height == 0 {
                self.glyphs.insert(key, None);
                return Pieces::None;
            }
            let (left_adj, w, data) =
                resample_subpixel_glyph(&cells, m.width, m.height, phase as usize, bold_px, use_lcd);
            let rgba = if use_lcd != 0 {
                data
            } else {
                let mut buf = Vec::with_capacity(data.len() * 4);
                for a in &data {
                    buf.extend_from_slice(&[255, 255, 255, *a]);
                }
                buf
            };
            (m, left_adj, w, rgba)
        };
        let h = m.height;
        let offset = Vec2::new((m.xmin + left_adj) as f32, -(m.ymin as f32 + h as f32));
        self.keep(key, w, h, &rgba, use_lcd != 0, offset)
    }
}

/// Compute atlas raster size (`px * 4` fixed-point) and the logical-per-device-pixel placement
/// factor for `draw_text`.
///
/// Under pure translation (`axis_aligned == true`) at UI/editor sizes (`<= SUBPIXEL_MAX_PX`
/// physical pixels), glyphs are rasterized at whole physical device pixels so `factor * density`
/// equals `1.0` exactly—zero post-rasterization vertical resampling and crisp 1:1 texel alignment.
/// An `exact` font keeps its size to a quarter of a pixel and is placed the same way.
fn glyph_raster_params(px: f32, density: f32, axis_aligned: bool, exact: bool) -> (u16, f32) {
    let phys_px = px * density;
    if axis_aligned && phys_px <= SUBPIXEL_MAX_PX {
        let quarters = if exact {
            (phys_px * 4.0).round()
        } else {
            phys_px.round() * 4.0
        };
        (quarters.clamp(if exact { 1.0 } else { 4.0 }, MAX_RASTER * 4.0) as u16, 1.0 / density)
    } else {
        let size = (phys_px.min(MAX_RASTER) * 4.0)
            .round()
            .clamp(1.0, MAX_RASTER * 4.0);
        (size as u16, px / (size / 4.0))
    }
}

/// Snap a line baseline Y coordinate once to an exact integer physical device pixel so every
/// glyph sharing the line sits on the same scanline.
fn snap_baseline_phys_y(origin_y: f32, baseline_y: f32, factor: f32) -> f32 {
    ((origin_y + baseline_y) / factor).round()
}

impl Canvas {
    /// Paint shaped text from its top left. Returns the logical layout size.
    pub fn text(&mut self, font: &Font, text: &str, at: Vec2, px: f32, color: Color) -> Vec2 {
        let layout = font.layout_shared(text, px, &TextOptions::default());
        let density = (self.pixel_scale() * self.scale_hint()).max(1.0);
        self.draw_text(font, &layout, at, px, density, color);
        layout.size
    }
    /// Paint text laid out with options, such as a wrapped or aligned block.
    pub fn text_with(
        &mut self,
        font: &Font,
        text: &str,
        at: Vec2,
        px: f32,
        options: &TextOptions,
        color: Color,
    ) -> Vec2 {
        let layout = font.layout_shared(text, px, options);
        let density = (self.pixel_scale() * self.scale_hint()).max(1.0);
        self.draw_text(font, &layout, at, px, density, color);
        layout.size
    }
    /// Layout is in logical units. UI/editor text under pure translation is rasterized at whole
    /// physical device pixels (`raster_scale == 1.0`), each line's baseline is snapped once to an
    /// integer physical pixel, and glyph X uses quarter-pixel phase binning on the physical grid,
    /// with x-height pixel-row hinting and ClearType LCD subpixel rendering on Windows `< 1.5x` DPI.
    pub fn draw_text(
        &mut self,
        font: &Font,
        layout: &TextLayout,
        at: Vec2,
        px: f32,
        density: f32,
        color: Color,
    ) {
        if !density.is_finite() || density <= 0. || px <= 0. || !px.is_finite() {
            return;
        }
        let phys_px = px * density;
        let axis_aligned = self.is_axis_aligned_1x();
        let (size, factor) = glyph_raster_params(px, density, axis_aligned, font.0.exact);
        let field = phys_px > LARGEST_BITMAP;
        let hint = density <= HINT_MAX_DENSITY && !font.0.exact;
        let weight = ((phys_px * font.0.weight_em) * 8.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let subpixel_ok = (factor * density - 1.0).abs() <= 0.005
            && phys_px <= SUBPIXEL_MAX_PX
            && axis_aligned
            && self.current_opacity() >= 0.999
            && color.a >= 0.999;
        // A translation is part of where a glyph lands on the display, so it is snapped with it:
        // a picture of one texel a pixel then samples texel centres however far it was moved.
        let shift = if axis_aligned && (factor * density - 1.0).abs() <= 0.005 {
            self.translation()
        } else {
            Vec2::ZERO
        };
        let lcd = if subpixel_ok {
            active_lcd_order(density)
        } else {
            0
        };
        let mut subpixel_run = std::mem::take(&mut self.glyph_run);
        // Letters of the pieces before this one in a row, which are not drawn yet.
        let mut earlier = subpixel_run.len();
        // Cache the snapped physical baseline per line so every glyph on a line shares one scanline.
        let mut snapped_line: Option<(u32, f32, f32)> = None;
        let mut atlas = locked(atlas());
        #[cfg(not(target_arch = "wasm32"))]
        let mut lazy_emoji_face: Option<Arc<Face>> = None;
        for g in &layout.glyphs {
            let face = match font.0.faces.get(g.font as usize) {
                Some(f) => f,
                None if font.0.lazy_emoji && g.font as usize == font.0.faces.len() => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        if lazy_emoji_face.is_none() {
                            lazy_emoji_face = emoji::system_face();
                        }
                        let Some(f) = lazy_emoji_face.as_ref() else {
                            continue;
                        };
                        f
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        continue;
                    }
                }
                None => continue,
            };
            if field && !face.color {
                self.finish_glyphs(&mut subpixel_run, &mut earlier);
                // Large letters are exact in place and in size, there is no pixel grid to keep to.
                use crate::distance_field::{FIELD_EM, SPREAD};
                let k = px / FIELD_EM as f32;
                // A heavier letter grows by half of its weight to each side here, and to the right alone when it is a
                // bitmap, so it is moved by that half to stand in the same place.
                let half = font.0.weight_em * 0.5;
                atlas.field_glyph(face, g.index, font.0.slanted).each(|image, slot| {
                    let pos = at + g.baseline + slot.offset * k + Vec2::X * half * px;
                    self.sdf_sprite_with_bias(
                        &image,
                        slot.source,
                        Rect::from_min_size(pos, slot.source.size() * k),
                        color,
                        SPREAD as f32,
                        false,
                        half * FIELD_EM as f32 / (2 * SPREAD) as f32,
                    );
                });
                continue;
            }
            let x_phys = (shift.x + at.x + g.baseline.x) / factor;
            let quarters = (x_phys * PHASES as f32).round();
            let whole = (quarters / PHASES as f32).floor();
            let phase = (quarters - whole * PHASES as f32) as u8;
            let baseline_phys_y = match snapped_line {
                Some((line, raw_y, snapped_y))
                    if line == g.line && (g.baseline.y - raw_y).abs() <= 1.0e-3 =>
                {
                    snapped_y
                }
                _ => {
                    let snapped_y = snap_baseline_phys_y(shift.y + at.y, g.baseline.y, factor);
                    snapped_line = Some((g.line, g.baseline.y, snapped_y));
                    snapped_y
                }
            };
            atlas.glyph(face, g.index, size, phase, hint, weight, font.0.slanted, lcd).each(|image, slot| {
                let pos = Vec2::new(
                    (whole + slot.offset.x) * factor,
                    (baseline_phys_y + slot.offset.y) * factor,
                ) - shift;
                let dest = Rect::from_min_size(pos, slot.source.size() * factor);
                if slot.color {
                    self.finish_glyphs(&mut subpixel_run, &mut earlier);
                    self.sprite(&image, slot.source, dest, Color::rgba(1., 1., 1., color.a));
                } else if slot.subpixel {
                    if self.glyph_row.and_then(|row| row.area).is_some_and(|area| area.intersects(dest)) {
                        self.finish_glyphs(&mut subpixel_run, &mut earlier);
                    }
                    subpixel_run.push((image, slot.source, dest, color));
                } else {
                    self.finish_glyphs(&mut subpixel_run, &mut earlier);
                    self.glyph_sprite(&image, slot.source, dest, color);
                }
            });
        }
        drop(atlas);
        if let Some(row) = &mut self.glyph_row {
            let new = subpixel_run[earlier..].iter().map(|letter| letter.2);
            row.area = row.area.into_iter().chain(new).reduce(|area, letter| area.union(letter));
        } else {
            self.subpixel_glyph_batch(&subpixel_run);
            subpixel_run.clear();
        }
        self.glyph_run = subpixel_run;
    }
    /// Fill the boxes of a selected byte range of a layout drawn at a position.
    pub fn draw_selection(
        &mut self,
        layout: &TextLayout,
        range: Range<usize>,
        at: Vec2,
        color: Color,
    ) {
        for r in layout.selection_rects(range) {
            self.fill_rect(Rect::new(r.x + at.x, r.y + at.y, r.width, r.height), color);
        }
    }
}
#[cfg(test)]
mod hidpi_text_tests {
    use super::*;

    #[test]
    fn hidpi_4k_text_rasterizes_at_exact_whole_physical_pixels() {
        for (px, density, expected_phys_px) in [
            (14.0_f32, 1.5_f32, 21.0_f32),
            (16.0, 1.5, 24.0),
            (14.0, 2.0, 28.0),
            (16.0, 2.0, 32.0),
            (28.0, 2.0, 56.0),
            (14.0, 1.75, 25.0),
        ] {
            let (size_q4, factor) = glyph_raster_params(px, density, true, false);
            let raster_px = f32::from(size_q4) / 4.0;
            assert!(
                (raster_px - expected_phys_px).abs() <= 1.0e-3,
                "px={px} density={density}: expected {expected_phys_px}, got {raster_px}"
            );
            assert!(
                (factor * density - 1.0).abs() <= 1.0e-4,
                "px={px} density={density}: raster_scale={} != 1.0",
                factor * density
            );
            let y1 = snap_baseline_phys_y(10.2, 13.0, factor);
            let y2 = snap_baseline_phys_y(10.2, 13.0, factor);
            assert_eq!(y1, y2);
            assert_eq!(y1.fract(), 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb_to_linear_ch(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).max(0.0).powf(2.4)
        }
    }

    fn linear_to_srgb_ch(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }

    /// Mirrors `canvas.wgsl`'s `glyph_gamma` + `glyph_coverage_curve3` + 2-pass SubpixelErase/SubpixelInk.
    fn eval_subpixel_blend(dst: [f32; 4], ink_srgb: [f32; 4], cov: [f32; 3], srgb_target: bool) -> [f32; 4] {
        let light = (0.2126 * ink_srgb[0] + 0.7152 * ink_srgb[1] + 0.0722 * ink_srgb[2]).clamp(0.0, 1.0);
        let gamma = if srgb_target {
            0.88 + (1.62 - 0.88) * light
        } else {
            1.15 + (0.80 - 1.15) * light
        };
        let mut erase = [0.0f32; 3];
        for i in 0..3 {
            let c = cov[i].clamp(0.0, 1.0);
            let lifted = (c * 1.5 / (c * 0.5 + 1.0)).clamp(0.0, 1.0);
            erase[i] = lifted.powf(gamma) * ink_srgb[3];
        }
        let ink = if srgb_target {
            [
                srgb_to_linear_ch(ink_srgb[0]),
                srgb_to_linear_ch(ink_srgb[1]),
                srgb_to_linear_ch(ink_srgb[2]),
            ]
        } else {
            [ink_srgb[0], ink_srgb[1], ink_srgb[2]]
        };
        let max_e = erase[0].max(erase[1]).max(erase[2]);
        // Pass 1: SubpixelErase (Zero, OneMinusSrc; alpha Zero, One)
        let after_erase = [
            dst[0] * (1.0 - erase[0]),
            dst[1] * (1.0 - erase[1]),
            dst[2] * (1.0 - erase[2]),
            dst[3],
        ];
        // Pass 2: SubpixelInk (One, One; alpha One, OneMinusSrcAlpha)
        [
            after_erase[0] + ink[0] * erase[0],
            after_erase[1] + ink[1] * erase[1],
            after_erase[2] + ink[2] * erase[2],
            max_e + after_erase[3] * (1.0 - max_e),
        ]
    }

    #[test]
    fn default_font_includes_codicon_fallback() {
        let font = Font::default();
        assert!(font.has_glyph('\u{ea60}'), "Font::default() must include Codicon fallback");
    }

    #[test]
    fn synthetic_weight_widens_advances() {
        let reg = Font::inter();
        let semi = reg.semibold();
        let bold = reg.bold();
        let w_reg = reg.layout("Settings", 14.0).size.x;
        let w_semi = semi.layout("Settings", 14.0).size.x;
        let w_bold = bold.layout("Settings", 14.0).size.x;
        assert!(w_semi > w_reg, "semibold ({w_semi}) > regular ({w_reg})");
        assert!(w_bold > w_semi, "bold ({w_bold}) > semibold ({w_semi})");
    }

    #[test]
    fn large_letters_are_as_heavy_as_small_ones() {
        let regular = Font::inter();
        let drawn = |font: &Font| {
            let layout = font.layout("I", 200.0);
            let mut canvas = Canvas::new();
            canvas.draw_text(font, &layout, Vec2::ZERO, 200.0, 1.0, Color::WHITE);
            let bounds: Vec<Rect> = canvas.quad_geometry().map(|(_, bounds)| bounds).collect();
            assert_eq!(bounds.len(), 1);
            (bounds[0], Canvas::render_snapshots([&canvas]).concat().join("\n"))
        };
        let ((thin, thin_quad), (bold, bold_quad)) = (drawn(&regular), drawn(&regular.bold()));
        assert!((bold.x - thin.x - 200.0 * 0.024).abs() < 1.0e-3, "{thin:?} {bold:?}");
        // The threshold is the second of the style.
        assert!(thin_quad.contains("style: [0.0, 0.0, 4.0"), "{thin_quad}");
        assert!(!bold_quad.contains("style: [0.0, 0.0, 4.0"), "{bold_quad}");
    }

    #[test]
    fn phases_and_lcd_filter_produce_neutral_grey_for_uniform_coverage() {
        assert_eq!(PHASES, 4);
        // 6 full pixels wide (18 subpixels) of solid 200 coverage.
        let cells = vec![200u8; 18];
        let (_left, out_w, rgba) = resample_subpixel_glyph(&cells, 6, 1, 0, 0.0, 1);
        assert!(out_w >= 6);
        let mid = &rgba[3 * 4..4 * 4];
        assert_eq!(mid[0], mid[1]);
        assert_eq!(mid[1], mid[2]);
        assert!((mid[0] as i32 - 200).abs() <= 1, "got {:?}", mid);
    }

    #[test]
    fn ui_text_snaps_to_whole_physical_pixels_and_shared_line_baseline() {
        for density in [1.0f32, 1.25, 1.5, 2.0] {
            for px in [11.0f32, 12.0, 13.0, 14.0, 14.4, 15.0, 16.0] {
                let (size, factor) = glyph_raster_params(px, density, true, false);
                assert_eq!(
                    size % 4,
                    0,
                    "UI text px={px} density={density} must rasterize at whole physical pixels, got size={size}"
                );
                let raster_scale = factor * density;
                assert!(
                    (raster_scale - 1.0).abs() <= 1.0e-5,
                    "raster_scale must be 1.0 for px={px} density={density}, got {raster_scale}"
                );
                let snapped_y = snap_baseline_phys_y(10.35, 12.4, factor);
                assert_eq!(snapped_y, snapped_y.round());
            }
        }
        // Verify every glyph in a single-line word shares the exact same baseline scanline.
        let font = Font::mono();
        let layout = font.layout("arrange.rs", 14.4);
        assert!(!layout.glyphs.is_empty());
        let first_y = layout.glyphs[0].baseline.y;
        for g in &layout.glyphs {
            assert!((g.baseline.y - first_y).abs() <= 1.0e-4);
        }
        let mut canvas = Canvas::new();
        canvas.set_pixel_scale(1.0);
        canvas.draw_text(&font, &layout, Vec2::new(10.2, 20.4), 14.4, 1.0, Color::WHITE);
    }

    #[test]
    fn translated_text_lands_on_whole_device_pixels() {
        let font = Font::mono();
        let layout = font.layout("stem", 13.0);
        for density in [1.0_f32, 1.5, 1.75, 2.0] {
            let mut canvas = Canvas::new();
            canvas.set_pixel_scale(density);
            let shift = glam::Affine2::from_translation(Vec2::new(0.3, 7.45));
            canvas.transformed(shift, |canvas| {
                canvas.draw_text(&font, &layout, Vec2::new(4.1, 9.7), 13.0, density, Color::WHITE);
            });
            let mut glyphs = 0;
            for (_, quad) in canvas.quad_geometry() {
                for edge in [quad.x, quad.y, quad.right(), quad.bottom()] {
                    let pixels = edge * density;
                    assert!(
                        (pixels - pixels.round()).abs() < 1.0e-2,
                        "{edge} at {density}"
                    );
                }
                glyphs += 1;
            }
            assert!(glyphs >= 4, "{glyphs} at {density}");
        }
    }

    #[test]
    fn subpixel_erase_ink_blend_math_matches_srgb_and_transparent() {
        let dark_bg_srgb = [0x16 as f32 / 255.0, 0x19 as f32 / 255.0, 0x20 as f32 / 255.0, 1.0];
        let dark_bg_lin = [
            srgb_to_linear_ch(dark_bg_srgb[0]),
            srgb_to_linear_ch(dark_bg_srgb[1]),
            srgb_to_linear_ch(dark_bg_srgb[2]),
            1.0,
        ];
        let light_ink = [0xF0 as f32 / 255.0, 0xF6 as f32 / 255.0, 0xFC as f32 / 255.0, 1.0];
        let light_bg_srgb = [0xF5 as f32 / 255.0, 0xF6 as f32 / 255.0, 0xF8 as f32 / 255.0, 1.0];
        let light_bg_lin = [
            srgb_to_linear_ch(light_bg_srgb[0]),
            srgb_to_linear_ch(light_bg_srgb[1]),
            srgb_to_linear_ch(light_bg_srgb[2]),
            1.0,
        ];
        let dark_ink = [0x18 as f32 / 255.0, 0x1A as f32 / 255.0, 0x1F as f32 / 255.0, 1.0];

        // 1. Opaque dark bg: valid bounds, no overshoot, halo suppressed vs raw linear blend.
        let fringe = eval_subpixel_blend(dark_bg_lin, light_ink, [0.15, 0.15, 0.15], true);
        let raw_lin = dark_bg_lin[0] * (1.0 - 0.15) + srgb_to_linear_ch(light_ink[0]) * 0.15;
        assert!(fringe[3] == 1.0);
        assert!(linear_to_srgb_ch(fringe[0]) < linear_to_srgb_ch(raw_lin), "light-on-dark fringe halo must be suppressed");

        // 2. Opaque light bg: crisp dark-on-light, valid bounds.
        let on_light = eval_subpixel_blend(light_bg_lin, dark_ink, [0.5, 0.5, 0.5], true);
        assert!((on_light[3] - 1.0).abs() < 1e-6);
        assert!(on_light[0] > 0.0 && on_light[0] < light_bg_lin[0]);

        // 3. Transparent bg: strictly premultiplied (rgb <= alpha) and neutral when R==G==B.
        let trans = eval_subpixel_blend([0.0, 0.0, 0.0, 0.0], [1.0, 1.0, 1.0, 1.0], [0.4, 0.4, 0.4], true);
        assert!((trans[0] - trans[1]).abs() < 1e-6 && (trans[1] - trans[2]).abs() < 1e-6);
        assert!(trans[0] <= trans[3] + 1e-6 && trans[3] > 0.0 && trans[3] < 1.0);

        // 4. Non-sRGB target neutral grey & zero overshoot.
        let linear_out = eval_subpixel_blend(dark_bg_srgb, [1.0, 1.0, 1.0, 1.0], [0.6, 0.6, 0.6], false);
        assert!(linear_out[0] <= 1.0 && (linear_out[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn shapes_multiline_text_and_reuses_atlas() {
        let font = Font::inter();
        let p = font.layout("café\r\nZ", 19.);
        assert!(p.size.x > 20.);
        assert_eq!(p.size.y, p.line_height * 2.);
        assert_eq!(p.glyphs.last().unwrap().cluster, 7);
        let mut c = Canvas::new();
        c.text(&font, "Horizon", Vec2::ZERO, 16., Color::WHITE);
        c.text(&font, "Horizon", Vec2::Y * 22., 16., Color::WHITE);
        let expected_batches = if active_lcd_order(1.0) != 0 { 4 } else { 1 };
        assert_eq!(c.batch_count(), expected_batches);
        assert!(c.len() >= 12);
        let mono = Font::mono();
        assert!((mono.measure("WW", 16.).x - mono.measure("ii", 16.).x).abs() < 0.001);
    }

    const TEXTS: [&str; 5] = [
        "a => b !== c",
        "ffi -> <= www",
        "abc \u{5d0}\u{5d1}\u{5d2} def",
        "\u{5d0}\u{5d1} abc \u{5d2}\u{5d3} 12",
        "e\u{301}x\u{1f468}\u{200d}\u{1f469}y \u{ea60}z",
    ];
    fn mixed() -> Font {
        Font::inter()
            .with_fallback(&Font::icons())
            .with_fallback(&Font::mono())
    }
    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn features_default_to_the_original_shaping_and_make_a_font_of_their_own() {
        let font = Font::cascadia_mono();
        assert_eq!(FontFeatures::default(), FontFeatures::ligated());
        assert_eq!(font.features(), &FontFeatures::ligated());
        assert_eq!(font.with_features(FontFeatures::default()).id(), font.id());
        let plain = font.with_features(FontFeatures::plain());
        assert_ne!(plain.id(), font.id());
        assert_eq!(plain.face_count(), font.face_count());
        assert!(!plain.features().joins_characters());
        assert!(font.features().joins_characters());
        // A fallback chain built from a plain font stays plain
        let chain = plain.with_fallback(&Font::icons());
        assert_eq!(chain.features(), plain.features());
        assert_eq!(chain.face_count(), 2);
        // Tags that join characters count, whatever the flags say
        let custom = FontFeatures {
            custom: vec![(*b"dlig", 1)],
            ..FontFeatures::plain()
        };
        assert!(custom.joins_characters());
    }

    #[test]
    fn layouts_are_cached_per_shape_mode() {
        let ligated = Font::inter();
        let plain = ligated.with_features(FontFeatures::plain());
        let options = TextOptions::default();
        let a = ligated.layout_shared("ffi -> fl", 16., &options);
        let b = plain.layout_shared("ffi -> fl", 16., &options);
        assert!(!Arc::ptr_eq(&a, &b));
        assert!(Arc::ptr_eq(
            &a,
            &ligated.layout_shared("ffi -> fl", 16., &options)
        ));
        assert!(Arc::ptr_eq(
            &b,
            &plain.layout_shared("ffi -> fl", 16., &options)
        ));
    }

    #[test]
    fn plain_features_shape_one_glyph_and_one_stop_per_character() {
        for font in [Font::cascadia_mono(), Font::inter(), Font::mono()] {
            let plain = font.with_features(FontFeatures::plain());
            for text in ["=>", "!==", "->", "<=", "ffi", "www", "fi fl"] {
                let layout = plain.layout(text, 18.);
                let characters = text.chars().count();
                assert_eq!(layout.glyphs.len(), characters, "{text:?}");
                assert_eq!(layout.clusters.len(), characters, "{text:?}");
                assert!(layout.clusters.iter().all(|c| !c.ligature), "{text:?}");
                assert!(layout.ligature_at(0).is_none(), "{text:?}");
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn emoji_candidate_skips_ascii_latin_and_pua_icons() {
        assert!(!emoji::is_emoji_candidate('A'));
        assert!(!emoji::is_emoji_candidate('é'));
        assert!(!emoji::is_emoji_candidate('\u{EA60}')); // Codicon PUA
        assert!(!emoji::is_emoji_candidate('\u{E600}')); // Devicon PUA
        assert!(emoji::is_emoji_candidate('🚀'));
        let ui = Font::ui();
        assert!(ui.0.lazy_emoji);
        let _ = ui.layout("Hello, Hex! \u{EA60} \u{E600}", 14.0);
        assert!(
            !Font::system_emoji_loaded(),
            "seguiemj.ttf / system emoji font must not load for ASCII or icon codepoints"
        );
        let _ = ui.layout("🚀", 14.0);
        if emoji::system_paths(
            std::env::var_os("WINDIR").as_deref().map(std::path::Path::new),
            std::env::var_os("HOME").as_deref().map(std::path::Path::new),
        )
        .iter()
        .any(|p| p.exists())
        {
            assert!(
                Font::system_emoji_loaded(),
                "system emoji font should load lazily on first emoji layout"
            );
        }
    }

    #[test]
    fn a_ligature_under_the_caret_is_shaped_apart_and_one_clear_of_it_is_the_same_layout() {
        let options = TextOptions::default();
        for font in [Font::cascadia_mono(), Font::inter()] {
            for text in ["a => b !== c", "ffi -> <= www", "ffi", ""] {
                let base = font.layout_shared(text, 18., &options);
                assert!(Arc::ptr_eq(
                    &font.layout_at_caret(text, 18., &options, None),
                    &base
                ));
                for caret in 0..=text.len() {
                    let at = font.layout_at_caret(text, 18., &options, Some(caret));
                    assert_eq!(at.text_len, text.len());
                    assert!(at.ligature_at(caret).is_none(), "{text:?} {caret}");
                    match base.ligature_at(caret) {
                        None => assert!(Arc::ptr_eq(&at, &base), "{text:?} {caret}"),
                        Some(joined) => {
                            // The C# rule: the first to the last character of the ligature cut it
                            assert!(joined.start <= caret && caret < joined.end);
                            assert!(joined.len() > 1);
                            assert!(at.glyphs.len() > base.glyphs.len(), "{text:?} {caret}");
                            // Asked again, the same split layout
                            let again = font.layout_at_caret(text, 18., &options, Some(caret));
                            assert!(Arc::ptr_eq(&at, &again));
                        }
                    }
                }
            }
        }
    }

    /// What measuring, hit testing and drawing agree on: the glyphs of a stop are where its box is.
    fn assert_drawing_matches_stops(layout: &TextLayout, what: &str) {
        for g in &layout.glyphs {
            if g.advance < 0.01 {
                continue;
            }
            let own: Vec<&ClusterMetrics> = layout
                .clusters
                .iter()
                .filter(|c| c.line == g.line as usize && c.joined.contains(&g.cluster))
                .collect();
            assert!(
                !own.is_empty(),
                "{what}: no stop for glyph at {}",
                g.cluster
            );
            let left = own.iter().map(|c| c.x).fold(f32::MAX, f32::min);
            let right = own.iter().map(|c| c.x + c.width).fold(f32::MIN, f32::max);
            let centre = g.baseline.x + g.advance / 2.;
            assert!(
                centre >= left - 1. && centre <= right + 1.,
                "{what}: glyph centre {centre} outside {left}..{right}"
            );
        }
    }

    #[test]
    fn drawn_glyphs_sit_in_the_boxes_of_their_stops_for_every_kind_of_run() {
        let options = [
            TextOptions::default(),
            TextOptions {
                max_width: Some(70.),
                ..TextOptions::default()
            },
            TextOptions {
                max_width: Some(90.),
                wrap: TextWrap::Anywhere,
                align: TextAlign::End,
                ..TextOptions::default()
            },
            TextOptions {
                direction: TextDirection::Rtl,
                ..TextOptions::default()
            },
        ];
        for font in [mixed(), mixed().with_features(FontFeatures::plain())] {
            for text in TEXTS {
                for o in &options {
                    let layout = font.layout_shared(text, 18., o);
                    assert_drawing_matches_stops(&layout, text);
                    for caret in 0..=text.len() {
                        if text.is_char_boundary(caret) {
                            let at = font.layout_at_caret(text, 18., o, Some(caret));
                            assert_drawing_matches_stops(&at, text);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_click_lands_on_the_edge_it_was_nearest_and_the_caret_stands_there() {
        let options = [
            TextOptions::default(),
            TextOptions {
                max_width: Some(80.),
                ..TextOptions::default()
            },
        ];
        for text in TEXTS {
            for o in &options {
                let layout = mixed().layout_shared(text, 18., o);
                for c in &layout.clusters {
                    if c.width < 1. {
                        continue;
                    }
                    for (share, edge) in [(0.25, c.x), (0.75, c.x + c.width)] {
                        let h = layout.hit_on_line(c.line, c.x + c.width * share);
                        assert!(layout.is_boundary(h.index), "{text:?} {h:?}");
                        let x = layout.x_at(h.index, h.affinity);
                        assert!(near(x, edge), "{text:?} {:?} {h:?} {x} {edge}", c.range);
                        // The same stop from a point on the line
                        let y = layout.lines[c.line].top + 1.;
                        let by_point = layout.hit(Vec2::new(c.x + c.width * share, y));
                        assert_eq!(by_point, h);
                    }
                }
            }
        }
    }

    #[test]
    fn a_logical_selection_is_a_set_of_disjoint_visual_spans_as_wide_as_its_stops() {
        let layout = mixed().layout_shared(TEXTS[2], 18., &TextOptions::default());
        let starts: Vec<usize> = layout
            .clusters
            .iter()
            .map(|c| c.range.start)
            .chain([layout.text_len])
            .collect();
        for (i, &a) in starts.iter().enumerate() {
            for &b in &starts[i + 1..] {
                let mut rects = layout.selection_rects(a..b);
                rects.sort_by(|p, q| p.x.total_cmp(&q.x));
                for pair in rects.windows(2) {
                    assert!(pair[1].x >= pair[0].x + pair[0].width - 0.01, "{a}..{b}");
                }
                let wanted: f32 = layout
                    .clusters
                    .iter()
                    .filter(|c| c.range.start < b && c.range.end > a)
                    .map(|c| c.width)
                    .sum();
                let got: f32 = rects.iter().map(|r| r.width).sum();
                assert!((wanted - got).abs() < 0.05, "{a}..{b} {wanted} {got}");
            }
        }
    }

    #[test]
    fn the_caret_at_the_seam_of_two_directions_has_two_places() {
        let layout = Font::ui().layout("abc \u{5d0}\u{5d1}\u{5d2}", 20.);
        // The seam is the index of the first Hebrew letter. Downstream the caret is on that letter,
        // which is on the right of the run, upstream it is at the end of the space before it.
        let seam = 4;
        let down = layout.x_at(seam, Affinity::Downstream);
        let up = layout.x_at(seam, Affinity::Upstream);
        assert!(down > up + 0.5, "{down} {up}");
        // Inside one direction both agree
        assert!(near(
            layout.x_at(2, Affinity::Downstream),
            layout.x_at(2, Affinity::Upstream)
        ));
    }

    #[test]
    fn caret_places_are_grapheme_boundaries_and_snapping_picks_a_side() {
        let text = "e\u{301}x\u{1f468}\u{200d}\u{1f469}y";
        let layout = mixed().layout(text, 18.);
        for i in [0, 3, 4, 15, 16] {
            assert!(layout.is_boundary(i), "{i}");
            assert_eq!(layout.snap_to_boundary(i, true), i);
            assert_eq!(layout.snap_to_boundary(i, false), i);
        }
        for i in [1, 2, 5, 9, 14] {
            assert!(!layout.is_boundary(i), "{i}");
        }
        assert_eq!(layout.snap_to_boundary(2, true), 3);
        assert_eq!(layout.snap_to_boundary(2, false), 0);
        assert_eq!(layout.snap_to_boundary(9, true), 15);
        assert_eq!(layout.snap_to_boundary(9, false), 4);
        assert!(!layout.is_boundary(text.len() + 1));
        // Empty lines are places too
        let blank = Font::inter().layout("a\n\nb", 18.);
        assert!(blank.is_boundary(2));
        assert_eq!(blank.line_of(2, Affinity::Downstream), 1);
    }

    #[test]
    fn a_weight_of_a_font_is_the_same_font_each_time() {
        let font = Font::inter();
        assert_eq!(font.semibold().id(), font.semibold().id());
        assert_eq!(font.bold().id(), font.bold().id());
        assert_ne!(font.bold().id(), font.semibold().id());
        assert_ne!(font.bold().id(), font.id());
        assert_eq!(font.bold().weight_em(), 0.048);
        // Only the last few are kept, and one that was let go of is made again.
        for i in 0..DERIVED_FONTS * 2 {
            let weight = 0.1 + i as f32 * 0.005;
            assert_eq!(font.with_weight(weight).weight_em(), weight);
        }
        assert_eq!(font.bold().weight_em(), 0.048);
    }

    #[test]
    fn a_slanted_font_leans_and_takes_the_same_place() {
        let font = Font::inter();
        let slanted = font.slanted();
        assert_eq!(slanted.id(), font.slanted().id());
        assert_eq!(slanted.slanted().id(), slanted.id());
        assert_ne!(slanted.id(), font.id());
        // The widths, the weight and the features are kept in either order.
        assert_eq!(slanted.measure("Preview.hor", 13.), font.measure("Preview.hor", 13.));
        assert_eq!(font.bold().slanted().weight_em(), 0.048);
        assert!(font.slanted().bold().0.slanted);

        // An l is a bar. Upright it's as wide in every row, leaning it moves to the right from the bottom to the top.
        let face = &font.0.faces[0];
        let index = face.raster.lookup_glyph_index('l');
        let middle_of = |slanted: bool, from_top: bool| {
            let (m, cells) = face.rasterize_subpixel(index, 40., slanted);
            let row = if from_top { 2 } else { m.height - 3 };
            let row = &cells[row * m.width * 3..(row + 1) * m.width * 3];
            let ink: f32 = row.iter().map(|v| f32::from(*v)).sum();
            let at: f32 = row.iter().enumerate().map(|(x, v)| x as f32 * f32::from(*v)).sum();
            (at / ink / 3. + m.xmin as f32, m.height as f32 - 5.)
        };
        let ((top, _), (bottom, _)) = (middle_of(false, true), middle_of(false, false));
        assert!((top - bottom).abs() < 0.05, "upright: {bottom} to {top}");
        let ((top, rows), (bottom, _)) = (middle_of(true, true), middle_of(true, false));
        assert!((top - bottom - SLANT * rows).abs() < 0.3, "leaning: {bottom} to {top} in {rows} rows");
        // What is known of the upright glyph stays that of the upright one.
        assert_eq!(face.glyph_metrics(index, 40.), face.rasterize(index, 40., false).0);
    }

    fn bar(width: f32, height: f32) -> Box<[OutlineStep]> {
        let corner = |x: f32, y: f32| OutlineStep::Line(Vec2::new(x, y));
        let start = OutlineStep::Move(Vec2::ZERO);
        [start, corner(width, 0.), corner(width, height), corner(0., height), OutlineStep::Close].into()
    }

    #[test]
    fn an_exact_font_keeps_sizes_between_whole_pixels() {
        let font = Font::inter();
        let exact = font.exact();
        assert!(exact.0.exact && !font.0.exact);
        assert_eq!(exact.id(), font.exact().id(), "asking again gives another font");
        assert_eq!(exact.id(), exact.exact().id());
        assert!(exact.semibold().0.exact && exact.slanted().0.exact);
        // 14 px and the exponent of it, whose size must stay 0.7 of that.
        assert_eq!(glyph_raster_params(9.8, 1., true, true), (39, 1.));
        assert_eq!(glyph_raster_params(9.8, 1., true, false), (40, 1.));
        assert_eq!(glyph_raster_params(9.8, 2., true, true), (78, 0.5));
        assert_eq!(glyph_raster_params(0.01, 1., true, true).0, 1);
    }

    #[test]
    fn the_ink_of_a_letter_is_where_it_is_drawn() {
        let font = Font::inter();
        let x = font.ink_of('x', 100.).unwrap();
        let p = font.ink_of('p', 100.).unwrap();
        assert!(x.y < -50. && x.bottom().abs() < 1., "{x:?}");
        assert!(p.bottom() > 15., "{p:?}");
        assert_eq!(font.ink_of(' ', 100.), None);
        assert_eq!(font.glyph_of('x').unwrap().0, 0);
        assert_eq!(font.glyph_of('\u{10FFFE}'), None);
    }

    #[test]
    fn an_outline_is_drawn_like_a_glyph() {
        // One em wide, a quarter of one high, right below the baseline.
        let font = Font::from_outlines([bar(1., 0.25)]);
        let (m, coverage) = font.0.faces[0].rasterize(0, 16., false);
        assert_eq!((m.xmin, m.ymin, m.width, m.height), (0, -4, 16, 4));
        assert!(coverage.iter().all(|c| *c == 255), "{coverage:?}");
        // A contour that runs the other way inside is a hole, and one that is left open is closed.
        let corner = |x: f32, y: f32| OutlineStep::Line(Vec2::new(x, y));
        let mut frame = bar(1., 1.).into_vec();
        frame.extend([OutlineStep::Move(Vec2::splat(0.25)), corner(0.25, 0.75), corner(0.75, 0.75), corner(0.75, 0.25)]);
        let font = Font::from_outlines([frame.into()]);
        let (m, coverage) = font.0.faces[0].rasterize(0, 16., false);
        assert_eq!((m.width, m.height), (16, 16));
        assert_eq!((coverage[0], coverage[8 * 16 + 8], coverage[8 * 16 + 2]), (255, 0, 255));
        assert!(font.layout("a", 16.).glyphs.is_empty());
    }

    #[test]
    fn a_glyph_larger_than_a_page_is_drawn_in_pieces() {
        let font = Font::from_outlines([bar(75., 0.5), bar(1000., 1000.)]);
        let face = font.0.faces[0].clone();
        let mut atlas = Atlas::default();
        for again in [false, true] {
            let mut pieces = Vec::new();
            atlas.glyph(&face, 0, 64, 0, false, 0, false, 0).each(|image, slot| pieces.push((image, slot)));
            assert!(pieces.len() == 3, "{} pieces, again {again}", pieces.len());
            let mut x = 0.;
            for (image, slot) in pieces {
                assert_eq!((slot.offset.x, slot.offset.y, slot.source.height), (x, 0., 8.));
                assert!(slot.source.x >= 1. && slot.source.right() < image.width() as f32);
                x = slot.offset.x + slot.source.width;
            }
            assert_eq!(x, 1200.);
        }
        assert_eq!(atlas.cut.len(), 1);
        // One with more pixels than all pages have isn't even drawn.
        let mut count = 0;
        atlas.glyph(&face, 1, 64, 0, false, 0, false, 0).each(|_, _| count += 1);
        assert_eq!(count, 0);
    }

    #[test]
    fn texts_whose_keys_fall_together_are_all_kept() {
        let mut cache = GrowCache::<(u64, usize)>::default();
        // The same low bits throughout, which used to be all that chose the slot.
        let key = |i: usize| (i as u64) << 20 | 7;
        for i in 0..100 {
            cache.insert(key(i), (key(i), i), 64, 1024, |slot| slot.0);
        }
        for i in 0..100 {
            let found = cache.get_slot(key(i), |slot| slot.0);
            assert_eq!(found, Some(&(key(i), i)));
        }
        for i in 0..5000 {
            cache.insert(key(i), (key(i), i), 64, 1024, |slot| slot.0);
            assert!(cache.get_slot(key(i), |slot| slot.0).is_some());
        }
        assert_eq!(cache.slots.len(), 1024);
    }

    #[test]
    fn collections_are_read_by_index() {
        let inter = &include_bytes!("../../../../Horizon/Assets/fonts/inter/inter.ttf")[..];
        assert_eq!(Font::collection_len(inter), 1);
        assert_eq!(Font::collection_len(b"not a font"), 0);
        assert_eq!(Font::collection_len(&[]), 0);
        let font = Font::from_collection(inter, 0).expect("first font");
        assert_eq!(font.face_count(), 1);
        // A plain file has one font only
        assert!(Font::from_collection(inter, 1).is_err());
        assert!(Font::from_collection(&b"not a font"[..], 0).is_err());
    }

    #[test]
    fn large_text_is_drawn_from_a_field_and_every_glyph_gets_its_quad() {
        let font = Font::inter();
        for (px, density) in [(300., 1.), (60., 2.), (700., 1.)] {
            let layout = font.layout_shared("Hg", px, &TextOptions::default());
            let mut canvas = Canvas::new();
            canvas.draw_text(&font, &layout, Vec2::ZERO, px, density, Color::WHITE);
            assert_eq!(canvas.len(), 2, "{px} {density}");
        }
    }
}

impl Font {
    /// Rasterize a reusable SDF atlas with the Horizon HUD repertoire. The
    /// caller owns it, so scene-loaded fonts do not leak into a global cache.
    pub fn hud_distance_field(&self) -> Result<crate::DistanceFieldFont, crate::ImageError> {
        use crate::distance_field::{DEFAULT_EM, FIELD_EM, SPREAD};
        const RANGES: &[(u32, u32)] = &[
            (32, 126),
            (160, 383),
            (0x370, 0x3ff),
            (0x400, 0x45f),
            (0x2010, 0x2027),
            (0x2030, 0x203a),
            (0x2070, 0x209c),
            (0x20ac, 0x20ac),
            (0x2100, 0x2122),
            (0x2190, 0x21ff),
            (0x2200, 0x22ff),
            (0x2300, 0x23ff),
            (0x2500, 0x25ff),
        ];
        const WIDTH: usize = 2048;
        let mut atlas = Vec::new();
        let mut glyphs = HashMap::new();
        let mut kern = HashMap::new();
        let mut letters = Vec::new();
        let font = &self.0.faces[0];
        let scale = DEFAULT_EM as f32 / FIELD_EM as f32;
        let px = FIELD_EM as f32;
        let metrics = font.metrics(px);
        let base = (metrics.ascent * scale).round();
        let pad = SPREAD as usize;
        let (mut x, mut y, mut shelf) = (1usize, 1usize, 0usize);
        for &(first, last) in RANGES {
            for c in (first..=last).filter_map(char::from_u32) {
                if !font.has(c) && c != ' ' {
                    continue;
                }
                let (m, bitmap) = font.rasterize(font.raster.lookup_glyph_index(c), px, false);
                let mut glyph = crate::BitmapGlyph {
                    id: c,
                    x_advance: m.advance_width * scale,
                    ..Default::default()
                };
                if c < '\u{2000}' {
                    letters.push(c);
                }
                if m.width > 0 && m.height > 0 {
                    let (w, h) = (m.width + 2 * pad, m.height + 2 * pad);
                    if x + w + 1 > WIDTH {
                        x = 1;
                        y += shelf + 1;
                        shelf = 0;
                    }
                    if w + 2 > WIDTH || y + h + 1 > 8192 {
                        return Err(crate::ImageError::Dimensions(
                            WIDTH as u32,
                            (y + h + 1) as u32,
                        ));
                    }
                    shelf = shelf.max(h);
                    atlas.resize(atlas.len().max((y + h + 1) * WIDTH), 0);
                    let mut inside = vec![false; w * h];
                    for (i, alpha) in bitmap.into_iter().enumerate() {
                        inside[(i / m.width + pad) * w + pad + i % m.width] = alpha >= 128;
                    }
                    let field = crate::signed_distance_field(&inside, w as u32, h as u32, SPREAD);
                    for (row, line) in field.chunks_exact(w).enumerate() {
                        let start = (y + row) * WIDTH + x;
                        atlas[start..start + w].copy_from_slice(line);
                    }
                    glyph.position = Vec2::new(x as f32, y as f32);
                    glyph.texel_size = Vec2::new(w as f32, h as f32);
                    glyph.size = glyph.texel_size * scale;
                    glyph.offset = Vec2::new(
                        (m.xmin as f32 - pad as f32) * scale,
                        base - (m.ymin as f32 + m.height as f32 + pad as f32) * scale,
                    );
                    x += w + 1;
                }
                glyphs.insert(c, glyph);
            }
        }
        let file = rustybuzz::Face::from_slice(&font.bytes, font.index);
        if let Some(pairs) = file.as_deref().and_then(font_raster::horizontal_kerns) {
            let to_px = px / file.as_deref().map_or(1., |file| f32::from(file.units_per_em()));
            for &a in &letters {
                for &b in &letters {
                    let glyphs = [a, b].map(|c| font.raster.lookup_glyph_index(c));
                    if let Some(k) = pairs.get(&(glyphs[0], glyphs[1])).filter(|k| **k != 0) {
                        kern.insert((a, b), f32::from(*k) * to_px * scale);
                    }
                }
            }
        }
        crate::DistanceFieldFont::from_sdf_bytes(
            WIDTH as u32,
            (atlas.len() / WIDTH) as u32,
            atlas,
            glyphs,
            kern,
            (metrics.natural() * scale).round(),
            base,
            DEFAULT_EM,
            SPREAD as f32 * scale,
        )
    }
}


#[derive(serde::Serialize, serde::Deserialize)]
struct FontState {
    faces: Vec<FaceState>,
    features: FontFeatures,
    weight_em: f32,
    slanted: bool,
    exact: bool,
}
#[derive(serde::Serialize, serde::Deserialize)]
enum FaceState {
    File { index: u32, bytes: Arc<[u8]> },
    Outlines(Vec<Box<[OutlineStep]>>),
}
impl FaceState {
    fn of(face: &Face) -> Self {
        match face.raster.drawn() {
            [] => Self::File { index: face.index, bytes: Arc::from(&*face.bytes) },
            drawn => Self::Outlines(drawn.to_vec()),
        }
    }
}

impl serde::Serialize for Font {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(number) = shelf::put(Arc::as_ptr(&self.0).addr(), || self.0.clone()) {
            return number.serialize(serializer);
        }
        FontState {
            faces: self.0.faces.iter().map(|face| FaceState::of(face)).collect(),
            features: self.0.features.clone(),
            weight_em: self.0.weight_em,
            slanted: self.0.slanted,
            exact: self.0.exact,
        }.serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Font {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if shelf::is_read() {
            return shelf::take(deserializer).map(Self);
        }
        let state = FontState::deserialize(deserializer)?;
        if state.faces.is_empty() {
            return Err(serde::de::Error::custom("a font requires at least one face"));
        }
        let mut faces = Vec::with_capacity(state.faces.len());
        for face in state.faces {
            let font = match face {
                FaceState::File { index, bytes } => {
                    Self::from_collection(bytes, index).map_err(serde::de::Error::custom)?
                }
                FaceState::Outlines(outlines) => Self::from_outlines(outlines),
            };
            faces.push(font.0.faces[0].clone());
        }
        Ok(Self::chain_styled(faces, state.features, state.weight_em, state.slanted, state.exact, false))
    }
}
