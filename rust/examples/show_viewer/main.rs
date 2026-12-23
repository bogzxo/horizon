//! Opens a 3D project in a window, to walk through it.
//!
//! `show_viewer [project folder] [description]`. Without arguments it opens the folder `project` beside the program.
//! The description is a file in that folder, `show.json` without a name. [`show::Show`] says what is in it.
//!
//! WASD moves, E and Q go up and down, Shift is faster. The right mouse button looks around while it is held, and
//! the wheel then changes the speed. Escape gives the mouse back. F1 shows the clusters. L changes the light, and 1
//! to 9 go to the project's cameras. Space starts and ends the show's walk, which draws the same pictures each time
//! and then says how long they took. It begins once no mesh is being built and no page is being loaded.

// Without the 3D renderer there is nothing to see.
#[cfg(feature = "nanite")]
mod show;
#[cfg(feature = "nanite")]
mod viewer;
#[cfg(feature = "nanite")]
#[path = "../show3d/volumes.rs"]
#[allow(dead_code)]
mod volumes;
#[cfg(feature = "nanite")]
#[path = "../show3d/walk.rs"]
mod walk;

#[cfg(feature = "nanite")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    viewer::run()
}

#[cfg(not(feature = "nanite"))]
fn main() {
    eprintln!("Build it with --features nanite.");
}
