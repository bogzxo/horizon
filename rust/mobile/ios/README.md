# Horizon Testing on iOS (Rust)

`Horizon.Testing.iOS` as a binary. `src/main.rs` is `AppDelegate.cs` and `Info.plist` is its
property list.

Nothing here has been built. iOS targets (`aarch64-apple-ios`, `aarch64-apple-ios-sim`) need a Mac
with Xcode, and neither the Mac nor the targets are on the machine this was written on. On a Mac:

```
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
```

Copy `target/aarch64-apple-ios/release/horizon-testing-ios` and `Info.plist` into a `.app`,
sign and install (or let `cargo bundle --target aarch64-apple-ios` do it, `[package.metadata.bundle]`).
The report is in the app's Documents folder, which file sharing shows in the Files app.

The same `main.rs` builds on a desktop (`cargo run`), in a window.
