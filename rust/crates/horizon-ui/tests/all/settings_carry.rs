//! Settings taken along to another computer: what goes, what stays, and what would change where they arrive.
use horizon_hidl::Value;
use horizon_ui::settings::{MemorySource, SettingKind, SettingsPage, UiSetting};

fn word(said: &str) -> Value {
    Value::String(said.to_owned())
}

fn page(fonts: &[&str]) -> SettingsPage {
    let row = |key: &str, title: &str, kind| UiSetting::new(key, title, kind, "What it does.").group("Looks · Size");
    let settings = vec![
        row("scale", "UI Scale", SettingKind::Number).range(0.75, 2.0).shown(100.0, "%"),
        row("font", "Font", SettingKind::Choice).choices(fonts.iter().copied()),
        row("wraps", "Word Wrap", SettingKind::Flag),
        row("leaves_out", "Files Exclude", SettingKind::List),
        row("folder", "Data Folder", SettingKind::Text).stays_here(),
        row("password", "Key", SettingKind::Secret),
    ];
    let defaults = vec![
        ("scale".to_owned(), Value::Number(1.0)),
        ("font".to_owned(), word("inter")),
        ("wraps".to_owned(), Value::Bool(false)),
        ("leaves_out".to_owned(), Value::Array(Vec::new().into())),
        ("folder".to_owned(), word("")),
        ("password".to_owned(), word("")),
    ];
    SettingsPage::new().with_source(MemorySource::new("editor", settings, defaults))
}

#[test]
fn what_was_changed_goes_along_and_nothing_secret_does() {
    let mut from = page(&["inter", "comic"]);
    for (key, value) in [("wraps", Value::Bool(true)), ("font", word("comic")), ("scale", Value::Number(1.25)), ("folder", word("D:/me")), ("password", word("hush"))] {
        assert!(from.enter(key, value), "{key}");
    }
    let taken = from.values_to_take_along();
    let keys: Vec<_> = taken.iter().map(|(section, key, _)| format!("{section}.{key}")).collect();
    assert_eq!(keys, ["editor.scale", "editor.font", "editor.wraps"], "in the order of the page");

    let mut values: Vec<_> = taken.into_iter().map(|(_, key, value)| (key, value)).collect();
    // From a file that somebody wrote.
    values.extend([("folder".to_owned(), word("D:/you")), ("password".to_owned(), word("x")), ("nobody_has_this".to_owned(), Value::Bool(true))]);
    let mut to = page(&["inter"]);
    assert!(to.enter("wraps", Value::Bool(true)));
    to.take_events();
    let found = to.changes_by(&values);
    let says: Vec<_> = found.changes.iter().map(|change| format!("{}: {}, then {}", change.title, change.was, change.becomes)).collect();
    assert_eq!(says, ["UI Scale: 100 %, then 125 %"], "one is the same already");
    assert_eq!(found.not_here, ["Font"], "it isn't installed there");
    assert!(to.take_events().is_empty() && !to.is_modified("scale"), "nothing was changed by looking");
}

#[test]
fn an_empty_list_and_an_empty_text_are_said_too() {
    let to = page(&["inter"]);
    let found = to.changes_by(&[("leaves_out".to_owned(), Value::Array(vec![word("**/target"), word("*.log")].into()))]);
    assert_eq!((found.changes[0].was.as_str(), found.changes[0].becomes.as_str()), ("none", "**/target, *.log"));
}
