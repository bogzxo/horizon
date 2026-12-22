//! Pure VT query/response formatting and OSC 52 clipboard write parsing.
//!
//! Matches the C# `TerminalScreen` query contract: DECRQM (private and ANSI),
//! DECRQSS (`" q"`, `"m"`, `"r"`, unknown), OSC 4/10/11/12 color replies,
//! OSC 52 write-only decoding (read requests `?` are never answered), CPR, DSR,
//! DA1/DA2, XTVERSION, and Kitty keyboard mode queries.

use crate::{ScreenColors, base64_decode};

/// Formats an 8-bit RGB triple as xterm's 16-bit-per-channel `rgb:RRRR/GGGG/BBBB`.
#[must_use]
pub fn format_osc_rgb(rgb: [u8; 3]) -> String {
    format!(
        "rgb:{0:02x}{0:02x}/{1:02x}{1:02x}/{2:02x}{2:02x}",
        rgb[0], rgb[1], rgb[2]
    )
}

/// Formats a reply to an OSC 4, 10, 11, or 12 color query, or `None` if `command`/`rest` is not a query.
#[must_use]
pub fn osc_color_query_reply(command: u32, rest: &str, colors: &ScreenColors) -> Option<String> {
    match command {
        10 if rest == "?" => Some(format!("\x1b]10;{}\x1b\\", format_osc_rgb(colors.foreground))),
        11 if rest == "?" => Some(format!("\x1b]11;{}\x1b\\", format_osc_rgb(colors.background))),
        12 if rest == "?" => Some(format!("\x1b]12;{}\x1b\\", format_osc_rgb(colors.cursor))),
        4 => {
            let index = rest.strip_suffix(";?")?.parse::<u8>().ok()?;
            Some(format!(
                "\x1b]4;{index};{}\x1b\\",
                format_osc_rgb(colors.indexed(index))
            ))
        }
        _ => None,
    }
}

/// Parses an OSC 52 clipboard write payload (`<selection>;<base64>`).
///
/// Read queries (`?`) are never answered or emitted. Returns `None` for missing
/// separator, query requests, invalid base64, or invalid UTF-8.
#[must_use]
pub fn parse_osc52_write(rest: &str) -> Option<String> {
    let (_, data) = rest.split_once(';')?;
    if data.trim() == "?" {
        return None;
    }
    let compact_len = data
        .bytes()
        .filter(|b| !matches!(b, b'\r' | b'\n' | b' '))
        .count();
    if compact_len % 4 == 1 {
        return None;
    }
    let bytes = base64_decode(data)?;
    String::from_utf8(bytes).ok()
}

/// DECRQM reply for a DEC private mode (`CSI ? Pm $ y`).
#[must_use]
pub fn decrqm_private_reply(mode: i32, state: u8) -> String {
    format!("\x1b[?{mode};{state}$y")
}

/// DECRQM reply for an ANSI mode (`CSI Pm $ y`).
#[must_use]
pub fn decrqm_ansi_reply(mode: u16, state: u8) -> String {
    format!("\x1b[{mode};{state}$y")
}

/// DECRQSS reply (`DCS 1 $ r ... ST` for known requests, `DCS 0 $ r ST` otherwise).
///
/// Matches C# `TerminalScreen.Dcs`: cursor shape `" q"` reports `1` when unset (`0`),
/// SGR `"m"` reports `"0m"`, and margins `"r"` report 1-based `"{top};{bottom}r"`.
#[must_use]
pub fn decrqss_reply(
    query: &str,
    cursor_shape: u16,
    top_margin: usize,
    bottom_margin: usize,
) -> String {
    let answer = match query {
        " q" => Some(format!(
            "{} q",
            if cursor_shape == 0 { 1 } else { cursor_shape }
        )),
        "m" => Some("0m".to_owned()),
        "r" => Some(format!("{};{}r", top_margin + 1, bottom_margin + 1)),
        _ => None,
    };
    match answer {
        Some(value) => format!("\x1bP1$r{value}\x1b\\"),
        None => "\x1bP0$r\x1b\\".to_owned(),
    }
}

/// Cursor Position Report (`CSI row;col R` or `CSI ? row;col R`), taking 0-based coordinates.
#[must_use]
pub fn cpr_reply(row_0based: usize, col_0based: usize, private: bool) -> String {
    if private {
        format!("\x1b[?{};{}R", row_0based + 1, col_0based + 1)
    } else {
        format!("\x1b[{};{}R", row_0based + 1, col_0based + 1)
    }
}

/// Device Status Report "OK" (`CSI 0 n`).
#[must_use]
pub const fn dsr_status_reply() -> &'static str {
    "\x1b[0n"
}

/// Primary Device Attributes (`CSI ? 62 ; 22 c`).
#[must_use]
pub const fn da1_reply() -> &'static str {
    "\x1b[?62;22c"
}

/// Secondary Device Attributes (`CSI > 1 ; 10 ; 0 c`).
#[must_use]
pub const fn da2_reply() -> &'static str {
    "\x1b[>1;10;0c"
}

/// Terminal version reply (`DCS > | Horizon 1.0 ST`).
#[must_use]
pub const fn xtversion_reply() -> &'static str {
    "\x1bP>|Horizon 1.0\x1b\\"
}

/// Kitty keyboard protocol flags query reply (`CSI ? flags u`).
#[must_use]
pub fn kitty_keyboard_query_reply(flags: i32) -> String {
    format!("\x1b[?{flags}u")
}
