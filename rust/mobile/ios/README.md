# Horizon Testing on iOS (Rust)

Device verification harness binary for iOS (`src/main.rs` and `Info.plist`).

## Build and install

Building for `aarch64-apple-ios` or `aarch64-apple-ios-sim` requires macOS with Xcode:

```sh
rustup target add aarch64-apple-ios
cargo build --release --target aarch64-apple-ios
```

- Bundle `target/aarch64-apple-ios/release/horizon-testing-ios` and `Info.plist` into a `.app` bundle, sign, and install—or use `cargo bundle --target aarch64-apple-ios` with `[package.metadata.bundle]`.
- Output reports are written to the app's Documents folder, visible through iOS file sharing in the Files app.
- The same `src/main.rs` runs directly in a desktop window via `cargo run`.
