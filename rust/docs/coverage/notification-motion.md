# Notification motion (NotificationFeed)

## Scope
- Owned: `crates/horizon-ui/src/work_cards.rs` (`NotificationFeed`), `crates/horizon-ui/tests/notification_motion.rs`, this doc.
- C# reference: `Horizon.UI/Components/Display/Notifications.cs` (`UINotification` / `Notifications`).

## C# semantics audited (actual)
- Swipe: pointer-down records control + start X; drag starts after 5px (`SWIPE_START`), rightward delta moves card, leftward resisted (`* 0.22`), dismiss detent at 88px with one-time haptic on crossing while dragging (`PlatformHaptics.Perform(HapticPattern.Alignment)`), fade by swipe offset (`SWIPE_FADE=160`, min alpha 0.25).
- Release/cancel: swipe-dismiss if offset >= dismiss threshold; otherwise snap back to 0 (spring; immediate when motion speed is 0). If release was a swipe, do not fire close/action click. If not swiping and pointer up is on same control, close card and invoke action callback.
- Motion: arrival/fade/ring/sweep animate; hover/pressed holds timer; reduced motion (`MotionSpeed<=0` / `MotionTime`) makes motion immediate.
- Close/action: close button or action tap dismisses card; action invokes callback.

## Rust changes (minimal)
- Added `NotificationCard::swipe_detent_fired` + read-only `NotificationCard::swipe_offset()` accessor (for tests/inspection; no field exposure).
- Drag emits domain event `Action::Custom("notify:{id}:haptic:alignment")` when crossing right-dismiss detent (no OS/device call). Host wiring required: map this event to platform haptic/alignment feedback where available.
- Pointer cancel now finishes swipe (dismiss if past threshold, else snap back/reset) instead of leaving offset stuck.
- Reduced motion (`horizon_tween::MotionPolicy::reduced_motion()`): swipe snap-back settles immediately (tick + non-dismiss release). Existing spring remains for normal motion.
- Existing click/close/action/swipe-consume behavior preserved.

## Tests
- `crates/horizon-ui/tests/notification_motion.rs` (actual `Ui` routing, `InputState::push` + `Pointer::mouse`): first layout/paint, left-drag resisted/no-dismiss then settle, reversal before threshold settles, right-dismiss emits detent+dismiss, swipe release below dismiss consumes (no close/action/dismiss), close tap emits/dismisses, reduced-motion snap-back.

## Results (real, scoped)
- `rustfmt --edition 2024 --check` on owned files: PASS.
- `cargo test --locked -p horizon-ui --test notification_motion` (`CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`): **PASS** (`3 passed; 0 failed`).
- `cargo check --locked -p horizon-ui --test notification_motion --target wasm32-unknown-unknown`: **PASS** (`Finished dev profile`).

## Risks / follow-up
- Host must wire `notify:{id}:haptic:alignment` to platform haptics; Rust intentionally has no OS/device call.
- Reduced-motion handling covers swipe snap-back; full C# `MotionTime` parity for arrival/fade/ring timing is not fully ported in this scoped change.
- Test uses layout-stable bottom-of-feed coordinates; it does not assert action-button hit position separately (close-button tap + swipe-consume covered).
## Input ownership and text scaling, 20 December 2026

The C# Notifications.cs HitTestVisible and ContainsHitPoint checks use actual cards. A feed can occupy more space than the drawn cards. Rust now uses its existing card, close and action geometry for the runtime point predicate as well as dispatch. Empty feeds, gaps, sliding margins and dismissed cards pass presses through. A positive text scale overrides the theme in both layout and paint. The layout host converts its skin-relative size to a ratio of the 13 px base. Zero restores the themed size. Limits continue to use max_shown.

The notification_motion integration suite includes a real button behind the feed, pointer-down and pointer-up events, sliding and settled card points, the gap between cards, a fading closed card, scale override and reset, swipe dismissal and motion reduction. These checks do not cover WebGPU rendering. The separate host correction replaces the full-viewport ToastStack produced by compositor.notifications with the NotificationFeed expected by the samples.
