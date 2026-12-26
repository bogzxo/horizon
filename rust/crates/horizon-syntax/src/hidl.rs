use crate::{Language, SyntaxKind, SyntaxSpan, push_span, split_lines};

/// A color literal written into HIDL, shader code or a style sheet (`vec(r, g, b, a)`, `float4(...)`, `#rrggbb`),
/// used by the editor to render an inline color swatch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HidlSwatch {
    pub line: usize,
    /// Byte offset from the start of `line`.
    pub column: usize,
    /// Byte length on `line` (or token length if multiline).
    pub length: usize,
    /// RGBA channels (`[r, g, b, a]`, HDR RGB allowed in 4-channel vectors).
    pub color: [f32; 4],
}

/// What kind of art an inline reference in HIDL names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HidlArtKind {
    /// Codicon symbol: `$(name)` or `icon: "name"` / `symbol: "name"`.
    Symbol,
    /// Skin icon: `[icon:name]`, optionally scoped by `[icons:set]`.
    Icon,
    /// Skin sprite/region: `sprite: "name"` or `region: "name"`.
    Sprite,
    /// Picture path ending in `.png`, `.aseprite`, or `.ase`.
    Picture,
}

/// Art reference extracted from HIDL source (`"$(play)"`, `"[icon:pad_a]"`, `sprite: "button"`, etc.).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidlArt {
    pub line: usize,
    pub column: usize,
    pub length: usize,
    pub kind: HidlArtKind,
    pub name: String,
    pub set: Option<String>,
}

/// Recognized comment annotation tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TodoTag {
    Todo,
    Fixme,
    Hack,
    Note,
    Bug,
    Xxx,
}

impl TodoTag {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "TODO",
            Self::Fixme => "FIXME",
            Self::Hack => "HACK",
            Self::Note => "NOTE",
            Self::Bug => "BUG",
            Self::Xxx => "XXX",
        }
    }
}

/// A comment annotation extracted from highlighted comment spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoItem {
    pub line: usize,
    pub column: usize,
    pub length: usize,
    pub tag: TodoTag,
    pub text: String,
}

/// Scans a HIDL double-quoted string starting at `start` (pointing at `"`), emitting
/// `SyntaxKind::Reference` for `"@..."`, `SyntaxKind::Escape`, and `SyntaxKind::Markup`
/// for `$(symbol)` and `[icon:...]` / `[icons:...]` inline art markup.
pub(crate) fn scan_hidl_string_with_markup(
    line: &str,
    start: usize,
    spans: &mut Vec<SyntaxSpan>,
) -> usize {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let is_ref = bytes.get(start + 1) == Some(&b'@');
    let base_kind = if is_ref {
        SyntaxKind::Reference
    } else {
        SyntaxKind::Text
    };

    let mut i = start + 1;
    let mut run_start = start;

    while i < len {
        let b = bytes[i];
        if b == b'\\' && i + 1 < len {
            push_span(spans, run_start, i - run_start, base_kind);
            let mut esc_end = i + 1;
            let next = line[esc_end..].chars().next().unwrap();
            esc_end += next.len_utf8();
            push_span(spans, i, esc_end - i, SyntaxKind::Escape);
            i = esc_end;
            run_start = i;
            continue;
        }
        if b == b'"' {
            i += 1;
            push_span(spans, run_start, i - run_start, base_kind);
            return i;
        }
        if !is_ref {
            if b == b'$' && bytes.get(i + 1) == Some(&b'(') {
                let mut j = i + 2;
                while j < len {
                    let ch = line[j..].chars().next().unwrap();
                    if ch.is_whitespace() || ch == ')' || ch == '"' {
                        break;
                    }
                    j += ch.len_utf8();
                }
                if j > i + 2 && bytes.get(j) == Some(&b')') {
                    push_span(spans, run_start, i - run_start, base_kind);
                    push_span(spans, i, j + 1 - i, SyntaxKind::Markup);
                    i = j + 1;
                    run_start = i;
                    continue;
                }
            } else if b == b'[' {
                let mut j = i + 1;
                while j < len {
                    let ch = line[j..].chars().next().unwrap();
                    if ch.is_whitespace() || ch == ']' || ch == '"' {
                        break;
                    }
                    j += ch.len_utf8();
                }
                if j > i + 1 && bytes.get(j) == Some(&b']') {
                    push_span(spans, run_start, i - run_start, base_kind);
                    push_span(spans, i, j + 1 - i, SyntaxKind::Markup);
                    i = j + 1;
                    run_start = i;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    push_span(spans, run_start, len - run_start, base_kind);
    len
}

/// Extracts `vec(r, g, b)` and `vec(r, g, b, a)` swatches from HIDL source lines,
/// ignoring strings and comments. Mirrors `HidlHighlighter.ReadSwatch`.
#[must_use]
pub fn extract_hidl_swatches(source: &str) -> Vec<HidlSwatch> {
    let lines = split_lines(source);
    extract_hidl_swatches_lines(&lines)
}

/// Line-slice variant of [`extract_hidl_swatches`] avoiding whole-document joins.
#[must_use]
pub fn extract_hidl_swatches_lines(lines: &[&str]) -> Vec<HidlSwatch> {
    let mut swatches = Vec::new();
    let mut comment_depth = 0u16;

    for (line_idx, &line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut prev_ident: Option<&str> = None;
        let mut prev_sep = false;

        while i < bytes.len() {
            if comment_depth > 0 {
                if line[i..].starts_with("*/") {
                    comment_depth -= 1;
                    i += 2;
                } else if line[i..].starts_with("/*") {
                    comment_depth = comment_depth.saturating_add(1);
                    i += 2;
                } else {
                    i += line[i..].chars().next().unwrap().len_utf8();
                }
                continue;
            }
            if line[i..].starts_with("//") {
                break;
            }
            if line[i..].starts_with("/*") {
                comment_depth = comment_depth.saturating_add(1);
                i += 2;
                continue;
            }
            let b = bytes[i];
            if b == b'"' || b == b'\'' || b == b'`' {
                i = skip_quoted(line, i, b);
                prev_ident = None;
                prev_sep = false;
                continue;
            }
            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b':' || b == b'=' {
                prev_sep = prev_ident.is_some();
                i += 1;
                continue;
            }

            let ch = line[i..].chars().next().unwrap();
            if ch.is_alphabetic() || b == b'_' {
                let start = i;
                i += ch.len_utf8();
                while i < bytes.len() {
                    let c = line[i..].chars().next().unwrap();
                    if c.is_alphanumeric() || c == '_' {
                        i += c.len_utf8();
                    } else {
                        break;
                    }
                }
                let word = &line[start..i];
                if word == "vec" {
                    let mut k = i;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if bytes.get(k) == Some(&b'(') {
                        let named = prev_sep && prev_ident.is_some_and(is_color_name);
                        if let Some((end, color)) = parse_vec_color(line, k, named) {
                            swatches.push(HidlSwatch {
                                line: line_idx,
                                column: start,
                                length: end - start,
                                color,
                            });
                            i = end;
                            prev_ident = None;
                            prev_sep = false;
                            continue;
                        }
                    }
                }
                prev_ident = Some(word);
                prev_sep = false;
                continue;
            }

            prev_ident = None;
            prev_sep = false;
            i += ch.len_utf8();
        }
    }

    swatches
}

/// Extracts `float3(...)`, `float4(...)`, `vec3(...)`, and `vec4(...)` SDR/HDR color
/// swatches from Slang/HLSL/WGSL shader code, skipping comments and strings.
#[must_use]
pub fn extract_shader_swatches(source: &str) -> Vec<HidlSwatch> {
    let lines = split_lines(source);
    extract_shader_swatches_lines(&lines)
}

#[must_use]
pub fn extract_shader_swatches_lines(lines: &[&str]) -> Vec<HidlSwatch> {
    let mut swatches = Vec::new();
    let mut comment_depth = 0u16;

    for (line_idx, &line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if comment_depth > 0 {
                if line[i..].starts_with("*/") {
                    comment_depth -= 1;
                    i += 2;
                } else if line[i..].starts_with("/*") {
                    comment_depth = comment_depth.saturating_add(1);
                    i += 2;
                } else {
                    i += line[i..].chars().next().unwrap().len_utf8();
                }
                continue;
            }
            if line[i..].starts_with("//") {
                break;
            }
            if line[i..].starts_with("/*") {
                comment_depth = comment_depth.saturating_add(1);
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                i = skip_quoted(line, i, b'"');
                continue;
            }

            let prev_ident = i > 0 && {
                let mut prev = i - 1;
                while prev > 0 && !line.is_char_boundary(prev) {
                    prev -= 1;
                }
                let c = line[prev..].chars().next().unwrap();
                c.is_alphanumeric() || c == '_'
            };
            if !prev_ident {
                let expected = if line[i..].starts_with("float3") {
                    Some((6usize, 3usize))
                } else if line[i..].starts_with("float4") {
                    Some((6usize, 4usize))
                } else if line[i..].starts_with("vec3") {
                    Some((4usize, 3usize))
                } else if line[i..].starts_with("vec4") {
                    Some((4usize, 4usize))
                } else {
                    None
                };

                if let Some((kw_len, count)) = expected {
                    let mut k = i + kw_len;
                    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                        k += 1;
                    }
                    if bytes.get(k) == Some(&b'(') {
                        if let Some((end, color)) = parse_shader_vec_color(line, k, count) {
                            swatches.push(HidlSwatch {
                                line: line_idx,
                                column: i,
                                length: end - i,
                                color,
                            });
                            i = end;
                            continue;
                        }
                    }
                }
            }

            i += line[i..].chars().next().unwrap().len_utf8();
        }
    }

    swatches
}

/// Extracts art references (`$(symbol)`, `[icon:name]`, `[icons:set]`, `icon:`/`sprite:`
/// string properties, and `.png`/`.aseprite`/`.ase` picture paths) from HIDL source.
#[must_use]
pub fn extract_hidl_art(source: &str) -> Vec<HidlArt> {
    let lines = split_lines(source);
    extract_hidl_art_lines(&lines)
}

#[must_use]
pub fn extract_hidl_art_lines(lines: &[&str]) -> Vec<HidlArt> {
    let mut art = Vec::new();
    let mut comment_depth = 0u16;

    for (line_idx, &line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut prev_ident: Option<&str> = None;
        let mut prev_sep = false;

        while i < bytes.len() {
            if comment_depth > 0 {
                if line[i..].starts_with("*/") {
                    comment_depth -= 1;
                    i += 2;
                } else if line[i..].starts_with("/*") {
                    comment_depth = comment_depth.saturating_add(1);
                    i += 2;
                } else {
                    i += line[i..].chars().next().unwrap().len_utf8();
                }
                continue;
            }
            if line[i..].starts_with("//") {
                break;
            }
            if line[i..].starts_with("/*") {
                comment_depth = comment_depth.saturating_add(1);
                i += 2;
                continue;
            }

            let b = bytes[i];
            if b == b'"' || b == b'\'' {
                let end = skip_quoted(line, i, b);
                if end >= i + 2 && bytes[end - 1] == b {
                    let inner_start = i + 1;
                    let inner = &line[inner_start..end - 1];
                    extract_art_in_string(
                        line_idx,
                        inner_start,
                        inner,
                        prev_sep.then_some(prev_ident).flatten(),
                        &mut art,
                    );
                }
                i = end;
                prev_ident = None;
                prev_sep = false;
                continue;
            }

            if b.is_ascii_whitespace() {
                i += 1;
                continue;
            }
            if b == b':' || b == b'=' {
                prev_sep = prev_ident.is_some();
                i += 1;
                continue;
            }
            let ch = line[i..].chars().next().unwrap();
            if ch.is_alphabetic() || b == b'_' {
                let start = i;
                i += ch.len_utf8();
                while i < bytes.len() {
                    let c = line[i..].chars().next().unwrap();
                    if c.is_alphanumeric() || c == '_' {
                        i += c.len_utf8();
                    } else {
                        break;
                    }
                }
                prev_ident = Some(&line[start..i]);
                prev_sep = false;
                continue;
            }
            prev_ident = None;
            prev_sep = false;
            i += ch.len_utf8();
        }
    }

    art
}

/// Extracts `TODO`, `FIXME`, `HACK`, `NOTE`, `BUG`, and `XXX` annotations from comment spans.
#[must_use]
pub fn extract_todos(source: &str, language: Language) -> Vec<TodoItem> {
    let hl = crate::Highlighter::new(language).highlight(source);
    let lines = split_lines(source);
    extract_todos_lines(&lines, &hl.lines)
}

/// Line-slice variant extracting comment TODOs using precomputed highlight spans.
#[must_use]
pub fn extract_todos_lines(lines: &[&str], spans_per_line: &[Vec<SyntaxSpan>]) -> Vec<TodoItem> {
    let mut items = Vec::new();
    for (line_idx, (line, spans)) in lines.iter().zip(spans_per_line.iter()).enumerate() {
        extract_todos_in_line(line_idx, line, spans, &mut items);
    }
    items
}

pub fn extract_todos_in_line(
    line_idx: usize,
    line: &str,
    spans: &[SyntaxSpan],
    out: &mut Vec<TodoItem>,
) {
    for span in spans {
        if span.kind != SyntaxKind::Comment || span.end() > line.len() {
            continue;
        }
        let comment = &line[span.start..span.end()];
        let bytes = comment.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            let prev_word = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_word && b.is_ascii_uppercase() {
                let mut end = i;
                while end < bytes.len() && bytes[end].is_ascii_uppercase() {
                    end += 1;
                }
                let next_word =
                    end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                if !next_word {
                    let tag = match &comment[i..end] {
                        "TODO" => Some(TodoTag::Todo),
                        "FIXME" => Some(TodoTag::Fixme),
                        "HACK" => Some(TodoTag::Hack),
                        "NOTE" => Some(TodoTag::Note),
                        "BUG" => Some(TodoTag::Bug),
                        "XXX" => Some(TodoTag::Xxx),
                        _ => None,
                    };
                    if let Some(tag) = tag {
                        let rest = comment[end..]
                            .trim_start_matches([':', '-', ' '])
                            .trim_end();
                        out.push(TodoItem {
                            line: line_idx,
                            column: span.start + i,
                            length: end - i,
                            tag,
                            text: rest.to_owned(),
                        });
                        i = end;
                        continue;
                    }
                }
            }
            let ch = comment[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }
}

fn extract_art_in_string(
    line_idx: usize,
    inner_start: usize,
    inner: &str,
    key: Option<&str>,
    out: &mut Vec<HidlArt>,
) {
    if inner.is_empty() || inner.contains('{') {
        return;
    }
    let lower = inner.to_ascii_lowercase();
    if lower.ends_with(".png") || lower.ends_with(".aseprite") || lower.ends_with(".ase") {
        out.push(HidlArt {
            line: line_idx,
            column: inner_start,
            length: inner.len(),
            kind: HidlArtKind::Picture,
            name: inner.to_owned(),
            set: None,
        });
        return;
    }

    if let Some(k) = key {
        if !inner.contains([' ', '[', '$']) {
            if k == "icon" || k == "symbol" {
                out.push(HidlArt {
                    line: line_idx,
                    column: inner_start,
                    length: inner.len(),
                    kind: HidlArtKind::Symbol,
                    name: inner.to_owned(),
                    set: None,
                });
                return;
            }
            if k == "sprite" || k == "region" {
                out.push(HidlArt {
                    line: line_idx,
                    column: inner_start,
                    length: inner.len(),
                    kind: HidlArtKind::Sprite,
                    name: inner.to_owned(),
                    set: None,
                });
                return;
            }
        }
    }

    let bytes = inner.as_bytes();
    let mut set: Option<String> = None;
    let mut at = 0usize;
    while at + 2 < bytes.len() {
        if bytes[at] == b'$' && bytes[at + 1] == b'(' {
            if let Some(close) = inner[at..].find(')') {
                if close > 2 && !inner[at..at + close].contains(' ') {
                    out.push(HidlArt {
                        line: line_idx,
                        column: inner_start + at,
                        length: close + 1,
                        kind: HidlArtKind::Symbol,
                        name: inner[at + 2..at + close].to_owned(),
                        set: None,
                    });
                    at += close + 1;
                    continue;
                }
            }
        } else if inner[at..].starts_with("[icon:") {
            if let Some(close) = inner[at..].find(']') {
                if close > 6 && !inner[at..at + close].contains(' ') {
                    out.push(HidlArt {
                        line: line_idx,
                        column: inner_start + at,
                        length: close + 1,
                        kind: HidlArtKind::Icon,
                        name: inner[at + 6..at + close].to_owned(),
                        set: set.clone(),
                    });
                    at += close + 1;
                    continue;
                }
            }
        } else if inner[at..].starts_with("[icons:") {
            if let Some(close) = inner[at..].find(']') {
                if close > 7 {
                    set = Some(inner[at + 7..at + close].to_owned());
                    at += close + 1;
                    continue;
                }
            }
        }
        at += inner[at..].chars().next().unwrap().len_utf8();
    }
}

fn is_color_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("color")
        || lower.contains("colour")
        || lower.contains("tint")
        || lower.contains("emissive")
        || lower.contains("glow")
        || lower.contains("bloom")
}

fn parse_vec_color(line: &str, open_paren: usize, named: bool) -> Option<(usize, [f32; 4])> {
    let (close_paren, nums, count) = parse_float_args(line, open_paren, 4)?;
    if count < 3 {
        return None;
    }
    if !named {
        if nums[0] < 0.0 || nums[1] < 0.0 || nums[2] < 0.0 {
            return None;
        }
        if count == 3 {
            if nums[0] > 1.0 || nums[1] > 1.0 || nums[2] > 1.0 {
                return None;
            }
        } else if nums[3] < 0.0
            || nums[3] > 1.0
            || nums[0] > 16.0
            || nums[1] > 16.0
            || nums[2] > 16.0
        {
            return None;
        }
    }
    let alpha = if count == 4 {
        nums[3].clamp(0.0, 1.0)
    } else {
        1.0
    };
    Some((
        close_paren + 1,
        [nums[0].max(0.0), nums[1].max(0.0), nums[2].max(0.0), alpha],
    ))
}

fn parse_shader_vec_color(
    line: &str,
    open_paren: usize,
    expected_count: usize,
) -> Option<(usize, [f32; 4])> {
    let (close_paren, nums, count) = parse_float_args(line, open_paren, expected_count)?;
    if count != expected_count {
        return None;
    }
    if nums[0] < 0.0
        || nums[1] < 0.0
        || nums[2] < 0.0
        || nums[0] > 16.0
        || nums[1] > 16.0
        || nums[2] > 16.0
    {
        return None;
    }
    let alpha = if count == 4 {
        if !(0.0..=1.0).contains(&nums[3]) {
            return None;
        }
        nums[3]
    } else {
        1.0
    };
    Some((close_paren + 1, [nums[0], nums[1], nums[2], alpha]))
}

fn parse_float_args(
    line: &str,
    open_paren: usize,
    max_args: usize,
) -> Option<(usize, [f32; 4], usize)> {
    let bytes = line.as_bytes();
    let mut i = open_paren + 1;
    let mut nums = [0.0f32; 4];
    let mut count = 0usize;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) == Some(&b')') {
            return Some((i, nums, count));
        }
        if count >= max_args {
            return None;
        }
        let num_start = i;
        if bytes.get(i) == Some(&b'-') || bytes.get(i) == Some(&b'+') {
            i += 1;
        }
        let mut saw_digit = false;
        while i < bytes.len()
            && (bytes[i].is_ascii_digit()
                || bytes[i] == b'.'
                || bytes[i] == b'e'
                || bytes[i] == b'E')
        {
            if bytes[i].is_ascii_digit() {
                saw_digit = true;
            }
            if (bytes[i] == b'e' || bytes[i] == b'E')
                && (bytes.get(i + 1) == Some(&b'-') || bytes.get(i + 1) == Some(&b'+'))
            {
                i += 1;
            }
            i += 1;
        }
        if !saw_digit {
            return None;
        }
        let val: f32 = line[num_start..i].parse().ok()?;
        // Skip optional float suffix `f` / `h`
        if bytes.get(i).is_some_and(|b| *b == b'f' || *b == b'h') {
            i += 1;
        }
        nums[count] = val;
        count += 1;

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        match bytes.get(i) {
            Some(b',') => i += 1,
            Some(b')') => return Some((i, nums, count)),
            _ => return None,
        }
    }
    None
}

fn skip_quoted(line: &str, start: usize, quote: u8) -> usize {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let mut next = i + 1;
            next += line[next..].chars().next().unwrap().len_utf8();
            i = next;
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += line[i..].chars().next().unwrap().len_utf8();
    }
    bytes.len()
}
