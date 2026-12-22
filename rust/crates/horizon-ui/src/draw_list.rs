//! Retained painting for widgets that paint a lot out of little state, such as an editor.
//! What a widget draws is recorded into a [`DrawList`] and, while its revision and the
//! context it is painted in stay the same, replayed from there on the following frames
//! instead of painted again. A widget moved by whole device pixels replays translated.
//!
//! ```ignore
//! // in Widget::paint, `self.cache: RetainedPaint`, `self.revision` bumped on every change
//! self.cache.paint_widget(ctx, self.revision, |list, font, theme, bounds| {
//!     list.fill_rect(bounds, theme.surface);
//!     list.text(font, &self.text, bounds.min(), 14., theme.text);
//! });
//! ```
//! Recordings follow the drawing calls, not their quads, so a different outer clip,
//! transform, opacity or tint needs no new recording and nothing is stale after the glyph
//! atlas replaces a page. What does change a recording is told to a [`PaintContext`].
//!
//! # What invalidates a recording
//!
//! * The **revision** the widget passes: a number that is another whenever its own state
//!   changed what it paints. [`Revision`] counts them, and derives from fields that are
//!   public, which a setter cannot see, are better hashed into the context.
//! * The **context**: the size of the widget, the pixel scale (DPI), the font, the theme,
//!   the viewport and the interaction flags, plus whatever the widget adds with
//!   [`PaintContext::with`], [`PaintContext::image`] for the images it picked. A change of
//!   scale records again because glyphs are rasterized at the density of the display; a
//!   move by whole device pixels does not, it replays translated.
//! * **Texture lifetime**: a recording names its images and fonts, never quads or atlas
//!   slots, so an image updated in place or a glyph page the atlas replaced needs nothing.
//!   What does hold pages is a [baked](RetainedPaint::paint_root) copy, which is dropped and
//!   baked again once the atlas retires a page ([`Font::atlas_generation`]), so a page is
//!   not kept in memory for the sake of a widget that did not change.
//!
//! # Memory
//!
//! A [`RetainedPaint`] keeps its recording up to a limit (1 MiB by default) and a widget
//! above it paints every frame, so one huge editor cannot hold the budget. A [`DrawCache`]
//! bounds all the entries of a view (8 MiB by default), drops what is not used for a few
//! frames and then the least recently used. These are bounds, not measured settings: read
//! [`DrawCacheStats`] on the target before changing them.

use crate::{theme::Theme, widget::Paint};
use glam::{Affine2, Vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{
    Canvas, Font, Image,
    draw_list::{Baked, Draw2D, DrawList, Replay},
};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Mutex, MutexGuard, OnceLock},
};

/// A recording larger than this is painted every frame instead of being kept.
const MAX_RETAINED_BYTES: usize = 1 << 20;
/// What a [`DrawCache`] keeps in all, by default.
const CACHE_BYTES: usize = 8 << 20;
/// Frames an entry may go unused before a [`DrawCache`] drops it.
const IDLE_FRAMES: u64 = 4;

/// Whether a reused recording is checked against a fresh paint, `HORIZON_UI_REUSE_CHECK=1`.
/// For finding a revision that leaves something out. Costs every paint reuse would save.
fn verifying() -> bool {
    static CHECK: OnceLock<bool> = OnceLock::new();
    *CHECK.get_or_init(|| std::env::var("HORIZON_UI_REUSE_CHECK").is_ok_and(|v| v == "1"))
}

fn bits(v: f32) -> u32 {
    (v + 0.).to_bits()
}

/// A counter for what a widget paints: bump it whenever a change could show, hand it to
/// [`RetainedPaint::paint`]. The setters of a widget use [`Revision::set`] so that writing
/// the value a field already has paints nothing new.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Revision(u64);

impl Revision {
    pub const fn new() -> Self {
        Self(1)
    }
    /// The number, another after every [`Revision::bump`].
    pub const fn get(self) -> u64 {
        self.0
    }
    /// Say that what is painted changed.
    pub fn bump(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
    /// Store a value in a field and bump only if it is another than the field has. Whether it
    /// was another is returned.
    pub fn set<T: PartialEq>(&mut self, field: &mut T, value: T) -> bool {
        if *field == value {
            return false;
        }
        *field = value;
        self.bump();
        true
    }
    /// A number that is another when this revision or any of the values hashed with it is,
    /// for a widget whose state is in public fields that no setter sees.
    pub fn with<T: Hash>(self, state: &T) -> u64 {
        hash_of(&(self.0, state))
    }
}

/// Everything besides the revision that decides what a widget paints: its size, the pixel
/// scale, the font, the theme and whatever else the widget adds with [`PaintContext::with`].
/// Its position is not part of what it paints, a moved widget replays translated.
#[derive(Clone, Debug)]
pub struct PaintContext {
    bounds: Rect,
    scale: f32,
    extra: DefaultHasher,
    translatable: bool,
}

impl PaintContext {
    pub fn new(bounds: Rect, scale: f32) -> Self {
        Self {
            bounds,
            scale,
            extra: DefaultHasher::new(),
            translatable: true,
        }
    }
    /// The context of a widget painting now: its bounds, scale, font, theme, viewport size
    /// and interaction state.
    pub fn of(paint: &Paint<'_>) -> Self {
        Self::from_parts(
            paint.bounds,
            paint.viewport,
            paint.scale,
            paint.font,
            paint.theme,
            [paint.focused, paint.hovered, paint.pressed, paint.enabled],
        )
    }
    fn from_parts(
        bounds: Rect,
        viewport: Rect,
        scale: f32,
        font: &Font,
        theme: &Theme,
        state: [bool; 4],
    ) -> Self {
        Self::new(bounds, scale)
            .font(font)
            .theme(theme)
            .with(&(bits(viewport.width), bits(viewport.height)))
            .with(&state)
    }
    /// Add anything else the recording depends on.
    pub fn with<T: Hash>(mut self, value: &T) -> Self {
        value.hash(&mut self.extra);
        self
    }
    pub fn with_f32(self, value: f32) -> Self {
        self.with(&bits(value))
    }
    /// An image the recording draws. Another image, or one of another size, records again, an
    /// image updated in place does not need to, the recording draws whatever it holds.
    pub fn image(self, image: &Image) -> Self {
        self.with(&(
            horizon_graphics::draw_list::image_identity(image),
            image.width(),
            image.height(),
        ))
    }
    /// The images of a widget that picks among several, see [`PaintContext::image`].
    pub fn images<'a>(self, images: impl IntoIterator<Item = &'a Image>) -> Self {
        images.into_iter().fold(self, |c, i| c.image(i))
    }
    pub fn with_color(self, color: Color) -> Self {
        self.with(&[bits(color.r), bits(color.g), bits(color.b), bits(color.a)])
    }
    /// The font, a different one makes different glyphs.
    pub fn font(self, font: &Font) -> Self {
        self.with(&font.id())
    }
    pub fn theme(self, theme: &Theme) -> Self {
        self.with(&theme.fingerprint())
    }
    /// Say that what is painted depends on where the widget is, not only on its size, so
    /// moving it paints it again instead of replaying it translated.
    pub fn pinned(mut self) -> Self {
        self.translatable = false;
        self
    }
    pub fn bounds(&self) -> Rect {
        self.bounds
    }
    pub fn scale(&self) -> f32 {
        self.scale
    }
    /// The context without and with where the widget is.
    fn keys(&self) -> (u64, u64) {
        let mut relative = self.extra.clone();
        // Sample at use, even when callers retain a manually constructed context.
        horizon_graphics::UiHdr::effective_headroom()
            .to_bits()
            .hash(&mut relative);
        crate::SurfaceContext::current()
            .map(|s| (s.role as u8, bits(s.radius), bits(s.inset), s.translucent))
            .hash(&mut relative);
        bits(self.bounds.width).hash(&mut relative);
        bits(self.bounds.height).hash(&mut relative);
        bits(self.scale).hash(&mut relative);
        let mut full = relative.clone();
        bits(self.bounds.x).hash(&mut full);
        bits(self.bounds.y).hash(&mut full);
        (relative.finish(), full.finish())
    }
}

/// What [`RetainedPaint::paint`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reuse {
    /// Painted again and recorded.
    Painted,
    /// Replayed as it was recorded.
    Reused,
    /// Replayed moved by whole device pixels.
    Translated,
}

#[derive(Clone, Copy, Debug)]
struct Recorded {
    revision: u64,
    relative: u64,
    full: u64,
    bounds: Rect,
    scale: f32,
    translatable: bool,
}

/// The recording of one widget. Keep it in the widget and give it the widget's revision,
/// any number that is another whenever what the widget paints could be.
#[derive(Debug)]
pub struct RetainedPaint {
    list: DrawList,
    baked: Option<Baked>,
    /// [`Font::atlas_generation`] when `baked` was made.
    baked_generation: u64,
    recorded: Option<Recorded>,
    limit: usize,
    outcome: Option<Reuse>,
    mismatches: u64,
}

impl Default for RetainedPaint {
    fn default() -> Self {
        Self::new()
    }
}

impl RetainedPaint {
    pub fn new() -> Self {
        Self::with_limit(MAX_RETAINED_BYTES)
    }
    /// A recording that takes more than `bytes` is not kept, its widget paints every frame.
    pub fn with_limit(bytes: usize) -> Self {
        Self {
            list: DrawList::new(),
            baked: None,
            baked_generation: 0,
            recorded: None,
            limit: bytes,
            outcome: None,
            mismatches: 0,
        }
    }
    /// Paint what the callback draws into a target, or replay it if the revision and context
    /// are what they were when it was recorded. The target is a canvas or a list.
    pub fn paint<D: Draw2D>(
        &mut self,
        target: &mut D,
        revision: u64,
        context: &PaintContext,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        self.paint_with(target, revision, context, &Replay::default(), draw)
    }
    /// Like [`RetainedPaint::paint`] with a tint, opacity or transform on top of what is drawn.
    /// They are applied as it is replayed and never need a new recording.
    pub fn paint_with<D: Draw2D>(
        &mut self,
        target: &mut D,
        revision: u64,
        context: &PaintContext,
        replay: &Replay,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        let (relative, full) = context.keys();
        let plan = self.recorded.as_ref().and_then(|was| {
            if was.revision != revision {
                None
            } else if was.full == full {
                Some((Reuse::Reused, Vec2::ZERO))
            } else if was.translatable
                && context.translatable
                && was.relative == relative
                && was.scale == context.scale
            {
                translation(was.bounds, context.bounds, context.scale)
                    .map(|delta| (Reuse::Translated, delta))
            } else {
                None
            }
        });
        if let Some((kind, delta)) = plan {
            if !verifying() {
                self.replay_into(target, replay, delta);
                self.outcome = Some(kind);
                return kind;
            }
            // Painted anyway and held against the recording that would have been replayed.
            let mut fresh = DrawList::new();
            draw(&mut fresh);
            if kind == Reuse::Reused
                && let Some(at) = self.list.first_difference(&fresh)
            {
                self.mismatches += 1;
                eprintln!(
                    "[ui reuse] revision {revision} painted something else at operation {at} of {}",
                    fresh.len()
                );
            }
            self.list = fresh;
            self.baked = None;
            self.record(revision, relative, full, context);
            self.replay_into(target, replay, Vec2::ZERO);
            self.outcome = Some(Reuse::Painted);
            return Reuse::Painted;
        }
        self.baked = None;
        self.list.clear();
        draw(&mut self.list);
        self.record(revision, relative, full, context);
        self.replay_into(target, replay, Vec2::ZERO);
        self.outcome = Some(Reuse::Painted);
        Reuse::Painted
    }
    /// Paint a widget through its [`Paint`] context. The callback gets what it needs to draw
    /// in place of the canvas: the list to draw into, the font, the theme and the bounds.
    pub fn paint_widget(
        &mut self,
        paint: &mut Paint<'_>,
        revision: u64,
        draw: impl FnOnce(&mut DrawList, &Font, &Theme, Rect),
    ) -> Reuse {
        let context = PaintContext::of(paint);
        let (font, theme, bounds) = (paint.font, paint.theme, paint.bounds);
        self.paint(paint.canvas, revision, &context, |list| {
            draw(list, font, theme, bounds)
        })
    }
    fn record(&mut self, revision: u64, relative: u64, full: u64, context: &PaintContext) {
        if self.list.byte_size() > self.limit {
            self.discard_after_use();
            return;
        }
        self.recorded = Some(Recorded {
            revision,
            relative,
            full,
            bounds: context.bounds,
            scale: context.scale,
            translatable: context.translatable,
        });
    }
    /// A recording too large to keep is replayed once and then dropped, see
    /// [`RetainedPaint::replay_into`].
    fn discard_after_use(&mut self) {
        self.recorded = None;
    }
    fn replay_into<D: Draw2D>(&mut self, target: &mut D, replay: &Replay, delta: Vec2) {
        let mut replay = *replay;
        if delta != Vec2::ZERO {
            replay.transform *= Affine2::from_translation(delta);
        }
        self.list.replay(target, &replay);
        if self.recorded.is_none() {
            self.list = DrawList::new();
        }
    }
    /// Forget the recording, the next paint draws again.
    pub fn invalidate(&mut self) {
        self.recorded = None;
        self.baked = None;
        self.list = DrawList::new();
    }
    /// Like [`RetainedPaint::paint`] for a widget painted at the root of the canvas, with no
    /// transform or clip active. A recording that is replayed as it was recorded is baked
    /// into quads the first time and from then on appended with a copy, which costs far
    /// less than replaying thousands of calls. With a clip active this is a plain paint.
    pub fn paint_root(
        &mut self,
        canvas: &mut Canvas,
        revision: u64,
        context: &PaintContext,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        let (_, full) = context.keys();
        let exact = self
            .recorded
            .is_some_and(|was| was.revision == revision && was.full == full);
        if exact && canvas.clip().is_none() && !verifying() {
            // A baked copy holds the glyph pages its quads point into. Once the atlas has
            // retired a page they would be kept alive for this widget alone, so bake again
            // from the list, which looks the glyphs up anew.
            let generation = Font::atlas_generation();
            if self.baked.is_some() && self.baked_generation != generation {
                self.baked = None;
            }
            if self.baked.is_none() {
                let baked = self.list.bake();
                if self.list.byte_size() + baked.byte_size() <= self.limit {
                    self.baked = Some(baked);
                    self.baked_generation = generation;
                }
            }
            if let Some(baked) = &self.baked {
                canvas.append_baked(baked);
                self.outcome = Some(Reuse::Reused);
                return Reuse::Reused;
            }
        }
        self.paint(canvas, revision, context, draw)
    }
    /// Whether a recording is kept.
    pub fn is_recorded(&self) -> bool {
        self.recorded.is_some()
    }
    /// What the last paint did, if there was one.
    pub fn last(&self) -> Option<Reuse> {
        self.outcome
    }
    /// Memory the recording holds.
    pub fn byte_size(&self) -> usize {
        self.list.byte_size() + self.baked.as_ref().map_or(0, Baked::byte_size)
    }
    /// How many recorded operations there are.
    pub fn len(&self) -> usize {
        self.list.len()
    }
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    /// How many reuses did not paint what a repaint would have, counted when
    /// `HORIZON_UI_REUSE_CHECK=1`.
    pub fn mismatches(&self) -> u64 {
        self.mismatches
    }
}

/// A [`RetainedPaint`] a widget can use from `Widget::paint`, which takes `&self`. The lock is
/// only held while one widget paints, and paints happen on one thread, so it is never waited
/// for. A poisoned lock, a paint that panicked, is taken over and the recording started anew.
#[derive(Debug, Default)]
pub struct SharedPaint(Mutex<RetainedPaint>);

impl SharedPaint {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_limit(bytes: usize) -> Self {
        Self(Mutex::new(RetainedPaint::with_limit(bytes)))
    }
    fn inner(&self) -> MutexGuard<'_, RetainedPaint> {
        self.0.lock().unwrap_or_else(|poisoned| {
            let mut inner = poisoned.into_inner();
            inner.invalidate();
            inner
        })
    }
    /// See [`RetainedPaint::paint_widget`].
    pub fn paint_widget(
        &self,
        paint: &mut Paint<'_>,
        revision: u64,
        draw: impl FnOnce(&mut DrawList, &Font, &Theme, Rect),
    ) -> Reuse {
        self.inner().paint_widget(paint, revision, draw)
    }
    /// See [`RetainedPaint::paint`], with the context the widget made.
    pub fn paint<D: Draw2D>(
        &self,
        target: &mut D,
        revision: u64,
        context: &PaintContext,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        self.inner().paint(target, revision, context, draw)
    }
    /// Forget the recording, the next paint draws again.
    pub fn invalidate(&self) {
        self.inner().invalidate();
    }
    /// What the last paint did.
    pub fn last(&self) -> Option<Reuse> {
        self.inner().last()
    }
    /// Memory the recording holds.
    pub fn byte_size(&self) -> usize {
        self.inner().byte_size()
    }
}

/// The move of a widget if it is a whole number of device pixels, for which what was
/// recorded, glyph placement included, is the same when replayed moved.
fn translation(was: Rect, now: Rect, scale: f32) -> Option<Vec2> {
    let layout = now.min() - was.min();
    let device = layout * scale;
    let rounded = device.round();
    let whole = (device - rounded).abs().max_element() <= 0.001;
    (whole && layout != Vec2::ZERO && layout.is_finite()).then_some(layout)
}

/// What a [`DrawCache`] holds and has done since it was made or [`DrawCache::reset_stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawCacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub operations: usize,
    pub painted: u64,
    pub reused: u64,
    pub translated: u64,
    pub evicted: u64,
}

struct Entry {
    paint: RetainedPaint,
    used: u64,
}

/// Recordings of many widgets by a key, bounded in memory. Call [`DrawCache::begin_frame`]
/// once per frame, entries of widgets that stopped painting go away after a few frames and
/// the least recently used go when the cache holds more than its budget.
pub struct DrawCache {
    entries: HashMap<u64, Entry>,
    frame: u64,
    budget: usize,
    idle: u64,
    stats: DrawCacheStats,
    /// Scale, theme and font the entries were recorded under, see [`DrawCache::set_environment`].
    environment: Option<(u32, u64, usize)>,
}

impl Default for DrawCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DrawCache {
    pub fn new() -> Self {
        Self::with_budget(CACHE_BYTES, IDLE_FRAMES)
    }
    pub fn with_budget(bytes: usize, idle_frames: u64) -> Self {
        Self {
            entries: HashMap::new(),
            frame: 0,
            budget: bytes,
            idle: idle_frames,
            stats: DrawCacheStats::default(),
            environment: None,
        }
    }
    /// Tell the cache what every widget is painted in. When the pixel scale, the theme or the
    /// font is another than it was, everything recorded goes at once, instead of each widget
    /// finding out as it paints and the old recordings waiting for their idle frames. Returns
    /// whether anything changed. Call it once per frame next to [`DrawCache::begin_frame`].
    pub fn set_environment(&mut self, scale: f32, theme: &Theme, font: &Font) -> bool {
        let now = (bits(scale), theme.fingerprint(), font.id());
        if self.environment == Some(now) {
            return false;
        }
        let first = self.environment.is_none();
        self.environment = Some(now);
        if !first {
            self.invalidate_all();
        }
        !first
    }
    /// Start a frame, dropping what has not been used for a while.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let (frame, idle) = (self.frame, self.idle);
        let before = self.entries.len();
        self.entries.retain(|_, e| e.used + idle >= frame);
        self.stats.evicted += (before - self.entries.len()) as u64;
        self.enforce(None);
    }
    pub fn paint<D: Draw2D>(
        &mut self,
        target: &mut D,
        id: impl Hash,
        revision: u64,
        context: &PaintContext,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        self.paint_with(target, id, revision, context, &Replay::default(), draw)
    }
    pub fn paint_with<D: Draw2D>(
        &mut self,
        target: &mut D,
        id: impl Hash,
        revision: u64,
        context: &PaintContext,
        replay: &Replay,
        draw: impl FnOnce(&mut DrawList),
    ) -> Reuse {
        let key = hash_of(&id);
        let frame = self.frame;
        let entry = self.entries.entry(key).or_insert_with(|| Entry {
            paint: RetainedPaint::new(),
            used: frame,
        });
        entry.used = frame;
        let outcome = entry
            .paint
            .paint_with(target, revision, context, replay, draw);
        match outcome {
            Reuse::Painted => {
                self.stats.painted += 1;
                self.enforce(Some(key));
            }
            Reuse::Reused => self.stats.reused += 1,
            Reuse::Translated => self.stats.translated += 1,
        }
        outcome
    }
    /// Paint a widget through its [`Paint`] context, see [`RetainedPaint::paint_widget`].
    pub fn paint_widget(
        &mut self,
        paint: &mut Paint<'_>,
        id: impl Hash,
        revision: u64,
        draw: impl FnOnce(&mut DrawList, &Font, &Theme, Rect),
    ) -> Reuse {
        let context = PaintContext::of(paint);
        let (font, theme, bounds) = (paint.font, paint.theme, paint.bounds);
        self.paint(paint.canvas, id, revision, &context, |list| {
            draw(list, font, theme, bounds)
        })
    }
    /// Forget what one widget recorded.
    pub fn invalidate(&mut self, id: impl Hash) {
        if let Some(e) = self.entries.get_mut(&hash_of(&id)) {
            e.paint.invalidate();
        }
    }
    /// Forget everything recorded, for a change that touches every widget.
    pub fn invalidate_all(&mut self) {
        for e in self.entries.values_mut() {
            e.paint.invalidate();
        }
    }
    /// Drop every entry.
    pub fn clear(&mut self) {
        self.stats.evicted += self.entries.len() as u64;
        self.entries.clear();
    }
    /// Remove the least recently used entries, except one, until the cache fits its budget.
    fn enforce(&mut self, keep: Option<u64>) {
        let mut total: usize = self.entries.values().map(|e| e.paint.byte_size()).sum();
        while total > self.budget {
            let Some((&key, _)) = self
                .entries
                .iter()
                .filter(|(k, _)| Some(**k) != keep)
                .min_by_key(|(_, e)| e.used)
            else {
                break;
            };
            if let Some(e) = self.entries.remove(&key) {
                total -= e.paint.byte_size();
                self.stats.evicted += 1;
            }
        }
    }
    pub fn stats(&self) -> DrawCacheStats {
        DrawCacheStats {
            entries: self.entries.len(),
            bytes: self.entries.values().map(|e| e.paint.byte_size()).sum(),
            operations: self.entries.values().map(|e| e.paint.len()).sum(),
            ..self.stats
        }
    }
    /// Zero the counts of paints, reuses and evictions.
    pub fn reset_stats(&mut self) {
        self.stats = DrawCacheStats::default();
    }
}

fn hash_of(value: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}
