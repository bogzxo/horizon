# Terminal line syntax: the C# `TerminalLineTests` in Rust

Rust `crates/horizon-terminal/src/line_syntax.rs` (with private `line_syntax/{integration,blocks}.rs`) and
`crates/horizon-terminal/tests/term_line_syntax.rs`. Rows 51 to 60 of the manual mappings audit.

## What was there and what was added

The colouring, the command lookup and the completion already existed:
`intellisense::shell::{CommandLookup, ShellLine, ShellCompletion, LineKind}`, which the widget's
`terminal_widget::line::ShellLineColourer` wraps. Rows 51 to 58 only lacked tests, so `line_syntax` re-exports those
(no second parser) and the tests drive them with a pure `IntelliSenseHost` fixture. What did not exist, and was added:

* `shell_kind_of`, `integration_environment`, `cmd_prompt`, `commands_file` (row 59, `TerminalIntegration`).
* `BlockTracker`, `command_of`, `output_of` over `smart_blocks::CommandBlock` (row 60, the block half of `TerminalScreen`),
  including the output of a shell that never says OSC 133 C (cmd).
* `kind_letter`, `kinds_text`, the letters the C# tests write.
* One fix outside the module, in `intellisense/shell.rs`: `CommandLookup::new` gave zsh, fish and other shells no
  keywords; the C# gives them bash's (`_ => BashKeywordSet`), so `sudo nope` in zsh now reads `kkkk mmmm`.

## Per test

All ten are `horizon-terminal|it:term_line_syntax|<test>`, read and executed (22 passed, native).

| C# test (row) | Rust test | Match |
| --- | --- | --- |
| A_command_the_shell_has_is_green_and_one_it_hasnt_is_red (51) | `a_command_the_shell_has_is_green_and_one_it_hasnt_is_red` | exact |
| Every_command_of_a_pipeline_is_looked_up_and_a_redirection_is_followed_by_a_file (52) | `every_command_of_a_pipeline_is_looked_up_and_a_redirection_is_followed_by_a_file` | exact |
| Strings_closed_and_open_variables_and_comments (53) | `strings_closed_and_open_variables_and_comments` | exact |
| An_assignment_and_sudo_come_before_the_command (54) | `an_assignment_and_sudo_come_before_the_command` (+ `zsh_and_fish_read_sudo_as_a_keyword_like_bash`) | exact |
| Cmd_has_its_switches_and_its_percent_variables (55) | `cmd_has_its_switches_and_its_percent_variables` | exact |
| Powershell_has_its_blocks_and_its_cmdlets (56) | `powershell_has_its_blocks_and_its_cmdlets` | exact |
| A_file_or_folder_that_is_there_is_underlined (57) | `a_file_or_folder_that_is_there_is_underlined` | partial: fixture host, not a temp folder |
| A_lookup_offers_what_starts_with_what_is_typed (58) | `a_lookup_offers_what_starts_with_what_is_typed` | exact |
| Cmd_says_its_marks_and_its_folder_through_its_prompt (59) | `cmd_says_its_marks_and_its_folder_through_its_prompt` | exact |
| A_cmd_prompt_makes_blocks_with_the_output_worked_out (60) | `a_cmd_prompt_makes_blocks_with_the_output_worked_out` | exact |

Row 61 (`A_view_colours_the_line_typed_after_the_prompt_and_nothing_else`, the `TerminalView`) is not covered here.

## Rust-only cases

Letters, `shell_kind_of` by id and command line, cmd's prompt with a machine prompt, cmd's `PATH`, the Unix shells'
`DUSK_HOST` and WSL's `WSLENV`, zsh's `ZDOTDIR`, the commands file name, a shell that says C and D, a command that
wrote nothing, a wrapped typed line, and marks of the alternate screen.

## Public contract (for the widget, the line editor and the REPL)

```rust
use horizon_terminal::line_syntax::*;
kind_letter(LineKind) -> char;            kinds_text(&[LineKind]) -> String;
shell_kind_of(&TerminalProfile) -> ShellKind;     // ShellKind::{PowerShell,Bash,Cmd,Zsh,Fish,Other}, .as_str()
integration_environment(&TerminalProfile, commands_file: Option<&str>, enabled: bool, &IntegrationInputs) -> BTreeMap<String,String>;
IntegrationInputs { windows, prompt, path, zdotdir, wslenv, scripts: Option<&str>, zsh_scripts: bool }, ::bare(windows)
cmd_prompt(Option<&str>) -> String;       commands_file(&TerminalProfile, user_folder: &str) -> String;
BlockTracker::{new, track(&ScreenEvent), blocks(&Terminal) -> Vec<CommandBlock>, marks_seen, clear}
command_of(&Terminal, &CommandBlock) -> String;   output_of(&Terminal, &CommandBlock) -> String;
```

Consumers, none changed yet (they are other owners'):

* `crates/horizon-ui/src/terminal_widget/emulator.rs`, `EmulatorSource::blocks`: replace its mark list and block loop
  with a `BlockTracker` fed from `absorb` (`track(&event)` for every `ScreenEvent`). That gives it the worked-out output
  of cmd, the exit code on the last prompt as the C# does, and an output row never past its block.
* The code that starts a profile's process: `integration_environment` with the machine's `PROMPT`, `PATH`, `ZDOTDIR`,
  `WSLENV` and whether the scripts folder is there, and `commands_file` for the file `CommandLookup::set_written` reads.
* The line editor, the REPL and `ShellLineColourer` need nothing new: `ShellLine::colour(&str, Option<&str>)` stays the model.

## Second batch: the integration gaps, closed

Everything below is in `line_syntax` and tested in `term_line_syntax.rs` (38 cases, native with and without `hidl`).

* **Launch plan** (`TerminalIntegration.Command`, `MissingMarksReason`): `launch_command(&TerminalProfile, &Scripts) -> String`
  and `missing_marks_reason(&TerminalProfile, enabled, &Scripts) -> Option<&'static str>`. `Scripts { folder, windows,
  exists: &dyn Fn(&str) -> bool }`: the caller's own file check, so nothing here touches a file or starts a process.
  `msys_path`, `wsl_path` as the C# `MsysPath` / `WslPath`. Checked against the repository's real scripts
  (`Horizon.Terminal/Assets/terminal/shell`, read by the test through `Path::is_file`).
* **Row 57 on a real folder:** `a_file_or_folder_that_is_there_is_underlined_on_a_real_folder` makes `sub/` and `a.txt` under
  `CARGO_TARGET_TMPDIR`, colours through `SystemHost`, removes only what it made.
* **Blocks, the C# row-mark model** (`BlockTracker`, `RowMark`): marks are kept per row (stable row, counted from the first row
  ever written), the blocks are worked out when asked, as `TerminalScreen.Blocks()` does.
  * late marks (ConPTY): `set_late_marks(true)`, `track_with(event, now_ms, &Terminal)`, `settle`, `settle_if_quiet`
    (40 ms quiet, a prompt waits at most 1 s for its input mark), the prompt's height learned from the first prompt (clamp 1..4);
  * missing prompt inference: `guess_prompt(&Terminal)` (only while no mark has been seen), `guessed` on the block;
  * cls: `forget_rows(from, to)` (an erased row loses its marks and, if it was the last prompt, stops being the one a D goes to),
    `mark_cleared(row)` (ends the block above it), and `sync` forgets blank grid rows above the last prompt (a terminal that
    does not say erases);
  * `finished`, `last_exit`, `last_took` (seconds), `command_running`, `at_prompt`, `input(&Terminal)`, `last_output`;
  * lifetime: rows the scrollback let go of are dropped by `sync`, `blocks` never returns them, at most `MOST_MARKS` (20 000)
    marked rows are kept (a quarter, oldest first, go when it is passed), `unsaid` entries follow; `clear()` forgets all.
* **Unicode:** `command_of` / `output_of` read cells, skip wide-letter continuation cells, keep combining marks (test with
  CJK and `e` + U+0301).

### `BlockTracker::relocate` (for the emulator owner)

```rust
pub fn relocate(&mut self, f: impl FnMut(u64 /*row, counted from the first row ever written*/, usize /*column*/) -> Option<(u64, usize)>)
pub fn len(&self) -> usize;  pub fn is_empty(&self) -> bool;  pub fn serial(&self) -> u64
```
`f` gets every marked row with the column what is typed starts at on it (0 for a row with no input mark) and answers where that
is now, `None` to drop it. Rows that became one have their marks joined (the first's input kept); the last prompt, the input row,
and the commands waiting for their output follow. Not gated (wasm included). `serial` goes up with every mark taken, settled,
forgotten, relocated or cleared (the C# `Version++`), not on a call that changed nothing. One difference from
`EmulatorSource`'s own marks: a mark is a row's, not an event's, so a row has one input column.

### D and the exit code (C# `TerminalBlocks.cs`)

`case 'D': ... if (lastPrompt is not null) lastPrompt.Mark.Exit = code;`: the code goes to **the last prompt**, whether or not it has an
exit already (and `Mark.Exit` is `null`ed again by the next A). It is not "the last block lacking an exit", which is what
`EmulatorSource::blocks` does today. Test: `d_goes_to_the_last_prompt_even_when_it_has_an_exit_already` (D;0 then D;3 gives 3,
the next block's D;5 leaves it alone, a D with no code is 0). `last_exit` / `finished` count only a D that follows a C.

### Wiring for the widget and the host (real consumers, none edited here)

* `crates/horizon-ui/src/terminal_widget/emulator.rs`: replace `marks`, `at_prompt`, `input`, `handle_mark`, `blocks` and
  `resize_keeping_marks`'s mark half with one `BlockTracker`: `absorb` calls `tracker.track_with(&event, now_ms, &self.terminal)`
  for each `ScreenEvent` (C# `TerminalScreen.Mark`); once a tick `tracker.sync(&self.terminal, now_ms)` (C# `SettleIfQuiet`, called
  from `TerminalView.Activity.cs:25`); a key typed `tracker.settle(&self.terminal)` (C# `TerminalHost.cs:966`); Return on a shell
  without marks `tracker.guess_prompt(&self.terminal)` (`TerminalHost.cs:976, 997`); `set_late_marks(cfg!(windows) && conpty)`
  (`TerminalView.cs:256`); resize `tracker.relocate(...)`. `blocks()` is `tracker.blocks(&self.terminal)`, `at_prompt`
  `tracker.at_prompt()`, `input_start` `tracker.input(&self.terminal)`, `marks_seen` `tracker.marks_seen()`. The emulator must
  then say erases (below), or rely on `sync`.
* Process start (C# `TerminalHost.cs:138, 277`): `integration_environment(profile, Some(&commands_file(profile, user_folder)), enabled,
  &inputs)` for the environment, `launch_command(profile, &Scripts{..})` for the command line, `missing_marks_reason` for the
  "no marks" notice, `CommandLookup::set_written(file text)` when the commands file changes.
* A cross-owner need, `crates/horizon-terminal/src/lib.rs` (not touched): `Terminal` does not say when it erases rows.
  `sync` works it out from blank rows, which is the only thing a consumer can do, and `mark_cleared` needs a hint. If wanted:
  `ScreenEvent::Erased { from_row: u64, to_row: u64, main_screen: bool }` pushed from erase-in-line (from column 0 or whole line) and
  erase-in-display, and the host calls `forget_rows(from, to)` / `mark_cleared(from)` (full `ESC [ 2J` on the main screen).

## Intentional differences

* The file checks of a line go through `IntelliSenseHost`, `Scripts::exists`, the caller's: nothing here reads a file, scans a
  folder or the `PATH`, or reads the environment (`IntegrationInputs` carries it in).
* `commands_file`: a profile id over 80 characters is named by FNV-1a (16 hex digits), the C# by SHA-256. See the dependency plan below.
* The last block's `end_row` is the last row with anything on it (or the cursor's), as the widget's `EmulatorSource` has it, not
  the C#'s last row of the whole: the empty rows under the cursor are not output.
* A mark in the alternate screen is ignored (as `EmulatorSource` does); the C# keeps a mark per row of whichever grid is current.
* Late-mark time comes in as `now_ms`; the C# reads `Environment.TickCount64`.
* Reflow: the C# joins marks of rows that became one while it resizes; here the emulator owner says where rows went (`relocate`).

## Dependency plan for SHA-256 (for approval, no Cargo file changed)

`Cargo.lock` has no SHA-256 implementation (no `sha2`, `ring`, `digest`, ...), and none is a dependency of the workspace. Evidence
that a host-generated name is enough: both ends of the file get its path from the host, not from its name
(`TerminalHost.cs:138` passes `DUSK_COMMANDS_FILE` in the environment, `:277` opens the lookup on the same string), and the shell
rewrites the file at every start. So a Rust host only needs a stable, bounded name of its own, which `commands_file` already
gives; C# interoperability would only matter if a Rust and a C# terminal shared one `cache` folder, where a different name just
means the other host's list is not found until the shell writes its own. If byte for byte C# names are wanted anyway, the minimal
plan is one line in `crates/horizon-terminal/Cargo.toml`:

```toml
[dependencies]
sha2 = { version = "0.10", default-features = false }
```
(crates.io RustCrypto, no custom cryptography; `no_std`, builds for wasm; the lock gains `sha2`, `digest`, `crypto-common`,
`generic-array`, `typenum`, `block-buffer`, `version_check`, plus `cpufeatures` on x86 and aarch64.) Then
`hex(Sha256::digest(id.as_bytes()))` upper-case, 64 digits, as `Convert.ToHexString`. Recommendation: do not add it.

## Remaining parity gaps

* `Cleared` for a terminal that does not say it erased (see the `ScreenEvent::Erased` need above): `sync` forgets blank rows
  but cannot set `cleared`; the host sets it with `mark_cleared`.
* The reflow join of marks on resize is the emulator's to drive through `relocate`.
* Row 61, the view's `LineColourer` and `LineKindsText` (`TerminalView`), is not covered.

## Evidence

`CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, jobs 2, incremental off, `--locked`. Logs in
`C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner5\`:

| Command | Result | Log |
| --- | --- | --- |
| `cargo test -p horizon-terminal --test term_line_syntax` | 38 passed (22 first batch + 16 new) | `b-native-test2.log` (`b-native-test.log` is the first run: 37 passed, 1 failed, my own wrong profile in the bash launch test, `/usr/bin/bash --login` is not a bash by the C#'s rules; fixed in the test, the C# behavior kept and pinned) |
| `cargo test -p horizon-terminal --features hidl --test term_line_syntax` | 38 passed | `b-hidl-test.log` |
| `cargo test -p horizon-terminal --lib intellisense` | 19 passed | `b-lib-intellisense.log` |
| `cargo check -p horizon-terminal --target wasm32-unknown-unknown --lib --test term_line_syntax` | ok | `b-wasm.log` |
| `cargo check -p horizon-terminal --features hidl --target wasm32-unknown-unknown --lib` | ok | `b-wasm-hidl.log` |

First batch logs: `run1.log`, `run2-lib.log`, `run3-wasm.log`. Ledger rows: `manual-next\owner5.csv` (rows 51 to 60) and
`manual-next\owner5b.csv` (row 57 on a real folder). The wasm test is checked, not run (no runner).
