//! Integration regressions for terminal pane geometry across folded spans,
//! wide glyphs/emoji, links, images, scrollbar/minimap navigation, follow-output
//! and scroll-hold, secret prompts, prompt history, and dropped-path handling.
//!
//! Runs through the public `TerminalWidget`, real `EmulatorSource`, `EventCtx`,
//! `Canvas`, `LineProgram`, and `InMemoryTerminalBridge` without touching the
//! system clipboard, user directories, or external processes.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_core::{Rect, Vec2};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer, Scroll};
use horizon_terminal::dropped::Quoting;
use horizon_terminal::host::InMemoryTerminalBridge;
use horizon_terminal::program::{LineHost, LineProgram, LineWriter};
use horizon_ui::terminal_widget::{
    TerminalWidget, clean_ghost, is_secret, is_secret_prompt, was_echoed,
};
use horizon_ui::{EventCtx, Paint, Theme, Widget};

const NONE: Modifiers = Modifiers {
    shift: false,
    control: false,
    alt: false,
    super_key: false,
};
const SHIFT: Modifiers = Modifiers {
    shift: true,
    ..NONE
};

fn primary() -> Modifiers {
    Modifiers {
        control: !cfg!(target_os = "macos"),
        super_key: cfg!(target_os = "macos"),
        ..NONE
    }
}

fn context(bounds: Rect) -> EventCtx {
    EventCtx::new(bounds, bounds, true, false, false, true, Font::mono())
}

/// The room left of the text for the lines of the blocks. It was 6 while a block had a thin mark there, and now its line
/// stands free between the edge and the text.
const GUTTER: f32 = 22.0;

/// The room above the first row. It was 4 like that at the sides, and the first command stood close to the row of tabs.
const ABOVE: f32 = 8.0;

fn sized_bounds(widget: &TerminalWidget, columns: usize, rows: usize) -> Rect {
    let cell = widget.cell_size();
    let pad = 4.0;
    let gutter = if widget.source().marks_seen() {
        GUTTER
    } else {
        0.0
    };
    Rect::new(
        0.0,
        0.0,
        columns as f32 * cell.x + pad + gutter + pad,
        rows as f32 * cell.y + ABOVE + pad,
    )
}

fn cell_center(widget: &TerminalWidget, bounds: Rect, display_row: usize, column: usize) -> Vec2 {
    let cell = widget.cell_size();
    let pad = 4.0;
    let gutter = if widget.source().marks_seen() {
        GUTTER
    } else {
        0.0
    };
    Vec2::new(
        bounds.x + pad + gutter + (column as f32 + 0.5) * cell.x,
        bounds.y + ABOVE + (display_row as f32 + 0.5) * cell.y,
    )
}

fn paint(widget: &TerminalWidget, bounds: Rect) -> Canvas {
    let mut canvas = Canvas::new();
    widget.paint(&mut Paint {
        canvas: &mut canvas,
        font: &Font::mono(),
        theme: &Theme::default(),
        bounds,
        viewport: bounds,
        scale: 1.0,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    canvas
}

fn pointer(phase: Phase, at: Vec2, button: MouseButton, modifiers: Modifiers) -> Event {
    Event {
        time: 1.0,
        event: InputEvent::Pointer(Pointer::mouse(phase, at, button)),
        modifiers,
        mouse: at,
    }
}

fn key_event(key: Key, modifiers: Modifiers) -> Event {
    Event {
        time: 1.0,
        event: InputEvent::key(key, true),
        modifiers,
        mouse: Vec2::ZERO,
    }
}

fn command_bytes(index: usize, output_lines: &[String]) -> Vec<u8> {
    let mut out = format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{index}\r\n\x1b]133;C\x07");
    for line in output_lines {
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("\x1b]133;D;0\x07");
    out.into_bytes()
}

fn pane_with_blocks(
    count: usize,
    output_per_block: usize,
    columns: usize,
    rows: usize,
) -> (TerminalWidget, EventCtx, Rect) {
    let mut widget = TerminalWidget::new(columns, rows);
    for index in 0..count {
        let lines: Vec<String> = (0..output_per_block)
            .map(|k| format!("out{index}-{k}"))
            .collect();
        widget.feed(&command_bytes(index, &lines));
    }
    let bounds = sized_bounds(&widget, columns, rows);
    let mut ctx = context(bounds);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(
        (widget.source().columns(), widget.source().rows()),
        (columns, rows)
    );
    (widget, ctx, bounds)
}

fn first_visible_line(widget: &TerminalWidget) -> String {
    widget
        .accessible_state()
        .text
        .lines()
        .next()
        .unwrap_or("")
        .to_owned()
}

#[test]
fn scroll_by_steps_visible_rows_through_folded_spans_without_dead_ticks() {
    let (mut widget, mut ctx, bounds) = pane_with_blocks(16, 3, 40, 6);
    widget.collapse_all_blocks();
    assert!(!widget.hidden_rows().is_empty());

    // Start at top of folded scrollback and step down one visible row at a time.
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    let mut seen_down = vec![first_visible_line(&widget)];
    for _ in 0..6 {
        widget.scroll_by(-1);
        let top = first_visible_line(&widget);
        assert_ne!(
            Some(&top),
            seen_down.last(),
            "scrolling down across folds must advance every single step"
        );
        seen_down.push(top);
    }
    // Every folded block header appears directly next to the following block header.
    assert!(seen_down[0].starts_with("$ cmd0"));
    assert!(seen_down[1].starts_with("$ cmd1"));
    assert!(seen_down[2].starts_with("$ cmd2"));

    // Step back up one visible row at a time: every step moves upward with no dead ticks.
    let mut seen_up = vec![first_visible_line(&widget)];
    for _ in 0..6 {
        widget.scroll_by(1);
        let top = first_visible_line(&widget);
        assert_ne!(
            Some(&top),
            seen_up.last(),
            "scrolling up across folds must advance every single step"
        );
        seen_up.push(top);
    }
    seen_up.reverse();
    assert_eq!(seen_up, seen_down);

    // Wheel events also advance cleanly through folded spans.
    widget.scroll_to_top();
    let before = first_visible_line(&widget);
    widget.event(
        &mut ctx,
        &Event {
            time: 1.0,
            event: InputEvent::Scroll(Scroll::lines(Vec2::new(0.0, -1.0))),
            modifiers: NONE,
            mouse: bounds.center(),
        },
    );
    let after = first_visible_line(&widget);
    assert_ne!(before, after);
    assert!(widget.accessible_state().text.lines().count() == 6);

    // Shift+PageDown and Shift+PageUp navigate cleanly across folded spans.
    widget.scroll_to_top();
    let at_top = first_visible_line(&widget);
    widget.event(&mut ctx, &key_event(Key::PageDown, SHIFT));
    let after_pgdn = first_visible_line(&widget);
    assert_ne!(at_top, after_pgdn);
    widget.event(&mut ctx, &key_event(Key::PageUp, SHIFT));
    assert_eq!(first_visible_line(&widget), at_top);
}

#[test]
fn scrollbar_and_minimap_drag_navigate_folded_display_rows() {
    let (mut widget, mut ctx, bounds) = pane_with_blocks(30, 3, 50, 6);
    widget.collapse_all_blocks();
    assert!(!widget.hidden_rows().is_empty());

    // Drag scrollbar track top -> top row, bottom -> bottom (scrolled == 0).
    let track_x = bounds.right() - 3.0;
    let top_pt = Vec2::new(track_x, bounds.y + 1.0);
    let mid_pt = Vec2::new(track_x, bounds.y + bounds.height * 0.5);
    let bot_pt = Vec2::new(track_x, bounds.bottom() - 1.0);

    widget.event(
        &mut ctx,
        &pointer(Phase::Down, top_pt, MouseButton::Left, NONE),
    );
    assert!(first_visible_line(&widget).starts_with("$ cmd0"));
    widget.event(
        &mut ctx,
        &pointer(Phase::Move, mid_pt, MouseButton::Unknown, NONE),
    );
    let mid_line = first_visible_line(&widget);
    assert!(
        !mid_line.starts_with("$ cmd0") && widget.scrolled() > 0,
        "mid track landed on {mid_line:?}, scrolled={}",
        widget.scrolled()
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Move, bot_pt, MouseButton::Unknown, NONE),
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Up, bot_pt, MouseButton::Left, NONE),
    );
    assert_eq!(widget.scrolled(), 0);
    assert!(widget.accessible_state().caret_visible);

    // Minimap with folds draws unhidden rows and drags across display rows.
    widget.set_minimap(true);
    let wide_bounds = Rect::new(0.0, 0.0, 640.0, 240.0);
    ctx.bounds = wide_bounds;
    widget.tick(&mut ctx, 0.016);
    assert!(widget.minimap_up());
    assert!(!paint(&widget, wide_bounds).is_empty());
    assert!(widget.minimap_rows_drawn() > 0);
    let map = widget.minimap_bounds(wide_bounds);
    let map_top = Vec2::new(map.x + map.width * 0.5, map.y + 2.0);
    widget.event(
        &mut ctx,
        &pointer(Phase::Down, map_top, MouseButton::Left, NONE),
    );
    assert!(widget.scrolled() > 0);
    assert!(first_visible_line(&widget).starts_with("$ cmd0"));
    let first_abs = widget.minimap_first_row();
    assert!(
        widget
            .hidden_rows()
            .iter()
            .all(|&(a, b)| !(a..=b).contains(&first_abs)),
        "minimap first row {first_abs} should not sit inside a fold"
    );
    let map_bot = Vec2::new(map_top.x, map.bottom() - 2.0);
    widget.event(
        &mut ctx,
        &pointer(Phase::Move, map_bot, MouseButton::Unknown, NONE),
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Up, map_bot, MouseButton::Left, NONE),
    );
    assert_eq!(widget.scrolled(), 0);
}

#[test]
fn selection_across_folded_span_retains_hidden_rows_and_gutter_hits_visible_block() {
    let (mut widget, mut ctx, bounds) = pane_with_blocks(14, 3, 40, 6);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);

    // Visible rows 0, 1, 2 correspond to block 0, block 1, block 2.
    let down = cell_center(&widget, bounds, 1, 0);
    let up = cell_center(&widget, bounds, 2, 3);
    widget.event(
        &mut ctx,
        &pointer(Phase::Down, down, MouseButton::Left, NONE),
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Move, up, MouseButton::Unknown, NONE),
    );
    widget.event(&mut ctx, &pointer(Phase::Up, up, MouseButton::Left, NONE));

    // Intentional copy behavior: copying across a fold includes the hidden output rows.
    let copied_folded = widget.selected_text();
    assert_eq!(copied_folded, "$ cmd1\nout1-0\nout1-1\nout1-2\n$ cm");

    widget.expand_all_blocks();
    assert_eq!(widget.selected_text(), copied_folded);

    // Clicking the gutter on visible row 2 while folded selects block 2 (not block 0's output).
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    let gutter_pt = Vec2::new(bounds.x + 5.0, cell_center(&widget, bounds, 2, 0).y);
    widget.event(
        &mut ctx,
        &pointer(Phase::Down, gutter_pt, MouseButton::Left, NONE),
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Up, gutter_pt, MouseButton::Left, NONE),
    );
    assert_eq!(widget.selected_text(), "$ cmd2\nout2-0\nout2-1\nout2-2");
}

#[test]
fn wide_glyph_emoji_and_combining_selection_never_drop_lead_cell() {
    let mut widget = TerminalWidget::new(30, 5);
    widget.feed("日本語😀e\u{301} end\r\n".as_bytes());
    let bounds = sized_bounds(&widget, 30, 5);
    let mut ctx = context(bounds);
    widget.tick(&mut ctx, 0.016);

    // Row 0 layout: 日(0,1) 本(2,3) 語(4,5) 😀(6,7) e\u{301}(8) ' '(9) end(10..13)
    // Selecting starting at continuation cell 1 of '日' must still copy '日'.
    widget.select((1, 0), (1, 0));
    assert_eq!(widget.selected_text(), "日");

    // Selecting starting at continuation cell 7 of '😀' must still copy '😀'.
    widget.select((7, 0), (7, 0));
    assert_eq!(widget.selected_text(), "😀");

    // Selecting from continuation cell 3 ('本') through 'e\u{301}' preserves full glyphs and mark.
    widget.select((3, 0), (8, 0));
    assert_eq!(widget.selected_text(), "本語😀e\u{301}");

    assert!(!paint(&widget, bounds).is_empty());
}

#[test]
fn wide_prompt_fold_badge_and_file_link_after_fold_align_correctly() {
    let mut widget = TerminalWidget::new(50, 6);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let opened_ref = opened.clone();
    widget.set_profile(None, Some("/repo"));
    widget.set_link_file_exists(|p| p.replace('\\', "/").ends_with("/repo/src/main.rs"));
    widget.set_on_file_link(move |link| opened_ref.borrow_mut().push(link));

    // Block 0 has wide glyphs in its command so the collapsed badge must sit past cell columns.
    widget.feed(
        "\x1b]133;A\x07$ \x1b]133;B\x07echo 日本語😀\r\n\x1b]133;C\x07line0\r\nline1\r\nline2\r\n\x1b]133;D;0\x07"
            .as_bytes(),
    );
    // Block 1 contains a clickable file link after block 0's folded output.
    widget.feed(
        b"\x1b]133;A\x07$ \x1b]133;B\x07check\r\n\x1b]133;C\x07src/main.rs(12,4): error\r\n\x1b]133;D;1\x07",
    );
    for i in 2..10 {
        widget.feed(&command_bytes(i, &[format!("tail-{i}")]));
    }
    let bounds = sized_bounds(&widget, 50, 6);
    let mut ctx = context(bounds);
    widget.tick(&mut ctx, 0.016);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, bounds).is_empty());

    // Expand block 1 only so its link row is visible while block 0 stays folded above it.
    let block1 = widget.blocks()[1];
    assert!(widget.block_collapsed(&block1));
    widget.toggle_block_collapse(&block1);
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    // Row 0: block 0 prompt; row 1: block 1 prompt; row 2: "src/main.rs(12,4): error"
    let link_pt = cell_center(&widget, bounds, 2, 4);
    widget.event(
        &mut ctx,
        &pointer(Phase::Down, link_pt, MouseButton::Left, primary()),
    );
    widget.event(
        &mut ctx,
        &pointer(Phase::Up, link_pt, MouseButton::Left, primary()),
    );
    let links = opened.borrow();
    assert_eq!(
        links.len(),
        1,
        "expected primary-click to hit link row after fold"
    );
    assert_eq!((links[0].line, links[0].column), (12, 4));
    assert!(links[0].file.as_deref().unwrap().ends_with("main.rs"));
}

#[test]
fn alternate_screen_and_images_behave_cleanly_with_folds_present() {
    let picture = |id: u32| format!("\x1b_Ga=T,f=32,s=1,v=1,i={id},c=2,r=2;/wAA/w==\x1b\\");
    let mut widget = TerminalWidget::new(40, 6);
    for index in 0..10 {
        let mut bytes =
            format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{index}\r\n\x1b]133;C\x07").into_bytes();
        if index == 0 {
            bytes.extend_from_slice(picture(7).as_bytes());
        }
        bytes.extend_from_slice(
            format!("\r\nout{index}-0\r\nout{index}-1\r\n\x1b]133;D;0\x07").as_bytes(),
        );
        widget.feed(&bytes);
    }
    let bounds = sized_bounds(&widget, 40, 6);
    let mut ctx = context(bounds);
    widget.tick(&mut ctx, 0.016);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, bounds).is_empty());

    // Enter alternate screen while main-screen blocks are folded and scrolled up.
    widget.feed(b"\x1b[?1049hALT TOP\r\nALT SECOND");
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.scrolled(), 0);
    let alt_text = widget.accessible_state().text;
    assert!(alt_text.contains("ALT TOP"), "{alt_text:?}");
    assert!(alt_text.contains("ALT SECOND"), "{alt_text:?}");
    assert!(!paint(&widget, bounds).is_empty());

    // Return to main screen.
    widget.feed(b"\x1b[?1049l");
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, bounds).is_empty());
}

#[test]
fn follow_output_scroll_hold_callbacks_and_find_reveal_in_folds() {
    let (mut widget, mut ctx, bounds) = pane_with_blocks(12, 3, 40, 6);
    let seen_bytes = Rc::new(RefCell::new(0usize));
    let seen_ref = seen_bytes.clone();
    widget.set_on_output(move |b| *seen_ref.borrow_mut() += b.len());
    let titles = Rc::new(RefCell::new(Vec::new()));
    let titles_ref = titles.clone();
    widget.set_on_title(move |t| titles_ref.borrow_mut().push(t.to_owned()));

    // At bottom, output follows automatically.
    widget.feed(b"\x1b]2;build-log\x07bottom line\r\n");
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.scrolled(), 0);
    assert!(widget.accessible_state().text.contains("bottom line"));
    assert!(*seen_bytes.borrow() > 0);
    assert_eq!(*titles.borrow(), vec!["build-log".to_owned()]);

    // While scrolled up with folded blocks below, feeding output holds the visible top line.
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.scroll_by(-2);
    let held_top = first_visible_line(&widget);
    widget.feed(b"new0\r\nnew1\r\nnew2\r\n");
    widget.tick(&mut ctx, 0.016);
    assert_eq!(first_visible_line(&widget), held_top);

    // Find inside a folded block reveals it and selects the match.
    assert!(widget.find("out4-1") >= 1);
    assert_eq!(widget.selected_text(), "out4-1");
    assert!(widget.accessible_state().text.contains("out4-1"));
    assert!(!paint(&widget, bounds).is_empty());
}

#[test]
fn secret_prompts_and_ghost_sanitization_guard_sensitive_input() {
    let mut widget = TerminalWidget::new(60, 4);
    widget.feed(b"[sudo] password for alice: ");
    assert!(widget.at_secret_prompt("hunter2"));
    assert!(is_secret_prompt("[sudo] password for alice:", ""));
    assert!(!was_echoed("hunter2", "[sudo] password for alice: "));
    assert!(is_secret("hunter2", "[sudo] password for alice: "));

    // Marked shell prompt with "password" in its text is not treated as a secret prompt.
    let mut marked = TerminalWidget::new(60, 4);
    marked.feed(b"\x1b]133;A\x07~/password: \x1b]133;B\x07");
    assert!(!marked.row_asks_for_secret("~/password:", ""));

    // Alternate screen never triggers secret-prompt detection.
    widget.feed(b"\x1b[?1049hPassword: ");
    assert!(!widget.at_secret_prompt("hunter2"));

    // Ghost sanitizer rejects ESC and C1 controls and flattens newlines.
    assert_eq!(clean_ghost(Some("echo\r\nhi")), Some("echo hi".to_owned()));
    assert_eq!(clean_ghost(Some("bad\x1b[31m")), None);
    assert_eq!(clean_ghost(Some("bad\u{9b}31m")), None);
}

#[test]
fn prompt_history_navigation_works_through_line_program() {
    struct SimpleHost;
    impl LineHost for SimpleHost {
        fn prompt(&self) -> String {
            "> ".to_owned()
        }
        fn line(&mut self, given: &str, out: &mut LineWriter) {
            out.write(&format!("ran:{given}\n"));
        }
    }

    let mut program = LineProgram::new(SimpleHost);
    program.set_history(vec!["first-cmd".to_owned(), "second-cmd".to_owned()]);
    let mut widget = TerminalWidget::new(40, 6);
    widget.attach_program(Box::new(program));
    let bounds = sized_bounds(&widget, 40, 6);
    let mut ctx = context(bounds);

    widget.event(&mut ctx, &key_event(Key::Up, NONE));
    assert_eq!(first_visible_line(&widget), "> second-cmd");
    widget.event(&mut ctx, &key_event(Key::Up, NONE));
    assert_eq!(first_visible_line(&widget), "> first-cmd");
    widget.event(&mut ctx, &key_event(Key::Down, NONE));
    assert_eq!(first_visible_line(&widget), "> second-cmd");
    widget.event(&mut ctx, &key_event(Key::Down, NONE));
    assert_eq!(first_visible_line(&widget), ">");
}

#[test]
fn drop_paths_quote_per_shell_reject_controls_and_clear_hover() {
    let mut widget = TerminalWidget::new(60, 4);
    let bridge = InMemoryTerminalBridge::new(8, 8);
    widget.attach_bridge(bridge.clone());
    let bounds = sized_bounds(&widget, 60, 4);
    let mut ctx = context(bounds);
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"\x1b[?2004h");

    widget.set_drag_hover(Some(2));
    assert_eq!(widget.drag_hover(), Some(2));
    widget.set_shell_quoting(Quoting::Posix);
    assert!(widget.drop_paths(["/tmp/a b", "/tmp/日本語.txt"]));
    assert_eq!(widget.drag_hover(), None);
    let sent = String::from_utf8(bridge.drain_input()).unwrap();
    assert_eq!(sent, "\x1b[200~'/tmp/a b' /tmp/日本語.txt \x1b[201~");

    // Control characters are refused; mixed drops skip unsafe entries without emitting newlines.
    assert!(!widget.drop_paths(["/tmp/bad\nrm", "/tmp/b\rc", "esc\x1b[31m"]));
    assert!(bridge.drain_input().is_empty());
    assert!(widget.drop_paths(["/tmp/ok", "/tmp/bad\nrm"]));
    let mixed = String::from_utf8(bridge.drain_input()).unwrap();
    assert_eq!(mixed, "\x1b[200~/tmp/ok \x1b[201~");
    assert!(!mixed.contains('\n') && !mixed.contains('\r'));

    // Ended pane refuses drops.
    widget.mark_ended(0);
    assert!(!widget.drop_paths(["/tmp/a"]));
    assert!(bridge.drain_input().is_empty());
}
