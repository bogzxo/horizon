//! What the engine's resident data and its steady-state frames cost the heap, counted on the calling thread.
//! `cargo test --features allocation-counts --test optimization_budget -- --nocapture` prints the figures.
#![cfg(all(feature = "allocation-counts", feature = "editor", not(target_arch = "wasm32")))]

use horizon::core::{Color, Rect, Vec2};
use horizon::graphics::{Canvas, Font};
use horizon::input::InputState;
use horizon::measure_thread_allocations;
use horizon::syntax::{Language, registry::LanguageRegistry};
use horizon::terminal::Terminal;
use horizon::text::TextDocument;
use horizon::ui::{Theme, Ui, editor::CodeEditor, terminal_widget::TerminalWidget};

/// The bytes still held of what `make` allocated, with what it made.
fn retained<T>(make: impl FnOnce() -> T) -> (i64, T) {
    let mut made = None;
    let stats = allocation_counter::measure(|| made = Some(make()));
    (stats.bytes_current, made.unwrap())
}

fn source(lines: usize) -> String {
    let mut text = String::new();
    for i in 0..lines {
        match i % 5 {
            0 => text.push_str(&format!("fn step_{i}(value: &mut State) -> u32 {{\n")),
            1 => text.push_str(&format!("    let total = value.count + {i}; // running total\n")),
            2 => text.push_str("    value.name = String::from(\"horizon\");\n"),
            3 => text.push_str("    total\n"),
            _ => text.push_str("}\n"),
        }
    }
    text
}

#[test]
fn shipped_fonts_resident_bytes() {
    let mut canvas = Canvas::new();
    let mut total = 0;
    for (name, make, sample) in [
        ("inter", Font::inter as fn() -> Font, "Horizon 123"),
        ("hack", Font::mono, "Horizon 123"),
        ("cascadia_mono", Font::cascadia_mono, "Horizon 123"),
        ("codicon", Font::icons, "\u{ea61}"),
        ("devicon", Font::devicons, "\u{e600}"),
    ] {
        let (loaded, font) = retained(make);
        // The first text drawn, without the shared atlas page the first glyph of a run makes.
        canvas.text(&font, "", Vec2::ZERO, 14., Color::WHITE);
        let (drawn, _) = retained(|| canvas.text(&font, sample, Vec2::ZERO, 14., Color::WHITE));
        println!("BUDGET font {name}: loaded {loaded} B, first text {drawn} B");
        total += loaded;
    }
    println!("BUDGET fonts total: {total} B");
    assert!(total < 2 << 20, "the outlines of the shipped fonts are read as they are drawn");
}

#[test]
fn full_terminal_scrollback_resident_bytes() {
    for cols in [120usize, 200] {
        let (bytes, term) = retained(|| {
            let mut term = Terminal::new(cols, 40);
            for i in 0..10_040 {
                term.feed_str(&format!(
                    "\x1b[32mline {i:05}\x1b[0m of \x1b[1;34moutput\x1b[0m with some words\r\n"
                ));
            }
            term
        });
        println!(
            "BUDGET terminal {cols} columns, {} rows of history: {bytes} B",
            term.scrollback_len()
        );
        assert_eq!(term.scrollback_len(), 10_000);
        assert!(bytes < 4 << 20, "rows of history are kept packed");
    }
}

#[test]
#[ignore = "counts bytes and is known to fail: a text takes 2.017 times its size, as with release 17"]
fn large_document_resident_bytes() {
    let text = source(100_000);
    let size = text.len();
    let (document, doc) = retained(|| TextDocument::from_text(&text));
    let registry = LanguageRegistry::new();
    let mut tm = registry.textmate_for_language(Language::Rust).unwrap();
    tm.read_window(&["fn warm() {}"], 0, 1);
    let started = std::time::Instant::now();
    let (highlight, _) = retained(|| tm.read_window(doc.lines(), 1, doc.lines().len()).len());
    println!(
        "BUDGET document of {size} B in {} lines: text {document} B, highlighter {highlight} B, lexed in {:?}",
        doc.lines().len(),
        started.elapsed()
    );
    assert!(document < size as i64 * 2, "the text is held once");
    // Of these, 24 bytes are what is open at the end of the line and the rest is its spans.
    assert!(highlight < 100_000 * 240, "a line keeps little more than its spans");
}

#[test]
fn editors_opened_one_after_another() {
    let text = source(400);
    for i in 0..3 {
        let started = std::time::Instant::now();
        let (bytes, _editor) = retained(|| {
            let mut e = CodeEditor::new(&text);
            e.set_file_path("a.cs");
            e.syntax_spans(0).len();
            e
        });
        println!("BUDGET editor {i}: {bytes} B in {:?}", started.elapsed());
    }
    let started = std::time::Instant::now();
    let (bytes, _editor) = retained(|| CodeEditor::new(""));
    println!("BUDGET empty editor: {bytes} B in {:?}", started.elapsed());
    assert!(bytes < 256 << 10);
}

/// A repaint allocates nothing once every cache is warm.
fn repaint(name: &str, ui: &mut Ui, viewport: Rect, input: &InputState) {
    let mut canvas = Canvas::new();
    let mut frame = |ui: &mut Ui| {
        ui.invalidate();
        ui.update(input, viewport, 0.);
        canvas.clear();
        ui.draw(&mut canvas, 1.);
    };
    for _ in 0..8 {
        frame(ui);
    }
    let counts = measure_thread_allocations(|| {
        for _ in 0..10 {
            frame(ui);
        }
    })
    .unwrap();
    println!(
        "BUDGET repaint {name}: {:.1} allocations, {:.0} B a frame",
        counts.count as f64 / 10.,
        counts.bytes as f64 / 10.
    );
    assert_eq!(counts.count, 0, "{name}");
}

#[test]
fn text_repaint() {
    let font = Font::ui();
    let mut canvas = Canvas::new();
    let mut frame = || {
        canvas.clear();
        for i in 0..20 {
            let at = Vec2::new(4., 4. + i as f32 * 20.);
            canvas.text(&font, "Regular label", at, 14., Color::WHITE);
            canvas.text(&font.semibold(), "Semibold label", at, 14., Color::WHITE);
            canvas.text(&font.bold(), "Bold label", at, 14., Color::WHITE);
        }
    };
    for _ in 0..4 {
        frame();
    }
    let counts = measure_thread_allocations(&mut frame).unwrap();
    println!("BUDGET repaint text: {} allocations, {} B a frame", counts.count, counts.bytes);
    assert_eq!(counts.count, 0);
}

#[test]
fn widget_tree_repaint() {
    use horizon::layout::{Direction, Layout, Style};
    use horizon::ui::{
        choices::{SegmentedControl, SegmentedItem},
        controls::{Button, Label},
        panels::Panel,
    };
    let mut ui = Ui::new();
    let root = ui.add(Panel::new());
    ui.set_style(root, Style { size: Vec2::new(800., 1600.), layout: Layout::Stack { direction: Direction::Vertical, spacing: 0., stretch: true }, ..Style::default() });
    ui.add_child(root, SegmentedControl::new(["One", "Two"].map(SegmentedItem::label).to_vec()));
    for i in 0..40 {
        ui.add_child(root, Label::new(format!("Row {i}")));
        ui.add_child(root, Button::new(format!("Press {i}")));
    }
    repaint("widget tree", &mut ui, Rect::new(0., 0., 800., 1600.), &InputState::default());
}

#[test]
fn editor_repaint() {
    let view = Rect::new(0., 0., 900., 700.);
    let mut ui = Ui::new();
    ui.set_theme(Theme::default());
    let mut editor = CodeEditor::new(source(600));
    editor.set_file_path("a.rs");
    ui.add(editor);
    repaint("editor", &mut ui, view, &InputState::default());
}

#[test]
#[ignore = "counts allocations and is known to fail: 25 in ten frames, as with release 17"]
fn editor_heatmap_repaint() {
    use horizon::ui::editor::LineHeat;
    let view = Rect::new(0., 0., 900., 700.);
    let mut ui = Ui::new();
    ui.set_theme(Theme::default());
    let mut editor = CodeEditor::new(source(600));
    editor.set_file_path("a.rs");
    // Labels that fit, that are shortened and that are made smaller, on one thread or two.
    editor.set_line_heat(Some(
        (0..600).map(|i| LineHeat::new(i, 1 << (i % 60), i as u64 % 3 * 10)).collect(),
    ));
    editor.set_line_worker_heat((0..600).step_by(4).map(|i| (i, i as u64 + 1)));
    ui.add(editor);
    repaint("editor heatmap", &mut ui, view, &InputState::default());
}

#[test]
fn terminal_repaint() {
    let view = Rect::new(0., 0., 900., 700.);
    let mut ui = Ui::new();
    let mut widget = TerminalWidget::new(100, 40);
    for i in 0..200 {
        widget.feed_str(&format!("\x1b[32mline {i:05}\x1b[0m of \x1b[1;34moutput\x1b[0m\r\n"));
    }
    ui.add(widget);
    repaint("terminal", &mut ui, view, &InputState::default());
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn only_the_canvas_pipelines_that_are_drawn_are_compiled() {
    use horizon::graphics::{GraphicsDevice, Renderer2D};
    let gpu = pollster::block_on(GraphicsDevice::headless()).unwrap();
    let started = std::time::Instant::now();
    let mut renderer = Renderer2D::offscreen(&gpu);
    let made = started.elapsed();
    assert_eq!(gpu.canvas_pipeline_count(), 0);
    let target = gpu.target(256, 256).unwrap();
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(10., 10., 100., 40.), Color::WHITE);
    canvas.text(&Font::ui(), "First frame", Vec2::new(12., 12.), 14., Color::BLACK);
    let started = std::time::Instant::now();
    renderer.render(&target, &canvas, Some(Color::BLACK)).unwrap();
    println!(
        "BUDGET canvas pipelines: {} after a first frame of shapes and text, renderer in {made:?}, frame in {:?}",
        gpu.canvas_pipeline_count(),
        started.elapsed()
    );
    assert!((1..=3).contains(&gpu.canvas_pipeline_count()));
}

#[test]
#[ignore = "requires a WebGPU adapter"]
fn a_first_frame_takes_the_pipeline_that_was_warmed_beside_it() {
    use horizon::graphics::{GraphicsDevice, Renderer2D};
    let gpu = pollster::block_on(GraphicsDevice::headless()).unwrap();
    let target = gpu.target(256, 256).unwrap();
    let mut canvas = Canvas::new();
    canvas.fill_rect(Rect::new(10., 10., 100., 40.), Color::WHITE);
    canvas.text(&Font::ui(), "First frame", Vec2::new(12., 12.), 14., Color::BLACK);
    std::thread::scope(|beside| {
        beside.spawn(|| gpu.warm_canvas(target.format()));
        let mut renderer = Renderer2D::offscreen(&gpu);
        renderer.render(&target, &canvas, Some(Color::BLACK)).unwrap();
    });
    // The one that blends, and two for text where the display's subpixels are used.
    let made = gpu.canvas_pipeline_count();
    assert!(made == 1 || made == 3, "{made}");
    // Nothing that a frame of shapes and text needs is left to be compiled.
    Renderer2D::offscreen(&gpu).render(&target, &canvas, Some(Color::BLACK)).unwrap();
    assert_eq!(gpu.canvas_pipeline_count(), made);
}

#[test]
fn editor_autoscroll_repaint() {
    use horizon::input::{InputEvent, MouseButton, Phase, Pointer};
    let view = Rect::new(0., 0., 900., 700.);
    let mut ui = Ui::new();
    ui.set_theme(Theme::default());
    let mut editor = CodeEditor::new(source(9000));
    editor.set_file_path("a.txt");
    let id = ui.add(editor);
    ui.style_mut(id).unwrap().size = view.size();
    let at = view.center();
    ui.update(&InputState::default(), view, 0.016);
    let below = at + horizon::glam::Vec2::Y * 60.;
    for (time, phase, at) in [(1., Phase::Down, at), (1.05, Phase::Up, at), (1.1, Phase::Move, below)] {
        let mut input = InputState::default();
        input.mouse = at;
        input.push_at(time, InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Middle)));
        ui.update(&input, view, 0.016);
    }
    let mut held = InputState::default();
    held.mouse = below;
    let step = |ui: &mut Ui| ui.update(&held, view, 1. / 240.);
    for _ in 0..60 {
        step(&mut ui);
    }
    let before = ui.get::<CodeEditor>(id).unwrap().scroll_offset().y;
    let counts = measure_thread_allocations(|| {
        for _ in 0..60 {
            step(&mut ui);
        }
    })
    .unwrap();
    assert!(ui.get::<CodeEditor>(id).unwrap().scroll_offset().y > before);
    println!("BUDGET editor autoscroll: {} allocations in 60 frames", counts.count);
    assert_eq!(counts.count, 0);
}
