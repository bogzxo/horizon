//! Opt-in main-thread Windows smoke test. See docs/coverage/native-host.md.
fn main() {
    // A test runner asks for a list of tests first, and this program has none by name.
    if std::env::args().any(|word| word == "--list") {
        return;
    }
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("HORIZON_HOST_LIFECYCLE_DIR") {
        windows_host::run(dir.into());
        return;
    }
    println!("SKIPPED host_lifecycle (requires Windows and HORIZON_HOST_LIFECYCLE_DIR)");
}

#[cfg(windows)]
mod windows_host {
    mod recovery {
        include!("host_lifecycle/recovery.rs");
    }
    use horizon::{
        WakeHandle, WindowSize,
        desktop::DesktopCommandQueue,
        docking::{DockLayoutNode, DockPane, DockSide},
        input::{Phase, Pointer},
        layout::{Fill, Style},
        popouts::{PopoutNotice, PopoutRunner},
        prelude::*,
        secondary::{SecondaryWindowBounds, SecondaryWindowQueue},
        ui::{
            Ui, WidgetId,
            dock_widget::{DockHost, DockPaneView},
            editor::CodeEditor,
        },
    };
    use std::{
        cell::Cell,
        collections::VecDeque,
        fs,
        io::Write,
        path::PathBuf,
        rc::Rc,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    fn record(line: &str) {
        println!("{line}");
        let dir = PathBuf::from(std::env::var_os("HORIZON_HOST_LIFECYCLE_DIR").unwrap());
        let mut log = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("report.txt"))
            .unwrap();
        writeln!(log, "{line}").unwrap();
    }

    #[cfg(feature = "assets")]
    mod language {
        use super::*;
        use horizon::{
            content::MemorySource,
            ui::{
                Paint, Widget,
                compositor::{ModuleId, UiCompositor},
                controls::Label,
                localization::Localization,
            },
        };
        use std::cell::RefCell;

        pub fn load(c: &mut SceneContext<'_>, french: bool) {
            let source = MemorySource::from_embedded(&[
                ("languages/en-gb.hor",br#"let strings = { caption: "Editor", help: "Edit text" };"# as &[u8]),
                ("languages/fr-fr.hor",br#"let strings = { caption: "Editeur de texte", help: "Modifier le document" };"#),
            ]).unwrap();
            let mut game = Localization::new();
            game.load(&source, "languages", if french { "fr-fr" } else { "en-gb" })
                .unwrap();
            c.resources.insert(game);
        }

        #[derive(Clone, Copy, Debug)]
        pub struct Sample {
            pub french: bool,
            pub label: f32,
            pub tip: f32,
            pub repainted: usize,
        }
        pub type Samples = Rc<RefCell<Vec<Sample>>>;
        struct Overlay {
            compositor: RefCell<UiCompositor>,
            module: ModuleId,
            label: WidgetId,
            samples: Samples,
        }
        pub fn install(ui: &mut Ui) -> Samples {
            let samples = Samples::default();
            let mut c = UiCompositor::new();
            let module = c.create_module();
            let label = c.module_mut(module).unwrap().ui.add(Label::new("@caption"));
            c.pin_tooltip(module, label, "@help", vec2(150., 50.));
            let overlay = ui.add(Overlay {
                compositor: RefCell::new(c),
                module,
                label,
                samples: samples.clone(),
            });
            ui.set_style(
                overlay,
                Style {
                    fill: Fill::Both,
                    ..Default::default()
                },
            );
            samples
        }
        impl Widget for Overlay {
            fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
                Vec2::ZERO
            }
            fn hit_test_visible(&self) -> bool {
                false
            }
            fn paint(&self, p: &mut Paint<'_>) {
                let mut c = self.compositor.borrow_mut();
                let mut area = p.bounds;
                area.y += 32.;
                area.height = (area.height - 32.).max(0.);
                if area.is_empty() {
                    return;
                }
                c.update(&InputState::default(), area, 0.1);
                let frame = c.draw_retained();
                let repainted = frame.repainted;
                for layer in frame.layers {
                    p.canvas.append(layer);
                }
                let ui = &c.module(self.module).unwrap().ui;
                let french = match ui.resolve_text("@caption") {
                    "Editor" => false,
                    "Editeur de texte" => true,
                    other => panic!("unresolved caption {other}"),
                };
                assert_eq!(
                    c.tooltip_text(),
                    Some(if french {
                        "Modifier le document"
                    } else {
                        "Edit text"
                    })
                );
                let sample = Sample {
                    french,
                    label: ui.bounds(self.label).unwrap().width,
                    tip: c.tooltip_area().unwrap().width,
                    repainted,
                };
                self.samples.borrow_mut().push(sample);
            }
        }
    }

    #[derive(Debug)]
    enum Step {
        Resize,
        CheckRedock,
        Expanded,
        Shrunk,
        Grown,
        Reset,
        Saved,
        Dropped,
        Opening,
        Editing(Instant),
        #[cfg(feature = "assets")]
        Translated(Instant, language::Sample),
        Closing,
        Idle,
        Restoring,
        Capturing,
        Done,
    }
    fn measure(dock: &DockHost, label: &str, dpi: f32) -> Rect {
        let ws = dock.workspace();
        let group = ws
            .arranged_groups()
            .iter()
            .find(|g| g.active_pane_id.as_deref() == Some("editor"))
            .expect("editor must be selected");
        record(&format!(
            "{label} scale_factor={dpi} host={:?} tabs={:?} selected={:?} body={:?} root={:?}",
            dock.arranged_bounds(),
            group.pane_ids,
            group.active_pane_id,
            group.body_rect,
            ws.layout_state().root
        ));
        assert_eq!(group.pane_ids, ["tree", "editor"]);
        assert!(ws.arranged_groups().iter().any(|g| g.is_center_slot));
        assert_eq!(ws.arranged_splitters().len(), 1);
        group.body_rect
    }

    fn drag(from: Vec2, to: Vec2) -> VecDeque<(Phase, Vec2)> {
        [
            (Phase::Move, from),
            (Phase::Down, from),
            (Phase::Move, from.lerp(to, 0.5)),
            (Phase::Move, to),
            (Phase::Up, to),
        ]
        .into()
    }

    struct Probe {
        ui: Ui,
        dock: WidgetId,
        editor: WidgetId,
        #[cfg(feature = "assets")]
        samples: language::Samples,
        runner: PopoutRunner,
        step: Step,
        changed: Rc<Cell<bool>>,
        signal: Arc<AtomicBool>,
        done: Rc<Cell<bool>>,
        shot: PathBuf,
        pending: VecDeque<(Phase, Vec2)>,
        pointer: InputState,
        narrow: String,
        wide: String,
        expected: Option<DockLayoutNode>,
        original: Rect,
        expanded: Rect,
        cycles: u8,
        focused: bool,
        resized: bool,
    }
    impl Scene for Probe {
        fn initialize(&mut self, c: &mut SceneContext<'_>) {
            #[cfg(feature = "assets")]
            language::load(c, false);
            let info = c
                .resources
                .get::<horizon::graphics::GraphicsDevice>()
                .unwrap()
                .adapter
                .get_info();
            record(&format!("adapter {} {:?}", info.name, info.backend));
            let q = c.resources.get::<SecondaryWindowQueue>().unwrap();
            assert!(
                self.runner
                    .attach(self.ui.get::<DockHost>(self.dock).unwrap(), Some(q))
            );
            c.commands
                .request_inner_size(WindowSize::Physical([640, 420]));
        }
        fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
            // Route scripted input only to this primary UI, through its normal hit
            // testing and capture. Never move the system cursor or inject OS input.
            if let Some((phase, at)) = self.pending.pop_front() {
                record(&format!("pointer {phase:?} {at:?}"));
                self.pointer.push_at(
                    c.runtime,
                    InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
                );
                self.ui.update(&self.pointer, c.viewport, dt);
                self.pointer.end_frame();
                c.commands.request_redraw();
                return;
            }
            c.update_ui(&mut self.ui, dt);
            let dock = self.ui.get::<DockHost>(self.dock).unwrap();
            let q = c.resources.get::<SecondaryWindowQueue>().unwrap().clone();
            for notice in self.ui.with_locale(|| self.runner.pump(dock, Some(&q))) {
                record(&format!("{notice:?}"));
                match notice {
                    PopoutNotice::Opened { window_id, .. } => {
                        assert!(dock.is_popped_out("editor"));
                        q.set_bounds(
                            window_id,
                            SecondaryWindowBounds {
                                x: 120,
                                y: 140,
                                width: 448,
                                height: 316,
                                maximized: false,
                            },
                        );
                        q.focus(window_id);
                        #[cfg(feature = "assets")]
                        self.samples.borrow_mut().clear();
                        let changed = self.changed.clone();
                        changed.set(false);
                        let cycle = self.cycles;
                        let id = self.editor;
                        self.runner
                            .with_pane_ui(dock, Some(&q), "editor", move |ui| {
                                let editor = ui.get_mut::<CodeEditor>(id).unwrap();
                                assert_eq!(
                                    editor.document().text(),
                                    if cycle == 0 { "before" } else { "first edit" }
                                );
                                editor.set_text(if cycle == 0 {
                                    "first edit"
                                } else {
                                    "edited in secondary"
                                });
                                ui.set_keyboard_focus(Some(id));
                                changed.set(true);
                            });
                        self.step = Step::Editing(Instant::now());
                    }
                    PopoutNotice::FocusChanged { focused: true, .. } => self.focused = true,
                    PopoutNotice::BoundsChanged { bounds, .. }
                        if (bounds.width, bounds.height) == (448, 316) =>
                    {
                        self.resized = true
                    }
                    PopoutNotice::Closed { redocked, .. } => {
                        assert!(
                            redocked
                                && !dock.is_popped_out("editor")
                                && self.runner.active_count() == 0
                        );
                        assert_eq!(
                            dock.ensure_pane_ui("editor")
                                .get::<CodeEditor>(self.editor)
                                .unwrap()
                                .document()
                                .text(),
                            if self.cycles == 0 {
                                "first edit"
                            } else {
                                "edited in secondary"
                            }
                        );
                        record(&format!(
                            "restored editor state, focus_event={} bounds_event={}",
                            self.focused, self.resized
                        ));
                        assert!(
                            self.resized,
                            "secondary window did not report requested bounds"
                        );
                        self.cycles += 1;
                        self.step = Step::CheckRedock;
                        c.commands.request_redraw();
                        return;
                    }
                    PopoutNotice::OpenFailed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
            match self.step {
                Step::Resize if c.commands.window_size().physical == [640, 420] => {
                    record(&format!("primary resized {:?}", c.commands.window_size()));
                    self.original = measure(dock, "initial", c.scale_factor);
                    self.narrow = dock.save_layout_json().unwrap();
                    fs::write(self.shot.with_file_name("narrow.json"), &self.narrow).unwrap();
                    self.expected = dock.workspace().layout_state().root.clone();
                    dock.popout_pane("editor", None).expect("tear off");
                    self.step = Step::Opening;
                }
                Step::CheckRedock => {
                    #[cfg(feature = "assets")]
                    {
                        let focus = dock.focused_pane_id();
                        assert_eq!(focus.as_deref(), Some("editor"));
                        let pane = dock.ensure_pane_ui("editor");
                        record(&format!(
                            "redock caption {} focus {:?} widget {:?}",
                            pane.resolve_text("@caption"),
                            focus,
                            pane.focused()
                        ));
                        assert_eq!(
                            pane.resolve_text("@caption"),
                            if self.cycles == 1 {
                                "Editeur de texte"
                            } else {
                                "Editor"
                            }
                        );
                        assert_eq!(pane.focused(), Some(self.editor));
                    }
                    let restored = measure(dock, "redocked", c.scale_factor);
                    assert_eq!(dock.workspace().layout_state().root, self.expected);
                    if self.cycles == 1 {
                        assert_eq!(restored, self.original);
                        let splitter = dock.workspace().arranged_splitters()[0]
                            .visual_rect
                            .center();
                        self.pending = drag(splitter, vec2(c.viewport.width * 0.64, splitter.y));
                        self.step = Step::Expanded;
                    } else {
                        assert_eq!(restored, self.expanded);
                        self.step = Step::Idle;
                        let wake = c.resources.get::<WakeHandle>().unwrap().clone();
                        let signal = self.signal.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(650));
                            signal.store(true, Ordering::Release);
                            wake.wake();
                        });
                    }
                }
                Step::Expanded => {
                    self.expanded = measure(dock, "divider moved", c.scale_factor);
                    assert!(self.expanded.width > self.original.width + 50.);
                    self.wide = dock.save_layout_json().unwrap();
                    fs::write(self.shot.with_file_name("expanded.json"), &self.wide).unwrap();
                    self.expected = dock.workspace().layout_state().root.clone();
                    c.commands
                        .request_inner_size(WindowSize::Physical([520, 360]));
                    self.step = Step::Shrunk;
                }
                Step::Shrunk if c.commands.window_size().physical == [520, 360] => {
                    let small = measure(dock, "shrunk", c.scale_factor);
                    assert!(
                        small.width < self.expanded.width && small.height < self.expanded.height
                    );
                    c.commands
                        .request_inner_size(WindowSize::Physical([640, 420]));
                    self.step = Step::Grown;
                }
                Step::Grown if c.commands.window_size().physical == [640, 420] => {
                    assert_eq!(measure(dock, "grown", c.scale_factor), self.expanded);
                    assert!(dock.load_layout_json(&self.narrow));
                    self.step = Step::Reset;
                }
                Step::Reset => {
                    assert_eq!(
                        measure(dock, "loaded narrow", c.scale_factor),
                        self.original
                    );
                    assert!(dock.load_layout_json(&self.wide));
                    self.step = Step::Saved;
                }
                Step::Saved => {
                    assert_eq!(measure(dock, "loaded wide", c.scale_factor), self.expanded);
                    let ws = dock.workspace();
                    let tab = ws
                        .arranged_groups()
                        .iter()
                        .flat_map(|g| &g.tabs)
                        .find(|t| t.pane_id == "editor")
                        .unwrap()
                        .rect;
                    self.pending = drag(
                        tab.center(),
                        vec2(c.viewport.right() + 48., c.viewport.height * 0.5),
                    );
                    self.focused = false;
                    self.resized = false;
                    self.step = Step::Dropped;
                }
                Step::Dropped => {
                    record(&format!(
                        "outside drop popped={} root={:?}",
                        dock.is_popped_out("editor"),
                        dock.workspace().layout_state().root
                    ));
                    assert!(
                        dock.is_popped_out("editor"),
                        "dragging outside did not request an OS popout"
                    );
                    self.step = Step::Opening;
                }
                Step::Editing(start)
                    if self.changed.get() && start.elapsed() > Duration::from_millis(450) =>
                {
                    #[cfg(feature = "assets")]
                    {
                        let mut samples = self.samples.borrow_mut();
                        let Some(before) = samples.last().copied().filter(|s| s.repainted == 0)
                        else {
                            q.request_redraw(self.runner.window_id("editor").unwrap());
                            c.commands.request_redraw_after(Duration::from_millis(40));
                            return;
                        };
                        assert_eq!(before.french, self.cycles == 1);
                        assert_eq!(self.runner.focused_pane(), Some("editor"));
                        record(&format!(
                            "retained before switch {before:?} focus {:?}",
                            self.runner.focused_pane()
                        ));
                        samples.clear();
                        language::load(c, !before.french);
                        self.step = Step::Translated(Instant::now(), before);
                    }
                    #[cfg(not(feature = "assets"))]
                    {
                        q.close(self.runner.window_id("editor").unwrap());
                        self.step = Step::Closing;
                    }
                }
                #[cfg(feature = "assets")]
                Step::Translated(start, before) if start.elapsed() > Duration::from_millis(450) => {
                    let samples = self.samples.borrow();
                    let Some(after) = samples.iter().find(|s| s.french != before.french) else {
                        assert!(
                            start.elapsed() < Duration::from_secs(5),
                            "secondary did not repaint after locale switch: {samples:?}"
                        );
                        c.commands.request_redraw_after(Duration::from_millis(40));
                        return;
                    };
                    record(&format!(
                        "live switch {after:?} focus {:?}",
                        self.runner.focused_pane()
                    ));
                    assert_eq!(after.repainted, 1);
                    let (en, fr) = if before.french {
                        (*after, before)
                    } else {
                        (before, *after)
                    };
                    assert!(fr.label > en.label && fr.tip > en.tip);
                    assert!(self.focused);
                    assert_eq!(self.runner.focused_pane(), Some("editor"));
                    let editor = self.editor;
                    self.runner
                        .with_pane_ui(dock, Some(&q), "editor", move |ui| {
                            assert_eq!(ui.focused(), Some(editor));
                            record("editor keyboard focus preserved");
                        });
                    q.close(self.runner.window_id("editor").unwrap());
                    self.step = Step::Closing;
                }
                Step::Idle if self.signal.swap(false, Ordering::AcqRel) => {
                    record("application updated after worker wake, minimizing");
                    let desktop = c.resources.get::<DesktopCommandQueue>().unwrap().clone();
                    c.commands.set_minimized(true);
                    let signal = self.signal.clone();
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(850));
                        record("worker requesting restore");
                        signal.store(true, Ordering::Release);
                        desktop.set_minimized(false);
                    });
                    self.step = Step::Restoring;
                }
                Step::Restoring if self.signal.load(Ordering::Acquire) => {
                    record("application updated after restore request");
                    c.capture_screenshot(self.shot.clone());
                    self.step = Step::Capturing;
                }
                Step::Capturing if self.shot.exists() => {
                    let Ok(img) = Image::decode(
                        &fs::read(&self.shot).unwrap(),
                        horizon::graphics::Filter::Nearest,
                    ) else {
                        return;
                    };
                    assert_eq!((img.width(), img.height()), (640, 420));
                    let pixels = img.rgba();
                    assert!(pixels.chunks_exact(4).any(|p| p != &pixels[..4]));
                    record("640x420 nonuniform capture decoded, requesting close");
                    self.step = Step::Done;
                    c.commands.close();
                }
                _ => {}
            }
            if !matches!(self.step, Step::Idle | Step::Restoring | Step::Done) {
                c.commands.request_redraw_after(Duration::from_millis(40));
            }
        }
        fn draw(&mut self, _: &mut SceneContext<'_>, f: &mut Frame) {
            f.clear_color = Color::BLUE;
            f.draw_ui(&mut self.ui);
        }
        fn close_requested(&mut self, _: &mut SceneContext<'_>) -> bool {
            assert_eq!(self.cycles, 2, "both popouts must redock before close");
            self.done.set(matches!(self.step, Step::Done));
            true
        }
    }
    pub fn run(dir: PathBuf) {
        // The standalone host may load settings before scene initialization.
        // Refuse to launch against a real profile, even outside the matrix runner.
        let root = dir
            .canonicalize()
            .expect("use scripts/verify-host.ps1 with a fresh directory");
        for name in [
            "APPDATA",
            "LOCALAPPDATA",
            "USERPROFILE",
            "HOME",
            "TEMP",
            "TMP",
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
        ] {
            let path = PathBuf::from(std::env::var_os(name).expect("missing isolated profile"))
                .canonicalize()
                .unwrap();
            assert!(
                path.starts_with(&root) && path != root,
                "{name} must be isolated below the run directory"
            );
        }
        assert!(
            std::env::current_dir()
                .unwrap()
                .canonicalize()
                .unwrap()
                .starts_with(&root)
        );
        let shot = dir.join("restored.png");
        assert!(!shot.exists(), "use a fresh directory");
        fs::File::create_new(dir.join("report.txt")).unwrap();
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            record(&format!("FAILED {info}"));
            hook(info);
        }));
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(35));
            record("FAILED host timeout");
            std::process::exit(124)
        });
        if std::env::var_os("HORIZON_HOST_RECOVERY").as_deref() == Some(std::ffi::OsStr::new("1")) {
            recovery::run(dir);
            return;
        }
        let mut dock = DockHost::new();
        dock.workspace_mut().set_has_center_slot(true);
        for name in ["tree", "editor"] {
            dock.register_pane(
                DockPane::new(name),
                DockPaneView::new(
                    name,
                    if cfg!(feature = "assets") && name == "editor" {
                        "@caption"
                    } else {
                        name
                    },
                ),
            )
            .unwrap();
        }
        let fill = || Style {
            fill: Fill::Both,
            ..Default::default()
        };
        let pane = dock.pane_ui_mut("editor");
        let editor = pane.add(CodeEditor::new("before"));
        pane.set_style(editor, fill());
        #[cfg(feature = "assets")]
        let samples = language::install(pane);
        assert!(dock.dock_to("tree", DockSide::Left, None, 0.24));
        assert!(dock.dock_to("editor", DockSide::Center, None, 0.5));
        let mut ui = Ui::new();
        let dock = ui.add(dock);
        ui.set_style(dock, fill());
        let done = Rc::new(Cell::new(false));
        let probe = Probe {
            ui,
            dock,
            editor,
            #[cfg(feature = "assets")]
            samples,
            runner: PopoutRunner::new(),
            step: Step::Resize,
            changed: Default::default(),
            signal: Default::default(),
            done: done.clone(),
            shot,
            pending: Default::default(),
            pointer: Default::default(),
            narrow: String::new(),
            wide: String::new(),
            expected: None,
            original: Rect::ZERO,
            expanded: Rect::ZERO,
            cycles: 0,
            focused: false,
            resized: false,
        };
        GameEngine::new(EngineConfig::new("Horizon lifecycle probe", 520, 360).application())
            .run(probe)
            .unwrap();
        assert!(done.get(), "premature close");
        record("primary close accepted and host returned");
    }
}
