use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Index {
    pub headings: Vec<(String, usize)>,
    pub fences: usize,
}
pub(super) type References = HashMap<String, String>;

pub(super) fn without_header(source: &str) -> &str {
    let mut lines = source.split_inclusive('\n');
    if lines.next().is_none_or(|s| s.trim_end() != "---") {
        return source;
    }
    let mut consumed = source.find('\n').map_or(source.len(), |n| n + 1);
    for line in lines {
        consumed += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return &source[consumed..];
        }
    }
    source
}
pub(super) fn slug(title: &str) -> String {
    title
        .split(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}
pub(super) fn fence(s: &str) -> Option<(&str, &str)> {
    let first = s.chars().next()?;
    if !matches!(first, '~' | '\x60') {
        return None;
    }
    let n = s.chars().take_while(|c| *c == first).count();
    (n >= 3).then(|| (&s[..n], s[n..].trim()))
}
pub(super) fn ends(s: &str, token: &str) -> bool {
    s.starts_with(token)
        && s.trim_start_matches(token.as_bytes()[0] as char)
            .trim()
            .is_empty()
}
pub(super) fn destination(value: &str) -> &str {
    let value = value.trim();
    if let Some((inside, _)) = value.strip_prefix('<').and_then(|s| s.split_once('>')) {
        inside
    } else {
        value.split_whitespace().next().unwrap_or("")
    }
}
pub(super) fn definition(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.strip_prefix('[')?.split_once("]:")?;
    if key.starts_with('^') || key.is_empty() || key.contains(']') {
        return None;
    }
    Some((key, destination(value)))
}
pub(super) fn references(lines: &[&str]) -> References {
    let mut refs = References::new();
    let mut open = None;
    for line in lines {
        let trimmed = line.trim_start();
        if let Some(token) = open {
            if ends(trimmed, token) {
                open = None;
            }
        } else if let Some((token, _)) = fence(trimmed) {
            open = Some(token);
        } else if let Some((key, value)) = definition(line) {
            refs.entry(key.to_lowercase())
                .or_insert_with(|| value.to_owned());
        }
    }
    refs
}
pub(super) fn entity(s: &str) -> Option<(char, usize)> {
    let end = s.bytes().take(16).position(|c| c == b';')?;
    let body = &s[1..end];
    let ch = match body {
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "amp" => '&',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        _ if body.starts_with("#x") || body.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&body[2..], 16).ok()?)?
        }
        _ => char::from_u32(body.strip_prefix('#')?.parse().ok()?)?,
    };
    Some((ch, end + 1))
}
pub(super) fn auto_link(s: &str) -> Option<(&str, usize)> {
    let inner = s.strip_prefix('<').unwrap_or(s);
    if !inner.starts_with("https://") && !inner.starts_with("http://") {
        return None;
    }
    if inner.len() != s.len() {
        let (url, _) = inner.split_once('>')?;
        return Some((url, url.len() + 2));
    }
    let url = inner
        .split(|c: char| c.is_whitespace() || matches!(c, '<' | '>'))
        .next()?
        .trim_end_matches(['.', ',', ';', ':', '!', ')']);
    Some((url, url.len()))
}
pub(super) fn code(s: &str) -> Option<(&str, usize)> {
    let n = s.bytes().take_while(|b| *b == 96).count();
    let mut tail = &s[n..];
    while let Some(i) = tail.find('\x60') {
        tail = &tail[i..];
        let count = tail.bytes().take_while(|b| *b == 96).count();
        if count == n {
            let end = s.len() - tail.len();
            return Some((&s[n..end], end + n));
        }
        tail = &tail[count..];
    }
    None
}
