//! Data kept as one literal declaration, `Horizon.Tests/Scripting/HidlDataTests.cs` (the parts that do not go through
//! the JSON bridge, which `json.rs` has, see `docs/coverage/hidl-compat.md`).

use horizon_hidl::{MAX_DATA_DEPTH, Runtime, Value, read_data, write_data};

#[test]
fn native_values_round_trip_and_parse_with_the_language() {
    let sample = "Quote \" slash \\ line\n tab\t null\0 snow \u{96ea} \u{1f426}";
    let value = Value::Object(vec![
        (
            "escaped \" key".to_string(),
            Value::String(sample.to_string()),
        ),
        (
            "numbers".to_string(),
            Value::Array(vec![
                Value::Number(-1.5),
                Value::Number(f64::from(f32::MIN_POSITIVE)),
                Value::Number(f64::from(f32::MAX)),
                Value::Number(-0.0),
            ]),
        ),
        ("position".to_string(), Value::Vector(vec![1.0, -2.0, 3.0])),
        ("true".to_string(), Value::Bool(false)),
        ("nil".to_string(), Value::Null),
    ]);
    let text = write_data("save", &value).unwrap();

    let mut runtime = Runtime::new();
    runtime.run(&text, |_, _| Ok(Value::Null)).unwrap();
    let parsed = read_data("save", &text).unwrap();
    let Value::Object(entries) = &parsed else {
        panic!("an object")
    };
    assert_eq!(entries[0].1, Value::String(sample.to_string()));
    assert_eq!(entries[2].1, Value::Vector(vec![1.0, -2.0, 3.0]));
    // What the language makes of the text is what the reader makes of it
    assert_eq!(runtime.get("save"), Some(parsed.clone()));
    assert_eq!(write_data("save", &parsed).unwrap(), text);

    let Value::Array(numbers) = &entries[1].1 else {
        panic!("a list")
    };
    assert_eq!(numbers[2], Value::Number(f64::from(f32::MAX)));
    let Value::Number(neg_zero) = numbers[3] else {
        panic!("a number")
    };
    assert_eq!(neg_zero, 0.0);
    assert!(neg_zero.is_sign_negative(), "negative zero lost its sign");
}

#[test]
fn accepts_comments_vector_literals_trailing_commas_and_quoted_keys() {
    let text = "\u{feff}// Saved data.\nlet save = {\n    while: -.5,\n    \"string \\u006bey\": \"new\\nline\\tcol\\\\slash\\\"quote\\0\",\n    vectors: [vec(-.25, 1,), vec(0002),],\n}; /* end */\n";
    let Value::Object(entries) = read_data("save", text).unwrap() else {
        panic!("an object")
    };
    assert_eq!(entries[0], ("while".to_string(), Value::Number(-0.5)));
    assert_eq!(entries[1].0, "string key");
    assert_eq!(
        entries[1].1,
        Value::String("new\nline\tcol\\slash\"quote\0".to_string())
    );
    let Value::Array(vectors) = &entries[2].1 else {
        panic!("a list")
    };
    assert_eq!(vectors[0], Value::Vector(vec![-0.25, 1.0]));
    assert_eq!(vectors[1], Value::Vector(vec![2.0, 2.0]));
}

#[test]
fn rejects_nonliteral_or_invalid_documents_with_a_source_range() {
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
        "let save = 1e8;",
        "let save = NaN;",
    ] {
        let error = read_data("save", text).expect_err(text);
        assert!(error.line >= 1, "{text}: {error:?}");
        assert!(error.column >= 1, "{text}: {error:?}");
        assert!(error.length >= 1, "{text}: {error:?}");
    }
}

#[test]
fn duplicate_key_diagnostic_points_at_duplicate_token() {
    let error = read_data("save", "let save = {\n  x: 1,\n  x: 2\n};").unwrap_err();
    assert_eq!((error.line, error.column, error.length), (3, 3, 1));
    assert!(
        error.message.contains("Duplicate object key 'x'"),
        "{}",
        error.message
    );
}

#[test]
fn bounds_nesting() {
    let limit = format!(
        "{}0{}",
        "[".repeat(MAX_DATA_DEPTH),
        "]".repeat(MAX_DATA_DEPTH)
    );
    let too_deep = format!("[{limit}]");
    assert!(matches!(
        read_data("save", &format!("let save = {limit};")),
        Ok(Value::Array(_))
    ));
    assert!(read_data("save", &format!("let save = {too_deep};")).is_err());

    let mut value = Value::Number(0.0);
    for _ in 0..MAX_DATA_DEPTH {
        value = Value::Array(vec![value]);
    }
    assert!(write_data("save", &value).is_ok());
    assert!(write_data("save", &Value::Array(vec![value])).is_err());
}

#[test]
fn range_checks_keep_the_runtime_numbers_finite() {
    let large = "9".repeat(100);
    let tiny = "0.000000000000000000000000000000000000000000000000001";
    for digits in [large.as_str(), tiny] {
        let error = read_data("save", &format!("let save = {digits};")).unwrap_err();
        assert!(error.line >= 1);
    }
    assert!(write_data("save", &Value::Number(f64::NAN)).is_err());
    assert!(write_data("save", &Value::Number(f64::INFINITY)).is_err());
    assert!(write_data("not a name", &Value::Null).is_err());
}
