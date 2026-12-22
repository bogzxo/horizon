use super::*;
use std::borrow::Cow;

/// Single-line truncation in logical pixels. A fitting input is borrowed.
pub struct UITextTrim;

impl UITextTrim {
    pub fn fit<'a>(
        font: &Font,
        text: &'a str,
        px: f32,
        width: f32,
        mode: TextTrimming,
        bold: bool,
        markup: bool,
    ) -> Cow<'a, str> {
        let measure = |s: &str| {
            if markup && (has_tags(s) || s.contains("$(")) {
                let mut rich = RichText::from_markup(s);
                rich.wrap = false;
                rich.font_size = px;
                if bold {
                    for run in &mut rich.runs {
                        run.bold = true;
                    }
                }
                rich.measure(font, Vec2::splat(f32::INFINITY)).x
            } else {
                font.measure(s, px).x + if bold { BOLD_OVERHANG_PX } else { 0. }
            }
        };
        if mode == TextTrimming::None
            || width <= 0.
            || text.is_empty()
            || measure(text) <= width + 0.5
        {
            return Cow::Borrowed(text);
        }
        const DOTS: &str = "\u{2026}";
        if measure(DOTS) >= width {
            return Cow::Borrowed(DOTS);
        }
        // Keep markup delimiters in source order, cutting only visible units.
        // Unselected text inside a link can disappear without leaving a dangling tag.
        let mut visible = Vec::new();
        let mut tags = Vec::new();
        let mut offset = 0;
        while offset < text.len() {
            let tail = &text[offset..];
            if markup {
                if let Some(rest) = tail.strip_prefix('[')
                    && let Some((tag, _)) = rest.split_once(']')
                    && is_style_tag(tag)
                {
                    let end = offset + tag.len() + 2;
                    if tag.starts_with("icon:") || tag.starts_with("icon=") {
                        visible.push(offset..end);
                    } else {
                        tags.push(offset..end);
                    }
                    offset = end;
                    continue;
                }
                if let Some(rest) = tail.strip_prefix("$(")
                    && let Some((icon, _)) = rest.split_once(')')
                {
                    let end = offset + icon.len() + 3;
                    visible.push(offset..end);
                    offset = end;
                    continue;
                }
            }
            let escaped = usize::from(
                markup && tail.starts_with('\\') && tail[1..].starts_with(['[', ']', '$', '\\']),
            );
            let end = offset + escaped + tail[escaped..].graphemes(true).next().unwrap().len();
            visible.push(offset..end);
            offset = end;
        }
        let mut low = 0;
        let mut high = visible.len().saturating_sub(1);
        let mut best = Cow::Borrowed(DOTS);
        let mut candidate = String::with_capacity(text.len() + DOTS.len());
        while low < high {
            let n = (low + high).div_ceil(2);
            let left = if mode == TextTrimming::Middle {
                n.div_ceil(2)
            } else {
                n
            };
            let start = visible[left - 1].end;
            let end = visible
                .get(visible.len() - (n - left))
                .map_or(text.len(), |r| r.start);
            candidate.clear();
            let prefix = &text[..start];
            candidate.push_str(if mode == TextTrimming::End {
                prefix.trim_end()
            } else {
                prefix
            });
            candidate.push_str(DOTS);
            for tag in &tags {
                if tag.start >= start && tag.end <= end {
                    candidate.push_str(&text[tag.clone()]);
                }
            }
            candidate.push_str(&text[end..]);
            if measure(&candidate) <= width {
                low = n;
                best = Cow::Owned(candidate.clone());
            } else {
                high = n - 1;
            }
        }
        best
    }
}

/// Fit literal text for controls that paint with Canvas::text.
pub fn trim_text(font: &Font, text: &str, px: f32, width: f32, mode: TextTrimming) -> String {
    UITextTrim::fit(font, text, px, width, mode, false, false).into_owned()
}
