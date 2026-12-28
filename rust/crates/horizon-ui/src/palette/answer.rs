//! What a palette answers by itself: a calculation, a color, or a value in another unit.
//!
//! `12 * 3`, `0xFF & 12`, `sqrt(2)`, `#1E90FF`, `rgb(30, 144, 255)`, `4096 bytes in kb`, `16.6667 ms in fps`. With `=` before
//! it everything is a calculation, without it only what can't be the name of something.
use horizon_core::Color;

use crate::look::Icon;

/// More than this is no calculation that somebody typed.
const LONGEST: usize = 256;

const PX_PER_REM: f64 = 16.0;
const PX_PER_PT: f64 = 4.0 / 3.0;
const MAX_PARSE_DEPTH: usize = 64;
const EXACT_INT_LIMIT: f64 = 9_007_199_254_740_992.0; // 2^53
const I64_MAX_EXCLUSIVE_F64: f64 = 9_223_372_036_854_775_808.0; // 2^63

/// An answer to what was typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    /// The answer itself, such as `36`.
    pub says: String,
    /// The same in other ways, such as `0x24`.
    pub also: String,
    /// What somebody gets who copies it.
    pub copied: String,
    pub icon: Icon,
    /// The color it is about.
    pub color: Option<Color>,
}

/// The answer to `typed`, if it is a question of that kind.
#[must_use]
pub fn answer(typed: &str) -> Option<Answer> {
    let mut span = typed.trim();
    if span.is_empty() || span.len() > LONGEST {
        return None;
    }

    let mut explicit_calc = false;
    if let Some(rest) = span.strip_prefix('=') {
        explicit_calc = true;
        span = rest.trim_start();
        if span.is_empty() {
            return None;
        }
    }

    // A color.
    let first = span.as_bytes()[0];
    if first == b'#' {
        return hex_color(span);
    }
    if (first == b'r' || first == b'R')
        && let Some(color) = rgb_color(span)
    {
        return Some(color);
    }

    // The name of a file or a command.
    if !explicit_calc && !looks_calculable(span) {
        return None;
    }

    if let Some(unit) = in_another_unit(span) {
        return Some(unit);
    }

    calculation(span, explicit_calc)
}

fn looks_calculable(span: &str) -> bool {
    let first = span.as_bytes()[0];
    let valid_start = first.is_ascii_digit() || matches!(first, b'(' | b'+' | b'-' | b'.' | b'~') || starts_with_math_token(span);
    if !valid_start {
        return false;
    }

    span.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(
                c,
                ' ' | '\t'
                    | '_'
                    | '.'
                    | ','
                    | '+'
                    | '-'
                    | '*'
                    | '/'
                    | '%'
                    | '^'
                    | '('
                    | ')'
                    | '&'
                    | '|'
                    | '~'
                    | '<'
                    | '>'
                    | '\u{00B5}'
            )
    })
}

fn starts_with_math_token(span: &str) -> bool {
    const WORDS: &[&str] = &[
        "pi", "tau", "e", "sqrt", "sin", "cos", "tan", "abs", "log2", "round", "floor", "ceil",
    ];
    WORDS.iter().any(|w| starts_with_word(span, w))
}

fn starts_with_word(span: &str, word: &str) -> bool {
    if span.len() < word.len() {
        return false;
    }
    let prefix = span.as_bytes();
    let matches = prefix[..word.len()].eq_ignore_ascii_case(word.as_bytes());
    if !matches {
        return false;
    }
    span.len() == word.len() || !prefix[word.len()].is_ascii_alphanumeric()
}

// ----- Colors -----

fn hex_color(span: &str) -> Option<Answer> {
    let hex = span.strip_prefix('#')?.as_bytes();
    if !matches!(hex.len(), 3 | 6 | 8) {
        return None;
    }
    if !hex.iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    let has_alpha = hex.len() == 8;
    let (r, g, b, a) = if hex.len() == 3 {
        (
            expand_nibble(hex_value(hex[0])),
            expand_nibble(hex_value(hex[1])),
            expand_nibble(hex_value(hex[2])),
            255u8,
        )
    } else {
        (
            (hex_value(hex[0]) << 4) | hex_value(hex[1]),
            (hex_value(hex[2]) << 4) | hex_value(hex[3]),
            (hex_value(hex[4]) << 4) | hex_value(hex[5]),
            if has_alpha {
                (hex_value(hex[6]) << 4) | hex_value(hex[7])
            } else {
                255
            },
        )
    };

    Some(color_answer(r, g, b, a, has_alpha, true))
}

fn rgb_color(span: &str) -> Option<Answer> {
    if !span.ends_with(')') {
        return None;
    }
    let bytes = span.as_bytes();
    let (mut has_alpha, inner) = if bytes.len() >= 6 && bytes[..5].eq_ignore_ascii_case(b"rgba(") {
        (true, span[5..span.len() - 1].trim())
    } else if bytes.len() >= 5 && bytes[..4].eq_ignore_ascii_case(b"rgb(") {
        (false, span[4..span.len() - 1].trim())
    } else {
        return None;
    };

    if inner.is_empty() {
        return None;
    }

    let mut parts = [0.0_f64; 4];
    let mut count = 0usize;
    for segment in inner.split(',') {
        if count >= 4 {
            return None;
        }
        let seg = segment.trim();
        if seg.is_empty() {
            return None;
        }
        let val: f64 = seg.parse().ok()?;
        if !val.is_finite() {
            return None;
        }
        parts[count] = val;
        count += 1;
    }

    if (!has_alpha && count != 3) || (has_alpha && !matches!(count, 3 | 4)) {
        return None;
    }
    if !(0.0..=255.0).contains(&parts[0]) || !(0.0..=255.0).contains(&parts[1]) || !(0.0..=255.0).contains(&parts[2]) {
        return None;
    }

    let r = parts[0].round_ties_even() as u8;
    let g = parts[1].round_ties_even() as u8;
    let b = parts[2].round_ties_even() as u8;
    let mut a = 255u8;
    if count == 4 {
        let alpha = parts[3];
        if !(0.0..=255.0).contains(&alpha) {
            return None;
        }
        if alpha > 1.0 && alpha.trunc() != alpha {
            return None;
        }
        a = if alpha <= 1.0 {
            (alpha * 255.0).round_ties_even() as u8
        } else {
            alpha.round_ties_even() as u8
        };
        has_alpha = true;
    }

    Some(color_answer(r, g, b, a, has_alpha, false))
}

fn color_answer(r: u8, g: u8, b: u8, a: u8, has_alpha: bool, from_hex: bool) -> Answer {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let af = a as f32 / 255.0;
    let color = Color::rgba(rf, gf, bf, af);

    let hex = if has_alpha {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}")
    };
    let rgb = if has_alpha {
        format!("rgba({r}, {g}, {b}, {})", format_trimmed_fixed(f64::from(af), 3))
    } else {
        format!("rgb({r}, {g}, {b})")
    };
    let (h, s, l) = rgb_to_hsl(rf, gf, bf);
    let hsl = format!(
        "HSL({}°, {}%, {}%)",
        h.round_ties_even() as i32,
        (s * 100.0).round_ties_even() as i32,
        (l * 100.0).round_ties_even() as i32
    );
    let (says, other) = if from_hex { (rgb, hex) } else { (hex, rgb) };
    Answer {
        copied: says.clone(),
        says,
        also: format!("{other}, {hsl}"),
        icon: Icon::COLOR,
        color: Some(color),
    }
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f64, f64, f64) {
    let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }

    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - r).abs() < 1e-6 {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (max - g).abs() < 1e-6 {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

const fn expand_nibble(n: u8) -> u8 {
    (n << 4) | n
}

const fn hex_value(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

// ----- Calculations -----

fn calculation(span: &str, explicit_calc: bool) -> Option<Answer> {
    let mut parser = ExprParser::new(span);
    let parsed = parser.parse()?;
    if !parsed.value.is_finite() {
        return None;
    }

    // A number or a constant alone is the beginning of a name.
    if !explicit_calc && !parsed.has_op && !parsed.has_func && !parsed.has_parens && !parsed.has_base_literal {
        return None;
    }

    let is_exact_int = parsed.value.abs() <= EXACT_INT_LIMIT && parsed.value.trunc() == parsed.value;
    if is_exact_int {
        let whole = parsed.value as i64;
        let decimal = whole.to_string();
        return Some(Answer {
            says: decimal.clone(),
            also: format_integer_bases(whole),
            copied: decimal,
            icon: Icon::CALCULATION,
            color: None,
        });
    }

    let formatted = format_number(parsed.value, 6);
    let rounded = format_trimmed_fixed((parsed.value * 100.0).round_ties_even() / 100.0, 2);
    Some(Answer {
        says: formatted.clone(),
        also: if rounded == formatted {
            String::new()
        } else {
            format!("about {rounded}")
        },
        copied: formatted,
        icon: Icon::CALCULATION,
        color: None,
    })
}

fn format_integer_bases(value: i64) -> String {
    if value >= 0 {
        if value <= 0xFFFF_FFFF {
            format!("0x{value:X}, 0b{value:b}")
        } else {
            format!("0x{value:X}")
        }
    } else {
        format!("-0x{:X}", value.unsigned_abs())
    }
}

fn format_number(value: f64, max_decimals: usize) -> String {
    if value.abs() < 1e-12 {
        return "0".to_owned();
    }
    if value.abs() >= 1e12 || value.abs() < 1e-6 {
        return with_exponent(value);
    }
    let scale = 10_f64.powi(max_decimals as i32);
    let rounded = (value * scale).round() / scale; // Halves go away from zero.
    format_trimmed_fixed(rounded, max_decimals)
}

fn format_trimmed_fixed(value: f64, max_decimals: usize) -> String {
    let mut s = format!("{value:.max_decimals$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" { "0".to_owned() } else { s }
}

/// Ten digits and an exponent, for what is very large or very small.
fn with_exponent(value: f64) -> String {
    let raw = format!("{value:.9e}");
    let Some((mantissa, exp)) = raw.split_once('e') else {
        return raw;
    };
    let mut m = mantissa.to_owned();
    if m.contains('.') {
        while m.ends_with('0') {
            m.pop();
        }
        if m.ends_with('.') {
            m.pop();
        }
    }
    let exp_val: i32 = exp.parse().unwrap_or(0);
    format!("{m}E{exp_val:+03}")
}

// ----- Units -----

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitFamily {
    Data,
    Time,
    Frequency,
    Css,
    Angle,
}

#[derive(Clone, Copy)]
struct UnitSpec {
    family: UnitFamily,
    scale: f64,
    symbol: &'static str,
}

fn lookup_unit(raw: &str) -> Option<UnitSpec> {
    let lower = raw.to_lowercase();
    let spec = match lower.as_str() {
        "b" | "byte" | "bytes" => UnitSpec {
            family: UnitFamily::Data,
            scale: 1.0,
            symbol: "B",
        },
        "bit" | "bits" => UnitSpec {
            family: UnitFamily::Data,
            scale: 0.125,
            symbol: "bits",
        },
        "kb" | "kib" | "kilobyte" | "kilobytes" => UnitSpec {
            family: UnitFamily::Data,
            scale: 1024.0,
            symbol: "KB",
        },
        "mb" | "mib" | "megabyte" | "megabytes" => UnitSpec {
            family: UnitFamily::Data,
            scale: 1024.0 * 1024.0,
            symbol: "MB",
        },
        "gb" | "gib" | "gigabyte" | "gigabytes" => UnitSpec {
            family: UnitFamily::Data,
            scale: 1024.0 * 1024.0 * 1024.0,
            symbol: "GB",
        },
        "tb" | "tib" | "terabyte" | "terabytes" => UnitSpec {
            family: UnitFamily::Data,
            scale: 1024.0 * 1024.0 * 1024.0 * 1024.0,
            symbol: "TB",
        },

        "ns" => UnitSpec {
            family: UnitFamily::Time,
            scale: 1e-6,
            symbol: "ns",
        },
        "us" | "\u{00B5}s" | "\u{03BC}s" => UnitSpec {
            family: UnitFamily::Time,
            scale: 1e-3,
            symbol: "us",
        },
        "ms" | "millisecond" | "milliseconds" => UnitSpec {
            family: UnitFamily::Time,
            scale: 1.0,
            symbol: "ms",
        },
        "s" | "sec" | "secs" | "second" | "seconds" => UnitSpec {
            family: UnitFamily::Time,
            scale: 1000.0,
            symbol: "s",
        },
        "min" | "mins" | "minute" | "minutes" => UnitSpec {
            family: UnitFamily::Time,
            scale: 60_000.0,
            symbol: "min",
        },
        "h" | "hr" | "hrs" | "hour" | "hours" => UnitSpec {
            family: UnitFamily::Time,
            scale: 3_600_000.0,
            symbol: "h",
        },

        "fps" => UnitSpec {
            family: UnitFamily::Frequency,
            scale: 1.0,
            symbol: "fps",
        },
        "hz" => UnitSpec {
            family: UnitFamily::Frequency,
            scale: 1.0,
            symbol: "Hz",
        },
        "khz" => UnitSpec {
            family: UnitFamily::Frequency,
            scale: 1000.0,
            symbol: "kHz",
        },
        "mhz" => UnitSpec {
            family: UnitFamily::Frequency,
            scale: 1_000_000.0,
            symbol: "MHz",
        },

        "px" => UnitSpec {
            family: UnitFamily::Css,
            scale: 1.0,
            symbol: "px",
        },
        "rem" => UnitSpec {
            family: UnitFamily::Css,
            scale: PX_PER_REM,
            symbol: "rem",
        },
        "em" => UnitSpec {
            family: UnitFamily::Css,
            scale: PX_PER_REM,
            symbol: "em",
        },
        "pt" => UnitSpec {
            family: UnitFamily::Css,
            scale: PX_PER_PT,
            symbol: "pt",
        },

        "deg" | "degree" | "degrees" => UnitSpec {
            family: UnitFamily::Angle,
            scale: std::f64::consts::PI / 180.0,
            symbol: "deg",
        },
        "rad" | "radian" | "radians" => UnitSpec {
            family: UnitFamily::Angle,
            scale: 1.0,
            symbol: "rad",
        },
        "turn" | "turns" => UnitSpec {
            family: UnitFamily::Angle,
            scale: std::f64::consts::TAU,
            symbol: "turn",
        },
        _ => return None,
    };
    Some(spec)
}

fn in_another_unit(span: &str) -> Option<Answer> {
    let (lhs, from_unit, to_unit) = split_conversion(span)?;
    let from = lookup_unit(from_unit)?;
    let to = lookup_unit(to_unit)?;

    let mut parser = ExprParser::new(lhs);
    let input_value = parser.parse()?.value;
    if !input_value.is_finite() {
        return None;
    }

    let converted = convert_unit_value(input_value, from, to)?;
    if !converted.is_finite() {
        return None;
    }

    let formatted_value = format_number(converted, 4);
    let says = format!("{formatted_value} {}", to.symbol);
    Some(Answer {
        also: format!("{} {} = {says}", format_number(input_value, 4), from.symbol),
        says,
        copied: formatted_value,
        icon: Icon::MEASURE,
        color: None,
    })
}

fn convert_unit_value(input: f64, from: UnitSpec, to: UnitSpec) -> Option<f64> {
    if from.family == to.family {
        return Some(input * from.scale / to.scale);
    }
    if from.family == UnitFamily::Time && to.family == UnitFamily::Frequency {
        let ms = input * from.scale;
        if ms.abs() < 1e-12 {
            return None;
        }
        return Some((1000.0 / ms) / to.scale);
    }
    if from.family == UnitFamily::Frequency && to.family == UnitFamily::Time {
        let hz = input * from.scale;
        if hz.abs() < 1e-12 {
            return None;
        }
        return Some((1000.0 / hz) / to.scale);
    }
    None
}

fn split_conversion(span: &str) -> Option<(&str, &str, &str)> {
    let keyword_at = find_trailing_conversion_keyword(span)?;
    let to_unit = span[keyword_at + 4..].trim();
    if to_unit.is_empty() || to_unit.contains(' ') {
        return None;
    }

    let left = span[..keyword_at].trim_end();
    if left.is_empty() {
        return None;
    }

    // Walk backward over UTF-8 chars so "µs" / "100µs" splits cleanly.
    let mut unit_start = left.len();
    for (idx, ch) in left.char_indices().rev() {
        if ch.is_ascii_alphabetic() || ch == '\u{00B5}' {
            unit_start = idx;
        } else {
            break;
        }
    }
    if unit_start == left.len() || unit_start == 0 {
        return None;
    }

    let from_unit = &left[unit_start..];
    let lhs = left[..unit_start].trim_end();
    if lhs.is_empty() {
        return None;
    }
    Some((lhs, from_unit, to_unit))
}

fn find_trailing_conversion_keyword(span: &str) -> Option<usize> {
    let bytes = span.as_bytes();
    if bytes.len() < 5 {
        return None;
    }
    let mut i = bytes.len() - 4;
    while i >= 1 {
        if bytes[i] == b' ' && i + 3 < bytes.len() && bytes[i + 3] == b' ' {
            let word = &bytes[i + 1..i + 3];
            if word.eq_ignore_ascii_case(b"in") || word.eq_ignore_ascii_case(b"to") || word.eq_ignore_ascii_case(b"as") {
                return Some(i);
            }
        }
        i -= 1;
    }
    None
}

// ----- Reading a calculation -----

struct ParsedExpr {
    value: f64,
    has_op: bool,
    has_func: bool,
    has_parens: bool,
    has_base_literal: bool,
}

struct ExprParser<'a> {
    src: &'a [u8],
    pos: usize,
    depth: usize,
    error: bool,
    has_op: bool,
    has_func: bool,
    has_parens: bool,
    has_base_literal: bool,
}

impl<'a> ExprParser<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            src: source.as_bytes(),
            pos: 0,
            depth: 0,
            error: false,
            has_op: false,
            has_func: false,
            has_parens: false,
            has_base_literal: false,
        }
    }

    fn parse(&mut self) -> Option<ParsedExpr> {
        let value = self.parse_bit_or();
        self.skip_spaces();
        if self.error || self.pos != self.src.len() || !value.is_finite() {
            return None;
        }
        Some(ParsedExpr {
            value,
            has_op: self.has_op,
            has_func: self.has_func,
            has_parens: self.has_parens,
            has_base_literal: self.has_base_literal,
        })
    }

    fn skip_spaces(&mut self) {
        while self.pos < self.src.len() && matches!(self.src[self.pos], b' ' | b'\t') {
            self.pos += 1;
        }
    }

    fn match_byte(&mut self, ch: u8) -> bool {
        self.skip_spaces();
        if self.pos < self.src.len() && self.src[self.pos] == ch {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_bit_or(&mut self) -> f64 {
        let mut left = self.parse_bit_and();
        while !self.error {
            self.skip_spaces();
            if self.pos < self.src.len()
                && self.src[self.pos] == b'|'
                && (self.pos + 1 >= self.src.len() || self.src[self.pos + 1] != b'|')
            {
                self.pos += 1;
                self.has_op = true;
                let right = self.parse_bit_and();
                let (Some(a), Some(b)) = (try_as_i64(left), try_as_i64(right)) else {
                    self.error = true;
                    return 0.0;
                };
                left = (a | b) as f64;
            } else {
                break;
            }
        }
        left
    }

    fn parse_bit_and(&mut self) -> f64 {
        let mut left = self.parse_shift();
        while !self.error {
            self.skip_spaces();
            if self.pos < self.src.len()
                && self.src[self.pos] == b'&'
                && (self.pos + 1 >= self.src.len() || self.src[self.pos + 1] != b'&')
            {
                self.pos += 1;
                self.has_op = true;
                let right = self.parse_shift();
                let (Some(a), Some(b)) = (try_as_i64(left), try_as_i64(right)) else {
                    self.error = true;
                    return 0.0;
                };
                left = (a & b) as f64;
            } else {
                break;
            }
        }
        left
    }

    fn parse_shift(&mut self) -> f64 {
        let mut left = self.parse_add_sub();
        while !self.error {
            self.skip_spaces();
            if self.pos + 1 < self.src.len() && self.src[self.pos] == b'<' && self.src[self.pos + 1] == b'<' {
                self.pos += 2;
                self.has_op = true;
                let right = self.parse_add_sub();
                let (Some(a), Some(b)) = (try_as_i64(left), try_as_i64(right)) else {
                    self.error = true;
                    return 0.0;
                };
                if !(0..64).contains(&b) {
                    self.error = true;
                    return 0.0;
                }
                left = (a << b) as f64;
            } else if self.pos + 1 < self.src.len() && self.src[self.pos] == b'>' && self.src[self.pos + 1] == b'>' {
                self.pos += 2;
                self.has_op = true;
                let right = self.parse_add_sub();
                let (Some(a), Some(b)) = (try_as_i64(left), try_as_i64(right)) else {
                    self.error = true;
                    return 0.0;
                };
                if !(0..64).contains(&b) {
                    self.error = true;
                    return 0.0;
                }
                left = (a >> b) as f64;
            } else {
                break;
            }
        }
        left
    }

    fn parse_add_sub(&mut self) -> f64 {
        let mut left = self.parse_mul_div();
        while !self.error {
            self.skip_spaces();
            if self.pos < self.src.len() && self.src[self.pos] == b'+' {
                self.pos += 1;
                self.has_op = true;
                left += self.parse_mul_div();
            } else if self.pos < self.src.len() && self.src[self.pos] == b'-' {
                self.pos += 1;
                self.has_op = true;
                left -= self.parse_mul_div();
            } else {
                break;
            }
        }
        left
    }

    fn parse_mul_div(&mut self) -> f64 {
        let mut left = self.parse_unary();
        while !self.error {
            self.skip_spaces();
            if self.pos < self.src.len() && self.src[self.pos] == b'*' {
                self.pos += 1;
                self.has_op = true;
                left *= self.parse_unary();
            } else if self.pos < self.src.len() && self.src[self.pos] == b'/' {
                self.pos += 1;
                self.has_op = true;
                let right = self.parse_unary();
                if right == 0.0 {
                    self.error = true;
                    return 0.0;
                }
                left /= right;
            } else if self.pos < self.src.len() && self.src[self.pos] == b'%' {
                self.pos += 1;
                self.has_op = true;
                let right = self.parse_unary();
                if right == 0.0 {
                    self.error = true;
                    return 0.0;
                }
                left %= right;
            } else {
                break;
            }
        }
        left
    }

    fn parse_unary(&mut self) -> f64 {
        self.skip_spaces();
        if self.pos < self.src.len() && self.src[self.pos] == b'+' {
            self.pos += 1;
            return self.parse_unary();
        }
        if self.pos < self.src.len() && self.src[self.pos] == b'-' {
            self.pos += 1;
            return -self.parse_unary();
        }
        if self.pos < self.src.len() && self.src[self.pos] == b'~' {
            self.pos += 1;
            self.has_op = true;
            let operand = self.parse_unary();
            let Some(a) = try_as_i64(operand) else {
                self.error = true;
                return 0.0;
            };
            return (!a) as f64;
        }
        self.parse_power()
    }

    fn parse_power(&mut self) -> f64 {
        let base_val = self.parse_primary();
        self.skip_spaces();
        if !self.error && self.pos < self.src.len() && self.src[self.pos] == b'^' {
            self.pos += 1;
            self.has_op = true;
            let exp = self.parse_unary();
            return base_val.powf(exp);
        }
        base_val
    }

    fn parse_primary(&mut self) -> f64 {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            self.depth -= 1;
            self.error = true;
            return 0.0;
        }

        self.skip_spaces();
        let value = if self.pos >= self.src.len() {
            self.error = true;
            0.0
        } else if self.src[self.pos] == b'(' {
            self.pos += 1;
            self.has_parens = true;
            let inner = self.parse_bit_or();
            if !self.match_byte(b')') {
                self.error = true;
                0.0
            } else {
                inner
            }
        } else if self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.' {
            self.parse_number()
        } else if self.src[self.pos].is_ascii_alphabetic() {
            self.parse_identifier_or_call()
        } else {
            self.error = true;
            0.0
        };

        self.depth -= 1;
        value
    }

    fn parse_number(&mut self) -> f64 {
        if self.pos + 2 <= self.src.len() && self.src[self.pos] == b'0' {
            match self.src[self.pos + 1] {
                b'x' | b'X' => return self.parse_base_literal(16),
                b'b' | b'B' => return self.parse_base_literal(2),
                _ => {}
            }
        }

        let start = self.pos;
        let mut has_dot = false;
        let mut has_digits = false;
        let mut has_underscore = false;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c.is_ascii_digit() {
                has_digits = true;
                self.pos += 1;
            } else if c == b'.' && !has_dot {
                has_dot = true;
                self.pos += 1;
            } else if c == b'_' && has_digits {
                has_underscore = true;
                self.pos += 1;
            } else {
                break;
            }
        }

        // Optional scientific exponent (e.g. 1e5, 2.5e-3) only when followed by digit or sign+digit.
        if has_digits && self.pos < self.src.len() && matches!(self.src[self.pos], b'e' | b'E') {
            let exp_start = self.pos;
            self.pos += 1;
            if self.pos < self.src.len() && matches!(self.src[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let digit_start = self.pos;
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.pos == digit_start {
                self.pos = exp_start;
            }
        }

        if !has_digits {
            self.error = true;
            return 0.0;
        }

        let slice = &self.src[start..self.pos];
        let parsed = if !has_underscore {
            std::str::from_utf8(slice).ok().and_then(|s| s.parse::<f64>().ok())
        } else {
            let mut compact = String::with_capacity(slice.len());
            for &b in slice {
                if b != b'_' {
                    compact.push(b as char);
                }
            }
            compact.parse::<f64>().ok()
        };

        match parsed {
            Some(v) if v.is_finite() => v,
            _ => {
                self.error = true;
                0.0
            }
        }
    }

    fn parse_base_literal(&mut self, radix: u64) -> f64 {
        self.pos += 2;
        self.has_base_literal = true;
        let max_digits = if radix == 16 { 16 } else { 64 };
        let mut acc = 0_u64;
        let mut digits = 0usize;

        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c == b'_' {
                self.pos += 1;
                continue;
            }
            let digit = if radix == 16 {
                c.is_ascii_hexdigit().then(|| u64::from(hex_value(c)))
            } else {
                match c {
                    b'0' => Some(0),
                    b'1' => Some(1),
                    _ => None,
                }
            };
            let Some(d) = digit else {
                break;
            };
            if digits >= max_digits {
                self.error = true;
                return 0.0;
            }
            acc = acc * radix + d;
            digits += 1;
            self.pos += 1;
        }

        if digits == 0 {
            self.error = true;
            return 0.0;
        }
        acc as f64
    }

    fn parse_identifier_or_call(&mut self) -> f64 {
        let start = self.pos;
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_alphanumeric() {
            self.pos += 1;
        }
        let name = &self.src[start..self.pos];
        self.skip_spaces();

        if self.pos < self.src.len() && self.src[self.pos] == b'(' {
            self.pos += 1;
            self.has_func = true;
            let arg = self.parse_bit_or();
            if !self.match_byte(b')') {
                self.error = true;
                return 0.0;
            }
            return self.evaluate_function(name, arg);
        }

        if name.eq_ignore_ascii_case(b"pi") {
            return std::f64::consts::PI;
        }
        if name.eq_ignore_ascii_case(b"tau") {
            return std::f64::consts::TAU;
        }
        if name.eq_ignore_ascii_case(b"e") {
            return std::f64::consts::E;
        }

        self.error = true;
        0.0
    }

    fn evaluate_function(&mut self, name: &[u8], arg: f64) -> f64 {
        if name.eq_ignore_ascii_case(b"sqrt") {
            if arg < 0.0 {
                self.error = true;
                return 0.0;
            }
            arg.sqrt()
        } else if name.eq_ignore_ascii_case(b"sin") {
            arg.sin()
        } else if name.eq_ignore_ascii_case(b"cos") {
            arg.cos()
        } else if name.eq_ignore_ascii_case(b"tan") {
            arg.tan()
        } else if name.eq_ignore_ascii_case(b"abs") {
            arg.abs()
        } else if name.eq_ignore_ascii_case(b"log2") {
            if arg <= 0.0 {
                self.error = true;
                return 0.0;
            }
            arg.log2()
        } else if name.eq_ignore_ascii_case(b"round") {
            arg.round_ties_even()
        } else if name.eq_ignore_ascii_case(b"floor") {
            arg.floor()
        } else if name.eq_ignore_ascii_case(b"ceil") {
            arg.ceil()
        } else {
            self.error = true;
            0.0
        }
    }
}

fn try_as_i64(value: f64) -> Option<i64> {
    if !value.is_finite() || value < i64::MIN as f64 || value >= I64_MAX_EXCLUSIVE_F64 || value.trunc() != value {
        return None;
    }
    Some(value as i64)
}
