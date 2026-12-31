//! How far a 3D scene is that is loading, as one share that never goes back, and what is being done.
//!
//! The work has steps that run side by side: shaders compile while models are read. Each has a weight, the seconds it takes, and says
//! itself how much of it is done. The share grows by what was done since the last look, measured against all that is still to do, so it
//! can neither go back when a script asks for more nor be through before the last step is. The weights are those of the last start of the
//! same game, or measured ones for a first and for any other start, and a step that is slower or faster than that gets its own as it goes.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::sunrise::Says;
use crate::core::diagnostics::StartupTrace;

/// The steps, in the order in which they are told while several are under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Models,
    Shapes,
    Textures,
    /// The cells of a landscape around the camera.
    Landscape,
    Shaders,
    Geometry,
    Lighting,
    /// The frames that show that nothing is missing. It ends with the loading screen, so that one never stands at its end.
    Frame,
}

const STEPS: [Step; 8] = [Step::Models, Step::Shapes, Step::Textures, Step::Landscape, Step::Shaders, Step::Geometry, Step::Lighting, Step::Frame];
type Seconds = [f32; STEPS.len()];

/// The seconds of each step at a first start, with nothing compiled or cooked, and at any other one. A small room on an RTX 3060.
const FIRST: Seconds = [1.5, 0.2, 0.5, 2.0, 8.0, 0.4, 7.0, 0.2];
const LATER: Seconds = [0.3, 0.1, 0.2, 2.0, 1.0, 0.3, 0.5, 0.2];
/// How many pipelines a first scene needs, before a start has counted them.
const PIPELINES: u32 = 115;
/// How many with the viewport of an editor, which has more of its own and those of every kind of scene.
const PIPELINES_OF_VIEW: u32 = 163;

/// What there is to say about a scene that loads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Seen {
    /// Models that are still to come, and how much work those and all of them are.
    pub models: usize,
    pub work: [f32; 2],
    /// Whether models are cooked and not only read.
    pub cooks: bool,
    /// A source model has reported progress beyond the cache lookup.
    pub building: bool,
    /// Models whose collision shapes are still to come.
    pub shapes: usize,
    pub textures: usize,
    /// Whether a landscape has nothing around the camera yet.
    pub landscape: bool,
    /// How many pipelines the program has compiled so far, 0 if nobody knows.
    pub compiled: u32,
    /// Whether the renderer has drawn the scene.
    pub drawn: bool,
    /// Whether something was missing in its last frame because its pipelines are still being made.
    pub makes: bool,
    /// How many pages of geometry it holds and how many it lacks.
    pub pages: [u32; 2],
    /// How much of the light that is waited for is there, from 0 to 1.
    pub light: f32,
}

/// How far a step is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// There is nothing to do, as far as anybody knows by now.
    Nothing,
    /// It can't begin yet.
    Ahead,
    At(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Part {
    /// How many seconds it was expected to take, and how many it takes at the pace that it has.
    expected: f32,
    weight: f32,
    done: f32,
    is_wanted: bool,
    /// For how many seconds it has run, and for how many of them it was the one that was told.
    runs: f32,
    told: f32,
}

/// What a start leaves for the next one of the same game.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kept {
    starts: u32,
    pipelines: u32,
    /// How long each step was the one that all waited for. Of a first start this says nothing about the next one.
    seconds: Seconds,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Progress {
    parts: [Part; STEPS.len()],
    /// How much is done, and what is shown of it, which follows within a moment.
    share: f32,
    shown: f32,
    seen: Seen,
    /// The most models, shapes, textures and pages there were to come at once.
    most: [u32; 4],
    has_landscape: bool,
    /// How many pipelines were compiled before, and how many are expected. `None` once the program has a renderer, which has most of
    /// them then.
    before: u32,
    expected: Option<u32>,
    /// Where its times are kept.
    key: Option<String>,
    kept: Option<Kept>,
}

/// Whether this program has drawn anything in 3D.
static HAS_RENDERER: AtomicBool = AtomicBool::new(false);
static FOLDER: OnceLock<PathBuf> = OnceLock::new();

/// From here on the times of each start are kept in this folder. Only the first call of a program counts.
pub(crate) fn keep_in(folder: PathBuf) {
    _ = FOLDER.set(folder);
}

impl Progress {
    /// `whose` names the game or the program, whose last start says how long this one takes. `compiled` is how many pipelines there are.
    pub fn new(whose: &str, compiled: u32) -> Self {
        if HAS_RENDERER.load(Ordering::Relaxed) {
            return Self::with(None, None, LATER, compiled);
        }
        let key = key_of(whose);
        let kept = Kept::read(&key);
        let weights = kept.map_or(FIRST, |kept| if kept.starts > 1 { kept.seconds.map(|seconds| seconds.max(0.05)) } else { LATER });
        let expected = kept.map_or(PIPELINES, |kept| kept.pipelines);
        Self { expected: Some(expected), key: Some(key), ..Self::with(None, kept, weights, 0) }
    }

    /// For a viewport, which shows the scene as soon as the renderer has drawn it.
    pub fn for_view(compiled: u32) -> Self {
        let mut progress = Self::new("viewport", compiled);
        if progress.expected.is_some() && progress.kept.is_none() {
            progress.expected = Some(PIPELINES_OF_VIEW);
        }
        for step in [Step::Geometry, Step::Lighting] {
            progress.parts[step as usize] = Part::default();
        }
        progress
    }

    fn with(expected: Option<u32>, kept: Option<Kept>, weights: Seconds, before: u32) -> Self {
        let parts = weights.map(|weight| Part { expected: weight, weight, ..Part::default() });
        Self { parts, share: 0.0, shown: 0.0, seen: Seen::default(), most: [0; 4], has_landscape: false, before, expected, key: None, kept }
    }

    fn way(&self, step: Step) -> Way {
        let (seen, [models, shapes, textures, pages]) = (&self.seen, self.most);
        let of = |left: u32, most: u32| if most == 0 { Way::Nothing } else { Way::At(1.0 - left as f32 / most as f32) };
        match step {
            Step::Models if models == 0 => Way::Nothing,
            Step::Models if seen.models == 0 => Way::At(1.0),
            // A few large ones can be most of the work.
            Step::Models => Way::At(if seen.work[1] > 0.0 { (1.0 - seen.work[0] / seen.work[1]).min(0.99) } else { 0.0 }),
            Step::Shapes => of(seen.shapes as u32, shapes),
            Step::Textures => of(seen.textures as u32, textures),
            Step::Landscape if !self.has_landscape => Way::Nothing,
            // Nothing of it is planned before its models are there.
            Step::Landscape if seen.landscape && seen.models > 0 => Way::Ahead,
            Step::Landscape => Way::At(if seen.landscape { 0.0 } else { 1.0 }),
            Step::Shaders if seen.drawn && !seen.makes => Way::At(1.0),
            Step::Shaders => Way::At(self.expected.map_or(0.0, |all| (seen.compiled as f32 / all.max(1) as f32).min(0.98))),
            Step::Geometry | Step::Lighting if !seen.drawn => Way::Ahead,
            Step::Geometry => of(seen.pages[1], pages),
            Step::Lighting => Way::At(seen.light),
            Step::Frame => Way::Ahead,
        }
    }

    /// Goes on by `elapsed` seconds.
    pub fn next(&mut self, seen: Seen, elapsed: f32) {
        /// What was expected of a step counts as much as so large a share of it that is done. Cooking can take a hundred times as
        /// long as reading, and by the time a tenth of it is done the line would be near its end.
        const EXPECTED: f32 = 0.05;
        /// Before so many seconds nothing is known of its pace.
        const SETTLES: f32 = 0.5;
        /// The line follows in about so many seconds.
        const FOLLOWS: f32 = 0.12;
        if seen.drawn {
            HAS_RENDERER.store(true, Ordering::Relaxed);
        }
        let pages = if seen.drawn { seen.pages[0] + seen.pages[1] } else { 0 };
        let now = [seen.models as u32, seen.shapes as u32, seen.textures as u32, pages];
        self.most = std::array::from_fn(|i| self.most[i].max(now[i]));
        self.has_landscape |= seen.landscape;
        if seen.building && !self.seen.building {
            crate::core::log_info!("[Startup] Preparing models for first use. The engine caches them for later runs.");
        }
        self.seen = Seen { building: seen.building || self.seen.building, ..seen };
        let ways = STEPS.map(|step| self.way(step));
        let (mut moved, mut left) = (0.0, 0.0);
        for (part, way) in self.parts.iter_mut().zip(ways) {
            part.is_wanted = way != Way::Nothing;
            let done = if let Way::At(done) = way { done.max(part.done) } else { part.done };
            if part.is_wanted {
                moved += part.weight * (done - part.done);
                left += part.weight * (1.0 - part.done);
            }
            part.done = done;
        }
        if moved > 0.0 {
            self.share += (1.0 - self.share) * moved / left;
        }
        let told = self.told();
        for (i, (part, way)) in self.parts.iter_mut().zip(ways).enumerate() {
            if i == told {
                part.told += elapsed;
            }
            if matches!(way, Way::At(_)) && part.done < 1.0 {
                part.runs += elapsed;
                if part.runs >= SETTLES {
                    part.weight = (EXPECTED * part.expected + part.runs) / (EXPECTED + part.done);
                }
            }
        }
        let before = self.shown;
        self.shown += (self.share - self.shown) * (1.0 - (-elapsed / FOLLOWS).exp());
        if (self.shown * 20.0) as u32 > (before * 20.0) as u32 && StartupTrace::is_on() {
            crate::core::log_info!("[Startup] loading screen at {:.0} % ({})", self.shown * 100.0, self.says().whole());
        }
    }

    /// The step that is told, the first one that isn't through.
    fn told(&self) -> usize {
        self.parts.iter().position(|part| part.is_wanted && part.done < 1.0).unwrap_or(STEPS.len() - 1)
    }

    /// How much is done, from 0 and always under 1.
    pub fn share(&self) -> f32 {
        self.shown
    }

    /// Whether the renderer has drawn the scene.
    pub fn is_drawn(&self) -> bool {
        self.seen.drawn
    }

    /// About how many seconds are left.
    pub fn seconds_left(&self) -> f32 {
        self.parts.iter().filter(|part| part.is_wanted).map(|part| part.weight * (1.0 - part.done)).sum()
    }

    pub fn says(&self) -> Says {
        let told = self.told();
        let percent = |share: f32| format!("{} %", (share * 100.0) as u32);
        let of = |left: u32, most: u32| format!("{} of {most}", most - left.min(most));
        let (seen, [models, shapes, textures, pages]) = (&self.seen, self.most);
        let (step, numbers) = match STEPS[told] {
            Step::Models if seen.building => ("Preparing models for first use", percent(self.parts[told].done)),
            Step::Models if seen.cooks => ("Cooking models", percent(self.parts[told].done)),
            Step::Models => ("Loading models", of(seen.models as u32, models)),
            Step::Shapes => ("Building collision shapes", of(seen.shapes as u32, shapes)),
            Step::Textures => ("Loading textures", of(seen.textures as u32, textures)),
            Step::Landscape => ("Loading landscape", String::new()),
            Step::Shaders => match self.expected {
                // Where there are more than ever before nobody knows how many it will be.
                Some(all) if seen.compiled > all => ("Compiling shaders", seen.compiled.to_string()),
                Some(all) if seen.compiled > 0 => ("Compiling shaders", format!("{} of {all}", seen.compiled)),
                None if seen.compiled == self.before && !seen.makes => ("Rendering first frame", String::new()),
                _ => ("Compiling shaders", String::new()),
            },
            Step::Geometry => ("Loading geometry", of(seen.pages[1], pages)),
            Step::Lighting => ("Computing lighting", percent(self.parts[told].done)),
            Step::Frame => ("Rendering first frame", String::new()),
        };
        Says { step, numbers }
    }

    /// The scene is there. What it took is kept for the next start.
    pub fn ends(&self) {
        let Some(key) = &self.key else { return };
        let before = self.kept.filter(|kept| kept.starts > 1);
        // One start on a busy computer isn't the measure of all others.
        let seconds = std::array::from_fn(|i| before.map_or(self.parts[i].told, |kept| (kept.seconds[i] + self.parts[i].told) * 0.5));
        let pipelines = if self.seen.compiled > 0 { self.seen.compiled } else { PIPELINES };
        let kept = Kept { starts: self.kept.map_or(1, |kept| kept.starts.saturating_add(1)), pipelines, seconds };
        if StartupTrace::is_on() {
            let steps: String = STEPS.iter().zip(&self.parts).map(|(step, part)| format!(" {step:?} {:.2} s, alone {:.2} s.", part.runs, part.told)).collect();
            crate::core::log_info!("[Startup] loading steps with {} pipelines:{steps}", self.seen.compiled);
        }
        kept.write(key);
    }
}

/// Each program has its own times for each of its games.
fn key_of(whose: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (std::env::current_exe().ok(), whose).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

impl Kept {
    /// Goes up when the steps or the file are other ones.
    const VERSION: u32 = 2;

    fn file(key: &str) -> Option<PathBuf> {
        Some(FOLDER.get()?.join(format!("{key}.txt")))
    }

    fn read(key: &str) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(Self::file(key)?).ok()?)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let mut whole = || words.next()?.parse::<u32>().ok();
        let (version, starts, pipelines) = (whole()?, whole()?, whole()?);
        let mut seconds = Seconds::default();
        for second in &mut seconds {
            *second = words.next()?.parse().ok().filter(|seconds: &f32| (0.0..3600.0).contains(seconds))?;
        }
        (version == Self::VERSION && starts > 0 && (1..100_000).contains(&pipelines)).then_some(Self { starts, pipelines, seconds })
    }

    fn text(&self) -> String {
        let seconds: String = self.seconds.iter().map(|seconds| format!(" {:.2}", seconds.min(3000.0))).collect();
        format!("{} {} {}{seconds}\n", Self::VERSION, self.starts, self.pipelines)
    }

    /// On a thread of its own, as the game goes on.
    fn write(self, key: &str) {
        let Some(file) = Self::file(key) else { return };
        let write = move || {
            _ = file.parent().map(std::fs::create_dir_all);
            _ = std::fs::write(file, self.text());
        };
        _ = std::thread::Builder::new().name("Times of loading".into()).spawn(write);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;

    fn first() -> Progress {
        Progress::with(Some(100), None, FIRST, 0)
    }

    /// Goes through a whole start, `at` says what is there after so many seconds, and gives the shares and the texts of each frame.
    fn through(mut progress: Progress, seconds: f32, at: impl Fn(f32) -> Seen) -> (Progress, Vec<(f32, String)>) {
        let frames = (0..(seconds / FRAME) as usize).map(|frame| {
            progress.next(at(frame as f32 * FRAME), FRAME);
            (progress.share(), progress.says().whole())
        });
        let frames: Vec<_> = frames.collect();
        assert!(frames.windows(2).all(|two| two[0].0 <= two[1].0), "it never goes back");
        assert!(frames.iter().all(|(share, _)| (0.0..1.0).contains(share)), "and never stands at its end");
        (progress, frames)
    }

    /// A start with an empty cache. Models are there after 2 seconds, 100 pipelines after 8, and light 5 seconds later.
    fn empty_cache(at: f32) -> Seen {
        let done = |from: f32, seconds: f32| ((at - from) / seconds).clamp(0.0, 1.0);
        let left = |all: f32, from: f32, seconds: f32| (all * (1.0 - done(from, seconds))).ceil() as usize;
        Seen {
            models: left(26.0, 0.1, 2.0),
            work: [50.0 * (1.0 - done(0.1, 2.0)), 50.0],
            textures: left(80.0, 0.1, 3.0),
            compiled: (100.0 * done(0.0, 8.0)) as u32,
            drawn: at > 8.0,
            pages: if at > 8.0 { [40, 0] } else { [0; 2] },
            light: done(8.0, 5.0) * 0.99,
            ..Seen::default()
        }
    }

    #[test]
    fn it_names_each_step_with_its_numbers() {
        let (_, frames) = through(first(), 13.0, empty_cache);
        let text = |seconds: f32| &*frames[(seconds / FRAME) as usize].1;
        assert_eq!([text(1.2), text(2.6), text(6.1), text(10.0)], [
            "Loading models, 14 of 26",
            "Loading textures, 66 of 80",
            "Compiling shaders, 76 of 100",
            "Computing lighting, 39 %",
        ]);
        let mut progress = first();
        let mut says = |seen: Seen| {
            progress.next(seen, 1.0);
            progress.says().whole()
        };
        assert_eq!(says(Seen { models: 3, work: [100.0; 2], cooks: true, ..Seen::default() }), "Cooking models, 0 %");
        assert_eq!(says(Seen { models: 1, work: [38.0, 100.0], cooks: true, ..Seen::default() }), "Cooking models, 62 %");
        // A script asks for more, and nothing goes back.
        assert_eq!(says(Seen { models: 2, work: [90.0, 140.0], cooks: true, ..Seen::default() }), "Cooking models, 62 %");
        assert_eq!(says(Seen { models: 1, work: [20.0, 100.0], building: true, ..Seen::default() }), "Preparing models for first use, 80 %");
        assert_eq!(says(Seen { shapes: 4, ..Seen::default() }), "Building collision shapes, 0 of 4");
        assert_eq!(says(Seen::default()), "Compiling shaders");
        // More of them than ever before.
        assert_eq!(says(Seen { compiled: 104, ..Seen::default() }), "Compiling shaders, 104");
        assert_eq!(says(Seen { drawn: true, pages: [60, 20], ..Seen::default() }), "Loading geometry, 60 of 80");
        assert_eq!(says(Seen { drawn: true, pages: [80, 0], ..Seen::default() }), "Computing lighting, 0 %");
        assert_eq!(says(Seen { drawn: true, pages: [80, 0], light: 1.0, ..Seen::default() }), "Rendering first frame");
        // An editor shows it before the last ones are there.
        let seen = Seen { drawn: true, makes: true, compiled: 60, ..Seen::default() };
        let mut early = first();
        early.next(seen, 1.0);
        assert_eq!(early.says().whole(), "Compiling shaders, 60 of 100");
        early.next(Seen { makes: false, compiled: 97, ..seen }, 1.0);
        assert_ne!(early.says().step, "Compiling shaders");
        // A later scene in the same program has its shaders already, or needs a few more.
        let mut later = Progress::with(None, None, LATER, 130);
        later.next(Seen { compiled: 130, ..Seen::default() }, 1.0);
        assert_eq!(later.says().whole(), "Rendering first frame");
        later.next(Seen { compiled: 131, ..Seen::default() }, 1.0);
        assert_eq!(later.says().whole(), "Compiling shaders");
    }

    /// The share is about as far as the time is, with an empty cache, with a filled one, and when nothing is as it was expected.
    #[test]
    fn the_share_goes_with_the_time() {
        let off = |frames: &[(f32, String)]| {
            let far = |(i, (share, _)): (usize, &(f32, String))| (share - i as f32 / frames.len() as f32).abs();
            frames.iter().enumerate().map(far).fold(0.0, f32::max)
        };
        let (_, frames) = through(first(), 13.2, empty_cache);
        assert!(off(&frames) < 0.22, "{}", off(&frames));
        // Ten times as fast, as after a first start.
        let (_, frames) = through(Progress::with(Some(100), None, LATER, 0), 1.32, |at| empty_cache(at * 10.0));
        assert!(off(&frames) < 0.16, "{}", off(&frames));
        // Four minutes of cooking for which nothing was known.
        let cooks = |at: f32| {
            let left = (1.0 - at / 240.0).max(0.0);
            Seen { models: (left > 0.0).into(), work: [left * 9e3, 9e3], cooks: true, ..empty_cache(at) }
        };
        let (progress, frames) = through(first(), 245.0, cooks);
        assert!(off(&frames) < 0.26, "{}", off(&frames));
        assert!(progress.seconds_left() < 6.0);
        let mut half = first();
        (0..120 * 60).for_each(|i| half.next(cooks(i as f32 * FRAME), FRAME));
        assert!((half.seconds_left() - 120.0).abs() < 15.0, "{}", half.seconds_left());
    }

    #[test]
    fn a_start_knows_how_long_the_last_one_took() {
        let kept = Kept { starts: 3, pipelines: 112, seconds: [0.5, 0.0, 0.25, 0.0, 1.5, 0.0, 5.0, 0.13] };
        assert_eq!(Kept::parse(&kept.text()), Some(kept));
        for wrong in ["", "2 3 112 0.5 0.0", "1 3 112 0 0 0 0 0 0 0 0", "2 0 112 0 0 0 0 0 0 0 0", "2 3 112 0 0 NaN 0 0 0 0 0", "2 3 112 0 0 -1 0 0 0 0 0"] {
            assert_eq!(Kept::parse(wrong), None, "{wrong}");
        }
        // Each second counts for the step that was told, so together they are the whole start.
        let (progress, _) = through(first(), 13.0, empty_cache);
        let told: f32 = progress.parts.iter().map(|part| part.told).sum();
        assert!((told - 13.0).abs() < 0.1, "{told}");
        assert!((progress.parts[Step::Shaders as usize].told - 5.0).abs() < 0.2, "models and textures were told for 3 seconds");
    }
}
