# Mobile hosts: Android and iOS

Resolves blocker 10 of `phase1.md` (the mobile hosts had no Rust counterpart). Narrow note: what was
translated, from where, what is deliberately different, what was checked and what was not.

Nothing in this note has been run. No test, app, build, emulator, device or GPU was executed.

## What the Rust stack already covered

`winit` runs the Android and iOS lifecycles and the engine's host already reacts to them. None of
this was duplicated.

| C# | Rust |
| --- | --- |
| `AndroidSession`/`AndroidSurface` surface acquire, lose, detach wait | `winit` `resumed`/`suspended`; the host in `src/platform.rs` drops and recreates the wgpu surface, sends Focus(false) and pauses audio. No other thread draws, so the `WaitForRenderThread` protocol has nothing to wait for |
| `HorizonSurfaceView`, `AndroidPointers`, `IosPointers` touch | `WindowEvent::Touch` into `Pointer::touch` and the touch tracker (a re-down replaces, focus loss cancels all) |
| IME show/hide | UI hosts keep text focus and touch keyboard requests separate. Android winit maps set_ime_allowed to show_soft_input/hide_soft_input. iOS uses becomeFirstResponder/resignFirstResponder. |
| `HorizonAppDelegate`/`HorizonSceneDelegate`/`HorizonViewController`/`HorizonMetalView` | `winit`'s own UIKit delegates and `CAMetalLayer` view |

## What `src/mobile.rs` adds

| C# reference | Rust | Notes |
| --- | --- | --- |
| `AndroidDisplayInfo`, `IosDisplayInfo`, `AndroidSurface` size | `mobile::display` (`MobileDisplay`, `Orientation`), `MobileServices::poll` | surface pixels, density, refresh from the window and monitor; iOS uses `outer_size` (the whole screen), as `inner_size` is the safe area there |
| none (C# draws under the cutout) | `mobile::display::SafeArea`, `MobileSnapshot::safe_area` | new. Android polls `content_rect()` (`winit` forwards no inset change), iOS is the outer rect against the inner rect |
| `HorizonActivity.Input.cs` Back | `mobile::input` | Back arrives from `winit` as logical `BrowserBack` with no physical key and becomes Escape |
| `AndroidStorage`, `IosStorage`, `AndroidPaths.Inside` | `mobile::storage` (`MobileStorage`, `MobileStorageRoots`), `mobile::android`, `mobile::ios` | installed through `desktop::PlatformStorage::set`; writes go through `DiskStorage` so a save stays atomic |
| `AndroidSettings`, `IosBootstrap` (`horizon.env`) | `mobile::settings` | `HORIZON_*` names, file then extras |
| `HorizonActivity` fullscreen and keep screen on | `mobile::android` (`MobileConfig`, `set_window_flags`) | |
| `AndroidHost`/`HorizonActivity` creating the engine | `mobile::prepare_event_loop`, `mobile::android::install` | Android needs its `AndroidApp` to build the event loop |
| `AndroidLogger`, `SurfaceRecord` | `mobile::LifecycleRecord` | last 256 lifecycle lines |
| `Horizon.Testing.Android/Checks/DeviceChecks.cs`, `DeviceChecksScene.cs` | `mobile::checks` | display, surface generation, saves (commit, abandon, outside refused), nested cache folder, plus a safe area check. Writes `report.txt` and `report.json` |
| `Horizon.Testing.Android` (`AndroidManifest.xml`, `TestingActivity`), `Horizon.Testing.iOS` (`Info.plist`, `AppDelegate`) | `mobile/android/`, `mobile/ios/` | launcher crates with their own `[workspace]`, holding the only `unsafe` |

C# files read for this: `Horizon.Platform.Android/{Hosting,Input,Storage,Surface,Bootstrap}`,
`Horizon.Platform.iOS/{Hosting,Input,Storage,Surface,Bootstrap}`, `Horizon.Testing.Android/{Checks,AndroidManifest.xml}`,
`Horizon.Testing.iOS/Info.plist`.

## Intentional differences

- No surface detach wait (see above). Surface generation is counted per `resumed`.
- Safe area is new. C# games lay out under the cutout themselves.
- Back is mapped to Escape on key press and release, without the C# 250 ms de-bounce, because `winit`
  delivers one path. The manifest must not set `enableOnBackInvokedCallback` (C# does), or Android
  swallows Back before `winit` sees it. `BackQuits` is not provided; the game handles Escape.
- Intent extras and immersive sticky need JNI, which `android-activity` does not expose. The launcher reads
  `horizon.env` only; the theme in `mobile/android/res` hides the bars.
- The Android cache folder is the sibling of the files folder (`android-activity` has no cache path).
- The device checks leave out what Rust has no counterpart of: the asset index and the AAudio stream.
- No gamepads, haptics or sensors: `gilrs` has no mobile backend and audio is the engine's `cpal`.
- `unsafe` only in the launchers (`#[unsafe(no_mangle)]`, `std::env::set_var`); the workspace forbids it.
- iOS launcher has no scene delegate: `winit` registers its own, so the `UISceneDelegateClassName` of the
  C# `Info.plist` was not copied.

## Root bindings (landed)

The engine author made them: `pub mod mobile;` in `lib.rs`, `prepare_event_loop` in `GameEngine::run`, and the host's
`MobileServices` registration and lifecycle calls. `arboard` is gated off Android and iOS in the manifest, and the
`mundy`/`rfd` calls in `horizon-ui` and `src/desktop/commands.rs` are gated the same way (these were compile errors on
iOS until they were gated, see the iOS rows below).

## Checks

All commands run in the real tree (`D:\...\horizon\rust`, no scratch crate), `--offline`, `cargo check` only, with
`CARGO_TARGET_DIR` in the session's scratch folder and not in the checkout. No test, app, build, emulator, GPU or device ran.

Target installation, as asked: `rustup target add aarch64-linux-android aarch64-apple-ios` on the active
`stable-x86_64-pc-windows-msvc` toolchain. It downloaded the two standard libraries (`info: downloading 2 components`) and
nothing else: no NDK, no Xcode, no Android SDK, no default-toolchain switch. Installed targets now:
`aarch64-apple-ios`, `aarch64-linux-android`, `wasm32-unknown-unknown`, `x86_64-pc-windows-msvc`.
Before it, `cargo check --target aarch64-linux-android` stopped at the first dependency with `E0463: can't find crate for core`.

| Directory | Command | Result |
| --- | --- | --- |
| `rust/` | `cargo check -p horizon --lib --tests` | Finished |
| `rust/` | `cargo check -p horizon --lib --tests --no-default-features` | Finished |
| `rust/` | `cargo check -p horizon --lib --tests --target wasm32-unknown-unknown` | Finished |
| `rust/` | `cargo check -p horizon --lib --tests --no-default-features --target wasm32-unknown-unknown` | Finished |
| `rust/` | `cargo check -p horizon --lib --tests --no-default-features --features gameplay,assets,tools,effects --target aarch64-apple-ios` | Finished, including the `mobile` unit tests' sources |
| `rust/mobile/ios` | `cargo check --no-default-features` (host build of the launcher) | Finished |
| `rust/mobile/ios` | `cargo check --no-default-features --target aarch64-apple-ios` | Finished: `mobile::ios`, the iOS branches of `safe_area` and `surface_size`, `main.rs` |
| `rust/mobile/android` | `cargo check --no-default-features --target aarch64-linux-android` | Finished: `mobile::android::native` (`install`, `prepare`, `storage_roots`, `external_files`, `apply_window_flags`, `content_rect`), the Android branches, `android_main` |
| `rust/mobile/ios` | `cargo check --target aarch64-apple-ios` (with `audio`) | **fails**, `coreaudio-sys v0.2.18` build script |
| `rust/mobile/android` | `cargo check --target aarch64-linux-android` (with `audio`) | **fails**, `oboe-sys v0.6.1` build script |
| `rust/` | `rustfmt --edition 2024 --check --config skip_children=true` on `src/mobile.rs`, `src/mobile/*.rs`, `mobile/android/src/lib.rs`, `mobile/ios/src/main.rs` | clean |

No warning comes from `src/mobile*` or the launchers in any of these runs.

`cargo check -p horizon --target aarch64-linux-android` from `rust/` cannot work by itself: `winit` builds `android-activity`
only with `android-native-activity` or `android-game-activity`, which the launcher turns on, so Android is checked through
`mobile/android`. For the same reason the `mobile` unit tests have no Android check (only the launcher's code and the
library's Android branches are type-checked there).

The launchers have their own `Cargo.lock` (copied from the root's, plus `android_logger 0.14.1`, `android_log-sys 0.3.2` and
`env_filter 0.1.4`, fetched from the registry on the first Android check). `audio` is a launcher feature
(`default = ["audio"]`) so that everything but the sound device can be checked where its build script cannot run.

### Why the `audio` variants fail

`horizon/audio` pulls `cpal`, whose build scripts need a toolchain that is not on this Windows machine:

- Android, `oboe-sys`: compiles Oboe's C++ and finds no NDK sysroot: `fatal error: 'dlfcn.h' file not found`,
  `'cassert' file not found`, `'android/log.h' file not found`. Needs the Android NDK (clang plus its sysroot; `ANDROID_NDK_HOME`
  and a `CC_aarch64_linux_android`/linker setup, or `cargo ndk`). Command once installed:
  `cd mobile/android && cargo check --target aarch64-linux-android`.
- iOS, `coreaudio-sys`: `bindgen` finds no Apple headers: `fatal error: 'AudioUnit/AudioUnit.h' file not found`. Needs the iOS SDK
  from Xcode (`COREAUDIO_SDK_PATH`/`SDKROOT`), which only exists on a Mac. Command there:
  `cd mobile/ios && cargo check --target aarch64-apple-ios`.

Not worked around: the NDK and Xcode are SDK installs and a staged fake sysroot would hide what is missing. The failure is in
build scripts, so it says nothing about the Rust sources of the audio crate on a phone.

### Other workers' crates, seen while checking

Runs failed in the middle of other workers' edits and passed on repeating: `horizon-ui` (`color_for_kind`, `register_system`/
`register_native`/`sync_window_dark_mode` called from `src/desktop/commands.rs` on iOS before they were gated), `horizon-syntax`
(`bundled`, `textmate_scope`), `src/pipeline2d.rs` (`render_with_material`). All were gone when the final runs above were made.

### Not covered by any check

- Link steps. `cargo check` stops before the linker, so nothing says an Android `cdylib` or an iOS binary links, or that
  `android_main` is found by `NativeActivity`.
- The APK and the `.app`: manifest, `res/` and `Info.plist` were not validated by `aapt2` or Xcode.
- Behavior: no test ran, so no assertion of the unit tests has been observed, only that their sources type-check (native, wasm
  and iOS; the Android target checks no test sources, see above).
- Whether the mobile targets build with the `editor` and `gamepad` features (`horizon-terminal`, `gilrs`) was not tried; the
  launchers leave them off.

## Remaining blockers

- `audio` (`cpal`) on a phone: needs the Android NDK and, for iOS, Xcode's SDK on a Mac, see "Why the `audio` variants fail".
  Until a machine with them checks it, the production feature set (`audio` on) is unchecked for both mobile targets.
- `editor` and `gamepad` (`horizon-terminal`, `gilrs`) are off in the launchers and untried for mobile. `gilrs` has no mobile
  backend, so `gamepad` probably needs the same target gating `arboard` got.
- Link and package steps (see "Not covered by any check").
- Intent extras, immersive sticky mode and a real cache directory need JNI or the theme.
- Nothing has run on a device: layout under a real cutout, Back, resume after background and the check report are untested.

## Touch software keyboard

SceneContext::update_ui, the focused compositor module, Scene2DContext and secondary UI scenes forward Ui::ime_enabled and Ui::soft_keyboard_requested together. In winit 0.30.13, platform_impl/android/mod.rs and platform_impl/ios/window.rs couple set_ime_allowed to showing or hiding the keyboard. On those two targets the window enables that switch only for a focused text widget with a touch request. Hardware typing can still deliver key events. This API does not expose a separate mobile IME switch for hardware composition. Desktop and browser windows continue to use text focus for IME. Explicit manual SceneCommands::set_ime calls retain their previous behavior. No OS keyboard visibility test has run on a phone.
