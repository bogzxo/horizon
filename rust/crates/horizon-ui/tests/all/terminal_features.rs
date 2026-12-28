//! Regression sources for the terminal pane's ports of the C# `TerminalDroppedPaths`, `TerminalSmartBlocks`,
//! `TerminalLigatures` and `TerminalView.Minimap`, run through a real pane, its emulator and its transport:
//! dropped files typed quoted and never run, command blocks folded and timed, the header kept over a long output,
//! the minimap taking its columns and scrolling the view, ligatures cut under the cursor, wide cells, colour and
//! resizing. The pure rules have their own tests in `horizon-terminal` (`dropped`, `smart_blocks`, `minimap`), and
//! the ones that need an `EventCtx`'s actions or clipboard are in `terminal_widget/features_tests.rs`.
use horizon_core::{Rect, Vec2};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Modifiers, MouseButton, Phase, Pointer};
use horizon_terminal::{dropped::Quoting, host::InMemoryTerminalBridge, minimap};
use horizon_ui::{
    EventCtx, Paint, Theme, Widget,
    terminal_widget::{FeatureSettings, LigatureRun, TerminalWidget},
};

fn context() -> EventCtx {
    let bounds = Rect::new(0., 0., 640., 320.);
    EventCtx::new(bounds, bounds, true, false, false, true, Font::mono())
}

fn paint(widget: &TerminalWidget, ctx: &EventCtx) -> Canvas {
    let mut canvas = Canvas::new();
    widget.paint(&mut Paint {
        canvas: &mut canvas,
        font: &ctx.font,
        theme: &Theme::default(),
        bounds: ctx.bounds,
        viewport: ctx.bounds,
        scale: 1.,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    });
    canvas
}

fn pointer(phase: Phase, at: Vec2) -> Event {
    Event {
        time: 0.,
        event: InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
        modifiers: Modifiers::default(),
        mouse: at,
    }
}

/// One command as the shell integration marks it: the prompt, what was typed, the output rows, the exit.
fn command(index: usize, lines: usize, exit: i32) -> Vec<u8> {
    let mut text = format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{index}\r\n\x1b]133;C\x07");
    for line in 0..lines {
        text.push_str(&format!("out{index}-{line}\r\n"));
    }
    text.push_str(&format!("\x1b]133;D;{exit}\x07"));
    text.into_bytes()
}

/// A pane with the marks of `count` commands of two lines each, ticked so it knows its blocks.
fn pane_with_commands(count: usize) -> (TerminalWidget, EventCtx) {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    for index in 0..count {
        widget.feed(&command(index, 2, 0));
    }
    widget.tick(&mut ctx, 0.016);
    (widget, ctx)
}

fn typed_by_the_pane(bridge: &InMemoryTerminalBridge) -> String {
    String::from_utf8(bridge.drain_input()).unwrap()
}

/* Dropped paths */

#[test]
fn dropped_files_are_typed_quoted_for_the_shell_between_the_marks_of_a_bracketed_paste() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let bridge = InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"\x1b[?2004h");

    widget.set_shell_quoting(Quoting::Posix);
    assert!(widget.drop_paths(["/home/me/a.cs", "/home/me/my code/b.cs"]));
    assert_eq!(
        typed_by_the_pane(&bridge),
        "\x1b[200~/home/me/a.cs '/home/me/my code/b.cs' \x1b[201~"
    );

    widget.set_shell_quoting(Quoting::PowerShell);
    assert!(widget.drop_paths(["C:\\it's here\\a.cs"]));
    assert_eq!(
        typed_by_the_pane(&bridge),
        "\x1b[200~'C:\\it''s here\\a.cs' \x1b[201~"
    );

    widget.set_shell_quoting(Quoting::Cmd);
    assert!(widget.drop_paths(["C:\\my code\\a.cs"]));
    assert_eq!(
        typed_by_the_pane(&bridge),
        "\x1b[200~\"C:\\my code\\a.cs\" \x1b[201~"
    );

    widget.set_shell_quoting(Quoting::Wsl);
    assert!(widget.drop_paths(["D:\\my files\\a.cs"]));
    assert_eq!(
        typed_by_the_pane(&bridge),
        "\x1b[200~'/mnt/d/my files/a.cs' \x1b[201~"
    );
}

#[test]
fn a_drop_without_bracketed_paste_is_the_bare_text_and_never_a_newline() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let bridge = InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    widget.tick(&mut ctx, 0.016);
    widget.set_shell_quoting(Quoting::Posix);
    assert!(widget.drop_path(std::path::Path::new("/tmp/日本 語/ファイル.txt")));
    let typed = typed_by_the_pane(&bridge);
    assert_eq!(typed, "'/tmp/日本 語/ファイル.txt' ");
    assert!(!typed.contains('\n') && !typed.contains('\r'));
}

#[test]
fn a_path_that_could_run_something_is_not_typed_at_all() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let bridge = InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    widget.tick(&mut ctx, 0.016);
    widget.set_shell_quoting(Quoting::Posix);
    assert!(!widget.drop_paths(["a\nrm -rf /", "b\rc", "esc\u{1b}[31m"]));
    assert!(bridge.drain_input().is_empty());
    assert!(!widget.drop_paths(Vec::<&str>::new()));
    assert!(bridge.drain_input().is_empty());
}

#[test]
fn a_pane_whose_program_ended_takes_no_drop() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let bridge = InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    bridge.push_event(horizon_terminal::host::TerminalEvent::Exit(Some(0)));
    widget.tick(&mut ctx, 0.016);
    assert!(widget.ended_with().is_some());
    assert!(!widget.drop_paths(["/tmp/a"]));
    assert!(bridge.drain_input().is_empty());
}

#[test]
fn the_quoting_follows_the_shell_that_was_started_unless_it_was_chosen() {
    let mut widget = TerminalWidget::new(80, 24);
    widget.set_shell_command("wsl-ubuntu", "");
    assert_eq!(widget.shell_quoting(), Quoting::Wsl);
    widget.set_shell_command("", "cmd.exe /k");
    assert_eq!(widget.shell_quoting(), Quoting::Cmd);
    widget.set_shell_quoting(Quoting::Posix);
    widget.set_shell_command("", "powershell.exe");
    assert_eq!(widget.shell_quoting(), Quoting::Posix);
}

#[test]
fn the_pane_shows_what_letting_go_would_do_while_files_are_held_over_it() {
    let mut widget = TerminalWidget::new(80, 24);
    let ctx = context();
    assert_eq!(widget.drag_hover(), None);
    let plain = paint(&widget, &ctx);
    widget.set_drag_hover(Some(3));
    assert_eq!(widget.drag_hover(), Some(3));
    let hovered = paint(&widget, &ctx);
    assert!(!plain.is_empty() && !hovered.is_empty());
    widget.set_shell_quoting(Quoting::Posix);
    widget.drop_paths(["/tmp/a"]);
    assert_eq!(widget.drag_hover(), None);
}

/* Smart blocks */

#[test]
fn a_block_scrolled_into_history_folds_to_its_prompt_and_opens_again() {
    let (mut widget, mut ctx) = pane_with_commands(60);
    let blocks = widget.blocks();
    assert!(blocks.len() >= 60);
    let first = blocks[0];
    assert_eq!(widget.command_of(&first), "cmd0");
    assert_eq!(widget.output_of(&first), "out0-0\nout0-1");
    assert!(!widget.block_collapsed(&first));
    assert!(widget.hidden_rows().is_empty());

    assert!(widget.toggle_block_collapse(&first));
    assert!(widget.block_collapsed(&first));
    // Its two output rows, after the prompt row the header stays on
    assert_eq!(widget.hidden_rows(), &[(1, 2)]);

    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, &ctx).is_empty());

    assert!(!widget.toggle_block_collapse(&first));
    assert!(widget.hidden_rows().is_empty());

    widget.collapse_all_blocks();
    assert!(!widget.hidden_rows().is_empty());
    widget.expand_all_blocks();
    assert!(widget.hidden_rows().is_empty());
}

#[test]
fn the_rows_on_the_screen_are_the_programs_and_never_fold() {
    let (mut widget, _ctx) = pane_with_commands(60);
    let blocks = widget.blocks();
    let last = *blocks.last().unwrap();
    assert!(!widget.toggle_block_collapse(&last));
    widget.collapse_all_blocks();
    let scrollback = widget.source().scrollback_len();
    assert!(
        widget
            .hidden_rows()
            .iter()
            .all(|&(_, end)| end < scrollback)
    );
}

#[test]
fn blocks_switched_off_never_fold() {
    let (mut widget, _ctx) = pane_with_commands(60);
    widget.set_smart_blocks(false);
    assert!(!widget.smart_blocks());
    let first = widget.blocks()[0];
    assert!(!widget.toggle_block_collapse(&first));
    widget.collapse_all_blocks();
    assert!(widget.hidden_rows().is_empty());
}

#[test]
fn a_command_the_pane_saw_run_has_its_time_and_one_it_found_finished_has_none() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    // Something that ran before the pane watched
    widget.feed(&command(0, 1, 0));
    widget.tick(&mut ctx, 0.016);
    let before = widget.blocks()[0];
    assert_eq!(widget.block_duration(&before), None);

    // One it saw start and finish: 2 s between its output beginning and the exit being said
    widget.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07slow\r\n");
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"\x1b]133;C\x07working\r\n");
    widget.tick(&mut ctx, 0.5);
    widget.feed(b"\x1b]133;D;0\x07");
    widget.tick(&mut ctx, 2.0);
    let slow = *widget.blocks().last().unwrap();
    assert_eq!(widget.command_of(&slow), "slow");
    let took = widget.block_duration(&slow).expect("seen start and end");
    assert!(
        took.as_secs_f64() > 1.9 && took.as_secs_f64() < 2.2,
        "{took:?}"
    );
    // Later ticks don't stretch a finished command's time
    widget.tick(&mut ctx, 10.0);
    let later = widget.block_duration(&slow).unwrap();
    assert!((later.as_secs_f64() - took.as_secs_f64()).abs() < 0.01);
}

#[test]
fn a_failed_block_offers_the_agent_and_a_good_one_does_not() {
    use horizon_ui::terminal_widget::BlockActionKind;
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    widget.feed(&command(0, 1, 0));
    widget.feed(&command(1, 1, 2));
    widget.tick(&mut ctx, 0.016);
    let blocks = widget.blocks();
    let good = widget.block_actions(&blocks[0]);
    let bad = widget.block_actions(&blocks[1]);
    assert!(
        good.iter()
            .all(|a| a.kind != BlockActionKind::AskAgentToFix)
    );
    assert!(bad.iter().any(|a| a.kind == BlockActionKind::AskAgentToFix));
    assert!(bad.iter().any(|a| a.kind == BlockActionKind::CopyCommand));
}

#[test]
fn the_header_of_a_long_command_stays_over_its_output_and_goes_at_the_bottom() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cargo test\r\n\x1b]133;C\x07");
    for line in 0..150 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    widget.feed(b"\x1b]133;D;1\x07");
    widget.tick(&mut ctx, 0.016);
    assert!(widget.sticky_header().is_none(), "at the bottom");

    let scrollback = widget.source().scrollback_len();
    assert!(scrollback > 60);
    // The top of the view is row 30, inside the output, with the prompt row far above
    widget.scroll_by((scrollback - 30) as isize);
    widget.tick(&mut ctx, 0.016);
    let header = widget.sticky_header().expect("header over the output");
    assert_eq!(header.command, "cargo test");
    assert!(header.has_error);
    assert!(!header.actions.is_empty());
    assert!(!paint(&widget, &ctx).is_empty());

    widget.scroll_to_bottom();
    widget.tick(&mut ctx, 0.016);
    assert!(widget.sticky_header().is_none());
}

/* The minimap */

#[test]
fn the_minimap_takes_its_columns_at_once_and_is_drawn_after_two_screens() {
    let (mut widget, mut ctx) = pane_with_commands(2);
    assert!(!widget.minimap());
    let wide = widget.source().columns();
    widget.set_minimap(true);
    widget.tick(&mut ctx, 0.016);
    assert!(!widget.minimap_up(), "nothing has gone off the top yet");
    assert_eq!(widget.minimap_bounds(ctx.bounds), Rect::default());
    let beside = widget.source().columns();
    assert!(beside < wide);

    for index in 2..80 {
        widget.feed(&command(index, 2, 0));
    }
    widget.tick(&mut ctx, 0.016);
    let rows = widget.source().rows();
    assert!(widget.source().scrollback_len() > rows * minimap::AFTER_SCREENS);
    assert!(widget.minimap_up());
    // A program that runs doesn't get another size because of it, and Git Bash can lose a letter after that.
    assert_eq!(widget.source().columns(), beside);

    let map = widget.minimap_bounds(ctx.bounds);
    assert!(map.width > 0. && map.height > 0.);
    assert!((map.width - minimap::WIDTH).abs() <= 1.0);
    assert!(map.right() < ctx.bounds.right());
    assert!(!paint(&widget, &ctx).is_empty());
    assert!(widget.minimap_rows_drawn() > 0);

    // Off again, the cells have the width back
    widget.set_minimap(false);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.source().columns(), wide);
    assert_eq!(widget.minimap_bounds(ctx.bounds), Rect::default());
}

#[test]
fn pressing_and_dragging_the_minimap_scrolls_the_view() {
    let (mut widget, mut ctx) = pane_with_commands(80);
    widget.set_minimap(true);
    widget.tick(&mut ctx, 0.016);
    assert!(widget.minimap_up());
    let _ = paint(&widget, &ctx);
    let map = widget.minimap_bounds(ctx.bounds);
    let scrollback = widget.source().scrollback_len();
    assert_eq!(widget.scrolled(), 0);

    let near_top = Vec2::new(map.x + map.width * 0.5, map.y + 2.0);
    widget.event(&mut ctx, &pointer(Phase::Down, near_top));
    assert!(widget.scrolled() > scrollback / 2, "{}", widget.scrolled());

    let at_top = widget.scrolled();
    let near_bottom = Vec2::new(near_top.x, map.bottom() - 2.0);
    widget.event(&mut ctx, &pointer(Phase::Move, near_bottom));
    assert!(widget.scrolled() < at_top);
    widget.event(&mut ctx, &pointer(Phase::Up, near_bottom));

    // Moving after the release doesn't drag
    let kept = widget.scrolled();
    widget.event(&mut ctx, &pointer(Phase::Move, near_top));
    assert_eq!(widget.scrolled(), kept);
}

#[test]
fn a_full_screen_program_keeps_the_map_it_had_and_draws_it_without_history_of_its_own() {
    let (mut widget, mut ctx) = pane_with_commands(80);
    widget.set_minimap(true);
    widget.tick(&mut ctx, 0.016);
    assert!(widget.minimap_up());
    widget.feed(b"\x1b[?1049hfull screen");
    widget.tick(&mut ctx, 0.016);
    assert!(widget.minimap_up());
    assert!(!paint(&widget, &ctx).is_empty());
    widget.feed(b"\x1b[?1049l");
    widget.tick(&mut ctx, 0.016);
    assert!(widget.minimap_up());
}

#[test]
fn the_minimap_needs_room_for_cells_beside_it() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.set_minimap(true);
    widget.tick(&mut ctx, 0.016);
    for index in 0..80 {
        widget.feed(&command(index, 2, 0));
    }
    // Narrow: the map stays away, the cells keep the width
    ctx.bounds = Rect::new(0., 0., 120., 320.);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.minimap_bounds(ctx.bounds), Rect::default());
    assert!(widget.source().columns() >= 2);
}

/* Ligatures */

/// A pane in a font that joins `->` and `=>` into one glyph. Cascadia Mono, the editor's code font, does not (it is
/// the variant without programming ligatures: measured, it shapes one glyph to a character), Inter does, so it
/// stands for the table of the C# `LigatureShaperTests` that maps those two sequences.
fn ligature_pane() -> (TerminalWidget, EventCtx) {
    let mut widget = TerminalWidget::new(80, 24);
    widget.set_font(Font::inter());
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    (widget, ctx)
}

#[test]
fn operators_join_into_ligatures_and_the_one_under_the_cursor_is_cut() {
    let (mut widget, mut ctx) = ligature_pane();
    assert!(widget.ligatures() && widget.split_ligatures_at_cursor());
    widget.feed(b"git log -> a => b\r\n");
    let row = widget.source().scrollback_len();
    assert_eq!(
        widget.ligature_runs(row),
        vec![
            LigatureRun {
                start: 8,
                length: 2
            },
            LigatureRun {
                start: 13,
                length: 2
            }
        ]
    );

    // The cursor inside the first one, on its row: it falls apart so the caret can sit between its characters
    widget.feed(b"\x1b[1;10H");
    assert_eq!(
        widget.ligature_runs(row),
        vec![LigatureRun {
            start: 13,
            length: 2
        }]
    );
    widget.set_split_ligatures_at_cursor(false);
    assert_eq!(widget.ligature_runs(row).len(), 2);

    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, &ctx).is_empty());
}

#[test]
fn a_font_without_ligatures_has_no_runs_whatever_the_setting() {
    let mut widget = TerminalWidget::new(80, 24);
    widget.set_font(Font::cascadia_mono());
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"git log -> a => b\r\n");
    let row = widget.source().scrollback_len();
    assert!(widget.ligatures());
    assert!(widget.ligature_runs(row).is_empty());
}

#[test]
fn ligatures_off_shape_every_cell_alone() {
    let (mut widget, _ctx) = ligature_pane();
    widget.feed(b"a -> b\r\n");
    let row = widget.source().scrollback_len();
    assert!(!widget.ligature_runs(row).is_empty());
    widget.set_ligatures(false);
    assert!(widget.ligature_runs(row).is_empty());
    widget.set_ligatures(true);
    assert!(!widget.ligature_runs(row).is_empty());
}

#[test]
fn a_wide_character_cuts_a_run_and_the_columns_stay_the_cells() {
    let (mut widget, mut ctx) = ligature_pane();
    widget.feed("a漢b->c\r\n".as_bytes());
    let row = widget.source().scrollback_len();
    // a, the two cells of 漢, b: the arrow starts at column 4
    assert_eq!(
        widget.ligature_runs(row),
        vec![LigatureRun {
            start: 4,
            length: 2
        }]
    );
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, &ctx).is_empty());
}

#[test]
fn colour_changes_split_the_text_and_the_ligature_with_them() {
    let (mut widget, mut ctx) = ligature_pane();
    widget.feed(b"\x1b[31m-\x1b[0m> \x1b[32m=>\x1b[0m\r\n");
    widget.tick(&mut ctx, 0.016);
    assert!(!paint(&widget, &ctx).is_empty());
}

/* Settings and style */

#[test]
fn the_settings_of_the_features_are_applied_together_and_read_back() {
    let mut widget = TerminalWidget::new(80, 24);
    assert!(!widget.minimap());
    assert!(widget.ligatures() && widget.smart_blocks());
    widget.apply_features(&FeatureSettings {
        minimap: true,
        ligatures: false,
        split_ligatures_at_cursor: false,
        smart_blocks: false,
        shell_quoting: Some(Quoting::Cmd),
    });
    assert!(widget.minimap());
    assert!(!widget.ligatures());
    assert!(!widget.split_ligatures_at_cursor());
    assert!(!widget.smart_blocks());
    assert_eq!(widget.shell_quoting(), Quoting::Cmd);
}

#[test]
fn a_change_of_font_size_and_a_resize_keep_the_folds_on_their_blocks() {
    let (mut widget, mut ctx) = pane_with_commands(60);
    let first = widget.blocks()[0];
    assert!(widget.toggle_block_collapse(&first));

    widget.set_font_size(18.0);
    widget.tick(&mut ctx, 0.016);
    assert!(widget.block_collapsed(&widget.blocks()[0]));
    assert!(!paint(&widget, &ctx).is_empty());

    ctx.bounds = Rect::new(0., 0., 480., 240.);
    widget.tick(&mut ctx, 0.016);
    let after = widget.blocks()[0];
    assert!(widget.block_collapsed(&after));
    assert!(!widget.hidden_rows().is_empty());
    assert!(!paint(&widget, &ctx).is_empty());
}

#[test]
fn a_new_source_forgets_the_folds_of_the_old_one() {
    let (mut widget, _ctx) = pane_with_commands(60);
    let first = widget.blocks()[0];
    assert!(widget.toggle_block_collapse(&first));
    widget.set_source(Box::new(horizon_ui::terminal_widget::EmulatorSource::new(
        80, 24,
    )));
    assert!(widget.hidden_rows().is_empty());
    assert!(widget.sticky_header().is_none());
}
