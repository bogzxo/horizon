//! Draws an animated model the way a game does, with the engine's own components, extraction and renderer.
//!
//! `characters3d <project folder> <model in it> <folder for the pictures> <what> [name=value]`, where `what` is
//!
//! - `film=Walking,Running`: the model walks over the ground and fades into running, 30 pictures a second at
//!   fixed times.
//! - `clips=Idle,Walking`: six moments of each clip, on the spot.
//! - `fade=Walking,Running`: eight moments of the way from one clip to the other.
//! - `points=Walking,0.4`: writes where every vertex of the finest level is at that time, as text, and draws nothing.
//!
//! `scale=0.4` is the size of the model, `height=1.8` how high the camera looks, `speeds=2,5` how many metres a second it
//! walks and runs, `size=1280x720`, `seconds=8`, `vulkan`, and `turned` for
//! a model that looks along -z.

#[cfg(feature = "nanite")]
mod stage;

#[cfg(feature = "nanite")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    stage::run()
}

#[cfg(not(feature = "nanite"))]
fn main() {
    eprintln!("Build it with --features nanite.");
}
