//! The colouring of HIDL: a line scanner and, over it, what only a pass over the tokens of the whole text knows.
//!
//! The line scanner handles HIDL v1 and the declarative schema files. The overlay supplies context
//! that can cross lines, such as function parameters, destructuring and calls.
//!
//! Columns are UTF-8 byte offsets.

use std::collections::HashSet;
use std::sync::Arc;

use crate::scopes::SyntaxScopes;
use crate::{LineState, StringDelimiter, SyntaxKind, SyntaxSpan, bracket_kind};

/// What the language has in it before anybody writes a line (C# `Builtins`: `HIDLRuntime.GlobalScope` less
/// `true`, `false` and `null`, plus `compositor`).
const BUILTINS: &[&str] = &[
    "compositor",
    "version",
    "reset",
    "to_text",
    "keys",
    "values",
    "has",
    "entries",
    "range",
    "print",
    "merge",
    "error",
    "include",
    "defined",
    "definition",
    "text",
    "number",
    "format",
    "typeof",
    "len",
    "math",
    "me",
    "nodes",
    "world",
    "assets",
    "prefabs",
    "layers",
    "tags",
    "actions",
    "input",
    "this",
    "vec",
];

/// Whether a name is one the language comes with (`print`, `include`, `math`), or the compositor.
#[must_use]
pub fn is_builtin(name: &str) -> bool {
    BUILTINS.contains(&name)
}

/* ------------------------------------------------------------------ the line scanner */

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prev {
    None,
    Dot,
    CompositorDot,
    DeclarationKeyword,
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn char_at(line: &str, i: usize) -> char {
    line[i..].chars().next().unwrap_or('\0')
}

fn skip_spaces(line: &str, mut i: usize) -> usize {
    while i < line.len() {
        let c = char_at(line, i);
        if !c.is_whitespace() {
            break;
        }
        i += c.len_utf8();
    }
    i
}

fn next_non_space(line: &str, i: usize) -> char {
    let at = skip_spaces(line, i);
    if at < line.len() {
        char_at(line, at)
    } else {
        '\0'
    }
}

/// Appends a span, joining it to the one before when that is of the same kind (the gap between them too), except
/// brackets, which stay one to a span.
fn add_span(spans: &mut Vec<SyntaxSpan>, from: usize, to: usize, kind: SyntaxKind) {
    if to <= from {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && !kind.is_bracket() {
            last.length = to - last.start;
            return;
        }
    }
    spans.push(SyntaxSpan::new(from, to - from, kind));
}

fn add_trimmed(
    spans: &mut Vec<SyntaxSpan>,
    line: &str,
    mut from: usize,
    mut to: usize,
    kind: SyntaxKind,
) {
    while from < to {
        let c = char_at(line, from);
        if !c.is_whitespace() {
            break;
        }
        from += c.len_utf8();
    }
    while to > from {
        let Some(c) = line[..to].chars().next_back() else {
            break;
        };
        if !c.is_whitespace() {
            break;
        }
        to -= c.len_utf8();
    }
    add_span(spans, from, to, kind);
}

fn scan_digits(bytes: &[u8], mut i: usize, is_digit: impl Fn(u8) -> bool) -> usize {
    while bytes.get(i).is_some_and(|&b| b == b'_' || is_digit(b)) {
        i += 1;
    }
    i
}

fn scan_number(line: &str, start: usize) -> usize {
    let bytes = line.as_bytes();
    if bytes[start] == b'0' {
        match bytes.get(start + 1) {
            Some(b'x' | b'X') => return scan_digits(bytes, start + 2, |b| b.is_ascii_hexdigit()),
            Some(b'b' | b'B') => {
                return scan_digits(bytes, start + 2, |b| matches!(b, b'0' | b'1'));
            }
            Some(b'o' | b'O') => {
                return scan_digits(bytes, start + 2, |b| matches!(b, b'0'..=b'7'));
            }
            _ => {}
        }
    }

    let decimal = |i| scan_digits(bytes, i, |b| b.is_ascii_digit());
    let mut i = decimal(start + usize::from(bytes[start] == b'.'));
    if bytes.get(i) == Some(&b'x') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        return decimal(i + 1);
    }
    // HIDL also uses a three-part numeric version.
    let parts = if bytes[start] == b'.' { 0 } else { 2 };
    for _ in 0..parts {
        if bytes.get(i) != Some(&b'.') || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            break;
        }
        i = decimal(i + 1);
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let mut exponent = i + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        if bytes.get(exponent).is_some_and(u8::is_ascii_digit) {
            i = decimal(exponent);
        }
    }
    for unit in ["deg", "rad", "pct", "fr", "px", "em", "pt", "ms", "s"] {
        if let Some(rest) = line[i..].strip_prefix(unit)
            && !rest.chars().next().is_some_and(is_ident_part)
        {
            return i + unit.len();
        }
    }
    // A glued-on percent is a unit; between operands it is modulo.
    if let Some(rest) = line[i..].strip_prefix('%')
        && !rest.chars().next().is_some_and(is_ident_part)
    {
        i += 1;
    }
    i
}

fn ident_end(text: &str, mut i: usize) -> usize {
    while i < text.len() && is_ident_part(char_at(text, i)) {
        i += char_at(text, i).len_utf8();
    }
    i
}

fn template_delimiter(line: &str, i: usize) -> Option<(StringDelimiter, usize)> {
    if line[i..].starts_with("`") {
        Some((StringDelimiter::Backtick, 1))
    } else if line[i..].starts_with(r#"$""#) {
        Some((StringDelimiter::Double, 2))
    } else {
        None
    }
}

/// Scans one line of HIDL from the state the line before ended in, and leaves the state the line ends in.
pub(crate) fn scan_line(line: &str, state: &mut LineState) -> Vec<SyntaxSpan> {
    let mut spans = Vec::new();
    let len = line.len();
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut prev = Prev::None;

    // A preprocessor line: a '#' first on its line, in code
    if !state.in_template && state.block_comment_depth == 0 {
        let ws = skip_spaces(line, 0);
        if ws < len && bytes[ws] == b'#' {
            scan_directive(line, ws, &mut spans, state);
            return spans;
        }
        i = ws;
    }

    while i < len {
        if state.block_comment_depth > 0 {
            if let Some(close) = line[i..].find("*/") {
                let end = i + close + 2;
                add_trimmed(&mut spans, line, i, end, SyntaxKind::Comment);
                i = end;
                state.block_comment_depth = 0;
            } else {
                add_trimmed(&mut spans, line, i, len, SyntaxKind::Comment);
                return spans;
            }
            continue;
        }

        if state.in_template && state.template_expr_brace_depth == 0 {
            let double = state.in_string == Some(StringDelimiter::Double);
            let quote = if double { b'"' } else { b'`' };
            let mut run_start = i;
            while i < len {
                match bytes[i] {
                    b'\\' if i + 1 < len => {
                        add_trimmed(&mut spans, line, run_start, i, SyntaxKind::Text);
                        let escaped = char_at(line, i + 1).len_utf8();
                        add_span(&mut spans, i, i + 1 + escaped, SyntaxKind::Escape);
                        i += 1 + escaped;
                        run_start = i;
                    }
                    b'{' | b'}' if double && bytes.get(i + 1) == Some(&bytes[i]) => i += 2,
                    b'{' => {
                        add_trimmed(&mut spans, line, run_start, i, SyntaxKind::Text);
                        add_span(&mut spans, i, i + 1, SyntaxKind::Punctuation);
                        state.template_expr_brace_depth = 1;
                        prev = Prev::None;
                        i += 1;
                        run_start = i;
                        break;
                    }
                    b if b == quote => {
                        i += 1;
                        add_trimmed(&mut spans, line, run_start, i, SyntaxKind::Text);
                        pop_template(state);
                        prev = Prev::None;
                        run_start = i;
                        break;
                    }
                    _ => i += char_at(line, i).len_utf8(),
                }
            }
            if i == len && run_start < len {
                add_trimmed(&mut spans, line, run_start, len, SyntaxKind::Text);
            }
            continue;
        }

        let c = char_at(line, i);
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        let next = if i + 1 < len {
            bytes[i + 1] as char
        } else {
            '\0'
        };

        // Comments
        if c == '/' && next == '/' {
            add_trimmed(&mut spans, line, i, len, SyntaxKind::Comment);
            return spans;
        }
        if c == '/' && next == '*' {
            if let Some(close) = line[i + 2..].find("*/") {
                let end = i + 2 + close + 2;
                add_trimmed(&mut spans, line, i, end, SyntaxKind::Comment);
                i = end;
            } else {
                add_trimmed(&mut spans, line, i, len, SyntaxKind::Comment);
                state.block_comment_depth = 1;
                return spans;
            }
            continue;
        }

        // Texts
        if c == '"' {
            i = scan_string(line, i, &mut spans);
            prev = Prev::None;
            continue;
        }

        if let Some((delimiter, width)) = template_delimiter(line, i) {
            add_span(&mut spans, i, i + width, SyntaxKind::Text);
            push_template(state, delimiter);
            prev = Prev::None;
            i += width;
            continue;
        }

        if c == '@' && i + 1 < len && is_ident_start(char_at(line, i + 1)) {
            let end = ident_end(line, i + 1);
            add_span(&mut spans, i, end, SyntaxKind::Directive);
            prev = Prev::None;
            i = end;
            continue;
        }

        // The brace that closes the expression of a template
        if c == '}' && state.in_template && state.template_expr_brace_depth == 1 {
            add_span(&mut spans, i, i + 1, SyntaxKind::Punctuation);
            state.template_expr_brace_depth = 0;
            prev = Prev::None;
            i += 1;
            continue;
        }

        // Numbers
        if c.is_ascii_digit() || (c == '.' && next.is_ascii_digit()) {
            let end = scan_number(line, i);
            add_span(&mut spans, i, end, SyntaxKind::Number);
            prev = Prev::None;
            i = end;
            continue;
        }

        // Names, keywords, constants, builtins
        if is_ident_start(c) {
            let start = i;
            i = ident_end(line, i);
            let (kind, next_prev) = classify_word(&line[start..i], line, i, prev);
            add_span(&mut spans, start, i, kind);
            prev = next_prev;
            continue;
        }

        // Brackets, which inside the expression of a template are punctuation and do not count
        if matches!(c, '(' | '[' | '{' | ')' | ']' | '}') {
            if state.in_template {
                if c == '{' {
                    state.template_expr_brace_depth += 1;
                } else if c == '}' && state.template_expr_brace_depth > 1 {
                    state.template_expr_brace_depth -= 1;
                }
                add_span(&mut spans, i, i + 1, SyntaxKind::Punctuation);
            } else if matches!(c, '(' | '[' | '{') {
                add_span(&mut spans, i, i + 1, bracket_kind(state.bracket_depth));
                state.bracket_depth += 1;
            } else {
                state.bracket_depth = (state.bracket_depth - 1).max(0);
                add_span(&mut spans, i, i + 1, bracket_kind(state.bracket_depth));
            }
            prev = Prev::None;
            i += 1;
            continue;
        }

        // Operators of three and two characters
        if c == '.' && next == '.' && i + 2 < len && bytes[i + 2] == b'.' {
            add_span(&mut spans, i, i + 3, SyntaxKind::Operator);
            prev = Prev::None;
            i += 3;
            continue;
        }
        if c == '=' && next == '>' {
            add_span(&mut spans, i, i + 2, SyntaxKind::Keyword);
            prev = Prev::None;
            i += 2;
            continue;
        }
        if c == '?' && next == '.' && !(i + 2 < len && bytes[i + 2].is_ascii_digit()) {
            add_span(&mut spans, i, i + 2, SyntaxKind::Operator);
            prev = Prev::Dot;
            i += 2;
            continue;
        }
        if matches!(
            (c, next),
            ('=', '=')
                | ('!', '=')
                | ('<', '=')
                | ('>', '=')
                | ('&', '&')
                | ('|', '|')
                | ('?', '?')
                | ('+' | '-' | '*' | '/' | '%', '=')
        ) {
            add_span(&mut spans, i, i + 2, SyntaxKind::Operator);
            prev = Prev::None;
            i += 2;
            continue;
        }
        if matches!(
            c,
            '=' | '+' | '-' | '*' | '/' | '%' | '<' | '>' | '!' | '?' | '|' | '&'
        ) {
            add_span(&mut spans, i, i + 1, SyntaxKind::Operator);
            prev = Prev::None;
            i += 1;
            continue;
        }

        // Punctuation
        if matches!(c, ',' | ':' | ';' | '.') {
            add_span(&mut spans, i, i + 1, SyntaxKind::Punctuation);
            prev = Prev::None;
            if c == '.' && spans.len() >= 2 {
                let before = &spans[spans.len() - 2];
                prev = if before.kind == SyntaxKind::Builtin
                    && &line[before.start..before.start + before.length] == "compositor"
                {
                    Prev::CompositorDot
                } else {
                    Prev::Dot
                };
            } else if c == '.' {
                prev = Prev::Dot;
            }
            i += 1;
            continue;
        }

        // A character the language has no use for
        add_span(&mut spans, i, i + c.len_utf8(), SyntaxKind::Name);
        prev = Prev::None;
        i += c.len_utf8();
    }

    // Double-quoted template text ends at a newline. Holes may continue across lines.
    if state.in_string == Some(StringDelimiter::Double) && state.template_expr_brace_depth == 0 {
        pop_template(state);
    }
    spans
}

fn push_template(state: &mut LineState, delimiter: StringDelimiter) {
    if let Some(parent) = state.in_string {
        state
            .template_parents
            .push((parent, state.template_expr_brace_depth));
    }
    state.in_string = Some(delimiter);
    state.in_template = true;
    state.template_expr_brace_depth = 0;
}

fn pop_template(state: &mut LineState) {
    if let Some((delimiter, depth)) = state.template_parents.pop() {
        state.in_string = Some(delimiter);
        state.template_expr_brace_depth = depth;
    } else {
        state.in_string = None;
        state.in_template = false;
        state.template_expr_brace_depth = 0;
    }
}

fn scan_directive(line: &str, start: usize, spans: &mut Vec<SyntaxSpan>, state: &mut LineState) {
    let len = line.len();
    let bytes = line.as_bytes();
    let mut i = start + 1;
    i = skip_spaces(line, i);
    while i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        i += 1;
    }
    add_trimmed(spans, line, start, i, SyntaxKind::Directive);

    while i < len {
        let c = char_at(line, i);
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        let next = if i + 1 < len {
            bytes[i + 1] as char
        } else {
            '\0'
        };

        if c == '/' && next == '/' {
            add_trimmed(spans, line, i, len, SyntaxKind::Comment);
            return;
        }
        if c == '/' && next == '*' {
            if let Some(close) = line[i + 2..].find("*/") {
                let end = i + 2 + close + 2;
                add_trimmed(spans, line, i, end, SyntaxKind::Comment);
                i = end;
            } else {
                add_trimmed(spans, line, i, len, SyntaxKind::Comment);
                state.block_comment_depth = 1;
                return;
            }
            continue;
        }
        if c == '"' {
            i = scan_string(line, i, spans);
            continue;
        }
        if matches!(
            (c, next),
            ('&', '&') | ('|', '|') | ('=', '=') | ('!', '=') | ('<', '=') | ('>', '=')
        ) {
            add_span(spans, i, i + 2, SyntaxKind::Operator);
            i += 2;
            continue;
        }
        if matches!(c, '!' | '<' | '>') {
            add_span(spans, i, i + 1, SyntaxKind::Operator);
            i += 1;
            continue;
        }
        if matches!(c, '(' | '[' | '{') {
            add_span(spans, i, i + 1, bracket_kind(state.bracket_depth));
            state.bracket_depth += 1;
            i += 1;
            continue;
        }
        if matches!(c, ')' | ']' | '}') {
            state.bracket_depth = (state.bracket_depth - 1).max(0);
            add_span(spans, i, i + 1, bracket_kind(state.bracket_depth));
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && next.is_ascii_digit()) {
            let end = scan_number(line, i);
            add_span(spans, i, end, SyntaxKind::Number);
            i = end;
            continue;
        }
        if is_ident_start(c) {
            let word_start = i;
            i += c.len_utf8();
            while i < len {
                let part = char_at(line, i);
                if !is_ident_part(part) {
                    break;
                }
                i += part.len_utf8();
            }
            let kind = if &line[word_start..i] == "defined" && next_non_space(line, i) == '(' {
                SyntaxKind::Builtin
            } else {
                SyntaxKind::Constant
            };
            add_span(spans, word_start, i, kind);
            continue;
        }
        add_span(spans, i, i + c.len_utf8(), SyntaxKind::Directive);
        i += c.len_utf8();
    }
}

/// Scans a text from its opening quote: `@key` references, `$(symbol)` and `[icon:name]` markup, escapes.
fn scan_string(line: &str, start: usize, spans: &mut Vec<SyntaxSpan>) -> usize {
    let len = line.len();
    let bytes = line.as_bytes();
    let is_reference = start + 1 < len && bytes[start + 1] == b'@';
    let base = if is_reference {
        SyntaxKind::Reference
    } else {
        SyntaxKind::Text
    };

    let mut i = start + 1;
    let mut run_start = start;
    while i < len {
        let c = bytes[i];
        if c == b'\\' && i + 1 < len {
            add_trimmed(spans, line, run_start, i, base);
            let escaped = char_at(line, i + 1).len_utf8();
            add_span(spans, i, i + 1 + escaped, SyntaxKind::Escape);
            i += 1 + escaped;
            run_start = i;
            continue;
        }
        if c == b'"' {
            i += 1;
            add_trimmed(spans, line, run_start, i, base);
            return i;
        }
        if !is_reference {
            let open = (c == b'$' && i + 1 < len && bytes[i + 1] == b'(').then_some((i + 2, b')'));
            let open = open.or_else(|| (c == b'[').then_some((i + 1, b']')));
            if let Some((from, close)) = open {
                let mut j = from;
                while j < len
                    && !bytes[j].is_ascii_whitespace()
                    && bytes[j] != close
                    && bytes[j] != b'"'
                {
                    j += 1;
                }
                if j > from && j < len && bytes[j] == close {
                    add_trimmed(spans, line, run_start, i, base);
                    add_span(spans, i, j + 1, SyntaxKind::Markup);
                    i = j + 1;
                    run_start = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    add_trimmed(spans, line, run_start, len, base);
    len
}

fn keyword(word: &str) -> Option<(SyntaxKind, Prev)> {
    let kind = match word {
        "let" | "var" | "const" | "func" => {
            return Some((SyntaxKind::Keyword, Prev::DeclarationKeyword));
        }
        "class" | "struct" | "component" | "behaviour" | "interface" | "enum" | "union"
        | "namespace" | "entity" | "scene" | "prefab" | "layout" | "style" | "settings"
        | "type" | "using" | "import" | "from" | "pub" | "public" | "private" | "internal"
        | "abstract" | "override" | "expects" | "event" | "extend" | "partial" | "comptime"
        | "macro" | "generator" | "generate" | "project" => SyntaxKind::Keyword,
        "if" | "else" | "for" | "par" | "in" | "while" | "loop" | "match" | "return"
        | "break" | "continue" | "await" | "within" | "try" | "on" | "when" | "spawn"
        | "remove" | "do" | "delete" | "new" | "with" | "as" | "ref" | "matches" => {
            SyntaxKind::Control
        }
        "true" | "false" | "null" => SyntaxKind::Constant,
        _ => return None,
    };
    Some((kind, Prev::None))
}

fn is_builtin_type(word: &str) -> bool {
    matches!(
        word,
        "int"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "f32"
            | "f64"
            | "float"
            | "bool"
            | "text"
            | "string"
            | "dynamic"
            | "void"
            | "vec2"
            | "vec3"
            | "vec4"
            | "ivec2"
            | "ivec3"
            | "Color"
            | "Rect"
            | "Task"
            | "Buffer"
            | "Entity"
            | "Prefab"
            | "Ref"
            | "frozen"
            | "list"
            | "map"
            | "set"
    )
}

fn contextual_word(word: &str, prev: Prev, call: bool, key: bool) -> SyntaxKind {
    if prev == Prev::DeclarationKeyword {
        SyntaxKind::Declaration
    } else if prev == Prev::CompositorDot {
        SyntaxKind::Type
    } else if key || (prev == Prev::Dot && !call) {
        SyntaxKind::Property
    } else if prev == Prev::Dot {
        SyntaxKind::Call
    } else if is_builtin_type(word) {
        SyntaxKind::Type
    } else if is_builtin(word) {
        SyntaxKind::Builtin
    } else if call {
        SyntaxKind::Call
    } else if word.starts_with(char::is_uppercase) {
        SyntaxKind::Type
    } else {
        SyntaxKind::Name
    }
}

/// Whether `once` stands in front of a function or of a condition here, where it isn't a name.
fn begins_once(following: &str) -> bool {
    let next: String = following.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    match next.as_str() {
        "" => following.starts_with(['!', '"']) || following.starts_with('(') && following.trim_end().ends_with(['{', '}']),
        next => !matches!(next, "in" | "is" | "as" | "with" | "within"),
    }
}

/// Whether `change` stands in `on change health(old)` here, which names a variable.
fn is_behind_on(before: &str, following: &str) -> bool {
    before.trim_end().strip_suffix("on").is_some_and(|start| !start.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
        && following.starts_with(|c: char| c.is_alphabetic() || c == '_')
}

/// Whether `to` stands between two values here, as in `0 to 100`, where it isn't a name.
fn is_between_values(before: &str, following: &str) -> bool {
    let before = before.trim_end();
    let word = before.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_').len();
    let has_value = before.ends_with([')', ']']) || word < before.len() && keyword(&before[word..]).is_none();
    has_value && following.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '(' | '-' | '^' | '.'))
}

/// The kind of a word that belongs to the language only in some places and is a name everywhere else, such as one of a variable.
/// `before` and `following` are the rest of its line. Behind a dot and where something is declared it is always a name.
fn word_of_language(word: &str, before: &str, following: &str) -> Option<SyntaxKind> {
    let following = following.trim_start();
    if following.starts_with(':') {
        return None;
    }
    if matches!(word, "async" | "thread") && (following.starts_with("func ") || following.starts_with('(')) {
        return Some(SyntaxKind::Keyword);
    }
    let is_control = match word {
        "once" => begins_once(following),
        "change" => is_behind_on(before, following),
        "to" => is_between_values(before, following),
        _ => false,
    };
    is_control.then_some(SyntaxKind::Control)
}

fn classify_word(word: &str, line: &str, after: usize, prev: Prev) -> (SyntaxKind, Prev) {
    let following = line[after..].trim_start();
    let key = following.starts_with(':');
    if prev == Prev::None && !key {
        if let Some(kind) = word_of_language(word, &line[..after - word.len()], following) {
            return (kind, Prev::None);
        }
        if word == "when" && following.starts_with(['=', '.', ';', ',', ')']) {
            return (SyntaxKind::Name, Prev::None);
        }
        if let Some(token) = keyword(word) {
            return token;
        }
        if following.starts_with("=>") {
            return (SyntaxKind::Declaration, Prev::None);
        }
    }
    (
        contextual_word(word, prev, following.starts_with('('), key),
        Prev::None,
    )
}

/* ------------------------------------------------------------------ the lenient lexer */

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    Let,
    Const,
    Function,
    For,
    In,
    Identifier,
    OpenParen,
    CloseParen,
    OpenCurly,
    CloseCurly,
    OpenSquare,
    CloseSquare,
    Comma,
    Colon,
    Semicolon,
    Dot,
    QuestionDot,
    Arrow,
    Comment,
    Other,
}

#[derive(Clone, Copy, Debug)]
struct Tok<'a> {
    ty: Ty,
    /// Byte offset in the text that was lexed.
    start: usize,
    len: usize,
    /// Line of the text, from 0, and byte column on it.
    line: usize,
    col: usize,
    value: &'a str,
}

/// C# `Lexer.Tokenize(code, lenient: true)`, with only the distinctions the overlay makes. A text that is never closed
/// ends with its line, a character the language has no use for is a token of its own, and a template is one token.
fn tokenize<'a>(src: &'a str) -> Vec<Tok<'a>> {
    let bytes = src.as_bytes();
    let end = bytes.len();
    let mut tokens = Vec::new();
    let mut index = 0;
    let mut line = 0;
    let mut line_start_at = 0;
    let mut at_line_start = true;

    // One character on, keeping count of lines
    macro_rules! step {
        () => {{
            let c = char_at(src, index);
            index += c.len_utf8();
            if c == '\n' {
                line += 1;
                line_start_at = index;
                at_line_start = true;
            }
        }};
    }

    while index < end {
        let current = char_at(src, index);
        if current.is_whitespace() {
            step!();
            continue;
        }

        let at = index;
        let start_line = line;
        let start_col = at - line_start_at;
        let next = if index + 1 < end {
            bytes[index + 1] as char
        } else {
            '\0'
        };
        let was_line_start = at_line_start;
        at_line_start = false;
        let push = |tokens: &mut Vec<Tok<'a>>, ty: Ty, to: usize| {
            tokens.push(Tok {
                ty,
                start: at,
                len: to - at,
                line: start_line,
                col: start_col,
                value: &src[at..to],
            });
        };

        if current == '#' && was_line_start {
            while index < end && !matches!(bytes[index], b'\n' | b'\r') {
                step!();
            }
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        if current == '/' && next == '/' {
            while index < end && !matches!(bytes[index], b'\n' | b'\r') {
                step!();
            }
            push(&mut tokens, Ty::Comment, index);
            continue;
        }
        if current == '/' && next == '*' {
            step!();
            step!();
            while index < end
                && !(bytes[index] == b'*' && index + 1 < end && bytes[index + 1] == b'/')
            {
                step!();
            }
            if index < end {
                step!();
                step!();
            }
            push(&mut tokens, Ty::Comment, index);
            continue;
        }

        if current == '"' {
            step!();
            while index < end && bytes[index] != b'"' && bytes[index] != b'\n' {
                if bytes[index] == b'\\' && index + 1 < end {
                    step!();
                }
                step!();
            }
            if index < end && bytes[index] == b'"' {
                step!();
            }
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        if let Some((delimiter, width)) = template_delimiter(src, index) {
            index += width;
            let mut templates = vec![(delimiter, 0usize)];
            while index < end && !templates.is_empty() {
                let (delimiter, depth) = *templates.last().unwrap();
                let double = delimiter == StringDelimiter::Double;
                if depth == 0 {
                    match bytes[index] {
                        b'\\' if index + 1 < end => {
                            step!();
                            step!();
                        }
                        b'{' | b'}' if double && bytes.get(index + 1) == Some(&bytes[index]) => {
                            index += 2;
                        }
                        b'{' => {
                            if let Some((_, top)) = templates.last_mut() {
                                *top = 1;
                            }
                            step!();
                        }
                        b'"' if double => {
                            templates.pop();
                            step!();
                        }
                        b'`' if !double => {
                            templates.pop();
                            step!();
                        }
                        b'\n' | b'\r' if double => {
                            templates.pop();
                        }
                        _ => step!(),
                    }
                    continue;
                }
                if let Some((delimiter, width)) = template_delimiter(src, index) {
                    templates.push((delimiter, 0));
                    index += width;
                    continue;
                }
                match bytes[index] {
                    b'"' => {
                        step!();
                        while index < end && bytes[index] != b'"' && bytes[index] != b'\n' {
                            if bytes[index] == b'\\' && index + 1 < end {
                                step!();
                            }
                            step!();
                        }
                        if index < end && bytes[index] == b'"' {
                            step!();
                        }
                    }
                    b'/' if index + 1 < end && bytes[index + 1] == b'/' => {
                        while index < end && !matches!(bytes[index], b'\n' | b'\r') {
                            step!();
                        }
                    }
                    b'/' if index + 1 < end && bytes[index + 1] == b'*' => {
                        step!();
                        step!();
                        while index < end
                            && !(bytes[index] == b'*'
                                && index + 1 < end
                                && bytes[index + 1] == b'/')
                        {
                            step!();
                        }
                        if index < end {
                            step!();
                            step!();
                        }
                    }
                    b'{' => {
                        if let Some((_, top)) = templates.last_mut() {
                            *top += 1;
                        }
                        step!();
                    }
                    b'}' => {
                        if let Some((_, top)) = templates.last_mut() {
                            *top -= 1;
                        }
                        step!();
                    }
                    _ => step!(),
                }
            }
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        if current == '@' && index + 1 < end && is_ident_start(char_at(src, index + 1)) {
            index = ident_end(src, index + 1);
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        if current == '.' && next == '.' && index + 2 < end && bytes[index + 2] == b'.' {
            index += 3;
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        let two = match (current, next) {
            ('=', '>') => Some(Ty::Arrow),
            ('?', '.') if !(index + 2 < end && bytes[index + 2].is_ascii_digit()) => {
                Some(Ty::QuestionDot)
            }
            ('=', '=')
            | ('!', '=')
            | ('>', '=')
            | ('<', '=')
            | ('&', '&')
            | ('|', '|')
            | ('?', '?')
            | ('+' | '-' | '*' | '/' | '%', '=') => Some(Ty::Other),
            _ => None,
        };
        if let Some(ty) = two {
            index += 2;
            push(&mut tokens, ty, index);
            continue;
        }

        let one = match current {
            '(' => Some(Ty::OpenParen),
            ')' => Some(Ty::CloseParen),
            ';' => Some(Ty::Semicolon),
            ':' => Some(Ty::Colon),
            ',' => Some(Ty::Comma),
            '.' if !next.is_ascii_digit() => Some(Ty::Dot),
            '{' => Some(Ty::OpenCurly),
            '}' => Some(Ty::CloseCurly),
            '[' => Some(Ty::OpenSquare),
            ']' => Some(Ty::CloseSquare),
            '!' | '?' | '=' | '/' | '+' | '-' | '*' | '%' | '<' | '>' | '|' | '&' => {
                Some(Ty::Other)
            }
            _ => None,
        };
        if let Some(ty) = one {
            index += 1;
            push(&mut tokens, ty, index);
            continue;
        }

        if current.is_ascii_digit() || (current == '.' && next.is_ascii_digit()) {
            index = scan_number(src, index);
            push(&mut tokens, Ty::Other, index);
            continue;
        }

        if is_ident_start(current) {
            index += current.len_utf8();
            while index < end {
                let part = char_at(src, index);
                if !is_ident_part(part) {
                    break;
                }
                index += part.len_utf8();
            }
            let line_end = src[index..].find('\n').map_or(end, |far| index + far);
            let is_name = |last: &Tok<'_>| matches!(last.ty, Ty::Dot | Ty::QuestionDot | Ty::Let | Ty::Const | Ty::Function);
            let is_name = tokens.last().is_some_and(is_name);
            let ty = match &src[at..index] {
                "let" | "var" => Ty::Let,
                "const" => Ty::Const,
                "func" | "thread" => Ty::Function,
                "for" => Ty::For,
                "in" => Ty::In,
                word if keyword(word).is_some() => Ty::Other,
                // The scanner has given it its kind already.
                word if !is_name && word_of_language(word, &src[line_start_at..at], &src[index..line_end]).is_some() => Ty::Other,
                _ => Ty::Identifier,
            };
            push(&mut tokens, ty, index);
            continue;
        }

        step!();
        push(&mut tokens, Ty::Other, index);
    }
    tokens
}

/* ------------------------------------------------------------------ HIDLDeclarations */

/// The first token from a place on that is not a comment.
fn skip(tokens: &[Tok<'_>], mut at: usize) -> usize {
    while at < tokens.len() && tokens[at].ty == Ty::Comment {
        at += 1;
    }
    at
}

/// The first token from a place back that is not a comment, `None` for none.
fn back(tokens: &[Tok<'_>], at: isize) -> Option<usize> {
    let mut at = at;
    while at >= 0 && tokens[at as usize].ty == Ty::Comment {
        at -= 1;
    }
    (at >= 0).then_some(at as usize)
}

/// The names a `let` or a `const` declares: the one after it, or every name of the braces or brackets after it.
fn declared(tokens: &[Tok<'_>], at: usize) -> Vec<usize> {
    let mut names = Vec::new();
    if at >= tokens.len() || !matches!(tokens[at].ty, Ty::Let | Ty::Const) {
        return names;
    }
    let next = skip(tokens, at + 1);
    if next >= tokens.len() {
        return names;
    }
    if tokens[next].ty == Ty::Identifier {
        names.push(tokens[next].start);
        return names;
    }
    let close = match tokens[next].ty {
        Ty::OpenCurly => Ty::CloseCurly,
        Ty::OpenSquare => Ty::CloseSquare,
        _ => return names,
    };
    for token in &tokens[next + 1..] {
        if token.ty == close {
            break;
        }
        match token.ty {
            Ty::Identifier => names.push(token.start),
            Ty::Comma | Ty::Comment => {}
            _ => break,
        }
    }
    names
}

/// Whether the name at a place is the one parameter of an arrow, `x => ...`.
fn is_arrow_parameter(tokens: &[Tok<'_>], at: usize) -> bool {
    at < tokens.len() && tokens[at].ty == Ty::Identifier && {
        let next = skip(tokens, at + 1);
        next < tokens.len() && tokens[next].ty == Ty::Arrow
    }
}

/// Whether the bracket at a place opens the parameters of an arrow, `(a, b) =>`.
fn opens_arrow_parameters(tokens: &[Tok<'_>], at: usize) -> bool {
    if at >= tokens.len() || tokens[at].ty != Ty::OpenParen {
        return false;
    }
    let mut depth = 0i32;
    for i in at..tokens.len() {
        match tokens[i].ty {
            Ty::OpenParen => depth += 1,
            Ty::CloseParen => {
                depth -= 1;
                if depth == 0 {
                    let next = skip(tokens, i + 1);
                    return next < tokens.len() && tokens[next].ty == Ty::Arrow;
                }
            }
            Ty::Semicolon | Ty::OpenSquare | Ty::CloseSquare => return false,
            _ => {}
        }
    }
    false
}

/// Whether the bracket at a place opens the parameters of a function, after `func`, `func name`, or before an arrow.
fn opens_parameters(tokens: &[Tok<'_>], at: usize) -> bool {
    if at >= tokens.len() || tokens[at].ty != Ty::OpenParen {
        return false;
    }
    let before = back(tokens, at as isize - 1);
    if before.is_some_and(|b| tokens[b].ty == Ty::Function) {
        return true;
    }
    if let Some(b) = before {
        if tokens[b].ty == Ty::Identifier {
            if let Some(func) = back(tokens, b as isize - 1) {
                if tokens[func].ty == Ty::Function {
                    return true;
                }
            }
        }
    }
    opens_arrow_parameters(tokens, at)
}

/// The names of the parameters from the bracket that opens them, a default after a name skipped over to the comma that
/// ends it (`(a, size = vec(1, 2), b)` is a, size and b).
fn parameters(tokens: &[Tok<'_>], open: usize) -> Vec<usize> {
    let mut names = Vec::new();
    if !opens_parameters(tokens, open) {
        return names;
    }
    let mut depth = 0i32;
    let mut expecting_name = true;
    for token in &tokens[open + 1..] {
        match token.ty {
            Ty::Comment => continue,
            Ty::CloseParen if depth == 0 => return names,
            Ty::Semicolon if depth == 0 => return names,
            Ty::OpenParen | Ty::OpenCurly | Ty::OpenSquare => depth += 1,
            Ty::CloseParen | Ty::CloseCurly | Ty::CloseSquare => depth -= 1,
            Ty::Comma if depth == 0 => {
                expecting_name = true;
                continue;
            }
            _ => {}
        }
        if expecting_name && depth == 0 {
            if token.ty == Ty::Identifier {
                names.push(token.start);
            }
            expecting_name = false;
        }
    }
    names
}

/// The names a `for` goes through with: `for (item in list)`, `for (let item in list)` or `for (key, value in object)`.
fn loop_names(tokens: &[Tok<'_>], at: usize) -> Vec<usize> {
    let mut names = Vec::new();
    if at >= tokens.len() || tokens[at].ty != Ty::For {
        return names;
    }
    let mut i = skip(tokens, at + 1);
    if i >= tokens.len() || tokens[i].ty != Ty::OpenParen {
        return names;
    }
    i = skip(tokens, i + 1);
    if i < tokens.len() && matches!(tokens[i].ty, Ty::Let | Ty::Const) {
        i = skip(tokens, i + 1);
    }
    while i < tokens.len() {
        match tokens[i].ty {
            Ty::Identifier => names.push(tokens[i].start),
            Ty::In => return names,
            Ty::Comma => {}
            _ => break,
        }
        i = skip(tokens, i + 1);
    }
    // Without its `in` it is not a loop that can be made out yet
    Vec::new()
}

/* ------------------------------------------------------------------ the overlay */

/// Says what a name is to the colours, which depends on what is next to it.
fn kind_of(tokens: &[Tok<'_>], i: usize, parameter: bool) -> SyntaxKind {
    let token = tokens[i];
    let next_idx = skip(tokens, i + 1);
    let next = tokens.get(next_idx).map(|t| t.ty);
    let before_idx = back(tokens, i as isize - 1);
    let before = before_idx.map(|b| tokens[b].ty);

    if matches!(before, Some(Ty::Let | Ty::Const | Ty::Function)) || parameter {
        return SyntaxKind::Declaration;
    }
    let prev = if matches!(before, Some(Ty::Dot | Ty::QuestionDot)) {
        if before == Some(Ty::Dot)
            && let Some(owner) = before_idx.and_then(|b| back(tokens, b as isize - 1))
            && tokens[owner].value == "compositor"
        {
            Prev::CompositorDot
        } else {
            Prev::Dot
        }
    } else {
        Prev::None
    };
    contextual_word(
        token.value,
        prev,
        next == Some(Ty::OpenParen),
        next == Some(Ty::Colon),
    )
}

/// A list of lines of spans an overlay writes into: owned rows, or rows shared with an earlier read.
pub(crate) trait SpanRows {
    fn row(&self, line: usize) -> &[SyntaxSpan];
    fn set_row(&mut self, line: usize, row: Vec<SyntaxSpan>);
    fn rows(&self) -> usize;
}

impl SpanRows for Vec<Vec<SyntaxSpan>> {
    fn row(&self, line: usize) -> &[SyntaxSpan] {
        &self[line]
    }
    fn set_row(&mut self, line: usize, row: Vec<SyntaxSpan>) {
        self[line] = row;
    }
    fn rows(&self) -> usize {
        self.len()
    }
}

impl SpanRows for Vec<Arc<[SyntaxSpan]>> {
    fn row(&self, line: usize) -> &[SyntaxSpan] {
        &self[line]
    }
    fn set_row(&mut self, line: usize, row: Vec<SyntaxSpan>) {
        self[line] = Arc::from(row);
    }
    fn rows(&self) -> usize {
        self.len()
    }
}

/// Writes a name's kind over the span the scanner gave it, when that is a name of some sort (a name inside a text or a
/// comment is left alone). The span is cut round the name where it is wider. A row that needs no change is not touched,
/// which keeps a row shared with an earlier read shared.
fn place(rows: &mut impl SpanRows, line: usize, column: usize, length: usize, kind: SyntaxKind) {
    if line >= rows.rows() {
        return;
    }
    let end = column + length;
    let row = rows.row(line);
    for (i, span) in row.iter().enumerate() {
        let span_end = span.start + span.length;
        if span_end <= column {
            continue;
        }
        if span.start >= end {
            return;
        }
        if !SyntaxScopes::is_name(span.kind) {
            return;
        }
        if span.kind == kind && span.start <= column && span_end >= end {
            return;
        }

        let mut patched = Vec::with_capacity(row.len() + 2);
        patched.extend_from_slice(&row[..i]);
        if span.start < column {
            patched.push(SyntaxSpan::new(span.start, column - span.start, span.kind));
        }
        patched.push(SyntaxSpan::new(column, end.min(span_end) - column, kind));
        if span_end > end {
            patched.push(SyntaxSpan::new(end, span_end - end, span.kind));
        }
        patched.extend_from_slice(&row[i + 1..]);
        rows.set_row(line, patched);
        return;
    }
}

/// Lays what the lexer knows over what the scanner said, for the lines `from..to` of `lines` (rows `from..to` of
/// `rows`): the names being made, the parameters of functions and arrows, and the kinds the neighbours of a name give it.
pub(crate) fn overlay<S: AsRef<str>>(
    lines: &[S],
    from: usize,
    to: usize,
    rows: &mut impl SpanRows,
) {
    let to = to.min(lines.len()).min(rows.rows());
    if from >= to {
        return;
    }
    let mut text = String::new();
    for (n, line) in lines[from..to].iter().enumerate() {
        if n > 0 {
            text.push('\n');
        }
        text.push_str(line.as_ref().strip_suffix('\r').unwrap_or(line.as_ref()));
    }

    let tokens = tokenize(&text);
    let mut made: HashSet<usize> = HashSet::new();
    for i in 0..tokens.len() {
        match tokens[i].ty {
            Ty::OpenParen if opens_parameters(&tokens, i) => made.extend(parameters(&tokens, i)),
            Ty::Let | Ty::Const
                if tokens
                    .get(i + 1)
                    .is_some_and(|t| matches!(t.ty, Ty::OpenCurly | Ty::OpenSquare)) =>
            {
                made.extend(declared(&tokens, i));
            }
            Ty::For => made.extend(loop_names(&tokens, i)),
            Ty::Identifier => {
                let parameter = is_arrow_parameter(&tokens, i) || made.contains(&tokens[i].start);
                let kind = kind_of(&tokens, i, parameter);
                place(
                    rows,
                    from + tokens[i].line,
                    tokens[i].col,
                    tokens[i].len,
                    kind,
                );
            }
            _ => {}
        }
    }
}

/// The same for HIDL inside of another text, such as the code blocks of Markdown, over the blocks that have a line in `from..to`.
/// `code` gives the state before a line that is one of HIDL. What stands in one block says nothing about the names in another.
pub(crate) fn overlay_blocks<'a, S: AsRef<str>>(
    lines: &[S],
    code: impl Fn(usize) -> Option<&'a LineState>,
    from: usize,
    to: usize,
    rows: &mut impl SpanRows,
) {
    let count = lines.len().min(rows.rows());
    let mut line = from;
    while line < to.min(count) {
        if code(line).is_none() {
            line += 1;
            continue;
        }
        let start = (0..line).rev().take_while(|&above| code(above).is_some()).last().unwrap_or(line);
        let end = (line..count).find(|&below| code(below).is_none()).unwrap_or(count);
        let (first, last) = window(&lines[start..end], |at| code(start + at), line - start, to.min(end) - start);
        overlay(&lines[..end], start + first, start + last, rows);
        line = end + 1;
    }
}

fn ends_statement(line: &str) -> bool {
    let trimmed = line.trim();
    match (trimmed.chars().next(), trimmed.chars().next_back()) {
        (Some(first), Some(last)) => matches!(last, ';' | '}') || first == '#',
        _ => false,
    }
}

/// Whether a read may begin or end at a line: nothing is open there and the line before finished a statement.
fn is_safe_boundary<'a, S: AsRef<str>>(
    lines: &[S],
    state: &impl Fn(usize) -> Option<&'a LineState>,
    line: usize,
) -> bool {
    line == 0
        || (line - 1 < lines.len()
            && state(line).is_some_and(|state| state.bracket_depth == 0 && state.is_plain())
            && ends_statement(lines[line - 1].as_ref()))
}

/// The window of lines round a changed range that the overlay is run over: out to the nearest safe boundary on both sides.
pub(crate) fn window<'a, S: AsRef<str>>(
    lines: &[S],
    state: impl Fn(usize) -> Option<&'a LineState>,
    from: usize,
    dirty_end: usize,
) -> (usize, usize) {
    let count = lines.len();
    let mut start = from.min(count);
    while start > 0 && !is_safe_boundary(lines, &state, start) {
        start -= 1;
    }
    let mut end = dirty_end.min(count);
    while end < count && !is_safe_boundary(lines, &state, end) {
        end += 1;
    }
    (start, end)
}
