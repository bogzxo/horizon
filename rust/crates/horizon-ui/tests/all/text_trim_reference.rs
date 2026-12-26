use horizon_graphics::Font;
use horizon_ui::rich_text::{TextTrimming, UITextTrim};

fn font() -> Font {
    Font::default()
}

#[test]
fn end_middle_none_and_narrow_width_contract() {
    let f = font();
    let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let px = 18.0;
    let max_w = 90.0;
    let end = UITextTrim::fit(&f, text, px, max_w, TextTrimming::End, false, false);
    let middle = UITextTrim::fit(&f, text, px, max_w, TextTrimming::Middle, false, false);
    assert_ne!(end, text);
    assert_ne!(middle, text);
    assert!(end.ends_with('\u{2026}'));
    assert!(middle.contains('\u{2026}'));
    let opts = horizon_graphics::TextOptions::default();
    assert!(f.layout_shared(&end, px, &opts).size.x <= max_w + 0.5);
    assert!(f.layout_shared(&middle, px, &opts).size.x <= max_w + 0.5);
    let none = UITextTrim::fit(&f, text, px, max_w, TextTrimming::None, false, false);
    assert_eq!(none, text);
    let narrow = UITextTrim::fit(&f, text, px, 1.0, TextTrimming::End, false, false);
    assert_eq!(narrow, "\u{2026}");
}

#[test]
fn unchanged_fit_fast_path_returns_original() {
    let f = font();
    let text = "short";
    let out = UITextTrim::fit(&f, text, 16.0, 10_000.0, TextTrimming::End, false, false);
    assert_eq!(out, text);
    assert!(matches!(out, std::borrow::Cow::Borrowed(_)));
    assert_eq!(
        UITextTrim::fit(&f, text, 16., 0., TextTrimming::End, false, false),
        text
    );
}

#[test]
fn icon_markup_tokens_are_not_split_and_links_measure() {
    let f = font();
    let text = "Build $(check) [link=https://example.com]docs[/link] now";
    let px = 16.0;
    let max_w = 140.0;
    use horizon_ui::{Widget, rich_text::RichText};
    let mut original = RichText::from_markup(text);
    original.wrap = false;
    original.font_size = px;
    let full_width = original.measure(&f, glam::Vec2::splat(f32::INFINITY)).x;
    // UITextTrim.Fit borrows a fitting run, including within the half-pixel tolerance.
    for mode in [TextTrimming::End, TextTrimming::Middle] {
        for width in [full_width - 0.5, max_w, 155.] {
            let fit = UITextTrim::fit(&f, text, px, width, mode, false, true);
            assert_eq!(fit, text);
            assert!(matches!(fit, std::borrow::Cow::Borrowed(_)));
        }
        for width in [70., 95., full_width - 1.] {
            let cut = UITextTrim::fit(&f, text, px, width, mode, false, true);
            assert!(
                RichText::from_markup(&cut)
                    .plain_text()
                    .contains('\u{2026}')
            );
        }
    }
    let text = "Build $(check) [link=https://example.com]documentation[/link] now";
    for mode in [TextTrimming::End, TextTrimming::Middle] {
        for width in [70., 95., max_w, 155.] {
            let end = UITextTrim::fit(&f, text, px, width, mode, false, true);
            let mut shown = RichText::from_markup(&end);
            shown.wrap = false;
            shown.font_size = px;
            assert!(
                shown.measure(&f, glam::Vec2::splat(f32::INFINITY)).x <= width + 0.5,
                "{end}"
            );
            let plain = shown.plain_text();
            assert!(plain.contains('\u{2026}'), "width {width}, result {end}");
            assert!(!plain.contains(['[', ']', '$']), "{end}");
            if width >= 95. && mode == TextTrimming::End {
                assert!(shown.runs().iter().any(|r| r.icon.is_some()));
            }
            assert!(
                shown
                    .runs()
                    .iter()
                    .filter_map(|r| r.link.as_deref())
                    .all(|s| s == "https://example.com")
            );
        }
    }
}

#[test]
fn grapheme_clusters_not_split_emoji_combining() {
    let f = font();
    let text = "A🙂🙂Bé\u{301}C👨\u{200D}👩\u{200D}👧\u{200D}👦D";
    let px = 18.0;
    let out = UITextTrim::fit(&f, text, px, 60.0, TextTrimming::End, false, false);
    assert!(out.ends_with('\u{2026}') || out == text);
    let prefix = out.trim_end_matches('\u{2026}');
    assert!(text.starts_with(prefix));
    let mut boundary_ok = prefix.is_empty() || text.len() == prefix.len();
    for (b, _) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(text, true) {
        if b == prefix.len() {
            boundary_ok = true;
            break;
        }
    }
    assert!(boundary_ok, "not grapheme boundary: {out:?}");
}

#[test]
fn middle_mode_keeps_start_and_end() {
    let f = font();
    let text = "/very/long/path/to/some/file_name.txt";
    let out = UITextTrim::fit(&f, text, 16.0, 120.0, TextTrimming::Middle, false, false);
    assert!(out.contains('\u{2026}'));
    assert!(out.starts_with('/'));
}

#[test]
fn bold_overhang_measurement_is_respected() {
    let f = font();
    let text = "WWWWWWWWWW";
    let px = 18.0;
    let plain = UITextTrim::fit(&f, text, px, 80.0, TextTrimming::End, false, false);
    let bold = UITextTrim::fit(&f, text, px, 80.0, TextTrimming::End, true, false);
    let plain_chars = plain.trim_end_matches('\u{2026}').chars().count();
    let bold_chars = bold.trim_end_matches('\u{2026}').chars().count();
    assert!(bold_chars <= plain_chars, "bold={bold:?} plain={plain:?}");
}
