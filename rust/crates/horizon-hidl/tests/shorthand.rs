//! The shorthands of the language, arrows, bodies without braces, `in`, two names in a `for`, keys in brackets,
//! `delete`, defaults, taking an object or a list apart, and `?.` on an index or a call,
//! `Horizon.Tests/Scripting/HidlShorthandTests.cs`.

mod common;

use common::*;
use horizon_hidl::Value;

#[test]
fn arrows_are_functions() {
    for (source, expected) in [
        ("let double = x => x * 2; double(4)", 8.0),
        ("let add = (a, b) => a + b; add(2, 3)", 5.0),
        ("let seven = () => 7; seven()", 7.0),
        ("let f = (a) => { let b = a + 1; return b * 2; }; f(2)", 6.0),
        (
            "[1, 2, 3].map(x => x * 10).reduce((total, x) => total + x, 0)",
            60.0,
        ),
        ("let adder = n => x => x + n; adder(5)(10)", 15.0),
        (
            "let pick = x => x > 2 ? \"big\" : \"small\"; pick(3) == \"big\" ? 1 : 0",
            1.0,
        ),
    ] {
        assert_number(source, expected);
    }
}

#[test]
fn an_arrow_is_the_same_value_as_a_function() {
    assert!(matches!(ok("x => x"), Value::Function(_)));
    assert_eq!(text("typeof(x => x)"), "function");
    // A grouping bracket is still a grouping bracket
    assert_number("let a = 1; (a + 2) * 3", 9.0);
}

#[test]
fn an_arrow_closes() {
    assert_number(
        "let count = 0; let bump = () => count += 1; bump(); bump(); bump(); count",
        3.0,
    );
}

#[test]
fn one_statement_needs_no_braces() {
    assert_number("func f(x) { if (x > 2) return 1; return 0; } f(3)", 1.0);
    assert_number(
        "func f(x) { if (x > 2) return 1; else return 0; } f(1)",
        0.0,
    );
    assert_number(
        "func f(x) { if (x == 1) return 1; else if (x == 2) return 2; else return 3; } f(2)",
        2.0,
    );
    assert_number(
        "let total = 0; for (x in [1, 2, 3, 4]) total += x; total",
        10.0,
    );
    assert_number("let i = 0; while (i < 5) i += 1; i", 5.0);
    assert_number("let i = 0; do i += 1; while (i < 0); i", 1.0);
    assert_number("func f() { if (true) return; return 3; } f() ?? 3", 3.0);
}

#[test]
fn a_line_after_an_if_is_a_statement_of_its_own() {
    // Not a call of what the if came to, nor an index into it, nor a sum with it
    assert_number(
        "let l = [1, 2, 3];\nif (false) l = [];\n[1, 2].push(3);\nl.count",
        3.0,
    );
    assert_number("let a = 1;\nif (true) a = 2;\n-1", -1.0);
    // and as a value it is still a value
    assert_number("let a = if (true) { 2 } else { 3 }; a", 2.0);
}

#[test]
fn an_else_goes_with_the_nearest_if() {
    assert_number("let r = 0; if (true) if (false) r = 1; else r = 2; r", 2.0);
}

#[test]
fn a_body_is_still_needed() {
    assert!(horizon_hidl::parse("if (true)").is_err());
    assert!(horizon_hidl::parse("while (true) ;").is_err());
}

#[test]
fn in_says_whether_it_has_it() {
    for (source, expected) in [
        ("\"a\" in { a: 1 }", true),
        ("\"b\" in { a: 1 }", false),
        ("2 in [1, 2, 3]", true),
        ("\"x\" in [\"a\", \"b\"]", false),
        ("\"ell\" in \"hello\"", true),
        ("\"a\" in null", false),
        ("!(\"a\" in { b: 1 })", true),
        ("let c = \" \"; c in [\" \", \"\\t\", \"\\n\"]", true),
        ("1 + 1 in [2]", true),
    ] {
        assert_eq!(boolean(source), expected, "{source}");
    }
}

#[test]
fn for_still_reads_its_own_in() {
    assert_number("let t = 0; for (x in [1, 2, 3]) { t += x; } t", 6.0);
    assert_number(
        "let t = 0; for (let k in { a: 1, b: 2 }) { t += 1; } t",
        2.0,
    );
}

#[test]
fn for_with_two_names_has_the_key_or_the_place() {
    assert_eq!(
        text("let s = \"\"; for (k, v in { a: 1, b: 2 }) s += `{k}={v};`; s"),
        "a=1;b=2;"
    );
    assert_eq!(
        text("let s = \"\"; for (i, item in [\"x\", \"y\"]) s += `{i}{item};`; s"),
        "0x;1y;"
    );
    assert_eq!(
        text("let s = \"\"; for (i, c in \"hi\") s += `{i}{c}`; s"),
        "0h1i"
    );
}

#[test]
fn a_key_can_be_worked_out() {
    assert_number("let k = \"jab\"; let o = { [k]: 5 }; o.jab", 5.0);
    assert_number("let o = { [\"a\" + \"b\"]: 1, c: 2 }; len(o)", 2.0);
    assert_number("let o = { [1 + 1]: 1 }; o[\"2\"]", 1.0);
}

#[test]
fn delete_takes_a_key_or_an_item_out() {
    assert_number("let o = { a: 1, b: 2 }; delete o.b; len(o)", 1.0);
    assert_number(
        "let o = { a: 1, b: 2 }; let k = \"a\"; delete o[k]; len(o)",
        1.0,
    );
    assert_eq!(text("let l = [1, 2, 3]; delete l[1]; text(l)"), "[1, 3]");
    assert_eq!(text("let l = [1, 2, 3]; delete l[-1]; text(l)"), "[1, 2]");
    // and a variable, as it always did
    assert!(boolean("let x = 1; delete x; x == null"));
}

#[test]
fn a_parameter_can_have_a_default() {
    assert_number("func f(a, b = 2) { return a * b; } f(6)", 12.0);
    assert_number("func f(a, b = 2) { return a * b; } f(6, 3)", 18.0);
    assert_number("func f(a, b = a * 2) { return b; } f(4)", 8.0);
    assert_number("let f = (a = 7) => a; f()", 7.0);
    assert_number("let f = func(a = 7) { return a; }; f(null)", 7.0);
}

#[test]
fn an_object_or_a_list_can_be_taken_apart() {
    assert_number("let { a, b } = { a: 1, b: 2 }; a + b", 3.0);
    assert!(boolean("let { a, missing } = { a: 1 }; missing == null"));
    assert_number("let [x, y] = [2, 3]; x + y", 5.0);
    assert_number("let [x, y] = vec(1, 3); x + y", 4.0);
    assert!(boolean("let [x, y, z] = [1]; z == null"));
    error_of("const { a } = { a: 1 }; a = 2");
    error_of("let { a } = null;");
}

#[test]
fn optional_index_and_call() {
    assert!(boolean("let l = null; l?.[0] == null"));
    assert_number("let l = [1, 2]; l?.[1]", 2.0);
    assert!(boolean("let o = {}; o.go?.() == null"));
    assert_number("let o = { go: () => 4 }; o.go?.()", 4.0);
    // and a ? with a number after it is still a conditional
    assert_number("true ?.5 : 1", 0.5);
}

#[test]
fn a_character_can_be_written_by_its_number() {
    assert_eq!(text(r#""\u001b[2J""#), "\u{1b}[2J");
    assert_eq!(text(r"`\u00e9`"), "é");
    // and a \u without four hex digits after it is a u, as it always was
    assert_eq!(text(r#""\u12""#), "u12");
}

#[test]
fn numbers_read_the_same_every_way() {
    for (written, expected) in [
        ("1234567", 1_234_567.0),
        ("0", 0.0),
        ("007", 7.0),
        ("12345678", 12_345_678.0),
        ("1.5", 1.5),
    ] {
        assert_number(written, expected);
    }
}
