use horizon_terminal::{Key, Modifiers, TerminalInput};

fn mods(bits: &[Modifiers]) -> Modifiers {
    let mut out = Modifiers::NONE;
    for b in bits {
        out = out.union(*b);
    }
    out
}

#[test]
fn kitty_non_bmp_scalar_uses_scalar_value_in_csi_u() {
    // C# TerminalKeys.Character uses Rune.DecodeFromUtf16 + Rune.ToLowerInvariant.
    // Rust TerminalInput::character lowercases the first Unicode scalar.
    // Non-BMP scalar should encode as its codepoint, not UTF-16 units.
    let m = mods(&[Modifiers::ALT, Modifiers::CONTROL]); // 2 + 4 + 1 = 7
    let encoded = TerminalInput::character("😀", m, 1);
    assert_eq!(encoded, "\x1b[128512;7u");

    // Key path also carries the char through kitty disambiguated modified-char branch.
    let key_encoded = TerminalInput::key(Key::Char('😀'), m, false, 1);
    assert_eq!(key_encoded, Some("\x1b[128512;7u".to_string()));
}

#[test]
fn kitty_disambiguate_text_mode_boundaries() {
    // Disambiguate flag (bit 1) only: modified special keys use CSI-u; unmodified stay legacy.
    assert_eq!(
        TerminalInput::key(Key::Enter, Modifiers::NONE, false, 1),
        Some("\r".to_string())
    );
    assert_eq!(
        TerminalInput::key(Key::Tab, Modifiers::NONE, false, 1),
        Some("\t".to_string())
    );
    assert_eq!(
        TerminalInput::key(Key::Backspace, Modifiers::NONE, false, 1),
        Some("\x7f".to_string())
    );
    assert_eq!(
        TerminalInput::key(Key::Enter, Modifiers::SHIFT, false, 1),
        Some("\x1b[13;2u".to_string())
    );
    assert_eq!(
        TerminalInput::key(Key::Tab, Modifiers::CONTROL.union(Modifiers::SHIFT), false, 1),
        Some("\x1b[9;6u".to_string())
    );
    // Plain text without modifiers is not emitted by key() (host sends text).
    assert_eq!(
        TerminalInput::key(Key::Char('a'), Modifiers::NONE, false, 1),
        None
    );
    // character() with kitty flag but no alt/control/super returns text unchanged.
    assert_eq!(TerminalInput::character("a", Modifiers::SHIFT, 1), "a");
}

#[test]
fn mouse_sgr_geometry_and_modifier_boundaries() {
    // SGR uses 1-based coordinates and keeps geometry (no X10 222 clamp).
    assert_eq!(
        TerminalInput::mouse(0, 222, 223, Modifiers::NONE, true, false, true),
        "\x1b[<0;223;224M"
    );
    // Modifier bits: shift=4, alt=8, ctrl=16; motion adds 32.
    let all = mods(&[Modifiers::SHIFT, Modifiers::ALT, Modifiers::CONTROL]);
    assert_eq!(
        TerminalInput::mouse(0, 0, 0, all, true, true, true),
        "\x1b[<60;1;1M"
    );
    // Release uses 'm' in SGR mode.
    assert_eq!(
        TerminalInput::mouse(2, 9, 4, Modifiers::NONE, false, false, true),
        "\x1b[<2;10;5m"
    );
}

#[test]
fn mouse_x10_clamp_and_release_encoding() {
    // X10 encodes as bytes: ESC [ M cb cx cy with +32/+33 and clamp.
    // col/row are 0-based in API, encoded as +33 then clamped to 222.
    let bytes = TerminalInput::mouse_bytes(0, 0, 0, Modifiers::NONE, true, false, false);
    assert_eq!(bytes, vec![0x1b, b'[', b'M', 32, 33, 33]);

    // Boundary clamp: coordinates > 222 clamp to 222 => byte 255.
    let clamped = TerminalInput::mouse_bytes(0, 10_000, 10_000, Modifiers::NONE, true, false, false);
    assert_eq!(clamped, vec![0x1b, b'[', b'M', 32, 255, 255]);

    // Code clamp includes modifiers/motion; max code value clamps to 223 => byte 255.
    let all = mods(&[Modifiers::SHIFT, Modifiers::ALT, Modifiers::CONTROL]);
    let max_code = TerminalInput::mouse_bytes(64, 0, 0, all, true, true, false); // wheel up + mods + motion = 124? actually 64+4+8+16+32=124
    assert_eq!(max_code, vec![0x1b, b'[', b'M', 32 + 124, 33, 33]);

    // Release in X10 forces low bits to 3.
    let release = TerminalInput::mouse_bytes(0, 1, 2, Modifiers::NONE, false, false, false);
    assert_eq!(release, vec![0x1b, b'[', b'M', 32 + 3, 34, 35]);

    // High arbitrary button/code clamps to 223.
    let huge = TerminalInput::mouse_bytes(500, 0, 0, Modifiers::NONE, true, false, false);
    assert_eq!(huge, vec![0x1b, b'[', b'M', 32 + 223, 33, 33]);
}
