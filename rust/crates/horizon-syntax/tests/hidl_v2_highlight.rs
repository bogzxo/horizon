use horizon_syntax::{LanguageRegistry, SyntaxKind, SyntaxSpan};

fn kind_at(spans: &[SyntaxSpan], line: &str, text: &str) -> SyntaxKind {
    let start = line.find(text).unwrap();
    spans
        .iter()
        .find(|span| span.start <= start && span.end() >= start + text.len())
        .unwrap_or_else(|| panic!("no span for {text:?} in {line:?}"))
        .kind
}

#[test]
fn packaged_hidl_highlights_schema_and_script_tokens() {
    let registry = LanguageRegistry::new();
    let source = [
        "@tag(0, 90deg) component Spinner {",
        "    type: Rect, timeline: [0xa99bff, 0b10, 0o17, 12fr, 72px, 1.25e-2ms],",
        "    label: $\"Rate {{literal}} {me.clock.read()}\", width: nodes.body.width",
        "}",
    ];
    for file in ["a.hor", "a.scene.hor", "a.prefab.hor", "a.layout.hor"] {
        let mut highlight = registry.textmate_for_file(file, None).unwrap();
        let spans = highlight.read_lines(&source);
        for (line, word, kind) in [
            (0, "@tag", SyntaxKind::Directive),
            (0, "component", SyntaxKind::Keyword),
            (0, "Spinner", SyntaxKind::Type),
            (0, "90deg", SyntaxKind::Number),
            (1, "type", SyntaxKind::Property),
            (1, "Rect", SyntaxKind::Type),
            (1, "0xa99bff", SyntaxKind::Number),
            (1, "0b10", SyntaxKind::Number),
            (1, "0o17", SyntaxKind::Number),
            (1, "12fr", SyntaxKind::Number),
            (1, "72px", SyntaxKind::Number),
            (1, "1.25e-2ms", SyntaxKind::Number),
            (2, "{{literal}}", SyntaxKind::Text),
            (2, "me", SyntaxKind::Builtin),
            (2, "clock", SyntaxKind::Property),
            (2, "read", SyntaxKind::Call),
            (2, "nodes", SyntaxKind::Builtin),
            (2, "body", SyntaxKind::Property),
        ] {
            assert_eq!(
                kind_at(&spans[line], source[line], word),
                kind,
                "{file} {word}"
            );
        }
    }
}

/// `to` belongs to the language between two values, and is a name everywhere else.
#[test]
fn to_has_the_colour_of_the_language_between_the_ends_of_a_range() {
    let registry = LanguageRegistry::new();
    let mut highlight = registry.textmate_for_file("a.hor", None).unwrap();
    let source = [
        "    current: int in 0 to max = max,",
        "    for i in (a) to -b {",
        "    let to = from;",
        "    walk(to, 3);",
        "    return to (3);",
    ];
    let spans = highlight.read_lines(&source);
    for (line, is_word) in [(0, true), (1, true), (2, false), (3, false), (4, false)] {
        let kind = kind_at(&spans[line], source[line], "to");
        assert_eq!(kind == SyntaxKind::Control, is_word, "{} is {kind:?}", source[line]);
    }
}

/// `async` and `thread` belong to the language in front of a function, and are names everywhere else.
#[test]
fn a_function_that_begins_as_a_task_has_the_colour_of_a_keyword_in_front() {
    let registry = LanguageRegistry::new();
    let mut highlight = registry.textmate_for_file("a.hor", None).unwrap();
    let source = ["async func cross() {", "    let walk = async (far: int) => far;", "    this.async = thread;", "}", "thread func count(): int { 3 }"];
    let spans = highlight.read_lines(&source);
    for (line, word, kind) in [
        (0, "async", SyntaxKind::Keyword),
        (0, "func", SyntaxKind::Keyword),
        (0, "cross", SyntaxKind::Declaration),
        (1, "async", SyntaxKind::Keyword),
        (2, "async", SyntaxKind::Property),
        (2, "thread", SyntaxKind::Name),
        (4, "thread", SyntaxKind::Keyword),
        (4, "func", SyntaxKind::Keyword),
        (4, "count", SyntaxKind::Declaration),
    ] {
        assert_eq!(kind_at(&spans[line], source[line], word), kind, "line {line} {word}");
    }
}

/// So do `once` and `when`, which begin a statement, and `once` stands in front of a function as well.
#[test]
fn once_and_when_have_their_colour_only_where_they_are_no_names() {
    let registry = LanguageRegistry::new();
    let mut highlight = registry.textmate_for_file("a.hor", None).unwrap();
    let source = [
        "once async func cross() {",
        "    once this.steps > 3 { go(); }",
        "    when (near || far) && lit { go(); }",
        "    let once = 1;",
        "    once = when + 1;",
        "    once(3);",
        "}",
    ];
    let spans = highlight.read_lines(&source);
    for (line, word, kind) in [
        (0, "once", SyntaxKind::Control),
        (0, "async", SyntaxKind::Keyword),
        (0, "cross", SyntaxKind::Declaration),
        (1, "once", SyntaxKind::Control),
        (2, "when", SyntaxKind::Control),
        (3, "once", SyntaxKind::Declaration),
        (4, "once", SyntaxKind::Name),
        (5, "once", SyntaxKind::Call),
    ] {
        assert_eq!(kind_at(&spans[line], source[line], word), kind, "line {line} {word}");
    }
}

/// `change` belongs to the language only between `on` and the name of a variable.
#[test]
fn change_has_its_colour_only_behind_on() {
    let registry = LanguageRegistry::new();
    let mut highlight = registry.textmate_for_file("a.hor", None).unwrap();
    let source = [
        "    on change health(old) { }",
        "    on change { }",
        "    var change = 1;",
        "    this.button change health;",
        "    weather.change(rain: 1);",
    ];
    let spans = highlight.read_lines(&source);
    for (line, word, kind) in [
        (0, "on", SyntaxKind::Control),
        (0, "change", SyntaxKind::Control),
        (1, "change", SyntaxKind::Name),
        (2, "change", SyntaxKind::Declaration),
        (3, "change", SyntaxKind::Name),
        (4, "change", SyntaxKind::Call),
    ] {
        assert_eq!(kind_at(&spans[line], source[line], word), kind, "line {line} {word}");
    }
}

#[test]
fn packaged_hidl_incremental_matches_fresh_after_edit_inside_interpolation() {
    let registry = LanguageRegistry::new();
    let mut highlight = registry.textmate_for_file("a.hor", None).unwrap();
    highlight.read_lines(&["let text = $\"value {", "  me.count", "} units\";"]);
    let edited = ["let text = $\"value {", "  me.render(0x2a)", "} units\";"];
    let spans = highlight.read_incremental(&edited, 2, 1).to_vec();
    assert_eq!(kind_at(&spans[1], edited[1], "render"), SyntaxKind::Call);
    assert_eq!(kind_at(&spans[2], edited[2], "units"), SyntaxKind::Text);
    assert_eq!(spans, highlight.read_lines(&edited));
}
