use horizon_graphics::Font;
use horizon_ui::rich_text::{RichText, markdown_literal, rich_literal};

fn font() -> Font {
    Font::default()
}

#[test]
fn markdown_literal_escapes_and_plain_passthrough() {
    assert_eq!(
        markdown_literal(r"C:\Users\bogz\my_tools\serve-d.exe"),
        r"C:\\Users\\bogz\\my\_tools\\serve-d.exe"
    );
    assert_eq!(markdown_literal("npm i **"), r"npm i \*\*");
    let plain = "serve-d 0.8.0 on the PATH";
    assert_eq!(markdown_literal(plain), plain);
}

#[test]
fn rich_literal_escapes_markup_tags() {
    // Mirrors C# UIRichText.Literal/MarkdownLiteral intent for tag-heavy text.
    let s = "value [b]not bold[/b]";
    let lit = rich_literal(s);
    assert!(!lit.contains("[b]"));
}

#[test]
fn multi_backtick_inline_code_and_html_entities_decode_cleanly() {
    let rt = RichText::from_markdown("Use ``a ` b`` &mdash; 1 &lt; 2 &amp; &#x2713;");
    let plain = rt.plain_text();
    assert!(plain.contains("a ` b"), "{plain}");
    assert!(plain.contains('\u{2014}'), "{plain}");
    assert!(plain.contains("1 < 2 & \u{2713}"), "{plain}");
}

#[test]
fn unmatched_emphasis_and_array_index_stay_literal() {
    let rt = RichText::from_markdown("Compute 2 * 3 and arr[i] with **bold** and ~~gone~~.");
    let plain = rt.plain_text();
    assert_eq!(plain, "Compute 2 * 3 and arr[i] with bold and gone.");
}

#[test]
fn reference_links_autolinks_and_angle_bracket_destinations_resolve() {
    let md = "See [Hex][home], [Titled](https://example.com/a \"Example Title\"), <https://auto.test> and https://bare.test.\n\n[home]: https://hex.dev \"Hex Home\"";
    let rt = RichText::from_markdown(md);
    let plain = rt.plain_text();
    assert!(
        plain.contains("See Hex, Titled, https://auto.test and https://bare.test."),
        "{plain}"
    );
    assert!(!plain.contains("[home]:"), "{plain}");

    let spaced = RichText::from_markdown("[open](<C:/my folder/space name.txt:2:3>)");
    assert_eq!(
        spaced.runs()[0].link.as_deref(),
        Some("C:/my folder/space name.txt:2:3")
    );
    assert_eq!(
        rt.runs()
            .iter()
            .filter_map(|r| r.link.as_deref())
            .collect::<Vec<_>>(),
        [
            "https://hex.dev",
            "https://example.com/a",
            "https://auto.test",
            "https://bare.test"
        ]
    );
    assert_eq!(spaced.plain_text(), "open");
}

#[test]
fn yaml_frontmatter_skipped_and_headings_have_slugs() {
    let md =
        "---\ntitle: Spec\nauthor: bogz\n---\n\n# Getting Started ##\n\nSub Section\n-----------\n";
    let rt = RichText::from_markdown(md);
    let plain = rt.plain_text();
    assert!(!plain.contains("author: bogz"), "{plain}");
    assert!(plain.contains("Getting Started"), "{plain}");
    assert!(plain.contains("Sub Section"), "{plain}");
    let first = rt.heading_top(&font(), 200., "getting-started").unwrap();
    assert!(rt.heading_top(&font(), 200., "#sub-section").unwrap() > first);
}

#[test]
fn fences_callouts_footnotes_indented_code_render() {
    let md = "> [!WARNING]\n> Watch out[^1].\n\n````md\n```cs\nint x = 1;\n```\n````\n\n~~~json\n{\"ok\": true}\n~~~\n\n    indented_code();\n\n[^1]: Footnote detail here.\n";
    let rt = RichText::from_markdown(md);
    let plain = rt.plain_text();
    assert!(plain.contains("Warning"), "{plain}");
    assert!(plain.contains("Watch out[1]."), "{plain}");
    assert!(plain.contains("int x = 1;"), "{plain}");
    assert!(plain.contains("{\"ok\": true}"), "{plain}");
    assert!(plain.contains("indented_code();"), "{plain}");
    assert!(plain.contains("Footnote detail here."), "{plain}");
    assert_eq!(rt.code_block_count(), 2);
}

#[test]
fn inline_html_kbd_sub_sup_mark_br_plain_text() {
    let rt = RichText::from_markdown(
        "Press <kbd>Ctrl</kbd>+<kbd>C</kbd><br/>H<sub>2</sub>O and x<sup>2</sup> with <mark>focus</mark>.",
    );
    let plain = rt.plain_text();
    assert!(
        plain.contains("Press Ctrl+C\nH2O and x2 with focus."),
        "{plain}"
    );
}

#[test]
fn selection_over_code_fence_and_escaped_markup_uses_grapheme_boundaries() {
    let md = "```cs\nfn main() { /* café 🙂 */ }\n```\n\\[not a tag\\]";
    let mut rt = RichText::from_markdown(md);
    rt.selectable = true;
    rt.select_all();
    let sel = rt.selected_text();
    assert!(sel.contains("fn main()"), "{sel}");
    assert!(sel.contains("café"), "{sel}");
    assert!(sel.contains("🙂"), "{sel}");
    assert!(sel.contains("[not a tag]"), "{sel}");
}

#[test]
fn gallery_bold_advance_tracks_spaces_nested_spans_and_caret_hits() {
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_ui::Widget;
    let f = Font::ui();
    let bounds = Rect::new(0., 0., 10000., 10000.);
    let plain = RichText::from_markup("Plain text");
    let bold = RichText::from_markup("[b]Plain text[/b]");
    let a = plain.measure(&f, bounds.size());
    let b = bold.measure(&f, bounds.size());
    eprintln!("Plain text plain={a:?}, bold={b:?}");
    assert!(b.x > a.x + 1. && (a.y - b.y).abs() <= 1.);
    assert!((b.x - a.x - 4.05).abs() < 0.001);
    let nested = RichText::from_markup("[b]Plain [b]te[/b]xt[/b]");
    assert!((nested.measure(&f, bounds.size()).x - b.x).abs() < 0.001);
    assert_eq!(plain.line_count(&f, a.x + 1.), 1);
    assert_eq!(bold.line_count(&f, a.x + 1.), 2);
    let a = RichText::from_markup("A\u{301} B");
    let b = RichText::from_markup("[b]A\u{301} B[/b]");
    let hits = b.grapheme_hits(&f, bounds);
    assert_eq!(hits.len(), 3);
    for (i, (left, right)) in a.grapheme_hits(&f, bounds).iter().zip(&hits).enumerate() {
        assert!((right.rect.x - left.rect.x - i as f32 * 0.35).abs() < 0.001);
        assert!((right.rect.width - left.rect.width - 0.35).abs() < 0.001);
        assert_eq!(
            b.hit_test_char(&f, bounds, Vec2::new(right.rect.x + 0.1, right.rect.y + 1.)),
            right.char_index
        );
    }
}

/// How many quads one letter of this size is on this computer: one where it is smoothed in grays, two where ClearType
/// erases behind it and then inks it.
fn quads_per_letter(font: &Font, px: f32) -> usize {
    let mut canvas = horizon_graphics::Canvas::new();
    canvas.text(font, "M", glam::Vec2::ZERO, px, horizon_core::Color::WHITE);
    let quads = canvas.len();
    assert!(quads == 1 || quads == 2, "one letter became {quads} quads");
    quads
}

#[test]
fn synthetic_bold_paint_advances_later_glyphs_and_replacing_markup_restores_plain() {
    use horizon_core::Rect;
    use horizon_graphics::Canvas;
    use horizon_ui::{Paint, Theme, Widget};
    let font = Font::ui();
    let bounds = Rect::new(0., 0., 800., 100.);
    let paint = |text: &RichText| {
        let mut canvas = Canvas::new();
        text.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &Theme::default(),
            bounds,
            viewport: bounds,
            scale: 1.,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        canvas.quad_geometry().map(|(_, r)| r).collect::<Vec<_>>()
    };
    let mut text = RichText::from_markup("MMMMMMMMMMM");
    let plain = paint(&text);
    text.set_markup("[b]MMMMMMMMMMM[/b]");
    let bold = paint(&text);
    // Bold is the letters and then, a little to the right, the letters again, see through and so smoothed in grays
    let letter = quads_per_letter(&font, 14.);
    assert_eq!(plain.len(), 11 * letter);
    assert_eq!(bold.len(), 11 * letter + 11);
    let again = &bold[11 * letter..];
    assert_eq!(bold[0].x, plain[0].x);
    eprintln!(
        "last glyph plain={} bold={} second={}",
        plain[10].x, bold[10].x, again[10].x
    );
    assert!((bold[10].x - plain[10].x - 3.5).abs() <= 1.);
    assert_eq!(paint(&text), bold);
    text.set_markup("MMMMMMMMMMM");
    assert_eq!(paint(&text), plain);
}
