//! The terminal command registry and its keys: the C# `TerminalCommands` and `TerminalShortcut` as
//! `TerminalHostTests` and the hosting tests use them.
//!
//! The tests that read or write keys files need the HIDL runtime (`hidl` feature); the registry and the shortcuts do not.

use std::cell::Cell;
use std::rc::Rc;

use horizon_terminal::commands::{
    CommandOwner, KeyPress, Shortcut, ShortcutKey, TerminalCommands,
};
use horizon_terminal::{Key, Modifiers};

fn press(key: ShortcutKey, control: bool, shift: bool, alt: bool) -> KeyPress {
    let mut modifiers = Modifiers::NONE;
    if control {
        modifiers = modifiers.union(Modifiers::CONTROL);
    }
    if shift {
        modifiers = modifiers.union(Modifiers::SHIFT);
    }
    if alt {
        modifiers = modifiers.union(Modifiers::ALT);
    }
    KeyPress::new(key, modifiers)
}

fn pc() -> TerminalCommands {
    TerminalCommands::with_primary_is_command(false)
}

// ----- Shortcuts -------------------------------------------------------------------------------------------------------

#[test]
fn a_plus_can_be_the_key() {
    assert_eq!(Shortcut::tidy("Ctrl+Shift++").as_deref(), Some("Ctrl+Shift+="));
    assert_eq!(Shortcut::tidy("Ctrl++").as_deref(), Some("Ctrl+="));
    assert_eq!(Shortcut::tidy("++").as_deref(), Some("="));
    assert!(Shortcut::key_names().any(|name| name == "PgUp"));
}

#[test]
fn a_bare_plus_or_a_plus_with_nothing_is_not_a_shortcut() {
    for text in ["+", "Ctrl+", "", " ", "Ctrl+Shift", "Ctrl+Shift+Plus"] {
        assert_eq!(Shortcut::parse(text), None, "{text:?}");
    }
}

#[test]
fn a_shortcut_reads_whatever_the_order_and_case_and_writes_the_menu_way() {
    let read = Shortcut::parse("shift+ctrl+alt+t").unwrap();
    assert_eq!(
        read,
        Shortcut {
            key: ShortcutKey::Char('T'),
            control: true,
            shift: true,
            alt: true
        }
    );
    assert_eq!(read.to_string(), "Ctrl+Shift+Alt+T");
    for (written, tidy) in [
        ("ctrl+PgDn", "Ctrl+PgDn"),
        ("Control+Shift+t", "Ctrl+Shift+T"),
        ("cmd+k", "Ctrl+K"),
        ("Command+K", "Ctrl+K"),
        (" Alt + F4 ", "Alt+F4"),
        ("alt+shift+f12", "Shift+Alt+F12"),
        ("Ctrl+1", "Ctrl+1"),
        ("esc", "Esc"),
        ("DEL", "Del"),
        ("Ctrl+Shift+Backspace", "Ctrl+Shift+Backspace"),
        ("ctrl+space", "Ctrl+Space"),
        ("Ctrl+insert", "Ctrl+Insert"),
        ("Alt+Left", "Alt+Left"),
        ("ctrl+,", "Ctrl+,"),
        ("Ctrl+\\", "Ctrl+\\"),
        ("Ctrl+`", "Ctrl+`"),
        ("Ctrl+'", "Ctrl+'"),
        ("Ctrl+[", "Ctrl+["),
        ("Ctrl+-", "Ctrl+-"),
    ] {
        assert_eq!(Shortcut::tidy(written).as_deref(), Some(tidy), "{written}");
    }
}

#[test]
fn what_the_menus_write_reads_back_for_every_key_name() {
    for name in Shortcut::key_names() {
        let written = format!("Ctrl+Shift+Alt+{name}");
        let read = Shortcut::parse(&written).unwrap_or_else(|| panic!("{written} reads"));
        assert_eq!(read.to_string(), written);
        assert_eq!(Shortcut::parse(&read.to_string()), Some(read));
    }
}

#[test]
fn long_names_of_the_c_sharp_key_enum_are_read_and_written_short() {
    for (written, tidy) in [
        ("Delete", "Del"),
        ("Escape", "Esc"),
        ("PageUp", "PgUp"),
        ("PageDown", "PgDn"),
        ("Minus", "-"),
        ("Equal", "="),
        ("Slash", "/"),
        ("BackSlash", "\\"),
        ("LeftBracket", "["),
        ("RightBracket", "]"),
        ("Comma", ","),
        ("Period", "."),
        ("Semicolon", ";"),
        ("Apostrophe", "'"),
        ("GraveAccent", "`"),
        ("Number7", "7"),
        ("F24", "F24"),
    ] {
        assert_eq!(Shortcut::tidy(written).as_deref(), Some(tidy), "{written}");
    }
}

#[test]
fn text_that_names_no_key_or_two_keys_is_no_shortcut() {
    for text in [
        "Ctrl+Nonsense",
        "Ctrl+T+Y",
        "Ctrl+F0",
        "Ctrl+F25",
        "Ctrl+F01",
        "Ctrl+F+1",
        "Ctrl+Number10",
        "Ctrl+12",
        "Ctrl+Keypad1",
        "Ctrl+CapsLock",
        "Ctrl+é",
        "Ctrl+Ⅷ",
        "Ctrl+٣",
    ] {
        assert_eq!(Shortcut::parse(text), None, "{text:?}");
    }
}

#[test]
fn a_press_is_a_shortcut_only_when_held_exactly_so() {
    let new_tab = Shortcut::parse("Ctrl+Shift+T").unwrap();
    let t = ShortcutKey::Char('T');
    assert!(new_tab.matches(press(t, true, true, false), false));
    assert!(!new_tab.matches(press(t, true, false, false), false));
    assert!(!new_tab.matches(press(t, false, true, false), false));
    assert!(!new_tab.matches(press(t, true, true, true), false));
    assert!(!new_tab.matches(press(ShortcutKey::Char('Y'), true, true, false), false));
    // Super is nothing to a shortcut off a Mac
    let with_super = KeyPress::new(
        t,
        Modifiers::CONTROL
            .union(Modifiers::SHIFT)
            .union(Modifiers::SUPER),
    );
    assert!(new_tab.matches(with_super, false));

    let bare = Shortcut::parse("F5").unwrap();
    assert!(bare.matches(press(ShortcutKey::F(5), false, false, false), false));
    assert!(!bare.matches(press(ShortcutKey::F(5), true, false, false), false));
}

#[test]
fn on_a_mac_ctrl_in_a_shortcut_is_command_and_a_real_control_is_the_shells() {
    let shortcut = Shortcut::parse("Ctrl+T").unwrap();
    let t = ShortcutKey::Char('T');
    let command = KeyPress::new(t, Modifiers::SUPER);
    let control = KeyPress::new(t, Modifiers::CONTROL);
    let both = KeyPress::new(t, Modifiers::SUPER.union(Modifiers::CONTROL));
    assert!(shortcut.matches(command, true));
    assert!(!shortcut.matches(control, true));
    assert!(!shortcut.matches(both, true));
    assert!(!shortcut.matches(command, false));
    assert!(shortcut.matches(control, false));
    // And a shortcut with no Ctrl is not Command either
    let plain = Shortcut::parse("F5").unwrap();
    assert!(!plain.matches(KeyPress::new(ShortcutKey::F(5), Modifiers::SUPER), true));
    assert!(plain.matches(KeyPress::new(ShortcutKey::F(5), Modifiers::NONE), true));
    // Control held with nothing else cannot be a shortcut on a Mac
    assert!(!plain.matches(KeyPress::new(ShortcutKey::F(5), Modifiers::CONTROL), true));
}

#[test]
fn terminal_input_keys_become_shortcut_keys() {
    let t = ShortcutKey::Char('T');
    assert_eq!(ShortcutKey::from_input(Key::Char('t')), Some(t));
    assert_eq!(ShortcutKey::from_input(Key::Char('T')), Some(t));
    assert_eq!(ShortcutKey::from_input(Key::Char(' ')), Some(ShortcutKey::Space));
    assert_eq!(ShortcutKey::from_input(Key::Char('7')), Some(ShortcutKey::Char('7')));
    assert_eq!(ShortcutKey::from_input(Key::Char(',')), Some(ShortcutKey::Char(',')));
    // The plus a Shift+= types is the = key a keys file writes Ctrl+Shift++ for
    assert_eq!(ShortcutKey::from_input(Key::Char('+')), Some(ShortcutKey::Char('=')));
    assert_eq!(ShortcutKey::from_input(Key::Char('é')), None);
    assert_eq!(ShortcutKey::from_input(Key::Char('\u{7f}')), None);
    assert_eq!(ShortcutKey::from_input(Key::F(12)), Some(ShortcutKey::F(12)));
    assert_eq!(ShortcutKey::from_input(Key::F(0)), None);
    assert_eq!(ShortcutKey::from_input(Key::F(25)), None);
    assert_eq!(ShortcutKey::from_input(Key::PageUp), Some(ShortcutKey::PageUp));

    for key in [
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
        Key::Insert,
        Key::Delete,
        Key::Backspace,
        Key::Tab,
        Key::Enter,
        Key::Escape,
        Key::F(1),
        Key::F(24),
        Key::Char('a'),
        Key::Char('0'),
        Key::Char(' '),
        Key::Char('='),
        Key::Char('`'),
    ] {
        let shortcut = ShortcutKey::from_input(key).expect("a shortcut key");
        assert_eq!(shortcut.to_input(), key, "{key:?} through {shortcut}");
    }
}

#[test]
fn a_press_made_of_terminal_input_finds_the_command_the_plus_text_names() {
    let mut commands = pc();
    commands.register("zoom_in", "Zoom in", || {}, "Ctrl+Shift++", None);
    let typed = KeyPress::from_input(
        Key::Char('+'),
        Modifiers::CONTROL.union(Modifiers::SHIFT),
    )
    .unwrap();
    assert_eq!(commands.match_press(typed).map(|c| c.name()), Some("zoom_in"));
    assert!(KeyPress::from_input(Key::Char('é'), Modifiers::NONE).is_none());
}

// ----- Registry --------------------------------------------------------------------------------------------------------

#[test]
fn a_press_finds_its_command_and_an_owner_takes_its_commands_away() {
    let mut commands = pc();
    let plugin = CommandOwner(7);
    let ran = Rc::new(Cell::new(0));
    let counter = ran.clone();
    commands.register(
        "one",
        "One",
        move || counter.set(counter.get() + 1),
        "Ctrl+Shift+1",
        Some(plugin),
    );
    commands.register("two", "Two", || {}, "Ctrl+Shift+2", None);

    let one = press(ShortcutKey::Char('1'), true, true, false);
    assert_eq!(commands.match_press(one).map(|c| c.name()), Some("one"));
    assert!(
        commands
            .match_press(press(ShortcutKey::Char('1'), true, false, false))
            .is_none()
    );

    commands.find_mut("one").unwrap().run();
    assert_eq!(ran.get(), 1);

    commands.unregister(plugin);
    assert!(!commands.contains("one"));
    assert!(commands.contains("two"));
    assert!(commands.match_press(one).is_none());
    assert_eq!(commands.count(), 1);
}

#[test]
fn dispatch_runs_only_the_command_the_press_is() {
    let mut commands = pc();
    let log = Rc::new(std::cell::RefCell::new(Vec::<&'static str>::new()));
    for (name, key) in [("a", "Ctrl+Shift+A"), ("b", "Ctrl+Shift+B"), ("none", "")] {
        let log = log.clone();
        commands.register(name, name, move || log.borrow_mut().push(name), key, None);
    }
    let b = press(ShortcutKey::Char('B'), true, true, false);
    assert_eq!(commands.dispatch(b), Some("b"));
    assert_eq!(commands.dispatch(b), Some("b"));
    assert_eq!(
        commands.dispatch(press(ShortcutKey::Char('C'), true, true, false)),
        None
    );
    assert_eq!(*log.borrow(), ["b", "b"]);
    assert!(commands.run("a"));
    assert!(commands.run("NONE"));
    assert!(!commands.run("missing"));
    assert_eq!(*log.borrow(), ["b", "b", "a", "none"]);
}

#[test]
fn two_commands_on_one_key_the_first_registered_wins() {
    let mut commands = pc();
    commands.register("first", "", || {}, "F2", None);
    commands.register("second", "", || {}, "F2", None);
    let f2 = press(ShortcutKey::F(2), false, false, false);
    assert_eq!(commands.match_press(f2).map(|c| c.name()), Some("first"));
    commands.remove("first");
    assert_eq!(commands.match_press(f2).map(|c| c.name()), Some("second"));
}

#[test]
fn names_are_ids_compared_without_regard_to_case_and_registering_again_replaces_in_the_order() {
    let mut commands = pc();
    commands.register("New_Tab", "New tab", || {}, "Ctrl+Shift+T", None);
    commands.register("quit", "Quit", || {}, "", None);
    assert!(commands.contains("new_tab"));
    assert_eq!(commands.find("NEW_TAB").map(|c| c.title()), Some("New tab"));
    assert_eq!(commands.key_of("new_tab"), "Ctrl+Shift+T");
    assert_eq!(commands.key_of("missing"), "");

    commands.register("new_tab", "Open a tab", || {}, "Ctrl+Shift+N", Some(CommandOwner(1)));
    let listed: Vec<_> = commands.all().iter().map(|c| (c.name(), c.title())).collect();
    assert_eq!(listed, [("quit", "Quit"), ("new_tab", "Open a tab")]);
    assert_eq!(commands.key_of("New_Tab"), "Ctrl+Shift+N");
    assert_eq!(commands.find("new_tab").unwrap().owner(), Some(CommandOwner(1)));
    assert_eq!(commands.count(), 2);
}

#[test]
fn a_command_can_be_retitled_and_given_something_else_to_do() {
    let mut commands = pc();
    let ran = Rc::new(Cell::new(0));
    commands.register("go", "Go", || {}, "", None);
    let counter = ran.clone();
    let go = commands.find_mut("go").unwrap();
    go.set_title("Go on");
    go.set_run(move || counter.set(counter.get() + 10));
    assert!(commands.run("go"));
    assert_eq!(ran.get(), 10);
    assert_eq!(commands.find("go").unwrap().title(), "Go on");
}

#[test]
fn a_bad_key_is_said_and_leaves_the_command_on_none_or_where_it_was() {
    let mut commands = pc();
    commands.register("x", "X", || {}, "Ctrl+Shift+K", None);
    assert_eq!(commands.key_of("x"), "Ctrl+Shift+K");
    assert!(!commands.find_mut("x").unwrap().bind("Ctrl+Nonsense"));
    assert_eq!(commands.key_of("x"), "Ctrl+Shift+K");
    assert!(commands.find("x").unwrap().shortcut().is_some());
    assert!(commands.find_mut("x").unwrap().bind(""));
    assert_eq!(commands.key_of("x"), "");
    assert!(commands.find("x").unwrap().shortcut().is_none());
    assert!(commands.take_problems().is_empty());

    commands.register("y", "Y", || {}, "Nonsense", None);
    assert_eq!(commands.key_of("y"), "");
    assert_eq!(
        commands.take_problems(),
        ["y: no key called Nonsense, they're written like Ctrl+Shift+K"]
    );
    assert!(commands.take_problems().is_empty());
}

#[test]
fn what_a_key_is_written_as_is_what_the_menus_write() {
    let mut commands = pc();
    commands.register("a", "", || {}, "shift+control+t", None);
    assert_eq!(commands.key_of("a"), "Ctrl+Shift+T");
    assert_eq!(
        commands.find("a").unwrap().shortcut(),
        Shortcut::parse("Ctrl+Shift+T")
    );
}

#[test]
fn the_registry_says_when_something_changed() {
    let mut commands = pc();
    let seen = Rc::new(Cell::new(0));
    let counter = seen.clone();
    commands.set_on_changed(move || counter.set(counter.get() + 1));
    let start = commands.generation();
    commands.register("a", "", || {}, "", Some(CommandOwner(1)));
    commands.register("b", "", || {}, "", None);
    assert_eq!((seen.get(), commands.generation() - start), (2, 2));
    commands.unregister(CommandOwner(99));
    assert_eq!(seen.get(), 2, "no commands of that owner, nothing changed");
    commands.unregister(CommandOwner(1));
    assert_eq!(seen.get(), 3);
    assert!(!commands.remove("a"));
    assert!(commands.remove("B"));
    assert_eq!(seen.get(), 4);
    assert_eq!(commands.count(), 0);
}

#[test]
fn a_registry_starts_for_the_platform_it_was_built_for() {
    assert_eq!(
        TerminalCommands::new().primary_is_command(),
        cfg!(target_os = "macos")
    );
    let mut commands = TerminalCommands::with_primary_is_command(true);
    commands.register("t", "", || {}, "Ctrl+T", None);
    let command_t = KeyPress::new(ShortcutKey::Char('T'), Modifiers::SUPER);
    let control_t = KeyPress::new(ShortcutKey::Char('T'), Modifiers::CONTROL);
    assert_eq!(commands.match_press(command_t).map(|c| c.name()), Some("t"));
    assert!(commands.match_press(control_t).is_none());
    commands.set_primary_is_command(false);
    assert!(commands.match_press(command_t).is_none());
    assert_eq!(commands.match_press(control_t).map(|c| c.name()), Some("t"));
}

// ----- Keys files ------------------------------------------------------------------------------------------------------

#[cfg(feature = "hidl")]
mod keys_files {
    use super::*;

    const NEW_TAB_AND_NO_SPLIT: &str = "let keys = { new_tab: \"Ctrl+T\", split_right: \"\" };";

    #[test]
    fn a_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered() {
        let mut commands = pc();
        commands.register("split_right", "Split right", || {}, "Ctrl+Shift+D", None);
        commands.load_keys_texts([("keys.hor", Some(NEW_TAB_AND_NO_SPLIT))]);
        commands.register("new_tab", "New tab", || {}, "Ctrl+Shift+T", None);

        assert_eq!(commands.key_of("new_tab"), "Ctrl+T");
        assert_eq!(commands.key_of("split_right"), "");
        assert!(commands.take_problems().is_empty());
        // A name is found in a file without regard to case, whatever case the command is registered with
        commands.register("NEW_TAB", "New tab", || {}, "F9", None);
        assert_eq!(commands.key_of("new_tab"), "Ctrl+T");
        // And the key it asked for is only what no file said
        commands.register("quit", "Quit", || {}, "Ctrl+Q", None);
        assert_eq!(commands.key_of("quit"), "Ctrl+Q");
    }

    #[test]
    fn a_later_keys_file_goes_over_an_earlier_one_and_a_missing_one_is_skipped() {
        let mut commands = pc();
        commands.register("palette", "Palette", || {}, "", None);
        commands.register("copy", "Copy", || {}, "", None);
        commands.load_keys_texts([
            (
                "a.hor",
                Some("let keys = { palette: \"Ctrl+Shift+P\", copy: \"Ctrl+Shift+C\" };"),
            ),
            ("b.hor", Some("let keys = { palette: \"F1\" };")),
            ("missing.hor", None),
        ]);
        assert_eq!(commands.key_of("palette"), "F1");
        assert_eq!(commands.key_of("copy"), "Ctrl+Shift+C");
        assert!(commands.take_problems().is_empty());
        assert_eq!(
            commands.bound(),
            [
                ("palette".to_owned(), "F1".to_owned()),
                ("copy".to_owned(), "Ctrl+Shift+C".to_owned())
            ]
        );
    }

    #[test]
    fn reading_again_forgets_what_the_earlier_reading_said_but_keeps_where_the_commands_are() {
        let mut commands = pc();
        commands.register("a", "", || {}, "F1", None);
        commands.register("b", "", || {}, "F2", None);
        commands.load_keys_texts([("k.hor", Some("let keys = { a: \"F5\", b: \"F6\" };"))]);
        assert_eq!((commands.key_of("a"), commands.key_of("b")), ("F5", "F6"));
        // Nothing says b any more, so a command registered later asks for what it likes, and b stays where it was put
        commands.load_keys_texts([("k.hor", Some("let keys = { a: \"F7\" };"))]);
        assert_eq!((commands.key_of("a"), commands.key_of("b")), ("F7", "F6"));
        assert_eq!(commands.bound_key("b"), None);
        commands.register("b", "", || {}, "F2", None);
        assert_eq!(commands.key_of("b"), "F2");
    }

    #[test]
    fn a_file_that_does_not_read_is_said_and_skipped_and_the_rest_still_apply() {
        let mut commands = pc();
        commands.register("a", "", || {}, "F1", None);
        commands.register("b", "", || {}, "F2", None);
        commands.load_keys_texts([
            ("good.hor", Some("let keys = { a: \"F5\" };")),
            ("broken.hor", Some("nonsense {{{")),
            ("none.hor", Some("let other = 1;")),
            ("list.hor", Some("let keys = [1, 2];")),
            ("last.hor", Some("let keys = { b: \"Ctrl+Nonsense\", c: 4, d: \"F9\" };")),
        ]);
        assert_eq!(commands.key_of("a"), "F5");
        assert_eq!(commands.key_of("b"), "F2", "a key that is none stays where it was");
        let problems = commands.take_problems();
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].starts_with("broken.hor didn't read, "), "{}", problems[0]);
        assert_eq!(
            problems[1],
            "none.hor didn't read, it has to declare an object called 'keys'"
        );
        assert!(
            problems[2].starts_with("list.hor didn't read, ") && problems[2].ends_with("(line 1, column 12)"),
            "{}",
            problems[2]
        );
        assert_eq!(problems[3], "last.hor: no key called Ctrl+Nonsense for b");
        // A key said for a command that comes later is still waiting for it, and so is one that isn't a key
        assert_eq!(commands.bound_key("d"), Some("F9"));
        assert_eq!(commands.bound_key("c"), None, "a number is not a key");
        commands.register("d", "", || {}, "F1", None);
        assert_eq!(commands.key_of("d"), "F9");
    }

    #[test]
    fn a_keys_file_that_is_a_dusk_file_reads_and_one_that_calls_the_host_does_not() {
        let mut commands = pc();
        commands.register("a", "", || {}, "", None);
        commands.load_keys_texts([(
            "k.hor",
            Some("// mine\n#define dusk\nlet keys = { a: \"F3\" };"),
        )]);
        assert_eq!(commands.key_of("a"), "F3");
        commands.load_keys_texts([("k.hor", Some("let keys = { a: \"F4\" }; host_call();"))]);
        assert_eq!(commands.take_problems().len(), 1);
        // A mistake costs nobody the keys that can be read, so they count
        assert_eq!(commands.key_of("a"), "F4");
    }

    #[test]
    fn a_keys_file_is_data_and_what_would_have_to_run_is_named_with_its_line() {
        let mut commands = pc();
        commands.register("a", "", || {}, "F1", None);
        commands.register("b", "", || {}, "F2", None);
        // What can be read counts, since a mistake in one line may not cost anybody the keys in the others
        for (text, place) in [
            ("#define dusk\nlet keys = {\n    a: \"F5\",\n    b: key(6),\n};", "(line 4, column 8)"),
            ("let keys = {\n    b: \"F\" + \"6\",\n    a: \"F5\",\n};", "(line 2, column 8)"),
            ("let keys = { a: \"F5\" };\nif (true) { keys.b = \"F6\"; }", "(line 2, column 1)"),
            ("let keys = {\n    a: \"F9\",\n    a: \"F5\",\n};", "(line 3, column 5)"),
        ] {
            commands.load_keys_texts([("k.hor", Some("let keys = { a: \"F1\", b: \"F2\" };"))]);
            commands.load_keys_texts([("k.hor", Some(text))]);
            let problems = commands.take_problems();
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].starts_with("k.hor: ") && problems[0].contains(place), "{problems:?}");
            assert_eq!(commands.key_of("a"), "F5", "{text}");
            assert_eq!(commands.key_of("b"), "F2", "{text}");
        }
        // Names that nobody knows are passed over, files of users may still have those of a plugin
        commands.load_keys_texts([("k.hor", Some("let keys = { tui_git: \"F7\", a: \"F5\" };"))]);
        assert_eq!(commands.take_problems(), Vec::<String>::new());
        assert_eq!(commands.key_of("a"), "F5");
    }

    #[test]
    fn a_keys_file_is_written_so_that_it_reads_back() {
        let text =
            TerminalCommands::write_keys([("new_tab", "Ctrl+Shift+T"), ("quit", "")], "about\nthe file")
                .unwrap();
        assert_eq!(
            TerminalCommands::read_keys_text(&text).unwrap(),
            [
                ("new_tab".to_owned(), "Ctrl+Shift+T".to_owned()),
                ("quit".to_owned(), String::new())
            ]
        );
        assert!(text.replace("\r\n", "\n").starts_with("// about\n// the file"));
        // Written the way a file says it
        assert!(text.contains("let keys = {"), "{text}");
        assert!(text.contains("new_tab: \"Ctrl+Shift+T\""), "{text}");
        assert!(text.contains("quit: \"\""), "{text}");
    }

    #[test]
    fn a_keys_file_is_written_in_the_order_given_and_the_same_every_time() {
        let entries = [("zoom", "Ctrl+="), ("alpha", "F1"), ("mid", ""), ("beta", "Alt+B")];
        let first = TerminalCommands::write_keys(entries, "x").unwrap();
        assert_eq!(first, TerminalCommands::write_keys(entries, "x").unwrap());
        let names: Vec<_> = TerminalCommands::read_keys_text(&first)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names, ["zoom", "alpha", "mid", "beta"]);
        // A name written twice is one key, in the place it was last said
        let twice = TerminalCommands::write_keys([("a", "F1"), ("b", "F2"), ("a", "F3")], "x").unwrap();
        assert_eq!(
            TerminalCommands::read_keys_text(&twice).unwrap(),
            [
                ("b".to_owned(), "F2".to_owned()),
                ("a".to_owned(), "F3".to_owned())
            ]
        );
    }

    #[test]
    fn names_and_keys_that_need_quoting_read_back() {
        let entries = [("not a name", "Ctrl+\\"), ("quote", "Ctrl+'"), ("tick", "Ctrl+`")];
        let text = TerminalCommands::write_keys(entries, "").unwrap();
        let read = TerminalCommands::read_keys_text(&text).unwrap();
        let again: Vec<(&str, &str)> = read.iter().map(|(n, k)| (n.as_str(), k.as_str())).collect();
        assert_eq!(again, entries);
    }

    #[test]
    fn every_command_exports_and_reads_back_to_where_it_is() {
        let mut commands = pc();
        commands.register("new_tab", "New tab", || {}, "ctrl+shift+t", None);
        commands.register("quit", "Quit", || {}, "", None);
        commands.register("zoom_in", "Zoom in", || {}, "Ctrl+Shift++", None);
        commands.register("close", "Close", || {}, "Ctrl+W", None);
        let text = commands.export_keys("Keys.\nEdit freely.").unwrap();
        assert_eq!(text, commands.export_keys("Keys.\nEdit freely.").unwrap());
        assert_eq!(
            TerminalCommands::read_keys_text(&text).unwrap(),
            [
                ("new_tab".to_owned(), "Ctrl+Shift+T".to_owned()),
                ("quit".to_owned(), String::new()),
                ("zoom_in".to_owned(), "Ctrl+Shift+=".to_owned()),
                ("close".to_owned(), "Ctrl+W".to_owned()),
            ]
        );

        // Put somewhere else, and the exported file puts it all back
        let mut other = pc();
        for name in ["new_tab", "quit", "zoom_in", "close"] {
            other.register(name, "", || {}, "F12", None);
        }
        other.load_keys_texts([("exported.hor", Some(text.as_str()))]);
        for name in ["new_tab", "quit", "zoom_in", "close"] {
            assert_eq!(other.key_of(name), commands.key_of(name), "{name}");
        }
        assert!(other.take_problems().is_empty());
    }

    #[test]
    fn loading_keys_tells_whoever_listens_that_the_keys_moved() {
        let mut commands = pc();
        let before = commands.generation();
        commands.load_keys_texts([("k.hor", Some("let keys = {};"))]);
        assert_eq!(commands.generation(), before + 1);
    }

    #[test]
    fn problems_reach_a_listener_as_they_happen() {
        let mut commands = pc();
        let heard = Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let sink = heard.clone();
        commands.set_on_problem(move |message| sink.borrow_mut().push(message.to_owned()));
        commands.load_keys_texts([("bad.hor", Some("let keys = ;"))]);
        assert_eq!(heard.borrow().len(), 1);
        assert!(heard.borrow()[0].starts_with("bad.hor didn't read, "));
        assert_eq!(commands.take_problems().len(), 1);
    }

    #[test]
    fn keys_files_on_disk_are_read_in_the_order_named_and_a_missing_or_unreadable_one_is_said_or_skipped() {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("terminal-commands-keys");
        std::fs::create_dir_all(&dir).unwrap();
        let (first, second, binary, missing) = (
            dir.join("a.hor"),
            dir.join("b.hor"),
            dir.join("binary.hor"),
            dir.join("missing.hor"),
        );
        std::fs::write(&first, "let keys = { palette: \"Ctrl+Shift+P\", copy: \"Ctrl+Shift+C\" };").unwrap();
        std::fs::write(&second, "let keys = { palette: \"F1\" };").unwrap();
        std::fs::write(&binary, [0xff_u8, 0xfe, 0x00]).unwrap();
        let _ = std::fs::remove_file(&missing);

        let mut commands = pc();
        commands.register("palette", "Palette", || {}, "", None);
        commands.register("copy", "Copy", || {}, "", None);
        commands.load_keys(&[&first, &second, &missing]);
        assert_eq!(commands.key_of("palette"), "F1");
        assert_eq!(commands.key_of("copy"), "Ctrl+Shift+C");
        assert!(commands.take_problems().is_empty());

        commands.load_keys(&[&first, &binary, &dir]);
        assert_eq!(commands.key_of("palette"), "Ctrl+Shift+P");
        assert_eq!(
            commands.take_problems(),
            ["binary.hor didn't read, it is not UTF-8 text"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(not(feature = "hidl"))]
mod without_hidl {
    use super::*;

    #[test]
    fn keys_files_say_why_they_cannot_be_read_and_the_registry_goes_on() {
        let mut commands = pc();
        commands.register("a", "", || {}, "F1", None);
        commands.load_keys_texts([("k.hor", Some("let keys = { a: \"F2\" };"))]);
        assert_eq!(commands.key_of("a"), "F1");
        let problems = commands.take_problems();
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("k.hor didn't read, keys files are HIDL"));
        assert!(TerminalCommands::write_keys([("a", "F1")], "x").is_err());
        assert!(commands.export_keys("x").is_err());
    }
}
