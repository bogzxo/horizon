//! The bytes a terminal sends for keys read back into keys, for a program with no shell between it and the pane. The
//! arrows and the rest of the legacy sequences with their modifiers (`ESC [ 1 ; 5 A` is control and up), control and a
//! letter, alt as escape first, a paste as the text it was. The C# `TerminalTuiKeys`.

use horizon_hidl::Value;

/// A key as a program gets it, `{ name, text, ctrl, alt, shift }`: the name is what it is (`up`, `enter`, `a`, `f5`) and
/// the text what it types (empty for none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuiKey {
    pub name: String,
    pub text: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl TuiKey {
    fn new(name: &str, text: &str, ctrl: bool, alt: bool, shift: bool) -> Self {
        Self {
            name: name.to_owned(),
            text: text.to_owned(),
            ctrl,
            alt,
            shift,
        }
    }

    fn named(name: &str) -> Self {
        Self::new(name, "", false, false, false)
    }

    /// The object a program's `on_key` is given.
    #[must_use]
    pub fn to_value(&self) -> Value {
        Value::Object(vec![
            ("name".to_owned(), Value::String(self.name.clone())),
            ("text".to_owned(), Value::String(self.text.clone())),
            ("ctrl".to_owned(), Value::Bool(self.ctrl)),
            ("alt".to_owned(), Value::Bool(self.alt)),
            ("shift".to_owned(), Value::Bool(self.shift)),
        ])
    }
}

const PASTE_START: &str = "\u{1b}[200~";
const PASTE_END: &str = "\u{1b}[201~";

fn starts_with(chars: &[char], at: usize, text: &str) -> bool {
    let mut wanted = text.chars();
    let mut index = at;
    loop {
        match wanted.next() {
            None => return true,
            Some(c) => {
                if chars.get(index) != Some(&c) {
                    return false;
                }
                index += 1;
            }
        }
    }
}

fn find(chars: &[char], text: &str, from: usize) -> Option<usize> {
    (from..chars.len()).find(|&at| starts_with(chars, at, text))
}

/// The keys in what was sent.
#[must_use]
pub fn parse_keys(bytes: &str) -> Vec<TuiKey> {
    let chars: Vec<char> = bytes.chars().collect();
    let mut keys = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];

        // A paste, all of it the text of one key
        if starts_with(&chars, i, PASTE_START) {
            let start = i + PASTE_START.chars().count();
            let end = find(&chars, PASTE_END, start);
            let pasted: String = chars[start..end.unwrap_or(chars.len())].iter().collect();
            keys.push(TuiKey::new("paste", &pasted, false, false, false));
            i = end.map_or(chars.len(), |end| end + PASTE_END.chars().count());
            continue;
        }

        if c == '\u{1b}' {
            // Escape on its own
            if i + 1 >= chars.len() {
                keys.push(TuiKey::named("escape"));
                i += 1;
                continue;
            }

            let next = chars[i + 1];
            if next == '[' || next == 'O' {
                let start = i + 2;
                let mut at = start;
                while at < chars.len() && (chars[at].is_ascii_digit() || chars[at] == ';') {
                    at += 1;
                }
                // A sequence that stops short is not a key yet, and is dropped
                if at >= chars.len() {
                    break;
                }
                let parameters: String = chars[start..at].iter().collect();
                keys.push(sequence(&parameters, chars[at]));
                i = at + 1;
                continue;
            }

            // Alt and a key
            let inner = parse_keys(&next.to_string());
            if let [only] = inner.as_slice() {
                let mut key = only.clone();
                key.alt = true;
                keys.push(key);
            }
            i += 2;
            continue;
        }

        i += 1;
        keys.push(match c {
            '\r' | '\n' => TuiKey::named("enter"),
            '\t' => TuiKey::named("tab"),
            '\u{7f}' | '\u{8}' => TuiKey::named("backspace"),
            '\0' => TuiKey::new("space", "", true, false, false),
            c if c < ' ' => {
                let letter = char::from_u32(u32::from('a') + u32::from(c) - 1).unwrap_or('?');
                TuiKey::new(&letter.to_string(), "", true, false, false)
            }
            ' ' => TuiKey::new("space", " ", false, false, false),
            c => TuiKey::new(
                &c.to_lowercase().collect::<String>(),
                &c.to_string(),
                false,
                false,
                c.is_uppercase(),
            ),
        });
    }
    keys
}

/// `ESC [ ... final`, the arrows, home and end, the function keys, with modifiers after a `;`.
fn sequence(parameters: &str, last: char) -> TuiKey {
    let parts: Vec<&str> = parameters.split(';').collect();
    let modifier = parts
        .get(1)
        .and_then(|part| part.parse::<i32>().ok())
        .map_or(0, |m| m - 1);
    let mut shift = modifier & 1 != 0;
    let alt = modifier & 2 != 0;
    let ctrl = modifier & 4 != 0;
    let number = parts
        .first()
        .and_then(|part| part.parse::<i32>().ok())
        .unwrap_or(0);

    let name = match last {
        'A' => "up",
        'B' => "down",
        'C' => "right",
        'D' => "left",
        'H' => "home",
        'F' => "end",
        'P' => "f1",
        'Q' => "f2",
        'R' => "f3",
        'S' => "f4",
        'Z' => "tab",
        '~' => match number {
            1 | 7 => "home",
            2 => "insert",
            3 => "delete",
            4 | 8 => "end",
            5 => "pgup",
            6 => "pgdn",
            15 => "f5",
            17 => "f6",
            18 => "f7",
            19 => "f8",
            20 => "f9",
            21 => "f10",
            23 => "f11",
            24 => "f12",
            _ => "unknown",
        },
        _ => "unknown",
    };

    // Shift and tab comes as its own sequence
    if last == 'Z' {
        shift = true;
    }
    TuiKey::new(name, "", ctrl, alt, shift)
}
