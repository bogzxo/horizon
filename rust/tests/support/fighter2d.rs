//! The files of the Fighter2D game, which are only read. `build.rs` ignores the tests that use them when
//! `HORIZON_FIGHTER2D` is not set, see there.

use std::path::PathBuf;

/// A folder or a file below the game's `Assets`.
pub fn assets(path: &str) -> PathBuf {
    let game = std::env::var_os("HORIZON_FIGHTER2D")
        .expect("HORIZON_FIGHTER2D is not set to the folder of the Fighter2D game");
    let assets = PathBuf::from(game).join("Assets");
    assert!(
        assets.join("ui/localisation/en-gb.hor").is_file(),
        "HORIZON_FIGHTER2D is set, but the game's assets are not at {}",
        assets.display()
    );
    assets.join(path)
}
