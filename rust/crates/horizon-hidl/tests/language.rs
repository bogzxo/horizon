//! The language end to end, `Horizon.Tests/Scripting/HidlTests.cs`. Every test runs a bit of source and looks at
//! what comes out.

mod common;

use common::*;
use horizon_hidl::{HostData, HostMember, HostValue, Runtime, Value, host_ref};
use std::{cell::RefCell, rc::Rc};

// ---------------------------------------------------------------- values and operators

#[test]
fn arithmetic() {
    for (source, expected) in [
        ("1 + 2 * 3", 7.0),
        ("(1 + 2) * 3", 9.0),
        ("10 / 4", 2.5),
        ("7 % 3", 1.0),
        ("-3 + 5", 2.0),
        ("2 * -3", -6.0),
        (".5 + .25", 0.75),
    ] {
        assert_number(source, expected);
    }
}

#[test]
fn comparisons() {
    for (source, expected) in [
        ("1 < 2", true),
        ("2 <= 2", true),
        ("3 > 4", false),
        ("3 >= 4", false),
        ("1 == 1", true),
        ("1 != 1", false),
        ("\"a\" == \"a\"", true),
        ("\"a\" != \"b\"", true),
        ("null == null", true),
        ("vec(1, 2) == vec(1, 2)", true),
        ("(1, 1 + 1) == vec(1, 2) && (3) == 3", true),
        ("!true", false),
        ("!0", true),
    ] {
        assert_eq!(boolean(source), expected, "{source}");
    }
}

#[test]
fn logical_operators_short_circuit() {
    // The right side of && is never looked at when the left is false, or it would blow up on the null
    assert!(!boolean("let x = null; false && x.missing"));
    assert!(boolean("let x = null; true || x.missing"));
    assert_number("null || 3", 3.0);
    assert_number("0 && 5", 0.0);
}

#[test]
fn texts_join_with_plus() {
    assert_eq!(text("\"round \" + 2"), "round 2");
    assert_eq!(text("1 + \"-\" + 2"), "1-2");
    assert_eq!(text("\"a\" + \"b\""), "ab");
    assert_eq!(text("\"x: \" + vec(1, 2)"), "x: (1, 2)");
}

#[test]
fn text_escapes() {
    assert_eq!(text(r#""say \"hi\"\n""#), "say \"hi\"\n");
    assert_eq!(text(r#""a\\b""#), "a\\b");
}

#[test]
fn vectors_do_maths() {
    assert_eq!(ok("vec(1, 2) + vec(3, 4)"), Value::Vector(vec![4.0, 6.0]));
    assert_eq!(ok("vec(1, 2, 3) * 2"), Value::Vector(vec![2.0, 4.0, 6.0]));
    assert_eq!(ok("-vec(1, 2)"), Value::Vector(vec![-1.0, -2.0]));
    assert_number("vec(1, 2).y", 2.0);
    assert_number("vec(3, 4).length", 5.0);
    assert_number("vec(8).x + 0", 8.0);
    // A vector inside of a vector hands its numbers over
    assert_eq!(
        ok("vec(vec(1, 2, 3), 4)"),
        Value::Vector(vec![1.0, 2.0, 3.0, 4.0])
    );
}

#[test]
fn vector_components_can_be_assigned() {
    assert_eq!(
        ok("let p = vec(1, 2); p.x = 10; p"),
        Value::Vector(vec![10.0, 2.0])
    );
    assert_eq!(
        ok("let o = { pos: vec(1, 2) }; o.pos.y += 5; o.pos"),
        Value::Vector(vec![1.0, 7.0])
    );
}

// ---------------------------------------------------------------- variables and assignment

#[test]
fn variables_and_constants() {
    assert_number("let x = 1; x = 3; x", 3.0);
    assert_number("let x = 1; x += 5; x", 6.0);
    assert_number("let x = 2; x *= 4; x", 8.0);
    assert_number("let x = 7; x %= 3; x", 1.0);
    error_of("const x = 1; x = 2;");
    error_of("y = 2;");
    error_of("let x = 1; let x = 2;");
}

#[test]
fn assignment_goes_to_the_scope_that_declared() {
    assert_number("let x = 1; func set() { x = 5; } set(); x", 5.0);
    assert_number("let n = 0; for (i in 3) { n += 1; } n", 3.0);
}

#[test]
fn semicolons_are_optional() {
    assert_number("let a = 1\nlet b = 2\na + b", 3.0);
}

#[test]
fn comments_go_anywhere() {
    assert_number(
        "// start\nlet a = 1; /* middle */ let b = 2; // end\na + b",
        3.0,
    );
    assert_number(
        "let o = {\n    // a comment inside of an object\n    a: 1, // after a property\n    b: 2,\n}; o.b",
        2.0,
    );
    assert_number("let l = [1, /* two */ 2, 3,]; l[2]", 3.0);
}

// ---------------------------------------------------------------- functions

#[test]
fn functions_return() {
    assert_number("func double(x) { return x * 2; } double(3)", 6.0);
    assert_number(
        "func pick(x) { if (x > 0) { return 1; } return -1; } pick(5)",
        1.0,
    );
    assert_number(
        "func pick(x) { if (x > 0) { return 1; } return -1; } pick(-5)",
        -1.0,
    );
    // Without a return the last value is what comes out, and a bare return hands null back
    assert_number("func last(x) { x + 1 } last(3)", 4.0);
    assert_eq!(ok("func nothing() { return; } nothing()"), Value::Null);
}

#[test]
fn return_leaves_loops_and_nested_blocks() {
    assert_number(
        "func find(limit) { let i = 0; while (true) { if (i == limit) { return i; } i += 1; } } find(3)",
        3.0,
    );
    assert_number(
        "func first_even(list) { for (x in list) { if (x % 2 == 0) { return x; } } return null; } first_even([1, 3, 2, 4])",
        2.0,
    );
}

#[test]
fn missing_arguments_are_null() {
    assert!(boolean("func f(a, b) { return b == null; } f(1)"));
    assert_number("func f(a) { return a; } f(1, 2, 3)", 1.0);
}

#[test]
fn anonymous_functions_close() {
    assert_number(
        "func adder(n) { return func(x) { return x + n; }; } let add5 = adder(5); add5(10)",
        15.0,
    );
    assert_number(
        "let count = 0; let bump = func() { count += 1; }; bump(); bump(); bump(); count",
        3.0,
    );
}

#[test]
fn calling_not_a_function_says() {
    let error = error_of("let x = 5; x()");
    assert!(
        error.message.contains("'x' isn't a function"),
        "{}",
        error.message
    );
    let error = error_of("let o = {}; o.go()");
    assert!(
        error.message.contains("'o.go' isn't a function"),
        "{}",
        error.message
    );
}

#[test]
fn native_functions_get_checked_arguments() {
    let error = error_of("math.pow(\"x\", 2)");
    assert!(error.message.contains("pow"), "{}", error.message);
    assert!(
        error
            .message
            .contains("argument 1 must be a number, got text"),
        "{}",
        error.message
    );
    let error = error_of("math.pow(5)");
    assert!(
        error.message.contains("argument 2 is missing"),
        "{}",
        error.message
    );
}

// ---------------------------------------------------------------- branching and loops

#[test]
fn if_else() {
    let grade = "func grade(x) { if (x > 10) { return \"big\"; } else if (x > 5) { return \"mid\"; } else { return \"small\"; } }";
    assert_eq!(text(&format!("{grade} grade(11)")), "big");
    assert_eq!(text(&format!("{grade} grade(7)")), "mid");
    assert_eq!(text(&format!("{grade} grade(1)")), "small");
}

#[test]
fn conditional() {
    assert_eq!(text("let x = 7; x > 5 ? \"big\" : \"small\""), "big");
    assert_eq!(text("let x = 2; x > 5 ? \"big\" : \"small\""), "small");
    assert_number("true ? false ? 1 : 2 : 3 + 0 == 3 ? 3 : 4", 2.0);
    assert_number("false ? 1 : 3 + 0 == 2 ? 3 : 4", 4.0);
    // Only the side that is picked is looked at
    assert_number("let o = null; true ? 1 : o.missing", 1.0);
}

#[test]
fn truthiness() {
    assert_number("if ([1]) { 1 } else { 0 }", 1.0);
    assert_number("if ([]) { 1 } else { 0 }", 0.0);
    assert_number("if (\"\") { 1 } else { 0 }", 0.0);
    assert_number("if (null) { 1 } else { 0 }", 0.0);
    assert_number("if ({}) { 1 } else { 0 }", 1.0);
}

#[test]
fn while_with_break_and_continue() {
    assert_number(
        "let i = 0; while (true) { i += 1; if (i == 5) { break; } } i",
        5.0,
    );
    assert_number(
        "let i = 0; let sum = 0; while (i < 6) { i += 1; if (i % 2 == 1) { continue; } sum += i; } sum",
        12.0,
    );
    assert_number("let i = 0; do { i += 1; } while (i < 3); i", 3.0);
}

#[test]
fn for_in_walks_everything() {
    assert_number("let sum = 0; for (x in [1, 2, 3]) { sum += x; } sum", 6.0);
    assert_number("let n = 0; for (i in 3) { n += 1; } n", 3.0);
    assert_eq!(
        text("let out = \"\"; for (c in \"abc\") { out += c; } out"),
        "abc"
    );
    assert_eq!(
        text("let keys = []; for (k in { a: 1, b: 2 }) { keys.push(k); } keys.join(\",\")"),
        "a,b"
    );
    assert_number(
        "let n = 0; for (x in [1, 2, 3, 4]) { if (x == 3) { break; } n += 1; } n",
        2.0,
    );
}

#[test]
fn each_turn_of_a_for_has_its_own_variable() {
    // A function made in a loop keeps the value of its turn, not the last one
    assert_eq!(
        text(
            "let fs = []; for (i in 3) { fs.push(func() { return i; }); } [fs[0](), fs[1](), fs[2]()].join(\",\")"
        ),
        "0,1,2"
    );
}

#[test]
fn runaway_loops_are_stopped() {
    let error = error_of("while (true) { }");
    assert!(
        error.message.contains("exceeded"),
        "{}",
        error.message
    );
}

// ---------------------------------------------------------------- objects and lists

#[test]
fn objects_and_members() {
    assert_number("let o = { a: 1, b: 2 }; o.b", 2.0);
    assert_number("let o = { a: 1, b: 2 }; o[\"b\"]", 2.0);
    assert_number("let o = {}; o.x = 5; o.x", 5.0);
    assert_number("let o = { n: { m: 1 } }; o.n.m += 2; o.n.m", 3.0);
    assert_eq!(ok("let o = {}; o.missing"), Value::Null);
    assert_number("let x = 1; let o = { x }; o.x", 1.0);
    assert_number("let o = { \"with space\": 1 }; o[\"with space\"]", 1.0);
}

#[test]
fn object_spread() {
    assert_number("let a = { x: 1, y: 2 }; let b = { ...a, y: 3 }; b.y", 3.0);
    assert_number("let a = { x: 1, y: 2 }; let b = { ...a, y: 3 }; b.x", 1.0);
    assert_number("let a = { x: 1, y: 2 }; let b = { y: 3, ...a }; b.y", 2.0);
}

#[test]
fn lists() {
    assert_number("[1, 2, 3].count", 3.0);
    assert_number("[1, 2, 3][1]", 2.0);
    assert_number("[1, 2, 3][-1]", 3.0);
    assert_number("let l = [1, 2, 3]; l[1] = 9; l[1]", 9.0);
    assert_number("let l = [1, 2, 3]; l.push(4); l.last", 4.0);
    assert_number("let l = [1, 2, 3]; l.pop()", 3.0);
    assert_eq!(text("([1, 2] + [3, 4]).join()"), "1, 2, 3, 4");
    assert_eq!(text("[1, ...[2, 3], 4].join()"), "1, 2, 3, 4");
    assert!(boolean("[1, 2, 3].contains(2)"));
    assert_number("[\"a\", \"b\"].index_of(\"b\")", 1.0);
    assert_eq!(text("[1, 2, 3].reverse().join()"), "3, 2, 1");
    assert_eq!(
        text("[1, 2, 3].filter(func(x) { return x != 2; }).join()"),
        "1, 3"
    );
    assert_eq!(
        text("[1, 2, 3].map(func(x) { return x * 2; }).join()"),
        "2, 4, 6"
    );
    assert_eq!(text("[3, 1, 2].sort().join()"), "1, 2, 3");
    assert_eq!(
        text("[\"a\", \"bbb\", \"cc\"].sort(func(s) { return -s.length; }).join()"),
        "bbb, cc, a"
    );
    assert_eq!(text("[1, 2, 3, 4].slice(1, 3).join()"), "2, 3");
    assert!(boolean("[1, 2, 3].any(func(x) { return x > 2; })"));
    assert!(!boolean("[1, 2, 3].all(func(x) { return x > 2; })"));
}

#[test]
fn lists_are_shared() {
    assert_number("let a = [1]; let b = a; b.push(2); a.count", 2.0);
    assert_number("let a = [1]; let b = a.copy(); b.push(2); a.count", 1.0);
}

#[test]
fn list_index_out_of_range_says() {
    let error = error_of("[1, 2][5]");
    assert!(
        error.message.contains("Index 5 is out of range. The list has 2 items"),
        "{}",
        error.message
    );
}

#[test]
fn text_members() {
    assert_number("\"hello\".length", 5.0);
    assert_eq!(text("\"hello\".upper()"), "HELLO");
    assert_eq!(text("\"a,b, c\".split(\",\").join()"), "a, b, c");
    assert_eq!(text("\"hello\".substring(1, 4)"), "ell");
    assert_eq!(text("\"hello\"[1]"), "e");
    assert!(boolean("\"hello\".starts_with(\"he\")"));
    assert_eq!(text("\"7\".pad_left(3, \"0\")"), "007");
    assert_eq!(text("\"hello\".replace(\"e\", \"a\")"), "hallo");
}

// ---------------------------------------------------------------- the library

#[test]
fn math_library() {
    assert_number("math.min(5, 3, 8)", 3.0);
    assert_number("math.max([5, 3, 8])", 8.0);
    assert_number("math.clamp(5, 0, 1)", 1.0);
    assert_number("math.lerp(0, 10, 0.5)", 5.0);
    assert_number("math.round(2.5)", 3.0);
    assert_number("math.round(2.4567, 1)", 2.5);
    assert_number("math.floor(2.9)", 2.0);
    assert_number("math.sign(-7)", -1.0);
    assert_number("math.distance(vec(0, 0), vec(3, 4))", 5.0);
    assert_number("math.normalize(vec(0, 5)).y", 1.0);
    assert_number("math.abs(vec(-2, 2)).x", 2.0);

    let random = number("math.random(1, 7)");
    assert!((1.0..=6.0).contains(&random), "{random}");
    assert_eq!(random.floor(), random);
    assert!(boolean("[1, 2, 3].contains(math.pick([1, 2, 3]))"));
}

#[test]
fn core_functions() {
    assert_eq!(text("keys({ a: 1, b: 2 }).join()"), "a, b");
    assert_eq!(text("values({ a: 1, b: 2 }).join()"), "1, 2");
    assert!(boolean("has({ a: 1 }, \"a\")"));
    assert!(!boolean("has([1, 2], 3)"));
    assert_eq!(text("range(3).join()"), "0, 1, 2");
    assert_eq!(text("range(2, 6, 2).join()"), "2, 4");
    assert_number("len([1, 2, 3])", 3.0);
    assert_eq!(text("typeof(1)"), "number");
    assert_eq!(text("typeof([])"), "list");
    assert_eq!(text("typeof(func() {})"), "function");
    assert_number("number(\"42\")", 42.0);
    assert_number("number(\"nope\", -1)", -1.0);
    assert_eq!(text("format(3.14159, 2)"), "3.14");
    assert_eq!(
        text("text(\"a\", \" \", 1, \" \", vec(1, 2))"),
        "a 1 (1, 2)"
    );
}

#[test]
fn print_goes_to_output() {
    let lines = Rc::new(RefCell::new(Vec::new()));
    let sink = lines.clone();
    let mut runtime =
        Runtime::new().with_output(move |line| sink.borrow_mut().push(line.to_string()));
    runtime
        .run("print(\"round\", 2); print([1, 2])", |_, _| Ok(Value::Null))
        .unwrap();
    assert_eq!(*lines.borrow(), ["round 2", "[1, 2]"]);
}

#[test]
fn error_stops_with_the_scripts_message() {
    let error = error_of("error(\"no such move\")");
    assert!(error.message.contains("no such move"), "{}", error.message);
    assert_eq!(error.line, 1);
}

#[test]
fn include_runs_another_file() {
    let files = |path: &str| -> Result<String, String> {
        match path {
            "shared.hor" => Ok("let scale = 2; func twice(x) { return x * scale; }".to_string()),
            "loop.hor" => Ok("include(\"loop.hor\")".to_string()),
            other => Err(format!("There is no '{other}'.")),
        }
    };
    let mut runtime = Runtime::new();
    let value = runtime
        .run_with_resolver(
            "let shared = include(\"shared.hor\"); shared.twice(4)",
            |_, _| Ok(Value::Null),
            files,
        )
        .unwrap();
    assert_eq!(value, Value::Number(8.0));

    let error = runtime
        .run_with_resolver("include(\"loop.hor\")", |_, _| Ok(Value::Null), files)
        .unwrap_err();
    assert!(
        error.message.contains("Circular include"),
        "{}",
        error.message
    );

    let error = runtime
        .run_with_resolver("include(\"missing.hor\")", |_, _| Ok(Value::Null), files)
        .unwrap_err();
    assert!(error.message.contains("missing.hor"), "{}", error.message);
}

#[test]
fn a_program_parsed_ahead_runs_as_one_that_was_not() {
    let files = |path: &str| match path {
        "shared.hor" => Ok("func twice(n) { return n * 2; }".to_string()),
        "chosen.hor" => Ok("#if big\nlet size = 100;\n#else\nlet size = 1;\n#endif".to_string()),
        "broken.hor" => Ok("let size = ;".to_string()),
        _ => Err("no such file".to_string()),
    };
    let main = "#define big\nlet a = include(\"shared.hor\"); let b = include(\"chosen.hor\"); a.twice(4) + b.size";
    // On another thread, as an editor does it.
    let parsed = std::thread::spawn(move || {
        let mut parsed = horizon_hidl::Parsed::default();
        for text in [main.to_string(), files("shared.hor").unwrap(), files("chosen.hor").unwrap()] {
            parsed.add(&text);
        }
        assert_eq!(parsed.len(), 3);
        parsed.add(&files("broken.hor").unwrap());
        assert_eq!(parsed.len(), 3, "what is wrong is left to the runtime");
        parsed
    });
    let parsed = parsed.join().unwrap();
    for mut runtime in [Runtime::new(), Runtime::new().with_parsed(parsed.clone())] {
        let value = runtime.run_with_resolver(main, |_, _| Ok(Value::Null), files);
        assert_eq!(value.unwrap(), Value::Number(108.0), "a define of the file that includes counts");
        let error = runtime.run_with_resolver("include(\"broken.hor\")", |_, _| Ok(Value::Null), files).unwrap_err();
        assert!(error.message.contains("broken.hor"), "{}", error.message);
    }
    // Where something was written is only known to a runtime that parsed it itself.
    let mut runtime = Runtime::new().with_parsed(parsed).with_source_map();
    runtime.run_with_resolver(main, |_, _| Ok(Value::Null), files).unwrap();
    assert_eq!(runtime.declaration("a").map(|at| at.span.line), Some(2));
}

// ---------------------------------------------------------------- errors

#[test]
fn parse_errors_say_where() {
    let error = horizon_hidl::parse("let x = ;").unwrap_err();
    assert_eq!(error.line, 1);
    assert!(error.message.contains("';'"), "{}", error.message);

    let error = horizon_hidl::parse("let o = {\n    a: 1\n    b: 2\n}").unwrap_err();
    assert_eq!(error.line, 3);

    let error = horizon_hidl::parse("\"unterminated").unwrap_err();
    assert_eq!(error.line, 1);
}

#[test]
fn a_string_never_closed_is_underlined_to_the_end_of_its_line() {
    let mut runtime = Runtime::new();
    let _ = runtime.run("let y = \"abc\r\nlet z = 1;", |_, _| Ok(Value::Null));
    let diagnostic = runtime.last_diagnostic().expect("the run failed");
    assert_eq!(
        (diagnostic.line, diagnostic.column, diagnostic.length),
        (1, 9, 4)
    );
}

#[test]
fn evaluate_hands_back_the_message() {
    let mut runtime = Runtime::new();
    let (ok, result) = runtime.evaluate("let x = 1; x.y.z", |_, _| Ok(Value::Null));
    assert!(!ok);
    assert!(result.contains("null"), "{result}");

    let (ok, result) = runtime.evaluate("1 + 2", |_, _| Ok(Value::Null));
    assert!(ok);
    assert_eq!(result, "3");
}

#[test]
fn reading_a_member_of_null_says() {
    let error = error_of("let o = {}; o.a.b");
    assert!(error.message.contains("'b'"), "{}", error.message);
    assert!(error.message.contains("null"), "{}", error.message);
}

// ---------------------------------------------------------------- the writer

#[test]
fn writer_round_trips() {
    let source = r#"
let settings = {
    name: "say \"hi\"",
    volume: 0.75,
    "odd key": true,
    pos: vec(1.5, -2),
    tags: ["a", "b"],
    rows: [[1, 2], [3, 4]],
    nested: { empty: {}, none: null },
    tiny: 0.000001
};
"#;
    let mut runtime = Runtime::new();
    runtime.run(source, |_, _| Ok(Value::Null)).unwrap();
    let written = runtime.to_text();

    let mut again = Runtime::new();
    again.run(&written, |_, _| Ok(Value::Null)).unwrap();
    assert_eq!(written, again.to_text());
    let host = |_: &str, _: &[Value]| Ok(Value::Null);
    assert_eq!(
        again.run("settings.name", host).unwrap(),
        Value::String("say \"hi\"".into())
    );
    assert_eq!(
        again.run("settings.rows[1][1]", host).unwrap(),
        Value::Number(4.0)
    );
    assert_eq!(
        again.run("settings.tiny", host).unwrap(),
        Value::Number(0.000001)
    );
    assert_eq!(
        again.run("settings[\"odd key\"]", host).unwrap(),
        Value::Bool(true)
    );
}

#[test]
fn writer_leaves_functions_out() {
    let mut runtime = Runtime::new();
    runtime
        .run("let o = { a: 1, go: func() {} }; func f() {}", |_, _| {
            Ok(Value::Null)
        })
        .unwrap();
    let written = runtime.to_text();
    assert!(!written.contains("func"), "{written}");
    assert!(written.contains("a: 1"), "{written}");
}

#[test]
fn to_text_in_scripts() {
    assert_eq!(text("to_text([1, 2, 3])"), "[1, 2, 3]");
    assert_eq!(text("to_text(vec(1, 2))"), "(1, 2)");
}

/// How many times a script still holds the host's value after `turn` ran, and that none is left with the runtime gone.
fn held(source: &str, turns: usize) -> usize {
    struct Thing;
    impl HostValue for Thing {
        fn type_name(&self) -> String {
            "thing".into()
        }
        fn get(&mut self, _: &str) -> HostMember {
            HostMember::Missing
        }
    }
    let thing = host_ref(Thing);
    let given = Rc::downgrade(&thing);
    let mut runtime = Runtime::new();
    runtime.define_live_function("held", move |_| Ok(HostData::Host(given.upgrade().unwrap())));
    let nobody = |name: &str, _: &[Value]| Err(format!("nothing answers {name}"));
    runtime.run(source, nobody).unwrap();
    for _ in 0..turns {
        runtime.call_global("turn", &[], nobody).unwrap();
    }
    let still = Rc::strong_count(&thing) - 1;
    drop(runtime);
    assert_eq!(Rc::strong_count(&thing), 1, "{source}");
    still
}

#[test]
fn a_function_made_in_a_call_goes_with_it() {
    for source in [
        "func turn() { let kept = held(); func inner() { return kept } inner() }",
        "func turn() { let kept = held(); let all = [func() { return kept }, { f: func() { return kept } }]; all[0]() }",
        "func turn() { for (i in [1, 2]) { let kept = held(); func inner() { return kept } inner() } }",
    ] {
        assert_eq!(held(source, 5), 0, "{source}");
    }
    // Several that hold each other go together, a while later.
    for source in [
        "func turn() { let out = []; for (i in [1, 2, 3]) { let kept = held(); out.push({ n: i, action: func() { return kept } }) } return out[0].n }",
        "func turn() { let kept = held(); let f = null; func outer() { let more = kept; f = func() { return more } } outer(); return f() == kept }",
        "func turn() { let kept = [held()]; let add = kept.push; kept.push(func() { return add }); return 1 }",
    ] {
        let still = held(source, 1000);
        assert!(still < 500, "{still} {source}");
        // Also behind a large list that a function which is still needed holds.
        let grid = "func fill() { let all = []; let i = 0; while (i < 70000) { all.push(i); i += 1 } return func() { return all } } let full = fill();";
        let still = held(&format!("{grid} {source}"), 1000);
        assert!(still < 500, "{still} {source} behind a large list");
        assert_eq!(held(&format!("let all = []; func inner() {{ {} }} func turn() {{ all.push(inner()); return 1 }}", "let mine = held(); for (i in [1]) { let deep = func() { return mine }; return deep }"), 200), 200);
    }
    // One that is still needed stays, and goes a while after it isn't.
    let last = "let last = null; func turn() { let kept = held(); func inner() { return kept } last = inner }";
    assert_eq!(held(last, 1), 1);
    let still = held(last, 1000);
    assert!(still < 200, "{still}");
}

#[test]
fn a_function_the_host_let_go_of_is_forgotten() {
    let nobody = |name: &str, _: &[Value]| Err(format!("nothing answers {name}"));
    let mut runtime = Runtime::new();
    runtime
        .run("func add(n) { return func(m) { return n + m } }", nobody)
        .unwrap();
    let add = |runtime: &mut Runtime, n: f64| runtime.call_global("add", &[Value::Number(n)], nobody).unwrap();
    let kept = add(&mut runtime, 1.0);
    for n in 0..1000 {
        let one = add(&mut runtime, f64::from(n));
        assert_eq!(runtime.call(&one, &[Value::Number(2.0)], nobody).unwrap(), Value::Number(f64::from(n) + 2.0));
    }
    assert_eq!(runtime.call(&kept, &[Value::Number(2.0)], nobody).unwrap(), Value::Number(3.0));
    // Another runtime doesn't take it for one of its own.
    assert!(Runtime::new().call(&kept, &[], nobody).is_err());
}
