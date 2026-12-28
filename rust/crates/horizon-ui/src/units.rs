//! What the numbers of a program count, and how somebody reads and types them.
//!
//! A program keeps the number it calculates with. Whoever edits it sees a share in percent, the wind in metres a second or a time
//! of day on a clock, and types it the same way.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

/// What a number counts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unit {
    pub name: &'static str,
    /// How many of it a 1 of the program is.
    per_one: f64,
    /// Hours after midnight, which are shown as on a clock.
    is_clock: bool,
}

/// About how many places the knob of a slider has.
const PLACES: f64 = 200.0;

impl Unit {
    pub const NONE: Self = Self::new("");
    pub const PERCENT: Self = Self::times("%", 100.0);
    pub const TIMES: Self = Self::new("\u{d7}");
    pub const METRES: Self = Self::new("m");
    pub const CENTIMETRES: Self = Self::times("cm", 100.0);
    pub const MILLIMETRES: Self = Self::times("mm", 1000.0);
    pub const PIXELS: Self = Self::new("px");
    pub const DEGREES: Self = Self::new("\u{b0}");
    pub const SECONDS: Self = Self::new("s");
    pub const MILLISECONDS: Self = Self::new("ms");
    pub const METRES_A_SECOND: Self = Self::new("m/s");
    pub const KILOGRAMS: Self = Self::new("kg");
    /// Hours after midnight.
    pub const CLOCK: Self = Self {
        is_clock: true,
        ..Self::new("")
    };

    /// One of which the program has as many as somebody sees.
    pub const fn new(name: &'static str) -> Self {
        Self::times(name, 1.0)
    }

    /// One of which a 1 of the program is `per_one`.
    pub const fn times(name: &'static str, per_one: f64) -> Self {
        Self {
            name,
            per_one,
            is_clock: false,
        }
    }

    /// What the program has for one of it.
    pub fn one(self) -> f64 {
        1.0 / self.per_one
    }

    /// Whether somebody sees the number that the program has.
    pub fn is_plain(self) -> bool {
        self.per_one == 1.0 && !self.is_clock
    }

    /// A number as it is shown, without the name of its unit.
    pub fn say(self, value: f64) -> String {
        if self.is_clock {
            return clock(value);
        }
        if self.is_plain() {
            return rounded(value).to_string();
        }
        let said = format!("{:.1}", value * self.per_one);
        said.strip_suffix(".0").unwrap_or(&said).to_owned()
    }

    /// The text that a file has for a number, as it is shown. `None` where it is shown as it stands there.
    pub fn show(self, raw: &str) -> Option<String> {
        let number = raw
            .trim()
            .parse()
            .ok()
            .filter(|number: &f64| number.is_finite());
        number
            .filter(|_| !self.is_plain())
            .map(|number| self.say(number))
    }

    /// The number of the program for one that was typed, which may have its unit behind it.
    pub fn number(self, typed: &str) -> Option<f64> {
        self.read(typed)
            .trim()
            .parse()
            .ok()
            .filter(|number: &f64| number.is_finite())
    }

    /// The text a file has for a number that was typed, which may have its unit behind it. Anything else stays as it was
    /// typed.
    pub fn read(self, typed: &str) -> String {
        /// A length can be typed in any of these, whichever of them the field shows. How many of it are a metre.
        const LENGTHS: [Unit; 3] = [Unit::MILLIMETRES, Unit::CENTIMETRES, Unit::METRES];
        let number = |text: &str| {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
        };
        let text = typed.trim();
        if self.is_clock
            && let Some((hours, minutes)) = text.split_once(':')
            && let (Some(hours), Some(minutes)) = (number(hours), number(minutes))
        {
            return rounded(hours + minutes / 60.0).to_string();
        }
        let others = LENGTHS.into_iter().filter(|_| LENGTHS.contains(&self));
        let own = Some(self).filter(|unit| !unit.name.is_empty());
        let found = own
            .into_iter()
            .chain(others)
            .find_map(|unit| Some((number(text.strip_suffix(unit.name)?)?, unit.per_one)));
        match found.or_else(|| number(text).map(|number| (number, self.per_one))) {
            Some((number, per_one)) if per_one != 1.0 => rounded(number / per_one).to_string(),
            // Its digits stay as somebody typed them.
            Some(_) if found.is_some() => text
                .trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.')
                .to_owned(),
            _ => typed.to_owned(),
        }
    }

    /// `value` as a slider over `range` gives it, with no more digits than a place of its knob makes a difference.
    pub fn even(self, value: f64, range: [f64; 2], whole: bool) -> f64 {
        if self.is_clock {
            // To five minutes.
            return rounded((value * 12.0).round() / 12.0);
        }
        let by = self.per_one;
        rounded(
            even(
                value * by,
                range.map(|end| end * by),
                whole || self == Self::PERCENT,
            ) / by,
        )
    }
}

/// Through a whole power of ten, so that 0.3 stays 0.3.
fn even(value: f64, [from, to]: [f64; 2], whole: bool) -> f64 {
    let grain = if whole {
        0
    } else {
        ((to - from).abs().max(1e-6) / PLACES).log10().floor() as i32
    };
    let steps = 10_f64.powi(grain.abs());
    if grain < 0 {
        (value * steps).round() / steps
    } else {
        (value / steps).round() * steps
    }
}

/// Hours after midnight as a clock shows them.
pub fn clock(hours: f64) -> String {
    let minutes = (hours * 60.0).round().rem_euclid(24.0 * 60.0) as u32;
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// With no more digits than anybody sees.
fn rounded(raw: f64) -> f64 {
    (raw * 1e4).round() / 1e4
}

/// The numbers in a text with no more digits than somebody takes in at a glance, `3.9973` in place of `3.9972668`. A number with
/// up to three places stays as it is, and so does a text in quotes. Rounding never makes one number look like another: `3.99999`
/// is `≈ 4.00`, as `4` would be a different value.
pub fn at_a_glance(text: &str) -> Cow<'_, str> {
    static LONG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"-?\b\d+\.\d{4,}\b").expect("a number with many places"));
    if text.contains('"') {
        return Cow::Borrowed(text);
    }
    LONG.replace_all(text, |found: &Captures<'_>| {
        let written = &found[0];
        let before = found.get(0).map_or("", |number| &text[..number.start()]);
        // What comes behind another point is part of a version or an address.
        let is_part = before.ends_with('.');
        // In `2-3.14159` something is taken away, and in `-3.14159` the number is a negative one.
        let takes_away = written.starts_with('-') && before.ends_with(|c: char| c.is_alphanumeric() || c == ')');
        let (minus, written) = written.split_at(usize::from(takes_away));
        match written.parse::<f64>() {
            Ok(number) if !is_part => format!("{minus}{}", in_short(number)),
            _ => format!("{minus}{written}"),
        }
    })
}

/// A number with four or five digits that count.
fn in_short(number: f64) -> String {
    let size = number.abs();
    let places = match size {
        0.0 => 0,
        _ if size < 1.0 => (3.0 - size.log10().floor()) as usize,
        _ => (4.0 - size.log10().floor()).max(2.0) as usize,
    };
    let short = format!("{number:.places$}");
    let bare = if places > 0 { short.trim_end_matches('0').trim_end_matches('.') } else { &short };
    if bare.parse() == Ok(number) {
        return bare.to_owned();
    }
    if bare.len() == short.len() {
        // Its last digit counts, so it reads as what it is, a number that goes on.
        return short;
    }
    let (_, kept) = bare.split_once('.').unwrap_or((bare, ""));
    let kept = kept.len().max(2);
    format!("\u{2248} {number:.kept$}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_shown_and_typed_in_its_unit() {
        let gale = Unit::times("m/s", 17.0);
        assert_eq!(
            [0.25, 0.005, 1.2].map(|share| Unit::PERCENT.say(share)),
            ["25", "0.5", "120"]
        );
        assert_eq!(
            [
                Unit::PERCENT.show("0.25").as_deref(),
                Unit::SECONDS.show("12").as_deref(),
                Unit::CLOCK.show("noon").as_deref()
            ],
            [Some("25"), None, None]
        );
        assert_eq!(
            [gale.say(0.1294), gale.say(1.0), Unit::SECONDS.say(12.0)],
            ["2.2", "17", "12"]
        );
        for (typed, unit, wanted) in [
            ("25", Unit::PERCENT, "0.25"),
            ("7 %", Unit::PERCENT, "0.07"),
            ("0.5%", Unit::PERCENT, "0.005"),
            ("2.2 m/s", gale, "0.1294"),
            ("many", Unit::PERCENT, "many"),
            ("12", Unit::SECONDS, "12"),
            ("12.50 s", Unit::SECONDS, "12.50"),
            ("1.6 m/s", Unit::METRES_A_SECOND, "1.6"),
            ("90deg", Unit::DEGREES, "90deg"),
            ("(1, 2, 3)", Unit::METRES, "(1, 2, 3)"),
        ] {
            assert_eq!(unit.read(typed), wanted, "{typed} in {unit:?}");
        }
        assert_eq!(
            [Unit::PERCENT.number("25 %"), Unit::PERCENT.number("many")],
            [Some(0.25), None]
        );
    }

    #[test]
    fn a_value_is_short_enough_for_a_glance() {
        for (value, shown) in [
            ("3.9972668", "3.9973"),
            ("0.016666668", "0.01667"),
            ("-0.16366", "-0.1637"),
            ("12345.678912", "12345.68"),
            ("Ball { height: 3.9972668, speed: -9.99999 }", "Ball { height: 3.9973, speed: \u{2248} -10.00 }"),
            ("vec3(7.2663612, 0, -5.3000002)", "vec3(7.2664, 0, \u{2248} -5.30)"),
            ("0.99999", "\u{2248} 1.00"),
            ("3.99999", "\u{2248} 4.00"),
            ("0.10000001", "\u{2248} 0.10"),
            ("1.2340001", "\u{2248} 1.234"),
            ("2-3.14159", "2-3.1416"),
            ("0.00000", "0"),
            ("1.50000", "1.5"),
            ("2.125", "2.125"),
            ("1.2.34567", "1.2.34567"),
            ("1.23456e-7", "1.23456e-7"),
            ("\"0.016666668\"", "\"0.016666668\""),
        ] {
            assert_eq!(at_a_glance(value), shown, "{value}");
        }
    }

    #[test]
    fn a_time_of_day_is_that_of_a_clock() {
        assert_eq!(
            [10.2, 0.0, 23.99].map(|hours| Unit::CLOCK.say(hours)),
            ["10:12", "00:00", "23:59"]
        );
        assert_eq!(
            ["10:12", "7:30", "7.5", "7", "noon"].map(|typed| Unit::CLOCK.read(typed)),
            ["10.2", "7.5", "7.5", "7", "noon"]
        );
        assert_eq!(Unit::CLOCK.even(10.21, [0.0, 24.0], false), 10.25);
    }

    #[test]
    fn a_length_can_be_typed_in_any_unit() {
        let (m, cm, mm) = (Unit::METRES, Unit::CENTIMETRES, Unit::MILLIMETRES);
        assert_eq!(
            [m.read("40 cm"), m.read("2.5m"), m.read("3")],
            ["0.4", "2.5", "3"]
        );
        assert_eq!(
            [cm.read("35"), cm.read("0.35 m"), cm.read("8mm")],
            ["0.35", "0.35", "0.008"]
        );
        assert_eq!(mm.read("1 cm"), "0.01");
    }

    #[test]
    fn a_slider_gives_no_more_digits_than_it_has_places() {
        assert_eq!(Unit::PERCENT.even(0.254, [0.0, 1.0], false), 0.25);
        assert_eq!(Unit::METRES.even(0.299_97, [0.0, 1.0], false), 0.3);
        assert_eq!(Unit::NONE.even(1234.4, [0.0, 5000.0], false), 1230.0);
        assert_eq!(Unit::NONE.even(3.4, [1.0, 32.0], true), 3.0);
    }
}
