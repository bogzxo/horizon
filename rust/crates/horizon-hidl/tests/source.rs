//! Where things were written, what an error says about it, and what keeps a program from taking its host down with
//! it, `Horizon.Tests/Scripting/HidlSourceTests.cs`, `HidlDocTests.cs` and `HidlPreprocessorTests.cs`.

mod common;

use common::*;
use horizon_hidl::{HostObject, Runtime, SourceLocation, SourceSpan, Step, Value, read_docs};
use std::sync::{Arc, atomic::AtomicBool};

fn host(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

/// The text a span covers, 1-based lines and columns counted in characters.
fn written(source: &str, span: SourceSpan) -> String {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = String::new();
    for line in span.line..=span.end_line {
        let chars: Vec<char> = lines[line - 1].chars().collect();
        let from = if line == span.line {
            span.column - 1
        } else {
            0
        };
        let to = if line == span.end_line {
            span.end_column - 1
        } else {
            chars.len()
        };
        out.extend(&chars[from..to]);
        if line != span.end_line {
            out.push('\n');
        }
    }
    out
}

// ---------------------------------------------------------------- errors and where they were

#[test]
fn an_error_says_the_line_it_happened_on() {
    let mut runtime = Runtime::new();
    let (success, result) =
        runtime.evaluate("let a = 1;\nlet b = {\n    c: error(\"no\")\n};", host);
    assert!(!success);
    assert!(result.contains("no"), "{result}");
    assert!(result.contains("line 3"), "{result}");
}

#[test]
fn an_error_in_an_include_says_the_file_and_the_diagnostic_measures_the_token_there() {
    let mut runtime = Runtime::new().with_source_name("main.hor");
    let error = runtime
        .run_with_resolver(
            "let a = include(\"sub/part.hor\");",
            host,
            |path| match path {
                "sub/part.hor" => Ok("let ok = 1;\nlet bad = error(\"boom\");\n".to_string()),
                other => Err(format!("There is no '{other}'.")),
            },
        )
        .unwrap_err();
    assert!(error.message.contains("sub/part.hor"), "{}", error.message);
    let diagnostic = runtime.last_diagnostic().expect("the run failed");
    assert_eq!(diagnostic.file.as_deref(), Some("sub/part.hor"));
    assert_eq!(diagnostic.line, 2);
    assert!(
        !diagnostic.message.starts_with("in '"),
        "{}",
        diagnostic.message
    );
    assert!(diagnostic.length >= 1);
}

#[test]
fn a_parse_for_an_editor_goes_on_after_every_mistake() {
    let (program, errors) = horizon_hidl::parse_all(
        "let a = ;\nlet b = 2;\nlet c = { x: };\nlet d = 4;\nfunc f( { }\nlet e = 5;",
    );
    assert_eq!(errors.iter().map(|e| e.line).collect::<Vec<_>>(), [1, 3, 5]);
    // What did parse is there, b, d and e
    assert_eq!(program.len(), 3);
}

// ---------------------------------------------------------------- the source map

#[test]
fn the_source_map_knows_where_every_key_item_and_declaration_was_written() {
    let mut runtime = Runtime::new()
        .with_source_map()
        .with_source_name("moves.hor");
    let source = "let base = { jab: 1 };\nlet moves = {\n    ...base,\n    kick: [\n        3,\n        4\n    ]\n};";
    let (success, result) = runtime.evaluate(source, host);
    assert!(success, "{result}");

    let kick = runtime
        .locate("moves", &[Step::Key("kick".into())])
        .unwrap();
    assert_eq!((kick.span.line, kick.span.column), (4, 5));
    assert_eq!(kick.file.as_deref(), Some("moves.hor"));

    // What a spread brought along is where it was written in the first place
    let jab = runtime.locate("moves", &[Step::Key("jab".into())]).unwrap();
    assert_eq!(jab.span.line, 1);

    let four = runtime
        .locate("moves", &[Step::Key("kick".into()), Step::Index(1)])
        .unwrap();
    assert_eq!(four.span.line, 6);

    let declared = runtime.declaration("moves").unwrap();
    assert_eq!((declared.span.line, declared.span.column), (2, 5));
}

#[test]
fn the_source_map_knows_where_a_value_was_written_and_whether_it_is_written_as_itself() {
    let source = "let jab = {\n    damage: -3,\n    tint: vec(1, 0.5, 0, 1),\n    name: \"jab\",\n    reach: 2 * 4,\n    frames: [1, 2 + 1]\n};";
    let mut runtime = Runtime::new().with_source_map();
    let (success, result) = runtime.evaluate(source, host);
    assert!(success, "{result}");

    let at =
        |key: &str| -> SourceLocation { runtime.locate("jab", &[Step::Key(key.into())]).unwrap() };
    for (key, text, literal) in [
        ("damage", "-3", true),
        ("tint", "vec(1, 0.5, 0, 1)", true),
        ("name", "\"jab\"", true),
        // Worked out, shown and not edited as text
        ("reach", "2 * 4", false),
    ] {
        let place = at(key);
        assert_eq!(
            (written(source, place.value).as_str(), place.literal),
            (text, literal),
            "{key}"
        );
    }
    let second = runtime
        .locate("jab", &[Step::Key("frames".into()), Step::Index(1)])
        .unwrap();
    assert_eq!(
        (written(source, second.value).as_str(), second.literal),
        ("2 + 1", false)
    );
    let first = runtime
        .locate("jab", &[Step::Key("frames".into()), Step::Index(0)])
        .unwrap();
    assert!(first.literal);
}

#[test]
fn a_reset_forgets_the_places_with_the_declarations() {
    let mut runtime = Runtime::new().with_source_map();
    runtime.run("let a = { x: 1 };", host).unwrap();
    assert!(runtime.declaration("a").is_some());
    runtime.run("reset()", host).unwrap();
    assert!(runtime.declaration("a").is_none());
    assert_eq!(runtime.get("a"), None);
}

// ---------------------------------------------------------------- documentation

const DOC_SOURCE: &str = "// Greeting messages inspired by that stupid American movie...\n\
// @doc The list of greetings\n\
let welcome_greetings = [\"hi\"];\n\
\n\
// @doc not this one, there is a blank line\n\
\n\
let lonely = 1;\n\
// @comment Two lines\n\
// a plain comment between is fine\n\
// @doc of documentation\n\
func greet() { return 1; }\n\
let jab = {\n\
    damage: 5, // @doc how much of the bar it takes\n\
    frames: 3\n\
};\n";

#[test]
fn a_doc_comment_documents_what_is_under_it_or_at_the_end_of_its_line() {
    let mut runtime = Runtime::new().with_source_map();
    let (success, result) = runtime.evaluate(DOC_SOURCE, host);
    assert!(success, "{result}");

    let doc = |name: &str| runtime.declaration(name).unwrap().doc;
    assert_eq!(
        doc("welcome_greetings").as_deref(),
        Some("The list of greetings")
    );
    assert_eq!(doc("lonely"), None);
    assert_eq!(doc("greet").as_deref(), Some("Two lines of documentation"));

    let damage = runtime
        .locate("jab", &[Step::Key("damage".into())])
        .unwrap();
    assert_eq!(damage.doc.as_deref(), Some("how much of the bar it takes"));
    let frames = runtime
        .locate("jab", &[Step::Key("frames".into())])
        .unwrap();
    assert_eq!(frames.doc, None);
}

#[test]
fn the_documented_names_of_a_file_are_read_without_running_it() {
    let docs = read_docs(DOC_SOURCE).unwrap();
    assert_eq!(
        docs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        ["welcome_greetings", "greet", "damage"]
    );
    assert_eq!((docs[0].line, docs[0].column), (3, 5));
}

// ---------------------------------------------------------------- the preprocessor

#[test]
fn a_file_says_what_it_defines_without_being_run() {
    let source =
        "// a layout\n#define layout\n#define version \"3\"\nlet x = compositor.label({});\n";
    let defines = horizon_hidl::read_defines(source);
    assert!(horizon_hidl::is_layout(source));
    assert_eq!(defines["layout"], "");
    assert_eq!(defines["version"], "3");
    assert!(!horizon_hidl::is_layout("let x = 1;"));
}

#[test]
fn the_runtime_keeps_what_was_defined_and_the_program_can_ask() {
    let mut runtime = Runtime::new();
    runtime.define("debug", "");
    let (success, result) = runtime.evaluate(
        "#define mode fast\nlet a = defined(\"debug\");\nlet b = definition(\"mode\");\nlet c = defined(\"nope\");\na",
        host,
    );
    assert!(success, "{result}");
    assert_eq!(result, "true");
    assert!(runtime.is_defined("mode"));
    assert_eq!(runtime.defines()["mode"], "fast");
    assert_eq!(runtime.evaluate("b", host), (true, "fast".to_string()));
    assert_eq!(runtime.evaluate("c", host), (true, "false".to_string()));
}

#[test]
fn only_the_branch_that_is_wanted_is_kept_and_the_lines_stay_where_they_were() {
    // An error on a line that follows a left-out branch says the line it is on in the file
    let error = error_of(
        "#define a\n#if a\nlet x = 1;\n#elif b\nlet x = 2;\n#else\nlet x = 3;\n#endif\n#if !a\nlet y = 1;\n#endif\nlet z = 0;\nfail_here()",
    );
    assert_eq!(error.line, 13);

    let mut runtime = Runtime::new();
    runtime
        .run(
            "#define a\n#if a\nlet x = 1;\n#elif b\nlet x = 2;\n#else\nlet x = 3;\n#endif\n#if !a\nlet y = 1;\n#endif\nlet z = 0;",
            host,
        )
        .unwrap();
    assert_eq!(runtime.get("x"), Some(Value::Number(1.0)));
    assert_eq!(runtime.get("y"), None);
    assert_eq!(runtime.get("z"), Some(Value::Number(0.0)));

    // Indented directives are stepped over before parsing
    let mut indented = Runtime::new();
    indented
        .run("#define layout\n  #if layout\nlet a = 1;\n  #endif\n", host)
        .unwrap();
    assert_eq!(indented.get("a"), Some(Value::Number(1.0)));
}

#[test]
fn a_directive_that_makes_no_sense_is_a_parse_error_on_its_line() {
    assert_eq!(error_of("let a = 1;\n#nonsense\n").line, 2);
    assert_eq!(error_of("#if a\nlet a = 1;\n").line, 1);
}

// ---------------------------------------------------------------- guards

#[test]
fn a_function_that_calls_itself_for_ever_is_stopped_and_the_runtime_still_works() {
    let mut runtime = Runtime::new();
    let (success, result) =
        runtime.evaluate("func down(n) { return down(n + 1); }\ndown(0);", host);
    assert!(!success);
    assert!(result.contains("deep"), "{result}");
    // Nothing was left half way down a call
    assert_eq!(
        runtime.evaluate("func add(a, b) { return a + b; }\nadd(2, 3)", host),
        (true, "5".to_string())
    );
}

#[test]
fn a_program_can_be_stopped_from_outside() {
    let cancel = Arc::new(AtomicBool::new(true));
    let mut runtime = Runtime::new().with_cancel(cancel);
    let (success, result) = runtime.evaluate("let i = 0;\nwhile (true) { i += 1; }", host);
    assert!(!success);
    assert!(result.contains("Execution was stopped"), "{result}");
}

#[test]
fn malformed_deep_scripts_are_errors_not_crashes() {
    // Ten thousand open brackets, a chain of ten thousand additions and a million-deep nest
    let brackets = format!("let x = {}1{};", "(".repeat(10_000), ")".repeat(10_000));
    assert!(run(&brackets).is_err());
    let chain = format!("let x = 1{};", " + 1".repeat(10_000));
    assert!(run(&chain).is_err());
    let blocks = format!("{}1{}", "if (true) { ".repeat(5_000), " }".repeat(5_000));
    assert!(run(&blocks).is_err());
    assert_number("let x = 0; for (i in 1000) { x = [x]; } 1", 1.0);
}

#[test]
fn a_small_stack_budget_is_honored() {
    let mut runtime = Runtime::new().with_stack_budget(4 * 1024);
    let deep = format!("let x = {}1{};", "(".repeat(200), ")".repeat(200));
    assert!(runtime.run(&deep, host).is_err());
}

#[test]
fn merge_puts_one_object_over_another_all_the_way_down() {
    let mut runtime = Runtime::new();
    let (success, result) = runtime.evaluate(
        "let shared = { jab: { damage: 5, frames: [1, 2] }, kick: { damage: 8 } };\n\
         let own = { jab: { damage: 7 }, sweep: { damage: 9 } };\n\
         let moves = merge(shared, own);\n\
         text(moves.jab.damage) + \" \" + text(len(moves.jab.frames)) + \" \" + text(moves.kick.damage) + \" \" + text(moves.sweep.damage) + \" \" + text(shared.jab.damage)",
        host,
    );
    assert!(success, "{result}");
    assert_eq!(result, "7 2 8 9 5");
}

#[test]
fn a_null_is_stood_in_for_with_two_question_marks_and_a_member_of_one_is_null_with_a_question_dot()
{
    let mut runtime = Runtime::new();
    let (success, result) = runtime.evaluate(
        "let phase = { animation: \"jab\" };\n\
         let cancel = phase.cancel ?? 3;\n\
         let deep = phase.phases?.raise?.cancel ?? 9;\n\
         let kept = phase.animation ?? \"none\";\n\
         text(cancel) + \" \" + text(deep) + \" \" + kept",
        host,
    );
    assert!(success, "{result}");
    assert_eq!(result, "3 9 jab");

    let (failed, error) = runtime.evaluate("phase.phases.raise", host);
    assert!(!failed);
    assert!(error.contains("?."), "{error}");
}

#[test]
fn a_template_writes_what_is_in_its_braces_into_the_text() {
    let mut runtime = Runtime::new();
    let (success, result) = runtime.evaluate(
        "let name = \"Ryu\";\nlet health = 80;\n`{name} has {health - 30} left, {`{1 + 1}`} rounds \\{not this}`",
        host,
    );
    assert!(success, "{result}");
    assert_eq!(result, "Ryu has 50 left, 2 rounds {not this}");
}

#[test]
fn true_false_and_null_are_words_of_the_language_and_any_word_is_a_key() {
    let mut runtime = Runtime::new();
    let (success, result) = runtime.evaluate(
        "let o = { for: 1, null: 2, in: true };\nlet n = null;\no.for + o.null + (o.in ? 10 : 0) + (n == null ? 100 : 0)",
        host,
    );
    assert!(success, "{result}");
    assert_eq!(result, "113");
}

#[test]
fn a_host_object_is_not_left_half_changed_by_a_failed_run() {
    // The runtime that ran out of stack (or errored) is still usable, and what it declared before is still there
    let mut runtime = Runtime::new();
    runtime.run("let kept = 3;", host).unwrap();
    assert!(runtime.run("func f() { return f(); } f()", host).is_err());
    assert_eq!(runtime.get("kept"), Some(Value::Number(3.0)));
    let _ = HostObject::new();
}
