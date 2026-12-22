use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};

use crate::scene::{Component, Context};

use super::sprite::SetSpriteFrame;
use super::texture::SpriteFrame;

/// How a clip runs through its frames, `SpriteAnimationPlayback` in C#.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Playback {
    /// Round and round from the first frame to the last.
    #[default]
    Loop,
    /// To the last frame and stays there, finished.
    Once,
    /// Forth and back without repeating the end frames.
    PingPong,
    /// From the last frame to the first, round and round.
    Reverse,
}

/// A named run of frames with per-frame durations, a playback mode and frame events, the port
/// of `SpriteAnimationClip`.
///
/// A clip made from frames shows them on the sprite next to its animator. A clip made with
/// [`counted`](Self::counted) has no pictures and only counts frames, for driving events or a
/// sprite the game changes itself.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AnimationClip {
    name: String,
    frames: Vec<SpriteFrame>,
    frame_count: usize,
    default_duration: f32,
    durations: Vec<f32>,
    playback: Playback,
    events: Vec<(usize, String)>,
    #[serde(skip)]
    callbacks: Vec<(usize, Box<dyn FnMut()>)>,
}

impl AnimationClip {
    /// A clip showing `frames`, 0.1 seconds each unless told otherwise.
    pub fn new(name: impl Into<String>, frames: Vec<SpriteFrame>) -> Self {
        let frame_count = frames.len().max(1);
        Self {
            name: name.into(),
            frames,
            frame_count,
            default_duration: 0.1,
            durations: Vec::new(),
            playback: Playback::Loop,
            events: Vec::new(),
            callbacks: Vec::new(),
        }
    }

    /// A clip of `frame_count` frames with nothing to show.
    pub fn counted(name: impl Into<String>, frame_count: usize) -> Self {
        let mut clip = Self::new(name, Vec::new());
        clip.frame_count = frame_count.max(1);
        clip
    }

    /// Start a looping clip at frame zero with the grid manager's authored clock rate.
    /// Zero-time animations advance once per update in the grid manager and have no
    /// duration-based clip equivalent. Invalid or off-sheet frames return None.
    #[cfg(feature = "assets")]
    pub fn from_grid(
        texture: &super::texture::SpriteTexture,
        sheet: &crate::atlas::GridSpriteSheet,
        manager: &crate::atlas::GridAnimationManager,
        name: &str,
    ) -> Option<Self> {
        let animation = manager.animation(name)?;
        let index = animation.length.checked_sub(1)?;
        let frame = animation.first_frame;
        let (first, _) = frame.pixel_rect(0);
        let (_, last) = frame.pixel_rect(index);
        let seconds = animation.frame_time / animation.fuzz;
        if !sheet.is_valid()
            || texture.image().width() != sheet.width()
            || texture.image().height() != sheet.height()
            || !first.is_finite()
            || !last.is_finite()
            || first.min_element() < 0.
            || frame.size.min_element() < 1.
            || last.cmpgt(texture.size()).any()
            || animation.fuzz <= 0.
            || !seconds.is_finite()
            || seconds <= 0.
        {
            return None;
        }
        let frames = sheet
            .frame_regions(animation)
            .iter()
            .map(|region| SpriteFrame::from_region(texture, region))
            .collect();
        Some(Self::new(name, frames).frame_time(seconds))
    }

    /// The frames of an animation of a sprite sheet that was packed into an atlas, with the
    /// durations and direction it was authored with. `None` when the sheet has no such
    /// animation or the atlas lacks one of its frames.
    ///
    /// An animation that repeats once plays [`Once`](Playback::Once), the others loop. Ping
    /// pong in reverse starts forwards, a clip always starts at its first frame going on.
    #[cfg(feature = "assets")]
    pub fn from_sheet(
        texture: &super::texture::SpriteTexture,
        atlas: &crate::atlas::SpriteAtlas,
        sheet: &crate::atlas::SpriteSheet,
        animation: &str,
    ) -> Option<Self> {
        use crate::atlas::AnimationDirection;
        let source = sheet.animation(animation)?;
        let regions = atlas.animation_frames(sheet, animation)?;
        let frames = regions
            .iter()
            .map(|region| SpriteFrame::from_region(texture, region))
            .collect();
        let mut clip = Self::new(animation, frames);
        clip.durations = source
            .frames
            .iter()
            .map(|frame| frame.duration_seconds)
            .collect();
        clip.playback = if source.repeat == 1 {
            Playback::Once
        } else {
            match source.direction {
                AnimationDirection::Forward => Playback::Loop,
                AnimationDirection::Reverse => Playback::Reverse,
                AnimationDirection::PingPong | AnimationDirection::PingPongReverse => {
                    Playback::PingPong
                }
            }
        };
        Some(clip)
    }

    /// Seconds every frame lasts unless it has a duration of its own.
    pub fn frame_time(mut self, seconds: f32) -> Self {
        self.default_duration = seconds.max(0.0001);
        self
    }

    /// Frames per second, for `frame_time` the other way round.
    pub fn fps(self, frames_per_second: f32) -> Self {
        self.frame_time(1.0 / frames_per_second.max(0.0001))
    }

    /// Seconds each frame lasts. A frame past the end of the list or with a duration of zero
    /// or less lasts the default.
    pub fn durations(mut self, durations: Vec<f32>) -> Self {
        self.durations = durations;
        self
    }

    pub fn playback(mut self, playback: Playback) -> Self {
        self.playback = playback;
        self
    }

    /// Raises an [`AnimationEvent::Named`] whenever `frame` is shown.
    pub fn event(mut self, frame: usize, name: impl Into<String>) -> Self {
        self.events.push((frame, name.into()));
        self
    }

    /// Calls `callback` whenever `frame` is shown, like the `FrameEvents` of the C# clip.
    pub fn on_frame(mut self, frame: usize, callback: impl FnMut() + 'static) -> Self {
        self.callbacks.push((frame, Box::new(callback)));
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn frame_duration(&self, frame: usize) -> f32 {
        match self.durations.get(frame) {
            Some(&duration) if duration > 0.0 => duration,
            _ => self.default_duration,
        }
    }

    fn picture(&self, frame: usize) -> Option<&SpriteFrame> {
        self.frames
            .get(frame.min(self.frames.len().saturating_sub(1)))
    }
}

/// What a transition waits for. The C# transition takes a delegate, which is [`Custom`](Self::Custom).
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Condition {
    Always,
    Bool(String, bool),
    /// Fires when the trigger is set and uses it up.
    Trigger(String),
    FloatAbove(String, f32),
    FloatBelow(String, f32),
    IntEquals(String, i32),
    #[serde(skip)]
    Custom(Box<dyn Fn(&SpriteAnimator) -> bool>),
}

impl Condition {
    pub fn bool(name: impl Into<String>, value: bool) -> Self {
        Self::Bool(name.into(), value)
    }

    pub fn trigger(name: impl Into<String>) -> Self {
        Self::Trigger(name.into())
    }

    pub fn float_above(name: impl Into<String>, value: f32) -> Self {
        Self::FloatAbove(name.into(), value)
    }

    pub fn float_below(name: impl Into<String>, value: f32) -> Self {
        Self::FloatBelow(name.into(), value)
    }

    pub fn int_equals(name: impl Into<String>, value: i32) -> Self {
        Self::IntEquals(name.into(), value)
    }

    pub fn custom(condition: impl Fn(&SpriteAnimator) -> bool + 'static) -> Self {
        Self::Custom(Box::new(condition))
    }

    fn holds(&self, animator: &SpriteAnimator) -> bool {
        match self {
            Self::Always => true,
            Self::Bool(name, value) => animator.bool(name) == *value,
            Self::Trigger(name) => animator.has_trigger(name),
            Self::FloatAbove(name, value) => animator.float(name) > *value,
            Self::FloatBelow(name, value) => animator.float(name) < *value,
            Self::IntEquals(name, value) => animator.int(name) == *value,
            Self::Custom(condition) => condition(animator),
        }
    }
}

/// A move from one clip to another when a condition holds.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Transition {
    /// The clip it leaves, `"*"` for any.
    pub from: String,
    pub to: String,
    pub condition: Condition,
    /// Waits for a [`Once`](Playback::Once) clip to finish before it may fire.
    pub wait_for_finish: bool,
}

/// What an animator tells the entity it is on, as messages. Components that care implement
/// `message` and look for it.
#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum AnimationEvent {
    /// A frame was shown, other than the first one of a newly started clip.
    FrameChanged { clip: String, frame: usize },
    /// A clip came round to its start again, or a once clip reached its end.
    ClipCompleted { clip: String },
    /// The animator moved from one clip to another. `from` is empty for the first clip.
    StateChanged { from: String, to: String },
    /// A frame with a named event of the clip was shown.
    Named {
        clip: String,
        frame: usize,
        name: String,
    },
}

/// Sent by a [`SpriteRenderer`](super::SpriteRenderer) when it comes alive, so an animator that
/// came up earlier shows its current frame on it.
#[derive(Clone, Copy, Debug)]
pub struct SpriteRendererReady;

const EVENT_BACKLOG: usize = 256;

/// A sprite animation controller and state machine, the port of `SpriteAnimatorComponent`.
///
/// It has named clips, per-frame durations, the playback modes of [`Playback`], frame events,
/// parameters of four kinds (bool, float, int and trigger) and transitions between clips that
/// read them. Add clips, then transitions, then set parameters while the game runs. The first
/// clip added starts playing.
///
/// The animator does not hold the sprite it drives. It sends the frame to the
/// [`SpriteRenderer`](super::SpriteRenderer) of its entity as a [`SetSpriteFrame`] message, and
/// what happened as [`AnimationEvent`] messages to its entity. Listeners registered with
/// [`on_event`](Self::on_event) are called at the moment it happens, as with the C# events.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SpriteAnimator {
    clips: Vec<AnimationClip>,
    transitions: Vec<Transition>,
    bools: BTreeMap<String, bool>,
    floats: BTreeMap<String, f32>,
    ints: BTreeMap<String, i32>,
    triggers: BTreeSet<String>,
    #[serde(skip)]
    listeners: Vec<Box<dyn FnMut(&AnimationEvent)>>,
    active: Option<usize>,
    timer: f32,
    frame: usize,
    direction: i32,
    finished: bool,
    frame_dirty: bool,
    outbox: Vec<AnimationEvent>,
    /// Global playback speed multiplier.
    pub speed: f32,
    /// Whether playback is advancing.
    pub playing: bool,
}

impl Default for SpriteAnimator {
    fn default() -> Self {
        Self::new()
    }
}

impl SpriteAnimator {
    pub fn new() -> Self {
        Self {
            clips: Vec::new(),
            transitions: Vec::new(),
            bools: BTreeMap::new(),
            floats: BTreeMap::new(),
            ints: BTreeMap::new(),
            triggers: BTreeSet::new(),
            listeners: Vec::new(),
            active: None,
            timer: 0.0,
            frame: 0,
            direction: 1,
            finished: false,
            frame_dirty: false,
            outbox: Vec::new(),
            speed: 1.0,
            playing: true,
        }
    }

    /// Adds a clip, replacing one of the same name. The first clip added starts playing.
    pub fn add_clip(&mut self, clip: AnimationClip) -> &mut Self {
        let name = clip.name.clone();
        match self.clips.iter().position(|c| c.name == name) {
            Some(index) => self.clips[index] = clip,
            None => self.clips.push(clip),
        }
        if self.active.is_none() {
            self.play(&name, true);
        }
        self
    }

    pub fn with_clip(mut self, clip: AnimationClip) -> Self {
        self.add_clip(clip);
        self
    }

    /// Adds a transition. Transitions are tried in the order they were added and the first
    /// that holds fires.
    pub fn add_transition(
        &mut self,
        from: impl Into<String>,
        to: impl Into<String>,
        condition: Condition,
        wait_for_finish: bool,
    ) -> &mut Self {
        self.transitions.push(Transition {
            from: from.into(),
            to: to.into(),
            condition,
            wait_for_finish,
        });
        self
    }

    pub fn with_transition(
        mut self,
        from: impl Into<String>,
        to: impl Into<String>,
        condition: Condition,
        wait_for_finish: bool,
    ) -> Self {
        self.add_transition(from, to, condition, wait_for_finish);
        self
    }

    /// Calls `listener` for every event the moment it happens.
    pub fn on_event(&mut self, listener: impl FnMut(&AnimationEvent) + 'static) -> &mut Self {
        self.listeners.push(Box::new(listener));
        self
    }

    pub fn set_bool(&mut self, name: impl Into<String>, value: bool) {
        self.bools.insert(name.into(), value);
    }

    pub fn bool(&self, name: &str) -> bool {
        self.bools.get(name).copied().unwrap_or(false)
    }

    pub fn set_float(&mut self, name: impl Into<String>, value: f32) {
        self.floats.insert(name.into(), value);
    }

    pub fn float(&self, name: &str) -> f32 {
        self.floats.get(name).copied().unwrap_or(0.0)
    }

    pub fn set_int(&mut self, name: impl Into<String>, value: i32) {
        self.ints.insert(name.into(), value);
    }

    pub fn int(&self, name: &str) -> i32 {
        self.ints.get(name).copied().unwrap_or(0)
    }

    pub fn set_trigger(&mut self, name: impl Into<String>) {
        self.triggers.insert(name.into());
    }

    pub fn has_trigger(&self, name: &str) -> bool {
        self.triggers.contains(name)
    }

    /// Uses a trigger up. True when it was set.
    pub fn consume_trigger(&mut self, name: &str) -> bool {
        self.triggers.remove(name)
    }

    /// The name of the clip playing, empty when there is none.
    pub fn state(&self) -> &str {
        self.active.map_or("", |i| self.clips[i].name.as_str())
    }

    /// The frame of the clip showing.
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// Whether a [`Once`](Playback::Once) clip reached its end.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Switches to a clip. False when no clip has that name. Playing the clip that is already
    /// playing does nothing unless `restart`, or the clip is finished.
    pub fn play(&mut self, clip: &str, restart: bool) -> bool {
        let Some(index) = self.clips.iter().position(|c| c.name == clip) else {
            return false;
        };
        if !restart && self.active == Some(index) && !self.finished {
            return true;
        }
        let previous = self.state().to_owned();
        self.active = Some(index);
        self.timer = 0.0;
        self.finished = false;
        if self.clips[index].playback == Playback::Reverse {
            self.frame = self.clips[index].frame_count - 1;
            self.direction = -1;
        } else {
            self.frame = 0;
            self.direction = 1;
        }
        self.frame_dirty = true;
        self.fire_frame_events(index, self.frame);
        let name = self.clips[index].name.clone();
        if previous != name {
            self.emit(AnimationEvent::StateChanged {
                from: previous,
                to: name,
            });
        }
        true
    }

    fn emit(&mut self, event: AnimationEvent) {
        for listener in &mut self.listeners {
            listener(&event);
        }
        if self.outbox.len() >= EVENT_BACKLOG {
            self.outbox.remove(0);
        }
        self.outbox.push(event);
    }

    fn fire_frame_events(&mut self, clip: usize, frame: usize) {
        let named: Vec<AnimationEvent> = self.clips[clip]
            .events
            .iter()
            .filter(|(at, _)| *at == frame)
            .map(|(_, name)| AnimationEvent::Named {
                clip: self.clips[clip].name.clone(),
                frame,
                name: name.clone(),
            })
            .collect();
        for event in named {
            self.emit(event);
        }
        for (at, callback) in &mut self.clips[clip].callbacks {
            if *at == frame {
                callback();
            }
        }
    }

    fn frame_advanced(&mut self, clip: usize) {
        self.frame_dirty = true;
        self.fire_frame_events(clip, self.frame);
        let event = AnimationEvent::FrameChanged {
            clip: self.clips[clip].name.clone(),
            frame: self.frame,
        };
        self.emit(event);
    }

    fn completed(&mut self, clip: usize) {
        let event = AnimationEvent::ClipCompleted {
            clip: self.clips[clip].name.clone(),
        };
        self.emit(event);
    }

    fn evaluate_transitions(&mut self) {
        let Some(active) = self.active else {
            return;
        };
        if self.transitions.is_empty() {
            return;
        }
        let current = self.clips[active].name.as_str();
        let chosen = self.transitions.iter().position(|t| {
            (t.from == "*" || t.from == current)
                && t.to != current
                && (!t.wait_for_finish || self.finished)
                && t.condition.holds(self)
        });
        let Some(chosen) = chosen else {
            return;
        };
        let to = self.transitions[chosen].to.clone();
        if let Condition::Trigger(name) = &self.transitions[chosen].condition {
            let name = name.clone();
            self.triggers.remove(&name);
        }
        self.play(&to, true);
    }

    /// Moves the animation on by `dt` seconds. The component does this from `update`, it is
    /// public for tests and for driving an animator that is not on an entity.
    pub fn advance(&mut self, dt: f32) {
        if self.active.is_none() {
            return;
        }
        self.evaluate_transitions();
        if !self.playing || self.finished || self.speed <= 0.0 || dt <= 0.0 {
            return;
        }
        // A transition may have switched clips.
        let Some(clip) = self.active else {
            return;
        };
        let (count, playback) = (self.clips[clip].frame_count, self.clips[clip].playback);
        if count < 2 {
            if playback == Playback::Once {
                self.timer += dt * self.speed;
                if self.timer >= self.clips[clip].frame_duration(0) {
                    self.finished = true;
                    self.completed(clip);
                    self.evaluate_transitions();
                }
            }
            return;
        }

        self.timer += dt * self.speed;
        let mut guard = 0;
        while guard < 64 && !self.finished {
            guard += 1;
            let duration = self.clips[clip].frame_duration(self.frame);
            if self.timer < duration {
                break;
            }
            self.timer -= duration;
            let previous = self.frame;
            match playback {
                Playback::Loop => {
                    self.frame = (self.frame + 1) % count;
                    if self.frame != previous {
                        self.frame_advanced(clip);
                    }
                    if self.frame == 0 {
                        self.completed(clip);
                    }
                }
                Playback::Once => {
                    if self.frame + 1 >= count {
                        self.frame = count - 1;
                        self.timer = 0.0;
                        self.finished = true;
                        self.completed(clip);
                        self.evaluate_transitions();
                        return;
                    }
                    self.frame += 1;
                    self.frame_advanced(clip);
                }
                Playback::Reverse => {
                    self.frame = if self.frame == 0 {
                        count - 1
                    } else {
                        self.frame - 1
                    };
                    if self.frame != previous {
                        self.frame_advanced(clip);
                    }
                    if self.frame == count - 1 {
                        self.completed(clip);
                    }
                }
                Playback::PingPong => {
                    let mut next = self.frame as i64 + self.direction as i64;
                    if next >= count as i64 {
                        self.direction = -1;
                        next = (count as i64 - 2).max(0);
                        self.completed(clip);
                    } else if next < 0 {
                        self.direction = 1;
                        next = (count as i64 - 1).min(1);
                        self.completed(clip);
                    }
                    self.frame = next as usize;
                    if self.frame != previous {
                        self.frame_advanced(clip);
                    }
                }
            }
        }
    }

    /// Sends what happened since the last time and the frame to show.
    fn deliver(&mut self, ctx: &mut Context<'_>) {
        if self.frame_dirty {
            if let Some(picture) = self
                .active
                .and_then(|clip| self.clips[clip].picture(self.frame))
            {
                ctx.commands
                    .send(ctx.entity, SetSpriteFrame(picture.clone()));
            }
            self.frame_dirty = false;
        }
        for event in self.outbox.drain(..) {
            ctx.commands.send(ctx.entity, event);
        }
    }
}

impl Component for SpriteAnimator {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.frame_dirty = true;
        self.deliver(ctx);
    }

    fn update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.advance(dt);
        self.deliver(ctx);
    }

    fn message(&mut self, ctx: &mut Context<'_>, message: &dyn Any) {
        if message.is::<SpriteRendererReady>() {
            self.frame_dirty = true;
            self.deliver(ctx);
        }
    }
}

#[cfg(all(test, feature = "assets"))]
#[test]
fn grid_clip_reuses_spanned_regions_and_authored_clock() {
    use crate::atlas::{GridAnimationManager, GridSpriteSheet, RgbaImage};
    use glam::Vec2;
    let image = RgbaImage::new(8, 2, vec![255; 64]).unwrap();
    let sheet = GridSpriteSheet::from_image(image, Vec2::splat(2.));
    let texture = super::texture::SpriteTexture::from_grid(&sheet).unwrap();
    let mut manager = GridAnimationManager::with_seed(sheet.sprite_size, 0);
    manager.add_animation_with_fuzz("run", Vec2::ZERO, 2, 0.1, None, 1, 0.8);
    let clip = AnimationClip::from_grid(&texture, &sheet, &manager, "run").unwrap();
    assert_eq!(clip.frame_duration(0), 0.125);
    let second = clip.picture(1).unwrap();
    assert_eq!(second.texture.id(), texture.id());
    assert_eq!(second.source, crate::core::Rect::new(4., 0., 4., 2.));
    assert!(AnimationClip::from_grid(&texture, &sheet, &manager, "missing").is_none());
}


#[cfg(feature = "assets")]
pub(super) fn register_snapshot_codec(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.component("horizon.sprite-animator/1", |value: &SpriteAnimator| {
        if !value.listeners.is_empty() || value.clips.iter().any(|clip| !clip.callbacks.is_empty()) {
            return Err("sprite animator has external event callbacks".into());
        }
        encode_snapshot_state(value)
    }, |bytes| {
        let value: SpriteAnimator = decode_snapshot_state(bytes)?;
        if value.active.is_some_and(|active| active >= value.clips.len())
            || value.clips.iter().any(|clip| clip.frame_count == 0 || !clip.default_duration.is_finite() || clip.default_duration <= 0.0)
        {
            return Err("invalid sprite animator clip state".into());
        }
        Ok(value)
    })?;
    Ok(())
}
