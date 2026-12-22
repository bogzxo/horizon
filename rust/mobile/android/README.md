# Horizon Testing on Android (Rust)

The device checks of `Horizon.Testing.Android` as one `cdylib` for `NativeActivity`. `src/lib.rs`
is `TestingActivity`, `AndroidManifest.xml` and `res/` are its manifest and theme.

Nothing here has been built. No Android target is installed where this was written, and the
launcher needs the NDK and an Android SDK. To build:

```
rustup target add aarch64-linux-android
cargo install cargo-ndk
cargo ndk -t arm64-v8a -o jniLibs build --release
```

Package `jniLibs`, `AndroidManifest.xml` and `res/` with `aapt2`/`apksigner` or `cargo apk`/`xbuild`,
then `adb install`. The checks run on frame 10 and write `report.txt` and `report.json` to
`/sdcard/Android/data/dev.horizon.testing/files/checks`, `adb pull` it.

Settings: `horizon.env` in the app's files folder (`adb shell run-as dev.horizon.testing`),
one `HORIZON_NAME=value` per line, see `horizon::mobile::settings`. C# also reads them from the
launch intent's extras, which need JNI and are not read here.

Back: the manifest must not set `android:enableOnBackInvokedCallback`. With it on, Android
handles Back itself and `winit` never sees it (`horizon::mobile::input` turns the key it does see
into Escape).

`GameActivity` instead of `NativeActivity`: swap winit's feature to `android-game-activity` and the
launcher's activity for Android Studio's game template; `android_main` stays.
