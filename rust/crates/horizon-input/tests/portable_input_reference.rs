use horizon_input::{InputEvent, InputScript, InputState, Key, ScriptPlayer};

fn collect_text_events(input: &InputState) -> Vec<(f64, String)> {
    input
        .events()
        .iter()
        .filter_map(|e| match &e.event {
            InputEvent::Text(text) => Some((e.time, text.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn script_text_command_emits_raw_payload_once_with_no_key_events() {
    let (script, problems) = InputScript::parse("0.1 text buy milk\n0.2 quit\n");
    assert!(problems.is_empty(), "{problems:?}");

    let mut player = ScriptPlayer::new(script);
    let mut input = InputState::default();

    player.advance(0.05, &mut input);
    assert!(collect_text_events(&input).is_empty());
    assert!(input.text.is_empty());
    assert!(!input
        .events()
        .iter()
        .any(|e| matches!(e.event, InputEvent::Key { .. })));
    input.end_frame();

    player.advance(0.10, &mut input); // crosses 0.1
    let texts = collect_text_events(&input);
    assert_eq!(texts, vec![(0.1, "buy milk".to_owned())]);
    assert_eq!(input.text, "buy milk");
    assert!(!input
        .events()
        .iter()
        .any(|e| matches!(e.event, InputEvent::Key { .. })));
    input.end_frame();

    // Subsequent frames must not duplicate the text event.
    player.advance(0.10, &mut input);
    assert!(collect_text_events(&input).is_empty());
    assert!(input.text.is_empty());
}

#[test]
fn script_text_command_preserves_spaces_and_unicode_payload() {
    // One separator space after command is consumed; payload spaces are preserved.
    let (script, problems) = InputScript::parse(
        "0.0 text   keep  two  spaces  \n0.1 text café 🙂\n0.2 text\tbuy\tmilk\n",
    );
    assert!(problems.is_empty(), "{problems:?}");

    let mut player = ScriptPlayer::new(script);
    let mut input = InputState::default();
    player.advance(0.05, &mut input);
    assert_eq!(collect_text_events(&input), vec![(0.0, "  keep  two  spaces  ".to_owned())]);
    input.end_frame();

    player.advance(0.05, &mut input);
    assert_eq!(collect_text_events(&input), vec![(0.1, "café 🙂".to_owned())]);
    input.end_frame();

    player.advance(0.1, &mut input);
    assert_eq!(collect_text_events(&input), vec![(0.2, "buy\tmilk".to_owned())]);
}

#[test]
fn script_text_command_malformed_lines_are_reported() {
    let (script, problems) = InputScript::parse(
        "bad text nope\n1.0 text ok\ntext missing_time\n",
    );
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(problems[0].contains("line 1"));
    assert!(problems[1].contains("line 3"));

    let mut player = ScriptPlayer::new(script);
    let mut input = InputState::default();
    player.advance(1.0, &mut input);
    assert_eq!(collect_text_events(&input), vec![(1.0, "ok".to_owned())]);
}

#[test]
fn script_text_interacts_with_keys_and_chords_without_synthesizing_keys() {
    let (script, problems) = InputScript::parse(
        "0.0 hold key:A 0.2\n0.05 text hi\n0.1 chord Ctrl+G\n0.3 quit\n",
    );
    assert!(problems.is_empty(), "{problems:?}");

    let mut player = ScriptPlayer::new(script);
    let mut input = InputState::default();
    player.advance(0.06, &mut input);

    let texts = collect_text_events(&input);
    assert_eq!(texts, vec![(0.05, "hi".to_owned())]);
    assert!(input.down(Key::A), "held key should remain active around text");
    assert_eq!(
        input
            .events()
            .iter()
            .filter(|e| matches!(e.event, InputEvent::Key { .. }))
            .count(),
        1,
        "only the A down should exist before chord fires"
    );
    input.end_frame();

    player.advance(0.1, &mut input);
    assert!(collect_text_events(&input).is_empty(), "text must not re-emit");
    assert!(input.down(Key::ControlLeft) || input.pressed(Key::G) || input.down(Key::G));
}
