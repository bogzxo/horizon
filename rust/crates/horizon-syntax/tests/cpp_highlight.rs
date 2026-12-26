//! C++, whose grammar has the largest patterns of all.

#![cfg(feature = "bundled-grammars")]

use horizon_syntax::{LanguageRegistry, SyntaxKind};

const SHAPES: &str = include_str!("shapes.cpp");

#[test]
fn no_line_of_it_is_given_up() {
    let registry = LanguageRegistry::new();
    let mut reader = registry.textmate_for_file("shapes.cpp", None).unwrap();
    reader.read(SHAPES);
    let lines: Vec<&str> = SHAPES.lines().collect();
    let given_up: Vec<&str> = reader
        .truncated_lines()
        .iter()
        .map(|&at| lines[at])
        .collect();
    assert!(given_up.is_empty(), "{given_up:#?}");

    // The lines that had no colours, with a word of each that has one.
    for (line, word) in [
        ("struct Shape {", "struct"),
        ("    int sides;", "int"),
        ("    double width, height;", "double"),
        ("    double full = shape.width * shape.height;", "double"),
        ("    return total_;", "return"),
        (
            "    std::vector<Shape> shapes = {{\"roof\", 3, 4.0, 1.5}, {\"wall\", 4, 4.0, 2.5}};",
            "\"roof\"",
        ),
        (
            "    unsigned long long count = 0xFFULL + 1'000'000 + 0b1010;",
            "0xFFULL",
        ),
    ] {
        let at = lines.iter().position(|l| *l == line).unwrap();
        let from = line.find(word).unwrap() + 1;
        let kind = reader
            .span_at(at)
            .iter()
            .find(|s| s.start <= from && from < s.end())
            .map_or(SyntaxKind::Name, |s| s.kind);
        assert_ne!(kind, SyntaxKind::Name, "{word} in {line}");
    }
}
