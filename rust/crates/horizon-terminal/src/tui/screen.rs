//! The screen of a program with a screen of its own: a grid of cells written a cell at a time or a text at a time in
//! the palette's sixteen colours, boxes, the cursor, and the one synchronised frame of escape sequences it comes to.

use std::fmt::Write as _;

use horizon_hidl::Value;

const BOLD: u8 = 1;
const DIM: u8 = 2;
const UNDERLINE: u8 = 4;
const INVERSE: u8 = 8;
const ITALIC: u8 = 16;
const DEFAULT: u8 = 255;

/// What a cell holds and how it is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cell {
    ch: char,
    fg: u8,
    bg: u8,
    flags: u8,
}

impl Cell {
    const BLANK: Self = Self {
        ch: ' ',
        fg: DEFAULT,
        bg: DEFAULT,
        flags: 0,
    };
}

/// The cells and the cursor.
pub(super) struct Screen {
    columns: usize,
    rows: usize,
    cells: Vec<Cell>,
    show_cursor: bool,
    cursor: (usize, usize),
}

impl Screen {
    pub(super) fn new(columns: usize, rows: usize) -> Self {
        let (columns, rows) = (columns.max(1), rows.max(1));
        Self {
            columns,
            rows,
            cells: vec![Cell::BLANK; columns * rows],
            show_cursor: false,
            cursor: (0, 0),
        }
    }

    pub(super) fn columns(&self) -> usize {
        self.columns
    }

    pub(super) fn rows(&self) -> usize {
        self.rows
    }

    /// A new size, with nothing on it.
    pub(super) fn resize(&mut self, columns: usize, rows: usize) {
        self.columns = columns.max(1);
        self.rows = rows.max(1);
        self.cells = vec![Cell::BLANK; self.columns * self.rows];
    }

    pub(super) fn clear(&mut self) {
        self.cells.fill(Cell::BLANK);
    }

    /// The screen as text, a row a line.
    pub(super) fn text(&self) -> String {
        let mut text = String::with_capacity((self.columns + 1) * self.rows);
        for row in self.cells.chunks(self.columns) {
            text.extend(row.iter().map(|cell| cell.ch));
            text.push('\n');
        }
        text
    }

    /// Writes a text at a cell and says where the next would go. What is off the screen is not drawn, and a control
    /// character is a space.
    pub(super) fn write(&mut self, x: i64, y: i64, text: &str, style: Cell) -> i64 {
        let mut x = x;
        let on_screen = usize::try_from(y).ok().filter(|&y| y < self.rows);
        for c in text.chars() {
            if let (Some(row), Ok(column)) = (on_screen, usize::try_from(x))
                && column < self.columns
            {
                self.cells[row * self.columns + column] = Cell {
                    ch: if c < ' ' { ' ' } else { c },
                    ..style
                };
            }
            x += 1;
        }
        x
    }

    pub(super) fn fill(&mut self, x: i64, y: i64, width: i64, height: i64, c: char, style: Cell) {
        let style = Cell { ch: c, ..style };
        let rows = clamp_range(y, height, self.rows);
        let columns = clamp_range(x, width, self.columns);
        for row in rows {
            for column in columns.clone() {
                self.cells[row * self.columns + column] = style;
            }
        }
    }

    pub(super) fn draw_box(
        &mut self,
        (x, y): (i64, i64),
        (width, height): (i64, i64),
        title: &str,
        style: Cell,
        heavy: bool,
    ) {
        if width < 2 || height < 2 {
            return;
        }
        let corners: Vec<char> = if heavy { "┏┓┗┛━┃" } else { "╭╮╰╯─│" }.chars().collect();
        let across: String = std::iter::repeat_n(corners[4], usize::try_from(width - 2).unwrap_or(0)).collect();
        self.write(x, y, &format!("{}{across}{}", corners[0], corners[1]), style);
        self.write(
            x,
            y + height - 1,
            &format!("{}{across}{}", corners[2], corners[3]),
            style,
        );
        for row in y + 1..y + height - 1 {
            self.write(x, row, &corners[5].to_string(), style);
            self.write(x + width - 1, row, &corners[5].to_string(), style);
        }

        if !title.is_empty() && width > 4 {
            let room = usize::try_from(width - 4).unwrap_or(0);
            let shown: String = title.chars().take(room).collect();
            let bold = Cell {
                flags: style.flags | BOLD,
                ..style
            };
            self.write(x + 1, y, &format!(" {shown} "), bold);
        }
    }

    /// Where the cursor is shown, or nowhere.
    pub(super) fn set_cursor(&mut self, at: Option<(i64, i64)>) {
        self.show_cursor = at.is_some();
        if let Some((x, y)) = at {
            let clamp = |value: i64, size: usize| {
                usize::try_from(value.max(0))
                    .unwrap_or(0)
                    .min(size.saturating_sub(1))
            };
            self.cursor = (clamp(x, self.columns), clamp(y, self.rows));
        }
    }

    /// The cells as one frame of text with its colours, synchronised so the pane never shows half of one.
    pub(super) fn frame(&self) -> String {
        let mut frame = String::with_capacity(self.columns * self.rows + 256);
        frame.push_str("\u{1b}[?2026h");
        for (y, row) in self.cells.chunks(self.columns).enumerate() {
            let _ = write!(frame, "\u{1b}[{};1H", y + 1);
            let mut last = Cell {
                ch: ' ',
                fg: 254,
                bg: 254,
                flags: 255,
            };
            // The last cell of the last row would scroll the screen, it is left out
            let end = if y == self.rows - 1 {
                self.columns - 1
            } else {
                self.columns
            };
            for cell in &row[..end] {
                if cell.fg != last.fg || cell.bg != last.bg || cell.flags != last.flags {
                    append_style(&mut frame, *cell);
                    last = *cell;
                }
                frame.push(cell.ch);
            }
        }

        frame.push_str("\u{1b}[0m");
        if self.show_cursor {
            let _ = write!(
                frame,
                "\u{1b}[{};{}H\u{1b}[?25h",
                self.cursor.1 + 1,
                self.cursor.0 + 1
            );
        } else {
            frame.push_str("\u{1b}[?25l");
        }
        frame.push_str("\u{1b}[?2026l");
        frame
    }
}

/// The part of `start..start + length` that is inside `0..size`.
fn clamp_range(start: i64, length: i64, size: usize) -> std::ops::Range<usize> {
    let size = i64::try_from(size).unwrap_or(i64::MAX);
    let from = start.max(0).min(size);
    let to = start.saturating_add(length).clamp(from, size);
    usize::try_from(from).unwrap_or(0)..usize::try_from(to).unwrap_or(0)
}

fn append_style(frame: &mut String, cell: Cell) {
    frame.push_str("\u{1b}[0");
    for (flag, code) in [
        (BOLD, ";1"),
        (DIM, ";2"),
        (ITALIC, ";3"),
        (UNDERLINE, ";4"),
        (INVERSE, ";7"),
    ] {
        if cell.flags & flag != 0 {
            frame.push_str(code);
        }
    }
    if cell.fg != DEFAULT {
        let _ = write!(frame, "{}{}", if cell.fg < 8 { ";3" } else { ";9" }, cell.fg % 8);
    }
    if cell.bg != DEFAULT {
        let _ = write!(frame, "{}{}", if cell.bg < 8 { ";4" } else { ";10" }, cell.bg % 8);
    }
    frame.push('m');
}

/* Styles, "bold red on blue", or an object { fg, bg, bold, dim, italic, underline, inverse } */

const COLOUR_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// A style a program gave, a text or an object, the plain one for anything else.
pub(super) fn style_of(value: Option<&Value>) -> Cell {
    match value {
        Some(Value::String(text)) => parse_style(text),
        Some(object @ Value::Object(_)) => from_object(object),
        _ => Cell::BLANK,
    }
}

fn parse_style(style: &str) -> Cell {
    let mut cell = Cell::BLANK;
    let mut background = false;
    for word in style.split(' ').filter(|word| !word.is_empty()) {
        match word.to_lowercase().as_str() {
            "on" => background = true,
            "bold" => cell.flags |= BOLD,
            "dim" => cell.flags |= DIM,
            "italic" => cell.flags |= ITALIC,
            "underline" => cell.flags |= UNDERLINE,
            "inverse" | "selected" => cell.flags |= INVERSE,
            "default" | "plain" => {}
            _ => {
                let colour = colour_of(word);
                if colour != DEFAULT {
                    if background {
                        cell.bg = colour;
                    } else {
                        cell.fg = colour;
                    }
                }
            }
        }
    }
    cell
}

fn from_object(value: &Value) -> Cell {
    let mut cell = Cell::BLANK;
    if let Some(Value::String(name)) = value.get("fg") {
        cell.fg = colour_of(name);
    }
    if let Some(Value::String(name)) = value.get("bg") {
        cell.bg = colour_of(name);
    }
    for (key, flag) in [
        ("bold", BOLD),
        ("dim", DIM),
        ("italic", ITALIC),
        ("underline", UNDERLINE),
        ("inverse", INVERSE),
    ] {
        if value.get(key) == Some(&Value::Bool(true)) {
            cell.flags |= flag;
        }
    }
    cell
}

/// A colour of the sixteen by its name, `bright_red` for the bright ones, accent is cyan and error red.
fn colour_of(name: &str) -> u8 {
    let lower = name.to_lowercase();
    let bright = lower.starts_with("bright_");
    let lower = if bright { &lower[7..] } else { &lower[..] };
    let lower = match lower {
        "accent" => "cyan",
        "error" => "red",
        "warning" => "yellow",
        "success" => "green",
        "link" => "blue",
        "grey" | "gray" => "black",
        other => other,
    };
    let Some(index) = COLOUR_NAMES.iter().position(|colour| *colour == lower) else {
        return DEFAULT;
    };
    let index = u8::try_from(index).unwrap_or(0);
    if bright || name == "grey" || name == "gray" {
        index + 8
    } else {
        index
    }
}
