//! The terminal plugin host running a plugin of its own, with the terminal panes it drives: tabs and panes of real
//! `TerminalWidget`s, the commands with the keys they are on, the settings in a file, and the plugin read again when its
//! file or the keys file is saved.
//!
//! Nothing here starts a shell, a process or a window, reaches the network or reads anything of the user's: the plugin
//! is the text below, written into a folder of its own that this program makes under the system's temporary folder and
//! removes when it is done, and it is loaded because this program says so and not because it is in a folder. What is
//! printed is what an application would show: the route (the tabs), the status of the pane with the keyboard, and the
//! actions with their key hints.
//!
//! ```text
//! cargo run -p horizon-ui --example terminal_plugins --features terminal-hidl
//! ```

#[cfg(not(feature = "terminal-hidl"))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "terminal_plugins needs the `terminal-hidl` feature of horizon-ui, the host of the terminal plugins:\n  cargo run -p horizon-ui --example terminal_plugins --features terminal-hidl"
    );
    std::process::ExitCode::from(2)
}

#[cfg(feature = "terminal-hidl")]
fn main() -> std::process::ExitCode {
    sample::run()
}

#[cfg(feature = "terminal-hidl")]
mod sample {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::rc::Rc;

    use horizon_hidl::Value;
    use horizon_terminal::Modifiers;
    use horizon_terminal::commands::{KeyPress, Shortcut};
    use horizon_terminal::hidl::{HostError, TerminalHostOptions};
    use horizon_terminal::profiles::{ProfileSet, TerminalProfile};
    use horizon_ui::settings::{FileSectionSource, SettingKind, UiSetting};
    use horizon_ui::terminal_widget::TerminalWidget;
    use horizon_ui::terminal_widget::plugin_host::{
        SettingsBridge, TerminalHostServices, TerminalPluginHost,
    };

    /// The plugin: what it is, a hook, and two commands, each on a key a keys file may move.
    const PLUGIN: &str = r#"let plugin = {
    name: "Sample",
    description: "Says hello into the pane with the keyboard and tells what the terminal has open.",
    version: "1",
    author: "Horizon"
}

func on_start(terminal) {
    terminal.say("Sample started in " + terminal.host)
}

terminal.command("sample_hello", "Sample: type a greeting", func(t) {
    t.send("echo hello from " + t.host)
}, "Ctrl+Shift+H")

terminal.command("sample_status", "Sample: say what is open", func(t) {
    t.say(t.tabs().count + " tab(s), this one is " + t.title())
}, "Ctrl+Shift+J")
"#;

    /// The same plugin saved again with a different greeting and one more command.
    fn plugin_again() -> String {
        PLUGIN.replace("echo hello from ", "echo hello again from ")
            + "\nterminal.command(\"sample_new_tab\", \"Sample: open a tab\", func(t) { t.new_tab() }, \"Ctrl+Shift+K\")\n"
    }

    /// What this program does for a plugin that asks for something of the application: it prints it.
    struct Services {
        said: Rc<RefCell<Vec<String>>>,
    }

    impl TerminalHostServices for Services {
        fn new_pane(
            &mut self,
            profile: Option<&TerminalProfile>,
            _folder: Option<&str>,
        ) -> Result<TerminalWidget, HostError> {
            // A pane with the terminal in it and no shell behind it: what is typed into it waits to be read
            let _ = profile;
            Ok(TerminalWidget::new(60, 8))
        }

        fn say(&mut self, text: &str) -> Result<(), HostError> {
            self.said.borrow_mut().push(text.to_owned());
            println!("  [status bar] {text}");
            Ok(())
        }

        fn notify(&mut self, text: &str, error: bool) -> Result<(), HostError> {
            println!("  [{}] {text}", if error { "error card" } else { "card" });
            Ok(())
        }

        fn open_file(&mut self, path: &Path, line: usize) -> Result<(), HostError> {
            println!("  [editor] {} at line {line}", path.display());
            Ok(())
        }
    }

    fn settings(file: &Path) -> SettingsBridge {
        let list = UiSetting::new(
            "disabled_plugins",
            "Plugins that are off",
            SettingKind::List,
            "The plugins of the user's that are switched off, by the name of their folder.",
        );
        let text = UiSetting::new(
            "profile",
            "Shell",
            SettingKind::Text,
            "The shell a new tab opens.",
        );
        SettingsBridge::over(FileSectionSource::new(
            Some(file.to_path_buf()),
            "terminal",
            vec![list, text],
            vec![
                ("disabled_plugins".to_owned(), Value::Array(Vec::new())),
                ("profile".to_owned(), Value::String("sample".to_owned())),
            ],
        ))
    }

    /// The route, the status of the pane that has the keyboard, and the actions with their keys.
    fn show(host: &TerminalPluginHost, heading: &str) {
        println!("\n== {heading}");
        let tabs = host.tabs();
        let route: Vec<String> = tabs
            .tabs()
            .iter()
            .enumerate()
            .map(|(at, tab)| {
                let open = tabs.current_index() == Some(at);
                format!(
                    "{}{} ({} pane{})",
                    if open { "*" } else { " " },
                    tab.title(),
                    tab.splits().pane_count(),
                    if tab.splits().pane_count() == 1 {
                        ""
                    } else {
                        "s"
                    }
                )
            })
            .collect();
        println!("route:   {}", route.join("  |  "));
        if let Some(pane) = tabs.current().and_then(|tab| tab.splits().active_pane()) {
            let source = pane.source();
            println!(
                "pane:    {}x{}, {}",
                source.columns(),
                source.rows(),
                if pane.ended_with().is_none() {
                    "running"
                } else {
                    "ended"
                }
            );
        }
        let plugins: Vec<String> = host
            .core()
            .plugins()
            .iter()
            .map(|p| {
                format!(
                    "{} ({}{})",
                    p.name(),
                    if p.enabled() { "on" } else { "off" },
                    p.failed().map(|why| format!(", {why}")).unwrap_or_default()
                )
            })
            .collect();
        println!(
            "plugins: {}",
            if plugins.is_empty() {
                "none".to_owned()
            } else {
                plugins.join(", ")
            }
        );
        println!("actions:");
        for command in host
            .core()
            .commands()
            .all()
            .iter()
            .filter(|c| c.owner().is_some())
        {
            let key = if command.key().is_empty() {
                "(no key)"
            } else {
                command.key()
            };
            println!("  {key:<14} {:<16} {}", command.name(), command.title());
        }
    }

    /// Presses the key an action is on, as the application's key handling would, and lets the frame run what it asked.
    fn press(host: &mut TerminalPluginHost, written: &str) {
        let Some(shortcut) = Shortcut::parse(written) else {
            println!("press {written}: not a key");
            return;
        };
        let mut modifiers = Modifiers::NONE;
        for (held, bit) in [
            (shortcut.control, Modifiers::CONTROL),
            (shortcut.shift, Modifiers::SHIFT),
            (shortcut.alt, Modifiers::ALT),
        ] {
            if held {
                modifiers = modifiers.union(bit);
            }
        }
        let press = KeyPress::new(shortcut.key, modifiers);
        let ran = host
            .core_mut()
            .commands_mut()
            .dispatch(press)
            .map(str::to_owned);
        host.update(0.016);
        match ran {
            Some(name) => println!("press {written}: ran {name}"),
            None => println!("press {written}: no action is on that key"),
        }
        if let Some(pane) = host
            .tabs_mut()
            .current_mut()
            .and_then(|tab| tab.splits_mut().active_pane_mut())
        {
            let typed = pane.take_input();
            if !typed.is_empty() {
                println!(
                    "  typed into the pane: {:?}",
                    String::from_utf8_lossy(&typed)
                );
            }
        }
    }

    fn settle(host: &mut TerminalPluginHost, what: &str) {
        // The frame the application runs: the file watcher looks, and a burst that has been quiet long enough is taken in
        for _ in 0..3 {
            host.update(0.2);
        }
        for taken in host.take_reloaded() {
            println!(
                "  {what}: took in settings={} keys={} plugins={:?}",
                taken.settings, taken.keys, taken.plugins
            );
        }
    }

    pub fn run() -> ExitCode {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("horizon-terminal-plugins-{}", std::process::id()));
        let result = go(&dir);
        // Only the folder this program made is removed
        std::fs::remove_dir_all(&dir).ok();
        match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(why) => {
                eprintln!("terminal_plugins: {why}");
                ExitCode::FAILURE
            }
        }
    }

    fn go(dir: &Path) -> Result<(), String> {
        let plugins = dir.join("plugins");
        let folder = plugins.join("sample");
        let (keys, settings_file) = (dir.join("keys.hor"), dir.join("settings.hor"));
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("{} can't be made, {e}", folder.display()))?;
        std::fs::write(folder.join("plugin.hor"), PLUGIN).map_err(|e| e.to_string())?;
        std::fs::write(
            &keys,
            "let keys = { sample_status: \"Ctrl+Shift+S\", sample_hello: \"Ctrl+Shift+H\" };",
        )
        .map_err(|e| e.to_string())?;

        let options = TerminalHostOptions {
            name: "terminal_plugins".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            settings_file: Some(settings_file.clone()),
            keys_file: Some(keys.clone()),
            keys_files: vec![keys.clone()],
            plugin_folders: vec![(plugins.clone(), false)],
            open_roots: vec![dir.to_path_buf()],
            ..TerminalHostOptions::default()
        };
        let mut profiles = ProfileSet::new();
        profiles.add(TerminalProfile::new("Sample", "sample").with_id("sample"));
        let said = Rc::new(RefCell::new(Vec::new()));
        let mut host = TerminalPluginHost::new(
            options,
            settings(&settings_file),
            profiles,
            Box::new(Services {
                said: Rc::clone(&said),
            }),
        );

        // The host opens what it is told to and nothing else: the plugin is loaded because it is named here
        host.core_mut().register_builtin_commands();
        let ran = host.load_plugins(&plugins, false);
        host.load_keys();
        host.open_tab(Some("sample"), None)
            .map_err(|e| e.message().to_owned())?;
        println!(
            "terminal_plugins: {ran} plugin loaded from {}",
            plugins.display()
        );
        host.started();
        host.update(0.016);
        show(&host, "started");

        press(&mut host, "Ctrl+Shift+H");
        press(&mut host, "Ctrl+Shift+S");
        press(&mut host, "Ctrl+Shift+J");

        // The keys file moves a command and the plugin is saved again, both taken in when the files are saved
        host.watch_files(0.1);
        host.update(0.1);
        std::fs::write(
            &keys,
            "let keys = { sample_status: \"Ctrl+Shift+S\", sample_hello: \"F5\" };",
        )
        .map_err(|e| e.to_string())?;
        std::fs::write(folder.join("plugin.hor"), plugin_again()).map_err(|e| e.to_string())?;
        settle(&mut host, "files saved");
        show(&host, "after the files were saved");
        press(&mut host, "F5");
        press(&mut host, "Ctrl+Shift+K");
        host.tabs_changed();

        // A plugin that is switched off stays off: it is kept in the settings file
        host.core_mut().disable_plugin("sample");
        host.update(0.016);
        show(&host, "switched off");
        let kept = std::fs::read_to_string(&settings_file).unwrap_or_default();
        println!("settings file:\n{}", kept.trim_end());
        Ok(())
    }
}
