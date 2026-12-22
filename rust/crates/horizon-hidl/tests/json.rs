//! The JSON bridge and the strict reading of data, `Horizon.Tests/Scripting/HidlDataTests.cs` (`FromJson`, `ToJson`
//! and the invalid inputs), plus what a Rust caller adds: UTF-8 as bytes and where invalid input is.

use horizon_hidl::{
    DataError, Runtime, Value, deserialize, deserialize_bytes, from_json, from_json_bytes,
    from_json_compact, from_json_literal, read_data, read_data_bytes, serialize, to_json,
    to_json_bytes,
};

fn host(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

/// The language itself reads what the bridge wrote.
fn parses(hidl: &str) {
    if let Err(error) = Runtime::new().run(hidl, host) {
        panic!("{hidl:?} is not HIDL: {error}");
    }
}

#[test]
fn shared_keys_are_valid_across_siblings_but_duplicates_after_nested_values_are_rejected() {
    let siblings = r#"[{"x":1,"nested":[{"x":2}]},{"x":3,"nested":[{"x":4}]}]"#;
    assert_eq!(
        to_json("kit", &from_json("kit", siblings).unwrap()).unwrap(),
        siblings
    );

    let duplicate = r#"[{"x":1},{"x":2,"nested":[{"y":0}],"x":3}]"#;
    let problem = from_json("kit", duplicate).unwrap_err();
    assert!(
        problem.message.contains("Duplicate object key 'x'"),
        "{}",
        problem.message
    );
    // The second `x` of the second object, on line 1
    assert_eq!((problem.line, problem.column), (1, 36));
    assert_eq!(problem.length, 3);
}

#[test]
fn the_declaration_is_written_a_line_an_entry_with_trailing_commas() {
    let hidl = from_json(
        "kit",
        r#"{"a":[1,2],"b c":{},"while":null,"e":[],"s":"q\"\n"}"#,
    )
    .unwrap();
    assert_eq!(
        hidl,
        "let kit = {\n    a: [\n        1,\n        2,\n    ],\n    \"b c\": {},\n    \"while\": null,\n    e: [],\n    s: \"q\\\"\\n\",\n};\n"
    );
    parses(&hidl);
}

#[test]
fn the_bridge_writes_native_literals_and_preserves_all_digits() {
    let json = r#"
        {"int":2147483647,"min":-2147483648,"long":9223372036854775807,
         "unsigned":18446744073709551615,"decimal":0.1234567890123456789012345678,
         "big":1.7976931348623157e308,"tiny":5e-324,"negativeZero":-0.0,
         "with space":["a\\b",true,null,{"while":"\u96ea\ud83d\udc26"}]}
    "#;
    let hidl = from_json("save", json).unwrap();
    assert!(hidl.starts_with("let save = {"), "{hidl}");
    assert!(hidl.contains("int: 2147483647"));
    assert!(hidl.contains("\"with space\": ["));
    assert!(hidl.contains("\"while\":"));
    parses(&hidl);

    let back = to_json("save", &hidl).unwrap();
    for (name, text) in [
        ("int", "2147483647"),
        ("min", "-2147483648"),
        ("long", "9223372036854775807"),
        ("unsigned", "18446744073709551615"),
        ("decimal", "0.1234567890123456789012345678"),
        ("negativeZero", "-0.0"),
    ] {
        assert!(
            back.contains(&format!("\"{name}\":{text}")),
            "{name} in {back}"
        );
    }
    // `1.7976931348623157e308` written out in full, and `5e-324` as a decimal that long
    assert!(back.contains(&format!("\"big\":17976931348623157{}", "0".repeat(292))));
    assert!(back.contains(&format!("\"tiny\":0.{}5", "0".repeat(323))));
    assert!(
        back.contains(r#"["a\\b",true,null,{"while":"雪🐦"}]"#),
        "{back}"
    );
}

#[test]
fn json_exponents_become_plain_decimal_literals() {
    for (json, expected) in [
        ("2.50E+2", "250"),
        ("1.2500e-2", "0.012500"),
        ("-0.059e-2", "-0.00059"),
        ("-0e0", "-0"),
        ("-0.0e+3", "-0"),
        ("2e0", "2"),
        ("1e0", "1"),
        ("15e-1", "1.5"),
        ("0.5e1", "5"),
        ("1E+3", "1000"),
        ("0e-5", "0"),
    ] {
        let hidl = from_json("save", json).unwrap();
        parses(&hidl);
        assert_eq!(to_json("save", &hidl).unwrap(), expected, "{json}");
    }
}

#[test]
fn an_exponent_far_out_is_refused_before_it_is_written() {
    for json in [
        "1e2000000000",
        "1e4097",
        "1e-4097",
        "1e99999999999999999999",
    ] {
        let error = from_json("save", json).unwrap_err();
        assert!(
            error.message.contains("expansion limit"),
            "{json}: {}",
            error.message
        );
    }
    assert!(from_json("save", "1e4096").unwrap().len() > 4096);
    assert!(from_json("save", "1e-4096").unwrap().len() > 4096);
}

#[test]
fn native_comments_vector_literals_trailing_commas_and_quoted_keys_read_as_json() {
    let text = r#"
// Saved data.
let save = {
    while: -.5,
    "string \u006bey": "new\nline\tcol\\slash\"quote\0",
    vectors: [vec(-.25, 1,), vec(0002),],
}; /* end */
"#;
    parses(text);
    // Behind a byte order mark, which is not part of the text
    let json = to_json("save", &format!("\u{feff}{text}")).unwrap();
    assert_eq!(
        json,
        r#"{"while":-0.5,"string key":"new\nline\tcol\\slash\"quote\u0000","vectors":[[-0.25,1],[2,2]]}"#
    );
    assert!(read_data("save", &format!("\u{feff}{text}")).is_ok());
}

#[test]
fn the_native_reader_keeps_vectors_where_json_has_lists() {
    let Value::Object(entries) =
        read_data("save", "let save = { v: vec(1, 2), w: vec(3) };").unwrap()
    else {
        panic!("an object")
    };
    assert_eq!(entries[0].1, Value::Vector(vec![1.0, 2.0]));
    assert_eq!(entries[1].1, Value::Vector(vec![3.0, 3.0]));
    assert_eq!(
        to_json("save", "let save = { v: vec(1, 2), w: vec(3) };").unwrap(),
        r#"{"v":[1,2],"w":[3,3]}"#
    );
}

#[test]
fn nonliteral_or_invalid_documents_are_rejected_with_a_source_range() {
    for text in [
        "#include \"no.hor\"\nlet save = 0;",
        "#define yes\nlet save = 0;",
        "const save = 0;",
        "let other = 0;",
        "let save = 0; let save = 1;",
        "let save = 0; print(save);",
        "let save = (0);",
        "let save = fn();",
        "let save = `template`;",
        "let save = 1+1;",
        "let save = --1;",
        "let save = vec(1 + 1, 2);",
        "let save = vec(1, 2, 3, 4, 5);",
        "let save = { ...other };",
        "let save = { [\"key\"]: 1 };",
        "let save = { a };",
        "let save = { a: 1, \"\\u0061\": 2 };",
        "let save = [{ a: 1, a: 2 }];",
        "let save = [1,,2];",
        "let save = {x: [}",
        "let save = 0",
        "let save = 0; /*/",
        "let save = 0; /* unfinished",
        "let save = \"unfinished",
        "let save = \"\\q\";",
        "let save = \"\\u12q4\";",
        "let save = \"\\udc00\";",
        "let save = \"\\ud800\\u0041\";",
        "let save = 1e8;",
        "let save = NaN;",
        // Single quotes are the language's extension, data is double-quoted only
        "let save = 'text';",
        "let save = { 'key': 1 };",
    ] {
        for failure in [
            read_data("save", text).unwrap_err(),
            to_json("save", text).unwrap_err(),
        ] {
            assert!(failure.line >= 1, "{text:?}: {failure:?}");
            assert!(failure.column >= 1, "{text:?}: {failure:?}");
            assert!(failure.length >= 1, "{text:?}: {failure:?}");
        }
    }
}

#[test]
fn the_name_is_checked_before_the_text() {
    for name in ["", "1save", "has space", "while"] {
        let error = read_data(name, "let save = 0;").unwrap_err();
        assert_eq!((error.line, error.column), (0, 0));
        assert!(from_json(name, "0").is_err());
        assert!(to_json(name, "let save = 0;").is_err());
    }
}

#[test]
fn the_duplicate_key_diagnostic_points_at_the_duplicate_token() {
    let failure = read_data("save", "let save = {\n  x: 1,\n  x: 2\n};").unwrap_err();
    assert_eq!((failure.line, failure.column, failure.length), (3, 3, 1));
    assert!(failure.message.contains("Duplicate object key 'x'."));
}

#[test]
fn nesting_is_bounded_at_64_levels() {
    let limit = format!("{}0{}", "[".repeat(64), "]".repeat(64));
    let too_deep = format!("[{limit}]");
    assert!(read_data("save", &format!("let save = {limit};")).is_ok());
    assert!(read_data("save", &format!("let save = {too_deep};")).is_err());
    assert!(to_json("save", &format!("let save = {too_deep};")).is_err());
    assert!(from_json("save", &too_deep).is_err());
    assert_eq!(
        to_json("save", &from_json("save", &limit).unwrap()).unwrap(),
        limit
    );

    let objects = format!("{}0{}", "{\"a\":".repeat(64), "}".repeat(64));
    assert!(from_json("save", &objects).is_ok());
    assert!(from_json("save", &format!("{{\"a\":{objects}}}")).is_err());
}

#[test]
fn native_range_checks_leave_the_json_bridge_exact() {
    let large = "9".repeat(100);
    let tiny = "0.000000000000000000000000000000000000000000000000001";
    for digits in [large.as_str(), tiny] {
        let hidl = format!("let save = {digits};");
        assert_eq!(to_json("save", &hidl).unwrap(), digits);
        let error = read_data("save", &hidl).unwrap_err();
        assert!(
            error.message.contains("finite HIDL runtime range"),
            "{}",
            error.message
        );
    }
    assert!(horizon_hidl::write_data("save", &Value::Number(f64::NAN)).is_err());
    assert!(from_json("save", r#"{"x":0,"\u0078":1}"#).is_err());
}

#[test]
fn leading_zeros_and_leading_dots_are_json_spelled() {
    for (hidl, json) in [
        ("0", "0"),
        ("000", "0"),
        ("007", "7"),
        ("00.5", "0.5"),
        (".5", "0.5"),
        ("-.5", "-0.5"),
        ("-007.50", "-7.50"),
        ("10", "10"),
        ("100.0", "100.0"),
    ] {
        assert_eq!(
            to_json("n", &format!("let n = {hidl};")).unwrap(),
            json,
            "{hidl}"
        );
    }
}

#[test]
fn invalid_json_says_where() {
    let at = |json: &str| -> DataError { from_json("save", json).unwrap_err() };
    for json in [
        "",
        "   ",
        "{",
        "[1,]",
        "[1 2]",
        r#"{"a":1,}"#,
        r#"{"a" 1}"#,
        r#"{'a':1}"#,
        "01",
        "+1",
        "1.",
        ".5",
        "-",
        "1e",
        "NaN",
        "Infinity",
        "tru",
        r#""\x""#,
        r#""\u12""#,
        r#""\ud800""#,
        r#""\udc00""#,
        r#""\ud800\u0041""#,
        "\"line\nbreak\"",
        "\"never closed",
        "// c\n1",
        "/* c */ 1",
        "1 2",
        "[1] x",
    ] {
        let error = at(json);
        assert!(
            error.message.starts_with("Invalid JSON data."),
            "{json:?}: {}",
            error.message
        );
        assert!(
            error.line >= 1 && error.column >= 1 && error.length >= 1,
            "{json:?}: {error:?}"
        );
    }
    // Lines and columns count characters
    let error = at("[\n  \"é\", x]");
    assert_eq!((error.line, error.column), (2, 8));
    let error = at("\u{feff}[x]");
    assert_eq!((error.line, error.column), (1, 2));
}

#[test]
fn json_values_that_are_not_containers_are_data_too() {
    assert_eq!(from_json("v", "  true ").unwrap(), "let v = true;\n");
    assert_eq!(from_json("v", "null").unwrap(), "let v = null;\n");
    assert_eq!(from_json("v", "\"a\\/b\"").unwrap(), "let v = \"a/b\";\n");
    assert_eq!(from_json("v", "\u{feff}[]").unwrap(), "let v = [];\n");
    assert_eq!(
        to_json("v", "let v = \"\\u0001\\u001f \\\\ é\";").unwrap(),
        "\"\\u0001\\u001f \\\\ é\""
    );
}

#[test]
fn utf8_as_bytes_says_where_it_stops_being_utf8() {
    assert_eq!(
        from_json_bytes("v", "\"é\"".as_bytes()).unwrap(),
        "let v = \"é\";\n"
    );
    assert_eq!(
        read_data_bytes("v", "let v = \"é\";".as_bytes()).unwrap(),
        Value::String("é".into())
    );
    assert_eq!(
        to_json_bytes("v", "let v = [1];".as_bytes()).unwrap(),
        "[1]"
    );

    let error = read_data_bytes("save", b"let save = \"a\xff\";").unwrap_err();
    assert_eq!((error.line, error.column, error.length), (1, 14, 1));
    assert!(error.message.contains("UTF-8"));
    let error = to_json_bytes("save", b"let save = 0;\n\xc3(").unwrap_err();
    assert_eq!((error.line, error.column), (2, 1));
    let error = from_json_bytes("save", b"[\"\xe2\x82\"]").unwrap_err();
    assert_eq!((error.line, error.column), (1, 3));
    // Cut short in the middle of a character
    assert!(from_json_bytes("save", &"\"é\"".as_bytes()[..2]).is_err());
}

#[test]
fn what_is_written_reads_back() {
    let sample = "Quote \" slash \\ line\n tab\t null\0 snow \u{96ea} \u{1f426}";
    let value = Value::Object(vec![
        (
            "escaped \" key".to_string(),
            Value::String(sample.to_string()),
        ),
        (
            "list".to_string(),
            Value::Array(vec![Value::Number(1.5), Value::Bool(true), Value::Null]),
        ),
    ]);
    let hidl = horizon_hidl::write_data("save", &value).unwrap();
    let json = to_json("save", &hidl).unwrap();
    let back = from_json("save", &json).unwrap();
    assert_eq!(read_data("save", &back).unwrap(), value);
    // And through the bridge twice
    assert_eq!(to_json("save", &back).unwrap(), json);
}

#[test]
fn compact_layout_keeps_short_numbers_and_flat_items_on_a_line() {
    let json = r#"{"name":"a","pos":[1,2,3],"rows":[{"x":1,"c":[1,2]},{"x":2,"deep":{"y":1}}],"tags":["a"],"empty":[],"nums":[1,2,3,4,5]}"#;
    let expected = concat!(
        "let lvl = {\n",
        "    name: \"a\",\n",
        "    pos: [1, 2, 3],\n",
        "    rows: [\n",
        "        { x: 1, c: [1, 2] },\n",
        "        {\n",
        "            x: 2,\n",
        "            deep: {\n",
        "                y: 1,\n",
        "            },\n",
        "        },\n",
        "    ],\n",
        "    tags: [\n",
        "        \"a\",\n",
        "    ],\n",
        "    empty: [],\n",
        "    nums: [\n",
        "        1,\n",
        "        2,\n",
        "        3,\n",
        "        4,\n",
        "        5,\n",
        "    ],\n",
        "};\n"
    );
    assert_eq!(from_json_compact("lvl", json).unwrap(), expected);
    parses(expected);
    // The same data either way
    assert_eq!(
        to_json("lvl", expected).unwrap(),
        to_json("lvl", &from_json("lvl", json).unwrap()).unwrap()
    );
    // An empty object is {} and a flat one in a list of one key is still on a line
    assert_eq!(
        from_json_compact("v", r#"[{},{"a":1e1}]"#).unwrap(),
        "let v = [\n    {},\n    { a: 10 },\n];\n"
    );
}

#[test]
fn a_json_value_alone_is_its_literal() {
    assert_eq!(from_json_literal(r#"{"a":1}"#).unwrap(), "{\n    a: 1,\n}");
    assert_eq!(from_json_literal("[1,2]").unwrap(), "[\n    1,\n    2,\n]");
    assert_eq!(from_json_literal("5e1").unwrap(), "50");
    assert_eq!(from_json_literal("\"q\"").unwrap(), "\"q\"");
    assert!(from_json_literal("{").is_err());
}

#[test]
fn a_typed_value_is_serialized_in_the_engine_layout_and_read_back() {
    let value = Value::Object(vec![
        ("name".to_string(), Value::String("a".into())),
        ("pos".to_string(), Value::Vector(vec![1.0, 2.0, 3.0])),
        (
            "rows".to_string(),
            Value::Array(vec![Value::Object(vec![
                ("x".to_string(), Value::Number(1.0)),
                (
                    "c".to_string(),
                    Value::Array(vec![Value::Number(1.0), Value::Number(2.5)]),
                ),
            ])]),
        ),
        ("z".to_string(), Value::Number(-0.0)),
        ("f".to_string(), Value::Number(0.5)),
        ("while".to_string(), Value::Bool(true)),
    ]);
    let compact = serialize("lvl", &value, true).unwrap();
    assert_eq!(
        compact,
        concat!(
            "let lvl = {\n",
            "    name: \"a\",\n",
            "    pos: vec(1, 2, 3),\n",
            "    rows: [\n",
            "        { x: 1, c: [1, 2.5] },\n",
            "    ],\n",
            "    z: -0,\n",
            "    f: 0.5,\n",
            "    \"while\": true,\n",
            "};\n"
        )
    );
    let expanded = serialize("lvl", &value, false).unwrap();
    assert!(expanded.contains("    pos: vec(1, 2, 3),\n"));
    assert!(
        expanded.contains(
            "            c: [\n                1,\n                2.5,\n            ],\n"
        )
    );
    for text in [&compact, &expanded] {
        parses(text);
        assert_eq!(deserialize::<Value>("lvl", text).unwrap(), value);
        assert!(deserialize::<Value>("lvl", text).is_ok());
    }
    // Signed zero keeps its sign
    let Value::Object(entries) = deserialize::<Value>("lvl", &compact).unwrap() else {
        panic!("an object")
    };
    assert!(matches!(&entries[3].1, Value::Number(n) if n.is_sign_negative()));
}

#[test]
fn serializing_refuses_what_cannot_be_read_back() {
    let object = |entries: Vec<(&str, Value)>| {
        Value::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    };
    for (what, value) in [
        ("not finite", Value::Number(f64::NAN)),
        ("infinite", Value::Array(vec![Value::Number(f64::INFINITY)])),
        ("a vector of one", Value::Vector(vec![1.0])),
        ("a vector of five", Value::Vector(vec![1.0; 5])),
        (
            "a vector that isn't finite",
            Value::Vector(vec![1.0, f32::NAN]),
        ),
        (
            "a key twice",
            object(vec![("a", Value::Null), ("a", Value::Null)]),
        ),
    ] {
        assert!(serialize("save", &value, true).is_err(), "{what}");
    }
    let mut deep = Value::Null;
    for _ in 0..64 {
        deep = Value::Array(vec![deep]);
    }
    assert!(serialize("save", &deep, false).is_ok());
    assert!(serialize("save", &Value::Array(vec![deep]), false).is_err());
    assert!(serialize("1save", &Value::Null, false).is_err());
}

#[test]
fn deserializing_reads_numbers_as_json_does_and_says_what_it_expected() {
    // Past what a C# float holds, which the native reader refuses
    let tiny = "let n = 0.000000000000000000000000000000000000000000000000001;";
    assert!(read_data("n", tiny).is_err());
    assert_eq!(deserialize::<f64>("n", tiny).unwrap(), 1e-51);
    assert_eq!(deserialize::<u8>("n", "let n = 200;").unwrap(), 200);
    assert!(deserialize::<u8>("n", "let n = 300;").is_err());
    let error = deserialize::<bool>("n", "let n = 1;").unwrap_err();
    assert!(error.message.contains("Expected bool"), "{}", error.message);
    assert_eq!(error.line, 0);
    // A mistake in the text says where
    let error = deserialize::<f64>("n", "let n = ;").unwrap_err();
    assert_eq!((error.line, error.column), (1, 9));
    assert_eq!(
        deserialize_bytes::<String>("s", "let s = \"é\";".as_bytes()).unwrap(),
        "é"
    );
    assert!(deserialize_bytes::<String>("s", b"let s = \"\xff\";").is_err());
    // Vectors stay vectors, the way ToHidl writes them
    assert_eq!(
        deserialize::<[f32; 3]>("v", "let v = vec(1, 2, 3);").unwrap(),
        [1.0, 2.0, 3.0]
    );
}
