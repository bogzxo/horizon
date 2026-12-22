//! What texts and lists can do, and what an error says when a name was spelt wrong,
//! `Horizon.Tests/Scripting/HidlLibraryTests.cs`.

mod common;

use common::*;
use horizon_hidl::{Runtime, Value};

#[test]
fn texts_do_more() {
    for (source, expected) in [
        ("\"  a  \".trim_start()", "a  "),
        ("\"  a  \".trim_end()", "  a"),
        ("\"a,b\".last_index_of(\",\") + \"\"", "1"),
        ("text(\"abcabc\".count_of(\"bc\"))", "2"),
        ("\"a\\r\\nb\\n\\nc\".lines().join(\"|\")", "a|b||c"),
        ("\"hey\".chars().join(\"-\")", "h-e-y"),
    ] {
        assert_eq!(text(source), expected, "{source}");
    }
}

#[test]
fn texts_say_what_they_are() {
    for (source, expected) in [
        ("\"7\".is_digit()", true),
        ("\"7a\".is_digit()", false),
        ("\"\".is_digit()", false),
        ("\"Ab\".is_letter()", true),
        ("\"AB\".is_upper()", true),
        ("\"aB\".is_lower()", false),
        ("\" \\t\".is_space()", true),
        ("\"a_1\".is_word()", true),
        ("\"a-1\".is_word()", false),
    ] {
        assert_eq!(boolean(source), expected, "{source}");
    }
}

#[test]
fn lists_do_more() {
    assert_number("[1, 3, 5].find(x => x > 2)", 3.0);
    assert!(boolean("[1, 3, 5].find(x => x > 9) == null"));
    assert_number("[1, 3, 5].find_index(x => x > 2)", 1.0);
    assert_number("[1, 3, 5].find_index(x => x > 9)", -1.0);
    assert_number("[1, 3, 5].reduce((a, b) => a + b)", 9.0);
    assert_number("[1, 3, 5].reduce((a, b) => a + b, 10)", 19.0);
    assert_number("[1, 3, 5].sum()", 9.0);
    assert_number("[1, 3, 5].sum(x => x * 2)", 18.0);
    assert_eq!(text("text([1, 2, 1, 3, 2].unique())"), "[1, 2, 3]");
    assert_eq!(text("text([[1, 2], 3, [4]].flat())"), "[1, 2, 3, 4]");
    assert_number("[1, 2, 1].last_index_of(1)", 2.0);
    assert_number("let t = 0; [1, 2, 3].each(x => t += x); t", 6.0);
    assert_number(
        "let l = [1, 2, 3]; l.remove_at(-1); l.remove_at(-1); l.count",
        1.0,
    );
}

#[test]
fn a_method_taken_as_a_value_still_works() {
    assert_number("let l = []; let add = l.push; add(1); add(2); l.count", 2.0);
    assert_eq!(text("let up = \"hi\".upper; up()"), "HI");
}

#[test]
fn format_fills_in_a_text() {
    assert_eq!(text("format(\"{0} of {1}\", 1, 3)"), "1 of 3");
    assert_eq!(
        text("format(\"{name} has {health}\", { name: \"Blocky\", health: 40 })"),
        "Blocky has 40"
    );
    assert_eq!(text("format(\"{2} stays\", 1)"), "{2} stays");
    assert_eq!(text("format(1.5)"), "1.50");
    assert_eq!(text("format(1.5, 1)"), "1.5");
}

#[test]
fn entries_are_pairs() {
    assert_eq!(text("text(entries({ a: 1, b: 2 }))"), "[[a, 1], [b, 2]]");
}

#[test]
fn a_misspelt_name_says_so() {
    let error = error_of("func damage_of(m) { return 1; } damage_off(2)");
    assert!(
        error.message.contains("There is no 'damage_off'"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("Did you mean damage_of?"),
        "{}",
        error.message
    );

    let error = error_of("let state = { a: 1 }; stat.a");
    assert!(
        error.message.contains("There is no 'stat'"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("Did you mean state?"),
        "{}",
        error.message
    );

    let error = error_of("[1].pussh(2)");
    assert!(
        error.message.contains("Did you mean push?"),
        "{}",
        error.message
    );

    // a name that is there and null is still null, the message says so
    let error = error_of("let x = null; x.y");
    assert!(
        error.message.contains("the value is null"),
        "{}",
        error.message
    );
}

#[test]
fn a_list_as_text_is_its_items_as_text_in_brackets() {
    // `ListValue.ToString`: each item the way `Values.Text` shows it, a text without quotes
    assert_eq!(text("text([])"), "[]");
    assert_eq!(
        text("text([\"a\", true, null, [1, [2]], vec(0.5, 2)])"),
        "[a, true, null, [1, [2]], vec(0.5, 2)]"
    );
    assert_eq!(text("\"list: \" + [1, 2]"), "list: [1, 2]");
    assert_eq!(text("let l = [3, 4]; `{l}`"), "[3, 4]");
}

#[test]
fn to_text_writes_a_value_as_the_source_that_declares_it() {
    // `HIDLWriter.Write`: text in quotes, a short list on a line
    assert_eq!(text("to_text([\"a\", 1])"), "[\"a\", 1]");
    assert_eq!(text("to_text(\"x\")"), "\"x\"");
}

#[test]
fn a_name_nobody_declared_keeps_the_reason_the_host_gave() {
    let error = error_of("damage_off(2)");
    assert!(
        error.message.contains("There is no 'damage_off' to call"),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("no host for 'damage_off'"),
        "{}",
        error.message
    );
}

#[test]
fn an_object_as_text_is_the_block_object_value_to_string_makes() {
    // `ObjectValue.ToString`: a line `  key: value,` for each member in the order declared, a boolean member the
    // CLR's `True`/`False`, every other member the way `Values.Text` shows it
    assert_eq!(
        text("text({a: 1, b: \"x\", c: [1, \"y\"], d: true, e: null})"),
        "{\n  a: 1,\n  b: x,\n  c: [1, y],\n  d: True,\n  e: null,\n}\n"
    );
    assert_eq!(text("text({})"), "{\n}\n");
    assert_eq!(
        text("text({ z: 1, a: 2, m: 3 })"),
        "{\n  z: 1,\n  a: 2,\n  m: 3,\n}\n"
    );
    assert_eq!(text("let o = {x: 1}; \"o = \" + o"), "o = {\n  x: 1,\n}\n");
    assert_eq!(text("let o = {x: 1}; `{o}`"), "{\n  x: 1,\n}\n");
}

#[test]
fn an_object_inside_another_or_inside_a_list_is_not_indented_again() {
    // each `ToString` is called on its own, so what it writes is put in as it is
    assert_eq!(
        text("text({ o: { n: 1 } })"),
        "{\n  o: {\n  n: 1,\n}\n,\n}\n"
    );
    assert_eq!(text("text([{ a: 1 }, 2])"), "[{\n  a: 1,\n}\n, 2]");
    // a boolean in a list is `Values.Text`'s `true`, a boolean member of an object is `True`
    assert_eq!(
        text("text([true, { b: false }])"),
        "[true, {\n  b: False,\n}\n]"
    );
    assert_eq!(
        text("text({ l: [true, { b: false }] })"),
        "{\n  l: [true, {\n  b: False,\n}\n],\n}\n"
    );
}

#[test]
fn text_of_a_value_that_holds_itself_stops() {
    // C# runs out of stack, here the text is cut off
    let one = text("let l = [1]; l.push(l); text(l)");
    assert!(one.starts_with("[1, [1, [1, "), "{one}");
    assert!(one.contains("..."), "{one}");
    assert!(one.len() < 1 << 20, "{}", one.len());

    // two ways down at each level is more text than there is memory, the length is held too
    let two = text("let l = []; l.push(l); l.push(l); text(l)");
    assert!(two.len() < 2 << 20, "{}", two.len());
    assert!(two.ends_with("..."), "the end: {}", &two[two.len() - 20..]);

    let object = text("let o = {}; o.self = o; text(o)");
    assert!(object.starts_with("{\n  self: {\n  self: {\n"), "{object}");
    assert!(object.contains("..."), "{object}");
    assert!(object.len() < 1 << 20, "{}", object.len());
}

#[test]
fn a_deep_value_that_does_not_hold_itself_is_shown_to_the_depth_that_is_kept() {
    let shallow = text("let l = [1]; for (i in 10) { l = [l]; } text(l)");
    assert_eq!(shallow, format!("{}1{}", "[".repeat(11), "]".repeat(11)));
    assert!(!shallow.contains("..."));

    // past 64 levels the rest is `...`, so a long chain is not a long text
    let deep = text("let l = [1]; for (i in 200) { l = [l]; } text(l)");
    assert_eq!(deep, format!("{}...{}", "[".repeat(65), "]".repeat(65)));
}

#[test]
fn a_script_to_text_with_no_argument_is_what_the_runtime_writes_of_its_declarations() {
    // `ToText()` is `HIDLWriter.Write(UserScope)`, as `Runtime::to_text`: declared order, functions and
    // names that are not names left out
    let source = "let a = [1, 2]; const b = \"x\"; let f = func() {}; let o = { n: 1, go: func() {} }; to_text()";
    let mut runtime = Runtime::new();
    let written = match runtime.run(source, |_, _| Ok(Value::Null)).unwrap() {
        Value::String(s) => s,
        other => panic!("{other:?}"),
    };
    assert_eq!(written, runtime.to_text());
    assert!(
        written.starts_with("let a = [1, 2];\nconst b = \"x\";\n"),
        "{written}"
    );
    assert!(!written.contains("let f"), "{written}");
    assert!(written.contains("n: 1"), "{written}");
    assert!(!written.contains("go"), "{written}");
    // what it writes reads back as the same declarations
    let mut again = Runtime::new();
    again.run(&written, |_, _| Ok(Value::Null)).unwrap();
    assert_eq!(again.to_text(), written);
}
