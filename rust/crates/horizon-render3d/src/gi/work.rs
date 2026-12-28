//! Which probe is drawn next, and where it stands.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use glam::{IVec3, Vec3};
use horizon_core::log_warning;
use horizon_nanite::gpu::{C_REQUESTS, GpuEnvironment, GpuLight};

use super::ease::ease;
use super::grid::{Grid, Jumps, MOST_PROBES, MOST_VOLUMES, rows};
use super::in_view::{InView, stand_apart};
use super::keep::{self, Part, Progress, Saving};
use super::pace::Pace;
use super::shares::{Factors, Held, Parts};
use super::sight::{Ball, Far, Tiles, UNKNOWN, balls_in};
use super::stood::{self, Known, Shape, Stood};
use super::{Field, GATHER_PASS, LIGHT, PASSES, PLACE, SIGHT, Stage, is_wanted};
use crate::at_once::{array_at_once, join};
use crate::capture::{Capture, FACES, Gather, Lit, NEAR, Studio};
use crate::frame::Passes;
use crate::resources::{Gpu, SceneResources, storage_buffer, uniform_buffer};
use crate::sky::bind;
use crate::trial::{NEAR_FIRST, PROBE_FIRST};
use crate::{KeptLight, LightProbeVolume, LightStore, RenderWorld3D};

/// Times a probe is drawn at least after something changed. Each one takes the light one bounce further.
const ROUNDS: u8 = 4;
/// Rounds after those for the probes whose light still changes.
const MORE_ROUNDS: u32 = 24;
/// The same for those whose light gets less. In a room with bright walls that has just been shut much of it is left after 24.
const LAST_ROUNDS: u32 = 48;
/// The change that is too small for another round, as a part of a probe's own light and of that of the brightest one.
const SMALL: [f32; 2] = [0.01, 1.0e-4];
/// Times a probe is moved before it is given up.
const MOVES: u8 = 4;
/// Probes that may be finished in a frame.
const ANSWERS: usize = 64;
/// Frames in which a volume comes in once its probes have light.
const FADE: f32 = 30.0;
/// Frames without a new mesh before probes are drawn. While a scene loads, each new mesh would have all of them drawn again.
const CALM: u32 = 8;
/// Frames that a lamp stays as it is before a small difference counts as another light. A flame never does.
const STEADY: u32 = 30;
/// Light that is another one again before so many frames are over goes on changing, and when it has done so for so many it is
/// thought never to rest, as the sun of a day that passes.
const GOES_ON: [u32; 2] = [90, 180];
/// While light never rests the probes nearest to the camera are drawn in every round and the others take turns. These are a
/// quarter of all that see it, and no fewer than this.
const NEAR_ONES: usize = 32;
/// How much brighter or darker a flame gets than it was when the probes saw it, and how many metres it sways.
const FLICKER: (f32, f32) = (2.0, 0.15);
/// Metres from its place in the grid where a probe begins to look for one. Walls and floors are at round places as grids are,
/// and exactly on a surface rounding would decide on which side of it a probe stands.
const BESIDE: Vec3 = Vec3::new(0.0031, 0.0047, 0.0023);
/// Pages a face may ask for. If it misses more it asks again.
const PAGES: u64 = 128;
/// Probes that get their first light together. The room around the camera has to be among the first.
const GROUP: u32 = 96;
/// Probes that are drawn before all others, once and in a few frames. They say how bright it is around the camera, and until they do
/// a closed room is as bright as if it had no roof, on a slow computer for many seconds.
const FIRST_FEW: usize = 32;
/// How long after its cover the frames of a scene may take longer than later, see [`Pace::fits`]. Nobody plays yet then.
const EARLY: Duration = Duration::from_secs(3);
/// Rounds of the first group before the next one begins.
const FIRST_ROUNDS: u8 = 3;
/// With `near_first`, the rounds that the probes near the camera get at most on top of their own once nobody is dark. Each takes the
/// light one bounce further, and in a closed room whose walls give back 0.7 of it 2 % are missing after eleven rounds. Those whose light
/// hardly changes any more get none of them, so in most places it is over sooner.
const NEAR_ROUNDS: u8 = 10;
/// Rounds after which the next group begins in any case. Something that moves all the time has probes drawn again without an end. The
/// second number is for the groups after the first one, which want two.
const LONGEST_ROUNDS: [u8; 2] = [6, 3];
/// How much farther away a probe counts that nobody in the room of the camera is known to see, as the square of it. Those in the walls of
/// a room, under its floor and outside are as many as those in it, and the end of the room would wait for them.
const HIDDEN: f32 = 16.0;
/// The part of a finished probe's light that one without light is thought to get, if they may see each other. Too dark is
/// better than a closed room that shines. In the open the light of the sky stays, see `light_until_then` in gi.wgsl.
const GUESS: f32 = 0.8;
/// The light that arrives at the walls of a room beside what arrives at the probes in it. Those in the middle see more of the windows, and
/// the corners get less.
const AT_THE_WALLS: f32 = 0.8;
/// Times that light goes from probe to probe in [`send_on`]. With white walls, which send back two thirds of it, a hundredth is missing
/// after twelve.
const SENT_ON: u32 = 12;
/// The part of a probe's light that may still be missing for the views to see it as it is.
const NEARLY_ALL: f32 = 0.1;
/// The part of what a probe sees that has to be walls and ground for it to stand in a room.
const CLOSED: f32 = 0.6;
/// The same for a room whose walls send most of its light to each other. In front of a house, where the street and its wall are three
/// quarters of all, most of it still comes from the sky.
const SHUT: f32 = 0.8;
/// Rounds more that a view's own part of such a room has once the walls that nobody sees have light of their own.
const WITH_IT: u8 = 2;
/// `IN_ROOM` in gi.wgsl. It comes on top of the lux that a probe in a room is thought to get, and keeps the light of the sky out.
const IN_ROOM: f32 = 65_536.0;
/// The part of the way to a new estimate that the views go in a frame.
const GOES_OVER: f32 = 0.1;
/// `UNTOLD` in gi.wgsl. The lux that a probe is thought to get which nobody has told anything come on top of it.
pub const UNTOLD: f32 = 524_288.0;
/// Probes around a camera that say how bright it is there, as many as a cell has. Of 27 half stood outside of a small cellar.
const AROUND: usize = 8;
/// The part of all probes with light that are darker than what the others are thought to get at least.
const DARKER: usize = 10;
/// `TELLS` in gather.wgsl. How far a probe tells others of its light, in probes along each axis.
const TELLS: u32 = 3;
/// How far one in the room of the camera says at most which others may stand in it, when its round is small, as those are with which a
/// scene begins. Asking takes time, so all of a round ask no more than so many, with a cover and without.
const TELLS_FAR: u32 = 8;
const ASKS: [u32; 2] = [1_500_000, 150_000];
/// Frames in which the first light of a probe comes in.
const COMES_IN: f32 = 20.0;
/// On top of `UNTOLD` a share of 31/32 is rounded to 1, which would show what was guessed once more.
const _: () = assert!(COMES_IN < 32.0);
/// `HALF_IN` in gi.wgsl. Up to this share of its first light a probe only adds what is brighter than the estimate, and from there on the
/// rest comes in too.
const HALF_IN: f32 = 0.5;
/// `Gi::piece` of a game.
pub const PIECE: u32 = 4096;
/// `Gi::while_running` of a game. Each time all of the light is read back, some megabytes in a large level.
pub const WHILE_RUNNING: Duration = Duration::from_secs(60);
/// How long a program that ends waits for the graphics card at most.
const LAST_WAIT: Duration = Duration::from_secs(5);
/// Bytes of how many pages a face misses, and which.
const ASKED: u64 = 8 + PAGES * 8;
/// Times a probe looks around at most while pages are missing. The show's room takes four. Where a camera moves pages may come
/// all the time, and a volume must not wait for that.
const PATIENCE: u8 = 12;
/// Stands in a list of probes for one whose answer nobody wants anymore.
const NOBODY: u32 = u32::MAX;
/// `IN_DOUBT` in gi.wgsl.
const IN_DOUBT: f32 = 1.0e6;
const _: () = assert!(60_000.0 < IN_ROOM && IN_ROOM + 60_000.0 < UNTOLD && UNTOLD + 60_000.0 < IN_DOUBT);
/// Probes in a frame of which it is asked whether what they see of the places around them is still so, and those that say it.
const DOUBTS: u32 = 64;
/// Frames for which a probe with light waits at most until something has passed that stands where it is, and how many of those that
/// were switched off by such a thing are looked at in a frame.
const PASSES_IN: u32 = 180;
const PASSED: usize = 64;
/// Frames for which the place of such a probe has to be free before it looks at it again. Each time it takes twice as long, so often at most,
/// or something that swings to and fro would keep it busy for good.
const FREE_FOR: (u32, u32) = (4, 10);
const SAID: usize = 512;
/// Probes beside something that changed that may be drawn on top of `light_probe_faces`, and the frames after which one more may.
/// Something that moves all the time would have them drawn in every frame otherwise.
const AHEAD: u32 = 96;
const AHEAD_AGAIN: u32 = 4;
/// Of so many probes one is of the round that runs while others wait beside something that changed and none are left on top. Where new
/// things come all the time some always wait, and the round must get on too.
const ROUND_TOO: u32 = 2;
/// Metres that a probe steps back among those that wait when what it saw had changed again by the time it was drawn.
const STEPS_BACK: f32 = 1.0;
/// A program that draws ten frames a second may draw this many times as many of [`AHEAD`] in each.
const SLOW: f32 = 4.0;
/// Seconds that a frame behind a cover may take. With more probe faces than fit into them there are fewer in the next one, but never
/// fewer than this part of them.
///
/// Each round waits a few frames for its last answers, so with few long frames most of the time goes by without any faces.
const ANSWERS_IN: f32 = 0.1;
const LEAST_BEHIND_A_COVER: f32 = 0.1;
/// Seconds without a frame after which a program has rested and wasn't slow.
const RESTED: f32 = 0.3;
/// For the test that wants to see what happens without the boxes around things that jump and around the probes beside them.
#[cfg(test)]
pub(super) static NO_BOX_BESIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `Gather` in gather.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuGather {
    to_world: [[f32; 4]; 3],
    moved: [f32; 3],
    first: u32,
    counts: [u32; 3],
    index: u32,
    cell: [u32; 3],
    slot: u32,
    held: u32,
    /// What each part of the light counts for now, a byte for each, for the colour of all of it.
    counts_now: u32,
    pad: [u32; 2],
    /// From the probe to each of the cameras, with a 1 behind those that there are.
    eyes: [[f32; 4]; VIEWS],
}

/// `Answer` in gather.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuAnswer {
    around: Around,
    sees: Sees,
}

/// A bit for each place up to [`TELLS`] away along each axis: whether nothing stands between a probe and that place, no pane either.
/// What [`Far`] knows of the pieces of its faces can't say that, because in each of them only the farthest thing counts. After those one
/// for each camera.
type Sees = [u32; 12];
/// The cameras that a probe is asked about.
const VIEWS: usize = 4;

/// What a probe has seen, and where the cameras were then.
struct Saw {
    sees: Sees,
    eyes: [Vec3; VIEWS],
}

impl Saw {
    /// Whether it sees a camera. Nobody knows once that is somewhere else.
    fn sees_view(&self, view: usize, eye: Vec3) -> Option<bool> {
        let bit = (TELLS as usize * 2 + 1).pow(3) + view;
        (view < VIEWS && self.eyes[view].distance_squared(eye) < 0.1).then(|| self.sees[bit / 32] >> (bit % 32) & 1 == 1)
    }
}

/// Whether a probe with such a sight sees the place that is so many probes away from its own.
fn sees_place(sees: &Sees, to: IVec3) -> bool {
    let (tells, side) = (TELLS as i32, TELLS as usize * 2 + 1);
    if to.abs().max_element() > tells {
        return false;
    }
    let at = (to + tells).to_array().map(|at| at as usize);
    let number = at[0] + side * (at[1] + side * at[2]);
    sees[number / 32] >> (number % 32) & 1 == 1
}

/// What a probe has around it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Around {
    /// The part of all directions in which it sees the back of a surface.
    backs: f32,
    /// Metres to the nearest back and the nearest front.
    back: f32,
    front: f32,
    /// These three are the colour of all light, as if what shines were white. The largest is the part of the light that is sent back by
    /// what it sees. The sky sends back none.
    red: f32,
    to_back: [f32; 3],
    green: f32,
    to_front: [f32; 3],
    blue: f32,
    /// Of each part, the mean from all directions, at the strength that it is kept for.
    light: Parts,
    far: Far,
}

/// How far a probe should stand from what is around it, as a part of the distance between two of them.
const AIR: f32 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Stays,
    /// To this distance from its place in the grid.
    Moves(Vec3),
    Off,
}

/// Where a probe should stand that is `moved` from its place in a grid with this spacing.
fn judge(around: &Around, moved: Vec3, spacing: f32, moves_left: bool) -> Verdict {
    let most = spacing * 0.45;
    let air = spacing * AIR;
    if around.backs > 0.25 {
        // Inside of something: out through the nearest of its walls, and a little away from it.
        let out = |air: f32| moved + Vec3::from(around.to_back) * (around.back + air);
        let far = [air, air * 0.5, air * 0.25].map(out).into_iter().find(|to| to.length() <= most);
        return match far {
            Some(to) if moves_left => Verdict::Moves(to),
            _ => Verdict::Off,
        };
    }
    if around.front < air && moves_left {
        let to = moved - Vec3::from(around.to_front) * (air - around.front);
        if to.length() <= most && to.distance(moved) > spacing * 0.02 {
            return Verdict::Moves(to);
        }
    }
    if around.front < NEAR * 2.0 { Verdict::Off } else { Verdict::Stays }
}

/// What is known of a probe since it was drawn.
#[derive(Clone, Copy, Debug)]
struct Answer {
    around: Around,
    /// Some of what it saw was coarser than it should be, because pages were missing.
    coarse: bool,
    /// Another probe of its frame missed a page. Of all that miss it in a frame only the first one asks, so this one may have
    /// missed it too and doesn't know.
    unsure: bool,
    /// Its faces are from more than one frame, and `unsure` only knows about the last.
    spans: bool,
}

impl Answer {
    /// Whether a place can't be found from this yet. One that already gives light only waits for what it missed itself.
    fn looks_again(&self, lit: bool, missed_in_round: bool) -> bool {
        self.coarse || !lit && (self.unsure || self.spans && missed_in_round)
    }
}

/// First each probe looks for a place, for which nobody needs any light. Then it is drawn where it stands.
#[derive(Clone, Copy, Debug)]
struct Probe {
    /// The volume it belongs to.
    grid: u16,
    /// Its group hasn't begun yet.
    waits: bool,
    /// A camera sees it, or a probe does that has this too. Only says who goes first after a start.
    inside: bool,
    /// It has no place yet, or what stands around it isn't what it was.
    looks: bool,
    /// Times it looked, or was drawn for the last time, while pages were missing.
    waited: u8,
    /// Times it will be drawn again.
    left: u8,
    moves: u8,
    counts: bool,
    /// It has been drawn in this round.
    asked: bool,
    /// Something around it changed since, or while its faces were drawn, so the answer is about what isn't there anymore.
    outdated: bool,
    answer: Option<Answer>,
    /// It has been drawn with light since the volume is there.
    lit: bool,
    /// Much of what the walls send back is still missing in its light. The views go on seeing the estimate wherever its own light is darker
    /// than that.
    holds: bool,
    /// Its light doesn't count at the moment although it was drawn before, because no place was found for it or it stands somewhere else
    /// now. When it is drawn again all of it is back in one frame.
    gone: bool,
    /// It had light once, or no place was found for it. The groups after its own don't wait for it any more, whatever moves
    /// around it.
    once: bool,
    /// How far it is from its place in the grid. What the GPU shows stays where it was until it is drawn here with light.
    at: Vec3,
    /// What it had around it the last time, and how far that was from the time before.
    light: Parts,
    change: Parts,
    /// The mean of what is still missing in its light, as [`send_on`] works it out. Its light together with this is the estimate.
    misses: f32,
    /// The part of the light around it that is sent back by what it sees.
    white: f32,
    /// Which of all probes with light it was, in the order in which they were drawn. Each one sees the light of those before it.
    number: u32,
    /// The colour of its light, as if what shines were white.
    color: Vec3,
    /// Lux that it is thought to get as long as it has no light or holds it back.
    guess: f32,
    /// What the views see of that. It goes over to a new estimate over some frames.
    shows: f32,
    /// Somebody has told it that.
    told: bool,
    /// And it is in a room, where no light of the sky is thought to be.
    in_room: bool,
    /// The light of the nearest one that told it, and the least of those.
    hears: Heard,
    /// Something that it sees moved a moment ago or still does. The places behind it are seen by nobody, wherever it is by
    /// now, and without this they would be black.
    doubts: bool,
    /// This round isn't its turn.
    skips: bool,
    /// Something beside it has come, moved or gone. It is drawn before all others and waits for no round, because the places that
    /// were uncovered have no light but what is thought until it says that it sees them.
    first: bool,
    /// Something beside it came, went or moved far in one frame, and it hasn't been drawn with light since. What moves a little in each
    /// frame is none of that, or the pixels around it would never take turns.
    jumped: bool,
    /// Something that never stands still was where it is while it was drawn. If that has switched it off nobody says when the thing is
    /// gone, so it looks for its place again as soon as it is free, see [`Work::let_pass`].
    passed: bool,
    /// Since which frame it waits until such a thing has passed or, while it is off, since which its place is free.
    since: Option<u32>,
    /// Times it has looked again because its place was free.
    again: u8,
}

/// The light that a probe without any was told, and the probe that told it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Heard {
    light: f32,
    by: u32,
    /// The part of what that one sees that is walls and ground, see [`CLOSED`].
    closed: f32,
    /// How far away it is, in probes. Whoever is nearer knows better. At the far end of a room it is much darker than at its windows.
    apart: u32,
}

impl Heard {
    const NOTHING: Self = Self { light: f32::INFINITY, by: NOBODY, closed: 0.0, apart: u32::MAX };

    /// Without what it was told by one of `drawn`, in order of their numbers, which are about to tell their light of now. In the first of
    /// its rounds a probe has no light yet that comes from the walls, a small part of what it has in the end. Whoever is far from the
    /// camera waits for its own turn much longer than that, and would be nearly black until then.
    fn before(self, drawn: &[u32]) -> Self {
        if drawn.binary_search(&self.by).is_ok() { Self::NOTHING } else { self }
    }
    fn hear(&mut self, other: Self) {
        if (other.apart, other.light) < (self.apart, self.light) {
            *self = other;
        }
    }
}

/// Whether the end of a round finds nothing to do with a probe, in this frame or in any other until something changes.
fn has_ended(probe: &Probe) -> bool {
    !(probe.waits || probe.looks || probe.left > 0 || probe.asked || probe.outdated || probe.skips)
        && probe.answer.is_none()
        && probe.change == Parts::default()
}

impl Probe {
    /// Looks for its place from the beginning, whatever it knew. So the place depends on nothing but what stands around it.
    fn look(&mut self) {
        (self.looks, self.waited, self.moves, self.at) = (true, 0, MOVES, BESIDE);
        (self.left, self.asked, self.outdated, self.answer, self.first) = (ROUNDS, false, false, None, false);
        (self.passed, self.again) = (false, 0);
    }
    /// Whether it is off only because something that never stands still was in its place.
    fn is_off_for_now(&self) -> bool {
        self.passed && !self.counts && !self.looks
    }
    /// `far` is what is known of its sight, which it may have although it has no answer.
    fn progress(&self, far: Far) -> Progress {
        let answer = self.answer.filter(|_| !self.outdated);
        let is = [
            self.looks,
            self.counts,
            self.asked && answer.is_some(),
            self.lit,
            answer.is_some(),
            answer.is_some_and(|a| a.coarse),
            answer.is_some_and(|a| a.unsure),
            answer.is_some_and(|a| a.spans),
            self.waits,
            self.doubts,
            self.holds,
            self.in_room,
            self.is_off_for_now(),
        ];
        Progress {
            at: self.at.into(),
            is: (0..).zip(is).map(|(at, is)| u32::from(is) << at).sum(),
            times: [self.waited, self.left, self.moves, (self.white * 255.0) as u8],
            light: self.light,
            change: self.change,
            guess: if self.told { self.guess } else { -1.0 },
            around: Around { far, ..answer.map_or(Zeroable::zeroed(), |answer| answer.around) },
        }
    }
    /// As it was when it had come so far.
    fn at_progress(grid: u16, from: &Progress) -> Self {
        let is = |at: u32| from.is >> at & 1 != 0;
        let [waited, left, moves, white] = from.times;
        Self {
            grid,
            waits: is(8),
            inside: false,
            looks: is(0),
            waited: waited.min(PATIENCE),
            left: left.min(ROUNDS),
            moves: moves.min(MOVES),
            counts: is(1),
            asked: is(2),
            outdated: false,
            answer: is(4).then_some(Answer { around: from.around, coarse: is(5), unsure: is(6), spans: is(7) }),
            lit: is(3),
            holds: is(3) && is(10) && left > 0 && from.guess >= 0.0,
            gone: is(3) && !is(1),
            once: is(3) || !is(0) && !is(1),
            at: from.at.into(),
            light: from.light,
            change: from.change,
            misses: 0.0,
            white: f32::from(white) / 255.0,
            number: 0,
            color: Vec3::ZERO,
            guess: if from.guess >= 0.0 { from.guess } else { UNTOLD },
            shows: if from.guess >= 0.0 { from.guess } else { UNTOLD },
            told: from.guess >= 0.0,
            in_room: is(11),
            hears: Heard {
                light: if from.guess >= 0.0 { from.guess / (std::f32::consts::PI * GUESS) } else { f32::INFINITY },
                by: NOBODY,
                closed: if is(11) { CLOSED } else { 0.0 },
                apart: if from.guess < 0.0 { u32::MAX } else { TELLS },
            },
            doubts: is(9),
            skips: false,
            first: false,
            jumped: false,
            passed: is(12),
            since: None,
            again: 0,
        }
    }
    /// Whether it gives all the light it can for now, or none for good.
    fn has_light(&self) -> bool {
        !self.looks && (self.lit || !self.counts)
    }
    /// The last number of its place once all of its light is there.
    fn whole(&self) -> f32 {
        if self.doubts { IN_DOUBT } else { 1.0 }
    }
    /// The estimate as the GPU gets it. With a share of its own light behind the point it has to be a whole number.
    fn estimate(&self) -> f32 {
        self.shows + if self.told && self.in_room { IN_ROOM } else { 0.0 }
    }
    /// The share of its light up to which it comes in for now. Until its round is over nobody knows how much is missing in it.
    fn comes_in_to(&self) -> f32 {
        if self.lit && !self.holds { 1.0 } else { HALF_IN }
    }
    /// Whether it has no light and will get some.
    fn is_dark(&self) -> bool {
        !self.lit && (self.looks || self.counts)
    }
    /// Whether it is dark and never had its turn.
    fn is_new(&self) -> bool {
        self.is_dark() && !self.once
    }
    /// Whether it is drawn in a round in which probes look for places, or in one for light. While some are still dark, one
    /// that has light gets more of it only until `enough` rounds are left.
    fn is_next(&self, looking: bool, enough: u8) -> bool {
        !self.waits && !self.first && self.looks == looking && (looking || !self.skips && self.left > if self.lit { enough } else { 0 })
    }
}

/// Whether the light around a probe is still on its way when the brightest ones have `most`.
fn is_unsettled(probe: &Probe, seen: &Seen, most: &Parts) -> bool {
    probe.counts && seen.held.is_unsettled(&seen.environment, &probe.light, &probe.change, most, SMALL)
}

/// Whether a probe may have one more round after so many. Light that gets less may have more of them than light that gets more.
fn goes_on(probe: &Probe, added: u32) -> bool {
    added < if probe.change.iter().sum::<f32>() < 0.0 { LAST_ROUNDS } else { MORE_ROUNDS }
}

const FREE: u8 = 0;
const MAPPING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;

/// Answers on their way to the processor.
struct Copy {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    probes: Vec<u32>,
    /// The first of them was begun in an earlier frame.
    spans: bool,
}

/// What the light depends on besides what stands in the world.
#[derive(Default)]
struct Seen {
    /// With the strengths that its parts are kept for, see [`Held::fixed`].
    environment: GpuEnvironment,
    /// The parts that there are, or have been since the first volume came.
    held: Held,
    /// What they count for in this frame.
    factors: Factors,
    /// The lamps as the faces are lit by them. One that flickers stays here as it was at first.
    lights: Vec<GpuLight>,
    /// The lamps of the last frame, and how long all of them have been as they are.
    last: Vec<GpuLight>,
    steady: u32,
    /// Meshes that were loaded.
    meshes: u32,
}

/// What is known of the light of a volume and its file.
#[derive(Default)]
struct Book {
    /// What its file is found by, as of the light that rested last.
    name: Vec<u8>,
    /// Its light is another one than that of the file.
    new: bool,
    /// The light came from a file, or a model came to the scene since, and this stood there before. Nobody knows yet whether it
    /// still does.
    before: Option<Vec<Known>>,
    /// All of its probes had found their places. Some of them may look for another one since, because of something new.
    stood: bool,
    /// The file is on its way. Holds whether only finished light helps.
    comes: Option<bool>,
}

/// What may have changed for a probe.
struct Changes {
    /// All that shines, whether a probe sees it or not.
    sun: bool,
    /// What lamps reach that are others now. `None` stands for everything, as in `things`.
    lamps: Option<Vec<Ball>>,
    things: Option<Vec<Ball>>,
    /// Where something came, went or moved far in one frame, see `Stood::jumped`.
    jumped: Vec<Ball>,
}

/// The pipelines that draw the probes and gather what they find. They stay when the scene is another one, with which all of
/// [`Work`] begins anew.
pub struct Tools {
    /// By place in `PASSES`, from `LIGHT` on.
    stages: [Stage; 3],
    gather: Gather,
    pub(super) add: super::ease::Stage,
}

impl Tools {
    pub fn new(gpu: &Gpu) -> Self {
        debug_assert_eq!(GATHER_PASS.entry, PASSES[LIGHT].entry);
        let stages = || array_at_once(|at| Stage::new(gpu, &PASSES[[LIGHT, SIGHT, PLACE][at]]));
        let others = || join(|| Gather::new(gpu), || super::ease::adding(gpu));
        let (stages, (gather, add)) = join(stages, others);
        Self { stages, gather, add }
    }
}

/// How far the probes are that light what the views show, while the first light is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InSight {
    /// Some of them haven't begun.
    Begins,
    /// All have begun and go on nearly to the end, and nobody else begins.
    GoesOn,
    /// The walls of the same rooms that no view shows begin, so many probes at most. They send a part of the light that is seen, and until
    /// they have some of their own an estimate stands for it that is rather too dark.
    Beside(usize),
    /// What is in view goes on with that light.
    GoesOnWithIt,
    /// It is the turn of all others.
    Done,
}

impl InSight {
    /// What comes once a group has its light. `begins` says that some in view still wait, `beside` that some beside them do, and `seen` how
    /// many the views show. As many again may begin beside them, or a flat with all its rooms would be the next.
    fn next(self, begins: bool, beside: bool, seen: usize) -> Self {
        match self {
            _ if begins => Self::Begins,
            Self::Begins => Self::GoesOn,
            Self::GoesOn if beside => Self::Beside(seen.max(GROUP as usize)),
            Self::Beside(1..) if beside => self,
            Self::Beside(_) => Self::GoesOnWithIt,
            Self::GoesOn | Self::GoesOnWithIt | Self::Done => Self::Done,
        }
    }
}

pub struct Work {
    capture: Capture,
    /// By place in `PASSES`, from `LIGHT` on.
    stages: [Stage; 3],
    gather: wgpu::Buffer,
    answers: wgpu::Buffer,
    /// The pages that each face of the current probe misses, and those of all probes that `answers` is about.
    asked: [wgpu::Buffer; 2],
    copies: Vec<Copy>,
    probes: Vec<Probe>,
    /// By probe, how far it saw when it was drawn last.
    far: Vec<Far>,
    tiles: Tiles,
    stood: Stood,
    /// All that stood in the world at a time since which every change was told to the probes that see it.
    told: Option<Vec<Known>>,
    /// A probe was drawn after that.
    drew: bool,
    /// Something moved, and light that changes with it goes on from probe to probe.
    spreads: bool,
    made_for: Vec<LightProbeVolume>,
    /// The generation of the field that the groups belong to.
    groups: Option<(u64, [wgpu::BindGroup; 3])>,
    /// The probe whose faces are being drawn, and the next of them.
    current: Option<(u32, u32)>,
    /// Those with [`Probe::first`] that wait to be drawn, by their metres to what changed. The last one is the next.
    ahead: Vec<(f32, u32)>,
    /// The same for those that were drawn and whose answers are on their way.
    ahead_asked: Vec<(f32, u32)>,
    /// How many of them may still be drawn on top of `light_probe_faces`, see [`AHEAD`].
    on_top: u32,
    /// Counts up through the probes that are drawn while some wait ahead and none are left on top.
    by_turns: u32,
    /// When the last frame was, and as how many frames of a fast program this one counts.
    last_frame: Option<Instant>,
    slow: u32,
    /// The part of the faces behind a cover that a frame has room for.
    behind_a_cover: f32,
    /// Counts up through the probes.
    next: u32,
    /// This round is for places. All probes of a round are drawn before any of them moves or counts, so when their answers
    /// come makes no difference.
    looking: bool,
    /// Some probes have no light yet.
    starting: bool,
    /// Some have, but still show an estimate, see [`Probe::holds`].
    holds: bool,
    /// All probes have ended, see [`has_ended`]. A large level has thirty thousand of them, and going through them several times
    /// in each frame takes milliseconds. Whoever gives one something to do says so here.
    ended: bool,
    /// The probes for which [`has_ended`] isn't true, with the step at which [`choose`](Self::choose) comes to each of them, in the
    /// order of the steps. Some may have ended since. Without `is_listed` nobody knows which they are.
    open: Vec<[u32; 2]>,
    is_listed: bool,
    /// The things that never stand still, where they are in this frame, and whether they go somewhere.
    restless: Vec<(Ball, bool)>,
    /// The probes that are off because of one of them. They wait here until their places are free.
    passed: Vec<u32>,
    /// The number of this frame.
    frame: u32,
    /// The first group of probes has its light. The next one begins in the same frame.
    first_group: bool,
    /// The [`FIRST_FEW`] have their turn.
    first_few: bool,
    /// Rounds with light since the last group began, as long as it is starting.
    seen_rounds: u8,
    /// Behind a cover, whether the camera may see some of those whose group hasn't begun.
    more_inside: bool,
    /// Some light comes from a file that wasn't finished, and may be that of probes around another camera.
    elsewhere: bool,
    /// The lux that probes are thought to get which nobody has told anything. Below 0 as long as no probe has light.
    rest: f32,
    /// The most lux that any place without light is thought to have, as soon as a probe with light sees a camera, and how much of
    /// that the views show already.
    most: Option<f32>,
    most_known: f32,
    /// Something covers the picture.
    covered: bool,
    /// Something covers the picture, or did until the last frame. Nobody has seen that one, so nobody sees a jump from it to this one, and
    /// what usually comes in bit by bit is there at once.
    at_once: bool,
    /// The volumes came together with the scene. Until a probe has light, shadows are as bright as without probes, so nothing is
    /// black in an editor, which has no cover, nor in a game whose cover comes off before.
    unseen: bool,
    /// Those whose first light comes in, and how much of it is there.
    coming: Vec<(u32, f32)>,
    /// What those see that have been drawn since the start. Nobody asks for it once all have their light.
    saw: std::collections::HashMap<u32, Saw>,
    /// Where the cameras are, and nowhere without one.
    eyes: [Vec3; VIEWS],
    /// Those of which the views see another estimate than the newest, in the order of their numbers.
    going_over: Vec<u32>,
    /// The probes that have been drawn with light, see [`Probe::number`].
    drawn: u32,
    /// The colour that light has which is only thought to be there.
    tint: Vec3,
    /// Probes whose doubts are others than the card knows, and the next one that is asked for its doubts.
    doubting: Vec<u32>,
    asked_for_doubts: u32,
    /// Around the probes that the card is told something new about in this frame, `Field::jumps`.
    jumps: Jumps,
    /// Frames since the light was another one, and since it began to change.
    rested: u32,
    changing: u32,
    /// Frames of this round, and those of the last one.
    round: [u32; 2],
    /// Counts up through those who take turns while light never rests.
    turn: usize,
    near: NearFirst,
    /// Pages that had come when the last round ended.
    came: u64,
    /// Rounds that were added because light still changed.
    added: u32,
    seen: Seen,
    /// Of the world that was looked at last.
    epoch: u64,
    /// Faces drawn ahead of this frame.
    faces: u32,
    /// There are too many views to draw any, or the settings allow none.
    rests: bool,
    /// Frames since the last mesh came to be drawn.
    calm: u32,
    /// All meshes of the scene have been there at once since the volumes came.
    was_whole: bool,
    /// By volume, as in `Field::grids`.
    books: Vec<Book>,
    /// Faces drawn since the last file, or since something changed.
    unsaved: u32,
    /// When the first of them was drawn.
    since: Option<Instant>,
    /// The light in the scene changed, and there may be a file for what it is now.
    look: bool,
    /// The list of the lamps that the light in the files was found with is still on its way.
    lamps_come: bool,
    saving: Option<Saving>,
    /// The light has been finished since the volumes came. From then on it only follows what changes.
    found: bool,
    /// The faces of this frame go by their time.
    paced: bool,
    pub in_view: InView,
    in_sight: InSight,
    /// When somebody first saw the scene without a cover, as far as its faces go by their time.
    shown: Option<Instant>,
}

/// Draws the next faces of the light probes, `Settings3D::light_probe_faces` of them, and more until every probe has light
/// for the first time. It submits them itself, so everything the world needs has to be in the queue before.
pub fn draw_probes(passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
    for (handle, mesh) in &world.meshes {
        let at = handle.0 as usize;
        if passes.gi.meshes.len() <= at {
            passes.gi.meshes.resize(at + 1, Shape::NONE);
        }
        passes.gi.meshes[at] = Shape::of(&**mesh);
    }
    if !is_wanted(world) {
        // Probes that come to such a scene later find eyes that are used to it.
        (passes.gi.field, passes.gi.work, passes.gi.begins) = (None, None, 0);
        (passes.gi.waits, passes.gi.seen_without) = (false, passes.gi.seen_without || is_seen(world));
        return;
    }
    let ready = [passes.gi.is_ready(gpu), passes.draws_faces(gpu)];
    let (true, Some(tools)) = (ready == [true; 2], passes.gi.tools.made()) else {
        // The scene is lit as one without probes until their pipelines are made, and then as one that gets its probes later.
        (passes.gi.waits, passes.gi.seen_without) = (true, passes.gi.seen_without || is_seen(world));
        if passes.gi.seen_without {
            // Eyes get used to the scene as it is meanwhile.
            passes.gi.begins = 0;
        }
        return;
    };
    passes.gi.waits = false;
    let mut work = passes.gi.work.take().unwrap_or_else(|| Work::new(gpu, tools));
    work.capture.let_go(scene);
    work.capture.marks = passes.gi.pace.begin(gpu).map(|queries| (queries, false));
    work.draw(passes, gpu, scene, world, frame);
    passes.gi.pace.end(work.faces);
    ease(&mut passes.gi, gpu, work.seen.factors);
    passes.gi.begins = passes.gi.begins.saturating_sub(1).min(if work.has_first_light() { COMES_IN as u32 } else { u32::MAX });
    passes.gi.work = Some(work);
}

/// Whether somebody sees the world as it is now. Most of a scene comes in one frame, and before that there is nothing in it.
fn is_seen(world: &RenderWorld3D) -> bool {
    !world.instances.is_empty() && world.views.iter().any(|view| !view.covered)
}

/// Writes the light of the probes for a program that ends, see [`Work::save_now`].
pub fn save_now(passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
    if let Some(mut work) = passes.gi.work.take() {
        work.save_now(passes, gpu, world);
        passes.gi.work = Some(work);
    }
}

impl Work {
    fn new(gpu: &Gpu, tools: &Tools) -> Self {
        Self {
            capture: Capture::new(gpu, &tools.gather),
            stages: tools.stages.clone(),
            gather: uniform_buffer(gpu, "gather", size_of::<GpuGather>() as u64),
            answers: storage_buffer(gpu, "answers of the probes", (ANSWERS * size_of::<GpuAnswer>()) as u64),
            asked: [("pages for a probe", 1), ("pages for probes", ANSWERS as u64)]
                .map(|(label, probes)| storage_buffer(gpu, label, probes * u64::from(FACES) * ASKED)),
            copies: vec![],
            probes: vec![],
            far: vec![],
            tiles: Tiles::new(),
            stood: Stood::default(),
            told: None,
            drew: false,
            spreads: false,
            made_for: vec![],
            groups: None,
            current: None,
            ahead: vec![],
            ahead_asked: vec![],
            on_top: AHEAD,
            by_turns: 0,
            last_frame: None,
            slow: 1,
            behind_a_cover: 1.0,
            next: 0,
            looking: true,
            starting: false,
            holds: false,
            saw: Default::default(),
            eyes: [Vec3::INFINITY; VIEWS],
            going_over: vec![],
            drawn: 0,
            tint: Vec3::ZERO,
            ended: false,
            open: vec![],
            is_listed: false,
            restless: vec![],
            passed: vec![],
            frame: 0,
            first_group: false,
            first_few: false,
            seen_rounds: 0,
            more_inside: true,
            elsewhere: false,
            rest: -1.0,
            most: None,
            most_known: 0.0,
            covered: false,
            at_once: false,
            unseen: false,
            coming: vec![],
            doubting: vec![],
            asked_for_doubts: 0,
            jumps: Jumps::default(),
            rested: 0,
            changing: 0,
            round: [0; 2],
            turn: 0,
            near: NearFirst::default(),
            came: 0,
            added: 0,
            seen: Seen::default(),
            epoch: 0,
            faces: 0,
            rests: false,
            calm: 0,
            was_whole: false,
            books: vec![],
            unsaved: 0,
            since: None,
            look: false,
            lamps_come: false,
            saving: None,
            found: false,
            paced: false,
            in_view: InView::default(),
            in_sight: InSight::Begins,
            shown: None,
        }
    }

    /// Whether the next round is for places.
    fn any_looks(&self) -> bool {
        self.probes.iter().any(|probe| probe.looks && !probe.waits && !probe.first)
    }

    /// Some probes begin again, and nobody knows yet which.
    fn reopen(&mut self) {
        (self.ended, self.is_listed) = (false, false);
    }

    /// Finds out which probes still have something to come. That goes over all of them, so it is only done when some may have
    /// begun again. In between a frame has to do with those on the list only, which in a large level are few.
    fn list_open(&mut self, passes: &Passes) {
        let Some(field) = passes.gi.field.as_ref().filter(|_| !self.is_listed) else { return };
        self.open.clear();
        for grid in &field.grids {
            let steps = (grid.first..grid.first + grid.len()).map(|step| [step, grid.beside(step)]);
            self.open.extend(steps.filter(|[_, index]| !has_ended(&self.probes[*index as usize])));
        }
        self.passed.clear();
        self.passed.extend((0..).zip(&self.probes).filter(|(_, probe)| probe.is_off_for_now()).map(|(index, _)| index));
        self.is_listed = true;
    }

    /// The probes that may still have something to come.
    fn open(&self) -> impl Iterator<Item = &Probe> {
        let (all, some) = if self.is_listed { (&[][..], &self.open[..]) } else { (&self.probes[..], &[][..]) };
        all.iter().chain(some.iter().map(|[_, index]| &self.probes[*index as usize]))
    }

    /// Probes that have to be drawn at least once more. It is one as long as light from a file hasn't been compared with what
    /// stands in the scene, because nobody knows yet.
    pub fn left(&self) -> usize {
        let has_any = |probe: &&Probe| probe.looks || probe.left > 0;
        let left = if self.ended { 0 } else { self.open().filter(has_any).count() };
        left.max(self.books.iter().any(|book| book.before.is_some()).into())
    }

    /// How many rounds a probe with light keeps for later. The ones around the camera begin with some of them, because light
    /// that has gone to and fro only once is half as bright as it gets in a room with bright walls. All others have two, because until
    /// then their places show an estimate, and wait with the rest until nobody is dark. When all that light what the views show have
    /// theirs they go on nearly to the end, ahead of those that nobody sees, and once more with the light of the walls beside them. Behind a cover it matters more that no wall is
    /// black when it comes off, so there the second ones come when all that the camera may see has had its first.
    fn begins(&self) -> u8 {
        let [first, later] = LONGEST_ROUNDS;
        match (self.first_group, self.covered) {
            _ if !self.starting => 0,
            // The last one is for all together, see [`NearFirst`].
            _ if matches!(self.in_sight, InSight::GoesOn | InSight::GoesOnWithIt) && self.seen_rounds < first => 1,
            _ if self.first_few || self.covered && self.more_inside => ROUNDS,
            (false, false) if self.seen_rounds < first => ROUNDS - FIRST_ROUNDS,
            (_, true) | (true, _) if self.seen_rounds < later => ROUNDS - 2,
            _ => ROUNDS,
        }
    }

    /// Whether the scene is there and the probes around the camera have light, one that sees it among them.
    pub fn has_first_light(&self) -> bool {
        self.calm >= CALM && (self.first_group && self.most.is_some() || !self.starting)
    }

    /// Whether something stands still that the probes will look at again in a moment.
    pub fn is_about_to_look(&self) -> bool {
        self.stood.comes_to_rest()
    }

    pub fn is_starting(&self) -> bool {
        self.starting
    }

    pub fn progress(&self) -> f32 {
        let part = |probe: &Probe| if probe.looks { 0.0 } else { 1.0 - f32::from(probe.left) / f32::from(ROUNDS + 1) };
        let ended = self.probes.len() - self.open().count();
        let rounds = (ended as f32 + self.open().map(part).sum::<f32>()) / self.probes.len().max(1) as f32;
        if self.left() == 0 { 1.0 } else { (rounds * 0.7 + 0.3 * (self.added as f32 / MORE_ROUNDS as f32).min(1.0)).min(0.99) }
    }

    /// Whether all light that was found is on its way to its file.
    pub fn is_kept(&self) -> bool {
        self.saving.is_none() && self.left() == 0 && !self.books.iter().any(|book| book.new)
    }

    /// Frames of the round that runs.
    #[cfg(test)]
    pub fn frames_of_round(&self) -> u32 {
        self.round[0]
    }

    #[cfg(test)]
    pub fn dark(&self) -> u32 {
        self.probes.iter().filter(|probe| probe.is_dark()).count() as u32
    }

    /// Whether each probe has light and gives it, by their numbers.
    #[cfg(test)]
    pub fn give_light(&self) -> Vec<bool> {
        self.probes.iter().map(|probe| probe.lit && probe.counts).collect()
    }

    /// Has each probe with light drawn so many times more, until nothing of it is missing any more.
    #[cfg(test)]
    pub fn go_further(&mut self, rounds: u8) {
        let lit = self.probes.iter_mut().filter(|probe| probe.lit && probe.counts && !probe.looks);
        lit.for_each(|probe| probe.left = probe.left.max(rounds));
        (self.ended, self.is_listed) = (false, false);
    }

    /// All probes, those that have to be drawn at least once more, the faces of this frame, and [`Self::steps`].
    pub fn counts(&self) -> [u32; 4] {
        let [left, steps] = if self.rests { [0; 2] } else { [self.left() as u32, self.steps()] };
        [self.probes.len() as u32, left, self.faces, steps]
    }

    /// How often probes are still drawn at most. It falls with each one that is drawn and only rises when something has changed,
    /// so work that comes to an end can be told from work that begins again and again.
    fn steps(&self) -> u32 {
        let each = |probe: &Probe| {
            let looks = (u32::from(probe.moves) + 1) * (u32::from(PATIENCE) + 1) - u32::from(probe.waited);
            let places = if probe.looks { looks } else { 0 };
            (places + u32::from(probe.left)).saturating_sub(probe.asked.into())
        };
        let known: u32 = self.open().map(each).sum();
        let more = LAST_ROUNDS.saturating_sub(self.added) * self.probes.len() as u32;
        if self.left() > 0 { known + more } else { 0 }
    }

    fn draw(&mut self, passes: &mut Passes, gpu: &Gpu, scene: &mut SceneResources, world: &RenderWorld3D, frame: u32) {
        let held = self.seen.held.and(if passes.gi.whole { Held::default() } else { Held::by(&world.environment) });
        self.seen.factors = if passes.gi.whole { Factors::ONE } else { Factors::of(&world.environment, &world.shares) };
        // With a new part all of the light gets an image with another layer, and what was found goes there.
        let fits = passes.gi.field.is_some() && self.made_for == world.light_probes && self.seen.held == held;
        self.seen.held = held;
        if !fits {
            self.start(passes, gpu, world);
        }
        self.jumps.clear();
        self.receive(gpu, passes);
        // A browser has no such clock. A program that rested draws its first frame as fast as any other.
        if !cfg!(target_arch = "wasm32") {
            let since = self.last_frame.replace(Instant::now()).map_or(0.0, |last| last.elapsed().as_secs_f32());
            self.slow = if since < RESTED { (since * 60.0).round().clamp(1.0, SLOW) as u32 } else { 1 };
            self.behind_a_cover = (self.behind_a_cover * (ANSWERS_IN / since.max(0.001)).clamp(0.5, 1.5)).clamp(LEAST_BEHIND_A_COVER, 1.0);
        }
        self.round[0] = self.round[0].saturating_add(1);
        let looking = self.looking;
        let covered = world.views.iter().any(|view| view.covered);
        self.at_once = covered || self.covered;
        self.covered = covered;
        self.eyes = std::array::from_fn(|at| world.views.get(at).map_or(Vec3::INFINITY, |view| view.camera.position));
        self.list_open(passes);
        let faces = world.views.iter().map(|view| view.settings.light_probe_faces).max().unwrap_or(0);
        let is_through = |probe: &Probe| {
            let has_nothing = probe.first || probe.looks != looking;
            has_nothing || if probe.asked { probe.answer.is_some() } else { !probe.is_next(looking, self.begins()) }
        };
        if self.ended {
            // A round without probes, over in the frame in which it begins.
            (self.came, self.round) = (passes.stream.came(), [0, self.round[0]]);
        } else if self.current.is_none() && self.open().all(is_through) && self.open().any(|probe| !probe.first) {
            self.end_round(gpu, passes, world);
            self.take_turns(passes, world, faces);
            self.reopen();
            self.list_open(passes);
            self.ended = self.open.is_empty();
        }
        self.look_for_changes(passes, gpu, world);
        self.let_pass(passes, frame);
        self.take_ahead(gpu, passes);
        self.on_top = (self.on_top + u32::from(frame.is_multiple_of(AHEAD_AGAIN))).min(AHEAD);
        let is_coming = self.take_files(passes, gpu, world);
        self.fade(passes);
        self.come_in(passes, gpu);
        self.doubt(passes, gpu);

        // Behind a cover there are fewer where the frames take long, or the window wouldn't answer. A slow program that is seen doesn't get
        // more of them than any other. When the GPU has other work too they are what makes it slow, and it would only have fewer frames.
        let faces = self.faces_now(&passes.gi.pace, faces);
        (self.faces, self.rests) = (0, faces == 0 || !crate::capture::has_room(world, 0));
        // A mesh that isn't there yet would let the sky in.
        if passes.stream.is_waiting() || self.rests || self.calm < CALM {
            return;
        }
        // Whatever is drawn now would be thrown away. What is lit already stays as it is.
        if is_coming {
            return;
        }
        self.compare(passes, world);
        self.next_group(gpu, passes, world, faces);
        // Things look as they will stay once their textures are there, so what stands here is written down again when all rests.
        if self.told.is_none() || self.drew && self.left() == 0 {
            (self.told, self.drew) = (Some(self.stood.all(world, &passes.gi.meshes)), false);
        }
        self.save(passes, gpu, world);
        // The answers that are on their way belong into the next file, which waits for them. Whatever is drawn now would too.
        if self.is_due(passes) {
            return;
        }
        let Some(copy) = self.free_copy(gpu) else { return };
        self.list_open(passes);
        // The rounds may have changed since its first face, and then the others would be drawn in another way.
        self.current = self.current.filter(|(index, _)| {
            let probe = &self.probes[*index as usize];
            probe.first || probe.looks == self.looking
        });
        self.copies[copy].spans = self.current.is_some();
        let (mut usual, mut on_top) = (faces, self.faces_on_top(faces));
        while usual + on_top > 0 && self.faces < (ANSWERS as u32) * FACES {
            let grids = passes.gi.field.as_ref().map_or(&[][..], |field| &field.grids);
            let next = self.current.take().or_else(|| Some((self.choose_first(grids, usual > 0, on_top > 0)?, 0)));
            let Some((index, face)) = next else { break };
            if self.probes[index as usize].first && on_top > 0 {
                on_top -= 1;
                self.on_top -= u32::from(face == 0);
            } else if usual > 0 {
                usual -= 1;
            } else {
                self.current = Some((index, face));
                break;
            }
            self.face(passes, gpu, scene, world, frame, (index, face), copy);
            self.current = (face + 1 < FACES).then_some((index, face + 1));
            self.faces += 1;
            self.drew = true;
            self.books[self.probes[index as usize].grid as usize].new = true;
            self.unsaved += 1;
        }
        // A browser has no such clock, and writes nothing.
        if self.since.is_none() && self.unsaved > 0 && saves(passes) {
            self.since = Some(Instant::now());
        }
        // The faces of a probe that goes on in the next frame.
        self.capture.submit(gpu);
        // `doubt` has told of those that changed before.
        if let Some(field) = &mut passes.gi.field {
            field.jumps.clone_from(&self.jumps);
        }
        #[cfg(test)]
        {
            let goes_on = |probe: &&Probe| !has_ended(probe);
            let all = self.probes.iter().filter(goes_on).count();
            assert_eq!(self.open().filter(goes_on).count(), all, "some probes have something to come and aren't on the list");
        }
        let at_once = self.starting || !passes.gi.eases;
        if let Some(field) = passes.gi.field.as_mut().filter(|_| self.faces > 0) {
            field.behind.new_light(at_once);
            if !at_once && never_rests(self.rested, self.changing) {
                field.behind.takes(self.round[1]);
            }
        }
        self.send(gpu, copy);
    }

    /// Other volumes than before. One that is the same keeps its light, and of the others some have a file.
    fn start(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let (grids, left_out) = Grid::all(&world.light_probes);
        if left_out > 0 {
            log_warning!(
                "{left_out} light probe volumes are disabled. The limit is {MOST_VOLUMES} volumes with {MOST_PROBES} probes in total. Increase `spacing` or remove volumes."
            );
        }
        self.made_for.clone_from(&world.light_probes);
        self.reopen();
        let fresh = Probe {
            grid: 0,
            waits: true,
            inside: false,
            looks: true,
            waited: 0,
            left: ROUNDS,
            moves: MOVES,
            counts: false,
            asked: false,
            outdated: false,
            answer: None,
            lit: false,
            holds: false,
            gone: false,
            once: false,
            at: BESIDE,
            light: Parts::default(),
            change: Parts::default(),
            misses: 0.0,
            white: 0.0,
            number: 0,
            color: Vec3::ZERO,
            guess: UNTOLD,
            shows: UNTOLD,
            told: false,
            in_room: false,
            hears: Heard::NOTHING,
            doubts: false,
            skips: false,
            first: false,
            jumped: false,
            passed: false,
            since: None,
            again: 0,
        };
        // Nobody goes on with what was coming in, because all of them get other numbers.
        for (index, _) in std::mem::take(&mut self.coming) {
            self.show(passes, gpu, index, 1.0);
        }
        self.going_over.clear();
        self.saw.clear();
        let old_field = passes.gi.field.take();
        let old_probes = std::mem::take(&mut self.probes);
        let old_far = std::mem::take(&mut self.far);
        self.doubting.clear();
        let mut old_books: Vec<_> = std::mem::take(&mut self.books).into_iter().map(Some).collect();
        passes.gi.generations += 1;
        let mut field = Field::new(gpu, passes.gi.generations, grids, self.seen.held);
        let old_grids = old_field.as_ref().map_or(&[][..], |old| &old.grids);
        // First probe there and here, and how many.
        let mut carried: Vec<[u32; 3]> = vec![];
        for (number, grid) in (0u16..).zip(&mut field.grids) {
            let same =
                old_grids.iter().zip(&mut old_books).find(|(old, book)| book.is_some() && is_same(&old.volume, &grid.volume));
            let count = grid.len() as usize;
            if let Some((old, book)) = same {
                let there = old.first as usize..old.first as usize + count;
                self.probes.extend(old_probes[there.clone()].iter().map(|probe| Probe { grid: number, ..*probe }));
                self.far.extend_from_slice(&old_far[there]);
                self.books.extend(book.take());
                grid.share = old.share;
                carried.push([old.first, grid.first, grid.len()]);
            } else {
                self.probes.extend(std::iter::repeat_n(Probe { grid: number, ..fresh }, count));
                self.far.extend(std::iter::repeat_n(UNKNOWN, count));
                self.books.push(Book::default());
            }
        }
        // The answers that are on their way are about probes with other numbers now.
        let number = |old: u32| {
            carried
                .iter()
                .find(|[there, _, count]| (*there..there + count).contains(&old))
                .map(|[there, here, _]| old - there + here)
        };
        for index in self.copies.iter_mut().flat_map(|copy| &mut copy.probes) {
            *index = number(*index).unwrap_or(NOBODY);
        }
        self.current = self.current.and_then(|(index, face)| Some((number(index)?, face)));
        for ahead in [&mut self.ahead, &mut self.ahead_asked] {
            ahead.retain_mut(|(_, index)| number(*index).map(|here| *index = here).is_some());
        }
        self.next = 0;
        if let Some(old) = &old_field {
            keep::carry(gpu, old, &field, &carried);
        }
        if carried.is_empty() {
            (self.unsaved, self.first_group, self.lamps_come, self.was_whole) = (0, false, false, false);
            self.first_few = false;
            (self.elsewhere, self.seen_rounds, self.more_inside) = (false, 0, true);
            self.tint = Vec3::ZERO;
            self.seen.environment = self.fixed(passes, world);
            self.seen.lights.clone_from(&world.lights);
            // A flame is never twice as bright as it was, and the light was found when it had some other brightness.
            if let Some((store, _)) = &passes.gi.store {
                self.lamps_come = lamps_as_found(&**store, &field.grids, &self.seen.environment, &mut self.seen.lights);
            }
        }
        let is_carried = |grid: &Grid| carried.iter().any(|[_, here, _]| *here == grid.first);
        // Where light comes from or goes to other probes than before.
        let gone = old_grids.iter().zip(&old_books).filter(|(_, book)| book.is_some()).map(|(grid, _)| grid.volume);
        let others: Vec<_> = gone.chain(field.grids.iter().filter(|grid| !is_carried(grid)).map(|grid| grid.volume)).collect();
        let kept: Vec<_> = field.grids.iter().map(is_carried).collect();
        // Nobody has seen what isn't there yet, and the light that was there stays as it is.
        field.behind.new_light(true);
        passes.gi.field = Some(field);
        (self.rest, self.most, self.most_known) = (-1.0, None, 0.0);
        let mut added = kept.contains(&true).then_some(self.added);
        for number in (0..kept.len()).filter(|&number| !kept[number]) {
            self.books[number].name = self.name(passes, world, number);
            // One that is on its way says it when it comes. Without the lamps nobody knows yet which one it is.
            let kept = if self.lamps_come {
                self.books[number].comes = Some(false);
                None
            } else {
                self.load(passes, gpu, number, false)
            };
            let kept = if self.books[number].comes.is_some() { u32::MAX } else { kept.unwrap_or(0) };
            added = Some(added.map_or(kept, |added| added.min(kept)));
        }
        self.added = added.unwrap_or(0);
        self.looking = self.any_looks();
        self.starting = self.probes.iter().any(Probe::is_new);
        // Where a volume is new in a scene, or all of them in one that was drawn without any, the light of before stays until all
        // of its probes have light. In a scene that nobody has seen yet the first probes are enough.
        self.unseen = !std::mem::take(&mut passes.gi.seen_without) && carried.is_empty();
        if !carried.is_empty() && !others.is_empty() {
            let inside = others.iter().flat_map(balls_in).collect();
            self.mark(passes, &Changes { sun: false, lamps: Some(inside), things: Some(vec![]), jumped: vec![] }, |number| kept[number]);
        }
    }

    /// The surroundings that the faces are lit by.
    fn fixed(&self, passes: &Passes, world: &RenderWorld3D) -> GpuEnvironment {
        if passes.gi.whole { light_of(&world.environment) } else { self.seen.held.fixed(&world.environment) }
    }

    /// What the file of a volume is found by in the light of now.
    fn name(&self, passes: &Passes, world: &RenderWorld3D, number: usize) -> Vec<u8> {
        let volume = passes.gi.field.as_ref().map(|field| field.grids[number].volume);
        volume.map_or(vec![], |volume| keep::name(&volume, &self.fixed(passes, world), &self.seen.lights))
    }

    /// All probes look for their places again. Until they have found them the light stays as it is. A volume that is still to be
    /// compared with what stands here is left out.
    fn look_again(&mut self) {
        self.reopen();
        for probe in self.probes.iter_mut().filter(|probe| self.books[probe.grid as usize].before.is_none()) {
            probe.look();
            probe.once = probe.lit;
        }
        self.books.iter_mut().filter(|book| book.before.is_none()).for_each(|book| book.stood = false);
        let (probes, books) = (&self.probes, &self.books);
        let looks = |index: u32| index != NOBODY && books[probes[index as usize].grid as usize].before.is_none();
        // Answers about where they stood before mean nothing.
        for index in self.copies.iter_mut().flat_map(|copy| &mut copy.probes) {
            if looks(*index) {
                *index = NOBODY;
            }
        }
        self.current = self.current.filter(|(index, _)| !looks(*index));
        (self.next, self.added, self.unsaved) = (0, 0, 0);
        self.looking = self.any_looks();
    }

    /// Takes the light of a volume from its file, if there is one for what shines now. Unfinished light only helps where there
    /// is none at all, so whoever has some asks for one that is `finished`. Gives the rounds that were added to it.
    fn load(&mut self, passes: &mut Passes, gpu: &Gpu, number: usize, finished: bool) -> Option<u32> {
        let (Some((store, _)), Some(field)) = (&passes.gi.store, &mut passes.gi.field) else { return None };
        let [first, count] = [field.grids[number].first, field.grids[number].len()];
        let book = &mut self.books[number];
        book.comes = None;
        let kept = match store.load(&book.name) {
            KeptLight::There(file) => keep::load(gpu, field, [first, count], &file, finished)?,
            KeptLight::OnItsWay => {
                book.comes = Some(finished);
                return None;
            }
            KeptLight::Missing => return None,
        };
        (self.ended, self.is_listed) = (false, false);
        let own = first as usize..(first + count) as usize;
        for (index, progress) in own.clone().zip(&kept.probes) {
            self.probes[index] = Probe::at_progress(number as u16, progress);
            self.far[index] = progress.around.far;
            // The file has the places without it, and without it what they don't see would be black until they are drawn again.
            if self.probes[index].doubts {
                self.doubting.push(index as u32);
            }
        }
        // Answers of before would move probes that are somewhere else now.
        let own_ones = first..first + count;
        for index in self.copies.iter_mut().flat_map(|copy| &mut copy.probes) {
            if own_ones.contains(index) {
                *index = NOBODY;
            }
        }
        self.current = self.current.filter(|(index, _)| !own_ones.contains(index));
        // Nobody has seen anything of a volume that isn't there yet.
        field.behind.new_light(!passes.gi.eases || field.grids.iter().all(|grid| grid.share <= 0.0));
        field.grids[number].share = if self.probes[own.clone()].iter().all(Probe::has_light) { 1.0 } else { 0.0 };
        (book.new, book.before) = (!kept.finished, Some(kept.things));
        self.elsewhere |= !kept.finished;
        book.stood = self.probes[own].iter().all(|probe| !probe.looks);
        // The file has the light of all of them, also of those that hold it back.
        self.coming.retain(|(index, _)| !own_ones.contains(index));
        self.going_over.retain(|index| !own_ones.contains(index));
        for index in own_ones.filter(|index| self.probes[*index as usize].holds) {
            self.holds = true;
            self.coming.push((index, 1.0 / COMES_IN));
            self.show(passes, gpu, index, 1.0 / COMES_IN);
        }
        Some(kept.added)
    }

    /// Asks again for the files that are on their way, and takes those that have come. Says whether there are others left.
    fn take_files(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) -> bool {
        if self.lamps_come
            && let (Some((store, _)), Some(field)) = (&passes.gi.store, &passes.gi.field)
        {
            self.lamps_come = lamps_as_found(&**store, &field.grids, &self.seen.environment, &mut self.seen.lights);
            if self.lamps_come {
                return true;
            }
            for number in (0..self.books.len()).filter(|&number| self.books[number].comes.is_some()).collect::<Vec<_>>() {
                self.books[number].name = self.name(passes, world, number);
            }
        }
        let mut is_coming = false;
        for number in 0..self.books.len() {
            let Some(finished) = self.books[number].comes else { continue };
            let kept = self.load(passes, gpu, number, finished);
            if self.books[number].comes.is_some() {
                is_coming = true;
            } else {
                self.added = self.added.min(kept.unwrap_or(0));
                self.looking = self.any_looks();
            }
        }
        is_coming
    }

    /// A model came to the scene. The volumes whose probes stand in their places keep them, and only those that see something new
    /// are drawn again once it is all there. The others begin from the beginning.
    fn new_model(&mut self, passes: &Passes) {
        let Some(field) = &passes.gi.field else { return };
        for (grid, book) in field.grids.iter().zip(&mut self.books).filter(|(_, book)| book.before.is_none() && book.stood) {
            book.before = self.told.as_ref().map(|told| stood::seen_from(&grid.volume, told));
        }
        if self.books.iter().any(|book| book.before.is_none()) {
            self.look_again();
        }
    }

    /// Has the probes drawn again that see something that wasn't there when their light went into its file, or before a model
    /// came.
    fn compare(&mut self, passes: &Passes, world: &RenderWorld3D) {
        let Some(field) = passes.gi.field.as_ref().filter(|_| self.books.iter().any(|book| book.before.is_some())) else {
            return;
        };
        let mut now = self.stood.all(world, &passes.gi.meshes);
        self.books.iter().filter_map(|book| book.before.as_ref()).for_each(|before| self.stood.leave_alone(before, &mut now));
        for number in 0..self.books.len() {
            let Some(before) = self.books[number].before.take() else { continue };
            let grid = &field.grids[number];
            let balls = stood::differences(&before, &stood::seen_from(&grid.volume, &now));
            let changes = Changes { sun: false, lamps: Some(vec![]), things: Some(balls), jumped: vec![] };
            if self.mark_in(grid, &changes) {
                (self.added, self.spreads) = (0, true);
            }
        }
    }

    /// Whether unfinished light has to be written now.
    fn is_due(&self, passes: &Passes) -> bool {
        let is_old = self.since.is_some_and(|since| since.elapsed() >= passes.gi.while_running);
        self.unsaved > 0 && (self.unsaved >= passes.gi.piece || is_old) && self.saving.is_none() && saves(passes)
    }

    /// Whether some light isn't in a file yet.
    pub fn has_unsaved(&self) -> bool {
        self.unsaved > 0 || self.saving.is_some()
    }

    /// Writes all light there is, however little is new, for a program that ends. It waits for the graphics card.
    pub fn save_now(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        if !self.has_unsaved() || !saves(passes) {
            return;
        }
        let how = wgpu::PollType::Wait { submission_index: None, timeout: Some(LAST_WAIT) };
        let wait = || _ = horizon_graphics::poll(&gpu.device, how.clone());
        wait();
        self.receive(gpu, passes);
        // What is on its way first, and then what is newer.
        if self.saving.is_some() {
            self.save(passes, gpu, world);
        }
        if self.unsaved > 0 {
            // With no time to wait, whatever is new is due.
            let usual = std::mem::replace(&mut passes.gi.while_running, Duration::ZERO);
            self.save(passes, gpu, world);
            passes.gi.while_running = usual;
            wait();
            self.save(passes, gpu, world);
        }
    }

    /// Keeps the light when all of it is finished and new, and from time to time before.
    fn save(&mut self, passes: &Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let (Some((store, jobs)), Some(field)) = (&passes.gi.store, &passes.gi.field) else { return };
        if !store.saves() {
            return;
        }
        if let Some(saving) = &mut self.saving {
            if saving.finish(store, jobs) {
                self.saving = None;
            }
            return;
        }
        // The light of a file took the place of what was drawn before it came. If that still counted, it would be due for ever,
        // and no probe would be drawn any more.
        if self.books.iter().all(|book| !book.new) {
            (self.unsaved, self.since) = (0, None);
            return;
        }
        // Light may still go from one volume to another, so none is finished before all are.
        let finished = self.open().all(|probe| !probe.looks && probe.left == 0 && !probe.asked);
        let due = self.is_due(passes) && self.copies.iter().all(|copy| copy.state.load(Ordering::Acquire) == FREE);
        if !(finished || due) {
            return;
        }
        (self.unsaved, self.since) = (0, None);
        let things = self.stood.all(world, &passes.gi.meshes);
        let mut parts = vec![];
        for (number, grid) in field.grids.iter().enumerate().filter(|(number, _)| self.books[*number].new) {
            let own = grid.first as usize..(grid.first + grid.len()) as usize;
            parts.push(Part {
                name: self.name(passes, world, number),
                lamps: (
                    keep::lamps_name(&grid.volume, &self.fixed(passes, world)),
                    self.seen.lights.iter().filter(|light| keep::reaches(light, &grid.volume)).copied().collect(),
                ),
                first: grid.first,
                finished,
                added: self.added,
                probes: self.probes[own.clone()].iter().zip(&self.far[own]).map(|(probe, far)| probe.progress(*far)).collect(),
                things: stood::seen_from(&grid.volume, &things),
            });
        }
        self.books.iter_mut().for_each(|book| book.new &= !finished);
        self.saving = Some(Saving::start(gpu, field, parts));
    }

    /// The next probe that has to be drawn. It stands beside the last one, because the pages of the sun's shadow are then
    /// mostly there already.
    fn choose(&mut self, grids: &[Grid]) -> Option<u32> {
        let (enough, first) = (self.begins(), self.open.partition_point(|[step, _]| *step < self.next));
        for at in (first..self.open.len()).chain(0..first) {
            let [step, index] = self.open[at];
            let probe = &self.probes[index as usize];
            if !probe.is_next(self.looking, enough) || probe.asked {
                continue;
            }
            if self.waits_for_something(grids, index) {
                // The round goes on without it, and the next one asks again.
                self.probes[index as usize].skips = true;
                continue;
            }
            self.next = (step + 1) % self.probes.len() as u32;
            return Some(index);
        }
        None
    }

    /// Whether something that never stands still is where a probe is, and whether it goes somewhere.
    fn who_stands_at(&self, grids: &[Grid], index: u32) -> Option<bool> {
        if self.restless.is_empty() {
            return None;
        }
        let probe = &self.probes[index as usize];
        let grid = &grids[probe.grid as usize];
        // One that is off begins at its place in the grid and may come to where it was switched off.
        let begins = if probe.is_off_for_now() { BESIDE } else { probe.at };
        let places = [begins, probe.at].map(|at| grid.home(index) + at);
        let air = grid.step.min_element() * AIR;
        let is_near = |ball: &Ball| places.iter().any(|place| place.distance(ball.center) < ball.radius + air);
        self.restless.iter().filter(|(ball, _)| is_near(ball)).map(|(_, goes)| *goes).reduce(|a, b| a || b)
    }

    /// Whether a probe that would be drawn next lets something pass before. Drawn from inside of it, its light would be lost and it
    /// would be switched off, and the places around it would have the light of others that stand behind the walls. What turns in one place
    /// or doesn't go away is not waited for.
    fn waits_for_something(&mut self, grids: &[Grid], index: u32) -> bool {
        let (here, frame) = (self.who_stands_at(grids, index), self.frame);
        let probe = &mut self.probes[index as usize];
        probe.passed = here.is_some();
        if here.is_none() {
            probe.since = None;
        }
        here == Some(true) && probe.lit && probe.counts && !probe.looks && {
            let since = *probe.since.get_or_insert(frame);
            frame.wrapping_sub(since) < PASSES_IN
        }
    }

    /// Nobody tells the probes of what never stands still, or they would never be done. So those that were switched off because it was
    /// where they are look for their places again here, as soon as it is somewhere else.
    fn let_pass(&mut self, passes: &Passes, frame: u32) {
        let Some(field) = &passes.gi.field else { return };
        (self.frame, self.restless) = (frame, self.stood.restless());
        // Its faces may take several frames.
        if let Some((index, _)) = self.current {
            self.probes[index as usize].passed |= self.who_stands_at(&field.grids, index).is_some();
        }
        // While a scene loads nobody knows what stands where.
        if self.calm < CALM {
            return;
        }
        let ahead = self.ahead.len();
        let mut any = false;
        for index in self.passed.drain(..self.passed.len().min(PASSED)).collect::<Vec<_>>() {
            let probe = &self.probes[index as usize];
            if !probe.is_off_for_now() {
                continue;
            }
            // What its volume had around it is still to be compared with what is there now, or the thing is still in its place.
            let is_free = self.books[probe.grid as usize].before.is_none() && self.who_stands_at(&field.grids, index).is_none();
            let probe = &mut self.probes[index as usize];
            let since = *probe.since.get_or_insert(frame);
            if !is_free {
                probe.since = None;
            }
            if !is_free || frame.wrapping_sub(since) < FREE_FOR.0 << u32::from(probe.again).min(FREE_FOR.1) {
                self.passed.push(index);
                continue;
            }
            (probe.at, probe.looks, probe.waited, probe.moves, probe.left) = (BESIDE, true, 0, MOVES, ROUNDS);
            (probe.passed, probe.since, probe.again, any) = (false, None, probe.again.saturating_add(1), true);
            if !self.starting && PROBE_FIRST.on() && !probe.first {
                probe.first = true;
                self.ahead.push((0.0, index));
            }
        }
        if self.ahead.len() > ahead {
            self.sort_ahead();
        }
        if any {
            (self.added, self.unsaved, self.spreads) = (0, 0, true);
            self.reopen();
        }
    }

    /// How many faces this frame may draw. While the light of a scene is found for the first time they go by the time that they take, if
    /// somebody has said how much there is. Later there are as many as the settings say, or light that changes would be late.
    fn faces_now(&mut self, pace: &Pace, usual: u32) -> u32 {
        let begins = self.starting || self.holds;
        self.found = !begins && (self.found || self.left() == 0);
        let fits = pace.fits(usual, self.shown.is_none_or(|shown| shown.elapsed() < EARLY)).filter(|_| !self.covered && !self.found);
        self.paced = fits.is_some();
        if self.paced {
            self.shown.get_or_insert_with(Instant::now);
        }
        match (begins, self.covered) {
            (true, true) => (usual as f32 * 4.0 * self.behind_a_cover) as u32,
            (true, false) => fits.unwrap_or(usual * 4),
            (false, _) => fits.map_or(usual, |fits| fits.min(usual * 4)),
        }
    }

    /// How many faces may be drawn on top of the usual ones, for those beside something that changed. What is uncovered should be right
    /// after half a second, so a program with few frames a second draws more of them in each. There are never more than [`AHEAD`] in a
    /// row, so frames that are slow because of them don't stay so.
    fn faces_on_top(&self, usual: u32) -> u32 {
        // More than fit would be one slow frame after the other. They have their turn among the usual ones.
        if self.paced || self.ahead.is_empty() && !self.current.is_some_and(|(index, _)| self.probes[index as usize].first) {
            return 0;
        }
        (usual * PROBE_FIRST.get().max(1.0) as u32 * self.slow - usual).min(self.on_top * FACES)
    }

    /// The next probe that is drawn: the nearest to what changed as long as some are allowed `on_top`, and then by turns with the round.
    fn choose_first(&mut self, grids: &[Grid], usual: bool, on_top: bool) -> Option<u32> {
        while self.ahead.last().is_some_and(|(_, index)| !self.probes[*index as usize].first || self.probes[*index as usize].asked) {
            self.ahead.pop();
        }
        if !on_top && usual {
            self.by_turns += u32::from(!self.ahead.is_empty());
            if (self.ahead.is_empty() || self.by_turns.is_multiple_of(ROUND_TOO))
                && let Some(index) = self.choose(grids)
            {
                return Some(index);
            }
        }
        let mut next = None;
        for at in (0..self.ahead.len()).rev() {
            let probe = &self.probes[self.ahead[at].1 as usize];
            if probe.first && !probe.asked && !self.waits_for_something(grids, self.ahead[at].1) {
                next = Some(self.ahead.remove(at));
                break;
            }
        }
        // Only its last face says that it was asked, and `take_ahead` wants to know then how near it is.
        self.ahead_asked.extend(next);
        next.map(|(_, index)| index).or_else(|| if usual { self.choose(grids) } else { None })
    }

    #[allow(clippy::too_many_arguments)]
    fn face(
        &mut self,
        passes: &mut Passes,
        gpu: &Gpu,
        scene: &mut SceneResources,
        world: &RenderWorld3D,
        frame: u32,
        (index, face): (u32, u32),
        copy: usize,
    ) {
        let whole = passes.gi.whole;
        let Some(field) = &passes.gi.field else { return };
        let held = field.held;
        let probe = &mut self.probes[index as usize];
        let grid = &field.grids[probe.grid as usize];
        let lit = !probe.looks;
        let place = grid.home(index) + probe.at;
        let last = face + 1 == FACES;
        let copy = &mut self.copies[copy];
        let slot = copy.probes.len() as u32;
        if last {
            let gather = GpuGather {
                to_world: rows(&grid.to_world()),
                moved: probe.at.into(),
                first: grid.first,
                counts: grid.counts,
                index,
                cell: grid.cell(index),
                slot,
                held: held.bits(),
                counts_now: self.seen.factors.bytes(),
                pad: [0; 2],
                eyes: self.eyes.map(|eye| if eye.is_finite() { (eye - place).extend(1.0).to_array() } else { [0.0; 4] }),
            };
            gpu.queue.write_buffer(&self.gather, 0, bytemuck::bytes_of(&gather));
            probe.asked = true;
            copy.probes.push(index);
        }
        if self.groups.as_ref().is_none_or(|(made_for, _)| *made_for != field.generation) {
            let own = [
                (2, wgpu::BindingResource::TextureView(&field.light.view)),
                (3, field.sight.as_entire_binding()),
                (4, self.answers.as_entire_binding()),
            ];
            let groups = [0, 1, 2].map(|at| {
                let entries = [(0, self.gather.as_entire_binding()), (1, self.capture.faces.as_entire_binding()), own[at].clone()];
                bind(gpu, "gather", &self.stages[at].layouts[0], &entries)
            });
            self.groups = Some((field.generation, groups));
        }
        let (at, estimate, places) = (probe.at, probe.estimate(), field.places.clone());
        let (stages, groups, [asked, all_asked]) = (&self.stages, &self.groups, &self.asked);
        let mut studio = Studio { gpu, scene, passes, world, lamps: &self.seen.lights, frame };
        let how = Lit::InParts { held, environment: &self.seen.environment, whole };
        self.capture.draw(&mut studio, place, face, if lit { how } else { Lit::Not }, |encoder, scene, _| {
            let to = u64::from(face) * ASKED;
            encoder.copy_buffer_to_buffer(&scene.counters, u64::from(C_REQUESTS) * 4, asked, to, 4);
            encoder.copy_buffer_to_buffer(&scene.requests, 0, asked, to + 8, PAGES * 8);
            let (true, Some((_, groups))) = (last, groups) else { return };
            encoder.copy_buffer_to_buffer(asked, 0, all_asked, u64::from(slot) * asked.size(), asked.size());
            let mut pass =
                encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("light probe"), timestamp_writes: None });
            // The bits take an invocation for each word of 8 cells. Without light only the place is asked for.
            for (at, workgroups) in [1, 16, 1].into_iter().enumerate().skip(if lit { 0 } else { 2 }) {
                pass.set_pipeline(&stages[at].pipeline);
                pass.set_bind_group(0, &groups[at], &[]);
                pass.dispatch_workgroups(workgroups, 1, 1);
            }
        });
        if last {
            self.capture.submit(gpu);
        }
        // It goes with the next submission, which is the first that sees the new light.
        if lit && last {
            let probe = &mut self.probes[index as usize];
            self.drawn = self.drawn.wrapping_add(1);
            probe.number = self.drawn;
            // One whose light still comes in goes on from where it is.
            let comes = self.coming.iter().find(|(coming, _)| *coming == index).map(|(_, share)| *share);
            // After the start nobody sees an estimate any more. One that stood in a thing until now gets its first light then, and its place
            // was lit by those beside it. Coming in bit by bit it would begin with an estimate that nobody ever made, a dark patch.
            let late = !probe.lit && passes.gi.field.as_ref().is_some_and(|field| !field.guesses);
            let is = comes.unwrap_or(if probe.lit || late { probe.whole() } else { 1.0 / COMES_IN });
            gpu.queue.write_buffer(
                &places,
                u64::from(index) * 16,
                bytemuck::bytes_of(&at.extend(estimate.floor() * f32::from(is < 1.0) + is)),
            );
            if is < 1.0 && comes.is_none() {
                self.coming.push((index, is));
            }
            // The pixels around it that take turns would show it one after the other. That goes for one beside something that jumped too: it
            // sees places now that nobody was known to see, and they go over from the light in doubt to its own in this frame. If there was
            // another change while its faces were drawn, the right light only comes the next time.
            let jumps = std::mem::take(&mut probe.gone) || probe.jumped || late;
            probe.jumped &= probe.outdated;
            #[cfg(test)]
            let jumps = jumps && !NO_BOX_BESIDE.load(Ordering::Relaxed);
            if jumps && let Some(field) = &passes.gi.field {
                self.jumps.add(&field.grids[probe.grid as usize], index);
            }
        }
    }

    /// The place of a copy that nobody waits for. With all of them under way there are no probes in this frame.
    fn free_copy(&mut self, gpu: &Gpu) -> Option<usize> {
        let free = self.copies.iter().position(|copy| copy.state.load(Ordering::Acquire) == FREE);
        free.or_else(|| {
            (self.copies.len() < 4).then(|| {
                self.copies.push(Copy {
                    buffer: gpu.device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("answers on their way back"),
                        size: self.answers.size() + self.asked[1].size(),
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(FREE)),
                    probes: Vec::with_capacity(ANSWERS),
                    spans: false,
                });
                self.copies.len() - 1
            })
        })
    }

    fn send(&mut self, gpu: &Gpu, copy: usize) {
        let copy = &self.copies[copy];
        if copy.probes.is_empty() {
            return;
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.answers, 0, &copy.buffer, 0, self.answers.size());
        encoder.copy_buffer_to_buffer(&self.asked[1], 0, &copy.buffer, self.answers.size(), self.asked[1].size());
        gpu.queue.submit([encoder.finish()]);
        copy.state.store(MAPPING, Ordering::Release);
        let state = copy.state.clone();
        copy.buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
        });
    }

    /// Takes in what is known of the probes that were drawn, and asks for the pages that they missed.
    fn receive(&mut self, gpu: &Gpu, passes: &mut Passes) {
        let _ = horizon_graphics::poll(&gpu.device, wgpu::PollType::Poll);
        for copy in &mut self.copies {
            let state = copy.state.load(Ordering::Acquire);
            if state == FREE || state == MAPPING {
                continue;
            }
            if state == READY {
                if let Ok(bytes) = copy.buffer.get_mapped_range(..) {
                    let (answers, asked) = bytes.split_at(self.answers.size() as usize);
                    let answers: &[GpuAnswer] = bytemuck::cast_slice(answers);
                    let asked: &[[u32; 2]] = bytemuck::cast_slice(asked);
                    let of_probe = asked.chunks_exact(asked.len() / ANSWERS);
                    let mut any = false;
                    for ((index, GpuAnswer { around, sees }), asked) in copy.probes.iter().zip(answers).zip(of_probe) {
                        let mut coarse = false;
                        for face in asked.chunks_exact(asked.len() / FACES as usize) {
                            let count = face[0][0].min(PAGES as u32) as usize;
                            coarse |= count > 0;
                            passes.stream.want(&face[1..][..count]);
                        }
                        any |= coarse;
                        if *index == NOBODY {
                            continue;
                        }
                        self.far[*index as usize] = around.far;
                        if self.starting || self.holds {
                            self.saw.insert(*index, Saw { sees: *sees, eyes: self.eyes });
                        }
                        self.probes[*index as usize].answer =
                            Some(Answer { around: *around, coarse, unsure: false, spans: false });
                    }
                    for (at, index) in copy.probes.iter().enumerate() {
                        if let Some(answer) = self.probes.get_mut(*index as usize).and_then(|probe| probe.answer.as_mut()) {
                            (answer.unsure, answer.spans) = (any, copy.spans && at == 0);
                        }
                    }
                }
                copy.buffer.unmap();
            } else {
                for index in &copy.probes {
                    if let Some(probe) = self.probes.get_mut(*index as usize) {
                        probe.asked = false;
                    }
                }
            }
            copy.probes.clear();
            copy.state.store(FREE, Ordering::Release);
        }
    }

    /// Moves probes out of walls, and lets those count that can stay. All of a round at once and in their order, so that every
    /// start of a scene goes the same way.
    fn end_round(&mut self, gpu: &Gpu, passes: &Passes, world: &RenderWorld3D) {
        let Some(field) = &passes.gi.field else { return };
        let looking = self.looking;
        let came = passes.stream.came();
        let moving = passes.stream.is_reading() || came != self.came;
        self.came = came;
        // The first place of a probe is only found from what is all there. A probe that nobody missed a page beside has seen
        // that, whatever the others of its round saw, and need not look again. Later, when a door opens, waiting would take
        // too long.
        let missed = moving || self.probes.iter().any(|probe| probe.answer.is_some_and(|answer| answer.coarse));
        let mut drawn = vec![];
        for (index, probe) in (0u32..).zip(&self.probes) {
            if probe.first || probe.looks != looking {
                continue;
            }
            if probe.answer.is_some() {
                drawn.push(index);
            }
        }
        let estimates = !looking && (self.starting || self.holds);
        let before = if estimates { self.light_of_all() } else { vec![] };
        for index in &drawn {
            self.take_answer(gpu, field, *index, missed);
        }
        if estimates {
            let counts = !drawn.is_empty() && !(self.covered && self.more_inside);
            self.seen_rounds = self.seen_rounds.saturating_add(counts.into());
            self.look_ahead(field, &drawn, &before);
            self.look_around_cameras(passes, world);
            self.tell(passes, world, &drawn);
            self.holds = self.probes.iter().any(|probe| probe.holds);
            if !self.starting && !self.holds {
                self.saw = Default::default();
            }
        }
        for (grid, book) in field.grids.iter().zip(&mut self.books) {
            book.stood |= self.probes[grid.first as usize..][..grid.len() as usize].iter().all(|probe| !probe.looks);
        }
        (self.next, self.looking) = (0, self.any_looks());
        if self.spreads && !looking && self.added < LAST_ROUNDS {
            let any = self.spread(&field.grids, &drawn);
            // Small rounds near the camera are many, and those that they add are drawn in the next one for all.
            self.added += u32::from(any && self.near.small.is_none());
        }
        self.go_on();
        // What is left of its changes once all of them rest is of no concern later. When the brightest light of a level goes
        // out, that would be much beside the new brightest one, and would have rooms drawn again that nobody touched.
        if self.probes.iter().all(|probe| !probe.looks && probe.left == 0) {
            self.probes.iter_mut().for_each(|probe| probe.change = Parts::default());
        }
    }

    /// What a probe does with its answer: it moves out of a wall, takes the light, or doesn't count any more. `missed` says whether
    /// pages may have been missing.
    fn take_answer(&mut self, gpu: &Gpu, field: &Field, index: u32, missed: bool) {
        let probe = &mut self.probes[index as usize];
        let Some(answer) = probe.answer.take() else { return };
        let looking = probe.looks;
        let outdated = std::mem::take(&mut probe.outdated);
        probe.asked = false;
        if looking && answer.looks_again(probe.lit, missed) && probe.waited < PATIENCE {
            probe.waited += 1;
            return;
        }
        let spacing = field.grids[probe.grid as usize].step.min_element();
        let verdict = judge(&answer.around, probe.at, spacing, probe.moves > 0);
        // Beside something that never rests each answer is outdated. A probe that never had its turn takes it all the same, or
        // it and all groups after its own would stay dark.
        if outdated && verdict != Verdict::Stays && probe.once {
            probe.look();
            return;
        }
        match verdict {
            Verdict::Stays if looking => (probe.looks, probe.counts, probe.waited) = (false, true, 0),
            Verdict::Stays => {
                // Its last light stays for good. Right after a start pages are missing, and what is seen without them can
                // be far off, so it is drawn once more.
                if probe.left == 1 && answer.looks_again(false, missed) && probe.waited < PATIENCE {
                    probe.waited += 1;
                } else {
                    (probe.left, probe.waited) = (probe.left.saturating_sub(1), 0);
                }
                (probe.lit, probe.once) = (true, true);
                // One round takes the light one wall further. For the first two `look_ahead` knows it better.
                probe.color = Vec3::new(answer.around.red, answer.around.green, answer.around.blue);
                probe.white = probe.color.max_element();
                probe.misses = if probe.left > 0 { probe.misses * probe.white * AT_THE_WALLS } else { 0.0 };
                let light = answer.around.light;
                probe.change = std::array::from_fn(|part| light[part] - probe.light[part]);
                probe.light = light;
            }
            Verdict::Moves(to) => {
                (probe.at, probe.moves, probe.looks) = (to, probe.moves - 1, true);
                (probe.waited, probe.left) = (0, ROUNDS);
            }
            Verdict::Off => {
                (probe.looks, probe.left, probe.once) = (false, 0, true);
                if probe.passed {
                    self.passed.push(index);
                }
            }
        }
        // While it looks around, its light is still the one from where it stood.
        if verdict == Verdict::Off || probe.counts && !looking && verdict != Verdict::Stays {
            (probe.counts, probe.doubts, probe.gone) = (false, false, probe.lit);
            self.coming.retain(|(coming, _)| *coming != index);
            let is = if verdict == Verdict::Off { 0.0 } else { -1.0 - probe.estimate() };
            gpu.queue.write_buffer(&field.places, u64::from(index) * 16, bytemuck::bytes_of(&probe.at.extend(is)));
            self.jumps.add(&field.grids[probe.grid as usize], index);
        }
    }

    /// Takes in what those beside something that changed have seen, each as soon as its answer is there. One that has light and that
    /// saw things as they are now goes on with the rounds like all others.
    fn take_ahead(&mut self, gpu: &Gpu, passes: &Passes) {
        let Some(field) = &passes.gi.field else { return };
        let before = self.ahead.len();
        let mut lit = vec![];
        for (near, index) in std::mem::take(&mut self.ahead_asked) {
            let probe = &self.probes[index as usize];
            if !probe.first {
                continue;
            }
            let Some(answer) = probe.answer else {
                if probe.asked || self.current.is_some_and(|(current, _)| current == index) {
                    self.ahead_asked.push((near, index));
                } else {
                    // Its answer never came.
                    self.ahead.push((near, index));
                }
                continue;
            };
            let (looked, outdated) = (probe.looks, probe.outdated);
            self.take_answer(gpu, field, index, answer.coarse);
            let probe = &mut self.probes[index as usize];
            probe.first = probe.looks || outdated && probe.left > 0 || looked && probe.counts;
            // The round that runs doesn't wait for it once more, or it might never end.
            probe.skips |= !probe.first && probe.left > 0;
            if !looked && probe.counts {
                lit.push(index);
            }
            if probe.first {
                self.ahead.push((near + STEPS_BACK * f32::from(u8::from(outdated)), index));
            }
        }
        if self.ahead.len() > before {
            self.sort_ahead();
        }
        // In the round that comes next their light hardly changes any more, and nobody beside them would hear of it.
        if self.spreads && !lit.is_empty() && self.spread(&field.grids, &lit) {
            self.reopen();
        }
    }

    fn sort_ahead(&mut self) {
        self.ahead.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(b.1.cmp(&a.1)));
    }

    /// Says which probes the next round is for. While the light never rests, a round through all of a large level takes so long
    /// that the sun is somewhere else by its end. With `near_first` it is for a few near the camera, see [`NearFirst`].
    fn take_turns(&mut self, passes: &Passes, world: &RenderWorld3D, faces: u32) {
        self.round = [0, self.round[0]];
        self.probes.iter_mut().for_each(|probe| probe.skips = false);
        let (Some(field), Some(view)) = (&passes.gi.field, world.views.first()) else { return };
        if !never_rests(self.rested, self.changing) {
            self.near_first(field, view.camera.position, view.camera.rotation * Vec3::NEG_Z, faces);
            return;
        }
        self.near.small = None;
        if self.starting {
            return;
        }
        let mut due: Vec<(f32, u32)> = vec![];
        for grid in &field.grids {
            let is_due = |index: &u32| self.probes[*index as usize].is_next(false, 0);
            let away = |index: u32| (grid.home(index).distance_squared(view.camera.position), index);
            due.extend((grid.first..grid.first + grid.len()).filter(is_due).map(away));
        }
        for index in others_of_a_turn(&mut due, &mut self.turn) {
            self.probes[index as usize].skips = true;
        }
    }

    /// Leaves out all but some probes near the camera, if `near_first` is on and nobody is dark anymore.
    fn near_first(&mut self, field: &Field, eye: Vec3, ahead: Vec3, faces: u32) {
        // `starting` only ends later in this frame, and the round that begins now is the first one after it.
        if !NEAR_FIRST.on() || self.starting && self.probes.iter().any(Probe::is_new) {
            self.near = NearFirst { small: None, extra: NEAR_ROUNDS };
            return;
        }
        // Nobody gets light in a round for places.
        if self.looking {
            return;
        }
        let most = if self.near.extra > 0 { self.brightest() } else { Parts::default() };
        let marks = self.in_view.of(field);
        let mut due = vec![];
        for (number, grid) in field.grids.iter().enumerate() {
            let to_world = grid.to_world();
            for index in grid.first..grid.first + grid.len() {
                let probe = &self.probes[index as usize];
                if !probe.is_next(false, 0) {
                    continue;
                }
                let place = to_world.transform_point3(Vec3::from(grid.cell(index).map(|c| c as f32)));
                due.push(Due {
                    index,
                    more: probe.left - u8::from(probe.lit),
                    unsettled: self.near.extra > 0 && is_unsettled(probe, &self.seen, &most),
                    holds: probe.holds,
                    covered: field.grids[..number].iter().any(|over| over.holds(place)),
                    // What the view shows comes first.
                    away: away_from(eye, ahead, place) * if marks.is_none_or(|marks| marks.has(index)) { 1.0 } else { HIDDEN },
                });
            }
        }
        // Each round waits a few frames for its last answers, as in `next_group`.
        let group = GROUP.max(faces * 4) as usize;
        for index in self.near.lift(&mut due, group) {
            self.probes[index as usize].left += 1;
        }
        for index in self.near.others(&mut due, group) {
            self.probes[index as usize].skips = true;
        }
    }

    /// Lets the next group begin once the last one has light: first the probes that light what the views show, see in_view.rs, and then
    /// the nearest to the camera. Those in a volume that another one covers there are asked last, because no surface takes any light from
    /// them.
    fn next_group(&mut self, gpu: &Gpu, passes: &Passes, world: &RenderWorld3D, faces: u32) {
        if let Some(field) = passes.gi.field.as_ref().filter(|_| self.starting || self.near.small.is_some()) {
            self.in_view.follow(gpu, field);
        }
        let enough = self.begins();
        if !self.starting || self.probes.iter().any(|probe| !probe.waits && (probe.is_new() || probe.lit && probe.is_next(false, enough))) {
            return;
        }
        let begun = self.probes.iter().any(|probe| !probe.waits);
        if !begun && passes.gi.field.as_ref().is_some_and(|field| !self.in_view.has_come(field)) {
            return;
        }
        // After a file that wasn't finished the next group is the first one that is chosen by this camera.
        let is_small = self.covered && self.more_inside && self.probes.iter().filter(|probe| probe.lit).count() < GROUP as usize;
        self.first_group |= begun && !std::mem::take(&mut self.first_few) && !std::mem::take(&mut self.elsewhere) && !is_small;
        self.think_of_the_rest(gpu, passes, world);
        let (Some(field), Some(view)) = (&passes.gi.field, world.views.first()) else { return };
        let (eye, ahead) = (view.camera.position, view.camera.rotation * Vec3::NEG_Z);
        let marks = self.in_view.of(field);
        // Those that go before all others. Without marks it is known in the second group who stands in the room of the camera.
        let is_wanted = |probes: &[Probe], index: u32| marks.map_or_else(|| probes[index as usize].inside, |marks| marks.has(index));
        // The first few are those around the camera and every second one along each axis. They reach through a whole room then, and nobody in
        // it is far from one that has light, while as many side by side would only know the corner that the camera stands in.
        let is_beside = |cell: [u32; 3], at: Vec3| (Vec3::from(cell.map(|c| c as f32)) - at).abs().max_element() < 1.0;
        let is_between = |cell: [u32; 3], at: Vec3| marks.is_none() && !begun && !is_beside(cell, at) && cell.iter().any(|at| at % 2 == 1);
        // Whether another volume covers it, how soon it has its turn, how far it is, and its number.
        let mut waiting: Vec<(bool, u8, f32, u32)> = vec![];
        for (number, grid) in field.grids.iter().enumerate() {
            let to_world = grid.to_world();
            let eye_at = to_world.inverse().transform_point3(eye);
            for index in (grid.first..grid.first + grid.len()).filter(|index| self.probes[*index as usize].waits) {
                if is_between(grid.cell(index), eye_at) {
                    continue;
                }
                let place = to_world.transform_point3(Vec3::from(grid.cell(index).map(|c| c as f32)));
                let covered = field.grids[..number].iter().any(|over| over.holds(place));
                let hidden = if self.probes[index as usize].inside { 1.0 } else { HIDDEN };
                // The ones around the camera say how bright it is there.
                let turn = match &self.probes[index as usize] {
                    _ if marks.is_none() || !begun && is_beside(grid.cell(index), eye_at) => 0,
                    _ if is_wanted(&self.probes, index) => 2,
                    probe if probe.told && probe.hears.closed >= SHUT => 3,
                    _ => 4,
                };
                waiting.push((covered, turn, away_from(eye, ahead, place) * hidden, index));
            }
        }
        // What is in view gets nearly all of its light, with that of the walls beside it, and then all others have their turn.
        let has_wanted = waiting.iter().any(|(.., index)| is_wanted(&self.probes, *index));
        let is_seen = |index: &u32| marks.is_some_and(|marks| marks.has(*index));
        let seen: Vec<u32> = (0..self.probes.len() as u32).filter(is_seen).collect();
        let begins = !begun || has_wanted || marks.is_none() || self.covered;
        self.in_sight = self.in_sight.next(begins, waiting.iter().any(|(covered, turn, ..)| !covered && *turn == 3), seen.len());
        if self.in_sight == InSight::GoesOnWithIt {
            for index in &seen {
                let probe = &mut self.probes[*index as usize];
                if probe.lit && probe.counts && !probe.looks && Tiles::closed(&self.far[*index as usize]) >= SHUT {
                    probe.left = probe.left.max(1 + WITH_IT);
                }
            }
        }
        if matches!(self.in_sight, InSight::GoesOn | InSight::GoesOnWithIt) {
            self.seen_rounds = 0;
            return;
        }
        // The second round of those that began behind the cover, before anybody whom the camera can't see.
        let more_inside = !begun
            || has_wanted
            || !(0..self.probes.len() as u32).any(|index| is_wanted(&self.probes, index));
        self.seen_rounds = 0;
        if self.covered && std::mem::replace(&mut self.more_inside, more_inside) && !more_inside {
            return;
        }
        // Each round waits a few frames for its last answers. With many faces a frame those are most of a small group's time. A
        // cover comes off after a while, and what is near the camera must have light by then. So a group behind it is smaller where the frames
        // take long. The estimates of all others get better with each group, and a large one can take half a minute on a busy computer.
        self.first_few = !begun;
        let group = if view.covered { (GROUP as f32 * 2.0 * self.behind_a_cover) as u32 } else { GROUP.max(faces * 4) } as usize;
        let group = if self.first_few { FIRST_FEW } else { group.max(FIRST_FEW) };
        let order = |a: &(bool, u8, f32, u32), b: &(bool, u8, f32, u32)| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)).then(a.3.cmp(&b.3));
        // As long as few have light they reach through all that is in view, the room behind a window too. Nobody else knows how bright it is.
        if marks.is_some() && !self.first_group {
            waiting.sort_unstable_by(order);
            let cell_of = |index: u32| {
                let number = usize::from(self.probes[index as usize].grid);
                (number, IVec3::from(field.grids[number].cell(index).map(|c| c as i32)))
            };
            let from = waiting.partition_point(|(covered, turn, ..)| (*covered, *turn) < (false, 2));
            let until = waiting.partition_point(|(covered, turn, ..)| (*covered, *turn) < (false, 3));
            let begun = (0..self.probes.len() as u32).filter(|index| !self.probes[*index as usize].waits);
            let begun: Vec<_> = begun.chain(waiting[..from].iter().map(|(.., index)| *index)).map(cell_of).collect();
            let cells: Vec<_> = waiting[from..until].iter().map(|(.., index)| cell_of(*index)).collect();
            for at in stand_apart(&cells, &begun, group.saturating_sub(from)) {
                waiting[from + at].1 = 1;
            }
        }
        if waiting.len() > group {
            waiting.select_nth_unstable_by(group, order);
            waiting.truncate(group);
        }
        // A small group is over sooner, but not by much if it is tiny.
        let goes_first = |(.., index): &(bool, u8, f32, u32)| is_wanted(&self.probes, *index);
        if waiting.iter().filter(|probe| goes_first(probe)).count() >= FIRST_FEW {
            waiting.retain(goes_first);
        }
        if let InSight::Beside(more) = &mut self.in_sight {
            waiting.retain(|(covered, turn, ..)| !covered && *turn == 3);
            waiting.truncate(*more);
            *more -= waiting.len();
        }
        for (.., index) in &waiting {
            self.probes[*index as usize].waits = false;
        }
        (self.next, self.looking) = (0, self.any_looks());
    }

    /// The mean light of each probe, without what it still misses.
    fn light_of_all(&self) -> Vec<f32> {
        self.probes.iter().map(|probe| if probe.lit && probe.counts { self.seen.factors.sum(&probe.light) } else { 0.0 }).collect()
    }

    /// Whether nothing stands between two probes of a volume, as one of them has seen. Those that were moved don't stand at their places
    /// any more, and then the other one knows it.
    fn see_each_other(&self, grid: &Grid, one: u32, other: u32) -> bool {
        let [from, to] = [one, other].map(|index| IVec3::from(grid.cell(index).map(|c| c as i32)));
        let sees = |index: u32, way: IVec3| self.saw.get(&index).is_some_and(|saw| sees_place(&saw.sees, way));
        sees(one, to - from) || sees(other, from - to)
    }

    /// Works out how much light the probes of a round will have in the end, for the views and for those that are still dark. In its first
    /// round a probe sees what shines and the walls that this falls on, but nothing that comes from one wall to the next. In a room that
    /// is a small part of all its light, and at the far end of it next to nothing.
    ///
    /// `before` is the light that all of them had when the round began.
    fn look_ahead(&mut self, field: &Field, drawn: &[u32], before: &[f32]) {
        let mut light = self.light_of_all();
        // From the third round on what is missing falls with each of them, see `take_answer`. In a large scene those are for thousands.
        let is_early = |index: &u32| {
            let probe = &self.probes[*index as usize];
            probe.lit && probe.counts && !probe.looks && probe.left >= ROUNDS - 2
        };
        let sees = |index: u32| -> Vec<u32> {
            let grid = &field.grids[self.probes[index as usize].grid as usize];
            let is_lit = |beside: &u32| self.probes[*beside as usize].lit && self.probes[*beside as usize].counts;
            grid.near(index, TELLS).filter(|beside| *beside != index && is_lit(beside) && self.see_each_other(grid, index, *beside)).collect()
        };
        let rows: Vec<Ahead> = drawn
            .iter()
            .copied()
            .filter(is_early)
            .map(|index| {
                let sees = sees(index);
                let probe = &self.probes[index as usize];
                // Those that weren't drawn in this round have the light of before.
                let saw = |beside: &u32| {
                    let is_new = self.probes[*beside as usize].number < probe.number;
                    if is_new { light[*beside as usize] } else { before[*beside as usize] }
                };
                Ahead { index, own: light[index as usize], back: probe.white * AT_THE_WALLS, saw: sees.iter().map(saw).sum(), sees }
            })
            .collect();
        light.iter_mut().zip(&self.probes).for_each(|(light, probe)| *light += probe.misses);
        send_on(&rows, &mut light);
        for row in &rows {
            let probe = &mut self.probes[row.index as usize];
            probe.misses = light[row.index as usize] - row.own;
        }
        for index in drawn.iter().copied() {
            let probe = &mut self.probes[index as usize];
            let all = light[index as usize];
            let is = probe.lit && probe.counts && probe.left > 0 && probe.misses > all * NEARLY_ALL;
            probe.holds = is && Tiles::closed(&self.far[index as usize]) >= CLOSED;
            if probe.holds {
                // What the views saw of the sky until now has no part in the estimate.
                probe.shows = if probe.told { probe.shows } else { (all * std::f32::consts::PI).min(60_000.0) };
                (probe.guess, probe.told, probe.in_room) = ((all * std::f32::consts::PI).min(60_000.0), true, true);
                self.going_over.push(index);
            }
        }
    }

    /// Probes that have light now say so to those around them that have none yet, as far as they see their places. The nearest one knows best
    /// how much light a place gets, and of those the darkest. Those that say it again say how much light they are thought to have by now.
    ///
    /// What isn't seen may be another room, however near it is. The hall above a cellar says nothing about it, and nothing is said to a
    /// probe in a wall. Those keep the light of the sky, but no more of it than there is around the cameras, see `light_until_then` in gi.wgsl.
    ///
    /// `drawn` are the probes of this round in order of their numbers.
    fn tell(&mut self, passes: &Passes, world: &RenderWorld3D, drawn: &[u32]) {
        let Some(field) = &passes.gi.field else { return };
        let mut inside = vec![];
        let mut told: std::collections::BTreeMap<u32, Heard> = Default::default();
        let reaches = tells_to(drawn.len(), self.covered);
        for index in drawn.iter().copied().filter(|index| self.probes[*index as usize].lit) {
            let probe = &self.probes[index as usize];
            let grid = &field.grids[probe.grid as usize];
            let is_dark = |beside: &u32| self.probes[*beside as usize].is_dark();
            let place = grid.home(index) + probe.at;
            let far = &self.far[index as usize];
            // Who may be in the room of the camera only says who goes first, so what is known in large pieces is good enough.
            if probe.inside || world.views.iter().any(|view| Tiles::reach(far, place, view.camera.position)) {
                let there = |beside: &u32| grid.home(*beside) + self.probes[*beside as usize].at;
                inside.push(index);
                inside.extend(grid.near(index, reaches).filter(is_dark).filter(|beside| Tiles::reach(far, place, there(beside))));
            }
            let light = self.seen.factors.sum(&probe.light) + probe.misses;
            let closed = Tiles::closed(far);
            let own_cell = IVec3::from(grid.cell(index).map(|c| c as i32));
            for beside in grid.near(index, TELLS).filter(is_dark).filter(|beside| self.see_each_other(grid, index, *beside)) {
                let apart = (IVec3::from(grid.cell(beside).map(|c| c as i32)) - own_cell).abs().max_element() as u32;
                let heard = told.entry(beside).or_insert_with(|| self.probes[beside as usize].hears.before(drawn));
                heard.hear(Heard { light, by: index, closed, apart });
            }
        }
        inside.into_iter().for_each(|index| self.probes[index as usize].inside = true);
        told.retain(|index, heard| {
            let probe = &mut self.probes[*index as usize];
            let guess = guess_of(heard.light);
            // Whoever saw the light of the sky until now goes on from what is known instead of it.
            let in_room = heard.closed >= CLOSED;
            let goes_on = probe.told && probe.in_room == in_room;
            probe.shows = if goes_on { probe.shows } else { guess };
            let is_other = !goes_on || probe.shows != guess;
            (probe.hears, probe.guess, probe.told, probe.in_room) = (*heard, guess, true, in_room);
            is_other
        });
        self.going_over.extend(told.into_keys());
    }

    /// How bright it is around the cameras. A place without light has no more than that, or a closed room would keep the sky in it.
    ///
    /// Only the nearest probes that see a camera are asked. As long as there are none nobody knows, for the next one may stand in the hall
    /// above it. Only a camera outside of all volumes goes by the nearest ones in any case.
    fn look_around_cameras(&mut self, passes: &Passes, world: &RenderWorld3D) {
        let Some(field) = &passes.gi.field else { return };
        // The walls give their colour to all light of a room, also to that which no probe has seen yet. Each probe has as much say as any
        // other, however much light it has. With one on the roof that is thought to see the camera a room with a warm lamp was grey.
        let color = |probe: &Probe| {
            let color = probe.color * self.seen.factors.color(&probe.light);
            let sum = color.element_sum();
            if sum.is_finite() && sum > 0.0 { color / sum } else { Vec3::ZERO }
        };
        let around = |(view, eye): (usize, Vec3)| {
            let near = |only_seen: bool| {
                let lit = (0u32..).zip(&self.probes).filter(|(_, probe)| probe.lit && probe.counts);
                let seen = lit.filter_map(|(index, probe)| {
                    let from = field.grids[probe.grid as usize].home(index) + probe.at;
                    // One with light from a file has only been seen in pieces.
                    let sees = || self.saw.get(&index).and_then(|saw| saw.sees_view(view, eye));
                    let is = !only_seen || sees().unwrap_or_else(|| Tiles::reach(&self.far[index as usize], from, eye));
                    // With what they still miss. In its first round a probe has only a small part of the light that the walls send back, and
                    // a room would be thought to be as dark as that.
                    is.then(|| (from.distance_squared(eye), (self.seen.factors.sum(&probe.light) + probe.misses, color(probe))))
                });
                nearest_of(seen.collect())
            };
            let mut seen = near(true);
            if seen.is_empty() && !field.grids.iter().any(|grid| grid.holds(eye)) {
                seen = near(false);
            }
            let (light, colors): (Vec<f32>, Vec<Vec3>) = seen.into_iter().unzip();
            most_of(light).map(|most| (most, colors.into_iter().sum::<Vec3>()))
        };
        let found = world.views.iter().map(|view| view.camera.position).enumerate().filter_map(around).max_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((most, colors)) = found {
            self.most = Some(most);
            if colors.element_sum() > 0.0 {
                self.tint = colors / colors.element_sum();
            }
        }
    }

    /// The probes with light may see none of the others, and what stands between those would be black until they have been drawn,
    /// for half a minute on a slow computer. They keep the light of the sky, and where there is none, as at night, they are thought
    /// to get a part of what the darkest of the others have.
    ///
    /// The sky isn't believed in a closed room. A place has at most what there is around a camera.
    fn think_of_the_rest(&mut self, gpu: &Gpu, passes: &Passes, world: &RenderWorld3D) {
        self.look_around_cameras(passes, world);
        let Some(field) = &passes.gi.field else { return };
        let all = |probe: &Probe| self.seen.factors.sum(&probe.light) + probe.misses;
        let mut light: Vec<f32> = self.probes.iter().filter(|probe| probe.lit && probe.counts).map(all).collect();
        if light.is_empty() {
            return;
        }
        let at = light.len() / DARKER;
        let rest = guess_of(*light.select_nth_unstable_by(at, f32::total_cmp).1);
        // In a large scene writing all of them for every group would take longer than the group.
        if self.rest >= 0.0 && (rest - self.rest).abs() <= self.rest * 0.25 {
            return;
        }
        self.rest = rest;
        let untold = |(index, probe): (u32, &mut Probe)| {
            let is = probe.is_dark() && !probe.told;
            if is {
                (probe.guess, probe.shows) = (UNTOLD + rest, UNTOLD + rest);
            }
            is.then_some(index)
        };
        let untold: Vec<u32> = (0..).zip(&mut self.probes).filter_map(untold).collect();
        self.show_guesses(gpu, field, untold.into_iter());
    }

    /// Says to the card what these probes are thought to get, in the order of their numbers.
    fn show_guesses(&self, gpu: &Gpu, field: &Field, those: impl Iterator<Item = u32>) {
        let coming: std::collections::HashMap<u32, f32> = self.coming.iter().copied().collect();
        // Those that stand in a row go there together.
        let mut rows: Vec<(u32, Vec<[f32; 4]>)> = vec![];
        for index in those {
            let probe = &self.probes[index as usize];
            let is = match coming.get(&index) {
                Some(share) => probe.estimate().floor() + share,
                // All of its light is there, or it will never have any.
                None if !probe.is_dark() => continue,
                None => -1.0 - probe.estimate(),
            };
            let place = probe.at.extend(is).to_array();
            match rows.last_mut() {
                Some((first, row)) if *first + row.len() as u32 == index => row.push(place),
                _ => rows.push((index, vec![place])),
            }
        }
        for (first, row) in rows {
            gpu.queue.write_buffer(&field.places, u64::from(first) * 16, bytemuck::cast_slice(&row));
        }
    }

    /// How much of the light of a probe the views see.
    fn show(&self, passes: &Passes, gpu: &Gpu, index: u32, share: f32) {
        let (Some(field), Some(probe)) = (&passes.gi.field, self.probes.get(index as usize)) else { return };
        let is = if share < 1.0 { probe.estimate().floor() + share } else { probe.whole() };
        gpu.queue.write_buffer(&field.places, u64::from(index) * 16 + 12, bytemuck::bytes_of(&is));
    }

    /// The first light of a probe comes in over some frames.
    fn come_in(&mut self, passes: &mut Passes, gpu: &Gpu) {
        let mut coming = std::mem::take(&mut self.coming);
        let step = if self.at_once { 1.0 } else { 1.0 / COMES_IN };
        coming.retain_mut(|(index, share)| {
            let most = self.probes.get(*index as usize).map_or(1.0, Probe::comes_in_to);
            if *share >= most {
                return true;
            }
            *share = (*share + step).min(most);
            self.show(passes, gpu, *index, if *share > 0.999 { 1.0 } else { *share });
            *share <= 0.999
        });
        self.coming = coming;
        self.go_over(passes, gpu);
        self.most_known = if self.at_once { 1.0 } else { (self.most_known + 1.0 / COMES_IN).min(1.0) } * f32::from(self.most.is_some());
        if let Some(field) = &mut passes.gi.field {
            // The next group may have found a window. That comes in bit by bit as well.
            let most = self.most.unwrap_or(0.0);
            let step = if self.at_once || field.most[1] == 0.0 { 1.0 } else { 2.0 / COMES_IN };
            field.most = [field.most[0] + (most - field.most[0]) * step, self.most_known];
            field.tint = if field.tint == Vec3::ZERO { self.tint } else { field.tint + (self.tint - field.tint) * step };
            field.guesses = self.starting || !self.coming.is_empty();
        }
    }

    /// The views go over to new estimates bit by bit.
    fn go_over(&mut self, passes: &Passes, gpu: &Gpu) {
        let Some(field) = &passes.gi.field else { return };
        let mut going_over = std::mem::take(&mut self.going_over);
        going_over.sort_unstable();
        going_over.dedup();
        let step = if self.at_once { 1.0 } else { GOES_OVER };
        for index in &going_over {
            let probe = &mut self.probes[*index as usize];
            let left = probe.guess - probe.shows;
            let ends = left.abs() <= probe.guess.max(probe.shows) * 0.01 + 1.0e-3;
            probe.shows = if ends { probe.guess } else { probe.shows + left * step };
        }
        self.show_guesses(gpu, field, going_over.iter().copied());
        going_over.retain(|index| self.probes[*index as usize].shows != self.probes[*index as usize].guess);
        self.going_over = going_over;
    }

    /// Says of some probes whether what they see of the places around them can be trusted. It can't from the moment something
    /// moves until they have been drawn again without it. Those that leave alone what never rests saw it where it was then.
    ///
    /// When they are drawn again a place that nobody was known to see goes over from the light in doubt to theirs. That is a step
    /// from light to light, and the views get no word of it.
    fn doubt(&mut self, passes: &mut Passes, gpu: &Gpu) {
        let Some(field) = &passes.gi.field else { return };
        let (balls, count) = (self.stood.on_the_move(), self.probes.len() as u32);
        for _ in 0..DOUBTS.min(count) {
            let index = self.asked_for_doubts % count;
            self.asked_for_doubts = index + 1;
            let probe = &mut self.probes[index as usize];
            let place = field.grids[probe.grid as usize].home(index) + probe.at;
            let far = &self.far[index as usize];
            let waits = probe.left > 0 || probe.looks || probe.asked || probe.outdated;
            let is = probe.lit
                && probe.counts
                && (probe.doubts && waits || balls.iter().any(|ball| self.tiles.see(far, place, *ball)));
            if is != probe.doubts {
                probe.doubts = is;
                self.doubting.push(index);
            }
        }
        // Those that change in one frame because something large moved can be many.
        let said = self.doubting.split_off(self.doubting.len().saturating_sub(SAID));
        for index in said {
            let shows = self.probes.get(index as usize).is_some_and(|probe| probe.lit && probe.counts);
            if shows && !self.coming.iter().any(|(coming, _)| *coming == index) {
                self.show(passes, gpu, index, 1.0);
                self.jumps.add(&field.grids[self.probes[index as usize].grid as usize], index);
            }
        }
        if let Some(field) = &mut passes.gi.field {
            field.jumps.clone_from(&self.jumps);
        }
    }

    /// When something moves only the probes that see it are drawn again. Where their light changes, those beside them see
    /// other light too, although they may not see the thing. Says whether any of those had nothing to do before.
    fn spread(&mut self, grids: &[Grid], drawn: &[u32]) -> bool {
        let (most, added) = (self.brightest(), self.added);
        let mut any = false;
        for index in drawn.iter().copied() {
            let probe = &self.probes[index as usize];
            if !goes_on(probe, added) || !is_unsettled(probe, &self.seen, &most) {
                continue;
            }
            let own = &grids[probe.grid as usize];
            let place = own.home(index);
            let others = grids.iter().filter(|grid| grid.first != own.first).filter_map(|grid| grid.nearest(place));
            for beside in own.around(index).chain(others) {
                let beside = &mut self.probes[beside as usize];
                if beside.counts && !beside.looks && beside.left == 0 {
                    (beside.left, any) = (1, true);
                }
            }
        }
        any
    }

    /// The most there is of each part.
    fn brightest(&self) -> Parts {
        let lit = self.probes.iter().filter(|probe| probe.counts);
        lit.fold(Parts::default(), |most, probe| std::array::from_fn(|part| most[part].max(probe.light[part])))
    }

    /// Another round for the probes whose light still changes, once all have had theirs. In a white room that has just been
    /// shut a tenth of the light is left after four bounces.
    fn go_on(&mut self) {
        if self.added >= LAST_ROUNDS || self.probes.iter().any(|probe| probe.looks || probe.left > 0) {
            return;
        }
        let (most, added) = (self.brightest(), self.added);
        let mut any = false;
        for probe in &mut self.probes {
            if goes_on(probe, added) && is_unsettled(probe, &self.seen, &most) {
                (probe.left, any) = (1, true);
            }
        }
        self.added += u32::from(any);
        self.spreads &= any;
    }

    /// The things that aren't what they were. `None` means that nobody knows, and that it may be any of them.
    fn movers(&mut self, world: &RenderWorld3D, shapes: &[Shape]) -> Option<Vec<Ball>> {
        let known = self.stood.is_known();
        // A world that was never drawn may have moved something, or taken it away, that this one doesn't tell of.
        let tells = world.epoch <= self.epoch.saturating_add(1);
        self.epoch = world.epoch;
        let same = tells && world.moved.is_empty() && (!known || world.instances.len() == self.stood.len());
        if (tells && world.only_marks || same) && !self.stood.has_movers() {
            return Some(vec![]);
        }
        known.then(|| self.stood.changes(world, shapes, tells))
    }

    /// Draws probes again when the light or what stands around them is no longer what they saw. Other light is seen by all of
    /// them, and a thing that moves by some.
    fn look_for_changes(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        let meshes = passes.stream.loaded();
        self.was_whole |= !world.lacks_meshes;
        // Beside a wall that takes a while to load the finished light would be drawn again as if the wall had gone. In a scene that runs only
        // the first time counts, or what comes while somebody plays or edits would hold the light back.
        let lacks = world.lacks_meshes && (self.covered || !self.was_whole);
        let too_early = lacks && self.books.iter().any(|book| book.before.is_some() || book.comes.is_some());
        self.calm = if self.seen.meshes == meshes && !too_early { self.calm.saturating_add(1) } else { 0 };
        let movers = self.movers(world, &passes.gi.meshes);
        // A probe that is in doubt already has nothing new to say of it.
        let jumped = self.stood.jumped();
        #[cfg(test)]
        let jumped = if NO_BOX_BESIDE.load(std::sync::atomic::Ordering::Relaxed) { vec![] } else { jumped };
        jumped.iter().for_each(|ball| self.jumps.beside(*ball));
        // While a scene loads all of it is new in every frame, and all probes are drawn once it is there.
        if self.calm < CALM {
            self.stood.forget();
        } else if !self.stood.is_known() {
            self.stood.learn(world, &passes.gi.meshes);
        }
        let environment = self.fixed(passes, world);
        self.seen.steady = if self.seen.last == world.lights { self.seen.steady.saturating_add(1) } else { 0 };
        self.seen.last.clone_from(&world.lights);
        // With a flame in it the light would never be finished, and no file would ever be found again.
        let same_lamps = self.seen.lights == world.lights
            || self.seen.steady < STEADY
                && self.seen.environment == environment
                && only_flickers(&self.seen.lights, &world.lights);
        let changes = Changes {
            sun: self.seen.environment != environment,
            lamps: if same_lamps { Some(vec![]) } else { keep::other_lamps(&self.seen.lights, &world.lights) },
            things: movers,
            jumped,
        };
        let other_light = changes.sun || !same_lamps;
        self.changing = if self.rested < GOES_ON[0] { self.changing.saturating_add(1) } else { 0 };
        self.rested = if other_light { 0 } else { self.rested.saturating_add(1) };
        let new_meshes = self.seen.meshes != meshes;
        if !other_light && !new_meshes && changes.things.as_ref().is_some_and(Vec::is_empty) {
            // Only once the light rests, or a sun that moves would ask for a file in every frame.
            if std::mem::take(&mut self.look) {
                self.look_for_files(passes, gpu, world);
            }
            return;
        }
        (self.seen.environment, self.seen.meshes) = (environment, meshes);
        if !same_lamps {
            self.seen.lights.clone_from(&world.lights);
        }
        self.look |= other_light;
        if other_light {
            // A file that is on its way is about the light of before.
            for book in self.books.iter_mut().filter(|book| book.comes.is_some()) {
                (book.comes, self.added) = (None, 0);
            }
            self.lamps_come = false;
        }
        if new_meshes {
            self.new_model(passes);
        }
        self.mark(passes, &changes, |_| true);
    }

    /// The light is another one now. There may be a file for it, and if there is none it gets one, also where no probe sees
    /// the difference.
    fn look_for_files(&mut self, passes: &mut Passes, gpu: &Gpu, world: &RenderWorld3D) {
        for number in 0..self.books.len() {
            let name = self.name(passes, world, number);
            if self.books[number].name != name {
                (self.books[number].name, self.books[number].new) = (name, true);
                self.load(passes, gpu, number, true);
            }
        }
        self.looking = self.any_looks();
    }

    /// Has the probes drawn again that see what changed, in the volumes that `which` says yes to.
    fn mark(&mut self, passes: &Passes, changes: &Changes, which: impl Fn(usize) -> bool) {
        let Some(field) = &passes.gi.field else { return };
        // One that came from a file is still to be compared with all that stands here, moved or not.
        let still = Changes { things: Some(vec![]), lamps: changes.lamps.clone(), sun: changes.sun, jumped: vec![] };
        let mut any = false;
        for (number, grid) in field.grids.iter().enumerate().filter(|(number, _)| which(*number)) {
            any |= self.mark_in(grid, if self.books[number].before.is_some() { &still } else { changes });
        }
        if any {
            (self.added, self.unsaved) = (0, 0);
            // Another sun has all of them drawn anyway.
            self.spreads |= !changes.sun;
        }
    }

    /// The same for one volume. Says whether there are any.
    fn mark_in(&mut self, grid: &Grid, changes: &Changes) -> bool {
        let (to_world, mut any) = (grid.to_world(), false);
        let ahead = self.ahead.len();
        for index in grid.first..grid.first + grid.len() {
            let (probe, far) = (&mut self.probes[index as usize], &self.far[index as usize]);
            let place = to_world.transform_point3(Vec3::from(grid.cell(index).map(|c| c as f32))) + probe.at;
            let sees = |balls: &Option<Vec<Ball>>| {
                balls.as_ref().is_none_or(|balls| balls.iter().any(|ball| self.tiles.see(far, place, *ball)))
            };
            let other_place = sees(&changes.things);
            probe.outdated |= other_place && (probe.asked || self.current.is_some_and(|(current, _)| current == index));
            if !other_place && !(probe.counts && (changes.sun || sees(&changes.lamps))) {
                continue;
            }
            // One that is looking goes on with it, or it would never be done while something moves in every frame.
            if other_place && !probe.looks {
                (probe.moves, probe.again) = (MOVES, 0);
                // One that is switched off first has to find a place. Drawn with light it would be switched on wherever it is.
                if !probe.counts {
                    (probe.at, probe.looks, probe.waited) = (BESIDE, true, 0);
                }
            }
            // While a scene loads nobody knows what moved, and all of it is drawn anyway.
            if other_place && changes.things.is_some() && probe.lit && probe.counts && !probe.doubts {
                probe.doubts = true;
                self.doubting.push(index);
            }
            (probe.left, any) = (ROUNDS, true);
            // Those that stand no farther from it than from each other are the ones that light what it uncovers. At a start all of them
            // are drawn anyway, in groups that must not depend on what comes first.
            let away = |balls: &Vec<Ball>| balls.iter().map(|ball| place.distance(ball.center) - ball.radius).fold(f32::INFINITY, f32::min);
            let goes_first = other_place && !self.starting && PROBE_FIRST.on();
            let near = changes.things.as_ref().filter(|_| goes_first).map_or(f32::INFINITY, away);
            probe.jumped |= goes_first && away(&changes.jumped) <= grid.step.max_element();
            if near <= grid.step.max_element() && !probe.first {
                probe.first = true;
                let is_drawn = probe.asked || self.current.is_some_and(|(current, _)| current == index);
                let list = if is_drawn { &mut self.ahead_asked } else { &mut self.ahead };
                list.push((near, index));
            }
        }
        if self.ahead.len() > ahead {
            self.sort_ahead();
        }
        if any {
            self.reopen();
        }
        any
    }

    /// Lets the volumes in whose probes all have light.
    fn fade(&mut self, passes: &mut Passes) {
        let Some(field) = &mut passes.gi.field else { return };
        for (number, grid) in field.grids.iter_mut().enumerate() {
            let own = &self.probes[grid.first as usize..][..grid.len() as usize];
            debug_assert!(own.iter().all(|p| p.grid as usize == number));
            if grid.share > 0.0 || self.unseen && self.rest >= 0.0 || own.iter().all(Probe::has_light) {
                let step = if self.unseen && self.at_once { 1.0 } else { 1.0 / FADE };
                grid.share = (grid.share + step).min(1.0);
            }
        }
        self.starting = self.starting && self.probes.iter().any(Probe::is_new);
    }
}

/// A probe whose light is worked out in [`send_on`].
struct Ahead {
    index: u32,
    /// Its own light as it was drawn.
    own: f32,
    /// The part of the light around it that is sent back to it.
    back: f32,
    /// The probes with light that it sees around it, and how much all of them had together when it was drawn.
    sees: Vec<u32>,
    saw: f32,
}

/// Sends light on from probe to probe, as the walls between them do. Each gets on top of its own what those around it have more than when
/// it was drawn. `light` is that of all probes with what they are thought to miss.
///
/// It is the light that all rounds find together, only worked out coarsely. Those in a cellar see each other and hardly anybody else, and
/// stay as dark as they are.
fn send_on(rows: &[Ahead], light: &mut [f32]) {
    for row in rows {
        light[row.index as usize] = row.own;
    }
    for _ in 0..SENT_ON {
        for row in rows.iter().filter(|row| !row.sees.is_empty()) {
            let all: f32 = row.sees.iter().map(|beside| light[*beside as usize]).sum();
            light[row.index as usize] = row.own + (row.back * (all - row.saw) / row.sees.len() as f32).max(0.0);
        }
    }
}

/// The lux that a probe without light is thought to get from one with so much.
fn guess_of(light: f32) -> f32 {
    (light * std::f32::consts::PI * GUESS).clamp(0.0, 60_000.0)
}

/// How far each of so many probes asks who may stand in its room, see [`ASKS`].
fn tells_to(drawn: usize, covered: bool) -> u32 {
    let each = ASKS[usize::from(!covered)] / drawn.max(1) as u32;
    (TELLS..=TELLS_FAR).rev().find(|far| (far * 2 + 1).pow(3) <= each).unwrap_or(TELLS)
}

/// What the nearest [`AROUND`] of some probes have, given with the squares of their distances.
fn nearest_of<T>(mut probes: Vec<(f32, T)>) -> Vec<T> {
    if probes.len() > AROUND {
        probes.select_nth_unstable_by(AROUND, |a, b| a.0.total_cmp(&b.0));
        probes.truncate(AROUND);
    }
    probes.into_iter().map(|(_, light)| light).collect()
}

/// The most lux that a place has where probes with so much light are. Some of them may see another place, so it goes by the one in
/// the middle. What faces the light has about twice the mean of all sides.
fn most_of(mut light: Vec<f32>) -> Option<f32> {
    let at = light.len().checked_sub(1)? / 2;
    Some(*light.select_nth_unstable_by(at, f32::total_cmp).1 * std::f32::consts::PI * 2.0)
}

/// Whether light goes on changing that was another one so many frames ago, and for the first time so many.
fn never_rests(rested: u32, changing: u32) -> bool {
    crate::trial::FOLLOW.on() && rested < GOES_ON[0] && changing >= GOES_ON[1] + rested
}

/// A probe that has rounds left.
struct Due {
    index: u32,
    /// Its rounds before the last one.
    more: u8,
    /// Its light is still on its way. Only known as long as there are extra rounds.
    unsettled: bool,
    /// Its place still shows an estimate, see [`Probe::holds`].
    holds: bool,
    /// Another volume covers it, so no surface takes any light from it.
    covered: bool,
    /// See [`away_from`].
    away: f32,
}

/// With `near_first` a round is small, for a group of probes near the camera, until all have had all rounds but their last. That one
/// is for all together, because the first ones saw the others with less light than they have by then. Whatever still changes in it
/// goes on as ever.
#[derive(Default)]
struct NearFirst {
    /// Small rounds until there is one for all. `None` after that one, and then they are counted anew.
    small: Option<u32>,
    /// Extra rounds that are left for those near the camera, see [`NEAR_ROUNDS`].
    extra: u8,
}

impl NearFirst {
    /// Gives the nearest probes a round more if they have only their last one left and their light is still on its way. They were the
    /// first to begin, so without it they would wait for all others. Gives their numbers.
    ///
    /// Nobody gets one while some places only show an estimate. What is far away may be in full view, as the end of a long room.
    fn lift(&mut self, due: &mut [Due], group: usize) -> Vec<u32> {
        if self.extra == 0 || due.iter().any(|due| due.holds) {
            return vec![];
        }
        let near = nearest(due, group, |due| due.covered);
        if near.iter().any(|due| due.more > 0) {
            return vec![];
        }
        let mut lifted = vec![];
        for due in near.iter_mut().filter(|due| due.unsettled) {
            due.more = 1;
            lifted.push(due.index);
        }
        // They come on top of the rounds that were counted.
        self.small = None;
        self.extra = if lifted.is_empty() { 0 } else { self.extra - 1 };
        lifted
    }

    /// Those that the next round leaves out, none if it is for all.
    fn others(&mut self, due: &mut [Due], group: usize) -> Vec<u32> {
        let more = due.iter().filter(|due| due.more > 0).count();
        // Enough for all, whatever the order, as long as nobody begins again. Beside a door that opens and shuts some do so all
        // the time, and the others mustn't wait for them.
        let sum: usize = due.iter().map(|due| usize::from(due.more)).sum();
        let most = due.iter().map(|due| usize::from(due.more)).max().unwrap_or(0);
        let small = self.small.unwrap_or((sum / group + most) as u32);
        if more == 0 || small == 0 {
            self.small = None;
            return vec![];
        }
        self.small = Some(small - 1);
        let group = more.min(group);
        nearest(due, group, |due| (due.more == 0, !due.holds, due.covered));
        due[group..].iter().map(|due| due.index).collect()
    }
}

/// Brings the first `count` to the front, by `key` and then by their distance.
fn nearest<K: Ord>(due: &mut [Due], count: usize, key: impl Fn(&Due) -> K) -> &mut [Due] {
    if due.len() > count {
        due.select_nth_unstable_by(count, |a, b| key(a).cmp(&key(b)).then(a.away.total_cmp(&b.away)).then(a.index.cmp(&b.index)));
    }
    let count = count.min(due.len());
    &mut due[..count]
}

/// The square of how far a place is from the camera. What is behind the camera counts as twice as far, because it isn't seen before the
/// camera turns.
fn away_from(eye: Vec3, ahead: Vec3, place: Vec3) -> f32 {
    let way = place - eye;
    way.length_squared() * if way.dot(ahead) < 0.0 { 4.0 } else { 1.0 }
}

/// Those of `due`, probes with their distances from the camera, that a round leaves out. The nearest ones are never among them.
fn others_of_a_turn(due: &mut [(f32, u32)], turn: &mut usize) -> Vec<u32> {
    let near = (due.len() / 4).max(NEAR_ONES);
    if due.len() < near * 2 {
        return vec![];
    }
    due.select_nth_unstable_by(near, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    // Those of a turn stand beside each other, for the pages of the sun's shadow.
    let mut others: Vec<u32> = due[near..].iter().map(|(_, index)| *index).collect();
    others.sort_unstable();
    let turns = others.len().div_ceil(near);
    *turn = (*turn + 1) % turns;
    let count = others.len();
    others.into_iter().enumerate().filter(|(at, _)| at * turns / count != *turn).map(|(_, index)| index).collect()
}

/// Whether lamps are only as different as a flame is from one moment to the next.
fn only_flickers(before: &[GpuLight], now: &[GpuLight]) -> bool {
    before.len() == now.len() && before.iter().zip(now).all(|(a, b)| flickers(a, b))
}
fn flickers(a: &GpuLight, b: &GpuLight) -> bool {
    let (most, sway) = FLICKER;
    GpuLight { position: a.position, color: a.color, ..*b } == *a
        && Vec3::from(a.position).distance(b.position.into()) <= sway
        && a.color.iter().zip(b.color).all(|(a, b)| b <= a * most && *a <= b * most)
}

/// Gives the lamps back what they had when the light of these volumes was found. Says whether some of them aren't known yet,
/// because their list is on its way.
pub fn lamps_as_found(store: &dyn LightStore, grids: &[Grid], environment: &GpuEnvironment, lamps: &mut [GpuLight]) -> bool {
    let mut is_coming = false;
    for grid in grids {
        match store.load(&keep::lamps_name(&grid.volume, environment)) {
            KeptLight::There(file) => as_they_were(lamps, &keep::lamps_of(&file)),
            KeptLight::OnItsWay => is_coming = true,
            KeptLight::Missing => {}
        }
    }
    is_coming
}

/// Lamps that only flicker get back what they had when light was found with them. One that isn't a flame and has other light
/// now is noticed when it stays as it is.
fn as_they_were(now: &mut [GpuLight], before: &[GpuLight]) {
    for lamp in now {
        if let Some(old) = before.iter().find(|old| flickers(old, lamp)) {
            *lamp = *old;
        }
    }
}

fn saves(passes: &Passes) -> bool {
    passes.gi.store.as_ref().is_some_and(|(store, _)| store.saves())
}

/// Whether the probes of two volumes stand in the same places.
fn is_same(a: &LightProbeVolume, b: &LightProbeVolume) -> bool {
    *a == LightProbeVolume { entity: a.entity, blend: a.blend, priority: a.priority, ..*b }
}

/// The part of the surroundings that probes see. Fog and what is done with the finished picture is none of it. Their faces are lit by
/// it, and by the light of the other probes whatever the views have, or no light would go on from bounce to bounce.
pub fn light_of(all: &GpuEnvironment) -> GpuEnvironment {
    let GpuEnvironment { sun_direction, sun_cos_radius, sun_color, sky_intensity, ambient, gi_intensity, flags, .. } = *all;
    let others = GpuEnvironment { gi_mode: crate::GiMode::Probes as u32, ..Default::default() };
    GpuEnvironment { sun_direction, sun_cos_radius, sun_color, sky_intensity, ambient, gi_intensity, flags, ..others }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn around(backs: f32, back: f32, front: f32) -> Around {
        Around { backs, back, front, to_back: [1.0, 0.0, 0.0], to_front: [0.0, -1.0, 0.0], ..Zeroable::zeroed() }
    }

    #[test]
    fn few_probes_that_see_elsewhere_light_no_room() {
        assert_eq!(most_of(vec![]), None);
        // Some outside seem to see into it past an edge of the house. All of them are farther away.
        for (inside, outside) in [(4, 3), (30, 0), (30, 90)] {
            let all = (0..inside).map(|at| (at as f32, 0.0)).chain((0..outside).map(|at| (30.0 + at as f32, 9000.0)));
            assert_eq!(most_of(nearest_of(all.collect())), Some(0.0), "{inside} and {outside}");
        }
        // In the open all of them see it.
        assert!(most_of(vec![2000.0; 5]).unwrap() > 12_000.0);
    }

    #[test]
    fn a_probe_only_sees_places_that_its_bits_name() {
        let mut sees: Sees = [0; 12];
        // Two to the left, one up and three ahead, as `sees_place` in gather.wgsl counts them.
        let number = 1 + 7 * (4 + 7 * 6);
        sees[number / 32] |= 1 << (number % 32);
        for (z, y, x) in (-4..=4).flat_map(|z| (-4..=4).flat_map(move |y| (-4..=4).map(move |x| (z, y, x)))) {
            assert_eq!(sees_place(&sees, IVec3::new(x, y, z)), (x, y, z) == (-2, 1, 3), "{x} {y} {z}");
        }
        assert!(sees_place(&[u32::MAX; 12], IVec3::splat(3)) && !sees_place(&[u32::MAX; 12], IVec3::new(0, 4, 0)));
        // The second of two cameras is the bit after the 343 places and the first one.
        sees[344 / 32] |= 1 << (344 % 32);
        let saw = Saw { sees, eyes: [Vec3::ZERO, Vec3::X, Vec3::INFINITY, Vec3::INFINITY] };
        assert_eq!([(0, Vec3::ZERO), (1, Vec3::X), (1, Vec3::Y), (4, Vec3::X)].map(|(view, eye)| saw.sees_view(view, eye)), [Some(false), Some(true), None, None]);
    }

    #[test]
    fn whoever_has_more_light_by_now_says_so() {
        // The seventh probe has little light in its first round, and the ninth has more.
        let mut heard = Heard::NOTHING;
        let says = |light: f32, by: u32| Heard { light, by, closed: if by == 7 { CLOSED } else { 0.0 }, apart: 1 };
        for (light, by) in [(9.0, 7), (30.0, 9)] {
            heard.hear(says(light, by));
        }
        assert_eq!(heard, says(9.0, 7));
        // A round without the seventh one changes nothing.
        let mut other = heard.before(&[3, 9]);
        other.hear(says(60.0, 9));
        assert_eq!(other, heard);
        // In the next one both have more, and the darker of the two counts, also when it is the first to say it.
        for (seventh, ninth, least) in [(80.0, 60.0, 60.0), (50.0, 60.0, 50.0), (2.0, 60.0, 2.0)] {
            let mut now = heard.before(&[7, 9]);
            now.hear(says(seventh, 7));
            now.hear(says(ninth, 9));
            assert_eq!(now.light, least);
        }
        // Nobody knows who told what comes from a file.
        assert_eq!(says(5.0, NOBODY).before(&[0, 7]).light, 5.0);
        // One that is far away counts until somebody nearer says something, however bright it is there.
        let mut end = Heard::NOTHING;
        for (light, apart, counts) in [(40.0, 5, 40.0), (20.0, 5, 20.0), (90.0, 2, 90.0), (10.0, 5, 90.0), (70.0, 2, 70.0), (95.0, 1, 95.0)] {
            end.hear(Heard { apart, ..says(light, 3) });
            assert_eq!(end.light, counts);
        }
        assert_eq!([tells_to(32, true), tells_to(192, true), tells_to(96, false), tells_to(1536, false), tells_to(30_000, true)], [8, 8, 5, 3, 3]);
    }

    #[test]
    fn a_view_waits_for_the_walls_beside_it_and_for_nobody_else() {
        use InSight::{Begins, Beside, Done, GoesOn, GoesOnWithIt};
        let go = |mut now: InSight, says: &[(bool, bool)]| -> Vec<InSight> {
            let next = |(begins, beside): &(bool, bool)| {
                now = now.next(*begins, *beside, 200);
                now
            };
            says.iter().map(next).collect()
        };
        // A room behind a window, whose walls beside the window are found by those in view.
        let (waits, goes) = ((true, true), (false, true));
        assert_eq!(go(Begins, &[waits, goes, goes, goes, (false, false), (false, false)]), [Begins, GoesOn, Beside(200), Beside(200), GoesOnWithIt, Done]);
        // All of a small room is in view, or the views show a street.
        assert_eq!(go(Begins, &[(false, false); 3]), [GoesOn, Done, Done]);
        // Behind them are more rooms than are in view.
        assert_eq!(go(Beside(0), &[goes, goes]), [GoesOnWithIt, Done]);
        // The camera goes somewhere else.
        assert_eq!(go(Done, &[waits, goes]), [Begins, GoesOn]);
        assert_eq!(GoesOn.next(false, true, 3), Beside(GROUP as usize));
    }

    /// Probes in a row that see this many on each side of them, with their own light and what is found in so many rounds.
    fn room(own: &[f32], far: usize, back: f32, rounds: usize) -> (Vec<Ahead>, Vec<f32>) {
        let sees = |at: usize| (at.saturating_sub(far)..(at + far + 1).min(own.len())).filter(move |other| *other != at).map(|other| other as u32);
        let mut light = own.to_vec();
        for _ in 0..rounds {
            let mean = |at: usize| sees(at).map(|other| light[other as usize]).sum::<f32>() / sees(at).count() as f32;
            light = (0..own.len()).map(|at| own[at] + back * mean(at)).collect();
        }
        let row = |at: usize| Ahead { index: at as u32, own: own[at], back, sees: sees(at).collect(), saw: 0.0 };
        ((0..own.len()).map(row).collect(), light)
    }

    #[test]
    fn the_first_round_says_how_bright_a_room_will_be() {
        // Two of twenty stand at a window, and what falls in there comes back from the walls.
        let mut own = [1.0; 20];
        own[..2].fill(100.0);
        for back in [0.2, 0.5, 0.7] {
            let (rows, found) = room(&own, 6, back, 60);
            let mut light = vec![0.0; 20];
            send_on(&rows, &mut light);
            for (light, found) in light.iter().zip(&found) {
                assert!((0.8..1.001).contains(&(light / found)), "{light} of {found} with {back}");
            }
        }
        // Whoever was drawn once more has a part of it already, and misses less.
        let (mut rows, found) = room(&own, 6, 0.5, 60);
        let (_, second) = room(&own, 6, 0.5, 1);
        for row in &mut rows {
            (row.own, row.saw) = (second[row.index as usize], row.sees.iter().map(|other| own[*other as usize]).sum());
        }
        let mut light = vec![0.0; 20];
        send_on(&rows, &mut light);
        for (light, found) in light.iter().zip(&found) {
            assert!((light / found - 1.0).abs() < 0.02, "{light} of {found}");
        }
    }

    #[test]
    fn a_cellar_stays_dark_below_a_bright_hall() {
        // Ten in the hall and ten in the cellar. One of those sees one of the others through the stairs.
        let sees = |at: u32| -> Vec<u32> {
            let own = if at < 10 { 0..10 } else { 10..20 };
            own.filter(|other| *other != at).chain((at == 10).then_some(9)).collect()
        };
        let row = |at: u32| Ahead { index: at, own: if at < 10 { 1000.0 } else { 0.0 }, back: 0.5, sees: sees(at), saw: 0.0 };
        let rows: Vec<_> = (0..20).map(row).collect();
        let mut light = vec![0.0; 20];
        send_on(&rows, &mut light);
        assert!(light[..10].iter().all(|light| (1900.0..2001.0).contains(light)), "{light:?}");
        assert!(light[11..].iter().all(|light| *light < 20.0) && light[10] < 150.0, "{light:?}");
        // One that sees nobody has its own light, and light that has gone since takes nothing away.
        let alone = [Ahead { index: 0, own: 7.0, back: 0.5, sees: vec![], saw: 0.0 }, Ahead { index: 1, own: 5.0, back: 0.5, sees: vec![0], saw: 90.0 }];
        send_on(&alone, &mut light);
        assert_eq!(light[..2], [7.0, 5.0]);
    }

    #[test]
    fn a_probe_leaves_a_wall_or_is_switched_off() {
        // In the middle of a wall of 25 cm.
        assert_eq!(judge(&around(1.0, 0.125, 9.0), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::X * 0.325));
        // Too deep to get out with much room, and then too deep to get out at all.
        assert_eq!(judge(&around(1.0, 0.36, 9.0), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::X * (0.36 + 0.2 * 0.25)));
        assert_eq!(judge(&around(1.0, 0.45, 9.0), Vec3::ZERO, 1.0, true), Verdict::Off);
        assert_eq!(judge(&around(1.0, 0.1, 9.0), Vec3::ZERO, 1.0, false), Verdict::Off);
        // A quarter may be the back of something small.
        assert_eq!(judge(&around(0.2, 0.1, 9.0), Vec3::ZERO, 1.0, true), Verdict::Stays);
        // Too near to the floor.
        assert_eq!(judge(&around(0.0, 9.0, 0.05), Vec3::ZERO, 1.0, true), Verdict::Moves(Vec3::Y * 0.15));
        assert_eq!(judge(&around(0.0, 9.0, 0.05), Vec3::ZERO, 1.0, false), Verdict::Stays);
        assert_eq!(judge(&around(0.0, 9.0, 0.01), Vec3::ZERO, 1.0, false), Verdict::Off);
    }

    #[test]
    fn a_page_missed_elsewhere_makes_no_probe_look_again() {
        let clean = Answer { around: around(0.0, 9.0, 9.0), coarse: false, unsure: false, spans: false };
        assert!(!clean.looks_again(false, true));
        // Beside one that missed a page, and in frames of which only the last is known.
        let beside = Answer { unsure: true, ..clean };
        let spans = Answer { spans: true, ..clean };
        assert!(beside.looks_again(false, true) && !beside.looks_again(true, true));
        assert!(spans.looks_again(false, true) && !spans.looks_again(false, false) && !spans.looks_again(true, true));
        let coarse = Answer { coarse: true, ..clean };
        assert!(coarse.looks_again(false, true) && coarse.looks_again(true, true));
    }

    #[test]
    fn those_by_the_camera_have_each_round_and_all_others_a_turn() {
        let probes = || (0..1000u32).map(|index| (index.abs_diff(300) as f32, index)).collect::<Vec<_>>();
        let (mut drawn, mut turn) = (vec![0; 1000], 0);
        for _ in 0..12 {
            let others = others_of_a_turn(&mut probes(), &mut turn);
            assert!((480..=520).contains(&(1000 - others.len())), "{}", others.len());
            (0..1000u32).filter(|index| !others.contains(index)).for_each(|index| drawn[index as usize] += 1);
        }
        assert!(drawn[180..420].iter().all(|times| *times == 12) && drawn[430..].iter().all(|times| *times == 4), "{drawn:?}");
        assert!(others_of_a_turn(&mut probes()[..60], &mut turn).is_empty(), "few need no turns");
    }

    /// Probes in a row along the view, with the camera in the middle, and the rounds that each has left.
    struct Row {
        left: Vec<u8>,
        near: NearFirst,
        holds: std::ops::Range<u32>,
    }
    impl Row {
        const EACH: usize = GROUP as usize;
        /// Draws a round, and gives those that were in it.
        fn round(&mut self, is_unsettled: impl Fn(u32) -> bool) -> Vec<u32> {
            let is_due = |index: &u32| self.left[*index as usize] > 0;
            let all: Vec<u32> = (0..self.left.len() as u32).filter(is_due).collect();
            let each = |index: &u32| Due {
                index: *index,
                more: self.left[*index as usize] - 1,
                unsettled: is_unsettled(*index),
                holds: self.holds.contains(index),
                covered: *index == 499,
                away: away_from(Vec3::ZERO, Vec3::NEG_Z, Vec3::Z * (*index as f32 - 500.0)),
            };
            let mut due: Vec<_> = all.iter().map(each).collect();
            for index in self.near.lift(&mut due, Self::EACH) {
                self.left[index as usize] += 1;
            }
            let others = self.near.others(&mut due, Self::EACH);
            let drawn: Vec<u32> = all.into_iter().filter(|index| !others.contains(index)).collect();
            drawn.iter().for_each(|index| self.left[*index as usize] -= 1);
            drawn
        }
    }

    #[test]
    fn those_near_the_camera_get_on_first_and_the_last_round_is_for_all() {
        let mut row = Row { left: vec![3; 1000], near: NearFirst::default(), holds: 0..0 };
        let (mut ended, mut rounds) = (vec![0; 1000], 0);
        while row.left.iter().any(|left| *left > 0) {
            rounds += 1;
            let last = row.left.iter().all(|left| *left == 1);
            let drawn = row.round(|_| false);
            assert!(drawn.len() <= Row::EACH || drawn.len() == 1000 && last, "{}", drawn.len());
            for index in drawn.into_iter().map(|index| index as usize).filter(|index| row.left[*index] == 1) {
                ended[index] = rounds;
            }
        }
        // Two rounds for each group, and one for all.
        assert_eq!(rounds, 1000usize.div_ceil(Row::EACH) * 2 + 1);
        assert_eq!((ended[498], ended[440], ended[520]), (2, 2, 2), "near the camera");
        assert!(ended[400] < ended[600], "what is in front goes first");
        assert_eq!(ended[499], ended.iter().copied().max().unwrap(), "nobody sees the light of a covered one");
        assert!(NearFirst::default().others(&mut [], Row::EACH).is_empty());
    }

    #[test]
    fn nobody_waits_for_probes_that_begin_again_and_again() {
        let beside_a_door = 400..500;
        let mut row = Row { left: vec![4; 1000], near: NearFirst::default(), holds: 0..0 };
        for round in 0..100 {
            if round % 3 == 0 {
                row.left[beside_a_door.clone()].fill(4);
            }
            row.round(|_| false);
        }
        let waits = (0..1000).filter(|index| !beside_a_door.contains(index) && row.left[*index] > 0).count();
        assert_eq!(waits, 0, "of 900");
    }

    #[test]
    fn the_nearest_get_more_rounds_before_the_others() {
        // As after a start. The first ones have had three rounds by then, and all others one.
        let mut left = vec![3; 1000];
        left[400..600].fill(1);
        let mut row = Row { left: left.clone(), near: NearFirst { small: None, extra: NEAR_ROUNDS }, holds: 0..0 };
        for _ in 0..NEAR_ROUNDS {
            let drawn = row.round(|_| true);
            assert!(drawn.contains(&498) && drawn.len() == Row::EACH, "{}", drawn.len());
        }
        let drawn = row.round(|_| true);
        assert!(!drawn.contains(&498) && row.left[498] == 1, "no more than that, and its last round is still to come");

        let mut row = Row { left: left.clone(), near: NearFirst { small: None, extra: NEAR_ROUNDS }, holds: 0..0 };
        assert!(!row.round(|_| false).contains(&498), "with all of their light they need none");
        assert_eq!(row.near.extra, 0);

        // The end of a long room is far away and in full view. What only shows an estimate there comes before any extra round.
        let mut row = Row { left, near: NearFirst { small: None, extra: NEAR_ROUNDS }, holds: 0..96 };
        let drawn = row.round(|_| true);
        assert!((0..96).all(|index| drawn.contains(&index)) && !drawn.contains(&498) && row.near.extra == NEAR_ROUNDS, "{drawn:?}");
        row.holds = 0..0;
        assert!(row.round(|_| true).contains(&498), "and then the nearest get theirs");
    }

    #[test]
    fn only_light_that_changes_for_long_never_rests() {
        assert!(!never_rests(0, 100) && never_rests(0, 200) && never_rests(60, 260));
        // A lamp that was dimmed for a second and stays so.
        assert!((0..400).all(|frame| !never_rests(frame, 60 + frame)));
    }

    #[test]
    fn a_flame_is_no_other_light() {
        let lamp = GpuLight { position: [1.0, 2.0, 3.0], range: 8.0, color: [900.0, 500.0, 200.0], ..Zeroable::zeroed() };
        let like = |color: f32, x: f32| GpuLight { color: lamp.color.map(|c| c * color), position: [1.0 + x, 2.0, 3.0], ..lamp };
        assert!(only_flickers(&[lamp, lamp], &[like(1.3, 0.05), like(0.7, -0.05)]));
        for other in [like(0.0, 0.0), like(2.5, 0.0), like(1.0, 0.3), GpuLight { range: 9.0, ..lamp }] {
            assert!(!only_flickers(&[lamp, lamp], &[lamp, other]), "{other:?}");
        }
        assert!(!only_flickers(&[lamp], &[lamp, lamp]));
        let mut now = [like(1.4, 0.1), like(3.0, 0.0), like(1.2, 5.0)];
        as_they_were(&mut now, &[lamp, like(1.0, 5.0)]);
        assert_eq!(now, [lamp, like(3.0, 0.0), like(1.0, 5.0)]);
    }

    #[test]
    fn a_probe_goes_on_where_it_was() {
        let answer = Answer { around: around(0.1, 2.0, 3.0), coarse: false, unsure: true, spans: false };
        let probe = Probe {
            grid: 2,
            waits: true,
            inside: false,
            looks: true,
            waited: 3,
            left: 2,
            moves: 1,
            counts: false,
            asked: true,
            outdated: false,
            answer: Some(answer),
            lit: true,
            holds: true,
            gone: true,
            once: true,
            at: Vec3::new(0.1, 0.2, 0.3),
            light: [5.0, 90.0, 0.0, 1.0],
            change: [0.5, 0.0, 0.0, 2.0],
            misses: 0.0,
            white: 0.0,
            number: 0,
            color: Vec3::ZERO,
            guess: 40.0,
            shows: 40.0,
            told: true,
            in_room: true,
            hears: Heard { light: 40.0 / (std::f32::consts::PI * GUESS), by: NOBODY, closed: CLOSED, apart: TELLS },
            doubts: true,
            skips: false,
            first: false,
            jumped: false,
            passed: false,
            since: None,
            again: 0,
        };
        let again = |probe: &Probe| {
            format!("{:?}", Probe::at_progress(2, &probe.progress(probe.answer.map_or(UNKNOWN, |answer| answer.around.far))))
        };
        assert_eq!(again(&probe), format!("{probe:?}"));
        let answer = Answer { coarse: true, unsure: false, spans: true, ..answer };
        let other = Probe { waits: false, looks: false, counts: true, answer: Some(answer), lit: false, holds: false, gone: false, once: false, ..probe };
        assert_eq!(again(&other), format!("{other:?}"));
        // One that had its first light when the program ended goes on showing the estimate until it is drawn once more. One that won't be
        // drawn again has nothing better to show than its light.
        let first = Probe { looks: false, counts: true, left: ROUNDS - 1, answer: None, asked: false, gone: false, ..probe };
        assert_eq!(again(&first), format!("{first:?}"));
        let last = Probe { left: 0, ..first };
        assert_eq!(again(&last), format!("{:?}", Probe { holds: false, ..last }));
        // Nobody knows how much a probe misses before its round is over.
        let comes_in = [first, last, Probe { holds: false, ..first }, Probe { lit: false, holds: false, ..first }].map(|probe| probe.comes_in_to());
        assert_eq!(comes_in, [HALF_IN, HALF_IN, 1.0, HALF_IN]);
        // The GPU tells a place in a room from one that may see the sky by its number.
        assert_eq!([first, Probe { in_room: false, ..first }].map(|probe| probe.estimate()), [IN_ROOM + 40.0, 40.0]);
        // Nobody will ever get an answer that was on its way when the program ended, so it is drawn again.
        let waits = Probe { answer: None, ..probe };
        assert_eq!(again(&waits), format!("{:?}", Probe { asked: false, ..waits }));
        // And so is one whose answer is about things that have gone since.
        let outdated = Probe { outdated: true, ..probe };
        assert_eq!(again(&outdated), format!("{:?}", Probe { asked: false, answer: None, ..probe }));
    }

    #[test]
    fn a_darker_picture_is_no_reason_to_draw_probes_again() {
        let world = GpuEnvironment { sky_intensity: 2.0, ..Default::default() };
        let looks = GpuEnvironment { exposure_bias: 1.0, tone_map: 2, fog_density: 0.1, ..world };
        assert_eq!(light_of(&looks), light_of(&world));
        assert_ne!(light_of(&GpuEnvironment { sky_intensity: 1.0, ..world }), light_of(&world));
        // The faces are lit by the light of other probes.
        assert_eq!(Held::by(&world).fixed(&world).gi_mode, crate::GiMode::Probes as u32);
    }
}
