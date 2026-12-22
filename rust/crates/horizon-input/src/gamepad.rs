use super::{ButtonState, InputState, Key};
use glam::Vec2;
use std::collections::BTreeMap;
macro_rules! inputs{
    ($($b:ident),*$(,)?)=>{
        #[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
        #[repr(u8)]
        pub enum GamepadInput{$($b,)*}
        impl GamepadInput{
            pub const ALL:&'static [Self]=&[$(Self::$b,)*];
            pub const fn bit(self)->u32{1 << self as u32}
            pub fn mask(keys:&[Self])->u32{keys.iter().fold(0,|m,k|m|k.bit())}
            pub fn parse(s:&str)->Option<Self>{
                let s=s.trim();
                $(if s.eq_ignore_ascii_case(stringify!($b)){return Some(Self::$b)})*
                None
            }
            pub const fn name(self)->&'static str{
                match self {$(Self::$b=>stringify!($b),)*}
            }
        }
    }
}
inputs!(
    A,
    B,
    X,
    Y,
    LeftBumper,
    RightBumper,
    Back,
    Start,
    Home,
    LeftStick,
    RightStick,
    DPadUp,
    DPadRight,
    DPadDown,
    DPadLeft,
    LeftTrigger,
    RightTrigger,
    LeftStickUp,
    LeftStickRight,
    LeftStickDown,
    LeftStickLeft,
    RightStickUp,
    RightStickRight,
    RightStickDown,
    RightStickLeft
);
impl GamepadInput {
    /// The bits of the inputs that are real buttons, the ones a snapshot carries in its mask.
    /// Triggers and stick directions are derived from the analog values instead.
    pub const BUTTON_MASK: u32 = (1 << (Self::DPadLeft as u32 + 1)) - 1;
    /// The inputs whose bits are set in `mask`, in enum order.
    pub fn from_mask(mask: u32) -> Vec<Self> {
        Self::ALL
            .iter()
            .copied()
            .filter(|i| mask & i.bit() != 0)
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamepadKind {
    Xbox,
    PlayStation,
    Keyboard,
}
impl GamepadKind {
    pub fn detect(name: &str) -> Self {
        let name = name.to_lowercase();
        if [
            "playstation",
            "dualsense",
            "dualshock",
            "sony",
            "ps3",
            "ps4",
            "ps5",
            "wireless controller",
        ]
        .iter()
        .any(|s| name.contains(s))
        {
            Self::PlayStation
        } else {
            Self::Xbox
        }
    }
}

/// Sticks point up at positive Y. Trigger travel is normalized to 0..=1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GamepadSnapshot {
    pub buttons: u32,
    pub left_stick: Vec2,
    pub right_stick: Vec2,
    pub left_trigger: f32,
    pub right_trigger: f32,
}
impl GamepadSnapshot {
    pub fn holding(inputs: &[GamepadInput]) -> Self {
        let mut s = Self::default();
        for &b in inputs {
            s.hold(b);
        }
        s
    }
    pub fn hold(&mut self, b: GamepadInput) {
        use GamepadInput::*;
        match b {
            LeftTrigger => self.left_trigger = 1.,
            RightTrigger => self.right_trigger = 1.,
            LeftStickUp => self.left_stick.y = 1.,
            LeftStickDown => self.left_stick.y = -1.,
            LeftStickLeft => self.left_stick.x = -1.,
            LeftStickRight => self.left_stick.x = 1.,
            RightStickUp => self.right_stick.y = 1.,
            RightStickDown => self.right_stick.y = -1.,
            RightStickLeft => self.right_stick.x = -1.,
            RightStickRight => self.right_stick.x = 1.,
            _ => self.buttons |= b.bit(),
        }
    }
    /// The union of two snapshots, as when a tap between two polls must still be seen:
    /// buttons are merged, each axis keeps the larger magnitude.
    pub fn merged(self, other: Self) -> Self {
        let big = |a: Vec2, b: Vec2| {
            if b.length_squared() > a.length_squared() {
                b
            } else {
                a
            }
        };
        Self {
            buttons: self.buttons | other.buttons,
            left_stick: big(self.left_stick, other.left_stick),
            right_stick: big(self.right_stick, other.right_stick),
            left_trigger: self.left_trigger.max(other.left_trigger),
            right_trigger: self.right_trigger.max(other.right_trigger),
        }
    }
}

/// A set of keyboard keys, for the actions of a gamepad that is the keyboard.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KeyMask([u64; 6]);
impl KeyMask {
    pub(crate) fn insert(&mut self, key: Key) {
        if let Some(i) = key.index().filter(|&i| i < 64 * 6) {
            self.0[i / 64] |= 1 << (i % 64);
        }
    }
    pub(crate) fn contains(&self, key: Key) -> bool {
        key.index()
            .filter(|&i| i < 64 * 6)
            .is_some_and(|i| self.0[i / 64] & (1 << (i % 64)) != 0)
    }
}

/// How the dead zone of a stick is cut.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeadzoneMode {
    /// By how far the stick is off centre, so diagonals are not favoured.
    #[default]
    Radial,
    /// Per axis, a stick can then slide along a wall of the dead zone.
    Axial,
}

#[derive(Debug, Clone)]
pub struct GamepadBindings {
    pub deadzone: f32,
    pub stick_threshold: f32,
    pub trigger_threshold: f32,
    /// Dead zone of the analog triggers, stretched back out like the sticks'. 0 by default.
    pub trigger_deadzone: f32,
    pub deadzone_mode: DeadzoneMode,
    actions: BTreeMap<String, Vec<u32>>,
    keys: BTreeMap<String, Vec<Vec<Key>>>,
    /// Every chord of more than one input anything is bound to: the ones that can take over
    /// from a smaller chord. Rebuilt whenever the bindings change.
    chords: Vec<u32>,
}
impl Default for GamepadBindings {
    fn default() -> Self {
        Self {
            deadzone: 0.2,
            stick_threshold: 0.5,
            trigger_threshold: 0.5,
            trigger_deadzone: 0.,
            deadzone_mode: DeadzoneMode::Radial,
            actions: BTreeMap::new(),
            keys: BTreeMap::new(),
            chords: Vec::new(),
        }
    }
}
impl GamepadBindings {
    fn changed(&mut self) -> &mut Self {
        self.chords.clear();
        for mask in self.actions.values().flatten() {
            if mask.count_ones() > 1 && !self.chords.contains(mask) {
                self.chords.push(*mask);
            }
        }
        self
    }
    /// Adds a chord an action is triggered by (a single input is a chord of one).
    ///
    /// An action with no inputs is still known (it is saved and listed), it just cannot be
    /// triggered, as in C#.
    pub fn bind(&mut self, name: impl Into<String>, chord: &[GamepadInput]) -> &mut Self {
        let mask = GamepadInput::mask(chord);
        let a = self.actions.entry(name.into()).or_default();
        if mask != 0 && !a.contains(&mask) {
            a.push(mask);
        }
        self.changed()
    }
    /// What C# `Bind` does: puts an action on some inputs, each of which triggers it by
    /// itself, replacing what it was bound to on the gamepad (its keys stay). With no inputs
    /// the action is still known, it just cannot be triggered. See [`Self::bind`] for inputs
    /// that have to be held together.
    pub fn bind_each(&mut self, name: impl Into<String>, inputs: &[GamepadInput]) -> &mut Self {
        let a = self.actions.entry(name.into()).or_default();
        a.clear();
        for input in inputs {
            if !a.contains(&input.bit()) {
                a.push(input.bit());
            }
        }
        self.changed()
    }
    /// Gives an action one more input that triggers it, next to what it is bound to already.
    pub fn add(&mut self, name: impl Into<String>, input: GamepadInput) -> &mut Self {
        self.bind(name, &[input])
    }
    /// What C# `BindKeys` does: puts an action on some keys, each of which triggers it by
    /// itself, replacing the keys it was on. What it is bound to on a gamepad stays. See
    /// [`Self::bind_keys`] for keys held together.
    pub fn bind_each_key(&mut self, name: impl Into<String>, keys: &[Key]) -> &mut Self {
        let name = name.into();
        self.actions.entry(name.clone()).or_default();
        let a = self.keys.entry(name).or_default();
        a.clear();
        for &key in keys {
            if !a.iter().any(|c| c.as_slice() == [key]) {
                a.push(vec![key]);
            }
        }
        self
    }
    /// Makes these bindings the same as others: thresholds, dead zones and every action.
    pub fn copy_from(&mut self, other: &GamepadBindings) {
        *self = other.clone();
    }
    /// Whether a text can be the name of an action in a saved file, which is the keys of an
    /// object there: letters, digits and underscores, not starting with a digit.
    /// Words HIDL keeps to itself are no names either, as in C#.
    pub fn is_action_name(name: &str) -> bool {
        const KEYWORDS: &[&str] = &[
            "let", "const", "func", "if", "else", "while", "do", "for", "in", "return", "break",
            "continue", "delete", "vec", "true", "false", "null",
        ];
        let mut chars = name.chars();
        chars
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || c == '_')
            && !KEYWORDS.contains(&name)
    }
    /// Checks the name of an action the way C# does before it binds anything (it throws an
    /// `ArgumentException`): a name that is not an identifier could not be saved.
    pub fn check_action_name(name: &str) -> Result<(), InvalidActionName> {
        if Self::is_action_name(name) {
            Ok(())
        } else {
            Err(InvalidActionName(name.to_owned()))
        }
    }
    /// [`Self::bind`] for a name that may not be one: nothing is bound if it is not an identifier.
    pub fn try_bind(
        &mut self,
        name: impl Into<String>,
        chord: &[GamepadInput],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.bind(name, chord))
    }
    /// [`Self::bind_each`] for a name that may not be one.
    pub fn try_bind_each(
        &mut self,
        name: impl Into<String>,
        inputs: &[GamepadInput],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.bind_each(name, inputs))
    }
    /// [`Self::rebind`] for a name that may not be one.
    pub fn try_rebind(
        &mut self,
        name: impl Into<String>,
        chord: &[GamepadInput],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.rebind(name, chord))
    }
    /// [`Self::bind_keys`] for a name that may not be one.
    pub fn try_bind_keys(
        &mut self,
        name: impl Into<String>,
        keys: &[Key],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.bind_keys(name, keys))
    }
    /// [`Self::bind_each_key`] for a name that may not be one.
    pub fn try_bind_each_key(
        &mut self,
        name: impl Into<String>,
        keys: &[Key],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.bind_each_key(name, keys))
    }
    /// [`Self::rebind_keys`] for a name that may not be one.
    pub fn try_rebind_keys(
        &mut self,
        name: impl Into<String>,
        keys: &[Key],
    ) -> Result<&mut Self, InvalidActionName> {
        let name = name.into();
        Self::check_action_name(&name)?;
        Ok(self.rebind_keys(name, keys))
    }
    /// Every action that has bindings, on the gamepad or on keys, including the ones bound to
    /// nothing, by name.
    pub fn action_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.actions.keys().map(String::as_str).collect();
        for name in self.keys.keys() {
            if !self.actions.contains_key(name) {
                names.push(name);
            }
        }
        names.sort_unstable();
        names
    }
    /// Alias of [`Self::bind`], the name of the C# `AddCombination`.
    pub fn add_combination(
        &mut self,
        name: impl Into<String>,
        chord: &[GamepadInput],
    ) -> &mut Self {
        self.bind(name, chord)
    }
    /// Moves an action onto exactly one chord, the way a "press the buttons for jump" menu
    /// does. Any other action that was on exactly that chord loses it, and what the action
    /// was bound to on the gamepad is replaced (its keys stay).
    pub fn rebind(&mut self, name: impl Into<String>, chord: &[GamepadInput]) -> &mut Self {
        let mask = GamepadInput::mask(chord);
        let name = name.into();
        if mask != 0 {
            for other in self.actions.values_mut() {
                other.retain(|&m| m != mask);
            }
        }
        let a = self.actions.entry(name).or_default();
        a.clear();
        if mask != 0 {
            a.push(mask);
        }
        self.changed()
    }
    /// Takes one chord away from an action, true if it was bound.
    pub fn remove(&mut self, name: &str, chord: &[GamepadInput]) -> bool {
        let mask = GamepadInput::mask(chord);
        let removed = self.actions.get_mut(name).is_some_and(|a| {
            let before = a.len();
            a.retain(|&m| m != mask);
            a.len() != before
        });
        if removed {
            self.changed();
        }
        removed
    }
    /// Adds a chord of keyboard keys, held together. Read by a gamepad that is the keyboard.
    pub fn bind_keys(&mut self, name: impl Into<String>, keys: &[Key]) -> &mut Self {
        if !keys.is_empty() {
            let a = self.keys.entry(name.into()).or_default();
            if !a.iter().any(|k| k == keys) {
                a.push(keys.to_vec());
            }
        }
        self
    }
    /// Alias of [`Self::bind_keys`], the name of the C# `AddKeyCombination`.
    pub fn add_key_combination(&mut self, name: impl Into<String>, keys: &[Key]) -> &mut Self {
        self.bind_keys(name, keys)
    }
    /// Moves an action onto one chord of keys and nothing else on the keyboard. Any other
    /// action on exactly those keys loses them.
    pub fn rebind_keys(&mut self, name: impl Into<String>, keys: &[Key]) -> &mut Self {
        let name = name.into();
        if !keys.is_empty() {
            for other in self.keys.values_mut() {
                other.retain(|k| k != keys);
            }
        }
        let a = self.keys.entry(name).or_default();
        a.clear();
        if !keys.is_empty() {
            a.push(keys.to_vec());
        }
        self
    }
    /// Forgets one action on the gamepad and on the keyboard.
    pub fn clear(&mut self, name: &str) {
        self.actions.remove(name);
        self.keys.remove(name);
        self.changed();
    }
    /// Alias of [`Self::clear`], the name of the C# `Unbind`.
    pub fn unbind(&mut self, name: &str) -> bool {
        let had = self.actions.contains_key(name) || self.keys.contains_key(name);
        self.clear(name);
        had
    }
    /// Forgets every action. The thresholds stay as they are.
    pub fn clear_all(&mut self) {
        self.actions.clear();
        self.keys.clear();
        self.changed();
    }
    pub fn actions(&self) -> impl Iterator<Item = (&str, &[u32])> {
        self.actions
            .iter()
            .map(|(name, combinations)| (name.as_str(), combinations.as_slice()))
    }
    /// The chords an action is bound to on the gamepad, as input masks.
    pub fn combinations_of(&self, name: &str) -> &[u32] {
        self.actions.get(name).map_or(&[], |a| a.as_slice())
    }
    /// The chords of keys an action is bound to.
    pub fn key_combinations_of(&self, name: &str) -> &[Vec<Key>] {
        self.keys.get(name).map_or(&[], |a| a.as_slice())
    }
    /// Whether an input by itself triggers an action.
    pub fn is_bound(&self, name: &str, input: GamepadInput) -> bool {
        self.combinations_of(name).contains(&input.bit())
    }
    /// Whether any action is bound to a key at all.
    pub fn has_keys(&self) -> bool {
        self.keys.values().any(|a| !a.is_empty())
    }
    /// What an action is bound to as text, e.g. `key:W, A + B`, for showing or saving.
    pub fn describe(&self, name: &str) -> String {
        let mut parts: Vec<String> = self
            .key_combinations_of(name)
            .iter()
            .map(|c| {
                c.iter()
                    .map(|k| format!("key:{}", k.name()))
                    .collect::<Vec<_>>()
                    .join(" + ")
            })
            .collect();
        parts.extend(self.combinations_of(name).iter().map(|&m| {
            GamepadInput::from_mask(m)
                .iter()
                .map(|i| i.name())
                .collect::<Vec<_>>()
                .join(" + ")
        }));
        parts.join(", ")
    }
    /// Replaces what an action is bound to with what [`Self::describe`] writes. Names nobody
    /// knows and chords that mix keys with buttons are skipped and said in `problems`.
    pub fn apply_description(&mut self, name: &str, text: &str, problems: &mut Vec<String>) {
        let mut masks = Vec::new();
        let mut chords: Vec<Vec<Key>> = Vec::new();
        for chord in text.split(',').map(str::trim).filter(|c| !c.is_empty()) {
            let (mut mask, mut keys, mut known) = (0u32, Vec::new(), true);
            for part in chord.split('+').map(str::trim).filter(|p| !p.is_empty()) {
                if let Some(key) = part
                    .get(..4)
                    .filter(|p| p.eq_ignore_ascii_case("key:"))
                    .map(|_| &part[4..])
                {
                    match Key::parse(key) {
                        Some(k) => keys.push(k),
                        None => {
                            problems
                                .push(format!("'{name}' is bound to '{part}', which isn't a key."));
                            known = false;
                        }
                    }
                } else if let Some(input) = GamepadInput::parse(part) {
                    mask |= input.bit();
                } else {
                    problems.push(format!(
                        "'{name}' is bound to '{part}', which isn't an input of a gamepad."
                    ));
                    known = false;
                }
            }
            if !known {
                continue;
            }
            if !keys.is_empty() && mask != 0 {
                problems.push(format!(
                    "'{name}' has '{chord}', which mixes keys with the buttons of a gamepad."
                ));
            } else if !keys.is_empty() {
                if !chords.contains(&keys) {
                    chords.push(keys);
                }
            } else if mask != 0 && !masks.contains(&mask) {
                masks.push(mask);
            }
        }
        self.actions.insert(name.to_owned(), masks);
        self.keys.insert(name.to_owned(), chords);
        self.changed();
    }
    /// The bindings as text, one `setting = value` or `action = chords` line each, to save
    /// and read back with [`Self::apply_text`].
    pub fn to_text(&self) -> String {
        let mut out = format!(
            "deadzone = {}\nstick_threshold = {}\ntrigger_threshold = {}\ntrigger_deadzone = {}\ndeadzone_mode = {}\n",
            self.deadzone,
            self.stick_threshold,
            self.trigger_threshold,
            self.trigger_deadzone,
            match self.deadzone_mode {
                DeadzoneMode::Radial => "radial",
                DeadzoneMode::Axial => "axial",
            }
        );
        let names: std::collections::BTreeSet<&String> =
            self.actions.keys().chain(self.keys.keys()).collect();
        for name in names {
            out.push_str(&format!("action {name} = {}\n", self.describe(name)));
        }
        out
    }
    /// Takes over what [`Self::to_text`] wrote. What it does not mention stays as it is, `#`
    /// starts a comment, and every line that made no sense is said in the returned problems.
    pub fn apply_text(&mut self, text: &str) -> Vec<String> {
        let mut problems = Vec::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let Some((lhs, rhs)) = line.split_once('=') else {
                problems.push(format!("line {} is not a setting: '{}'", n + 1, raw.trim()));
                continue;
            };
            let (lhs, rhs) = (lhs.trim(), rhs.trim());
            if let Some(action) = lhs.strip_prefix("action ") {
                self.apply_description(action.trim(), rhs, &mut problems);
                continue;
            }
            let number = rhs.parse::<f32>().ok().filter(|v| v.is_finite());
            match (lhs, number) {
                ("deadzone", Some(v)) => self.deadzone = v.clamp(0., 0.95),
                ("stick_threshold", Some(v)) => self.stick_threshold = v.clamp(0.05, 1.),
                ("trigger_threshold", Some(v)) => self.trigger_threshold = v.clamp(0.05, 1.),
                ("trigger_deadzone", Some(v)) => self.trigger_deadzone = v.clamp(0., 0.95),
                ("deadzone_mode", _) if rhs.eq_ignore_ascii_case("radial") => {
                    self.deadzone_mode = DeadzoneMode::Radial
                }
                ("deadzone_mode", _) if rhs.eq_ignore_ascii_case("axial") => {
                    self.deadzone_mode = DeadzoneMode::Axial
                }
                _ => problems.push(format!("line {} is not a setting: '{}'", n + 1, raw.trim())),
            }
        }
        problems
    }
    pub fn active(&self, name: &str, held: u32) -> bool {
        self.actions.get(name).is_some_and(|a| {
            a.iter().any(|&c| {
                held & c == c
                    && !self
                        .chords
                        .iter()
                        .any(|&v| v != c && v & c == c && held & v == v)
            })
        })
    }
    pub fn key_active(&self, name: &str, input: &InputState) -> bool {
        self.keys_active_with(name, |k| input.down(k))
    }
    pub(crate) fn keys_active_in(&self, name: &str, keys: &KeyMask) -> bool {
        self.keys_active_with(name, |k| keys.contains(k))
    }
    /// A chord of keys is held while all of its keys are. Unlike a gamepad's, it does not
    /// take over from a smaller one, nobody chords a keyboard for that.
    fn keys_active_with(&self, name: &str, held: impl Fn(Key) -> bool) -> bool {
        self.keys.get(name).is_some_and(|a| {
            a.iter()
                .any(|c| !c.is_empty() && c.iter().all(|&k| held(k)))
        })
    }
}

/// Cuts the middle out of a stick by how far it is off centre, not per axis, so diagonals
/// are not favoured. The rest is stretched to start at 0 again.
pub fn radial_deadzone(stick: Vec2, deadzone: f32) -> Vec2 {
    let d = deadzone.clamp(0., 0.95);
    let l = stick.length();
    if l <= d || !l.is_finite() {
        return Vec2::ZERO;
    }
    stick / l * ((l - d) / (1. - d)).min(1.)
}
/// Cuts the middle out of each axis of a stick on its own, stretching the rest back to
/// 0..=1 and keeping the result inside the unit circle.
pub fn axial_deadzone(stick: Vec2, deadzone: f32) -> Vec2 {
    let d = deadzone.clamp(0., 0.95);
    let axis = |v: f32| {
        if !v.is_finite() || v.abs() <= d {
            0.
        } else {
            v.signum() * ((v.abs() - d) / (1. - d)).min(1.)
        }
    };
    Vec2::new(axis(stick.x), axis(stick.y)).clamp_length_max(1.)
}
/// An analog trigger as 0..=1 with its dead zone cut and the rest stretched back out.
pub fn trigger_deadzone(value: f32, deadzone: f32) -> f32 {
    let d = deadzone.clamp(0., 0.95);
    let v = if value.is_finite() {
        value.clamp(0., 1.)
    } else {
        0.
    };
    if v <= d { 0. } else { (v - d) / (1. - d) }
}

/// What the motors of a pad must be told, `strong` is the left (low frequency) motor and
/// `weak` the right one, magnitudes full range 0..=65535. Both zero means stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MotorCommand {
    pub strong: u16,
    pub weak: u16,
    /// How long to run, rounded up, at least 1 for a running command.
    pub millis: u32,
}
impl MotorCommand {
    pub fn is_stop(self) -> bool {
        self.strong == 0 && self.weak == 0
    }
}

/// Works out when a hardware backend has to send a new command to a pad's motors, so a
/// steady rumble is sent once, not every frame. Shared by the native and browser backends.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MotorTracker {
    strong: u16,
    weak: u16,
    remaining: f32,
}
impl MotorTracker {
    /// The longest a single command to the hardware runs for, in seconds.
    pub const RUN_AT_MOST: f32 = 1.;
    /// When a longer run has this much left on the hardware, the next piece is sent.
    const REFILL_BELOW: f32 = 0.25;
    /// Reads the motor levels the game asked for, advances the pad's vibration clock by `dt`,
    /// and returns a command when what the hardware is doing has to change: new levels, a
    /// run extended by a new `vibrate` call, or a run that has ended.
    pub fn next(&mut self, pad: &mut Gamepad, dt: f32) -> Option<MotorCommand> {
        let levels = pad.motors();
        let remaining = pad.vibration_remaining();
        pad.advance_vibration(dt);
        let q = |v: f32| (v.clamp(0., 1.) * 65535.).round() as u16;
        let dt = dt.max(0.);
        let (strong, weak) = (q(levels.x), q(levels.y));
        let running = (strong != 0 || weak != 0) && remaining > 0.;
        let (strong, weak) = if running { (strong, weak) } else { (0, 0) };
        // A run the game wants for longer than `RUN_AT_MOST` (`Gamepad::set_vibration` holds
        // until it is told otherwise) is sent in pieces, so a host that stalls cannot leave a
        // motor running.
        let run = remaining.min(Self::RUN_AT_MOST);
        // `self.remaining` is what the hardware has left of the run it was last told about.
        let changed = strong != self.strong
            || weak != self.weak
            || (running
                && if remaining <= Self::RUN_AT_MOST {
                    remaining > self.remaining + 0.02
                } else {
                    self.remaining < Self::REFILL_BELOW
                });
        if !changed {
            self.remaining = (self.remaining - dt).max(0.);
            return None;
        }
        self.strong = strong;
        self.weak = weak;
        self.remaining = if running { (run - dt).max(0.) } else { 0. };
        Some(MotorCommand {
            strong,
            weak,
            millis: if running {
                ((run * 1000.).ceil().min(u32::MAX as f32) as u32).max(1)
            } else {
                0
            },
        })
    }
}

/// The name of an action that cannot be saved, it has to be an identifier (letters, digits and
/// underscores, not a word HIDL keeps to itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidActionName(pub String);
impl std::fmt::Display for InvalidActionName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "'{}' can't be the name of an action, it has to be an identifier.",
            self.0
        )
    }
}
impl std::error::Error for InvalidActionName {}

/// What is known of the real device behind a gamepad, from the platform that found it. A
/// host fills in what its API gives and leaves the rest `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamepadDevice {
    /// What the device calls itself, before the manager tidies it up.
    pub name: String,
    /// What the operating system calls it, if that is another name.
    pub os_name: Option<String>,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    /// The identifier the platform's mapping database knows the model by.
    pub uuid: Option<[u8; 16]>,
    /// How the platform maps its buttons, `standard` for a browser's standard layout.
    pub mapping: Option<String>,
    /// Whether it has rumble motors that can be run.
    pub can_vibrate: bool,
}

impl GamepadDevice {
    /// What a browser's `Gamepad.id` says of a device: Chromium writes
    /// `Xbox 360 Controller (STANDARD GAMEPAD Vendor: 045e Product: 028e)`, Firefox
    /// `045e-028e-Xbox 360 Controller`. The name is the text as it is, the ids are read when it has them.
    pub fn from_browser_id(id: &str) -> Self {
        let hex = |text: &str| u16::from_str_radix(text.trim(), 16).ok();
        let after = |label: &str| {
            id.find(label).and_then(|at| {
                let rest = &id[at + label.len()..];
                hex(rest.split(|c: char| !c.is_ascii_hexdigit()).next()?)
            })
        };
        let (mut vendor_id, mut product_id) = (after("Vendor: "), after("Product: "));
        if vendor_id.is_none() && product_id.is_none() {
            let mut parts = id.splitn(3, '-');
            if let (Some(vendor), Some(product), Some(_)) =
                (parts.next(), parts.next(), parts.next())
                && vendor.len() == 4
                && product.len() == 4
            {
                vendor_id = hex(vendor);
                product_id = hex(product);
            }
        }
        Self {
            name: id.to_owned(),
            vendor_id,
            product_id,
            mapping: id.contains("STANDARD GAMEPAD").then(|| "standard".to_owned()),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Gamepad {
    pub id: u64,
    pub name: String,
    pub kind: GamepadKind,
    pub bindings: GamepadBindings,
    pub state: GamepadSnapshot,
    /// Which gamepad this is, counted from 0 (the first player is on slot 0). It is the same
    /// for as long as the program runs, unplugging a device keeps the slot for it.
    pub slot: usize,
    /// Whether this is not a device at all but is driven by the game through [`Self::update`]
    /// (see [`Gamepads::add_virtual_gamepad`]). Such a gamepad is always connected.
    pub is_virtual: bool,
    /// What the platform said of the device behind this gamepad, kept after it is unplugged.
    pub device: Option<GamepadDevice>,
    held: u32,
    previous: u32,
    /// Inputs that went down and up again inside the frame, held on to until the next one.
    pulse: u32,
    /// Inputs that went down at any moment of the frame (see `hear`).
    risen: u32,
    keys: KeyMask,
    keys_before: KeyMask,
    keyboard: bool,
    vibration: Vec2,
    remaining: f32,
    connected: bool,
}
impl Gamepad {
    pub fn new(id: u64, name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id,
            kind: GamepadKind::detect(&name),
            name,
            bindings: GamepadBindings::default(),
            state: GamepadSnapshot::default(),
            slot: 0,
            is_virtual: false,
            device: None,
            held: 0,
            previous: 0,
            pulse: 0,
            risen: 0,
            keys: KeyMask::default(),
            keys_before: KeyMask::default(),
            keyboard: false,
            vibration: Vec2::ZERO,
            remaining: 0.,
            connected: true,
        }
    }
    pub fn update(&mut self, mut s: GamepadSnapshot) {
        use GamepadInput::*;
        self.previous = self.held;
        let b = &self.bindings;
        let stick = |v: Vec2| match b.deadzone_mode {
            DeadzoneMode::Radial => radial_deadzone(v, b.deadzone),
            DeadzoneMode::Axial => axial_deadzone(v, b.deadzone),
        };
        s.left_stick = stick(s.left_stick);
        s.right_stick = stick(s.right_stick);
        s.left_trigger = trigger_deadzone(s.left_trigger, b.trigger_deadzone);
        s.right_trigger = trigger_deadzone(s.right_trigger, b.trigger_deadzone);
        let mut held = s.buttons & GamepadInput::BUTTON_MASK;
        for (val, key) in [
            (s.left_trigger, LeftTrigger),
            (s.right_trigger, RightTrigger),
        ] {
            if val >= b.trigger_threshold.clamp(0.05, 1.) {
                held |= key.bit()
            }
        }
        let l = s.left_stick;
        let r = s.right_stick;
        for (val, key) in [
            (l.x, LeftStickRight),
            (-l.x, LeftStickLeft),
            (l.y, LeftStickUp),
            (-l.y, LeftStickDown),
            (r.x, RightStickRight),
            (-r.x, RightStickLeft),
            (r.y, RightStickUp),
            (-r.y, RightStickDown),
        ] {
            if val >= b.stick_threshold.clamp(0.05, 1.) {
                held |= key.bit()
            }
        }
        self.state = s;
        self.held = held;
    }
    /// Takes a sample a device sent, as a queued event: several can arrive between two frames.
    /// The newest analog state wins, and an input that went down and up again between two frames
    /// is held for this frame and let go of at the next, so the frame sees it pressed (as in C#
    /// `GamepadInputManager`, `A_short_sampled_button_press_survives_for_one_tick`). `update`
    /// instead takes each sample as a frame of its own.
    pub fn hear(&mut self, s: GamepadSnapshot) {
        // What the frame before left, which is what this frame's edges are against.
        let start = self.previous;
        self.update(s);
        self.previous = start;
        self.risen |= self.held & !start;
        self.pulse = self.risen & !self.held;
        self.held |= self.pulse;
    }
    /// Reads the keyboard as this gamepad. `mapping` says which key is which input; keys
    /// pressed and released inside the frame still count, so a quick tap is not lost.
    pub fn from_keyboard(&mut self, input: &InputState, mapping: &[(Key, GamepadInput)]) {
        let (snapshot, keys) = keyboard_state(input, mapping, self.bindings.has_keys());
        self.set_keyboard_state(snapshot, keys);
    }
    pub(crate) fn set_keyboard_state(&mut self, snapshot: GamepadSnapshot, keys: KeyMask) {
        self.kind = GamepadKind::Keyboard;
        self.keyboard = true;
        self.keys_before = self.keys;
        self.keys = keys;
        self.update(snapshot);
    }
    /// Whether there is anything to read, a device is plugged in or the gamepad is virtual.
    pub fn is_connected(&self) -> bool {
        self.connected || self.is_virtual
    }
    pub fn held_mask(&self) -> u32 {
        self.held
    }
    pub fn button(&self, b: GamepadInput) -> ButtonState {
        transition(self.previous & b.bit() != 0, self.held & b.bit() != 0)
    }
    /// Whether an input is held.
    pub fn is_down(&self, b: GamepadInput) -> bool {
        self.held & b.bit() != 0
    }
    /// Whether an input went down since the last frame.
    pub fn was_pressed(&self, b: GamepadInput) -> bool {
        self.button(b).pressed
    }
    /// Whether an input was let go of since the last frame.
    pub fn was_released(&self, b: GamepadInput) -> bool {
        self.button(b).released
    }
    /// An input that went down this frame, if any did. This is what a menu for changing
    /// bindings waits for.
    pub fn pressed_input(&self) -> Option<GamepadInput> {
        let pressed = self.held & !self.previous;
        (pressed != 0).then(|| GamepadInput::ALL[pressed.trailing_zeros() as usize])
    }
    /// Whether anything at all is held.
    pub fn any_down(&self) -> bool {
        self.held != 0
    }
    pub fn action(&self, name: &str) -> ButtonState {
        transition(self.action_at(name, true), self.action_at(name, false))
    }
    /// Whether an action is held: every input of one of the combinations it is bound to is
    /// down, and no bigger combination that contains it is (with A + B bound to something,
    /// holding both is neither what A nor what B is bound to by itself).
    pub fn is_action_down(&self, name: &str) -> bool {
        self.action_at(name, false)
    }
    /// Whether an action started this update, it is held and was not before.
    pub fn was_action_pressed(&self, name: &str) -> bool {
        self.action(name).pressed
    }
    /// Whether an action ended this update, it was held and is not any more.
    pub fn was_action_released(&self, name: &str) -> bool {
        self.action(name).released
    }
    /// Runs the rumble motors from 0 to 1 each until the next call, `set_vibration(0., 0.)`
    /// stops them. Does nothing a pad without motors can act on. See [`Self::vibrate`] for a
    /// run that ends by itself.
    pub fn set_vibration(&mut self, left: f32, right: f32) {
        self.vibrate(left, right, f32::INFINITY);
    }
    /// Takes the bindings of another gamepad (or the defaults) over, leaving its own name and slot.
    pub fn copy_bindings_from(&mut self, other: &GamepadBindings) {
        self.bindings = other.clone();
    }
    fn action_at(&self, name: &str, before: bool) -> bool {
        let (held, keys) = if before {
            (self.previous, &self.keys_before)
        } else {
            (self.held, &self.keys)
        };
        self.bindings.active(name, held)
            || (self.keyboard && self.bindings.keys_active_in(name, keys))
    }
    pub fn direction(&self, left: &str, right: &str, down: &str, up: &str) -> Vec2 {
        let v = |n| self.action(n).down as i8;
        Vec2::new((v(right) - v(left)) as f32, (v(up) - v(down)) as f32).clamp_length_max(1.)
    }
    pub fn vibrate(&mut self, left: f32, right: f32, seconds: f32) {
        let finite = |v: f32| if v.is_finite() { v } else { 0. };
        self.remaining = if seconds.is_nan() {
            0.
        } else {
            seconds.max(0.)
        };
        self.vibration = if self.remaining > 0. {
            Vec2::new(finite(left), finite(right)).clamp(Vec2::ZERO, Vec2::ONE)
        } else {
            Vec2::ZERO
        };
    }
    /// Get motor levels for the platform's next vibration command.
    pub fn advance_vibration(&mut self, dt: f32) -> Vec2 {
        self.remaining = (self.remaining - dt.max(0.)).max(0.);
        if self.remaining == 0. {
            self.vibration = Vec2::ZERO;
        }
        self.vibration
    }
    /// The motor levels asked for right now (left, right), before this frame's time passes.
    pub fn motors(&self) -> Vec2 {
        if self.remaining > 0. {
            self.vibration
        } else {
            Vec2::ZERO
        }
    }
    /// Seconds of vibration left.
    pub fn vibration_remaining(&self) -> f32 {
        self.remaining
    }
    fn end_frame(&mut self) {
        self.previous = self.held;
        self.held &= !self.pulse;
        self.pulse = 0;
        self.risen = 0;
        self.keys_before = self.keys;
    }
}
fn transition(before: bool, down: bool) -> ButtonState {
    ButtonState {
        down,
        pressed: down && !before,
        released: before && !down,
        repeated: false,
    }
}

/// What the keyboard reads as for a gamepad. A key pressed and released inside the frame
/// still counts as held. `all_keys` also collects keys that only action bindings use.
pub(crate) fn keyboard_state(
    input: &InputState,
    mapping: &[(Key, GamepadInput)],
    all_keys: bool,
) -> (GamepadSnapshot, KeyMask) {
    let held = |k: Key| {
        let s = input.key(k);
        s.down || s.pressed
    };
    let mut snapshot = GamepadSnapshot::default();
    let mut keys = KeyMask::default();
    for &(key, b) in mapping {
        if held(key) {
            snapshot.hold(b);
            keys.insert(key);
        }
    }
    if all_keys {
        for &k in Key::ALL {
            if held(k) {
                keys.insert(k);
            }
        }
    }
    (snapshot, keys)
}

/// What happened to the gamepads that a game may want to hear of, collected as it happens and
/// handed over by [`Gamepads::take_events`]. The C# manager raises these as events during its
/// update, here they are read at any time after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamepadEvent {
    /// A device was plugged in (or the first sample of one was heard), or a virtual gamepad was added.
    Connected(usize),
    /// A device was pulled out. Its slot stays and waits for it.
    Disconnected(usize),
    /// An action started on the gamepad in a slot. Only raised after [`Gamepads::listen_for_actions`].
    ActionPressed { slot: usize, action: String },
    /// An action ended on the gamepad in a slot. Only raised after [`Gamepads::listen_for_actions`].
    ActionReleased { slot: usize, action: String },
}

/// The id a slot that no device has taken yet is made with, such as one a loaded file has bindings for.
const NO_DEVICE: u64 = u64::MAX - 2;
/// Where the ids of virtual gamepads count down from, out of the way of the ones real devices
/// and the script and keyboard pads have.
const VIRTUAL_ID_FROM: u64 = u64::MAX - 0x1000;
/// The most events kept for a game that never takes them, the oldest go first.
const EVENTS_AT_MOST: usize = 512;
/// The highest slot a file may have bindings for.
pub(crate) const SLOT_AT_MOST: usize = 64;

/// Keeps track of every gamepad that is plugged in, and of the bindings each one is played with:
/// the C# `GamepadInputManager`. [`InputState::gamepads`] is the one of the engine.
///
/// Every gamepad gets a [`Gamepad::slot`] that it keeps when it is unplugged and plugged back in,
/// and bindings of its own that start out as a copy of [`Self::default_bindings`]. Games ask a
/// gamepad for actions ("jump") rather than buttons, and change what an action is bound to per
/// gamepad.
///
/// ```
/// # use horizon_input::*;
/// let mut input = InputState::default();
/// input.gamepads.default_bindings.bind("jump", &[GamepadInput::A]);
/// let slot = input.gamepads.add_virtual_gamepad("Test", false).slot;
/// input.gamepads.get_mut(slot).unwrap().update(GamepadSnapshot::holding(&[GamepadInput::A]));
/// assert!(input.gamepads.get(slot).unwrap().is_action_down("jump"));
/// ```
///
/// All of it is saved to and loaded from a HIDL file, see [`Self::to_text`].
#[derive(Debug, Default, Clone)]
pub struct Gamepads {
    pub(crate) slots: Vec<Gamepad>,
    /// The bindings a gamepad starts out with when it takes a new slot. Changing them
    /// afterwards changes nothing about the gamepads that are already there, see
    /// [`Self::reset_bindings`] for that.
    pub default_bindings: GamepadBindings,
    last_used: Option<usize>,
    events: std::collections::VecDeque<GamepadEvent>,
    listening: bool,
    /// Whether this frame's action events are in `events` already.
    raised: bool,
    virtual_made: u64,
    /// Ids that connect as the keyboard, with the bindings a keyboard nobody has bound yet gets.
    keyboards: BTreeMap<u64, Option<GamepadBindings>>,
}
impl Gamepads {
    /// A HIDL string has no way of holding a quote, and the name ends up in one when it is saved.
    pub(crate) fn sanitize(name: &str) -> String {
        name.replace('"', "'")
    }
    fn note(&mut self, event: GamepadEvent) {
        if self.events.len() >= EVENTS_AT_MOST {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
    /// Puts a gamepad into its slot, in place of one that was waiting or at the end.
    fn place(&mut self, at: Option<usize>, mut pad: Gamepad, bindings: GamepadBindings) -> usize {
        pad.bindings = bindings;
        let slot = at.unwrap_or(self.slots.len());
        pad.slot = slot;
        if at.is_some() {
            self.slots[slot] = pad;
        } else {
            self.slots.push(pad);
        }
        self.note(GamepadEvent::Connected(slot));
        slot
    }
    /// A device was plugged in. It takes the slot of the gamepad it was before (the same id), failing that
    /// the lowest one that is waiting for a device of its name (the same gamepad coming back, or the one a
    /// file was saved with), failing that the lowest one that is waiting at all, failing that a new one.
    /// A device that is heard of again while it is connected stays where it is. Returns the slot.
    pub fn connect(&mut self, id: u64, name: &str) -> usize {
        if let Some(i) = self.slots.iter().position(|p| p.id == id && p.connected) {
            return i;
        }
        let name = Self::sanitize(name);
        let pad = Gamepad::new(id, name.clone());
        if let Some(wanted) = self.keyboards.remove(&id) {
            // The keyboard of the last run is waiting under its name, with the bindings it was
            // saved with. One saved with no keys in it is from before a keyboard had keys of its
            // own, which played a fight through the buttons its keys stood for.
            let waiting = self
                .slots
                .iter()
                .position(|p| !p.connected && p.name == name);
            let saved = waiting.map(|i| &self.slots[i].bindings);
            let chosen = match saved {
                Some(saved) if wanted.is_none() || saved.has_keys() => saved.clone(),
                _ => wanted.unwrap_or_else(|| self.default_bindings.clone()),
            };
            return self.place(waiting, pad, chosen);
        }
        let waiting = self
            .slots
            .iter()
            .position(|p| !p.connected && p.id == id)
            // A pad that comes back under a new id (Bluetooth makes one every time) takes the slot
            // it had by its name, ahead of a stranger.
            .or_else(|| {
                self.slots
                    .iter()
                    .position(|p| !p.connected && p.name == name)
            })
            .or_else(|| self.slots.iter().position(|p| !p.connected));
        let bindings = match waiting {
            Some(i) => std::mem::take(&mut self.slots[i].bindings),
            None => self.default_bindings.clone(),
        };
        let device = waiting
            .filter(|&i| self.slots[i].id == id)
            .and_then(|i| self.slots[i].device.clone());
        self.place(waiting, Gamepad { device, ..pad }, bindings)
    }
    /// Says that the next device heard of under `id` is the keyboard (see
    /// [`crate::KeyboardGamepad`]), which takes the slot a loaded file had a gamepad of its name
    /// in, with the bindings it was saved with, or a new one. `bindings` are what an
    /// unbound keyboard gets, keys straight (see [`GamepadBindings::bind_each_key`]); the
    /// keyboard of a file saved before there were keys gets these too. `None` is
    /// [`Self::default_bindings`], the actions then only go by the inputs the keys stand in for.
    pub fn expect_keyboard(&mut self, id: u64, bindings: Option<GamepadBindings>) {
        self.keyboards.insert(id, bindings);
    }
    /// A device was pulled out. Its slot stays, with its bindings, and reads as nothing held from
    /// now on; the same device or another one of its name takes it again. A virtual gamepad stays.
    pub fn disconnect(&mut self, id: u64) {
        let Some(i) = self.slots.iter().position(|p| p.id == id && p.connected) else {
            return;
        };
        let p = &mut self.slots[i];
        if p.is_virtual {
            return;
        }
        p.connected = false;
        p.pulse = 0;
        p.risen = 0;
        p.update(GamepadSnapshot::default());
        p.keys_before = p.keys;
        p.keys = KeyMask::default();
        p.vibrate(0., 0., 0.);
        self.note(GamepadEvent::Disconnected(i));
    }
    /// A sample a device sent, as a queued event (see [`Gamepad::hear`]). Notes which gamepad was
    /// used last.
    pub(crate) fn hear(&mut self, id: u64, state: GamepadSnapshot) {
        if let Some(i) = self.slots.iter().position(|p| p.id == id && p.connected) {
            self.slots[i].hear(state);
            if self.slots[i].pressed_input().is_some() {
                self.last_used = Some(i);
            }
        }
    }
    /// What the platform said of the device behind a connected gamepad.
    pub fn set_device(&mut self, id: u64, device: GamepadDevice) {
        if let Some(p) = self.by_id_mut(id) {
            p.device = Some(device);
        }
    }

    /// The gamepad in a slot, if there is one. Slots are never taken away, a gamepad that is unplugged is
    /// still there (see [`Gamepad::is_connected`]).
    pub fn slot(&self, i: usize) -> Option<&Gamepad> {
        self.slots.get(i)
    }
    /// Like [`Self::slot`]: the C# indexer and `TryGet`.
    pub fn get(&self, slot: usize) -> Option<&Gamepad> {
        self.slots.get(slot)
    }
    pub fn get_mut(&mut self, slot: usize) -> Option<&mut Gamepad> {
        self.slots.get_mut(slot)
    }
    /// The gamepad in a slot, if there is one: C# `TryGet`.
    pub fn try_get(&self, slot: usize) -> Option<&Gamepad> {
        self.get(slot)
    }
    /// How many slots there are, plugged in or not.
    pub fn count(&self) -> usize {
        self.slots.len()
    }
    /// Every gamepad there has been a use for so far, by slot: the ones plugged in, the ones that
    /// were, and the ones a loaded file had bindings for.
    pub fn iter(&self) -> std::slice::Iter<'_, Gamepad> {
        self.slots.iter()
    }
    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, Gamepad> {
        self.slots.iter_mut()
    }
    pub fn by_id_mut(&mut self, id: u64) -> Option<&mut Gamepad> {
        self.slots.iter_mut().find(|p| p.id == id && p.connected)
    }
    pub fn slot_by_id(&self, id: u64) -> Option<&Gamepad> {
        self.slots.iter().find(|p| p.id == id && p.connected)
    }
    pub fn connected(&self) -> impl Iterator<Item = &Gamepad> {
        self.slots.iter().filter(|p| p.is_connected())
    }
    /// How many gamepads can be read right now.
    pub fn connected_count(&self) -> usize {
        self.connected().count()
    }
    /// The connected gamepad in the lowest slot, the first player.
    pub fn first(&self) -> Option<&Gamepad> {
        self.connected().next()
    }
    /// The gamepad something was pressed on last, or the first one there is if nothing has been yet.
    /// For things that are not about one player in particular, like which buttons a menu shows in
    /// its hints. `None` if there is no gamepad at all.
    pub fn last_used(&self) -> Option<&Gamepad> {
        // What is pressed right now is the latest there is, the highest slot of them if several
        let now = self
            .slots
            .iter()
            .rev()
            .find(|p| p.is_connected() && p.pressed_input().is_some());
        now.or_else(|| {
            self.last_used
                .and_then(|i| self.slots.get(i))
                .filter(|p| p.is_connected())
        })
        .or_else(|| self.first())
    }

    /// Whether an action is held on any gamepad, for things like menus that anyone may drive.
    pub fn is_down(&self, action: &str) -> bool {
        self.slots.iter().any(|p| p.is_action_down(action))
    }
    /// The first gamepad an action started on this update, if it started on any.
    pub fn was_pressed(&self, action: &str) -> Option<&Gamepad> {
        self.slots.iter().find(|p| p.was_action_pressed(action))
    }
    /// The first gamepad an action ended on this update, if it ended on any.
    pub fn was_released(&self, action: &str) -> Option<&Gamepad> {
        self.slots.iter().find(|p| p.was_action_released(action))
    }

    /// Adds a gamepad that is not a device. It takes a slot and has bindings like any other,
    /// and reads as whatever the game hands to [`Gamepad::update`] (through [`Self::get_mut`]
    /// with the slot this returns). For replays, for letting an AI play through the same code a
    /// player does, and for tests.
    ///
    /// With `take_free_slot` it takes the lowest slot nothing is plugged into (one a bindings
    /// file loaded for a gamepad that is not there right now), with that slot's bindings,
    /// rather than a new slot at the end. An input script wants that, it is meant to be player
    /// one. A device of that name plugged in later takes a new slot.
    pub fn add_virtual_gamepad(&mut self, name: &str, take_free_slot: bool) -> &mut Gamepad {
        let waiting = take_free_slot
            .then(|| self.slots.iter().position(|p| !p.is_connected()))
            .flatten();
        let mut id = VIRTUAL_ID_FROM - self.virtual_made;
        while self.slots.iter().any(|p| p.id == id) {
            self.virtual_made += 1;
            id = VIRTUAL_ID_FROM - self.virtual_made;
        }
        self.virtual_made += 1;
        let mut pad = Gamepad::new(id, Self::sanitize(name));
        pad.is_virtual = true;
        let bindings = match waiting {
            Some(i) => self.slots[i].bindings.clone(),
            None => self.default_bindings.clone(),
        };
        let slot = self.place(waiting, pad, bindings);
        &mut self.slots[slot]
    }
    /// Gives every gamepad a fresh copy of [`Self::default_bindings`].
    pub fn reset_bindings(&mut self) {
        for pad in &mut self.slots {
            pad.bindings.copy_from(&self.default_bindings);
        }
    }

    /// Starts (or stops) raising [`GamepadEvent::ActionPressed`] and
    /// [`GamepadEvent::ActionReleased`], once per frame for every action that started or ended.
    pub fn listen_for_actions(&mut self, listening: bool) {
        self.listening = listening;
    }
    /// What happened to the gamepads since this was last called, oldest first. The actions that
    /// started or ended in the frame that is going on are in it, as in C# where they are raised
    /// during the update before a game reads anything.
    pub fn take_events(&mut self) -> Vec<GamepadEvent> {
        if self.listening && !self.raised {
            self.raise_actions();
        }
        self.events.drain(..).collect()
    }

    /// Slots are their place in the list, so a slot a file has bindings for that nothing has
    /// taken yet is made, waiting for a device.
    pub(crate) fn ensure_slots(&mut self, count: usize) {
        while self.slots.len() < count {
            let mut pad = Gamepad::new(NO_DEVICE, String::new());
            pad.connected = false;
            pad.slot = self.slots.len();
            pad.bindings = self.default_bindings.clone();
            self.slots.push(pad);
        }
    }

    /// Ends the frame for every gamepad: what was held becomes what was held before, and what
    /// went down and up again inside the frame lets go. `InputState::end_frame` does this for the
    /// engine's gamepads, a `Gamepads` that something else keeps calls it once per frame itself.
    pub fn end_frame(&mut self) {
        for (i, p) in self.slots.iter().enumerate() {
            if p.is_connected() && p.pressed_input().is_some() {
                self.last_used = Some(i);
            }
        }
        if self.listening && !self.raised {
            self.raise_actions();
        }
        self.raised = false;
        for p in &mut self.slots {
            p.end_frame()
        }
    }
    fn raise_actions(&mut self) {
        self.raised = true;
        let mut raised = Vec::new();
        for p in &self.slots {
            for name in p.bindings.action_names() {
                let state = p.action(name);
                if state.pressed {
                    raised.push(GamepadEvent::ActionPressed {
                        slot: p.slot,
                        action: name.to_owned(),
                    });
                } else if state.released {
                    raised.push(GamepadEvent::ActionReleased {
                        slot: p.slot,
                        action: name.to_owned(),
                    });
                }
            }
        }
        for event in raised {
            self.note(event);
        }
    }
}
impl<'a> IntoIterator for &'a Gamepads {
    type Item = &'a Gamepad;
    type IntoIter = std::slice::Iter<'a, Gamepad>;
    fn into_iter(self) -> Self::IntoIter {
        self.slots.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InputEvent;
    use GamepadInput::*;
    #[test]
    fn chord_supersedes_single_button() {
        let mut p = Gamepad::new(0, "DualSense");
        assert_eq!(p.kind, GamepadKind::PlayStation);
        p.bindings.bind("jump", &[A]).bind("special", &[A, X]);
        p.update(GamepadSnapshot::holding(&[A]));
        assert!(p.action("jump").pressed);
        p.update(GamepadSnapshot::holding(&[X, A]));
        assert!(p.action("jump").released && p.action("special").pressed);
        p.update(GamepadSnapshot::holding(&[X]));
        assert!(p.action("special").released);
    }
    #[test]
    fn diagonal_is_unit_length_and_threshold_uses_filtered_stick() {
        let mut p = Gamepad::new(0, "");
        p.update(GamepadSnapshot {
            left_stick: Vec2::new(0.58, 0.),
            ..Default::default()
        });
        assert!(!p.button(LeftStickRight).down);
        p.update(GamepadSnapshot::holding(&[
            LeftStickUp,
            LeftStickRight,
            RightTrigger,
        ]));
        assert!(p.button(LeftStickRight).pressed && p.button(RightTrigger).down);
        assert!((p.state.left_stick.length() - 1.).abs() < 1e-6);
        assert_eq!(radial_deadzone(Vec2::splat(0.1), 0.2), Vec2::ZERO);
    }
    #[test]
    fn disconnect_releases_without_moving_other_players() {
        let mut pads = Gamepads::default();
        pads.connect(42, "pad");
        pads.connect(6, "2");
        let p = pads.by_id_mut(42).unwrap();
        p.update(GamepadSnapshot::holding(&[A]));
        p.vibrate(3., 0.4, 0.5);
        assert_eq!(p.advance_vibration(0.1), Vec2::new(1., 0.4));
        assert_eq!(p.advance_vibration(1.), Vec2::ZERO);
        pads.disconnect(42);
        assert!(pads.slot(0).unwrap().button(A).released);
        assert_eq!(pads.connect(88, "3"), 0);
        assert_eq!(pads.slot(1).unwrap().id, 6);
    }
    #[test]
    fn rebind_moves_an_action_and_takes_the_chord_from_others() {
        let mut b = GamepadBindings::default();
        b.bind("jump", &[A]).bind("grab", &[B]);
        b.rebind("grab", &[A]);
        assert!(!b.is_bound("jump", A) && b.is_bound("grab", A) && !b.is_bound("grab", B));
        assert!(b.remove("grab", &[A]) && !b.remove("grab", &[A]));
    }
    #[test]
    fn bindings_round_trip_through_text() {
        let mut b = GamepadBindings::default();
        b.bind("jump", &[A, DPadUp])
            .bind("special", &[A, X])
            .bind_keys("dash", &[Key::ShiftLeft, Key::D]);
        b.deadzone = 0.3;
        b.deadzone_mode = DeadzoneMode::Axial;
        let text = b.to_text();
        let mut again = GamepadBindings::default();
        assert!(again.apply_text(&text).is_empty());
        assert_eq!(again.describe("special"), "A + X");
        assert_eq!(again.describe("dash"), "key:ShiftLeft + key:D");
        assert_eq!(again.deadzone, 0.3);
        assert_eq!(again.deadzone_mode, DeadzoneMode::Axial);
        let problems = again.apply_text("action oops = Nope\nwhat");
        assert_eq!(problems.len(), 2);
    }
    #[test]
    fn deadzones_stretch_and_motors_are_sent_once() {
        assert_eq!(axial_deadzone(Vec2::new(0.1, 1.), 0.2), Vec2::new(0., 1.));
        assert_eq!(trigger_deadzone(0.1, 0.2), 0.);
        assert!((trigger_deadzone(0.6, 0.2) - 0.5).abs() < 1e-6);
        let mut pad = Gamepad::new(0, "pad");
        let mut tracker = MotorTracker::default();
        assert_eq!(tracker.next(&mut pad, 0.016), None);
        pad.vibrate(1., 0.5, 0.1);
        let start = tracker.next(&mut pad, 0.016).unwrap();
        assert_eq!((start.strong, start.weak), (65535, 32768));
        assert_eq!(tracker.next(&mut pad, 0.016), None);
        // The run ends on its own at the hardware, the next frame sends the stop.
        assert_eq!(tracker.next(&mut pad, 0.2), None);
        assert!(tracker.next(&mut pad, 0.016).unwrap().is_stop());
    }
    #[test]
    fn keyboard_actions_follow_key_chords() {
        let mut input = InputState::default();
        let mut pad = Gamepad::new(0, "Keyboard");
        pad.bindings.bind_keys("dash", &[Key::ShiftLeft, Key::D]);
        input.push(crate::InputEvent::key(Key::ShiftLeft, true));
        pad.from_keyboard(&input, &[(Key::Space, A)]);
        assert!(!pad.action("dash").down);
        input.push(crate::InputEvent::key(Key::D, true));
        pad.from_keyboard(&input, &[(Key::Space, A)]);
        assert!(pad.action("dash").pressed);
        assert_eq!(pad.kind, GamepadKind::Keyboard);
    }

    // The cases of C# `QueuedGamepadTests`, through the queue of an `InputState`.
    fn pad_state(i: &mut InputState, id: u64, s: GamepadSnapshot) {
        i.push(InputEvent::GamepadState { id, state: s });
    }
    fn connected(i: &mut InputState, id: u64, name: &str) {
        i.push(InputEvent::GamepadConnected {
            id,
            name: name.into(),
        });
    }

    #[test]
    fn a_short_sampled_press_survives_for_one_frame() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        pad_state(&mut i, 1, GamepadSnapshot::holding(&[A]));
        pad_state(&mut i, 1, GamepadSnapshot::default());
        let pad = i.gamepads.slot(0).unwrap();
        assert!(pad.was_pressed(A) && pad.is_down(A));
        i.end_frame();
        let pad = i.gamepads.slot(0).unwrap();
        assert!(pad.was_released(A) && !pad.is_down(A) && !pad.any_down());
        i.end_frame();
        assert!(!i.gamepads.slot(0).unwrap().was_released(A));
    }

    #[test]
    fn a_held_state_stays_held_without_new_samples() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        pad_state(&mut i, 1, GamepadSnapshot::holding(&[X]));
        i.end_frame();
        i.end_frame();
        let pad = i.gamepads.slot(0).unwrap();
        assert!(pad.is_down(X) && !pad.was_pressed(X));
    }

    #[test]
    fn latest_analog_state_wins_within_a_frame() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        let sample = |stick: Vec2, trigger: f32| GamepadSnapshot {
            left_stick: stick,
            left_trigger: trigger,
            ..Default::default()
        };
        pad_state(&mut i, 1, sample(Vec2::Y, 1.));
        pad_state(&mut i, 1, sample(Vec2::X, 0.25));
        let pad = i.gamepads.slot(0).unwrap();
        assert_eq!(pad.state.left_stick, Vec2::X);
        assert_eq!(pad.state.left_trigger, 0.25);
    }

    #[test]
    fn a_neutral_sample_lets_go_of_everything_and_the_pad_presses_again_after() {
        let mut i = InputState::default();
        connected(&mut i, 1, "DualSense Wireless Controller");
        pad_state(
            &mut i,
            1,
            GamepadSnapshot {
                buttons: GamepadInput::mask(&[A, DPadLeft]),
                left_stick: -Vec2::X,
                right_trigger: 1.,
                ..Default::default()
            },
        );
        let pad = i.gamepads.slot(0).unwrap();
        assert_eq!(pad.kind, GamepadKind::PlayStation);
        assert!(pad.is_down(A) && pad.is_down(LeftStickLeft) && pad.is_down(RightTrigger));
        i.end_frame();
        pad_state(&mut i, 1, GamepadSnapshot::default());
        let pad = i.gamepads.slot(0).unwrap();
        assert!(!pad.any_down() && pad.was_released(A));
        assert_eq!(pad.state.left_stick, Vec2::ZERO);
        i.end_frame();
        assert!(!i.gamepads.slot(0).unwrap().any_down());
        pad_state(&mut i, 1, GamepadSnapshot::holding(&[A]));
        assert!(i.gamepads.slot(0).unwrap().was_pressed(A));
    }

    #[test]
    fn a_stick_inside_the_dead_zone_presses_nothing_and_past_it_presses_a_direction() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        pad_state(
            &mut i,
            1,
            GamepadSnapshot {
                left_stick: Vec2::new(0.1, -0.1),
                right_stick: Vec2::new(0.15, 0.),
                ..Default::default()
            },
        );
        let pad = i.gamepads.slot(0).unwrap();
        assert!(!pad.any_down());
        assert_eq!(pad.state.left_stick, Vec2::ZERO);
        assert_eq!(pad.state.right_stick, Vec2::ZERO);
        pad_state(
            &mut i,
            1,
            GamepadSnapshot {
                left_stick: Vec2::new(0., 0.9),
                right_stick: Vec2::new(-0.9, 0.),
                ..Default::default()
            },
        );
        let pad = i.gamepads.slot(0).unwrap();
        assert!(pad.was_pressed(LeftStickUp) && pad.was_pressed(RightStickLeft));
        assert!(!pad.is_down(LeftStickDown) && !pad.is_down(LeftStickLeft));
    }

    #[test]
    fn disconnect_releases_and_a_reconnect_reuses_the_slot_and_bindings_without_old_samples() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        pad_state(&mut i, 1, GamepadSnapshot::holding(&[A]));
        i.end_frame();
        i.gamepads.by_id_mut(1).unwrap().bindings.bind("jump", &[B]);
        i.push(InputEvent::GamepadDisconnected(1));
        let pad = i.gamepads.slot(0).unwrap();
        assert!(!pad.is_connected() && pad.was_released(A));
        i.end_frame();
        connected(&mut i, 2, "Controller");
        // A sample from the old device is not the new one's.
        pad_state(&mut i, 1, GamepadSnapshot::holding(&[A]));
        let pad = i.gamepads.slot(0).unwrap();
        assert_eq!((pad.id, i.gamepads.connected().count()), (2, 1));
        assert!(!pad.any_down());
        pad_state(&mut i, 2, GamepadSnapshot::holding(&[B]));
        assert!(i.gamepads.slot(0).unwrap().action("jump").pressed);
    }

    #[test]
    fn identically_named_controllers_are_separate_and_a_returning_pad_takes_its_old_slot() {
        let mut i = InputState::default();
        connected(&mut i, 1, "Controller");
        connected(&mut i, 1, "Controller");
        connected(&mut i, 2, "Controller");
        pad_state(&mut i, 2, GamepadSnapshot::holding(&[Y]));
        assert_eq!(i.gamepads.connected().count(), 2);
        assert!(!i.gamepads.slot(0).unwrap().any_down());
        assert!(i.gamepads.slot(1).unwrap().is_down(Y));

        // Two named pads go away and come back in the other order under new ids.
        let mut i = InputState::default();
        connected(&mut i, 1, "DualSense Wireless Controller");
        connected(&mut i, 2, "Xbox Wireless Controller");
        i.push(InputEvent::GamepadDisconnected(1));
        i.push(InputEvent::GamepadDisconnected(2));
        assert_eq!(i.gamepads.connected().count(), 0);
        connected(&mut i, 4, "Xbox Wireless Controller");
        assert_eq!(i.gamepads.slot(1).unwrap().id, 4, "the Xbox pad's own slot");
        assert!(i.gamepads.slot(1).unwrap().is_connected());
        assert!(!i.gamepads.slot(0).unwrap().is_connected());
        connected(&mut i, 3, "DualSense Wireless Controller");
        assert_eq!(i.gamepads.slot(0).unwrap().id, 3);
        assert_eq!(i.gamepads.connected().count(), 2);
    }
}
