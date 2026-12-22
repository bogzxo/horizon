//! The bytes a terminal sends for keys, read as keys: what the line editor of a program hears and nothing else.
//!
//! A [`LineInput`] knows nothing of the screen or of the line being edited. It is handed what a read returned, which may
//! end in the middle of a character or of an escape sequence, and hands back the keys that are whole. What is left over
//! waits for the next read, so a paste or a slow link can cut the input anywhere.
//!
//! The sequences are the ones the C# `TerminalLineEditor` knows: the arrows, Home, End, Delete, control or alt with the
//! left and right arrows, and the old alt-b and alt-f. A sequence it does not know is read and let go of.

/// The most characters an escape sequence is waited for, so one that never ends can't swallow what is typed.
const MOST_ESCAPE: usize = 12;

/// How long an escape that nothing follows waits, in seconds, before it is let go of as the Escape key.
pub const ESCAPE_WAIT: f32 = 0.25;

/// A key as a line editor takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKey {
    /// A character to put in the line.
    Char(char),
    /// Return, or a line feed.
    Enter,
    /// Backspace, or control with H.
    Backspace,
    /// Delete, the one under the caret.
    Delete,
    /// Tab, which takes the completion.
    Tab,
    Left,
    Right,
    Up,
    Down,
    /// Home, or control with A.
    Home,
    /// End, or control with E.
    End,
    /// Control or alt with the left arrow, or alt with B.
    WordLeft,
    /// Control or alt with the right arrow, or alt with F.
    WordRight,
    /// Control with U, which clears what is before the caret.
    ClearBefore,
    /// Control with W, which takes the word before the caret off.
    DeleteWord,
    /// Control with C, which gives the line up.
    Interrupt,
    /// Control with L, which clears the screen.
    ClearScreen,
}

/// Bytes in, keys out, across reads.
#[derive(Clone, Debug, Default)]
pub struct LineInput {
    /// The start of a character a read ended in the middle of, at most three bytes.
    partial: Vec<u8>,
    /// The escape sequence being gathered.
    escape: String,
    /// How long the escape has been alone.
    waited: f32,
}

impl LineInput {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the input is in the middle of a character or an escape sequence.
    #[must_use]
    pub fn is_pending(&self) -> bool {
        !self.partial.is_empty() || !self.escape.is_empty()
    }

    /// Lets go of what is half read.
    pub fn reset(&mut self) {
        self.partial.clear();
        self.escape.clear();
        self.waited = 0.0;
    }

    /// Time passing. An escape that nothing came after for [`ESCAPE_WAIT`] seconds was the Escape key and not the start
    /// of a sequence, so it is let go of and does not swallow the key typed next. Returns whether it was.
    pub fn tick(&mut self, dt: f32) -> bool {
        if self.escape != "\u{1b}" {
            self.waited = 0.0;
            return false;
        }
        self.waited += dt;
        if self.waited < ESCAPE_WAIT {
            return false;
        }
        self.reset();
        true
    }

    /// The keys in what was read, the keys of an earlier read it completes among them.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<LineKey> {
        let mut keys = Vec::new();
        self.waited = 0.0;
        let text = self.decode(bytes);
        for c in text.chars() {
            if let Some(key) = self.take(c) {
                keys.push(key);
            }
        }
        keys
    }

    /// The characters in what was read, a character cut by the end of it kept for the next read. A byte that is no part
    /// of any character is the replacement character.
    fn decode(&mut self, bytes: &[u8]) -> String {
        let mut data = std::mem::take(&mut self.partial);
        data.extend_from_slice(bytes);
        let mut text = String::with_capacity(data.len());
        let mut rest = data.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    break;
                }
                Err(error) => {
                    let good = error.valid_up_to();
                    text.push_str(&String::from_utf8_lossy(&rest[..good]));
                    match error.error_len() {
                        // The beginning of a character the next read finishes
                        None => {
                            self.partial = rest[good..].to_vec();
                            break;
                        }
                        Some(bad) => {
                            text.push('\u{fffd}');
                            rest = &rest[good + bad..];
                        }
                    }
                }
            }
        }
        text
    }

    fn take(&mut self, c: char) -> Option<LineKey> {
        // An escape sequence is gathered until its last character, a letter or a tilde
        if !self.escape.is_empty() || c == '\u{1b}' {
            if c == '\u{1b}' && !self.escape.is_empty() {
                // An escape in the middle of one starts over, so a sequence that was cut short does not eat the next
                self.escape.clear();
            }
            self.escape.push(c);
            let length = self.escape.chars().count();
            if length == 1 || (length == 2 && (c == '[' || c == 'O')) {
                return None;
            }
            // Escape and any other character is alt with it
            let alt = length == 2;
            if !alt && !(c.is_alphabetic() || c == '~') && length < MOST_ESCAPE {
                return None;
            }
            let sequence = std::mem::take(&mut self.escape);
            return Self::sequence(&sequence);
        }

        match c {
            '\r' | '\n' => Some(LineKey::Enter),
            '\u{7f}' | '\u{8}' => Some(LineKey::Backspace),
            '\t' => Some(LineKey::Tab),
            '\u{1}' => Some(LineKey::Home),
            '\u{5}' => Some(LineKey::End),
            '\u{3}' => Some(LineKey::Interrupt),
            '\u{15}' => Some(LineKey::ClearBefore),
            '\u{c}' => Some(LineKey::ClearScreen),
            '\u{17}' => Some(LineKey::DeleteWord),
            c if c.is_control() => None,
            c => Some(LineKey::Char(c)),
        }
    }

    fn sequence(sequence: &str) -> Option<LineKey> {
        Some(match sequence {
            "\u{1b}[D" | "\u{1b}OD" => LineKey::Left,
            "\u{1b}[C" | "\u{1b}OC" => LineKey::Right,
            "\u{1b}[1;5D" | "\u{1b}[1;3D" | "\u{1b}b" => LineKey::WordLeft,
            "\u{1b}[1;5C" | "\u{1b}[1;3C" | "\u{1b}f" => LineKey::WordRight,
            "\u{1b}[H" | "\u{1b}OH" | "\u{1b}[1~" => LineKey::Home,
            "\u{1b}[F" | "\u{1b}OF" | "\u{1b}[4~" => LineKey::End,
            "\u{1b}[3~" => LineKey::Delete,
            "\u{1b}[A" | "\u{1b}OA" => LineKey::Up,
            "\u{1b}[B" | "\u{1b}OB" => LineKey::Down,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[&[u8]]) -> Vec<LineKey> {
        let mut input = LineInput::new();
        bytes.iter().flat_map(|part| input.read(part)).collect()
    }

    #[test]
    fn a_sequence_cut_anywhere_is_read_whole() {
        let whole = "a\u{1b}[1;5Db".as_bytes();
        for cut in 0..=whole.len() {
            let found = keys(&[&whole[..cut], &whole[cut..]]);
            assert_eq!(
                found,
                [LineKey::Char('a'), LineKey::WordLeft, LineKey::Char('b')],
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn a_character_cut_between_its_bytes_is_one_character() {
        let bytes = "a😀é".as_bytes();
        for cut in 0..=bytes.len() {
            let found = keys(&[&bytes[..cut], &bytes[cut..]]);
            assert_eq!(
                found,
                [LineKey::Char('a'), LineKey::Char('😀'), LineKey::Char('é')],
                "cut at {cut}"
            );
        }
        // One byte at a time
        let slices: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(keys(&slices).len(), 3);
    }

    #[test]
    fn a_byte_that_is_no_character_is_the_replacement_and_the_rest_goes_on() {
        let found = keys(&[b"a\xffb\xe2\x82"]);
        assert_eq!(
            found,
            [
                LineKey::Char('a'),
                LineKey::Char('\u{fffd}'),
                LineKey::Char('b')
            ]
        );
        // The cut character that never gets its end is the replacement too, when something else follows
        let mut input = LineInput::new();
        assert!(input.read(b"\xe2\x82").is_empty());
        assert_eq!(
            input.read(b"x"),
            [LineKey::Char('\u{fffd}'), LineKey::Char('x')]
        );
    }

    #[test]
    fn the_keys_are_the_ones_the_old_terminal_editor_knew() {
        let found = keys(&[
            b"\r\x7f\x08\t\x01\x05\x03\x15\x0c\x17\x1b[D\x1bOC\x1b[A\x1bOB\x1b[H\x1b[4~\x1b[3~\x1b[1;3D\x1bf",
        ]);
        assert_eq!(
            found,
            [
                LineKey::Enter,
                LineKey::Backspace,
                LineKey::Backspace,
                LineKey::Tab,
                LineKey::Home,
                LineKey::End,
                LineKey::Interrupt,
                LineKey::ClearBefore,
                LineKey::ClearScreen,
                LineKey::DeleteWord,
                LineKey::Left,
                LineKey::Right,
                LineKey::Up,
                LineKey::Down,
                LineKey::Home,
                LineKey::End,
                LineKey::Delete,
                LineKey::WordLeft,
                LineKey::WordRight,
            ]
        );
    }

    #[test]
    fn what_is_not_known_is_let_go_of_and_does_not_eat_the_next_key() {
        // An unknown sequence, an alt with a digit, and a control character nobody maps
        assert_eq!(keys(&[b"\x1b[99~x"]), [LineKey::Char('x')]);
        assert_eq!(keys(&[b"\x1b1x"]), [LineKey::Char('x')]);
        assert_eq!(keys(&[b"\x02y"]), [LineKey::Char('y')]);
        // An escape in the middle of a sequence starts a new one
        assert_eq!(
            keys(&[b"\x1b[1\x1b[Dz"]),
            [LineKey::Left, LineKey::Char('z')]
        );
        // One that never ends is let go of at its most, twelve characters
        assert_eq!(keys(&[b"\x1b[;;;;;;;;;;x"]), [LineKey::Char('x')]);
    }

    #[test]
    fn a_lone_escape_is_let_go_of_after_a_while() {
        let mut input = LineInput::new();
        assert!(input.read(b"\x1b").is_empty());
        assert!(input.is_pending());
        assert!(!input.tick(0.1));
        assert!(input.tick(0.2));
        assert!(!input.is_pending());
        assert_eq!(input.read(b"x"), [LineKey::Char('x')]);

        // A sequence that is under way is not let go of
        input.read(b"\x1b[");
        assert!(!input.tick(5.0));
        assert_eq!(input.read(b"A"), [LineKey::Up]);
    }
}
