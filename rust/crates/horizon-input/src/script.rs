//! Portable scripted input: a list of presses to play on a virtual gamepad and the keyboard,
//! so a game can be walked through with nobody at it. For checking a menu or a level from a
//! script, for a demo that plays itself, and for reproducing a bug.
//!
//! A script is built in code or read from text, a step a line. Times are seconds since the
//! script started and anything after a hash is a comment:
//!
//! ```text
//! 2.0 tap A
//! 3.0 hold DPadRight 1.5
//! 4.0 tap key:J
//! 5.0 chord Ctrl+Shift+G
//! 8.0 quit
//! ```
//!
//! Ported from the C# `InputScript`. A [`ScriptPlayer`] plays one into an [`InputState`]
//! with the same events a real device would send (`GamepadConnected`/`GamepadState`, `Key`),
//! so everything downstream sees it exactly as it would see a person.
use crate::{GamepadInput, GamepadPoller, GamepadSnapshot, InputEvent, InputState, Key};
use std::collections::{BTreeMap, BTreeSet};

/// The environment variable that names a script file to play, as in C#.
pub const INPUT_SCRIPT_ENVIRONMENT_VARIABLE: &str = "HORIZON_INPUT_SCRIPT";

/// How long a tap holds its button, long enough for every update rate to see it.
const TAP_TIME: f64 = 0.08;
/// How long a chord's modifiers are down before its key and after it lets go.
const CHORD_LEAD: f64 = 0.05;
const KEY_PREFIX: &str = "key:";

#[derive(Debug, Clone, Copy, PartialEq)]
struct PadStep {
    from: f64,
    until: f64,
    input: GamepadInput,
}
#[derive(Debug, Clone, Copy, PartialEq)]
struct KeyStep {
    from: f64,
    until: f64,
    key: Key,
}

#[derive(Debug, Clone, PartialEq)]
struct TextStep {
    at: f64,
    text: String,
}

/// A key going down or coming up at a moment of a script.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyEdge {
    pub time: f64,
    pub key: Key,
    pub down: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputScript {
    pad_steps: Vec<PadStep>,
    key_steps: Vec<KeyStep>,
    text_steps: Vec<TextStep>,
    quit_at: Option<f64>,
    length: f64,
}

impl InputScript {
    pub fn new() -> Self {
        Self::default()
    }

    /// When the last step of the script is over, in seconds.
    pub fn length(&self) -> f64 {
        self.length
    }
    /// Whether any step is a button of the gamepad, a script of keys alone needs none.
    pub fn has_buttons(&self) -> bool {
        !self.pad_steps.is_empty()
    }
    /// Whether any step is a key of the keyboard.
    pub fn has_keys(&self) -> bool {
        !self.key_steps.is_empty()
    }
    /// Whether any step emits text input.
    pub fn has_text(&self) -> bool {
        !self.text_steps.is_empty()
    }
    pub fn is_empty(&self) -> bool {
        self.pad_steps.is_empty()
            && self.key_steps.is_empty()
            && self.text_steps.is_empty()
            && self.quit_at.is_none()
    }

    /// Presses something and lets go of it right away.
    pub fn tap(&mut self, at: f64, input: GamepadInput) -> &mut Self {
        self.hold(at, input, TAP_TIME)
    }
    /// Holds something down for a while.
    pub fn hold(&mut self, at: f64, input: GamepadInput, seconds: f64) -> &mut Self {
        if let Some((from, until)) = span(at, seconds) {
            self.pad_steps.push(PadStep { from, until, input });
            self.length = self.length.max(until);
        }
        self
    }
    /// Presses a key of the keyboard and lets go of it right away.
    pub fn tap_key(&mut self, at: f64, key: Key) -> &mut Self {
        self.hold_key(at, key, TAP_TIME)
    }
    /// Holds a key of the keyboard down for a while. Keys held over each other are held together.
    pub fn hold_key(&mut self, at: f64, key: Key, seconds: f64) -> &mut Self {
        if let Some((from, until)) = span(at, seconds) {
            self.key_steps.push(KeyStep { from, until, key });
            self.length = self.length.max(until);
        }
        self
    }
    /// Presses a shortcut: the modifiers held down, the last key tapped while they are, and
    /// the modifiers let go of after it (`Ctrl+Shift+G` is `[ControlLeft, ShiftLeft, G]`).
    pub fn chord(&mut self, at: f64, keys: &[Key]) -> &mut Self {
        let Some((last, modifiers)) = keys.split_last() else {
            return self;
        };
        for &key in modifiers {
            self.hold_key(at, key, CHORD_LEAD * 2. + TAP_TIME);
        }
        self.hold_key(at + CHORD_LEAD, *last, TAP_TIME)
    }
    /// Emits text through the normal input text path (no synthesized key presses).
    /// The text is emitted once at `at`.
    pub fn text(&mut self, at: f64, text: impl Into<String>) -> &mut Self {
        if at.is_finite() {
            let text = text.into();
            self.length = self.length.max(at);
            self.text_steps.push(TextStep { at, text });
        }
        self
    }
    /// Closes the game at a moment, which is how a script that checks something ends.
    pub fn quit(&mut self, at: f64) -> &mut Self {
        if at.is_finite() {
            self.quit_at = Some(at);
            self.length = self.length.max(at);
        }
        self
    }
    /// Whether the script wants the game closed by a moment.
    pub fn wants_quit(&self, time: f64) -> bool {
        self.quit_at.is_some_and(|at| time >= at)
    }

    /// What the gamepad of the script holds at a moment. Triggers and sticks are pushed all
    /// the way, as in a snapshot made by `GamepadSnapshot::holding`.
    pub fn snapshot_at(&self, time: f64) -> GamepadSnapshot {
        self.snapshot_where(|s| time >= s.from && time < s.until)
    }
    /// What the gamepad of the script holds at any moment in `(after, upto]`, so a tap
    /// shorter than a frame is still seen by the frame it falls in.
    pub fn snapshot_during(&self, after: f64, upto: f64) -> GamepadSnapshot {
        self.snapshot_where(|s| s.until > s.from && s.from <= upto && s.until > after)
    }
    fn snapshot_where(&self, active: impl Fn(&PadStep) -> bool) -> GamepadSnapshot {
        let mut snapshot = GamepadSnapshot::default();
        for step in self.pad_steps.iter().filter(|s| active(s)) {
            snapshot.hold(step.input);
        }
        snapshot
    }
    /// Every key the script holds at a moment.
    pub fn keys_at(&self, time: f64) -> BTreeSet<Key> {
        self.key_steps
            .iter()
            .filter(|s| time >= s.from && time < s.until)
            .map(|s| s.key)
            .collect()
    }
    /// Every key going down or coming up in `(after, upto]`, in time order and, at the same
    /// moment, releases first so a key tapped back to back stays down. A key held for less
    /// than the time between the two is down and up both.
    pub fn key_edges(&self, after: f64, upto: f64) -> Vec<KeyEdge> {
        let mut edges = Vec::new();
        for s in self.key_steps.iter().filter(|s| s.until > s.from) {
            if s.from > after && s.from <= upto {
                edges.push(KeyEdge {
                    time: s.from,
                    key: s.key,
                    down: true,
                });
            }
            if s.until > after && s.until <= upto {
                edges.push(KeyEdge {
                    time: s.until,
                    key: s.key,
                    down: false,
                });
            }
        }
        edges.sort_by(|a, b| {
            a.time
                .total_cmp(&b.time)
                .then(a.down.cmp(&b.down))
                .then(a.key.cmp(&b.key))
        });
        edges
    }

    /// Reads a script out of text. Lines that make no sense are skipped and said in the
    /// returned problems.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut script = Self::new();
        let mut problems = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("");
            let words: Vec<&str> = line.split_whitespace().collect();
            if words.is_empty() {
                continue;
            }
            let handled = if words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("text")) {
                script.read_text_line(line, &words)
            } else {
                script.read(&words)
            };
            if !handled {
                problems.push(format!(
                    "line {} is not a step: '{}'",
                    index + 1,
                    raw.trim()
                ));
            }
        }
        (script, problems)
    }

    /// Reads a script out of a file (not in the browser, which has no files to read).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(path: impl AsRef<std::path::Path>) -> std::io::Result<(Self, Vec<String>)> {
        Ok(Self::parse(&std::fs::read_to_string(path)?))
    }

    /// The script the environment asks for (`HORIZON_INPUT_SCRIPT` is the path of its file),
    /// `None` if it asks for none.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn from_environment() -> Option<std::io::Result<(Self, Vec<String>)>> {
        let path = std::env::var_os(INPUT_SCRIPT_ENVIRONMENT_VARIABLE)?;
        if path.is_empty() {
            return None;
        }
        Some(Self::load(path))
    }

    fn read_text_line(&mut self, line: &str, words: &[&str]) -> bool {
        let Some(at) = number(words[0]).filter(|_| words.len() >= 2) else {
            return false;
        };
        if !words.get(1).is_some_and(|w| w.eq_ignore_ascii_case("text")) {
            return false;
        }
        // Preserve raw rest-of-line after the `text` command token (spaces/Unicode intact).
        // Find second token ("text") in the original line.
        let mut it = line.char_indices().peekable();
        // skip leading whitespace
        while it.peek().is_some_and(|(_, c)| c.is_whitespace()) {
            it.next();
        }
        // skip first token (time)
        while it.peek().is_some_and(|(_, c)| !c.is_whitespace()) {
            it.next();
        }
        // skip whitespace between time and command
        while it.peek().is_some_and(|(_, c)| c.is_whitespace()) {
            it.next();
        }
        // skip command token ("text")
        let cmd_start = it.peek().map(|(i, _)| *i);
        while it.peek().is_some_and(|(_, c)| !c.is_whitespace()) {
            it.next();
        }
        let cmd_end = it.peek().map(|(i, _)| *i).unwrap_or(line.len());
        let Some(cs) = cmd_start else {
            return false;
        };
        let cmd = &line[cs..cmd_end];
        if !cmd.eq_ignore_ascii_case("text") {
            return false;
        }
        // Payload starts after one separator space if present; preserve the rest exactly.
        let mut payload_start = cmd_end;
        if let Some((i, c)) = it.peek().copied() {
            if c == ' ' || c == '\t' {
                payload_start = i + c.len_utf8();
            } else {
                payload_start = i;
            }
        }
        let payload = line.get(payload_start..).unwrap_or("").to_string();
        self.text(at, payload);
        true
    }

    fn read(&mut self, words: &[&str]) -> bool {
        let Some(at) = number(words[0]).filter(|_| words.len() >= 2) else {
            return false;
        };
        let kind = words[1].to_ascii_lowercase();
        match (kind.as_str(), words.get(2).copied(), words.get(3).copied()) {
            ("quit", ..) => {
                self.quit(at);
                true
            }
            ("chord", Some(written), _) => match parse_chord(written) {
                Some(keys) => {
                    self.chord(at, &keys);
                    true
                }
                None => false,
            },
            ("tap", Some(word), _) => {
                if let Some(key) = parse_key(word) {
                    self.tap_key(at, key);
                    true
                } else if let Some(input) = GamepadInput::parse(word) {
                    self.tap(at, input);
                    true
                } else {
                    false
                }
            }
            ("hold", Some(word), Some(seconds)) => {
                let Some(seconds) = number(seconds) else {
                    return false;
                };
                if let Some(key) = parse_key(word) {
                    self.hold_key(at, key, seconds);
                    true
                } else if let Some(input) = GamepadInput::parse(word) {
                    self.hold(at, input, seconds);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

fn span(at: f64, seconds: f64) -> Option<(f64, f64)> {
    (at.is_finite() && seconds.is_finite()).then(|| (at, at + seconds.max(0.)))
}

fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &text[prefix.len()..])
}

fn parse_key(word: &str) -> Option<Key> {
    key_name(strip_prefix_ignore_case(word, KEY_PREFIX)?)
}

/// Reads a key by its name, the engine's (`ControlLeft`, `G`, `Number1`) or the way people
/// write it: a side in front (`LeftControl`), `Ctrl` for `Control`, a digit for its key. A
/// modifier with no side is the left one.
pub fn key_name(name: &str) -> Option<Key> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let name = if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() {
        format!("Number{name}")
    } else {
        name.to_owned()
    };
    // The engine's own name first, a key whose name starts with a side (LeftBracket) is that.
    if let Some(key) = Key::parse(&name) {
        return Some(key);
    }
    let lower = name.to_ascii_lowercase().replace("ctrl", "control");
    let sided = if let Some(rest) = lower.strip_prefix("left").filter(|r| !r.is_empty()) {
        format!("{rest}left")
    } else if let Some(rest) = lower.strip_prefix("right").filter(|r| !r.is_empty()) {
        format!("{rest}right")
    } else {
        lower
    };
    let sided = if matches!(sided.as_str(), "control" | "shift" | "alt" | "super") {
        format!("{sided}left")
    } else {
        sided
    };
    Key::parse(&sided)
}

/// Reads a shortcut written the way a menu writes it (`Ctrl+Shift+G`) into its keys, the
/// modifiers the left ones and the last key whatever it names.
pub fn parse_chord(written: &str) -> Option<Vec<Key>> {
    let parts: Vec<&str> = written
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let mut keys = Vec::with_capacity(parts.len());
    for (i, part) in parts.iter().enumerate() {
        let part = strip_prefix_ignore_case(part, KEY_PREFIX).unwrap_or(part);
        let modifier = match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Key::ControlLeft),
            "shift" => Some(Key::ShiftLeft),
            "alt" => Some(Key::AltLeft),
            "cmd" | "super" | "win" | "meta" => Some(Key::SuperLeft),
            _ => None,
        };
        keys.push(match modifier {
            Some(modifier) if i + 1 < parts.len() => modifier,
            _ => key_name(part)?,
        });
    }
    (!keys.is_empty()).then_some(keys)
}

/// Plays an [`InputScript`] into an [`InputState`], frame by frame. Drive it with
/// [`ScriptPlayer::advance`] (or as a [`GamepadPoller`]) once per frame before the game
/// reads input and before `InputState::end_frame`.
///
/// The gamepad it plays on is connected under [`ScriptPlayer::GAMEPAD_ID`] the first frame
/// that needs it, so it takes the first free slot: play the script before polling real
/// devices if it should be player one.
#[derive(Debug, Clone)]
pub struct ScriptPlayer {
    script: InputScript,
    time: f64,
    started: bool,
    quit: bool,
    ending: bool,
    finished: bool,
    down: BTreeMap<Key, u32>,
    /// Keys the script let go of in the same frame it pressed them, held on to until the next
    /// frame (with the moment they were let go of) so that a frame sees them down.
    lingering: BTreeMap<Key, f64>,
    /// Focus was lost (or seen going) since the keys were last put right, so the keys the
    /// script still holds are pressed again once the window has focus.
    resume_after_focus: bool,
    pad_connected: bool,
}

impl ScriptPlayer {
    /// The id of the gamepad a script plays on.
    pub const GAMEPAD_ID: u64 = u64::MAX - 1;

    pub fn new(script: InputScript) -> Self {
        Self {
            script,
            time: 0.,
            started: false,
            quit: false,
            ending: false,
            finished: false,
            down: BTreeMap::new(),
            lingering: BTreeMap::new(),
            resume_after_focus: false,
            pad_connected: false,
        }
    }
    pub fn script(&self) -> &InputScript {
        &self.script
    }
    /// Seconds played so far.
    pub fn elapsed(&self) -> f64 {
        self.time
    }
    /// Whether the script has asked for the game to be closed.
    pub fn wants_quit(&self) -> bool {
        self.quit
    }
    /// Whether every step is over, the frame after it the pad and keys are released.
    pub fn is_over(&self) -> bool {
        self.ending || self.finished
    }
    /// Whether everything is released and nothing is left to play.
    pub fn is_finished(&self) -> bool {
        self.finished
    }
    /// Starts again from the first step.
    pub fn restart(&mut self, input: &mut InputState) {
        self.release_all(input);
        *self = Self::new(std::mem::take(&mut self.script));
    }

    /// Lets go of everything the script holds and takes its gamepad away.
    pub fn release_all(&mut self, input: &mut InputState) {
        self.release_lingering(input);
        for (key, _) in std::mem::take(&mut self.down) {
            input.push_at(self.time, InputEvent::key(key, false));
        }
        self.disconnect(input);
    }

    /// Lets go of the keys that were held on to for a frame, in release-time order.
    fn release_lingering(&mut self, input: &mut InputState) {
        if self.lingering.is_empty() {
            return;
        }
        let mut pending: Vec<(Key, f64)> = std::mem::take(&mut self.lingering).into_iter().collect();
        pending.sort_by(|(ka, ta), (kb, tb)| ta.total_cmp(tb).then(ka.cmp(kb)));
        for (key, at) in pending {
            input.push_at(at, InputEvent::key(key, false));
        }
    }

    fn disconnect(&mut self, input: &mut InputState) {
        if self.pad_connected {
            self.pad_connected = false;
            if input.gamepads.slot_by_id(Self::GAMEPAD_ID).is_some() {
                input.push_at(
                    self.time,
                    InputEvent::GamepadState {
                        id: Self::GAMEPAD_ID,
                        state: GamepadSnapshot::default(),
                    },
                );
                input.push_at(self.time, InputEvent::GamepadDisconnected(Self::GAMEPAD_ID));
            }
        }
    }

    /// Plays `dt` seconds more of the script: every key edge in the span in order, and the
    /// gamepad as it is held at any moment of it.
    pub fn advance(&mut self, dt: f64, input: &mut InputState) {
        if self.finished {
            return;
        }
        if self.ending {
            self.release_all(input);
            self.finished = true;
            return;
        }
        let dt = if dt.is_finite() { dt.max(0.) } else { 0. };
        // The first frame also covers moments before zero, a step at 0.0 is not missed.
        let after = if self.started {
            self.time
        } else {
            f64::NEG_INFINITY
        };
        let upto = self.time + dt;
        self.started = true;
        self.time = upto;

        if self.script.has_buttons() {
            if !self.pad_connected || input.gamepads.slot_by_id(Self::GAMEPAD_ID).is_none() {
                self.pad_connected = true;
                input.push_at(
                    upto,
                    InputEvent::GamepadConnected {
                        id: Self::GAMEPAD_ID,
                        name: "Input script".to_owned(),
                    },
                );
            }
            input.push_at(
                upto,
                InputEvent::GamepadState {
                    id: Self::GAMEPAD_ID,
                    state: self.script.snapshot_during(after, upto),
                },
            );
        }
        // What the previous frame held on to is let go of first.
        self.release_lingering(input);
        // Emit scheduled text input as genuine text events (single emission per step).
        for step in &self.script.text_steps {
            if step.at > after && step.at <= upto {
                input.push_at(step.at, InputEvent::Text(step.text.clone()));
            }
        }
        let mut pressed_now = BTreeSet::new();
        for edge in self.script.key_edges(after, upto) {
            if edge.down {
                let count = self.down.entry(edge.key).or_insert(0);
                *count += 1;
                if *count == 1 {
                    // Tapped again in the same frame: the first tap is let go of, then the
                    // key goes down again, so the events are what two taps are.
                    if let Some(at) = self.lingering.remove(&edge.key) {
                        input.push_at(at, InputEvent::key(edge.key, false));
                    }
                    pressed_now.insert(edge.key);
                    input.push_at(edge.time, InputEvent::key(edge.key, true));
                }
            } else if let Some(count) = self.down.get_mut(&edge.key) {
                *count -= 1;
                if *count == 0 {
                    self.down.remove(&edge.key);
                    if pressed_now.remove(&edge.key) {
                        // Pressed and let go of inside one frame: a game that reads what is
                        // held at the frame would never see it. It stays down till the next.
                        self.lingering.insert(edge.key, edge.time);
                    } else {
                        input.push_at(edge.time, InputEvent::key(edge.key, false));
                    }
                }
            }
        }
        // Losing focus lets go of every key. What the script still holds is pressed again once
        // the window has focus, and only that: nothing is pressed while the window is without
        // it, and no key the script does not hold comes back.
        if !input.focused
            || input
                .events()
                .iter()
                .any(|e| matches!(e.event, InputEvent::Focus(false)))
        {
            self.resume_after_focus = true;
        }
        if self.resume_after_focus && input.focused {
            self.resume_after_focus = false;
            for &key in self.down.keys() {
                if !input.down(key) {
                    input.push_at(upto, InputEvent::key(key, true));
                }
            }
        }
        if self.script.wants_quit(upto) {
            self.quit = true;
        }
        if upto >= self.script.length() {
            self.ending = true;
        }
    }
}

impl GamepadPoller for ScriptPlayer {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32) {
        self.advance(dt_seconds as f64, input);
    }
    fn name(&self) -> &'static str {
        "script"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_scripts_read_like_the_csharp_ones() {
        let (script, problems) = InputScript::parse(
            "2.0 tap A # comment\n3.0 hold DPadRight 1.5\n4 tap key:J\n5 chord Ctrl+Shift+G\n\
             6 tap key:LeftControl\n8.0 quit\nnonsense\n1 tap Nope\n",
        );
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(script.has_buttons() && script.has_keys());
        assert!(script.snapshot_at(2.01).buttons & GamepadInput::A.bit() != 0);
        assert_eq!(
            script.snapshot_at(4.0).buttons & GamepadInput::DPadRight.bit(),
            1 << 12
        );
        assert!(script.keys_at(6.01).contains(&Key::ControlLeft));
        assert!(script.keys_at(5.12).contains(&Key::G));
        assert!(script.keys_at(5.12).contains(&Key::ShiftLeft));
        assert!(script.wants_quit(8.0) && !script.wants_quit(7.9));
        assert_eq!(script.length(), 8.0);
    }

    #[test]
    fn key_names_accept_the_ways_people_write_them() {
        assert_eq!(key_name("Ctrl"), Some(Key::ControlLeft));
        assert_eq!(key_name("RightShift"), Some(Key::ShiftRight));
        assert_eq!(key_name("LeftBracket"), Some(Key::LeftBracket));
        assert_eq!(key_name("7"), Some(Key::Number7));
        assert_eq!(key_name("g"), Some(Key::G));
        assert_eq!(key_name("65"), None);
        assert_eq!(
            parse_chord("Ctrl+Shift+G"),
            Some(vec![Key::ControlLeft, Key::ShiftLeft, Key::G])
        );
        assert_eq!(parse_chord("Ctrl+Bogus"), None);
    }

    #[test]
    fn player_sees_taps_shorter_than_a_frame_and_releases_at_the_end() {
        let mut script = InputScript::new();
        script.tap(0.5, GamepadInput::A).tap_key(0.5, Key::J);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        let mut saw_a = false;
        let mut saw_j = false;
        for _ in 0..80 {
            player.advance(1. / 60., &mut input);
            saw_a |= input
                .gamepads
                .slot_by_id(ScriptPlayer::GAMEPAD_ID)
                .is_some_and(|p| p.button(GamepadInput::A).pressed);
            saw_j |= input.pressed(Key::J);
            input.end_frame();
        }
        assert!(saw_a && saw_j);
        assert!(player.is_finished() && !input.down(Key::J));
        assert!(
            input
                .gamepads
                .slot_by_id(ScriptPlayer::GAMEPAD_ID)
                .is_none()
        );
    }

    #[test]
    fn back_to_back_taps_keep_the_key_down() {
        let mut script = InputScript::new();
        script.hold_key(0., Key::K, 0.5).hold_key(0.25, Key::K, 0.5);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.6, &mut input);
        assert!(input.down(Key::K));
        input.end_frame();
        player.advance(0.4, &mut input);
        assert!(!input.down(Key::K));
    }

    /// What a game that reads `down` at the end of every frame sees of a script, for a frame
    /// time: the frames the key was down at, and how many frames pressed it.
    fn seen(script: InputScript, key: Key, frame: f64) -> (usize, usize) {
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        let (mut down, mut pressed) = (0, 0);
        for _ in 0..10_000 {
            player.advance(frame, &mut input);
            down += input.down(key) as usize;
            pressed += input.pressed(key) as usize;
            input.end_frame();
            if player.is_finished() {
                break;
            }
        }
        assert!(player.is_finished() && !input.down(key));
        (down, pressed)
    }

    #[test]
    fn a_hold_shorter_than_the_frame_is_down_for_one_frame() {
        // The hello_game script of the native sample run: D for 0.53 s and W for 0.34 s, in a
        // frame that took longer than either (a screenshot, a pipeline being built).
        let mut script = InputScript::new();
        script
            .hold_key(5.2, Key::D, 0.53)
            .hold_key(6.2, Key::W, 0.34);
        for frame in [1. / 60., 0.1, 0.25, 0.6, 1.0, 2.5, 30.] {
            let (down, pressed) = seen(script.clone(), Key::D, frame);
            assert!(
                down >= 1 && pressed == 1,
                "D at {frame} s frames: {down} {pressed}"
            );
            let (down, pressed) = seen(script.clone(), Key::W, frame);
            assert!(
                down >= 1 && pressed == 1,
                "W at {frame} s frames: {down} {pressed}"
            );
        }
    }

    #[test]
    fn a_long_hold_is_down_for_as_long_as_the_frames_that_it_spans() {
        let mut script = InputScript::new();
        script.hold_key(0.2, Key::A, 1.5);
        let (down, pressed) = seen(script, Key::A, 0.1);
        assert_eq!(pressed, 1);
        // 1.5 s of 0.1 s frames, the end of the hold counted in the frame that lets go.
        assert!((14..=16).contains(&down), "{down}");
    }

    #[test]
    fn the_events_of_a_swallowed_hold_keep_their_moments_in_order() {
        let mut script = InputScript::new();
        script.hold_key(0.2, Key::D, 0.3);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(2., &mut input);
        let keys: Vec<_> = input
            .events()
            .iter()
            .map(|e| (e.time, e.event.clone()))
            .collect();
        assert_eq!(keys, vec![(0.2, InputEvent::key(Key::D, true))]);
        assert!(input.down(Key::D) && input.pressed(Key::D));
        input.end_frame();
        player.advance(0.1, &mut input);
        let keys: Vec<_> = input
            .events()
            .iter()
            .map(|e| (e.time, e.event.clone()))
            .collect();
        assert_eq!(keys, vec![(0.5, InputEvent::key(Key::D, false))]);
        assert!(input.released(Key::D) && !input.down(Key::D));
    }

    #[test]
    fn a_held_key_comes_back_when_focus_does_and_not_before() {
        let mut script = InputScript::new();
        script.hold_key(0.1, Key::D, 1.0);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.2, &mut input);
        assert!(input.down(Key::D));
        input.end_frame();
        input.push(InputEvent::Focus(false));
        assert!(!input.down(Key::D) && !input.focused);
        input.end_frame();
        // Still unfocused: nothing is pressed.
        player.advance(0.2, &mut input);
        assert!(!input.down(Key::D));
        input.end_frame();
        // A key of a real keyboard that came back with focus is not the script's to keep.
        input.push(InputEvent::Focus(true));
        input.push(InputEvent::key(Key::Q, true));
        player.advance(0.2, &mut input);
        assert!(input.down(Key::D), "the script still holds D");
        assert!(input.down(Key::Q));
        input.end_frame();
        player.advance(1.0, &mut input);
        assert!(input.released(Key::D) && !input.down(Key::D));
        input.end_frame();
        player.advance(0.1, &mut input);
        assert!(player.is_finished() && !input.down(Key::D));
        assert!(
            input.down(Key::Q),
            "the script did not touch a key it never held"
        );
    }

    #[test]
    fn focus_lost_and_back_inside_one_frame_still_resumes_the_hold() {
        let mut script = InputScript::new();
        script.hold_key(0.1, Key::D, 2.0);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.2, &mut input);
        input.end_frame();
        input.push(InputEvent::Focus(false));
        input.push(InputEvent::Focus(true));
        assert!(!input.down(Key::D));
        player.advance(0.1, &mut input);
        assert!(input.down(Key::D));
    }

    #[test]
    fn a_hold_that_ended_while_unfocused_is_not_pressed_again() {
        let mut script = InputScript::new();
        script.hold_key(0.1, Key::D, 0.5);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.2, &mut input);
        input.end_frame();
        input.push(InputEvent::Focus(false));
        input.end_frame();
        player.advance(1.0, &mut input);
        input.end_frame();
        input.push(InputEvent::Focus(true));
        player.advance(0.1, &mut input);
        assert!(!input.down(Key::D));
    }

    #[test]
    fn two_taps_in_one_frame_are_two_presses_and_a_next_frame_release() {
        let mut script = InputScript::new();
        script.tap_key(0.1, Key::J).tap_key(0.3, Key::J);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(1.0, &mut input);
        let edges: Vec<_> = input
            .events()
            .iter()
            .map(|e| match e.event {
                InputEvent::Key { down, .. } => (e.time, down),
                _ => panic!("only keys"),
            })
            .collect();
        assert_eq!(
            edges,
            vec![(0.1, true), (0.1 + TAP_TIME, false), (0.3, true)]
        );
        assert!(input.down(Key::J) && input.pressed(Key::J));
        input.end_frame();
        player.advance(0.1, &mut input);
        assert!(input.released(Key::J) && !input.down(Key::J));
    }

    #[test]
    fn a_hold_split_over_two_steps_stays_down_across_frames_that_cut_it() {
        let mut script = InputScript::new();
        script.hold_key(0.0, Key::K, 0.3).hold_key(0.2, Key::K, 0.3);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        for _ in 0..4 {
            player.advance(0.1, &mut input);
            assert!(input.down(Key::K));
            input.end_frame();
        }
        player.advance(0.2, &mut input);
        assert!(input.released(Key::K) && !input.down(Key::K));
    }

    #[test]
    fn restarting_lets_go_of_a_key_held_on_to_for_a_frame() {
        let mut script = InputScript::new();
        script.tap_key(0.1, Key::J);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(1.0, &mut input);
        assert!(input.down(Key::J));
        input.end_frame();
        player.restart(&mut input);
        assert!(!input.down(Key::J), "no key stays down after a restart");
    }

    #[test]
    fn the_keys_of_the_native_sample_scripts_are_read() {
        let (script, problems) = InputScript::parse(
            "1.2 hold key:D 0.53\n2.2 hold key:W 0.34\n4.2 tap key:F\n8.2 hold key:A 1.2\n\
             4.8 tap key:Space\n7.2 tap key:L\n11.5 quit\n",
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!script.has_buttons() && script.has_keys());
        for (time, key) in [
            (1.3, Key::D),
            (2.3, Key::W),
            (4.25, Key::F),
            (8.3, Key::A),
            (4.85, Key::Space),
            (7.25, Key::L),
        ] {
            assert!(script.keys_at(time).contains(&key), "{key:?} at {time}");
        }
        assert_eq!(script.length(), 11.5);
    }

    #[test]
    fn an_expired_modifier_is_let_go_of_before_the_next_key_is_pressed() {
        // Parity with C# `Script_releases_expired_modifiers_before_pressing_the_next_key`.
        let mut script = InputScript::new();
        script
            .hold_key(0., Key::ControlLeft, 0.1)
            .hold_key(0.1, Key::A, 0.1);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.05, &mut input);
        input.end_frame();
        player.advance(0.06, &mut input);
        let a = input
            .events()
            .iter()
            .find(|e| e.event == InputEvent::key(Key::A, true))
            .expect("A went down");
        assert!(!a.modifiers.control, "Ctrl was let go of first");
    }

    #[test]
    fn stopping_a_script_lets_go_of_what_it_holds() {
        // Parity with C# `Stopping_a_script_releases_its_held_keys`.
        let mut script = InputScript::new();
        script.hold_key(0., Key::A, 10.);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.1, &mut input);
        assert!(input.down(Key::A));
        input.end_frame();
        player.release_all(&mut input);
        assert!(input.released(Key::A) && !input.down(Key::A));
    }

    #[test]
    fn a_host_modifier_snapshot_is_what_the_next_key_event_carries() {
        // Parity with C# `Host_modifier_snapshot_survives_without_an_observed_modifier_press`.
        let mut input = InputState::default();
        input.push(InputEvent::Modifiers(crate::Modifiers {
            control: true,
            ..Default::default()
        }));
        input.push(InputEvent::key(Key::C, true));
        let c = input.events().last().unwrap();
        assert!(c.modifiers.control);
    }

    #[test]
    fn a_scripted_chord_in_one_slow_tick_keeps_modifier_and_releases_in_time_order() {
        // Parity with C# `A_scripted_chord_between_two_slow_ticks_is_still_pressed_in_order`,
        // with the intentional Rust difference that deferred releases arrive on the next frame
        // so both keys read `down == true` during the slow frame.
        let mut script = InputScript::new();
        script.chord(0.05, &[Key::ControlLeft, Key::F]);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.25, &mut input);
        assert!(input.pressed(Key::ControlLeft) && input.down(Key::ControlLeft));
        assert!(input.pressed(Key::F) && input.down(Key::F));
        let f_down = input
            .events()
            .iter()
            .find(|e| e.event == InputEvent::key(Key::F, true))
            .expect("F pressed");
        assert!(f_down.modifiers.control);
        input.end_frame();
        player.advance(0.25, &mut input);
        assert!(!input.down(Key::F) && input.released(Key::F));
        assert!(!input.down(Key::ControlLeft) && input.released(Key::ControlLeft));
        let releases: Vec<_> = input
            .events()
            .iter()
            .filter_map(|e| match e.event {
                InputEvent::Key { key, down: false, .. } => Some((e.time, key)),
                _ => None,
            })
            .collect();
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].1, Key::F);
        assert_eq!(releases[1].1, Key::ControlLeft);
        assert!(releases[0].0 < releases[1].0);
    }

    #[test]
    fn deferred_releases_emit_in_release_time_order_across_multiple_keys() {
        // Key::A (65) precedes Key::Z (90) in enum order, while Z finishes earlier (0.10 < 0.20).
        let mut script = InputScript::new();
        script
            .hold_key(0.0, Key::A, 0.20)
            .hold_key(0.05, Key::Z, 0.05);
        let mut player = ScriptPlayer::new(script);
        let mut input = InputState::default();
        player.advance(0.5, &mut input);
        assert!(input.down(Key::A) && input.down(Key::Z));
        input.end_frame();
        player.advance(0.1, &mut input);
        let releases: Vec<_> = input
            .events()
            .iter()
            .filter_map(|e| match e.event {
                InputEvent::Key { key, down: false, .. } => Some(key),
                _ => None,
            })
            .collect();
        assert_eq!(releases, vec![Key::Z, Key::A]);
    }
}
