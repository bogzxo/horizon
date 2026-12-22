//! Tells the tests whether the files of the Fighter2D game are there. Some tests play its real sounds and read its
//! real texts, and the game is a repository of its own. A test can only be ignored when it is built, so this
//! is asked here: with `HORIZON_FIGHTER2D` set to the folder of the game they run, without it they are ignored.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HORIZON_FIGHTER2D");
    println!("cargo:rustc-check-cfg=cfg(fighter2d)");
    if std::env::var_os("HORIZON_FIGHTER2D").is_some_and(|folder| !folder.is_empty()) {
        println!("cargo:rustc-cfg=fighter2d");
    }
}
