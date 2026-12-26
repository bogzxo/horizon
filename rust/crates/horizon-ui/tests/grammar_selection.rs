//! Direct public `CodeEditor` grammar selection, refresh, invalid-grammar recovery, and bounded
//! long-line tests.

use horizon_syntax::{Language, PLAIN_TEXT, SyntaxKind};
use horizon_ui::editor::CodeEditor;

fn kind_at(editor: &mut CodeEditor, line: usize, col: usize) -> SyntaxKind {
    editor
        .syntax_spans(line)
        .iter()
        .find(|s| s.start <= col && col < s.start + s.length)
        .map_or(SyntaxKind::Name, |s| s.kind)
}

#[test]
fn path_and_language_id_switching_refreshes_grammar_and_preserves_on_unknown_id() {
    let mut editor = CodeEditor::new("local function greet(name)\n  return \"hi\"\nend\n");
    editor.set_file_path("script.lua");
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.lua")
    );
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&mut editor, 1, 9), SyntaxKind::Text);

    // Alias from packaged powershell/package.json ("ps1"); "pwsh" is a shebang interpreter.
    assert!(editor.set_language_id("ps1"));
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.powershell")
    );
    editor.set_text("# note\nfunction Get-Thing { return 42 }\n");
    assert_eq!(kind_at(&mut editor, 0, 2), SyntaxKind::Comment);
    assert_eq!(kind_at(&mut editor, 1, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&mut editor, 1, 28), SyntaxKind::Number);

    // Extensionless path switches grammar when the #! interpreter line changes.
    editor.set_file_path("run");
    editor.set_text("#!/usr/bin/env pwsh\nfunction Get-Thing { return 42 }\n");
    assert_eq!(kind_at(&mut editor, 1, 0), SyntaxKind::Keyword);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.powershell")
    );
    editor.set_text("#!/usr/bin/env python3\ndef greet(): return 1\n");
    assert_eq!(kind_at(&mut editor, 1, 0), SyntaxKind::Keyword);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.python")
    );

    assert!(editor.set_language_id("C#"));
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.cs")
    );

    assert!(editor.set_language_id("toml"));
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.toml")
    );

    // Unknown id must leave previous selection and spans intact.
    assert!(!editor.set_language_id("definitely-not-a-language"));
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.toml")
    );

    // Plain text clears TextMate and spans.
    assert!(editor.set_language_id(PLAIN_TEXT));
    assert!(!editor.is_using_textmate());
    assert!(editor.syntax_spans(0).is_empty());

    // Builtin enum switch restores grammar cleanly.
    editor.set_language(Language::Rust);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.rust")
    );
    editor.set_text("fn main() { let x = 1; }\n");
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&mut editor, 0, 20), SyntaxKind::Number);
}

#[test]
fn registry_override_refreshes_editor_spans_after_path_selection() {
    let mut editor = CodeEditor::new("def greet():\n    return 1\n");
    editor.set_file_path("tool.rs");
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.rust")
    );

    editor
        .registry_mut()
        .set_override("tool.rs", Some("python"));
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.python")
    );
    assert_eq!(kind_at(&mut editor, 1, 4), SyntaxKind::Control);

    editor
        .registry_mut()
        .set_override("tool.rs", Some(PLAIN_TEXT));
    assert!(editor.syntax_spans(0).is_empty());
    assert!(!editor.is_using_textmate());

    editor.registry_mut().set_override("tool.rs", None);
    let _ = editor.syntax_spans(0);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.rust")
    );
}

#[test]
fn invalid_grammar_json_recovers_and_unsupported_pattern_is_reported() {
    let mut editor = CodeEditor::new("const x = 42;\n");
    editor.set_file_path("app.js");
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.js")
    );
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);

    let before_version = editor.registry().version();
    assert!(editor.set_textmate_grammar_json("{not valid json").is_err());
    assert!(
        editor
            .set_textmate_grammar_json(r#"{"name":"missing scope"}"#)
            .is_err()
    );
    assert_eq!(editor.registry().version(), before_version);
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.js")
    );
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);

    let partial = r#"{
        "name": "PartialTest",
        "scopeName": "source.partialtest",
        "patterns": [
            { "name": "invalid.cond", "match": "(?(1)a|b)" },
            { "name": "keyword.test", "match": "\\blet\\b" }
        ]
    }"#;
    assert!(editor.set_textmate_grammar_json(partial).is_ok());
    editor.set_text("let value = 1;\n");
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);
    let unsupported = editor
        .textmate_highlighter()
        .expect("partial grammar active")
        .unsupported_patterns();
    assert_eq!(unsupported.len(), 1);
    assert_eq!(unsupported[0].pattern, "(?(1)a|b)");
}

#[test]
fn catastrophic_regex_line_is_bounded_and_clears_when_fixed() {
    let grammar = r#"{
        "name": "BudgetTest",
        "scopeName": "source.budgettest",
        "patterns": [
            { "name": "keyword.bad", "match": "(a+)+\\1$" }
        ]
    }"#;
    let mut editor = CodeEditor::new("");
    assert!(editor.set_textmate_grammar_json(grammar).is_ok());
    let pathological = format!("{}!", "a".repeat(32));
    editor.set_text(&format!("ok\n{pathological}\nok\n"));
    assert_eq!(editor.truncated_syntax_lines(), &[1]);

    editor.set_text("ok\naa\nok\n");
    assert!(editor.truncated_syntax_lines().is_empty());
}

#[test]
fn hidl_path_selects_source_hidl_grammar_and_colours_literals() {
    let mut editor = CodeEditor::new(
        "let speed = 3;\nlet s = \"@main.quit\";\nlet p = compositor.button({ visible: true });\n",
    );
    editor.set_file_path("layout.hor");
    assert_eq!(
        editor.textmate_highlighter().map(|tm| tm.scope_name()),
        Some("source.hidl")
    );
    assert_eq!(kind_at(&mut editor, 0, 0), SyntaxKind::Keyword);
    assert_eq!(kind_at(&mut editor, 0, 4), SyntaxKind::Declaration);
    assert_eq!(kind_at(&mut editor, 0, 12), SyntaxKind::Number);
    assert_eq!(kind_at(&mut editor, 1, 9), SyntaxKind::Reference);
    assert_eq!(kind_at(&mut editor, 2, 8), SyntaxKind::Builtin);
    assert_eq!(kind_at(&mut editor, 2, 19), SyntaxKind::Type);
    assert_eq!(kind_at(&mut editor, 2, 37), SyntaxKind::Constant);
}
