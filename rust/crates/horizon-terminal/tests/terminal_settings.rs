//! Terminal settings schema, defaults, theme-match resolution, and `.hor` file persistence:
//! the C# `TerminalSettings` contract from `TerminalHostTests`.
//!
//! File/HIDL tests are gated on `hidl` and use real scratch files under `CARGO_TARGET_TMPDIR`.

use horizon_terminal::settings::{
    DEFAULT_CURSOR_GLIDE, DEFAULT_THEMES, KEYS, NameSet, Platform, SettingKind, TerminalSettings,
    described, is_key, shown_shortcut, zoom_help,
};

#[test]
fn every_setting_key_matches_its_description_and_has_help() {
    let win_info = described(Platform::WINDOWS);
    let linux_info = described(Platform::LINUX);
    let mac_info = described(Platform::MACOS);

    let win_keys: Vec<&str> = win_info.iter().map(|i| i.key).collect();
    assert_eq!(win_keys, KEYS);
    assert_eq!(linux_info.len(), KEYS.len());
    assert_eq!(mac_info.len(), KEYS.len());

    for info in &win_info {
        assert!(is_key(info.key), "is_key false for {}", info.key);
        assert!(!info.help.trim().is_empty(), "empty help for {}", info.key);
        assert!(!info.default.is_empty(), "empty default for {}", info.key);
        if info.key == "wsl" {
            assert!(info.windows_only);
        } else {
            assert!(!info.windows_only);
        }
        if info.kind == SettingKind::Choice {
            assert!(info.choices.as_ref().is_some_and(|c| !c.is_empty()));
        }
    }
    assert!(!is_key("not_a_setting"));
}

#[test]
fn defaults_and_platform_zoom_help_match_csharp() {
    let win = TerminalSettings::new(Platform::WINDOWS);
    assert!(win.wsl);
    assert_eq!(win.theme(None), "horizon");
    assert_eq!(win.text_scale, 0.16);
    assert_eq!(win.scale, 1.0);
    assert_eq!(win.scrollback, 5000);
    // It takes twelve columns from the shell, so it is there only for somebody who wants it.
    assert!(!win.minimap);
    assert!(win.animations);
    assert_eq!(win.animation_time, 0.16);
    assert_eq!(win.cursor_glide, DEFAULT_CURSOR_GLIDE);
    assert_eq!(win.font, "hack");
    assert!(win.close_on_exit);
    assert!(win.history);
    assert_eq!(win.history_size, 1000);
    assert!(win.restore_sessions);
    assert!(win.shell_integration);
    assert!(!win.clipboard_write);
    assert_eq!(win.start_in, "workspace");
    assert!(win.highlight_line);
    assert!(win.completion);
    assert!(!win.highlight_output);
    assert!(!win.copy_on_select);
    assert!(!win.right_click_paste);
    assert!(win.multi_line_paste_warning);
    assert_eq!(win.bell, "flash");
    assert_eq!(win.quake_key, "");
    assert!(win.plain_profiles.is_empty());
    assert!(!win.completion_tools.is_empty());

    let linux = TerminalSettings::new(Platform::LINUX);
    assert!(!linux.wsl);

    let mac_help = zoom_help(true);
    assert!(mac_help.contains("⇧⌘="), "{mac_help}");
    assert!(mac_help.contains("⇧⌘-"), "{mac_help}");
    assert!(!mac_help.contains("Ctrl+"), "{mac_help}");

    let non_mac_help = zoom_help(false);
    assert!(non_mac_help.contains("Ctrl+Shift+="), "{non_mac_help}");
    assert!(non_mac_help.contains("Ctrl+Shift+-"), "{non_mac_help}");

    assert_eq!(shown_shortcut("Ctrl+K Ctrl+S", true), "⌘K ⌘S");
    assert_eq!(shown_shortcut("Ctrl+Shift++", true), "⇧⌘+");
    assert_eq!(shown_shortcut("Ctrl+Shift+T", false), "Ctrl+Shift+T");
}

#[test]
fn matching_theme_resolves_live_palette_and_tracks_changes() {
    let mut settings = TerminalSettings::with_theme_defaults(Platform::LINUX, "solstice", true);
    assert_eq!(settings.theme_choice(), "match");
    assert_eq!(settings.usual_theme(), "solstice");
    assert_eq!(settings.theme(None), "solstice");
    assert_eq!(settings.theme(Some("")), "solstice");
    assert_eq!(settings.theme(Some("match")), "solstice");
    assert_eq!(settings.theme(Some("midnight")), "midnight");

    assert!(settings.matched_palette_changed(Some("midnight")));
    assert!(!settings.matched_palette_changed(Some("midnight")));
    assert!(settings.matched_palette_changed(Some("dark")));
    assert!(settings.matched_palette_changed(None));

    settings.set_theme_choice("light");
    assert_eq!(settings.theme(Some("dark")), "light");
    assert_eq!(settings.theme_choice(), "light");

    let themes: Vec<String> = DEFAULT_THEMES.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        TerminalSettings::theme_choices(&themes, true)[0],
        "match"
    );
    assert_eq!(
        TerminalSettings::theme_choices(&themes, false),
        themes
    );

    let theme_info = described(Platform::LINUX)
        .into_iter()
        .find(|i| i.key == "theme")
        .unwrap();
    assert!(
        theme_info
            .choices_now(&themes, true)
            .unwrap()
            .contains(&"match".to_owned())
    );
    assert!(
        !theme_info
            .choices_now(&themes, false)
            .unwrap()
            .contains(&"match".to_owned())
    );
}

#[test]
fn name_set_deduplicates_ascii_case_insensitively_and_orders() {
    let mut set = NameSet::from_names(["PwSh", "bash", "PWSH", "cmd"]);
    assert_eq!(set.len(), 3);
    assert!(set.contains("pwsh"));
    assert!(set.contains("BASH"));
    assert!(!set.insert("Bash"));
    assert_eq!(set.ordered(), ["bash", "cmd", "PwSh"]);
    assert!(set.remove("CMD"));
    assert!(!set.contains("cmd"));
}

#[cfg(feature = "hidl")]
mod hidl_settings {
    use std::path::PathBuf;

    use horizon_hidl::Value;
    use horizon_terminal::settings::{
        Platform, TERMINAL_SECTION, TerminalSettings, described, own_help, read_settings_text,
        section_of,
    };

    fn scratch(name: &str) -> PathBuf {
        let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("terminal-settings");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    fn read_disk(path: &std::path::Path) -> Result<Option<String>, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    #[test]
    fn a_matching_terminal_saves_and_reloads_match_choice() {
        let file = scratch("match-theme.hor");
        let _ = std::fs::remove_file(&file);
        std::fs::write(&file, "let settings = { theme: \"match\" };").unwrap();

        let mut settings = TerminalSettings::new(Platform::LINUX);
        settings.reload(|| read_disk(&file)).unwrap();
        assert_eq!(settings.theme(None), "horizon");
        assert_eq!(settings.theme(Some("midnight")), "midnight");
        assert_eq!(settings.get("theme"), Some(Value::String("match".to_owned())));

        let written = settings.write_file(Platform::LINUX, &[]);
        let parsed = read_settings_text(&written).unwrap();
        let term = section_of(&parsed, TERMINAL_SECTION);
        assert_eq!(
            term.iter().find(|(k, _)| k == "theme").map(|(_, v)| v),
            Some(&Value::String("match".to_owned()))
        );
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn settings_keep_unknown_keys_and_write_them_back() {
        let file = scratch("unknown-keys.hor");
        std::fs::write(
            &file,
            "let settings = { theme: \"slate\", my_plugin_colour: \"teal\", count: 3 };",
        )
        .unwrap();

        let mut settings = TerminalSettings::new(Platform::WINDOWS);
        settings.reload(|| read_disk(&file)).unwrap();
        assert_eq!(settings.theme(None), "slate");
        assert_eq!(
            settings.get("my_plugin_colour"),
            Some(Value::String("teal".to_owned()))
        );
        assert_eq!(settings.get("count"), Some(Value::Number(3.0)));

        let written = settings.write_file(Platform::WINDOWS, &[]);
        assert!(written.contains("#define dusk"));
        std::fs::write(&file, &written).unwrap();

        let mut again = TerminalSettings::new(Platform::WINDOWS);
        again.reload(|| read_disk(&file)).unwrap();
        assert_eq!(
            again.get("my_plugin_colour"),
            Some(Value::String("teal".to_owned()))
        );
        assert_eq!(again.get("count"), Some(Value::Number(3.0)));
        assert_eq!(again.theme(None), "slate");
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn every_setting_is_described_and_written_per_platform() {
        let settings = TerminalSettings::new(Platform::WINDOWS);
        for info in described(Platform::WINDOWS) {
            assert!(settings.get(info.key).is_some(), "missing {}", info.key);
            assert!(!info.help.trim().is_empty(), "empty help {}", info.key);
            assert_eq!(
                own_help(TERMINAL_SECTION, info.key, Platform::WINDOWS).as_deref(),
                Some(info.help.as_str())
            );
        }
        assert_eq!(own_help("editor", "theme", Platform::WINDOWS), None);

        let win_written = settings.write_file(Platform::WINDOWS, &[]);
        let win_section = section_of(&read_settings_text(&win_written).unwrap(), TERMINAL_SECTION);
        let mut win_keys: Vec<&str> = win_section.iter().map(|(k, _)| k.as_str()).collect();
        win_keys.sort_unstable();
        let mut expected_win: Vec<&str> = described(Platform::WINDOWS)
            .into_iter()
            .map(|i| i.key)
            .collect();
        expected_win.sort_unstable();
        assert_eq!(win_keys, expected_win);

        let non_win_written = settings.write_file(Platform::LINUX, &[]);
        let non_win_section =
            section_of(&read_settings_text(&non_win_written).unwrap(), TERMINAL_SECTION);
        let non_win_keys: Vec<&str> = non_win_section.iter().map(|(k, _)| k.as_str()).collect();
        assert!(!non_win_keys.contains(&"wsl"));
        assert!(!non_win_written.contains("WSL distributions"));

        // Deserializing wsl still works on non-Windows and never lands in extra
        let mut s = TerminalSettings::new(Platform::LINUX);
        s.read_text("let settings = { wsl: true };").unwrap();
        assert!(s.wsl);
        s.read_text("let settings = { wsl: false };").unwrap();
        assert!(!s.wsl);
        assert!(s.extra().is_empty());
    }

    #[test]
    fn partial_reread_takes_change_keeps_rest_and_rejects_broken_file() {
        let file = scratch("partial-reread.hor");
        let _ = std::fs::remove_file(&file);

        let mut settings = TerminalSettings::new(Platform::LINUX);
        // Missing file leaves defaults intact and returns Ok
        settings.reload(|| read_disk(&file)).unwrap();
        assert_eq!(settings.theme(None), "horizon");

        settings.set_theme_choice("light");
        settings.text_scale = 0.2;
        std::fs::write(&file, settings.write_file(Platform::LINUX, &[])).unwrap();

        std::fs::write(&file, "let settings = { theme: \"midnight\" };").unwrap();
        settings.reload(|| read_disk(&file)).unwrap();
        assert_eq!(settings.theme(None), "midnight");
        assert!((settings.text_scale - 0.2).abs() < 0.001);

        // Sectioned file preserves editor section when rewriting
        std::fs::write(
            &file,
            "#define dusk\nlet settings = {\n    editor: { tab_size: 4 },\n    terminal: { bell: \"sound\" },\n};\n",
        )
        .unwrap();
        let existing = read_settings_text(&std::fs::read_to_string(&file).unwrap()).unwrap();
        settings.reload(|| read_disk(&file)).unwrap();
        assert_eq!(settings.bell, "sound");
        assert_eq!(settings.theme(None), "midnight");
        let composed = settings.write_file(Platform::LINUX, &existing);
        assert!(composed.contains("tab_size: 4"), "{composed}");
        assert!(composed.contains("bell: \"sound\""), "{composed}");

        // Invalid bell value is ignored
        assert!(settings.set("bell", Value::String("alarm".to_owned())));
        assert_eq!(settings.bell, "sound");
        assert!(!settings.set("not_a_real_key", Value::Bool(true)));

        // Broken file returns Err and keeps prior values
        std::fs::write(&file, "nonsense {{{").unwrap();
        assert!(settings.reload(|| read_disk(&file)).is_err());
        assert_eq!(settings.theme(None), "midnight");
        assert_eq!(settings.bell, "sound");

        // Clamping on out-of-range numbers
        settings
            .read_text("let settings = { text_scale: 99, scrollback: -5, history_size: 2 };")
            .unwrap();
        assert_eq!(settings.text_scale, 0.6);
        assert_eq!(settings.scrollback, 0);
        assert_eq!(settings.history_size, 10);

        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn unwrapped_and_loose_section_files_are_handled() {
        let mut settings = TerminalSettings::new(Platform::LINUX);
        settings.read_text("terminal: { theme: \"sunset\" }").unwrap();
        assert_eq!(settings.theme(None), "sunset");

        settings
            .read_text("let terminal = { font: \"fira\" };")
            .unwrap();
        assert_eq!(settings.font, "fira");
        assert_eq!(settings.theme(None), "sunset");
    }

    #[test]
    fn a_settings_file_is_data_and_what_would_have_to_run_is_named_with_its_line() {
        let mut settings = TerminalSettings::new(Platform::WINDOWS);
        settings.read_text("let settings = { terminal: { theme: \"sunset\" } };").unwrap();
        for (text, line, column) in [
            ("let settings = {\n    terminal: {\n        theme: \"slate\",\n        scale: twice(1),\n    },\n};", 4, 16),
            ("let settings = {\n    terminal: { theme: \"slate\", scale: 1 + 1 },\n};", 2, 40),
            ("let settings = { terminal: { theme: \"slate\" } };\nif (true) { settings.terminal.scale = 2; }", 2, 1),
            ("let settings = {\n    terminal: { theme: \"slate\", more: func() { return 1; } },\n};", 2, 39),
        ] {
            let wrong = settings.read_text(text).unwrap_err();
            assert_eq!((wrong.line, wrong.column), (line, column), "{wrong}");
            assert_eq!(settings.theme(None), "sunset", "nothing of the file is taken");
        }
        // The list of plugins that the terminal had once is no mistake
        settings
            .read_text("#define dusk\nlet settings = { terminal: { theme: \"slate\", disabled_plugins: [\"git\"] } };")
            .unwrap();
        assert_eq!(settings.theme(None), "slate");
    }
}
