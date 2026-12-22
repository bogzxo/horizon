# Dialog validation (C# `UIDialog` / `DialogChoice.Validate`)

Scope (owned): `crates/horizon-ui/src/dialogs.rs`, `crates/horizon-ui/tests/dialog_validation.rs`.

## C# reference
- `DialogChoice.Validate` (`Func<bool>?`) is checked in `UIDialog.Pick(index)`: if present and returns `false`, `Pick` returns without closing and without invoking `Picked`.
- All activation paths go through `Pick`: button `OnPressed`, `Cancel()` (Escape/outside cancel path uses last choice), and programmatic pick.
- Risky first choice keeps focus on last safe choice; Enter activates focused button; Escape picks last choice.

## Rust change
- Added additive `DialogValidator` + `Dialog::set_choice_validator/with_choice_validator/clear_choice_validator` (no public field break, no new deps).
- `Dialog::pick` now gates on validator: disabled/not-open/closing => no-op; validator `false` => shake + no close/no outcome/no actions; validator `true`/absent => existing close/outcome path.
- Because button click, Enter/Space (focused button), and Escape/cancel all route through `pick`/`cancel`, validation applies to button, default Enter, cancel, and host closure.

## Checks
- Source-only edit window respected (no Cargo jobs run during 16:08–16:14 SAST / 14:08–14:14 UTC; not run before 16:14 SAST per instruction).
- Pending after 16:14 SAST (scoped, shared target): `cargo test -p horizon-ui --test dialog_validation -- --nocapture` and `cargo check -p horizon-ui --lib --target wasm32-unknown-unknown`.
- No public construction/signature breaks; motion/reduced-motion code paths left intact.
