//! Lenient lexing for editors, `HidlTests.cs` (`LenientLexingNeverThrows`, `DigitsOfOtherScriptsAreNoNumbers`,
//! `TokensKnowWhereTheyAre`) and the token kinds an editor colours by.

use horizon_hidl::{TokenKind, is_keyword, lex_lenient, parse_all};

fn kinds(source: &str) -> Vec<TokenKind> {
    lex_lenient(source).into_iter().map(|t| t.kind).collect()
}

#[test]
fn lenient_lexing_never_fails() {
    let tokens = lex_lenient("let x = \"open\n@ 1");
    assert_eq!(tokens[3].kind, TokenKind::TextLiteral);
    assert_eq!(tokens[3].text, "open");
    assert_eq!(tokens[4].kind, TokenKind::Unknown);
    assert_eq!(tokens[4].text, "@");
    assert_eq!(tokens[5].kind, TokenKind::Number);
    assert_eq!(tokens.last().unwrap().kind, TokenKind::EndOfFile);
    // The strict reading of the same text is an error
    assert!(horizon_hidl::parse("let x = \"open").is_err());
    // Lexing anything at all ends: unclosed template, comment, text at the end, a lone quote and backslash
    for source in [
        "`open {",
        "/* open",
        "\"",
        "\\",
        "\"\\",
        "`\\",
        "#",
        "'",
        "\u{0}\u{7f}\u{fffd}",
    ] {
        assert_eq!(
            lex_lenient(source).last().unwrap().kind,
            TokenKind::EndOfFile,
            "{source:?}"
        );
    }
}

#[test]
fn digits_of_other_scripts_are_no_numbers() {
    // An N'Ko digit and an Arabic-Indic one, what a png opened as text is full of
    let tokens = lex_lenient("1\u{7c1}2 \u{663}");
    assert_eq!(tokens[0].kind, TokenKind::Number);
    assert_eq!(tokens[0].text, "1");
    assert_eq!(tokens[1].kind, TokenKind::Unknown);
    assert_eq!(tokens[2].kind, TokenKind::Number);
    assert_eq!(tokens[3].kind, TokenKind::Unknown);
}

#[test]
fn tokens_know_where_they_are() {
    let tokens = lex_lenient("let name = \"a\\\"b\"; // hi");
    assert_eq!((tokens[0].index, tokens[0].length), (0, 3));
    assert_eq!((tokens[1].index, tokens[1].length), (4, 4));
    // A text is as long as its source, escapes and quotes and all
    assert_eq!((tokens[3].index, tokens[3].length), (11, 6));
    assert_eq!(tokens[3].text, "a\"b");
    assert_eq!(tokens[5].kind, TokenKind::Comment);
    assert_eq!(tokens[5].index, 19);
    assert_eq!(tokens[5].range(), 19..24);
    assert_eq!((tokens[5].line, tokens[5].column), (1, 20));
}

#[test]
fn offsets_are_bytes_and_columns_are_characters() {
    let source = "let \u{96ea} = \"\u{1f426}\"; x";
    let tokens = lex_lenient(source);
    // `雪` is a letter, three bytes, one column
    assert_eq!(tokens[1].kind, TokenKind::Identifier);
    assert_eq!(
        (tokens[1].index, tokens[1].length, tokens[1].column),
        (4, 3, 5)
    );
    assert_eq!(&source[tokens[3].range()], "\"\u{1f426}\"");
    assert_eq!(tokens[3].text, "\u{1f426}");
    assert_eq!(tokens[3].column, 9);
    assert_eq!(&source[tokens[5].range()], "x");
    assert_eq!(tokens[5].column, 14);
}

#[test]
fn operators_are_the_longest_one() {
    use TokenKind::*;
    assert_eq!(
        kinds("a ... b => c ?. d ?? e == f != g <= h >= i && j || k += l"),
        [
            Identifier,
            Spread,
            Identifier,
            Arrow,
            Identifier,
            QuestionDot,
            Identifier,
            BinaryOperation,
            Identifier,
            Equality,
            Identifier,
            NotEquality,
            Identifier,
            BinaryOperation,
            Identifier,
            BinaryOperation,
            Identifier,
            BinaryOperation,
            Identifier,
            BinaryOperation,
            Identifier,
            CompoundEquals,
            Identifier,
            EndOfFile
        ]
    );
    let tokens = lex_lenient("x -= 1; y %= 2");
    assert_eq!(
        (tokens[1].kind, tokens[1].text.as_str()),
        (CompoundEquals, "-")
    );
    assert_eq!(
        (tokens[5].kind, tokens[5].text.as_str()),
        (CompoundEquals, "%")
    );
    // `?.5` is a `?` and a number, `a?.b` a member that may be null
    assert_eq!(
        kinds("a ?.5 : 1"),
        [Identifier, Question, Number, Colon, Number, EndOfFile]
    );
    assert_eq!(
        kinds("a?.b"),
        [Identifier, QuestionDot, Identifier, EndOfFile]
    );
    // Two dots are two dots
    assert_eq!(kinds(".."), [Dot, Dot, EndOfFile]);
    assert_eq!(kinds(".5"), [Number, EndOfFile]);
    assert_eq!(kinds("a.b"), [Identifier, Dot, Identifier, EndOfFile]);
}

#[test]
fn brackets_are_named_for_what_they_are() {
    use TokenKind::*;
    assert_eq!(
        kinds("{ } [ ] ( ) , ; : ! ="),
        [
            OpenCurly,
            CloseCurly,
            OpenSquare,
            CloseSquare,
            OpenParenthesis,
            CloseParenthesis,
            Comma,
            Semicolon,
            Colon,
            Exclamation,
            Equals,
            EndOfFile
        ]
    );
}

#[test]
fn the_words_of_the_language() {
    use TokenKind::*;
    assert_eq!(
        kinds(
            "let const func if else while do for in return break continue delete vec true false null nil"
        ),
        [
            Let, Const, Function, If, Else, While, Do, For, In, Return, Break, Continue, Delete,
            Vector, Boolean, Boolean, Null, Identifier, EndOfFile
        ]
    );
    assert!(is_keyword("while") && is_keyword("vec") && !is_keyword("nil"));
}

#[test]
fn comments_templates_and_directives() {
    let tokens = lex_lenient(
        "#define x\nlet a = 1; # not\n// plain\n// @doc says this\n/* @doc block */ `a {`b`} c`",
    );
    assert_eq!(tokens[0].kind, TokenKind::Directive);
    assert_eq!(tokens[0].text, "#define x");
    // A # after something on its line is nothing the language has a use for
    assert!(
        tokens
            .iter()
            .any(|t| t.kind == TokenKind::Unknown && t.text == "#")
    );
    let comments: Vec<&str> = tokens
        .iter()
        .filter(|t| t.kind == TokenKind::Comment)
        .map(|t| t.text.as_str())
        .collect();
    assert_eq!(comments, ["", "says this", "block"]);
    let template = tokens
        .iter()
        .find(|t| t.kind == TokenKind::Template)
        .unwrap();
    assert_eq!(template.text, "a {`b`} c");
    assert_eq!(tokens.last().unwrap().kind, TokenKind::EndOfFile);
}

#[test]
fn numbers_carry_their_value() {
    let tokens = lex_lenient("10 1.5 .25 3.");
    assert_eq!(tokens[0].number, 10.0);
    assert_eq!(tokens[1].number, 1.5);
    assert_eq!(tokens[2].number, 0.25);
    assert_eq!(
        (tokens[3].kind, tokens[3].number, tokens[4].kind),
        (TokenKind::Number, 3.0, TokenKind::Dot)
    );
}

#[test]
fn tokens_and_diagnostics_cover_a_half_written_file() {
    let source = "let a = 1;\nlet b = (2 +\nlet c = \"open\nlet d = 4;";
    // Colours for everything, a diagnostic for what is wrong
    let tokens = lex_lenient(source);
    assert!(
        tokens
            .iter()
            .any(|t| t.kind == TokenKind::TextLiteral && t.text == "open")
    );
    let (_, diagnostics) = parse_all(source);
    assert!(!diagnostics.is_empty());
    for diagnostic in &diagnostics {
        assert!(
            diagnostic.line >= 1 && diagnostic.length >= 1,
            "{diagnostic:?}"
        );
    }
}
