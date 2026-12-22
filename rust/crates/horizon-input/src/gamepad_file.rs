//! Saving and loading the bindings of every gamepad as a HIDL file, the way the C#
//! `GamepadInputManager` and `GamepadBindings` do: a file declares `gamepads` as an object,
//! the default bindings and the bindings of every slot with the name of the device that was
//! last in it.
//!
//! ```text
//! let gamepads = {
//!     defaults: {
//!         deadzone: 0.2,
//!         stick_threshold: 0.5,
//!         trigger_threshold: 0.5,
//!         actions: {
//!             jump: "A, DPadUp",
//!             grab: "A + B"
//!         }
//!     },
//!     pads: {
//!         pad0: { name: "Xbox Controller", bindings: { deadzone: 0.2, actions: { jump: "B" } } }
//!     }
//! };
//! ```
//!
//! A keyboard binds its actions to keys, written `key:` and the name of the key
//! (`jump: "key:W, key:Space"`), next to the inputs of a gamepad in the same bindings.
//!
//! The text is read by a reader of its own that knows the data of HIDL (numbers, texts,
//! `true`, `false`, `null`, lists and objects, comments) and nothing of its code: a
//! hand-written file that computes a value, or calls a function, is reported as not
//! understood rather than evaluated.
use crate::{DeadzoneMode, GamepadBindings, GamepadKind, Gamepads};

/// The variable a saved file declares.
pub const FILE_VARIABLE: &str = "gamepads";

/// A value of the data of HIDL, what bindings are saved as and read from.
#[derive(Debug, Clone, PartialEq)]
pub enum GamepadValue {
    Null,
    Bool(bool),
    Number(f32),
    Text(String),
    List(Vec<GamepadValue>),
    /// The properties of an object, in the order they were written.
    Object(Vec<(String, GamepadValue)>),
}

const INDENT: &str = "    ";

impl GamepadValue {
    /// The property of an object, `None` for anything else or a property it does not have.
    pub fn get(&self, key: &str) -> Option<&GamepadValue> {
        match self {
            Self::Object(properties) => properties.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&[(String, GamepadValue)]> {
        match self {
            Self::Object(properties) => Some(properties),
            _ => None,
        }
    }
    pub fn as_number(&self) -> Option<f32> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The value as an expression, objects over several lines, four spaces to a level, as the
    /// HIDL writer lays it out.
    pub fn write(&self) -> String {
        let mut text = String::new();
        self.append(&mut text, 0);
        text
    }
    /// The value as the statement that declares it, `let name = value;`.
    pub fn declaration(&self, name: &str) -> String {
        format!("let {name} = {};", self.write())
    }

    fn append(&self, out: &mut String, depth: usize) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Number(n) => {
                // Rust writes the shortest text that reads back as the same number, and never an exponent.
                if n.is_finite() {
                    out.push_str(&n.to_string());
                } else {
                    out.push('0');
                }
            }
            Self::Text(t) => append_string(out, t),
            Self::List(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    out.push_str(if i > 0 { ",\n" } else { "\n" });
                    indent(out, depth + 1);
                    item.append(out, depth + 1);
                }
                out.push('\n');
                indent(out, depth);
                out.push(']');
            }
            Self::Object(properties) => {
                if properties.is_empty() {
                    out.push_str("{}");
                    return;
                }
                for (i, (key, value)) in properties.iter().enumerate() {
                    out.push_str(if i > 0 { ",\n" } else { "{\n" });
                    indent(out, depth + 1);
                    // A key that is not a plain name is written in quotes, which the reader takes too
                    if GamepadBindings::is_action_name(key) {
                        out.push_str(key);
                    } else {
                        append_string(out, key);
                    }
                    out.push_str(": ");
                    value.append(out, depth + 1);
                }
                out.push('\n');
                indent(out, depth);
                out.push('}');
            }
        }
    }

    /// Reads one value, with nothing after it but whitespace and comments.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut reader = Reader::new(text);
        let value = reader.value()?;
        reader.skip();
        if reader.at < reader.chars.len() {
            return Err(reader.error("there is more after the value"));
        }
        Ok(value)
    }

    /// Reads a file of declarations, `let name = value;` (or `const`), in the order they are in.
    pub fn parse_declarations(text: &str) -> Result<Vec<(String, GamepadValue)>, String> {
        let mut reader = Reader::new(text);
        let mut found = Vec::new();
        loop {
            reader.skip();
            if reader.at >= reader.chars.len() {
                return Ok(found);
            }
            let word = reader.word();
            if !matches!(word.as_str(), "let" | "const" | "var") {
                return Err(reader.error("expected 'let' or 'const'"));
            }
            reader.skip();
            let name = reader.word();
            if name.is_empty() {
                return Err(reader.error("expected the name of a variable"));
            }
            reader.skip();
            if !reader.eat('=') {
                return Err(reader.error("expected '='"));
            }
            let value = reader.value()?;
            reader.skip();
            reader.eat(';');
            found.push((name, value));
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str(INDENT);
    }
}

fn append_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        // The escapes the reader reads back
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Reader {
    chars: Vec<char>,
    at: usize,
}

impl Reader {
    fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            at: 0,
        }
    }

    fn error(&self, what: &str) -> String {
        let line = 1 + self.chars[..self.at.min(self.chars.len())]
            .iter()
            .filter(|&&c| c == '\n')
            .count();
        format!("line {line}: {what}")
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// Whitespace and the comments HIDL has, `//` to the end of the line and `/* */`.
    fn skip(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => self.at += 1,
                Some('/') if self.chars.get(self.at + 1) == Some(&'/') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.at += 1;
                    }
                }
                Some('/') if self.chars.get(self.at + 1) == Some(&'*') => {
                    self.at += 2;
                    while self.at < self.chars.len()
                        && !(self.chars[self.at] == '*' && self.chars.get(self.at + 1) == Some(&'/'))
                    {
                        self.at += 1;
                    }
                    self.at = (self.at + 2).min(self.chars.len());
                }
                _ => return,
            }
        }
    }

    /// A name: letters, digits and underscores.
    fn word(&mut self) -> String {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            self.at += 1;
        }
        self.chars[start..self.at].iter().collect()
    }

    fn value(&mut self) -> Result<GamepadValue, String> {
        self.skip();
        match self.peek() {
            None => Err(self.error("a value is missing")),
            Some('{') => self.object(),
            Some('[') => self.list(),
            Some(quote @ ('"' | '\'')) => self.string(quote).map(GamepadValue::Text),
            Some(c) if c.is_ascii_digit() || c == '-' || c == '.' => self.number(),
            Some(c) if c.is_alphabetic() || c == '_' => {
                let word = self.word();
                match word.as_str() {
                    "true" => Ok(GamepadValue::Bool(true)),
                    "false" => Ok(GamepadValue::Bool(false)),
                    "null" => Ok(GamepadValue::Null),
                    _ => Err(self.error(&format!(
                        "'{word}' is code, and only the data of HIDL is read here"
                    ))),
                }
            }
            Some(c) => Err(self.error(&format!("unexpected '{c}'"))),
        }
    }

    fn number(&mut self) -> Result<GamepadValue, String> {
        let start = self.at;
        if self.peek() == Some('-') {
            self.at += 1;
        }
        while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
            self.at += 1;
        }
        let text: String = self.chars[start..self.at].iter().collect();
        text.parse::<f32>()
            .ok()
            .filter(|n| n.is_finite())
            .map(GamepadValue::Number)
            .ok_or_else(|| self.error(&format!("'{text}' is not a number")))
    }

    fn string(&mut self, quote: char) -> Result<String, String> {
        self.at += 1;
        let mut text = String::new();
        loop {
            match self.peek() {
                None => return Err(self.error("a text is not closed")),
                Some(c) if c == quote => {
                    self.at += 1;
                    return Ok(text);
                }
                Some('\\') => {
                    self.at += 1;
                    match self.peek() {
                        Some('n') => text.push('\n'),
                        Some('r') => text.push('\r'),
                        Some('t') => text.push('\t'),
                        Some(c) => text.push(c),
                        None => return Err(self.error("a text is not closed")),
                    }
                    self.at += 1;
                }
                Some(c) => {
                    text.push(c);
                    self.at += 1;
                }
            }
        }
    }

    fn list(&mut self) -> Result<GamepadValue, String> {
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.skip();
            if self.eat(']') {
                return Ok(GamepadValue::List(items));
            }
            items.push(self.value()?);
            self.skip();
            if !self.eat(',') && self.peek() != Some(']') {
                return Err(self.error("expected ',' or ']'"));
            }
        }
    }

    fn object(&mut self) -> Result<GamepadValue, String> {
        self.at += 1;
        let mut properties: Vec<(String, GamepadValue)> = Vec::new();
        loop {
            self.skip();
            if self.eat('}') {
                return Ok(GamepadValue::Object(properties));
            }
            let key = match self.peek() {
                Some(quote @ ('"' | '\'')) => self.string(quote)?,
                Some(c) if c.is_alphanumeric() || c == '_' => self.word(),
                _ => return Err(self.error("expected the name of a property")),
            };
            self.skip();
            if !self.eat(':') {
                return Err(self.error("expected ':'"));
            }
            let value = self.value()?;
            // The last of two properties of one name is the one that counts
            properties.retain(|(k, _)| *k != key);
            properties.push((key, value));
            self.skip();
            if !self.eat(',') && self.peek() != Some('}') {
                return Err(self.error("expected ',' or '}'"));
            }
        }
    }
}

const KEY_DEADZONE: &str = "deadzone";
const KEY_STICK_THRESHOLD: &str = "stick_threshold";
const KEY_TRIGGER_THRESHOLD: &str = "trigger_threshold";
const KEY_TRIGGER_DEADZONE: &str = "trigger_deadzone";
const KEY_DEADZONE_MODE: &str = "deadzone_mode";
const KEY_ACTIONS: &str = "actions";
const KEY_DEFAULTS: &str = "defaults";
const KEY_PADS: &str = "pads";
const KEY_NAME: &str = "name";
const KEY_BINDINGS: &str = "bindings";
const SLOT_PREFIX: &str = "pad";

impl GamepadBindings {
    /// These bindings as a HIDL object, to be written by itself or as part of something bigger,
    /// such as all the settings of a game. The settings C# does not have (the dead zone of the
    /// triggers, an axial dead zone) are only there when they are not what they are by default,
    /// so a file of the default kind is one C# reads as well.
    pub fn to_value(&self) -> GamepadValue {
        let mut properties = vec![
            (KEY_DEADZONE.to_owned(), GamepadValue::Number(self.deadzone)),
            (
                KEY_STICK_THRESHOLD.to_owned(),
                GamepadValue::Number(self.stick_threshold),
            ),
            (
                KEY_TRIGGER_THRESHOLD.to_owned(),
                GamepadValue::Number(self.trigger_threshold),
            ),
        ];
        if self.trigger_deadzone != 0. {
            properties.push((
                KEY_TRIGGER_DEADZONE.to_owned(),
                GamepadValue::Number(self.trigger_deadzone),
            ));
        }
        if self.deadzone_mode == DeadzoneMode::Axial {
            properties.push((
                KEY_DEADZONE_MODE.to_owned(),
                GamepadValue::Text("axial".to_owned()),
            ));
        }
        let saved = self
            .action_names()
            .into_iter()
            .map(|action| (action.to_owned(), GamepadValue::Text(self.describe(action))))
            .collect();
        properties.push((KEY_ACTIONS.to_owned(), GamepadValue::Object(saved)));
        GamepadValue::Object(properties)
    }

    /// Takes over what a HIDL object says, see [`Self::to_value`]. What it does not mention stays
    /// as it is, an action the file has never heard of (added to the game after it was saved) keeps
    /// what it is bound to here. Inputs that go by a name nobody knows are reported, and the
    /// combination they are part of is skipped.
    ///
    /// `problems` gets a line for everything in the object that could not be made sense of.
    pub fn apply_value(&mut self, value: &GamepadValue, problems: &mut Vec<String>) {
        let GamepadValue::Object(_) = value else {
            return;
        };
        if let Some(n) = value.get(KEY_DEADZONE).and_then(GamepadValue::as_number) {
            self.deadzone = n.clamp(0., 0.95);
        }
        if let Some(n) = value.get(KEY_STICK_THRESHOLD).and_then(GamepadValue::as_number) {
            self.stick_threshold = n.clamp(0.05, 1.);
        }
        if let Some(n) = value.get(KEY_TRIGGER_THRESHOLD).and_then(GamepadValue::as_number) {
            self.trigger_threshold = n.clamp(0.05, 1.);
        }
        if let Some(n) = value.get(KEY_TRIGGER_DEADZONE).and_then(GamepadValue::as_number) {
            self.trigger_deadzone = n.clamp(0., 0.95);
        }
        match value.get(KEY_DEADZONE_MODE).and_then(GamepadValue::as_text) {
            Some(mode) if mode.eq_ignore_ascii_case("radial") => {
                self.deadzone_mode = DeadzoneMode::Radial
            }
            Some(mode) if mode.eq_ignore_ascii_case("axial") => {
                self.deadzone_mode = DeadzoneMode::Axial
            }
            Some(mode) => problems.push(format!("'{mode}' isn't a way to cut a dead zone.")),
            None => {}
        }
        let Some(GamepadValue::Object(saved)) = value.get(KEY_ACTIONS) else {
            return;
        };
        for (action, inputs) in saved {
            match inputs {
                GamepadValue::Text(names) => self.apply_description(action, names, problems),
                _ => problems.push(format!("The inputs of '{action}' aren't a text.")),
            }
        }
    }
}

impl Gamepads {
    /// Everything there is to save as a HIDL object, the default bindings, and the bindings of
    /// every slot together with the name of the device that was last in it.
    pub fn to_value(&self) -> GamepadValue {
        let pads = self
            .slots
            .iter()
            .map(|pad| {
                (
                    format!("{SLOT_PREFIX}{}", pad.slot),
                    GamepadValue::Object(vec![
                        (KEY_NAME.to_owned(), GamepadValue::Text(pad.name.clone())),
                        (KEY_BINDINGS.to_owned(), pad.bindings.to_value()),
                    ]),
                )
            })
            .collect();
        GamepadValue::Object(vec![
            (KEY_DEFAULTS.to_owned(), self.default_bindings.to_value()),
            (KEY_PADS.to_owned(), GamepadValue::Object(pads)),
        ])
    }

    /// Takes over what [`Self::to_value`] gave at some point. Slots the object has bindings for but
    /// that no gamepad has taken yet are made, so the bindings are there when one is plugged in.
    /// Whatever the object does not mention stays as it is, an action added to the game since it was
    /// saved keeps its default.
    ///
    /// `problems` gets a line for everything in the object that could not be made sense of.
    pub fn apply(&mut self, value: &GamepadValue, problems: &mut Vec<String>) {
        let GamepadValue::Object(_) = value else {
            return;
        };
        if let Some(defaults @ GamepadValue::Object(_)) = value.get(KEY_DEFAULTS) {
            self.default_bindings.apply_value(defaults, problems);
        }
        let Some(GamepadValue::Object(saved)) = value.get(KEY_PADS) else {
            return;
        };
        for (key, pad) in saved {
            let slot = key
                .strip_prefix(SLOT_PREFIX)
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|&n| n <= crate::gamepad::SLOT_AT_MOST);
            let (Some(slot), GamepadValue::Object(_)) = (slot, pad) else {
                problems.push(format!("'{key}' isn't the slot of a gamepad."));
                continue;
            };
            // Slots are their place in the list, so the ones in between have to be there too.
            self.ensure_slots(slot + 1);
            let gamepad = &mut self.slots[slot];

            // A gamepad that is plugged in knows its name better than a file does.
            if !gamepad.is_connected()
                && let Some(name) = pad.get(KEY_NAME).and_then(GamepadValue::as_text)
            {
                gamepad.name = Self::sanitize(name);
                gamepad.kind = GamepadKind::detect(&gamepad.name);
            }
            if let Some(bindings @ GamepadValue::Object(_)) = pad.get(KEY_BINDINGS) {
                gamepad.bindings.apply_value(bindings, problems);
            }
        }
    }

    /// Everything there is to save as the text of a HIDL file, see [`Self::to_value`].
    pub fn to_text(&self) -> String {
        let mut text = self.to_value().declaration(FILE_VARIABLE);
        text.push('\n');
        text
    }

    /// Loads the bindings of every gamepad from the text of a HIDL file, what [`Self::to_text`]
    /// wrote or a file somebody wrote by hand. Nothing changes if the file cannot be read, and a
    /// file that only gets some things wrong is taken over for the rest.
    ///
    /// `problems` gets what was wrong with the file, if anything. Returns whether the file
    /// declared the gamepads.
    pub fn load_text(&mut self, text: &str, problems: &mut Vec<String>) -> bool {
        let declarations = match GamepadValue::parse_declarations(text) {
            Ok(declarations) => declarations,
            Err(why) => {
                problems.push(format!("The file couldn't be evaluated: {why}"));
                return false;
            }
        };
        // The last of two declarations of one name is the one a script is left with
        let Some((_, value @ GamepadValue::Object(_))) = declarations
            .iter()
            .rev()
            .find(|(name, _)| name == FILE_VARIABLE)
        else {
            problems.push(format!("The file doesn't declare '{FILE_VARIABLE}'."));
            return false;
        };
        self.apply(value, problems);
        true
    }

    /// Saves the bindings of every gamepad to a HIDL file; the old one stays if the write fails.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        let mut partial = path.as_os_str().to_owned();
        partial.push(".tmp");
        let partial = std::path::PathBuf::from(partial);
        std::fs::write(&partial, self.to_text())?;
        std::fs::rename(&partial, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&partial);
        })
    }

    /// Loads what [`Self::save`] wrote, see [`Self::load_text`]. Nothing changes if the file is not there.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load(&mut self, path: &std::path::Path, problems: &mut Vec<String>) -> bool {
        match std::fs::read(path) {
            Ok(bytes) => self.load_text(&String::from_utf8_lossy(&bytes), problems),
            Err(_) => {
                problems.push(format!("There is no file at '{}'.", path.display()));
                false
            }
        }
    }
}
