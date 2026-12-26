//! Files of data such as `keys.hor` and `settings.hor`, which are read and never run.

use horizon_hidl::{HidlDocument, HidlObject, Unit, Value, read_declarations, read_some_declarations, run_with_host};
use std::path::{Path, PathBuf};

fn keys(text: &str) -> Vec<(String, Value)> {
    let mut declared = read_declarations("keys", text).unwrap_or_else(|wrong| panic!("{wrong:?} in {text}"));
    assert_eq!((declared.len(), declared[0].0.as_str()), (1, "keys"), "{text}");
    let Some((_, Value::Object(keys))) = declared.pop() else { panic!("an object in {text}") };
    keys
}

#[test]
fn a_file_of_data_reads_with_every_kind_of_value() {
    let text = "// Mine.\n#define dusk\n\nlet keys = {\n    \"a b\": \"x\\n\", list: [1, -2.5, [true, null]], at: (1, 2.5), old: vec(1, 2, 3),\n    \
                inner: { angle: 90deg, empty: {} },\n};\n";
    let expected = [
        ("a b", Value::String("x\n".into())),
        (
            "list",
            Value::Array(vec![
                Value::Number(1.0),
                Value::Number(-2.5),
                Value::Array(vec![Value::Bool(true), Value::Null]),
            ]),
        ),
        ("at", Value::Vector(vec![1.0, 2.5])),
        ("old", Value::Vector(vec![1.0, 2.0, 3.0])),
        (
            "inner",
            Value::Object(vec![
                ("angle".into(), Value::Measure(90.0, Unit::Degrees)),
                ("empty".into(), Value::Object(vec![])),
            ]),
        ),
    ];
    let expected: Vec<_> = expected.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
    for text in [text.to_owned(), format!("\u{feff}{text}"), text.replace('\n', "\r\n")] {
        assert_eq!(keys(&text), expected);
    }
    // Parts beside each other, and nothing at all. Who reads the file says whether that is enough.
    let parts = read_declarations("settings", "let editor = { size: 2 };\nlet other = 3;\n").unwrap();
    assert_eq!(parts[1], ("other".into(), Value::Number(3.0)));
    assert_eq!(read_declarations("keys", "// Nothing.\n"), Ok(vec![]));
}

#[test]
fn what_is_no_data_names_its_line_and_nothing_runs() {
    for (wrong, line, column, place) in [
        ("let keys = {\n    a: \"F1\",\n    b: key(\"F2\"),\n};", 3, 8, "key(\"F2\")"),
        ("let keys = {\n    a: \"F1\" + \"F2\",\n};", 2, 8, "\"F1\" + \"F2\""),
        ("let keys = {\n    a: func() { return 1; },\n};", 2, 8, "func"),
        ("let keys = {};\nif (true) { keys.a = \"F1\"; }\n", 2, 1, "if (true) { keys.a = \"F1\"; }"),
        ("let keys = {};\nwhile (true) {}\n", 2, 1, "while (true) {}"),
        ("let keys = {};\nhost_call();\n", 2, 1, "host_call()"),
        ("let key = \"F1\";\nlet keys = { a: key };\n", 1, 5, "key"),
        ("let keys = {\n    a: \"é\", b: F1,\n};", 2, 16, "F1"),
        ("let keys = {\n    a: 1,\n    a: 2,\n};", 3, 5, "a"),
        ("let keys = [1, 2];", 1, 12, "[1, 2]"),
        ("let keys = { at: (1, 2, 3, 4, 5) };", 1, 18, "(1, 2, 3, 4, 5)"),
    ] {
        let told = read_declarations("keys", wrong).expect_err(wrong);
        let told_line: Vec<char> = wrong.lines().nth(told.line - 1).unwrap_or_default().chars().collect();
        let underlined: String = told_line.iter().skip(told.column - 1).take(told.length).collect();
        assert_eq!((told.line, told.column, underlined.trim_end_matches(';')), (line, column, place), "{told:?}");
        assert!(!told.message.is_empty());
    }
    // The parser of data knows no functions, so it stops in front of one.
    assert_eq!(read_declarations("keys", "let keys = {\n    a: func() { return 1; },\n};").expect_err("a function").line, 2);
    for broken in ["let keys = {\n    a: \"F1\",\n", "let keys = ;", "nonsense {{{", "let keys = { a: 'F1' };", "include(\"a.hor\");"] {
        assert!(read_declarations("keys", broken).expect_err(broken).line > 0);
    }
}

/// Who starts with a file that has a mistake loses only the entry it is in.
#[test]
fn a_mistake_costs_its_own_entry_and_no_other() {
    let some = |text: &str| {
        let (declared, wrong) = read_some_declarations("keys", text);
        let keys = declared.into_iter().find(|(name, _)| name == "keys").map(|(_, value)| value);
        (keys, wrong.map(|wrong| (wrong.line, wrong.column)))
    };
    let object = |entries: &[(&str, Value)]| {
        Some(Value::Object(entries.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()))
    };
    let (one, two) = (Value::Number(1.0), Value::Number(2.0));
    let usual = object(&[("a", one.clone()), ("b", two.clone())]);
    // Without a mistake it is the same as reading all of it.
    assert_eq!(some("let keys = { a: 1, b: 2 };"), (usual.clone(), None));
    for (text, place) in [
        // The later one of two counts, as it did when such a file still ran.
        ("let keys = {\n    a: 9,\n    b: 2,\n    a: 1,\n};", (4, 5)),
        ("let keys = {\n    a: 1,\n    c: key(6),\n    b: 2,\n};", (3, 8)),
        ("let keys = {\n    a: 1,\n    c: [1, F2],\n    b: 2,\n};", (3, 12)),
        ("let keys = { a: 1, b: 2 };\nhost_call();\n", (2, 1)),
    ] {
        assert_eq!(some(text), (usual.clone(), Some(place)), "{text}");
    }
    // Two objects of one name are put together, and nothing of either is lost.
    let inner = object(&[("x", one.clone()), ("y", two.clone())]).expect("one");
    let (keys, wrong) = some("let keys = {\n    a: { x: 9, y: 2 },\n    a: { x: 1 },\n};");
    assert_eq!((keys, wrong), (object(&[("a", inner)]), Some((3, 5))));
    // Behind a comma that is missing nothing is taken, and a file that can't be made out has nothing.
    let (keys, wrong) = some("let keys = {\n    a: 1,\n    b 2,\n    c: 3,\n};");
    assert_eq!(keys, object(&[("a", one)]));
    assert_eq!(wrong.map(|(line, _)| line), Some(3));
    let (keys, wrong) = some("let keys = ;");
    assert!(keys.is_none() && wrong.is_some());
}

/// Whatever Hex has written can be read again, and it is the same as when such a file still ran.
#[test]
fn what_the_writer_writes_reads_as_it_did_when_it_ran() {
    let every: String = (0..0x250).chain(0x1f600..0x1f610).filter_map(char::from_u32).collect();
    let words = [
        "let", "func", "if", "match", "entity", "component", "scene", "state", "on", "in", "is", "as", "async", "await", "type", "enum", "default",
        "true", "null", "vec", "keys", "go to file", "a.b", "0", "", "é", "C:\\Users\\me", "\\u0041",
    ];
    let mut written = HidlObject::new().add("every", every.as_str());
    for (at, word) in words.into_iter().enumerate() {
        written = written.add(word, at as f64 / 8.0);
    }
    for number in [0.0, -1.0, 1e-7, 123_456_789.125, 1e15, 1e21, f64::from(f32::MAX), f64::from(0.1_f32)] {
        written = written.add(&format!("n{number}"), number);
    }
    let text = HidlDocument::new().comment("Mine.").define("dusk", None).declare("keys", written, None).write().unwrap();
    let ran = run_with_host(&text, |name, _| Err(name.to_owned())).unwrap();
    let ran = ran.into_iter().find(|(name, _)| name == "keys").map(|(_, value)| value);
    assert_eq!(Some(Value::Object(keys(&text))), ran);
}

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let skipped = ["target", "obj", "bin", "node_modules", ".git"].iter().any(|skipped| name == *skipped);
        if path.is_dir() && !skipped {
            files(&path, found);
        } else if path.extension().is_some_and(|end| end == "hor") {
            found.push(path);
        }
    }
}

/// The skins, themes and keys of this repository say the same whether they are run or read.
#[test]
fn the_files_of_the_repository_read_as_they_run() {
    let mut found = Vec::new();
    files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.."), &mut found);
    let mut same = Vec::new();
    for path in &found {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let first = text.lines().find_map(|line| line.strip_prefix("let ")).and_then(|rest| rest.split_once(" = {"));
        let Some((name, _)) = first else { continue };
        let Ok(read) = read_declarations(name, &text) else { continue };
        let ran = run_with_host(&text, |name, _| Err(name.to_owned()));
        let ran = ran.unwrap_or_else(|wrong| panic!("{} reads and doesn't run, {wrong}", path.display()));
        for (name, value) in read {
            let ran = ran.iter().find(|(declared, _)| *declared == name).map(|(_, value)| value);
            assert_eq!(ran, Some(&value), "{name} in {}", path.display());
        }
        same.push(path);
    }
    let keys = same.iter().any(|path| path.ends_with("Horizon.Terminal/Assets/terminal/keys.hor"));
    assert!(keys && same.len() > 10, "{same:?}");
}
