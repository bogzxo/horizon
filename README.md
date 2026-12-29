# Horizon

Horizon is a game engine for 2D and 3D, written in Rust. It renders through WebGPU on the desktop and in the browser. Games are scripted in [HIDL](https://github.com/bogzxo/hidl) and edited in [Hex](https://github.com/bogzxo/hex). Horizon also includes Horizon UI, the library that Hex is built on.

[Website](https://bogzxo.github.io/horizon) · [Your first 3D game](https://github.com/bogzxo/hex/blob/master/docs/guide/first-3d-game.md) · [Use from Rust](rust/README.md) · [Changes](CHANGELOG.md)

## Install

The engine is part of [Hex](https://bogzxo.github.io/hex) for Windows and Linux on x64 and macOS on Apple silicon. There is no separate download.

## First Game

1. In Hex, select **File > New Project...** and **3D Game**.
2. Press F5 to play it.
3. Change a script and save it. The running game reloads it.

**Publish...** creates a folder with the finished game for Windows, macOS, Linux or a browser.

## Use from Rust

The engine uses crates of HIDL, so both repositories have to be next to each other:

```sh
git clone https://github.com/bogzxo/horizon
git clone https://github.com/bogzxo/hidl
cd horizon/rust
cargo run --example hello_game
```

[rust/README.md](rust/README.md) describes the crates, the features and a first scene in Rust.

## Related Projects

- [Hex](https://github.com/bogzxo/hex): the editor
- [HIDL](https://github.com/bogzxo/hidl): the language for scripts, scenes and layouts

## License

[MIT](LICENSE). Licenses of included software are in [THIRD_PARTY.md](THIRD_PARTY.md).
