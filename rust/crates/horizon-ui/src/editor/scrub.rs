//! Numbers that can be held: `Alt` and a drag across a number in the text rolls it. The whole drag is one
//! undo step, a range behind the type, as in `speed: float in 0 to 9 = 4.5`, stops it at its ends, and the
//! host hears of the newest value at most [`SCRUB_PUBLISHES_PER_SECOND`] times a second, to reload a running
//! game.

use super::*;

/// How often at most a drag tells the host of a new value.
pub const SCRUB_PUBLISHES_PER_SECOND: f32 = 15.0;
/// How far the pointer moves before an `Alt` press on a number is a drag and no longer a click.
const SLOP: f32 = 3.0;
/// The pixels of one step.
const PIXELS_PER_STEP: f32 = 2.0;

/// A number as it is after (or during) a drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrubbedNumber {
    pub line: usize,
    /// The byte column the number starts at, its sign included.
    pub column: usize,
    /// The bytes it takes, a unit suffix such as `fr` or `px` not included.
    pub length: usize,
    pub value: f64,
    /// The drag is over and the value is what stays.
    pub done: bool,
}

/// A number found in a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Literal {
    pub start: usize,
    pub end: usize,
    pub value: f64,
    pub decimals: usize,
}

#[derive(Debug)]
struct Drag {
    line: usize,
    literal: Literal,
    length: usize,
    press: Vec2,
    active: bool,
    changed: bool,
    value: f64,
    range: (f64, f64),
}

#[derive(Debug, Default)]
pub(super) struct Scrub {
    drag: Option<Drag>,
    published: Option<ScrubbedNumber>,
    waiting: Option<ScrubbedNumber>,
    since: f32,
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

/// The number at byte `column` of `line` (on it, or right after it). A unit suffix belongs to the number for
/// the pointer but not to the text that is rewritten. Hexadecimal and names such as `vec2` are left alone.
pub(super) fn number_at(line: &str, column: usize) -> Option<Literal> {
    let bytes = line.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_digit() || (at > 0 && is_word(bytes[at - 1])) {
            at += 1;
            continue;
        }
        let start = at;
        if bytes[at] == b'0' && matches!(bytes.get(at + 1), Some(b'x' | b'X' | b'b' | b'B')) {
            while at < bytes.len() && is_word(bytes[at]) {
                at += 1;
            }
            continue;
        }
        let mut end = at;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
            end += 1;
        }
        let mut decimals = 0;
        if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
            end += 1;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
                decimals += 1;
            }
        }
        let mut suffix_end = end;
        while suffix_end < bytes.len() && is_word(bytes[suffix_end]) {
            suffix_end += 1;
        }
        if column >= start && column <= suffix_end {
            // A minus is the number's sign when nothing it could subtract from is before it.
            let mut signed = start;
            if start > 0 && bytes[start - 1] == b'-' {
                let before = line[..start - 1].trim_end().bytes().next_back();
                if before.is_none_or(|b| b"=(,:[{<>+-*/?&|!".contains(&b)) {
                    signed = start - 1;
                }
            }
            let digits: String = line[signed..end].chars().filter(|&c| c != '_').collect();
            return digits.parse().ok().map(|value| Literal {
                start: signed,
                end,
                value,
                decimals,
            });
        }
        at = suffix_end.max(at + 1);
    }
    None
}

/// The bounds of a value that a range stands in front of, as in `n: int in 1 to 5 = `. An end that is left out
/// or no plain number stops nothing. `1..5` ends before 5, so its last value is one `step` below.
pub(super) fn range_in_front(text: &str, step: f64) -> Option<(f64, f64)> {
    let text = text.trim_end().strip_suffix('=')?;
    let ends = &text[text.rfind(" in ")? + " in ".len()..];
    if ends.contains(['=', ',', ';', ':']) {
        return None;
    }
    let number = |end: &str| {
        let end = end.trim();
        end.trim_end_matches(|c: char| c.is_ascii_alphabetic()).parse::<f64>().ok()
    };
    let (first, last) = match ends.split_once(" to ") {
        Some((first, last)) => (number(first), number(last)),
        None => {
            let (first, last) = ends.split_once("..")?;
            (number(first), number(last).map(|last| last - step))
        }
    };
    let (first, last) = (first.unwrap_or(f64::MIN), last.unwrap_or(f64::MAX));
    (first <= last).then_some((first, last))
}

fn format_number(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    // Never "-0" or "-0.00".
    match text.strip_prefix('-') {
        Some(rest) if rest.bytes().all(|b| b == b'0' || b == b'.') => rest.to_owned(),
        _ => text,
    }
}

impl CodeEditor {
    /// The newest value a drag over a number has given, if the host has not taken it. While the drag runs it
    /// comes at most 15 times a second; the last one has [`done`](ScrubbedNumber::done).
    pub fn take_scrubbed_number(&mut self) -> Option<ScrubbedNumber> {
        self.scrub.published.take()
    }

    /// Whether a number is being dragged.
    #[must_use]
    pub fn is_scrubbing(&self) -> bool {
        self.scrub.drag.as_ref().is_some_and(|d| d.active)
    }

    /// Takes an `Alt` press at `position` of the text if there is a number there.
    pub(super) fn begin_scrub(&mut self, position: TextPosition, point: Vec2) -> bool {
        if self.read_only || position.line >= self.doc.line_count() {
            return false;
        }
        let line = self.doc.line_at(position.line);
        let Some(literal) = number_at(line, position.column) else {
            return false;
        };
        let step = 10f64.powi(-(literal.decimals as i32));
        let range = range_in_front(&line[..literal.start], step).unwrap_or((f64::MIN, f64::MAX));
        self.scrub.drag = Some(Drag {
            line: position.line,
            length: literal.end - literal.start,
            value: literal.value,
            literal,
            press: point,
            active: false,
            changed: false,
            range,
        });
        true
    }

    /// Route an event to the drag, if one is under way. Says whether it was the drag's.
    pub(super) fn scrub_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        if self.scrub.drag.is_none() {
            return false;
        }
        let modifiers = event.modifiers;
        match &event.event {
            InputEvent::Pointer(p) => match p.phase {
                Phase::Move => self.move_scrub(ctx, p.position, modifiers),
                Phase::Up => {
                    let click = self.scrub.drag.as_ref().is_some_and(|d| !d.active);
                    if click {
                        // Not a drag after all: what Alt+click always did.
                        let font = ctx.font.clone();
                        let at = self.pointer_position(ctx.bounds, &font, p.position);
                        self.doc.add_caret(at);
                    }
                    self.finish_scrub(ctx);
                    ctx.release();
                }
                Phase::Cancel => {
                    self.cancel_scrub(ctx);
                    ctx.release();
                }
                Phase::Down => return false,
                #[allow(unreachable_patterns)]
                _ => return false,
            },
            InputEvent::MouseMotion(point) => self.move_scrub(ctx, *point, modifiers),
            InputEvent::Focus(false) => {
                self.finish_scrub(ctx);
                return false;
            }
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } => {
                self.cancel_scrub(ctx);
                ctx.release();
            }
            // Typing while the button is held does not reach the text under the drag.
            InputEvent::Key { .. } | InputEvent::Text(_) | InputEvent::Paste(_) => {}
            _ => return false,
        }
        ctx.consume();
        true
    }

    fn move_scrub(
        &mut self,
        ctx: &mut EventCtx,
        point: Vec2,
        modifiers: horizon_input::Modifiers,
    ) {
        let Some(drag) = self.scrub.drag.as_mut() else {
            return;
        };
        let travel = point.x - drag.press.x;
        if !drag.active {
            if travel.abs() < SLOP {
                return;
            }
            drag.active = true;
            self.doc.begin_undo_group();
        }
        let mut decimals = drag.literal.decimals;
        let mut step = 10f64.powi(-(decimals as i32));
        if modifiers.shift {
            step *= 10.0;
        } else if (modifiers.control || modifiers.primary()) && decimals > 0 {
            step *= 0.1;
            decimals += 1;
        }
        let steps = f64::from((travel / PIXELS_PER_STEP).trunc());
        let value = (drag.literal.value + steps * step).clamp(drag.range.0, drag.range.1);
        let text = format_number(value, decimals);
        let (line, start, length) = (drag.line, drag.literal.start, drag.length);
        if line >= self.doc.line_count()
            || self.doc.line_at(line).get(start..start + length) == Some(text.as_str())
        {
            return;
        }
        drag.value = text.parse().unwrap_or(value);
        drag.length = text.len();
        drag.changed = true;
        let value = drag.value;
        self.apply_edit(&horizon_text::TextEdit {
            start: TextPosition::new(line, start),
            end: TextPosition::new(line, start + length),
            text,
        });
        self.publish_scrub(
            ctx,
            ScrubbedNumber {
                line,
                column: start,
                length: self.scrub.drag.as_ref().map_or(length, |d| d.length),
                value,
                done: false,
            },
        );
        ctx.redraw();
    }

    fn publish_scrub(&mut self, ctx: &mut EventCtx, number: ScrubbedNumber) {
        let interval = 1.0 / SCRUB_PUBLISHES_PER_SECOND;
        if self.scrub.since >= interval {
            self.scrub.since = 0.0;
            self.scrub.published = Some(number);
            self.scrub.waiting = None;
        } else {
            self.scrub.waiting = Some(number);
            ctx.redraw_after(interval - self.scrub.since);
        }
    }

    /// Publishes a value that was waiting for its turn.
    pub(super) fn tick_scrub(&mut self, ctx: &mut EventCtx, dt: f32) {
        let interval = 1.0 / SCRUB_PUBLISHES_PER_SECOND;
        self.scrub.since = (self.scrub.since + dt.max(0.0)).min(interval);
        if self.scrub.waiting.is_some() {
            if self.scrub.since >= interval {
                self.scrub.since = 0.0;
                self.scrub.published = self.scrub.waiting.take();
                ctx.redraw();
            } else {
                ctx.redraw_after(interval - self.scrub.since);
            }
        }
    }

    fn finish_scrub(&mut self, ctx: &mut EventCtx) {
        if self.scrub.drag.is_some() {
            self.end_scrub();
            ctx.redraw();
        }
    }

    /// The number keeps the value it has reached, as one undo step.
    pub(super) fn end_scrub(&mut self) {
        let Some(drag) = self.scrub.drag.take() else {
            return;
        };
        if drag.active {
            self.doc.end_undo_group();
        }
        if drag.changed {
            self.scrub.waiting = None;
            self.scrub.published = Some(ScrubbedNumber {
                line: drag.line,
                column: drag.literal.start,
                length: drag.length,
                value: drag.value,
                done: true,
            });
        }
    }

    fn cancel_scrub(&mut self, ctx: &mut EventCtx) {
        let Some(drag) = self.scrub.drag.take() else {
            return;
        };
        if drag.active {
            self.doc.end_undo_group();
        }
        if drag.changed {
            self.doc.undo();
            self.ensure_highlight();
            self.scrub.waiting = None;
            self.scrub.published = Some(ScrubbedNumber {
                line: drag.line,
                column: drag.literal.start,
                length: drag.literal.end - drag.literal.start,
                value: drag.literal.value,
                done: true,
            });
        }
        ctx.redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_numbers_with_signs_and_units() {
        let line = "jump_speed = -340.5px; let v2 = x - 7; let c = 0xff00aa";
        let jump = number_at(line, line.find("340").unwrap()).unwrap();
        assert_eq!(&line[jump.start..jump.end], "-340.5");
        assert_eq!(jump.value, -340.5);
        assert_eq!(jump.decimals, 1);
        // On the unit counts as on the number.
        assert_eq!(number_at(line, line.find("px").unwrap() + 1), Some(jump));
        let seven = number_at(line, line.find('7').unwrap()).unwrap();
        assert_eq!(&line[seven.start..seven.end], "7", "a subtraction is not a sign");
        assert_eq!(number_at(line, line.find("v2").unwrap() + 1), None);
        assert_eq!(number_at(line, line.find("ff00").unwrap()), None);
    }

    #[test]
    fn a_range_behind_the_type_holds_the_number() {
        let range = |line: &str| range_in_front(line, 1.0);
        let all = (f64::MIN, f64::MAX);
        assert_eq!(range("    let speed: int in 0 to 900 = "), Some((0.0, 900.0)));
        assert_eq!(range("time: float in -1.5s to 2s ="), Some((-1.5, 2.0)));
        assert_eq!(range("part: int in 0..10 = "), Some((0.0, 9.0)), "`..` ends before its last number");
        assert_eq!(range("money: int in 0.. = "), Some((0.0, all.1)));
        assert_eq!(range("health: int in 0 to max = "), Some((0.0, all.1)), "an end that isn't known here stops nothing");
        // What has a range is another value of the line, or the number is one of its ends.
        assert_eq!(range("func f(a: int in 0 to 5 = 3, b: int = "), None);
        assert_eq!(range("a: int in 0 to "), None);
        assert_eq!(range("let is_in = x in 0 to 5; let far = "), None);
        assert_eq!(range("a: int = "), None);
    }

    #[test]
    fn never_writes_a_negative_zero() {
        assert_eq!(format_number(-0.0, 0), "0");
        assert_eq!(format_number(-0.001, 2), "0.00");
        assert_eq!(format_number(-1.0, 1), "-1.0");
    }
}
