//! Whole `.hor` files written with `HidlDocument`/`HidlObject` and Rust structs kept in them with `hidl_data!`/`hidl_enum!`,
//! `Horizon.Tests/Scripting/HIDLSerializerTests.cs`.

use std::collections::{BTreeMap, BTreeSet};

use horizon_hidl::{
    FromHidl, FunctionValue, HidlDocument, HidlObject, Runtime, ToHidl, Value, hidl_data,
    hidl_enum, snake_case, write_styled,
};

fn host(_: &str, _: &[Value]) -> Result<Value, String> {
    Ok(Value::Null)
}

fn eval_name(text: &str, name: &str) -> Value {
    let mut runtime = Runtime::new();
    let (success, message) = runtime.evaluate(text, host);
    assert!(success, "{message}");
    runtime.get(name).unwrap()
}

#[derive(Debug, Default, PartialEq, Eq)]
enum Mood {
    #[default]
    Calm,
    VeryAngry,
}
hidl_enum!(Mood { Calm, VeryAngry });

#[derive(Debug, PartialEq)]
struct Inner {
    width: i32,
}
impl Default for Inner {
    fn default() -> Self {
        Self { width: 10 }
    }
}
hidl_data!(Inner { width });

#[derive(Debug, PartialEq)]
struct Options {
    text_scale: f32,
    theme: String,
    animations: bool,
    feeling: Mood,
    size: [f32; 2],
    recent: Vec<String>,
    off: BTreeSet<String>,
    zoom: BTreeMap<String, f32>,
    window: Inner,
    is_dark: bool,
    secret: String,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            text_scale: 0.14,
            theme: "slate".into(),
            animations: true,
            feeling: Mood::Calm,
            size: [1600.0, 900.0],
            recent: Vec::new(),
            off: BTreeSet::new(),
            zoom: BTreeMap::new(),
            window: Inner::default(),
            is_dark: false,
            secret: "never written".into(),
        }
    }
}
hidl_data!(Options {
    text_scale => "How big the text is.",
    theme,
    animations,
    feeling,
    size,
    recent,
    off,
    zoom,
    window,
    is_dark as "dark",
});

#[test]
fn a_document_writes_its_comments_defines_and_commented_keys_and_reads_back() {
    let text = HidlDocument::new()
        .comment("The first line.\nThe second.")
        .define("dusk", None)
        .define("version", Some("2"))
        .declare(
            "settings",
            HidlObject::new()
                .add_noted("theme", "horizon", "Which theme.")
                .add(
                    "inner",
                    HidlObject::new().add_noted("x", 1.0f32, "A number."),
                )
                .add(
                    "rows",
                    vec![
                        HidlObject::new().add("a", true),
                        HidlObject::new().add("b", false),
                    ],
                )
                .note("example: 1,"),
            None,
        )
        .write()
        .unwrap();

    assert!(
        text.starts_with(
            "// The first line.\n// The second.\n#define dusk\n#define version 2\n\nlet settings = {\n    // Which theme.\n    theme: \"horizon\","
        ),
        "{text}"
    );
    assert!(
        text.contains("        // A number.\n        x: 1,\n    },\n"),
        "{text}"
    );
    assert!(
        text.contains("        {\n            b: false,\n        },\n    ],\n"),
        "{text}"
    );
    assert!(text.contains("    // example: 1,\n}"), "{text}");

    let read = eval_name(&text, "settings");
    assert_eq!(read.get("theme"), Some(&Value::String("horizon".into())));
    assert_eq!(
        read.get("rows").and_then(Value::as_array).map(<[_]>::len),
        Some(2)
    );
    assert!(read.get("example").is_none());
}

#[test]
fn trailing_commas_are_only_for_what_goes_over_lines_and_read_back_the_same() {
    let source = "let thing = { name: \"jab\", hits: [1, 2], frames: [{ at: vec(1, 2) }, { at: vec(3, 4) }], inner: { deep: { x: 1 } }, none: {} };";
    let value = eval_name(source, "thing");

    let plain = write_styled(&value, false).unwrap();
    let trailing = write_styled(&value, true).unwrap();
    assert!(!plain.contains(",\n}"), "{plain}");
    assert!(trailing.contains("hits: [1, 2],"), "{trailing}");
    assert!(trailing.contains("none: {},\n}"), "{trailing}");
    assert!(
        trailing.contains("            x: 1,\n        },\n    },\n"),
        "{trailing}"
    );

    let reparsed = eval_name(&format!("let thing = {trailing};"), "thing");
    assert_eq!(write_styled(&reparsed, true).unwrap(), trailing);
    assert_eq!(write_styled(&reparsed, false).unwrap(), plain);
}

#[test]
fn an_object_goes_out_as_snake_case_with_its_comments_and_comes_back_the_same() {
    let mut options = Options {
        text_scale: 0.2,
        theme: "dark".into(),
        feeling: Mood::VeryAngry,
        size: [800.0, 600.0],
        is_dark: true,
        ..Options::default()
    };
    options.recent = vec!["a.hor".into(), "b.hor".into()];
    options.off.insert("rules".into());
    options.zoom.insert("code".into(), 1.5);
    options.window.width = 42;

    let text = HidlDocument::new()
        .comment("Options.")
        .declare("options", options.to_item().unwrap(), None)
        .write()
        .unwrap();
    assert!(
        text.contains("    // How big the text is.\n    text_scale: 0.2,"),
        "{text}"
    );
    assert!(text.contains("feeling: \"very_angry\""), "{text}");
    assert!(text.contains("dark: true"), "{text}");
    assert!(!text.contains("secret"), "{text}");

    let mut back = Options::default();
    assert!(back.populate(&eval_name(&text, "options")));
    assert!((back.text_scale - 0.2).abs() < 1e-3);
    assert_eq!(back.theme, "dark");
    assert_eq!(back.feeling, Mood::VeryAngry);
    assert_eq!(back.size, [800.0, 600.0]);
    assert_eq!(back.recent, vec!["a.hor", "b.hor"]);
    assert!(back.off.contains("rules"));
    assert!((back.zoom["code"] - 1.5).abs() < 1e-3);
    assert_eq!(back.window.width, 42);
    assert!(back.is_dark);
    assert_eq!(back.secret, "never written");
}

#[test]
fn what_a_file_doesnt_say_is_left_as_it_was() {
    let mut options = Options {
        theme: "kept".into(),
        ..Options::default()
    };
    assert!(options.populate(&eval_name("let options = { text_scale: 0.3 };", "options")));
    assert!((options.text_scale - 0.3).abs() < 1e-3);
    assert_eq!(options.theme, "kept");
}

#[test]
fn names_go_into_snake_case() {
    for (name, expected) in [
        ("TextScale", "text_scale"),
        ("HTMLParser", "html_parser"),
        ("Size2D", "size2_d"),
        ("theme", "theme"),
    ] {
        assert_eq!(snake_case(name), expected, "{name}");
    }
}

#[test]
fn write_styled_omits_functions_in_short_lists() {
    let func = Value::Function(FunctionValue {
        name: Some("cb".into()),
        params: vec![],
        body: vec![],
        defaults: vec![],
        handle: None,
    });
    assert_eq!(
        write_styled(&Value::Array(vec![Value::Number(1.0), func.clone()]), false).as_deref(),
        Some("[1]")
    );
    assert_eq!(
        write_styled(&Value::Array(vec![func]), false).as_deref(),
        Some("[]")
    );
}
