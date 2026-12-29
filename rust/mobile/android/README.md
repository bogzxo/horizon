# Horizon Testing on Android (Rust)

Device verification harness (`cdylib`) for Android `NativeActivity`. `src/lib.rs` implements the entry point, accompanied by `AndroidManifest.xml` and `res/`.

## Build and install

Requires the Android NDK and Android SDK:

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk
cargo ndk -t arm64-v8a -o jniLibs build --release
```

- Package `jniLibs`, `AndroidManifest.xml`, and `res/` with `aapt2`/`apksigner`, `cargo apk`, or `xbuild`, then install with `adb install`.
- Verification runs on frame 10 and writes `report.txt` and `report.json` to `/sdcard/Android/data/dev.horizon.testing/files/checks` (retrieve with `adb pull`).

## Configuration and input

- Runtime settings are read from `horizon.env` in the app files directory (`adb shell run-as dev.horizon.testing`) as `HORIZON_NAME=value` lines via `horizon::mobile::settings`.
- Launch intent extras are not read.
- Do not enable `android:enableOnBackInvokedCallback` in `AndroidManifest.xml`, or Android intercepts Back before `winit` and `horizon::mobile::input` can translate it to Escape.
- To switch from `NativeActivity` to `GameActivity`, replace the `winit` feature with `android-game-activity` and use Android Studio's game activity template while keeping `android_main`.
