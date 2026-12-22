# Terminal key/mouse encoding coverage (reference)

Scope: crates/horizon-terminal/tests/reference_key_encoding.rs only (no production changes).

## C# reference
- Horizon.Terminal/TerminalKeys.cs (Key, Character, Mouse, Paste).

## Rust public paths compared
- horizon_terminal::TerminalInput::{key, character, mouse, mouse_bytes, paste}
- horizon_terminal::{Key, Modifiers}

## Added exact comparisons
- Kitty/non-BMP scalar: character("😀", Alt|Ctrl, kitty_flags=1) => ESC [ 128512 ; 7 u; same scalar via key(Key::Char('😀'), ...).
- Kitty disambiguate (bit 1) boundaries: modified Enter/Tab/Backspace use CSI-u; unmodified stay legacy; plain char key without modifiers returns None; character() with Shift-only under kitty flag returns text unchanged.
- Mouse SGR geometry/modifier boundaries: 1-based coords preserved (col=222,row=223 => ;223;224), modifier bits Shift+Alt+Ctrl plus motion => code 60, release uses m.
- Mouse X10 clamp/release: bytes are ESC [ M <cb> <cx> <cy> with +32/+33; coords clamp at 222 (=> 255), code clamps at 223 (=> 255), release forces low bits to 3.

## Real gaps / not represented by public Rust API
- Kitty keyboard protocol event types/release reporting and text-associated reporting flags are not exposed by TerminalInput::key/character (only disambiguate bit 1 is checked). No public API for release events.
- modifyOtherKeys mode is not represented in TerminalInput public encoding API.
- TerminalInput::key has no KeypadEnter variant parity check (Rust Key enum has Enter only; C# maps Enter|KeypadEnter).
- SGR mouse encoding does not clamp coordinates (matches C#), but Rust uses usize + 1 formatting; extreme usize::MAX overflow is not tested.

## Checks
- Scoped native cargo test --locked -p horizon-terminal --test reference_key_encoding and wasm32 cargo check --locked -p horizon-terminal --test reference_key_encoding --target wasm32-unknown-unknown run (see handoff for exact outcomes).
