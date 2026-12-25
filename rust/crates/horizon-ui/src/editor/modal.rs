//! Modal commands operate on the editor's document and native selections.
use super::*;
use TextPosition as Pos;
use std::collections::HashMap;
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalDialect {
    #[default]
    Off,
    Vim,
    Helix,
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalMode {
    #[default]
    Normal,
    Insert,
    Replace,
    Visual,
    VisualLine,
    Command,
}
use ModalMode::*;
#[derive(Default)]
pub(super) struct Modal {
    dialect: ModalDialect,
    mode: ModalMode,
    count: usize,
    operator_count: usize,
    op: Option<char>,
    pending: Option<char>,
    reg: Option<char>,
    registers: HashMap<char, (String, bool)>,
    marks: HashMap<char, Pos>,
    find: Option<(char, char)>,
    origin: Pos,
    head: Pos,
    command: String,
    requests: Vec<String>,
    record: String,
    last: String,
}
impl CodeEditor {
    pub fn modal_dialect(&self) -> ModalDialect {
        self.modal.dialect
    }
    pub fn modal_mode(&self) -> ModalMode {
        self.modal.mode
    }
    pub fn modal_status(&self) -> &str {
        if self.modal.dialect == ModalDialect::Off {
            return "";
        }
        match self.modal.mode {
            Normal => "NORMAL",
            Insert => "INSERT",
            Replace => "REPLACE",
            Visual => "VISUAL",
            VisualLine => "VISUAL LINE",
            Command => &self.modal.command,
        }
    }
    pub fn take_modal_commands(&mut self) -> Vec<String> {
        std::mem::take(&mut self.modal.requests)
    }
    pub fn set_modal_dialect(&mut self, dialect: ModalDialect) {
        self.exit_modal();
        self.modal = Modal {
            dialect,
            ..Default::default()
        };
    }
    pub fn modal_uses_block_caret(&self) -> bool {
        self.modal.dialect != ModalDialect::Off
            && matches!(self.modal.mode, Normal | Visual | VisualLine)
    }
    fn exit_modal(&mut self) {
        if matches!(self.modal.mode, Insert | Replace) {
            self.doc.end_undo_group();
            if self.doc.caret().column > 0 && !self.doc.has_extra_carets() {
                self.doc.move_horizontally(-1, false);
            }
            self.modal.last = std::mem::take(&mut self.modal.record);
        } else if matches!(self.modal.mode, Visual | VisualLine) {
            self.doc.move_to(self.modal.head, false);
        }
        self.modal.mode = Normal;
        self.modal.pending = None;
        self.modal.op = None;
        self.modal.count = 0;
        self.modal.operator_count = 0;
        self.modal.record.clear();
    }
    pub(super) fn modal_key(&mut self, key: Key, ctrl: bool) -> bool {
        if self.modal.dialect == ModalDialect::Off {
            return false;
        }
        if key == Key::Escape {
            self.exit_modal();
            return true;
        }
        if matches!(self.modal.mode, Insert | Replace) {
            return false;
        }
        if ctrl {
            if key == Key::R && !self.read_only {
                self.doc.redo();
                return true;
            }
            return false;
        }
        match key {
            Key::Left => self.modal_input('h'),
            Key::Right => self.modal_input('l'),
            Key::Up => self.modal_input('k'),
            Key::Down => self.modal_input('j'),
            Key::Home => self.modal_input('0'),
            Key::End => self.modal_input('$'),
            Key::Enter | Key::KeypadEnter => self.modal_input('\n'),
            Key::Backspace if self.modal.mode == Command => {
                self.modal.command.pop();
                true
            }
            _ => false,
        }
    }
    fn line_span(&self, start: usize, end: usize) -> (Pos, Pos) {
        let last = self.doc.line_count() - 1;
        (
            Pos::new(start, 0),
            if end >= last {
                Pos::new(last, self.doc.line_at(last).len())
            } else {
                Pos::new(end + 1, 0)
            },
        )
    }
    fn modal_verb(&mut self, op: char, linewise: bool) {
        let mut from = self.doc.selection_start();
        let to = self.doc.selection_end();
        let text = self.doc.selected_text();
        if matches!(op, 'y' | 'd' | 'c') {
            let entry = (
                text.strip_suffix('\n')
                    .filter(|_| linewise)
                    .unwrap_or(&text)
                    .to_owned(),
                linewise,
            );
            self.modal.registers.insert('"', entry.clone());
            if let Some(r) = self.modal.reg.take() {
                self.modal.registers.insert(r, entry);
            }
        }
        self.modal.mode = Normal;
        match op {
            'y' => self.doc.move_to(from, false),
            'd' | 'c' if !self.read_only => {
                if op == 'c' {
                    self.doc.begin_undo_group();
                    self.modal.mode = Insert;
                }
                if linewise
                    && to.line == self.doc.line_count() - 1
                    && to.column == self.doc.line_at(to.line).len()
                    && from.line > 0
                    && op == 'd'
                {
                    from.line -= 1;
                    from.column = self.doc.line_at(from.line).len();
                    self.doc.select(from, to);
                }
                if self.doc.has_selection() {
                    self.doc.insert("");
                }
            }
            '>' => self.doc.indent_lines(),
            '<' => self.doc.outdent(),
            _ => {}
        }
    }
    fn modal_command(&mut self) {
        let cmd = std::mem::take(&mut self.modal.command);
        self.modal.mode = Normal;
        if let Some(query) = cmd.strip_prefix('s') {
            let start = self.doc.selection_start();
            let end = self.doc.selection_end();
            let options = horizon_text::FindOptions {
                match_case: true,
                regex: true,
                whole_word: false,
                ..Default::default()
            };
            let matches = self.doc.find_all(query, options);
            let mut ranges = matches.into_iter().filter_map(|m| {
                let a = Pos::new(m.line, m.column);
                let b = Pos::new(m.line, m.column + m.length);
                (a >= start && b <= end).then_some(horizon_text::TextSelection::new(b, a))
            });
            if let Some(first) = ranges.next() {
                self.doc.select(first.anchor, first.caret);
                self.doc.set_extra_carets(ranges);
            }
        } else if let Ok(line) = cmd.trim_start_matches(':').parse::<usize>() {
            self.doc.move_to(Pos::new(line.saturating_sub(1), 0), false);
        } else if let Some(sub) = cmd.strip_prefix(":%s/") {
            let mut it = sub.split('/');
            if let (Some(q), Some(r)) = (it.next(), it.next()) {
                self.doc.replace_all(
                    q,
                    r,
                    horizon_text::FindOptions {
                        regex: true,
                        match_case: true,
                        whole_word: false,
                        ..Default::default()
                    },
                );
            }
        } else {
            self.modal.requests.push(cmd);
        }
    }
    pub(super) fn modal_input(&mut self, ch: char) -> bool {
        if self.modal.dialect == ModalDialect::Off {
            return false;
        }
        if ch == '\u{1b}' {
            self.exit_modal();
            return true;
        }
        if self.read_only {
            return false;
        }
        if self.modal.mode == Command {
            if matches!(ch, '\r' | '\n') {
                self.modal_command();
            } else {
                self.modal.command.push(ch);
            }
            return true;
        }
        if matches!(self.modal.mode, Insert | Replace) {
            self.modal.record.push(ch);
            if self.modal.mode == Replace
                && self.doc.caret().column < self.doc.line_at(self.doc.caret().line).len()
            {
                self.doc.move_horizontally(1, true);
                self.doc.insert(&ch.to_string());
                return true;
            }
            return false;
        }
        if ch == '.' && self.modal.pending.is_none() {
            let replay = self.modal.last.clone();
            for c in replay.chars() {
                self.type_character(c);
            }
            self.exit_modal();
            return true;
        }
        self.modal.record.push(ch);
        let v = self.doc.version();
        self.run_modal(ch);
        if self.modal.mode == Normal
            && self.modal.pending.is_none()
            && self.modal.op.is_none()
            && self.modal.count == 0
        {
            if v != self.doc.version() && ch != 'u' {
                self.modal.last = std::mem::take(&mut self.modal.record);
            }
            self.modal.record.clear();
        }
        true
    }
    fn run_modal(&mut self, ch: char) {
        let hx = self.modal.dialect == ModalDialect::Helix;
        let visual = matches!(self.modal.mode, Visual | VisualLine);
        let pos = if visual {
            self.modal.head
        } else {
            self.doc.caret()
        };
        let line = pos.line;
        let last = self.doc.line_count() - 1;
        let pending = self.modal.pending.take();
        if (pending == Some('M') || (pending.is_none() && (self.modal.op.is_some() || visual)))
            && matches!(ch, 'i' | 'a')
        {
            self.modal.pending = Some(ch);
            return;
        }
        if hx && ch == 'm' && pending.is_none() {
            self.modal.pending = Some('M');
            return;
        }
        if pending.is_none() && ch.is_ascii_digit() && (ch != '0' || self.modal.count > 0) {
            self.modal.count = self
                .modal
                .count
                .saturating_mul(10)
                .saturating_add((ch as u8 - b'0') as usize);
            return;
        }
        let count = std::mem::take(&mut self.modal.count);
        let n = count
            .max(1)
            .saturating_mul(std::mem::take(&mut self.modal.operator_count).max(1));
        let mut op = self.modal.op.take();
        let mut target = pos;
        if let Some(prefix) = pending {
            match prefix {
                'i' | 'a' => {
                    if let Some((a, b)) = self.modal_object(pos, ch, prefix == 'a') {
                        self.doc.select(a, b);
                        if let Some(verb) = op {
                            self.modal_verb(verb, false);
                        } else if visual {
                            self.modal.origin = a;
                            self.modal.head = self.doc.adjacent(b, -1);
                        }
                    }
                    return;
                }
                '"' => {
                    self.modal.reg = Some(ch);
                    return;
                }
                'm' => {
                    self.modal.marks.insert(ch, pos);
                    return;
                }
                '\'' | '\x60' => {
                    if let Some(p) = self.modal.marks.get(&ch) {
                        target = *p;
                        if prefix == '\'' {
                            target.column = indent(self.doc.line_at(p.line));
                        }
                    }
                }
                'g' => {
                    if ch == 'g' {
                        target.line = n.saturating_sub(1).min(last);
                        target.column = indent(self.doc.line_at(target.line));
                    } else if ch == 'e' {
                        target = Pos::new(last, self.doc.line_at(last).len());
                    }
                }
                'r' => {
                    let text = self.doc.line_at(line);
                    let len = text[pos.column..]
                        .graphemes(true)
                        .take(n)
                        .map(str::len)
                        .sum::<usize>();
                    if len > 0 {
                        self.doc.select(pos, Pos::new(line, pos.column + len));
                        self.doc
                            .insert(&ch.to_string().repeat(text_count(&self.doc.selected_text())));
                        self.doc.move_to(pos, false);
                    }
                    return;
                }
                'f' | 'F' | 't' | 'T' => {
                    self.modal.find = Some((prefix, ch));
                    target = find(self.doc.line_at(line), pos, prefix, ch, n);
                }
                _ => return,
            }
        } else {
            match ch {
                '"' | 'm' | '\'' | '\x60' | 'g' | 'f' | 't' | 'F' | 'T' | 'r' => {
                    self.modal.pending = Some(ch);
                    self.modal.op = op;
                    self.modal.count = if op.is_some() { n } else { count };
                    return;
                }
                ':' | 's' if ch == ':' || hx => {
                    self.modal.command = ch.to_string();
                    self.modal.mode = Command;
                    return;
                }
                'o' if visual => {
                    let old = self.modal.origin;
                    self.modal.origin = self.modal.head;
                    self.modal_select(old);
                    return;
                }
                'v' | 'V' => {
                    if visual {
                        self.exit_modal();
                        return;
                    }
                    self.modal.mode = if ch == 'v' { Visual } else { VisualLine };
                    self.modal.origin = pos;
                    self.modal.head = pos;
                    self.modal_select(pos);
                    return;
                }
                'd' | 'c' | 'y' | '>' | '<' => {
                    let whole = op == Some(ch);
                    if !whole && !visual && !hx {
                        self.modal.op = Some(ch);
                        self.modal.operator_count = n;
                        return;
                    }
                    if whole {
                        let (a, b) = self.line_span(line, line.saturating_add(n - 1));
                        self.doc.select(a, b);
                    }
                    self.modal_verb(ch, whole || self.modal.mode == VisualLine);
                    return;
                }
                'x' if hx => {
                    let a = self.doc.selection_start().line;
                    let (a, b) = self.line_span(a, line.saturating_add(n - 1));
                    self.doc.select(a, b);
                    return;
                }
                'x' | 'X' | 's' | 'D' | 'C' | 'Y' | 'S' => {
                    if ch == 'Y' || ch == 'S' {
                        let (a, b) = self.line_span(line, line);
                        self.doc.select(a, b);
                    } else if matches!(ch, 'D' | 'C') {
                        self.doc.move_end(true);
                    } else if !visual {
                        for _ in 0..n {
                            let before = self.doc.caret();
                            self.doc
                                .move_horizontally(if ch == 'X' { -1 } else { 1 }, true);
                            if before == self.doc.caret() {
                                break;
                            }
                        }
                    }
                    self.modal_verb(
                        match ch {
                            'C' | 's' | 'S' => 'c',
                            'Y' => 'y',
                            _ => 'd',
                        },
                        matches!(ch, 'Y' | 'S'),
                    );
                    return;
                }
                'i' | 'a' | 'I' | 'A' | 'R' | 'o' | 'O' => {
                    self.doc.begin_undo_group();
                    self.modal.mode = if ch == 'R' { Replace } else { Insert };
                    let s = self.doc.line_at(line);
                    match ch {
                        'a' if pos.column < s.len() => self.doc.move_horizontally(1, false),
                        'I' => self.doc.move_to(Pos::new(line, indent(s)), false),
                        'A' => self.doc.move_end(false),
                        'o' | 'O' => {
                            let pad = s[..indent(s)].to_owned();
                            if ch == 'o' {
                                self.doc.move_end(false);
                                self.doc.insert(&format!("\n{pad}"));
                            } else {
                                self.doc.move_to(Pos::new(line, 0), false);
                                self.doc.insert(&format!("{pad}\n"));
                                self.doc.move_to(Pos::new(line, pad.len()), false);
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                'J' => {
                    if line < last {
                        let a = Pos::new(line, self.doc.line_at(line).len());
                        let b = Pos::new(line + 1, indent(self.doc.line_at(line + 1)));
                        self.doc.select(a, b);
                        self.doc.insert(" ");
                    }
                    return;
                }
                'u' => {
                    self.doc.undo();
                    return;
                }
                'p' | 'P' => {
                    if let Some((text, whole)) = self
                        .modal
                        .registers
                        .get(&self.modal.reg.take().unwrap_or('"'))
                    {
                        if *whole {
                            if ch == 'p' {
                                self.doc.move_end(false);
                                self.doc.insert(&format!("\n{text}"));
                            } else {
                                self.doc.move_to(Pos::new(line, 0), false);
                                self.doc.insert(&format!("{text}\n"));
                            }
                        } else {
                            if ch == 'p' && pos.column < self.doc.line_at(line).len() {
                                self.doc.move_horizontally(1, false);
                            }
                            self.doc.insert(text);
                        }
                    }
                    return;
                }
                'j' | 'k' | '\n' | '\r' => {
                    target.line = if ch == 'k' {
                        line.saturating_sub(n)
                    } else {
                        line.saturating_add(n).min(last)
                    };
                    target = self.doc.clamp(target);
                }
                'G' => {
                    target.line = if count == 0 { last } else { (n - 1).min(last) };
                    target.column = indent(self.doc.line_at(target.line));
                }
                '0' => target.column = 0,
                '^' => target.column = indent(self.doc.line_at(line)),
                '$' => {
                    target.column = self.doc.line_at(line).len();
                    if op.is_none() && target.column > 0 {
                        target = self.doc.adjacent(target, -1);
                    }
                }
                '%' => {
                    if let Some((a, b)) = compute_bracket_pair(&self.doc, |l| self.line_spans(l), usize::MAX) {
                        target = if pos == a { b } else { a };
                    }
                }
                ';' | ',' => {
                    if let Some((mut k, c)) = self.modal.find {
                        if ch == ',' {
                            k = if k.is_uppercase() {
                                k.to_ascii_lowercase()
                            } else {
                                k.to_ascii_uppercase()
                            };
                        }
                        target = find(self.doc.line_at(line), pos, k, c, n);
                    }
                }
                'h' | 'l' | 'w' | 'W' | 'b' | 'B' | 'e' | 'E' => {
                    for _ in 0..n {
                        let before = target;
                        match ch {
                            'h' | 'l' => {
                                target = self.doc.adjacent(target, if ch == 'h' { -1 } else { 1 })
                            }
                            'b' | 'B' => target = self.doc.word_boundary(target, -1),
                            'w' | 'W' if op != Some('c') => {
                                target = self.doc.word_boundary(target, 1)
                            }
                            _ => {
                                let end = self.doc.word_at(target).1;
                                target.column = end;
                                if op.is_none() && end > 0 {
                                    target = self.doc.adjacent(target, -1);
                                }
                            }
                        }
                        if before == target {
                            break;
                        }
                    }
                }
                _ => return,
            }
        }
        if let Some(op) = op.take() {
            if matches!(ch, 'j' | 'k' | 'G') || pending == Some('g') {
                let (a, b) = self.line_span(pos.line.min(target.line), pos.line.max(target.line));
                self.doc.select(a, b);
                self.modal_verb(op, true);
            } else {
                if matches!(pending, Some('f' | 'F' | 't' | 'T')) && target > pos {
                    target = self.doc.adjacent(target, 1);
                }
                self.doc.select(pos, target);
                self.modal_verb(op, false);
            }
        } else if visual {
            self.modal_select(target);
        } else if hx && matches!(ch, 'w' | 'b' | 'e' | 'h' | 'l') {
            self.doc.select(pos, target);
        } else {
            self.doc.move_to(target, false);
        }
    }
    fn modal_object(&self, at: Pos, ch: char, around: bool) -> Option<(Pos, Pos)> {
        let s = self.doc.line_at(at.line);
        if ch == 'w' || ch == 'W' {
            let (mut start, mut end) = self.doc.word_at(at);
            if around {
                let trailing = s[end..].len() - s[end..].trim_start().len();
                if trailing == 0 {
                    start = s[..start].trim_end().len();
                } else {
                    end += trailing;
                }
            }
            return (start < end).then_some((Pos::new(at.line, start), Pos::new(at.line, end)));
        }
        if matches!(ch, '\'' | '"' | '\x60') {
            let a = s[..at.column].rfind(ch)?;
            let b = at.column + s[at.column..].find(ch)?;
            return Some((
                Pos::new(at.line, a + usize::from(!around)),
                Pos::new(at.line, b + usize::from(around)),
            ));
        }
        let (open, close) = match ch {
            '(' | ')' | 'b' => ('(', ')'),
            '{' | '}' | 'B' | 'f' | 'c' => ('{', '}'),
            '[' | ']' => ('[', ']'),
            '<' | '>' => ('<', '>'),
            _ => return None,
        };
        let mut stack = Vec::new();
        let mut candidate = None;
        for line in 0..self.doc.line_count() {
            let src = self.doc.line_at(line);
            for (i, c) in src.char_indices() {
                let p = Pos::new(line, i);
                if c == open {
                    stack.push(p);
                } else if c == close
                    && let Some(a) = stack.pop()
                    && a <= at
                    && at <= p
                {
                    if matches!(ch, 'f' | 'c') && a.line < line {
                        let region = if around {
                            self.line_span(a.line, line)
                        } else {
                            (Pos::new(a.line + 1, 0), Pos::new(line, 0))
                        };
                        if ch == 'c' {
                            return Some(region);
                        }
                        candidate = Some(region);
                    } else {
                        return Some(if around {
                            (a, Pos::new(line, i + 1))
                        } else {
                            (Pos::new(a.line, a.column + 1), p)
                        });
                    }
                }
            }
            if line >= at.line && stack.is_empty() {
                break;
            }
        }
        candidate
    }
    fn modal_select(&mut self, target: Pos) {
        self.modal.head = target;
        let a = self.modal.origin.min(target);
        let b = self.modal.origin.max(target);
        let (a, b) = if self.modal.mode == VisualLine {
            self.line_span(a.line, b.line)
        } else {
            (a, self.doc.adjacent(b, 1))
        };
        self.doc.select(a, b);
    }
}
fn indent(s: &str) -> usize {
    s.len() - s.trim_start().len()
}
fn text_count(s: &str) -> usize {
    s.graphemes(true).count()
}
fn find(s: &str, p: Pos, k: char, c: char, n: usize) -> Pos {
    let mut it = s.char_indices().filter(|(_, x)| *x == c);
    let found = if k.is_lowercase() {
        it.find(|(i, _)| *i > p.column)
            .and_then(|first| if n == 1 { Some(first) } else { it.nth(n - 2) })
    } else {
        it.rev().filter(|(i, _)| *i < p.column).nth(n - 1)
    };
    found.map_or(p, |(i, _)| {
        Pos::new(
            p.line,
            match k {
                't' => s[..i]
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(j, _)| j),
                'T' => i + c.len_utf8(),
                _ => i,
            },
        )
    })
}
