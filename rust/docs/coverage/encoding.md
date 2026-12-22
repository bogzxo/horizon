# Source encoding scan (corrupted literals)

Written 2026-12-20. A read-only scan of `horizon/rust` for source literals that lost their non-ASCII characters (turned into `?`) or were double-encoded (mojibake), compared with the C# sources. Nothing outside the terminal files was edited.

## What was found

Real corruption, all in the terminal scope and fixed (see `terminal.md`):

- `crates/horizon-terminal/src/lib.rs`, tests `byte_at_a_time_utf8_and_partial_csi` (the euro sign read as `?`) and `wide_and_combining_chars` (`a?b?c?` for `a`, a wide character, `b` with a combining acute, `c`, the wide character again). The C# comparison is `Horizon.Tests/UI/TerminalScreenTests.cs`, `Half_a_sequence_waits_for_the_rest_and_utf8_is_put_together_across_feeds` (`0xE2 0x82 0xAC`, code point `0x20AC`) and `A_wide_character_takes_two_cells_and_a_mark_combines_onto_the_one_before` (`a中b́c中`). Both are written back with `\u{}` escapes.
- `crates/horizon-ui/src/terminal_widget.rs`, test `grid_sgr_wide_combining_and_title`: a precomposed `é` where the C# shape is `e` plus a combining acute (the input had been normalised). Written back with an escape.
- `crates/horizon-ui/tests/terminal_transport.rs`, test `resize_preserves_unicode_cells_and_cursor_after_scrollback_trimming`: the literal began `?e\u{301}`, a `?` in front of the combining sequence, as the other fixed tests have a wide character there. There is no C# counterpart, so this is probable and not certain. It is now `\u{65e5}e\u{301}` (a wide character), which makes the test also cover a wide cell in the reflow. The scoped rerun of the file passed (6 passed, 1 ignored, then the opt-in case, see `terminal.md`).

Nothing else was found. In particular, outside the terminal files there is no literal in a `.rs` file whose `?` stands where a C# source line has a non-ASCII character, no mojibake and no invalid UTF-8.

## What is not corruption

- `?` that is syntax or data: the `?` and `??` of the HIDL lexers and parsers (`horizon-hidl`, `horizon-syntax/src/hidl_lex.rs`), regex and glob metacharacters (`horizon-syntax` `textmate_regex.rs`, `registry.rs`, `horizon-content/src/paths.rs` `m?ves.hor`, `horizon-tooling`'s `lsp_session.rs`), the CSI `?` private marker of the terminal (`b'?'`, `CSI ? 2026 l`), the placeholder `"?"` for an unknown name (`dap_session.rs`, `lsp_navigation.rs`, `find_bar.rs`, `three_body/hud.rs`, `gallery2d/ui_layouts.rs`), the replacement glyph `'?'` of the fonts and the icon fallback (`bitmap_font.rs`, `typography_reference.rs`, `rich_text.rs`, `panels.rs`), and the ternary `?` in comments quoting the C# or shader code (`horizon-lighting`).
- Five files start with a UTF-8 byte order mark: `horizon-graphics/src/batch.rs`, `horizon-graphics/src/effects/bloom.rs`, `horizon-particles/src/collision.rs`, `horizon-particles/src/types.rs`, `horizon-physics2d/src/body.rs`. It compiles and is harmless, but it is not the style of the other 598 files. Left as it is, they belong to other owners.
- `docs/coverage/settings.md` line 148 quotes mojibake (`Â·`, `â€º`, `â€¢`) on purpose, to describe a defect fixed in `settings/draw.rs`. It is documentation of a fix, not a defect.
- Question marks seen in a terminal or log are often the console's code page (the PowerShell and debugger output), not the file. Check the bytes (`xxd`, or the Python reproduction below) before calling a source corrupt. The corrupted test sources above contain a real `0x3F` byte, not a replacement for it.

## How it was scanned, and how to repeat it

The scripts are on C: (nothing large is written on D): `C:\Users\bogdan\AppData\Local\HorizonEncodingScan\scan.py` and `scan2.py`. They read files only. Run:

```
python -I C:\Users\bogdan\AppData\Local\HorizonEncodingScan\scan.py D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust D:\Dev\bogdan\repos\bogzxo\horizon\horizon C:\Users\bogdan\AppData\Local\HorizonEncodingScan\out
python -I C:\Users\bogdan\AppData\Local\HorizonEncodingScan\scan2.py D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust
```

- `scan.py` reads every `.rs` file (603, `target` skipped) as UTF-8 and reports: files that are not valid UTF-8, a byte order mark, mojibake sequences (`Ã`, `Â`, `â€`, `U+FFFD`), and every string or character literal that contains `?`. For each literal with a `?` it builds a pattern from the literal with each `?` replaced by "one or more non-ASCII characters" and searches the 748 C# source lines that contain a non-ASCII character. A hit means the Rust text matches a C# literal where a character was lost, which is the exact comparison. On the current checkout there is no hit. The method was checked against the known case: the old `"a?b?c?"` gives the pattern `a[^\x00-\x7f]+b[^\x00-\x7f]+c[^\x00-\x7f]+`, which matches the C# line `screen.Feed("a中b́c中");`. The 74 single `'?'` / `"?"` literals and the 437 literals with a `?` were read through by pattern (a `?` between letters, before a combining mark, alone), which found only the cases listed above.
- `scan2.py` also reads the other text files (`.md`, `.toml`, `.json`, `.txt`, shaders, scripts and others) for mojibake and invalid UTF-8, the `//` comments for a `?` where a dash or arrow was (all hits are the ternary operator or the CSI marker), and raw and byte strings.

Limits: the C# comparison finds only literals whose C# text is written with the raw character, not a `\u` escape, and only when the Rust literal is long enough to match; a literal that lost a character without leaving a `?` (a character dropped, or replaced by a space) would not be found, and a corrupted literal with no C# source (a Rust-only test) can only be judged by its pattern, as with `terminal_transport.rs` above. A fixture file read at run time (not an `.rs` file) is covered only for mojibake and invalid UTF-8.

## Checks

Results of the all-features, wasm test-source and opt-in shell runs after the quiet period are in `terminal.md` (all passed).
