//! Plays the animations of the sheet a sprite is from.
use std::collections::HashMap;
use std::rc::Rc;

use serde::{Deserialize, Serialize};

use super::sprite::SetSpriteFrame;
use super::texture::{SpriteFrame, SpriteTexture};
use crate::assets2d::{SceneAssets, SpriteSource, SpriteView};
use crate::atlas::AnimationDirection;
use crate::graphics::Filter;
use crate::scene::{Component, Context, EntityId, Resources};

/// One animation of a sheet: its pictures in the order they are shown.
pub struct SheetClip {
    name: String,
    frames: Vec<SpriteFrame>,
    /// When each picture is over, in seconds since the round began.
    ends: Vec<f32>,
    /// How many rounds its file gives it, 0 for any number.
    rounds: u16,
}

impl SheetClip {
    fn new(name: &str, view: &SpriteView, texture: &SpriteTexture) -> Self {
        let sprite = &view.definition;
        let count = sprite.frame_count();
        let there = 0..count;
        // The frames between the ends, for the way back.
        let back = 1..count.saturating_sub(1).max(1);
        // The tag of an Aseprite file that runs backwards is stored backwards already.
        let turned = sprite.step.0 < 0;
        let order: Vec<u32> = match sprite.direction {
            AnimationDirection::Reverse if !turned => there.rev().collect(),
            AnimationDirection::Forward | AnimationDirection::Reverse => there.collect(),
            AnimationDirection::PingPong => there.chain(back.rev()).collect(),
            AnimationDirection::PingPongReverse => there.rev().chain(back).collect(),
        };
        let mut end = 0.0;
        let ends = order.iter().map(|&frame| {
            end += sprite.frame_duration_seconds(frame as usize);
            end
        });
        let ends = ends.collect();
        let picture = |&frame: &u32| {
            let (x, y) = sprite.frame_at(frame);
            let [x, y, width, height] = [x, y, sprite.width, sprite.height].map(|n| n as f32);
            SpriteFrame::new(texture.clone(), crate::core::Rect::new(x, y, width, height))
        };
        Self { name: name.to_owned(), frames: order.iter().map(picture).collect(), ends, rounds: sprite.repeat }
    }

    /// Seconds of one round.
    pub fn seconds(&self) -> f32 {
        self.ends.last().copied().unwrap_or(0.0)
    }

    /// The picture at a time of the round. `near` is the one before, which is nearly always it still.
    fn frame_at(&self, time: f32, near: usize) -> usize {
        let begins = |frame: usize| if frame == 0 { 0.0 } else { self.ends[frame - 1] };
        if self.ends.get(near).is_some_and(|end| time < *end && begins(near) <= time) {
            return near;
        }
        self.ends.partition_point(|end| *end <= time).min(self.ends.len().saturating_sub(1))
    }
}

type Sheet = Rc<[SheetClip]>;

/// The animations of the sheets that a scene uses, by file and by whether they are drawn smoothly. All sprites of a
/// sheet share them, and with them one texture, so that they are drawn together.
#[derive(Default)]
pub struct SheetClips2D(HashMap<(String, bool), Sheet>);

impl SheetClips2D {
    /// The animations of the file `source` names. A picture that is no sheet, or a file that can't be read, has none, and
    /// that is kept too.
    fn of(resources: &mut Resources, source: &SpriteSource) -> Sheet {
        let key = (source.asset_path.clone(), source.smooth);
        if let Some(known) = resources.get::<Self>().and_then(|sheets| sheets.0.get(&key)) {
            return known.clone();
        }
        let sheet: Sheet = resources
            .get::<SceneAssets>()
            .and_then(|assets| Self::load(assets, source))
            .unwrap_or_default()
            .into();
        resources.get_or_default::<Self>().0.insert(key, sheet.clone());
        sheet
    }

    /// The picture a sprite of `source` begins with, if that is a sheet.
    pub(crate) fn first_picture(resources: &mut Resources, source: &SpriteSource) -> Option<SpriteFrame> {
        let sheet = Self::of(resources, source);
        let named = sheet.iter().find(|clip| clip.name == source.sprite_name);
        named.or(sheet.first())?.frames.first().cloned()
    }

    fn load(assets: &SceneAssets, source: &SpriteSource) -> Option<Vec<SheetClip>> {
        if !source.is_sheet() {
            return None;
        }
        let filter = if source.smooth { Filter::Linear } else { Filter::Nearest };
        let sheet = assets.sprite_sheet(&source.asset_path, filter).ok()?;
        let mut textures = HashMap::new();
        let mut clips = Vec::new();
        for name in sheet.names() {
            let Ok(Some(view)) = sheet.sprite(name, None) else { continue };
            let picture = (view.definition.image_path.clone(), view.definition.layer.clone());
            let texture = textures.entry(picture).or_insert_with(|| SpriteTexture::new(view.image.clone()));
            clips.push(SheetClip::new(name, &view, texture));
        }
        Some(clips)
    }
}

/// The clips that came to their end in the last tick, with the entity of their animator. One that goes round has no end.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimationEnds2D(pub Vec<(EntityId, String)>);

impl AnimationEnds2D {
    /// Each animator takes back what it said, so that this holds whoever counts the ticks.
    fn forget(resources: &mut Resources, owner: EntityId) {
        if let Some(ends) = resources.get_mut::<Self>().filter(|ends| !ends.0.is_empty()) {
            ends.0.retain(|(entity, _)| *entity != owner);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum End {
    #[default]
    Ahead,
    /// It came in the last tick.
    Now,
    Behind,
}

/// What an animator plays from, found once and kept for as long as its sprite is from the same sheet.
#[derive(Clone)]
struct Playing {
    source: SpriteSource,
    sheet: Sheet,
    clip: Option<usize>,
}

/// Plays the animations of the sheet that the [`SpriteRenderer`](super::SpriteRenderer) beside it is from, which is a
/// `.hor` sheet or an Aseprite file. [`SpriteAnimator`](super::SpriteAnimator) is the one for clips made in Rust.
#[derive(Clone, Serialize, Deserialize)]
pub struct Animator2D {
    /// The name of the clip in the sheet. Without one it is the sprite that is shown. A name that isn't there leaves the
    /// picture as it is.
    pub clip: String,
    /// 1 is as fast as the clip was made. Below 0 it goes backwards.
    pub speed: f32,
    /// Begins again at its end, unless its file says how often it repeats. Otherwise it keeps its last picture.
    pub looping: bool,
    /// Otherwise it holds the picture it has.
    pub playing: bool,
    /// The clip that the time is of.
    current: String,
    time: f32,
    frame: usize,
    end: End,
    /// Whether the picture has to be shown even if it is the same one.
    fresh: bool,
    #[serde(skip)]
    from: Option<Playing>,
}

impl Default for Animator2D {
    fn default() -> Self {
        Self {
            clip: String::new(),
            speed: 1.0,
            looping: true,
            playing: true,
            current: String::new(),
            time: 0.0,
            frame: 0,
            end: End::Ahead,
            fresh: true,
            from: None,
        }
    }
}

impl Animator2D {
    /// Plays a clip. The one it has goes on, or stays at its end. To begin it again there is [`set_time`](Self::set_time).
    pub fn play(&mut self, clip: &str) {
        self.playing = true;
        if self.clip != clip {
            clip.clone_into(&mut self.clip);
            self.begin();
        }
    }

    /// Holds the picture it has.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Whether its clip is being played and has not come to its end.
    pub fn runs(&self) -> bool {
        self.playing && self.end == End::Ahead && self.clip == self.current
    }

    /// Seconds since the clip began, in its round if it goes round.
    pub fn time(&self) -> f32 {
        self.time
    }

    /// Goes to a moment of the clip, and wakes it if it has come to its end.
    pub fn set_time(&mut self, seconds: f32) {
        if seconds.is_finite() {
            (self.time, self.end) = (seconds, End::Ahead);
        }
    }

    /// The number of the picture in the clip.
    pub fn frame(&self) -> usize {
        self.frame
    }

    fn begin(&mut self) {
        self.current.clone_from(&self.clip);
        (self.time, self.frame, self.end, self.fresh) = (0.0, 0, End::Ahead, true);
        if let Some(from) = &mut self.from {
            from.clip = Self::find(&self.clip, from);
        }
    }

    fn find(clip: &str, from: &Playing) -> Option<usize> {
        let name = if clip.is_empty() { &from.source.sprite_name } else { clip };
        // Without a name a sprite shows the first of its sheet.
        if name.is_empty() {
            return (!from.sheet.is_empty()).then_some(0);
        }
        from.sheet.iter().position(|clip| clip.name == name)
    }

    /// Finds the clip if the sprite or the name is another one now.
    fn follow(&mut self, ctx: &mut Context<'_>) {
        if self.clip != self.current {
            self.begin();
        }
        let Some(source) = ctx.get::<SpriteSource>() else {
            self.from = None;
            return;
        };
        let same = |from: &Playing| {
            let was = &from.source;
            (&was.asset_path, &was.sprite_name, was.smooth) == (&source.asset_path, &source.sprite_name, source.smooth)
        };
        if self.from.as_ref().is_some_and(same) {
            return;
        }
        let source = source.clone();
        let sheet = SheetClips2D::of(ctx.resources, &source);
        let mut from = Playing { source, sheet, clip: None };
        from.clip = Self::find(&self.clip, &from);
        self.from = Some(from);
        self.fresh = true;
    }

    /// Moves on by so many seconds.
    fn go_on(&mut self, seconds: f32) {
        self.end = if self.end == End::Ahead { End::Ahead } else { End::Behind };
        let Some(clip) = self.from.as_ref().and_then(|from| from.sheet.get(from.clip?)) else { return };
        let round = clip.seconds();
        let rounds = if self.looping { clip.rounds } else { clip.rounds.max(1) };
        if self.playing && self.speed.is_finite() {
            self.time += seconds * self.speed;
        }
        let mut within = self.time;
        if rounds == 0 {
            self.end = End::Ahead;
            if !(0.0..round).contains(&self.time) {
                self.time = self.time.rem_euclid(round);
                // The rest of a division can be rounded up to all of it.
                if self.time >= round {
                    self.time = 0.0;
                }
            }
            within = self.time;
        } else {
            let whole = round * f32::from(rounds);
            let is_over = if self.speed < 0.0 { self.time <= 0.0 } else { self.time >= whole };
            self.time = self.time.clamp(0.0, whole);
            if self.playing && self.speed != 0.0 {
                self.end = match (is_over, self.end) {
                    (false, _) => End::Ahead,
                    (true, End::Ahead) => End::Now,
                    (true, _) => End::Behind,
                };
            }
            if self.time >= whole {
                within = round;
            } else if self.time >= round {
                within = self.time % round;
            }
        }
        let frame = clip.frame_at(within, self.frame);
        self.fresh |= frame != self.frame;
        self.frame = frame;
    }

    /// Gives the sprite its picture if it is another one.
    fn show(&mut self, ctx: &mut Context<'_>) {
        if !std::mem::take(&mut self.fresh) {
            return;
        }
        let Some(from) = &self.from else { return };
        let picture = from.clip.and_then(|clip| from.sheet[clip].frames.get(self.frame));
        if let Some(picture) = picture {
            ctx.commands.send(ctx.entity, SetSpriteFrame(picture.clone()));
        }
    }
}

impl Component for Animator2D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.follow(ctx);
        self.show(ctx);
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.follow(ctx);
        self.go_on(dt);
        self.show(ctx);
        AnimationEnds2D::forget(ctx.resources, ctx.entity);
        if self.end == End::Now {
            let name = match &self.from {
                Some(Playing { sheet, clip: Some(clip), .. }) => sheet[*clip].name.clone(),
                _ => self.clip.clone(),
            };
            ctx.resources.get_or_default::<AnimationEnds2D>().0.push((ctx.entity, name));
        }
    }

    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if !active {
            AnimationEnds2D::forget(resources, owner);
        }
    }

    fn removed(&mut self, owner: EntityId, resources: &mut Resources) {
        AnimationEnds2D::forget(resources, owner);
    }

    /// Asked before a tick, about that tick.
    fn stays_as_it_is(&self) -> bool {
        let holds = !self.playing || self.speed == 0.0 || self.end == End::Behind && !self.looping;
        holds && self.end != End::Now && self.from.is_some() && !self.fresh && self.clip == self.current
    }
}

pub(super) fn register_snapshot_codecs(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    // Pictures come from files, so whoever goes back finds them there again.
    codecs.host_resource::<SheetClips2D>();
    codecs.component("horizon.animator-2d/1", encode_snapshot_state::<Animator2D>, decode_snapshot_state::<Animator2D>)?;
    codecs.resource(
        "horizon.animation-ends-2d/1",
        encode_snapshot_state::<AnimationEnds2D>,
        decode_snapshot_state::<AnimationEnds2D>,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphics::Image;

    fn clip(rounds: u16) -> SheetClip {
        let texture = SpriteTexture::new(Image::from_rgba(1, 1, vec![255; 4], Filter::Nearest).unwrap());
        let frames = vec![SpriteFrame::whole(texture); 3];
        SheetClip { name: "walk".into(), frames, ends: vec![0.25, 0.5, 1.0], rounds }
    }
    fn animator(clip: SheetClip) -> Animator2D {
        let sheet = [clip].into();
        let mut animator = Animator2D { from: Some(Playing { source: SpriteSource::default(), sheet, clip: None }), ..Default::default() };
        animator.play("walk");
        animator
    }
    fn steps(animator: &mut Animator2D, count: usize) -> Vec<(usize, bool)> {
        let step = |_| {
            animator.go_on(0.125);
            (animator.frame(), animator.end == End::Now)
        };
        (0..count).map(step).collect()
    }

    #[test]
    fn a_clip_goes_round_or_ends_once() {
        let mut round = animator(clip(0));
        let seen: Vec<_> = steps(&mut round, 9).iter().map(|step| step.0).collect();
        assert_eq!(seen, [0, 1, 1, 2, 2, 2, 2, 0, 0]);
        assert_eq!(round.time(), 0.125);

        let mut once = animator(clip(0));
        once.looping = false;
        let seen = steps(&mut once, 10);
        assert_eq!(seen.iter().filter(|step| step.1).count(), 1);
        assert_eq!((seen[7], seen[9]), ((2, true), (2, false)));
        assert!(!once.runs());

        // The file says twice, and nobody has to say so again.
        let seen = steps(&mut animator(clip(2)), 20);
        assert_eq!(seen.iter().position(|step| step.1), Some(15));
        assert_eq!(seen[8], (0, false));
    }

    #[test]
    fn a_clip_that_runs_goes_on() {
        let mut animator = animator(clip(0));
        steps(&mut animator, 3);
        animator.play("walk");
        assert_eq!(animator.time(), 0.375);
        // At its end it stays there, until its time is set.
        animator.looping = false;
        steps(&mut animator, 8);
        assert!(!animator.runs());
        animator.play("walk");
        assert_eq!((animator.time(), animator.runs()), (1.0, false));
        animator.set_time(0.0);
        assert!(animator.runs());
        assert_eq!(steps(&mut animator, 8).iter().filter(|step| step.1).count(), 1);
        animator.set_time(0.0);
        // Backwards from the end.
        animator.looping = true;
        animator.speed = -1.0;
        assert_eq!(steps(&mut animator, 1), [(2, false)]);
    }
}
