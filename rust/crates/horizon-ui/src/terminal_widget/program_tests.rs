//! A program in the pane, fed what keys send and read back off the screen of the real emulator, and the pane's rule
//! that a cursor which blinks to no purpose (not focused, or steady) asks for nothing to be painted again.
//!
//! The program is a [`LineProgram`] over a small host, so what is proven of the keys, the prompt and the completion
//! holds for every prompt made of it.
use super::*;
use horizon_terminal::program::{LineHost, LineProgram, LineWriter};
use std::cell::RefCell;
use std::rc::Rc;

/// The host of the programs here: a prompt of its own, an answer for each line, and one word completed.
struct Echo;

impl LineHost for Echo {
    fn prompt(&self) -> String {
        "$ ".to_owned()
    }

    fn line(&mut self, given: &str, out: &mut LineWriter) {
        if given == "quit" {
            out.exit(3);
        } else {
            out.write(&format!("you said {given}\n"));
        }
    }

    fn complete(&mut self, text: &str) -> Option<String> {
        (text == "he").then(|| "llo".to_owned())
    }
}

fn pane() -> TerminalWidget {
    let mut pane = TerminalWidget::new(40, 6);
    pane.attach_program(Box::new(LineProgram::new(Echo)));
    pane
}

fn context(focused: bool) -> EventCtx {
    let bounds = Rect::new(0., 0., 640., 320.);
    EventCtx::new(bounds, bounds, focused, false, false, true, Font::mono())
}

fn screen(pane: &TerminalWidget) -> &horizon_terminal::Terminal {
    pane.emulator()
        .expect("a pane over the emulator")
        .terminal()
}

fn row(pane: &TerminalWidget, y: usize) -> String {
    screen(pane)
        .row_at(y)
        .map(|row| row.text().trim_end().to_owned())
        .unwrap_or_default()
}

fn cursor(pane: &TerminalWidget) -> (usize, usize) {
    (screen(pane).cursor_x(), screen(pane).cursor_y())
}

fn press(pane: &mut TerminalWidget, key: Key) {
    let mut ctx = context(true);
    let event = Event {
        time: 0.0,
        event: InputEvent::key(key, true),
        modifiers: Modifiers::default(),
        mouse: Vec2::ZERO,
    };
    pane.event(&mut ctx, &event);
}

#[test]
fn the_first_prompt_is_on_the_screen_when_the_program_is_attached() {
    let pane = pane();
    assert!(pane.program_attached());
    assert_eq!(row(&pane, 0), "$");
    assert_eq!(cursor(&pane), (2, 0));
}

#[test]
fn a_sequence_cut_between_reads_is_one_key_to_the_program() {
    let mut pane = pane();
    pane.type_text("abc def");
    assert_eq!(cursor(&pane), (9, 0));
    // Control and the left arrow, in three reads of the pane's input
    for part in [&b"\x1b"[..], b"[1;", b"5D"] {
        assert!(pane.send_to_transport(part));
    }
    assert_eq!(cursor(&pane), (6, 0));
    assert_eq!(row(&pane, 0), "$ abc def");

    // A character cut between its bytes is whole on the screen
    let mut wide = TerminalWidget::new(40, 6);
    wide.attach_program(Box::new(LineProgram::new(Echo)));
    let bytes = "é".as_bytes();
    wide.send_to_transport(&bytes[..1]);
    assert_eq!(row(&wide, 0), "$");
    wide.send_to_transport(&bytes[1..]);
    assert_eq!(row(&wide, 0), "$ é");
}

#[test]
fn a_completion_is_dim_on_the_screen_tab_takes_it_and_return_gets_an_answer() {
    let mut pane = pane();
    pane.type_text("he");
    assert_eq!(row(&pane, 0), "$ hello");
    fn dim(pane: &TerminalWidget, x: usize) -> bool {
        screen(pane)
            .cell(x, 0)
            .unwrap()
            .style
            .has(horizon_terminal::Attributes::DIM)
    }
    assert!(dim(&pane, 4) && dim(&pane, 6));
    assert!(!dim(&pane, 3));
    assert_eq!(cursor(&pane), (4, 0));

    pane.type_text("\t");
    assert_eq!(cursor(&pane), (7, 0));
    assert!(!dim(&pane, 5));

    pane.type_text("\r");
    assert_eq!(row(&pane, 0), "$ hello");
    assert_eq!(row(&pane, 1), "you said hello");
    assert_eq!(row(&pane, 2), "$");
    assert_eq!(cursor(&pane), (2, 2));
}

#[test]
fn the_keys_of_the_pane_are_the_bytes_the_program_reads() {
    let mut pane = pane();
    pane.type_text("ab");
    press(&mut pane, Key::Left);
    pane.type_text("X");
    assert_eq!(row(&pane, 0), "$ aXb");
    assert_eq!(cursor(&pane), (4, 0));
    press(&mut pane, Key::Backspace);
    assert_eq!(row(&pane, 0), "$ ab");
    press(&mut pane, Key::Enter);
    assert_eq!(row(&pane, 1), "you said ab");
}

#[test]
fn control_c_leaves_the_line_with_its_mark_and_the_prompt_is_clear() {
    let mut pane = pane();
    pane.type_text("rm -rf");
    pane.type_text("\u{3}");
    assert!(screen(&pane).text().contains("rm -rf^C"));
    assert_eq!(row(&pane, 0), "$ rm -rf^C");
    assert_eq!(row(&pane, 1), "$");
}

#[test]
fn a_resize_draws_the_line_again_for_the_width_it_has() {
    let mut pane = pane();
    pane.type_text(&"x".repeat(30));
    assert_eq!(row(&pane, 0), format!("$ {}", "x".repeat(30)));
    pane.resize_transport(20, 6);
    // Room for 17 cells of a prompt of two on 20 columns, the caret in the last: the end of the line
    assert_eq!(row(&pane, 0), format!("$ {}", "x".repeat(16)));
}

#[test]
fn the_program_ending_ends_the_pane_with_its_code() {
    let mut pane = pane();
    let ended = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&ended);
    pane.set_on_exit(move |code| *seen.borrow_mut() = Some(code));
    pane.type_text("quit\r");
    assert_eq!(pane.ended_with(), None, "it is said on the next tick");

    let mut ctx = context(true);
    pane.tick(&mut ctx, 0.016);
    assert!(
        ctx.take_actions()
            .iter()
            .any(|action| matches!(action, Action::Custom(name) if name == ACTION_EXIT))
    );
    assert_eq!(*ended.borrow(), Some(Some(3)));
    assert_eq!(pane.ended_with(), Some(3));
}

#[test]
fn an_idle_program_asks_for_nothing_to_be_painted() {
    let mut pane = pane();
    let mut ctx = context(false);
    pane.tick(&mut ctx, 0.0);
    for _ in 0..5 {
        let mut ctx = context(false);
        pane.tick(&mut ctx, 0.25);
        assert!(!ctx.needs_redraw());
        assert_eq!(ctx.redraw_after_seconds(), None);
    }
}

#[test]
fn only_blink_transitions_change_an_idle_focused_pane() {
    // The shapes of the C# theory: a blinking one blinks, a steady one does not
    for blinking in [true, false] {
        let mut pane = TerminalWidget::test_grid(20, 3);
        pane.source_as_mut::<TerminalGrid>()
            .unwrap()
            .cursor_mut()
            .blinking = blinking;
        pane.tick(&mut context(true), 0.0);

        let mut ctx = context(true);
        pane.tick(&mut ctx, 0.05);
        assert!(!ctx.needs_redraw(), "no change in the first moments");
        assert_eq!(
            ctx.redraw_after_seconds().is_some(),
            blinking,
            "only a blinking cursor asks to be called at its next change"
        );

        let mut ctx = context(true);
        pane.tick(&mut ctx, BLINK);
        assert_eq!(ctx.needs_redraw(), blinking, "it goes dark");
        let mut ctx = context(true);
        pane.tick(&mut ctx, BLINK);
        assert_eq!(ctx.needs_redraw(), blinking, "it is lit again");
        let mut ctx = context(true);
        pane.tick(&mut ctx, 0.01);
        assert!(!ctx.needs_redraw(), "and between the changes nothing");
    }
}

#[test]
fn an_unfocused_pane_does_not_change_when_its_blink_clock_advances() {
    let mut pane = TerminalWidget::test_grid(20, 3);
    pane.tick(&mut context(false), 0.0);
    for dt in [0.6, 0.6, 0.05, 2.0] {
        let mut ctx = context(false);
        pane.tick(&mut ctx, dt);
        assert!(!ctx.needs_redraw(), "after {dt}");
        assert_eq!(ctx.redraw_after_seconds(), None, "after {dt}");
        assert!(pane.cursor_lit());
    }
}

/// Colours a line by its first word alone (`git` is a command, any other a missing one) and counts how often it is
/// asked, which is what stands in here for the scans and the allocations an idle pane must not repeat.
struct Counted {
    asked: Rc<std::cell::Cell<usize>>,
}

impl super::line::TerminalLineColourer for Counted {
    fn colour(&mut self, line: &str, _folder: Option<&str>) -> Vec<super::line::LineKind> {
        use super::line::LineKind;
        self.asked.set(self.asked.get() + 1);
        let first = line.split(' ').next().unwrap_or_default();
        let kind = if first == "git" {
            LineKind::Command
        } else {
            LineKind::MissingCommand
        };
        line.chars()
            .enumerate()
            .map(|(at, _)| {
                if at < first.chars().count() {
                    kind
                } else {
                    LineKind::None
                }
            })
            .collect()
    }
}

fn kinds(pane: &TerminalWidget) -> String {
    horizon_terminal::line_syntax::kinds_text(&pane.overlays.line_colour.kinds)
}

/// `TerminalLineTests.A_view_colours_the_line_typed_after_the_prompt_and_nothing_else`: what follows the prompt's
/// end mark is coloured, the prompt before it isn't, and the line stops being coloured once Return is pressed.
#[test]
fn the_line_typed_after_the_prompt_is_coloured_and_nothing_else() {
    let asked = Rc::new(std::cell::Cell::new(0));
    let mut pane = TerminalWidget::new(40, 6);
    pane.set_line_colourer(Some(Box::new(Counted {
        asked: Rc::clone(&asked),
    })));
    pane.feed(b"\x1b]133;A\x07git $ \x1b]133;B\x07gti log");
    pane.tick(&mut context(true), 0.016);

    let line = pane.overlays.line.as_ref().expect("a line is being typed");
    assert_eq!(line.text, "gti log");
    assert_eq!((line.row, line.column), (0, 6));
    assert_eq!(kinds(&pane), "mmm....");
    assert_eq!(
        pane.line_kind_at(0, 0),
        super::line::LineKind::None,
        "the prompt"
    );
    assert_eq!(
        pane.line_kind_at(0, 6),
        super::line::LineKind::MissingCommand
    );
    assert_eq!(
        pane.line_kind_at(0, 8),
        super::line::LineKind::MissingCommand
    );
    assert_eq!(
        pane.line_kind_at(0, 9),
        super::line::LineKind::None,
        "the space"
    );
    assert_eq!(
        pane.line_kind_at(1, 0),
        super::line::LineKind::None,
        "below it"
    );

    pane.feed(b"\r\n\x1b]133;C\x07");
    pane.tick(&mut context(true), 0.016);
    assert!(
        pane.overlays.line.is_none(),
        "the command went to the shell"
    );
    assert_eq!(kinds(&pane), "");
    assert_eq!(pane.line_kind_at(0, 6), super::line::LineKind::None);
}

#[test]
fn an_idle_pane_does_not_colour_the_same_line_again() {
    let asked = Rc::new(std::cell::Cell::new(0));
    let mut pane = TerminalWidget::new(40, 6);
    pane.set_line_colourer(Some(Box::new(Counted {
        asked: Rc::clone(&asked),
    })));
    pane.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07git st");
    pane.tick(&mut context(true), 0.016);
    assert_eq!(asked.get(), 1);
    assert_eq!(kinds(&pane), "ccc...");

    for _ in 0..50 {
        let mut ctx = context(true);
        pane.tick(&mut ctx, 0.016);
    }
    assert_eq!(
        asked.get(),
        1,
        "the same line is not coloured again while the pane sits"
    );

    pane.feed(b"a");
    pane.tick(&mut context(true), 0.016);
    assert_eq!(asked.get(), 2, "a key typed is");
    assert_eq!(kinds(&pane), "ccc....");
}

/// Over ConPTY the marks come ahead of the text they are about: the pane's clock is what settles them where the
/// text put the cursor once the shell has gone quiet.
#[test]
fn late_marks_settle_on_the_clock_of_the_pane() {
    let mut pane = TerminalWidget::new(40, 6);
    pane.set_late_marks(true);
    pane.feed(b"\x1b]133;A\x07\x1b]133;B\x07$ ");
    pane.tick(&mut context(true), 0.001);
    assert_eq!(
        pane.emulator().expect("emulator").input_start(),
        None,
        "not while the shell is still writing"
    );
    for _ in 0..4 {
        pane.tick(&mut context(true), 0.5);
    }
    assert_eq!(
        pane.emulator().expect("emulator").input_start(),
        Some((0, 2)),
        "the line is typed where the prompt text ended"
    );
}

/// A program that sets the clipboard (OSC 52) is let to only when the pane was told it may, and the text goes to the
/// frame's context, never to the system's clipboard.
#[test]
fn a_program_sets_the_clipboard_only_when_allowed() {
    let mut pane = TerminalWidget::new(40, 6);
    pane.feed(b"\x1b]52;c;aGk=\x07");
    let mut ctx = context(true);
    pane.tick(&mut ctx, 0.016);
    assert_eq!(ctx.take_clipboard(), None, "denied unless allowed");

    pane.set_allow_clipboard(true);
    pane.feed(b"\x1b]52;c;aGk=\x07");
    let mut ctx = context(true);
    pane.tick(&mut ctx, 0.016);
    assert_eq!(ctx.take_clipboard().as_deref(), Some("hi"), "allowed");
}

/// Git Bash often loses the first key after a new size, so it gets one before the first letter that means nothing at a prompt. A
/// program that runs in it gets none, and neither does another shell.
#[cfg(windows)]
#[test]
fn git_bash_has_a_key_to_lose_after_a_new_size() {
    const PROMPT: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07";
    let typed = |command: &str, said: &[u8], waits: f32| {
        let mut pane = TerminalWidget::new(40, 6);
        let bridge = horizon_terminal::host::InMemoryTerminalBridge::new(64, 64);
        pane.set_shell_command("", command);
        pane.attach_bridge(bridge.clone());
        pane.feed(said);
        pane.resize_transport(50, 6);
        pane.tick(&mut context(true), waits);
        pane.type_text("t");
        pane.type_text("r");
        String::from_utf8(bridge.drain_input()).expect("letters")
    };
    let git = "C:\\Program Files\\Git\\bin\\bash.exe";
    assert_eq!(typed(git, PROMPT, 1.0), "\0tr");
    assert_eq!(typed(git, PROMPT, 0.01), "\0t\0r", "the size may still be on its way");
    assert_eq!(typed(git, &[PROMPT, b"\x1b]133;C\x07"].concat(), 1.0), "tr", "a program runs");
    assert_eq!(typed(git, b"$ ", 1.0), "tr", "nobody knows whether it is a prompt");
    assert_eq!(typed("C:\\Windows\\System32\\bash.exe", PROMPT, 1.0), "tr", "that one is Linux");
    assert_eq!(typed("powershell.exe", PROMPT, 1.0), "tr");
}

/// A program that writes more than a tick has time for is read over several ticks, and nothing of it is lost or out of order,
/// also where a piece ends within a letter or within a sequence.
#[test]
fn much_output_is_read_over_several_ticks() {
    let lines: String = (0..600).map(|at| format!("\x1b[3{}mline {at} – ünder\x1b[0m\r\n", at % 8)).collect();
    let pane = |time| {
        let mut pane = TerminalWidget::new(40, 6);
        let bridge = horizon_terminal::host::InMemoryTerminalBridge::new(64, 64);
        pane.attach_bridge(bridge.clone());
        pane.set_output_time(time);
        (pane, bridge)
    };
    let text = |pane: &TerminalWidget| {
        let screen = screen(pane);
        screen.scrollback().iter().chain(screen.grid()).map(|row| row.text()).collect::<Vec<_>>()
    };

    let (mut whole, bridge) = pane(std::time::Duration::from_secs(60));
    bridge.push_output(lines.clone().into_bytes());
    whole.tick(&mut context(true), 0.016);

    let (mut pieces, bridge) = pane(std::time::Duration::ZERO);
    bridge.push_output(lines.clone().into_bytes());
    let mut ticks = 0;
    loop {
        let before = text(&pieces);
        let mut ctx = context(true);
        pieces.tick(&mut ctx, 0.016);
        if text(&pieces) == before {
            break;
        }
        assert!(ctx.needs_redraw(), "the rest needs another frame");
        ticks += 1;
    }
    assert_eq!(ticks, lines.len().div_ceil(4096), "4 KB each time when there is no time");
    assert_eq!(text(&pieces), text(&whole));
    assert!(text(&whole).iter().any(|row| row.starts_with("line 599 – ünder")));

    // A program that ends is read to its last word at once, before the pane says that it ended.
    let (mut ended, bridge) = pane(std::time::Duration::ZERO);
    bridge.push_output(lines.into_bytes());
    bridge.push_event(horizon_terminal::host::TerminalEvent::Exit(Some(0)));
    ended.tick(&mut context(true), 0.016);
    assert!(text(&ended).iter().any(|row| row.starts_with("line 599 – ünder")));
}
