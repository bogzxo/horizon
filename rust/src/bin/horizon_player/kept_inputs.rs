//! What was pressed in a game, kept in a file so that the game can be played again when its program has ended:
//! `--keep-inputs FILE` writes it, and `--play-inputs FILE` plays it.
//!
//! The file has a line of JSON for each tick in which something changed, and one a second otherwise. Each is written at once,
//! because nobody knows which one is the last. What somebody types into a field that hides it isn't in there.
//!
//! A game goes the same way again as far as its scripts have it from the input and from chance. When a `thread func` was done, and a
//! saved game that was loaded, are not in the file.

use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    path::Path,
};

use horizon::{gameplay::TickInput, hidl::Value, ui::layout_script::Said};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// Hours of play. What comes afterwards isn't kept, and the last line says so.
const LIMIT: usize = 32 << 20;
/// Ticks after which there is a line in any case, so that the file says how far the game came.
const AT_LEAST_EVERY: u64 = 60;

type Action = (String, f32, bool, bool);

/// The first line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Head {
    /// What chance began with.
    pub seed: i64,
    pub scene: String,
    /// The entity that whoever plays began at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Line {
    tick: u64,
    /// The actions that aren't as in the tick before: how far, whether held, and whether pressed in this tick.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    actions: Vec<Action>,
    /// `actions` has all of them, and whatever was before is over.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    all: bool,
    /// What was used in the layouts, and what it says since then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    said: Vec<(String, Json)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    button: Option<String>,
    /// The window went to full screen or came back, and is like that from now on.
    #[serde(skip_serializing_if = "Option::is_none")]
    fullscreen: Option<bool>,
    /// The file is full.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    full: bool,
}

pub struct Keeper {
    /// Nothing once it is full or can't be written.
    file: Option<File>,
    left: usize,
    last: Vec<Action>,
    was_fullscreen: bool,
    /// The tick that comes next if nobody goes back in time.
    next: u64,
    /// The tick of the last line.
    told: u64,
}

fn same_names(one: &[Action], other: &[Action]) -> bool {
    one.len() == other.len() && one.iter().zip(other).all(|(one, other)| one.0 == other.0)
}

/// What a layout says, without what its field hides.
fn json_of(said: &Said) -> Json {
    match &said.value {
        Some(_) if said.is_secret => Json::from(""),
        Some(Value::Bool(on)) => (*on).into(),
        Some(Value::Number(number)) => (*number).into(),
        Some(Value::String(text)) => text.as_str().into(),
        _ => Json::Null,
    }
}

fn said_of(name: String, value: Json) -> Said {
    let value = match value {
        Json::Bool(on) => Some(Value::Bool(on)),
        Json::Number(number) => number.as_f64().map(Value::Number),
        Json::String(text) => Some(Value::String(text)),
        _ => None,
    };
    Said { name, value, index: None, is_secret: false }
}

impl Keeper {
    /// Begins the file anew. The run before is no longer in it.
    pub fn create(path: &Path, head: &Head) -> std::io::Result<Self> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut file = File::create(path)?;
        let mut line = serde_json::to_vec(head)?;
        line.push(b'\n');
        file.write_all(&line)?;
        Ok(Self { file: Some(file), left: LIMIT, last: Vec::new(), was_fullscreen: false, next: 0, told: 0 })
    }

    /// Keeps what the tick after `tick` others gets.
    pub fn note(&mut self, tick: u64, input: &TickInput) {
        if self.file.is_none() {
            return;
        }
        // Whoever went back in time and plays on from there gets another future.
        let is_next = tick == self.next;
        let all = !is_next || !same_names(&input.actions, &self.last);
        let actions = match all {
            true => input.actions.clone(),
            false => input.actions.iter().zip(&self.last).filter(|(now, before)| now != before).map(|(now, _)| now.clone()).collect(),
        };
        self.next = tick + 1;
        let fullscreen = (all || input.fullscreen != self.was_fullscreen).then_some(input.fullscreen);
        self.was_fullscreen = input.fullscreen;
        if !all && fullscreen.is_none() && actions.is_empty() && input.said.is_empty() && input.button.is_none() && tick < self.told + AT_LEAST_EVERY {
            return;
        }
        if all || !actions.is_empty() {
            self.last.clone_from(&input.actions);
        }
        let said = input.said.iter().map(|said| (said.name.clone(), json_of(said))).collect();
        self.told = tick;
        self.write(&Line { tick, actions, all, said, button: input.button.clone(), fullscreen, full: false });
    }

    fn write(&mut self, line: &Line) {
        let Some(file) = &mut self.file else { return };
        let Ok(mut text) = serde_json::to_vec(line) else { return };
        text.push(b'\n');
        let is_full = text.len() > self.left;
        if is_full {
            text = format!("{{\"tick\":{},\"full\":true}}\n", line.tick).into_bytes();
        }
        self.left = self.left.saturating_sub(text.len());
        let written = file.write_all(&text);
        if let Err(why) = &written {
            eprintln!("horizon-player: input recording stopped: {why}");
        }
        if is_full || written.is_err() {
            self.file = None;
        }
    }
}

/// A run that was kept, as somebody who plays it again.
pub struct Kept {
    pub head: Head,
    lines: VecDeque<Line>,
    now: Vec<Action>,
    is_fullscreen: bool,
    /// The first tick that nothing is known of any more.
    end: u64,
}

impl Kept {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|why| format!("{}: {why}", path.display()))?;
        Self::of(&text).ok_or_else(|| format!("{} isn't an input recording", path.display()))
    }

    fn of(text: &str) -> Option<Self> {
        let mut all = text.lines();
        let head = serde_json::from_str(all.next()?).ok()?;
        let mut lines: VecDeque<Line> = VecDeque::new();
        // The last line may have been cut off with the program that wrote it.
        for line in all.map_while(|line| serde_json::from_str::<Line>(line).ok()) {
            while lines.back().is_some_and(|before| before.tick >= line.tick) {
                lines.pop_back();
            }
            lines.push_back(line);
        }
        let end = match lines.back() {
            Some(last) if last.full => last.tick,
            Some(last) => last.tick + AT_LEAST_EVERY,
            None => AT_LEAST_EVERY,
        };
        Some(Self { head, lines, now: Vec::new(), is_fullscreen: false, end })
    }

    /// What was pressed in the tick after `tick` others. Nothing when the run was over by then.
    pub fn next(&mut self, tick: u64) -> Option<TickInput> {
        if tick >= self.end {
            return None;
        }
        let mut input = TickInput::default();
        while self.lines.front().is_some_and(|line| line.tick <= tick) {
            let line = self.lines.pop_front()?;
            self.is_fullscreen = line.fullscreen.unwrap_or(self.is_fullscreen);
            if line.all {
                self.now = line.actions;
            } else {
                for action in line.actions {
                    match self.now.iter_mut().find(|now| now.0 == action.0) {
                        Some(now) => *now = action,
                        None => self.now.push(action),
                    }
                }
            }
            if line.tick == tick {
                input.said = line.said.into_iter().map(|(name, value)| said_of(name, value)).collect();
                input.button = line.button;
            }
        }
        input.actions.clone_from(&self.now);
        input.fullscreen = self.is_fullscreen;
        Some(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> Head {
        Head { seed: 7, scene: "scenes/Main.scene.hor".into(), from: None }
    }

    fn walks(axis: f32, is_new: bool) -> TickInput {
        TickInput::default().with("move_x", axis, axis != 0.0, is_new).with("jump", 0.0, false, false)
    }

    /// Writes a run into a file and gives what is in it.
    fn kept(inputs: impl IntoIterator<Item = (u64, TickInput)>) -> (String, Kept) {
        let folder = std::env::temp_dir().join(format!("horizon-kept-{}-{:?}", std::process::id(), std::thread::current().id()));
        let path = folder.join("hidden").join("last_run.inputs");
        let mut keeper = Keeper::create(&path, &head()).expect("a file");
        for (tick, input) in inputs {
            keeper.note(tick, &input);
        }
        let text = std::fs::read_to_string(&path).expect("written at once");
        let kept = Kept::read(&path).expect("readable");
        std::fs::remove_dir_all(&folder).expect("gone");
        (text, kept)
    }

    #[test]
    fn a_run_is_played_again_as_it_was() {
        let mut run: Vec<TickInput> = (0..200).map(|tick| if (10..150).contains(&tick) { walks(0.7, tick == 10) } else { walks(0.0, false) }).collect();
        run[30].said = vec![Said { name: "play".into(), value: None, index: None, is_secret: false }, Said { name: "volume".into(), value: Some(Value::Number(0.25)), index: None, is_secret: false }];
        run[31].button = Some("Space".into());
        run[70..90].iter_mut().for_each(|input| input.fullscreen = true);
        let (text, mut kept) = kept(run.iter().cloned().enumerate().map(|(tick, input)| (tick as u64, input)));
        assert_eq!(kept.head, head());
        assert!(text.lines().count() < 16, "only what changes is written:\n{text}");
        for (tick, input) in run.iter().enumerate() {
            assert_eq!(kept.next(tick as u64).as_ref(), Some(input), "tick {tick}");
        }
        assert!(kept.next(400).is_none(), "whoever plays on is somebody else");
    }

    #[test]
    fn who_goes_back_in_time_gets_another_future() {
        let first = (0..100).map(|tick| (tick, walks(1.0, tick == 0)));
        let second = (40..60).map(|tick| (tick, walks(-1.0, tick == 40)));
        let (_, mut kept) = kept(first.chain(second));
        let axis = |kept: &mut Kept, tick| kept.next(tick).map(|input| input.actions[0].1);
        assert_eq!((axis(&mut kept, 39), axis(&mut kept, 40), axis(&mut kept, 59)), (Some(1.0), Some(-1.0), Some(-1.0)));
    }

    #[test]
    fn hidden_text_is_not_kept() {
        let typed = |text: &str, is_secret| Said { name: "typed".into(), value: Some(Value::String(text.into())), index: None, is_secret };
        let input = TickInput { said: vec![typed("open sesame", true), typed("Ada", false)], ..TickInput::default() };
        let (text, mut kept) = kept([(0, input)]);
        assert!(!text.contains("sesame") && text.contains("Ada"), "{text}");
        assert_eq!(kept.next(0).expect("a tick").said.len(), 2);
    }

    #[test]
    fn a_file_has_an_end() {
        let folder = std::env::temp_dir().join(format!("horizon-kept-full-{}", std::process::id()));
        let path = folder.join("last_run.inputs");
        let mut keeper = Keeper::create(&path, &head()).expect("a file");
        keeper.left = 200;
        for tick in 0..100 {
            keeper.note(tick, &walks(tick as f32, true));
        }
        let text = std::fs::read_to_string(&path).expect("a file");
        assert!(text.len() < 400 && text.ends_with("\"full\":true}\n"), "{text}");
        let mut kept = Kept::of(&(text + "{\"tick\":99,\"act")).expect("a line that was cut off changes nothing");
        assert!(kept.next(0).is_some() && kept.next(99).is_none());
        std::fs::remove_dir_all(&folder).expect("gone");
    }
}
