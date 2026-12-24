//! Draws pictures of a 3D project without and with light probes, and says how long their light took.
//!
//! `light_probes <project folder> <description> <volumes> <folder for the pictures> [light=day] [cameras=street,overview]
//! [size=1600x900] [faces=96] [only=with] [lux=yes] [parts=yes]`
//!
//! The project and its description are those of `show_viewer`. The volumes are a list with `at`, `turn` around the y axis in
//! degrees, `size`, `spacing`, `blend` and `priority`. Everything goes the way of a game: the scene has components, and the
//! engine's own extraction and renderer draw it. Without probes the light that bounces is the show's `ambient`, and with
//! them that stands for it only where no volume is. With `lux=yes` the light that arrives at each pixel is saved beside the
//! picture as well, before any exposure: four half floats, red, green, blue and the share of the sky. The whole picture before
//! any exposure goes into a file `.light` of the same form. With `parts=yes` there is each picture without the shade of small
//! gaps too, one without bloom, one without rays over the screen and one without reflection probes as well.

#[cfg(feature = "nanite")]
#[path = "../show_viewer/show.rs"]
#[allow(dead_code)]
mod show;
#[cfg(feature = "nanite")]
mod studio;
#[cfg(feature = "nanite")]
#[path = "../show3d/volumes.rs"]
#[allow(dead_code)]
mod volumes;
#[cfg(feature = "nanite")]
#[path = "../show3d/walk.rs"]
#[allow(dead_code)]
mod walk;

#[cfg(feature = "nanite")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    studio::run()
}

#[cfg(not(feature = "nanite"))]
fn main() {
    eprintln!("Build it with --features nanite.");
}
