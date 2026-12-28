//! The actions and the clipboard the features put in an `EventCtx`, which only this crate can read: a block's
//! buttons on the header, the copy of a command or its output, and the host actions for what the pane never types.
use super::*;
use horizon_input::{Event, InputEvent, Modifiers, MouseButton, Phase, Pointer};

fn context() -> EventCtx {
    let bounds = Rect::new(0., 0., 640., 320.);
    EventCtx::new(bounds, bounds, true, false, false, true, Font::mono())
}

fn press(at: Vec2) -> Event {
    Event {
        time: 0.,
        event: InputEvent::Pointer(Pointer::mouse(Phase::Down, at, MouseButton::Left)),
        modifiers: Modifiers::default(),
        mouse: at,
    }
}

fn moved(at: Vec2) -> Event {
    Event {
        event: InputEvent::Pointer(Pointer::mouse(Phase::Move, at, MouseButton::Left)),
        ..press(at)
    }
}

/// A pane with one finished command that failed, then the next prompt and enough later rows for the command to be in
/// the history, its rows (`first` and `second`) the only ones that belong to it.
fn pane() -> (TerminalWidget, EventCtx) {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    widget.tick(&mut ctx, 0.016);
    widget.feed(
        b"\x1b]133;A\x07$ \x1b]133;B\x07make all\r\n\x1b]133;C\x07first\r\nsecond\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ ",
    );
    for line in 0..80 {
        widget.feed(format!("later {line}\r\n").as_bytes());
    }
    widget.tick(&mut ctx, 0.016);
    // What the sizing said is not what these tests are about
    let _ = ctx.take_actions();
    (widget, ctx)
}

#[test]
fn copying_a_block_puts_its_command_or_its_output_on_the_clipboard() {
    let (mut widget, mut ctx) = pane();
    let block = widget.blocks()[0];
    widget.block_action(&mut ctx, &block, BlockActionKind::CopyCommand);
    assert_eq!(ctx.take_clipboard().as_deref(), Some("make all"));
    widget.block_action(&mut ctx, &block, BlockActionKind::CopyOutput);
    assert_eq!(ctx.take_clipboard().as_deref(), Some("first\nsecond"));
    assert!(ctx.take_actions().is_empty());
}

#[test]
fn what_runs_or_asks_an_agent_goes_to_the_host_and_is_never_typed() {
    let (mut widget, mut ctx) = pane();
    let bridge = horizon_terminal::host::InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    let block = widget.blocks()[0];
    widget.block_action(&mut ctx, &block, BlockActionKind::Rerun);
    widget.block_action(&mut ctx, &block, BlockActionKind::AskAgentToFix);
    assert_eq!(
        ctx.take_actions(),
        vec![
            Action::Custom(format!("{ACTION_BLOCK_PREFIX}rerun:{}", block.prompt_row)),
            Action::Custom(format!(
                "{ACTION_BLOCK_PREFIX}ask_agent_to_fix:{}",
                block.prompt_row
            )),
        ]
    );
    assert!(bridge.drain_input().is_empty());
}

#[test]
fn the_fold_action_folds_and_the_command_on_top_leads_back_to_its_line() {
    let (mut widget, mut ctx) = pane();
    let block = widget.blocks()[0];
    widget.block_action(&mut ctx, &block, BlockActionKind::ToggleCollapse);
    assert!(widget.block_collapsed(&block));
    widget.block_action(&mut ctx, &block, BlockActionKind::ToggleCollapse);
    assert!(!widget.block_collapsed(&block));

    // Up in the output of the block its command is on top of the view, and a press on it goes there.
    widget.scroll_to_bottom();
    let scrollback = widget.source().scrollback_len();
    widget.scroll_by((scrollback - 1) as isize);
    widget.tick(&mut ctx, 0.016);
    let header = widget.sticky_header().expect("a command on top");
    assert_eq!(header.block.prompt_row, block.prompt_row);
    let area = widget.with_blocks(ctx.bounds, |layout| layout.head.as_ref().map(|head| head.area)).expect("laid out");
    widget.event(&mut ctx, &press(area.center()));
    assert!(ctx.consumed());
    assert!(widget.sticky_header().is_none());
    assert_eq!(widget.abs_row(0), block.prompt_row);
}

/// A pane 900 pixels wide with these commands: what each wrote and the code it ended with.
fn pane_with(commands: &[(&str, &str, Option<i32>)]) -> (TerminalWidget, EventCtx) {
    let mut widget = TerminalWidget::new(80, 20);
    let clock = std::rc::Rc::new(std::cell::Cell::new(0.0_f64));
    let seconds = clock.clone();
    widget.set_time(move || seconds.get(), || "10:31".to_owned());
    let bounds = Rect::new(0.0, 0.0, 900.0, 500.0);
    let mut ctx = context_of(bounds);
    widget.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
    widget.tick(&mut ctx, 0.016);
    for (command, wrote, exit) in commands {
        widget.feed(format!("{command}\r\n\x1b]133;C\x07{wrote}").as_bytes());
        widget.tick(&mut ctx, 0.016);
        clock.set(clock.get() + if exit.is_some() { 1.9 } else { 14.5 * 60.0 });
        if let Some(exit) = exit {
            widget.feed(format!("\x1b]133;D;{exit}\x07\x1b]133;A\x07$ \x1b]133;B\x07").as_bytes());
        }
        widget.tick(&mut ctx, 0.016);
    }
    (widget, ctx)
}

/// PSReadLine goes to the next row by itself, so the terminal sees no line that is wrapped there.
#[test]
fn a_command_over_several_rows_is_one_however_the_shell_wrote_it() {
    // The prompt takes two columns, and the pane has as many as its place has room for.
    let fits = pane_with(&[]).0.source.columns() - 2;
    let long = format!("echo {} and more", "a".repeat(fits - 5));
    let (first, second) = long.split_at(fits);
    let with_space = format!("echo {} and more", "a".repeat(fits - 6));
    assert_eq!((second, &with_space[fits - 1..fits]), (" and more", " "));
    for (typed, wanted) in [
        (long.clone(), long.as_str()),
        (format!("{first}\r\n{second}"), &long),
        (format!("{}\r\n{}", &with_space[..fits], &with_space[fits..]), &with_space),
        // The next line of a command begins with a sign of the shell.
        ("if (1) {\r\n>> 2 }".to_owned(), "if (1) {"),
        (format!("echo {}\r\n>> 2", "a".repeat(fits - 6)), &format!("echo {}", "a".repeat(fits - 6))),
    ] {
        for wrote in ["there\r\n", ""] {
            let (widget, _) = pane_with(&[(&typed, wrote, Some(0))]);
            assert_eq!(widget.command_of(&widget.blocks()[0]), wanted, "it wrote {wrote:?}");
        }
    }
}

fn words_at_the_right(widget: &TerminalWidget, bounds: Rect) -> Vec<String> {
    widget.with_blocks(bounds, |layout| layout.notes.iter().map(|note| note.says.clone()).collect())
}

/// The names of the buttons on the plate, and the row of the command that it is for.
fn plate_of(widget: &TerminalWidget, bounds: Rect) -> Option<(usize, Vec<&'static str>)> {
    widget.with_blocks(bounds, |layout| {
        let plate = layout.plate.as_ref()?;
        Some((plate.block.prompt_row, plate.buttons.iter().map(|(_, action)| action.label).collect()))
    })
}

#[test]
fn a_command_says_when_it_began_how_long_it_took_and_how_it_ended() {
    let (mut widget, ctx) = pane_with(&[("true", "", Some(0)), ("cargo build", "error\r\n", Some(101)), ("sleep 100", "", None)]);
    let bounds = ctx.bounds;
    let states: Vec<_> = widget.blocks().iter().map(|block| widget.state_of(block)).collect();
    assert_eq!(states, [CommandState::Passed, CommandState::Failed(101), CommandState::Runs]);
    let said = words_at_the_right(&widget, bounds);
    assert_eq!(said, ["10:31, 1.9 s", "10:31, 1.9 s, ended with 101", "runs 14 min"]);
    // Less room leaves the time of day out first, then how long it took, and in the end nothing is said over the command.
    let mut seen = Vec::new();
    for width in (100..900).rev().step_by(20) {
        let narrow = Rect::new(0.0, 0.0, width as f32, 500.0);
        widget.tick(&mut context_of(narrow), 0.016);
        let said = words_at_the_right(&widget, narrow).into_iter().find(|says| says.contains("ended")).unwrap_or_default();
        if seen.last() != Some(&said) {
            seen.push(said);
        }
    }
    assert_eq!(seen, ["10:31, 1.9 s, ended with 101", "1.9 s, ended with 101", "ended with 101", ""]);
}

#[test]
fn a_command_that_ran_tests_says_how_many_passed() {
    let ran = "ok the_gate_opens\r\nok the_lamp_goes_out\r\n2 passed\r\n";
    let failed = "test result: FAILED. 4 passed; 1 failed; 0 ignored\r\n";
    let commands = [("hidl test", ran, Some(0)), ("cargo test", failed, Some(101)), ("cat log.txt", ran, Some(0)), ("cargo test", "error\r\n", Some(101))];
    let (widget, ctx) = pane_with(&commands);
    let said = words_at_the_right(&widget, ctx.bounds);
    assert_eq!(said, ["10:31, 1.9 s, 2 passed", "10:31, 1.9 s, 1 failed, 4 passed", "10:31, 1.9 s", "10:31, 1.9 s, ended with 101"]);
}

/// The line at the left of the last block: from which row of the view to which, both in it.
fn line_of_the_last(widget: &TerminalWidget, bounds: Rect) -> [usize; 2] {
    let area = widget.with_blocks(bounds, |layout| layout.lines.last().map(|(area, _)| *area)).expect("a line");
    let row_at = |y: f32| ((y - widget.origin(bounds).y) / widget.cell_size().y) as usize;
    [row_at(area.y), row_at(area.bottom())]
}

#[test]
fn the_line_of_a_command_that_runs_goes_down_with_what_it_writes() {
    let (mut widget, mut ctx) = pane_with(&[("ls", "one\r\n", Some(0)), ("ping -t here", "", None)]);
    let bounds = ctx.bounds;
    let first = widget.blocks()[1].prompt_row;
    assert_eq!(line_of_the_last(&widget, bounds), [first, first + 1]);
    // The shell says nothing about any of it.
    for count in 1..=5 {
        widget.feed(format!("answer {count}\r\n").as_bytes());
        widget.tick(&mut ctx, 0.016);
        assert_eq!(line_of_the_last(&widget, bounds), [first, first + 1 + count]);
    }
    // And once it wrote more than there is room for, the line goes through the whole view.
    for count in 0..60 {
        widget.feed(format!("answer {count}\r\n").as_bytes());
    }
    widget.tick(&mut ctx, 0.016);
    let rows = widget.source().rows();
    assert_eq!(line_of_the_last(&widget, bounds), [0, rows - 1]);
}

#[test]
fn what_a_program_writes_can_be_read_on_a_light_and_a_dark_ground() {
    use crate::theme::{READABLE_CONTRAST, contrast_ratio};
    let widget = TerminalWidget::new(80, 20);
    let cell = |ch: char, fg: TermColor, bg: TermColor| {
        let mut cell = TermCell { ch, ..TermCell::default() };
        (cell.style.fg, cell.style.bg) = (fg, bg);
        cell
    };
    for theme in [Theme::solstice_light(), Theme::solstice_dark(), Theme::light(), Theme::dark()] {
        let palette = TerminalPalette::from_theme(&theme);
        let ink_of = |ch, fg, bg| widget.face(&cell(ch, fg, bg), &palette, false, true).ink;
        let grounds = [TermColor::Default, TermColor::Indexed(0), TermColor::Indexed(7), TermColor::Indexed(4), TermColor::Rgb(90, 90, 90)];
        for ground in grounds {
            let below = palette.resolve(ground, false);
            for index in 0..=255 {
                let ratio = contrast_ratio(ink_of('a', TermColor::Indexed(index), ground), below);
                assert!(ratio >= READABLE_CONTRAST - 0.01, "{index} on {ground:?} has {ratio}");
            }
        }
        // A program shades with these, and they are no words.
        assert_eq!(ink_of('█', TermColor::Indexed(0), TermColor::Default), palette.ansi[0]);
        // What reads well is left as it is.
        assert_eq!(ink_of('a', TermColor::Default, TermColor::Default), palette.foreground);
    }
}

#[test]
fn a_search_that_finds_nothing_any_more_leaves_nothing_selected() {
    let (mut widget, _) = pane_with(&[("echo there", "there\r\n", Some(0))]);
    assert!(widget.find("the") > 0);
    assert_eq!(widget.selected_text(), "the");
    assert_eq!(widget.find("thex"), 0);
    assert!(!widget.has_selection());
    // What somebody selected with the mouse stays, also while nothing is found.
    widget.select((0, 0), (2, 0));
    assert_eq!(widget.find("nowhere"), 0);
    assert!(widget.has_selection());
}

#[test]
fn rows_further_apart_keep_their_text_in_the_middle_and_the_grid_fits() {
    let (mut widget, mut ctx) = pane_with(&[("ls", "one\r\n", Some(0))]);
    let (close, base, rows) = (widget.cell_size(), widget.baseline(), widget.source().rows());
    widget.set_line_spacing(1.25);
    let cell = widget.cell_size();
    assert_eq!(cell, Vec2::new(close.x, (widget.font.line_height(widget.font_size) * 1.25).round()));
    // The same room above the text as below it, but for a pixel that can't be halved.
    let above = widget.text_top();
    let below = cell.y - close.y - above;
    assert!(above >= 1.0 && (below - above).abs() <= 1.0, "{above} above and {below} below");
    assert_eq!(widget.baseline(), base + above);
    widget.tick(&mut ctx, 0.016);
    let fits = widget.source().rows();
    assert!(fits < rows && fits as f32 * cell.y <= ctx.bounds.height);
    // A press goes to the row that is seen there.
    assert_eq!(widget.cell_at(ctx.bounds, cell_point(&widget, ctx.bounds, 3, 2)), (2, 3));
    // Rows never lie over each other.
    widget.set_line_spacing(0.5);
    assert_eq!(widget.cell_size(), close);
}

#[test]
fn the_plate_is_on_what_failed_last_until_somebody_points_at_another_command() {
    let (mut widget, mut ctx) = pane_with(&[("ls", "one\r\ntwo\r\n", Some(0)), ("make", "error\r\n", Some(2))]);
    let bounds = ctx.bounds;
    let blocks = widget.blocks();
    let failed = ["Ask Agent", "Run Again", "Copy Output"].to_vec();
    assert_eq!(plate_of(&widget, bounds), Some((blocks[1].prompt_row, failed.clone())));

    let over = |widget: &TerminalWidget, row: usize| cell_point(widget, bounds, row, 1);
    let at = over(&widget, blocks[0].prompt_row + 1);
    widget.event(&mut ctx, &moved(at));
    assert_eq!(plate_of(&widget, bounds), Some((blocks[0].prompt_row, vec!["Run Again", "Copy Output"])));

    // On its way to the plate the pointer may leave the rows of the command, and a press there is the plate's.
    let copy = widget.with_blocks(bounds, |layout| layout.plate.as_ref().map(|plate| plate.buttons[1].0.center())).expect("a plate");
    widget.event(&mut ctx, &moved(copy));
    widget.event(&mut ctx, &press(copy));
    assert_eq!(ctx.take_clipboard().as_deref(), Some("one\ntwo"));
    widget.set_offers_agent(false);
    let at = over(&widget, blocks[1].prompt_row);
    widget.event(&mut ctx, &moved(at));
    assert_eq!(plate_of(&widget, bounds), Some((blocks[1].prompt_row, failed[1..].to_vec())));
}

#[test]
fn the_plate_covers_no_text_that_nobody_points_at() {
    let long = "x".repeat(79);
    let (widget, ctx) = pane_with(&[(&long[..70], &format!("{long}\r\n{long}\r\n"), Some(1))]);
    assert_eq!(plate_of(&widget, ctx.bounds), None);
    let (widget, ctx) = pane_with(&[("make", &format!("{long}\r\n{long}\r\n"), Some(1))]);
    let area = widget.with_blocks(ctx.bounds, |layout| layout.plate.as_ref().map(|plate| plate.area)).expect("beside the command");
    let (row, high) = (widget.origin(ctx.bounds).y, widget.cell_size().y);
    // The rows above and below go on under it, so it stays inside of its own.
    assert!(area.y >= row && area.bottom() <= row + high, "{area:?} is on the command's row at {row}, {high} high");
}

/* Folded blocks against the view: bounds, pointer, copy, eviction, resize, pictures */

fn cell_point(widget: &TerminalWidget, bounds: Rect, row: usize, column: usize) -> Vec2 {
    let cell = widget.cell_size();
    widget.origin(bounds) + Vec2::new((column as f32 + 0.5) * cell.x, (row as f32 + 0.5) * cell.y)
}

/// Bounds that hold exactly this many cells, with the room the pane keeps at its left for the gutter once the shell has
/// said its marks.
fn sized(widget: &TerminalWidget, columns: usize, rows: usize) -> Rect {
    let cell = widget.cell_size();
    Rect::new(
        0.,
        0.,
        columns as f32 * cell.x + widget.left_inset() + widget.padding,
        rows as f32 * cell.y + widget.above() + widget.padding,
    )
}

fn context_of(bounds: Rect) -> EventCtx {
    EventCtx::new(bounds, bounds, true, false, false, true, Font::mono())
}

fn command(index: usize, lines: &[String]) -> Vec<u8> {
    let mut text = format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{index}\r\n\x1b]133;C\x07");
    for line in lines {
        text.push_str(line);
        text.push_str("\r\n");
    }
    text.push_str("\x1b]133;D;0\x07");
    text.into_bytes()
}

fn plain(index: usize) -> Vec<String> {
    (0..3).map(|k| format!("out{index}-{k}")).collect()
}

/// A pane of this many columns and rows with `count` commands of three output rows each (four rows a command).
fn pane_of(count: usize, columns: usize, rows: usize) -> (TerminalWidget, EventCtx, Rect) {
    let mut widget = TerminalWidget::new(columns, rows);
    for index in 0..count {
        widget.feed(&command(index, &plain(index)));
    }
    let bounds = sized(&widget, columns, rows);
    let mut ctx = context_of(bounds);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(
        (widget.source().columns(), widget.source().rows()),
        (columns, rows)
    );
    (widget, ctx, bounds)
}

/// Every row of the view is a row that exists, none is folded away, they go down in order, and the same rows are what
/// the mapping the other way says.
fn assert_view_is_whole(widget: &TerminalWidget, what: &str) {
    let total = widget.source().scrollback_len() + widget.source().rows();
    let mut before = None;
    for display in 0..widget.source().rows() {
        let abs = widget.abs_row(display);
        assert!(
            abs < total,
            "{what}: row {display} of the view is {abs} of {total}"
        );
        assert_eq!(
            widget.skip_hidden(abs),
            abs,
            "{what}: row {display} is folded away"
        );
        if let Some(before) = before {
            assert!(abs > before, "{what}: row {display}");
        }
        before = Some(abs);
        assert_eq!(widget.display_row_of(abs), Some(display), "{what}");
        assert!(widget.source().row(abs).is_some(), "{what}");
    }
}

#[test]
fn a_view_with_folds_in_it_never_runs_out_of_rows_at_its_bottom() {
    let (mut widget, mut ctx, bounds) = pane_of(14, 40, 6);
    widget.collapse_all_blocks();
    assert!(!widget.hidden_rows().is_empty());
    let history = widget.source().scrollback_len();
    let total = history + widget.source().rows();
    let palette = TerminalPalette::from_theme(&Theme::default());
    let at_every_scroll = |widget: &mut TerminalWidget, what: &str| {
        let mut brought_back = 0;
        for scrolled in 0..=history {
            widget.scrolled = scrolled;
            assert_view_is_whole(widget, &format!("{what}, scrolled {scrolled}"));
            if widget.view_top() != widget.skip_hidden(widget.offset()) {
                // The view was held back from where the offset says, and it reaches the last row there is
                brought_back += 1;
                assert_eq!(widget.abs_row(widget.source().rows() - 1), total - 1);
            }
            let mut paint = Canvas::new();
            widget.paint_into(&mut paint, bounds, &palette, &Theme::default(), true, 1.0);
            assert!(!paint.is_empty());
        }
        brought_back
    };
    // With the folds the blocks make (all in the history, the screen is whole) the offset always has rows enough under it
    assert_eq!(at_every_scroll(&mut widget, "folds"), 0);
    // A fold that reaches into the screen, as one left over from before a reflow would, has not: the top is brought back
    let mut stale = widget.hidden_rows().to_vec();
    stale.push((history, history + 1));
    widget.features.hidden = stale;
    assert!(at_every_scroll(&mut widget, "stale fold") > 0);
    widget.scrolled = 0;
    widget.tick(&mut ctx, 0.016);
}

#[test]
fn the_pointer_selects_the_rows_it_is_over_and_a_copy_across_a_fold_keeps_what_it_hides() {
    let (mut widget, mut ctx, bounds) = pane_of(14, 40, 6);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    // The view is the prompts only: row 0 is block 0's, row 1 block 1's (rows 4), row 2 block 2's (rows 8)
    assert_eq!(widget.hidden_rows()[..2], [(1, 3), (5, 7)]);
    assert_eq!(
        [widget.abs_row(0), widget.abs_row(1), widget.abs_row(2)],
        [0, 4, 8]
    );

    let event = |phase, at: Vec2| Event {
        time: 0.,
        event: InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
        modifiers: Modifiers::default(),
        mouse: at,
    };
    let down = cell_point(&widget, bounds, 1, 0);
    let to = cell_point(&widget, bounds, 2, 3);
    widget.event(&mut ctx, &event(Phase::Down, down));
    widget.event(&mut ctx, &event(Phase::Move, to));
    widget.event(&mut ctx, &event(Phase::Up, to));
    assert_eq!(widget.selection.anchor, (0, 4));
    assert_eq!(widget.selection.end, (3, 8));
    let text = widget.selected_text();
    assert_eq!(text, "$ cmd1\nout1-0\nout1-1\nout1-2\n$ cm");

    // Opening the folds changes how it is shown, not what it holds
    widget.expand_all_blocks();
    assert_eq!(widget.selected_text(), text);
}

#[test]
fn a_press_on_a_row_after_a_fold_and_the_rows_of_the_gutter_and_a_link_are_those_of_the_view() {
    let (mut widget, mut ctx, bounds) = pane_of(14, 40, 6);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    let gutter = Vec2::new(
        widget.origin(bounds).x - 2.0,
        cell_point(&widget, bounds, 2, 0).y,
    );
    assert!(widget.gutter_pressed(bounds, gutter));
    // The block of the third row of the view, rows 8 to 11, selected whole
    assert_eq!(widget.selection.anchor.1, 8);
    assert_eq!(widget.selection.end.1, 11);
}

#[test]
fn what_the_scrollback_limit_drops_moves_the_selection_and_the_view_with_the_rows() {
    let mut widget = TerminalWidget::new(30, 5);
    widget
        .emulator_mut()
        .unwrap()
        .terminal_mut()
        .set_max_scrollback(10);
    for line in 0..40 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    let bounds = sized(&widget, 30, 5);
    let mut ctx = context_of(bounds);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.source().scrollback_len(), 10);

    widget.scroll_by(5);
    let text_of =
        |widget: &TerminalWidget, row: usize| widget.source().row(row).unwrap().text(0, 30, true);
    let total = widget.source().scrollback_len() + widget.source().rows();
    let row = (0..total)
        .find(|r| text_of(&widget, *r) == "line 35")
        .unwrap();
    widget.select((0, row), (6, row));
    assert_eq!(widget.selected_text(), "line 35");
    let top = text_of(&widget, widget.view_top());

    // Three rows more: the same three go off the oldest end, and the rows under the view, selected or not, are the same
    for line in 40..43 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    assert_eq!(widget.selected_text(), "line 35");
    assert_eq!(text_of(&widget, widget.view_top()), top);
    assert_eq!(widget.scrolled(), 8);

    // Enough that the selected row itself is dropped: the selection goes with it
    for line in 43..70 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    assert!(!widget.has_selection());
    assert!(widget.scrolled() <= widget.source().scrollback_len());
}

#[test]
fn the_matches_of_a_find_move_with_the_rows_the_limit_drops() {
    let mut widget = TerminalWidget::new(30, 5);
    widget
        .emulator_mut()
        .unwrap()
        .terminal_mut()
        .set_max_scrollback(12);
    for line in 0..30 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    widget.find("line 2");
    let before: Vec<usize> = widget.overlays.find_matches.iter().map(|m| m.row).collect();
    assert!(before.len() >= 2);
    for line in 30..33 {
        widget.feed(format!("line {line}\r\n").as_bytes());
    }
    let after: Vec<usize> = widget.overlays.find_matches.iter().map(|m| m.row).collect();
    let moved: Vec<usize> = before.iter().filter_map(|r| r.checked_sub(3)).collect();
    assert_eq!(after, moved);
}

#[test]
fn a_copy_over_wide_wrapped_and_combining_text_in_a_fold_is_the_text_as_it_was_written() {
    let mut widget = TerminalWidget::new(20, 6);
    // One cell short of the width at the first row's end, so the first wide character goes on to the next row and leaves
    // its cell blank behind it
    let long = format!("x{}e\u{301}end", "日本語".repeat(8));
    widget.feed(&command(0, &[long.clone(), "tail".to_owned()]));
    for index in 1..12 {
        widget.feed(&command(index, &plain(index)));
    }
    let bounds = sized(&widget, 20, 6);
    let mut ctx = context_of(bounds);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.source().columns(), 20);
    widget.collapse_all_blocks();
    assert!(widget.hidden_rows().first().is_some_and(|r| r.0 == 1));

    widget.select_all();
    let folded = widget.selected_text();
    widget.expand_all_blocks();
    assert_eq!(widget.selected_text(), folded);
    assert!(folded.contains(&long), "{folded:?}");
    assert!(folded.contains("\ntail\n"));
    // The blank left behind the wide character is not in it, nor a newline inside the line
    assert!(!folded.contains("x "));
    assert!(!long.contains('\n'));
}

#[test]
fn a_resize_with_folds_in_the_view_keeps_the_view_whole_and_the_pointer_on_its_rows() {
    let (mut widget, mut ctx, _) = pane_of(14, 40, 6);
    widget.collapse_all_blocks();
    widget.scroll_by(7);
    for (columns, rows) in [(25, 8), (60, 4), (40, 6), (12, 3)] {
        let bounds = sized(&widget, columns, rows);
        ctx.bounds = bounds;
        widget.tick(&mut ctx, 0.016);
        assert_eq!(
            (widget.source().columns(), widget.source().rows()),
            (columns, rows),
            "{columns}x{rows}"
        );
        assert!(!widget.hidden_rows().is_empty(), "{columns}x{rows}");
        assert_view_is_whole(&widget, &format!("{columns}x{rows}"));
        // A press on the second row of the view selects the second row of the view
        let at = cell_point(&widget, bounds, 1, 0);
        let (_, row) = widget.cell_at(bounds, at);
        assert_eq!(row, 1);
        assert_eq!(widget.abs_row(row), widget.abs_row(1));
    }
}

/// The pictures drawn under the text of the pane, as the number of quads they take (one each).
fn pictures(widget: &TerminalWidget, bounds: Rect) -> usize {
    let mut canvas = Canvas::new();
    let cell = widget.cell_size();
    widget.paint_graphics(
        &mut canvas,
        bounds,
        widget.origin(bounds),
        cell,
        0,
        1.0,
        true,
    );
    canvas.len()
}

#[test]
fn a_picture_in_a_folded_block_is_not_drawn_and_one_in_view_is() {
    let picture = |id: u32| format!("\x1b_Ga=T,f=32,s=1,v=1,i={id},c=2,r=1;/wAA/w==\x1b\\");
    let mut widget = TerminalWidget::new(40, 6);
    // The picture is the first row of block 0's output, and block 9's too, which is on the screen
    for index in 0..10 {
        let mut text =
            format!("\x1b]133;A\x07$ \x1b]133;B\x07cmd{index}\r\n\x1b]133;C\x07").into_bytes();
        if index == 0 || index == 9 {
            text.extend_from_slice(picture(index as u32 + 2).as_bytes());
        }
        text.extend_from_slice(
            format!("\r\nout{index}-0\r\nout{index}-1\r\n\x1b]133;D;0\x07").as_bytes(),
        );
        widget.feed(&text);
    }
    let bounds = sized(&widget, 40, 6);
    let mut ctx = context_of(bounds);
    widget.tick(&mut ctx, 0.016);
    assert_eq!(
        widget
            .emulator()
            .unwrap()
            .terminal()
            .graphics()
            .placement_count(),
        2
    );

    // Block 0 is in the history and open: the view at the top shows its picture, and the one on the screen is out of it
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    assert_eq!(pictures(&widget, bounds), 1);
    widget.collapse_all_blocks();
    widget.tick(&mut ctx, 0.016);
    assert!(!widget.hidden_rows().is_empty());
    assert_eq!(
        pictures(&widget, bounds),
        0,
        "a picture of rows that are folded away"
    );
    // The screen's own picture is never folded
    widget.scroll_to_bottom();
    widget.tick(&mut ctx, 0.016);
    assert_eq!(pictures(&widget, bounds), 1);
    widget.expand_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);
    assert_eq!(pictures(&widget, bounds), 1);
}

#[test]
fn how_far_a_picture_can_reach_is_to_the_next_fold() {
    let (mut widget, _ctx, _) = pane_of(14, 40, 6);
    widget.collapse_all_blocks();
    let total = widget.source().scrollback_len() + widget.source().rows();
    let (first, _) = widget.hidden_rows()[0];
    assert_eq!(widget.rows_before_fold(first - 1), 1);
    assert_eq!(widget.rows_before_fold(0), first);
    let &(_, last) = widget.hidden_rows().last().unwrap();
    assert_eq!(widget.rows_before_fold(last + 1), total - (last + 1));
}

#[test]
fn scrollbar_and_minimap_count_display_rows_when_blocks_are_folded() {
    let (mut widget, mut ctx, bounds) = pane_of(14, 40, 6);
    let (_, open_thumb) = widget.scroll_bar(bounds).expect("scroll bar open");
    widget.collapse_all_blocks();
    widget.tick(&mut ctx, 0.016);
    let (display_total, display_scrollback, _) = widget.display_metrics();
    let whole_total = widget.source().scrollback_len() + widget.source().rows();
    assert!(display_total < whole_total);

    let (track, folded_thumb) = widget.scroll_bar(bounds).expect("scroll bar folded");
    assert!(
        folded_thumb.height > open_thumb.height,
        "thumb should grow when folded rows leave fewer display rows: {} vs {}",
        folded_thumb.height,
        open_thumb.height
    );
    // At top of folded history, thumb sits flush against track top; at bottom, flush against bottom.
    widget.scroll_to_top();
    let (_, top_thumb) = widget.scroll_bar(bounds).unwrap();
    assert!((top_thumb.y - track.y).abs() < 0.01);
    widget.scroll_to_bottom();
    let (_, bot_thumb) = widget.scroll_bar(bounds).unwrap();
    assert!((bot_thumb.bottom() - track.bottom()).abs() < 0.01);

    // Dragging halfway along track lands near halfway through display_scrollback.
    widget.scroll_from_bar(bounds, track.y + track.height * 0.5);
    let (_, _, mid_display_top) = widget.display_metrics();
    assert!(
        mid_display_top.abs_diff(display_scrollback / 2) <= 1,
        "mid_display_top={mid_display_top}, half={}",
        display_scrollback / 2
    );

    // Minimap view uses display row count as well.
    let map = widget.map_view(Rect::new(0., 0., 80., 200.));
    assert_eq!(map.total_rows, display_total);
    assert_eq!(map.scrollback, display_scrollback);
}

#[test]
fn folded_badge_uses_cell_columns_for_wide_prompt_and_copy_retains_hidden_rows() {
    let mut widget = TerminalWidget::new(50, 6);
    widget.feed(
        "\x1b]133;A\x07$ \x1b]133;B\x07日本語😀\r\n\x1b]133;C\x07h0\r\nh1\r\nh2\r\n\x1b]133;D;0\x07"
            .as_bytes(),
    );
    for i in 1..10 {
        widget.feed(&command(i, &plain(i)));
    }
    let bounds = sized(&widget, 50, 6);
    let mut ctx = context_of(bounds);
    widget.tick(&mut ctx, 0.016);
    widget.collapse_all_blocks();
    widget.scroll_to_top();
    widget.tick(&mut ctx, 0.016);

    // Prompt row is "$ 日本語😀" -> 2 + 8 = 10 cell columns (only 6 chars!).
    let folded = widget.with_blocks(bounds, |layout| layout.folded.first().map(|folded| (folded.area, folded.block.prompt_row)));
    let (area, row) = folded.expect("a folded block");
    assert_eq!(row, 0);
    let cell = widget.cell_size();
    let min_x = widget.origin(bounds).x + 10.0 * cell.x;
    assert!(
        area.x >= min_x,
        "badge at {} overlaps wide prompt ending at {}",
        area.x,
        min_x
    );

    // Copying a selection spanning a folded block puts hidden rows on the clipboard.
    widget.select((0, 0), (2, 4));
    let copy_event = Event {
        time: 0.,
        event: InputEvent::key(Key::C, true),
        modifiers: Modifiers {
            control: !crate::display::PRIMARY_IS_COMMAND,
            super_key: crate::display::PRIMARY_IS_COMMAND,
            ..Modifiers::default()
        },
        mouse: Vec2::ZERO,
    };
    widget.event(&mut ctx, &copy_event);
    assert_eq!(
        ctx.take_clipboard().as_deref(),
        Some("$ 日本語😀\nh0\nh1\nh2\n$ c")
    );
}

#[test]
fn find_match_revealed_when_stale_fold_pulls_view_top_back_is_highlighted() {
    let (mut widget, mut ctx, bounds) = pane_of(12, 40, 6);
    widget.collapse_all_blocks();
    let history = widget.source().scrollback_len();
    // Simulate a stale fold reaching into the live screen so view_top() < offset().
    let mut stale = widget.hidden_rows().to_vec();
    stale.push((history, history + 1));
    widget.features.hidden = stale;
    widget.scrolled = 0;
    let view_top = widget.view_top();
    assert!(view_top < widget.offset());
    let target_text = widget.source().row(view_top).unwrap().text(0, 40, true);
    let needle = target_text.trim();
    assert!(!needle.is_empty());
    widget.overlays.find_matches = vec![FindMatch {
        row: view_top,
        column: 0,
        length: needle.chars().count().max(1),
    }];
    let palette = TerminalPalette::from_theme(&Theme::default());
    let mut without = Canvas::new();
    let saved = std::mem::take(&mut widget.overlays.find_matches);
    widget.paint_marks(&mut without, bounds, &palette);
    widget.overlays.find_matches = saved;
    let mut with_match = Canvas::new();
    widget.paint_marks(&mut with_match, bounds, &palette);
    assert!(
        with_match.len() > without.len(),
        "match at view_top={view_top} (< offset={}) should still highlight",
        widget.offset()
    );
    widget.tick(&mut ctx, 0.016);
}
