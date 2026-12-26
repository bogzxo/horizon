//! PseudoTerminalTests, TerminalScreenTests, TerminalQueriesTests and Pass11LspNotebookTerminalTests.
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::Key;
use horizon_terminal::{
    host::{InMemoryTerminalBridge, TerminalEvent, TerminalTransport},
    split_tree::SplitOrientation,
};
use horizon_ui::{
    EventCtx, Paint, Theme, Widget,
    terminal_widget::{EmulatorSource, TerminalSplits, TerminalWidget, keys},
};
use std::{cell::Cell, rc::Rc};
fn context() -> EventCtx {
    let bounds = Rect::new(0., 0., 640., 320.);
    EventCtx::new(bounds, bounds, true, false, false, true, Font::mono())
}
fn screen(w: &TerminalWidget) -> String {
    w.emulator()
        .unwrap()
        .terminal()
        .grid()
        .iter()
        .map(|r| r.text())
        .collect::<Vec<_>>()
        .join("\n")
}
#[test]
fn split_synchronized_updates_finish_before_exit_and_restart() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let mut bridge = InMemoryTerminalBridge::new(16, 8);
    let exits = Rc::new(Cell::new(0));
    let record = exits.clone();
    widget.set_on_exit(move |_| record.set(record.get() + 1));
    widget.attach_bridge(bridge.clone());
    bridge.push_output(b"old\x1b[?20".to_vec());
    widget.tick(&mut ctx, 0.01);
    bridge.push_output(b"26hNEW\x1b[?20".to_vec());
    widget.tick(&mut ctx, 0.01);
    assert!(!screen(&widget).contains("NEW"));
    bridge.push_output(b"26l\x1b[?2026hLast".to_vec());
    widget.tick(&mut ctx, 0.01);
    assert!(screen(&widget).contains("NEW"));
    assert!(!screen(&widget).contains("Last"));
    bridge.push_event(TerminalEvent::Exit(Some(7)));
    bridge.push_event(TerminalEvent::Exit(None));
    widget.tick(&mut ctx, 0.01);
    assert_eq!(exits.get(), 1);
    assert_eq!(widget.ended_with(), Some(7));
    assert!(screen(&widget).contains("Last"));
    let next = InMemoryTerminalBridge::new(4, 4);
    widget.attach_bridge(next.clone());
    assert_eq!(widget.ended_with(), None);
    assert!(
        bridge.is_closed() && bridge.send_input(b"x").is_err() && bridge.resize(80, 25).is_err()
    );
    assert!(!bridge.drain_resizes().is_empty());
    next.push_event(TerminalEvent::Error("transport lost".into()));
    widget.tick(&mut ctx, 0.016);
    assert_eq!(widget.transport_error(), Some("transport lost"));
    drop(widget);
    assert!(next.is_closed());
}
#[test]
fn terminal_modes_paste_marks_and_graphics_are_consumed_by_a_real_pane() {
    let mut widget = TerminalWidget::new(80, 24);
    let mut ctx = context();
    let bridge = InMemoryTerminalBridge::new(16, 16);
    widget.attach_bridge(bridge.clone());
    widget.tick(&mut ctx, 0.016);
    widget.feed(b"\x1b[?2004h\x1b[?1h\x1b]133;A\x07$ \x1b]133;B\x07");
    assert!(widget.source().marks_seen() && widget.source().at_prompt());
    widget.paste("echo");
    assert_eq!(bridge.drain_input(), b"\x1b[200~echo\x1b[201~");
    assert_eq!(
        keys::key(Key::Up, Default::default(), true, 0).as_deref(),
        Some("\x1bOA")
    );
    widget.feed(b"echo\r\n\x1b]133;C\x07done\r\n\x1b]133;D;1\x07");
    assert!(!widget.source().at_prompt());
    assert!(widget.blocks().iter().any(|b| b.failed()));
    widget.feed(b"\x1b_Ga=T,f=32,s=1,v=1,i=2,c=2,r=1;/wAA/w==\x1b\\");
    assert_eq!(
        widget
            .emulator()
            .unwrap()
            .terminal()
            .graphics()
            .placement_count(),
        1
    );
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
    assert!(!canvas.is_empty());
    widget.set_source(Box::new(EmulatorSource::new(32, 8)));
    assert_eq!(
        widget
            .emulator()
            .unwrap()
            .terminal()
            .graphics()
            .image_count(),
        0
    );
}
#[test]
fn resize_preserves_unicode_cells_and_cursor_after_scrollback_trimming() {
    let mut w = TerminalWidget::new(12, 3);
    w.emulator_mut()
        .unwrap()
        .terminal_mut()
        .set_max_scrollback(1);
    for byte in "one\r\ntwo\r\n\u{65e5}e\u{301}01234567\r\nok".as_bytes() {
        w.feed(&[*byte]);
    }
    w.source_mut().resize(6, 3);
    let vt = w.emulator().unwrap().terminal();
    assert!(vt.scrollback_len() <= 1);
    assert_eq!(vt.cursor_x(), 2);
    assert!(vt.grid()[vt.cursor_y()].text().starts_with("ok"));
    assert!(
        vt.scrollback()
            .iter()
            .chain(vt.grid())
            .any(|r| r.text().contains("\u{65e5}e\u{301}"))
    );
    w.source_mut().resize(12, 3);
    assert!(screen(&w).contains("ok"));
}
#[test]
fn split_panes_keep_distinct_transports_and_close_the_removed_one() {
    let mut a = TerminalWidget::new(60, 10);
    let first = InMemoryTerminalBridge::new(8, 8);
    a.attach_bridge(first.clone());
    let mut b = TerminalWidget::new(60, 10);
    let second = InMemoryTerminalBridge::new(8, 8);
    b.attach_bridge(second.clone());
    let mut splits = TerminalSplits::new(a);
    splits.set_animated(false);
    let pane = splits.split(SplitOrientation::Horizontal, b).unwrap();
    splits.tick(&mut context(), 0.016);
    splits.active_pane_mut().unwrap().type_text("ok");
    assert_eq!(second.drain_input(), b"ok");
    assert!(first.drain_input().is_empty());
    splits.close_pane(Some(pane));
    assert_eq!(splits.pane_count(), 1);
    assert!(second.is_closed() && !first.is_closed());
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "opt in to starting a real local shell"]
fn native_shell_reports_last_output_and_exit() {
    use horizon_terminal::host::TerminalProcessConfig;
    use std::time::{Duration, Instant};
    let mut w = TerminalWidget::new(80, 24);
    let command = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    let args = if cfg!(windows) {
        vec!["/D", "/Q", "/C", "echo horizon-terminal-end"]
    } else {
        vec!["-c", "printf 'horizon-terminal-end\\n'"]
    };
    w.spawn_process(TerminalProcessConfig {
        command: command.into(),
        args: args.into_iter().map(String::from).collect(),
        ..Default::default()
    })
    .unwrap();
    let start = Instant::now();
    let mut ctx = context();
    while w.ended_with().is_none() && start.elapsed() < Duration::from_secs(10) {
        w.tick(&mut ctx, 0.01);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(w.ended_with(), Some(0));
    assert!(screen(&w).contains("horizon-terminal-end"));
    w.close_transport();
    assert!(w.process().is_none());
}

#[test]
fn bridge_wakes_on_transition_and_drains_without_lost_bytes() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let bridge = InMemoryTerminalBridge::new(2, 2);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    bridge.set_waker(Some(Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    })));
    assert!(bridge.push_output_wait(vec![1], &AtomicBool::new(false)));
    bridge.push_output(vec![2]);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert!(!bridge.push_output_wait(vec![3], &AtomicBool::new(true)));
    assert_eq!(bridge.drain_output(), [vec![1], vec![2]]);
    bridge.push_event(TerminalEvent::Exit(Some(0)));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}
#[test]
fn written_commands_supply_completion_without_launching_a_tool() {
    use horizon_ui::terminal_widget::{ShellCompleter, TerminalCompleter};
    let mut c = ShellCompleter::new("bash", false, false);
    c.set_commands("horizon-list\nhorizon-build\n");
    let (items, start) = c.complete("horizon-bu", None);
    assert_eq!(start, 0);
    assert!(items.iter().any(|i| i.text == "horizon-build"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "opt in to a bounded local shell profile"]
fn profile_lifecycle_is_explicit_and_reports_the_exit() {
    use horizon_terminal::profiles::{ProfileKind, TerminalProfile};
    use horizon_terminal::sessions::SessionPane;
    use std::time::{Duration, Instant};
    let command = if cfg!(windows) {
        r#"cmd.exe /D /Q /C "echo horizon-profile-end""#
    } else {
        r#"/bin/sh -c "echo horizon-profile-end""#
    };
    let profile = TerminalProfile::new("Local", command);
    let mut w = TerminalWidget::new(80, 24);
    w.spawn_profile(&profile, None).unwrap();
    assert_eq!(w.profile_id(), Some("local"));
    let embedded = TerminalProfile::new("Notes", "").with_kind(ProfileKind::Embedded);
    assert!(w.spawn_profile(&embedded, None).is_err());
    assert_eq!(w.profile_id(), Some("local"));
    let start = Instant::now();
    let mut ctx = context();
    while w.ended_with().is_none() && start.elapsed() < Duration::from_secs(10) {
        w.tick(&mut ctx, 0.01);
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = w.ended_with();
    let output = screen(&w);
    w.close_transport();
    assert_eq!(status, Some(0));
    assert!(output.contains("horizon-profile-end"));
}
