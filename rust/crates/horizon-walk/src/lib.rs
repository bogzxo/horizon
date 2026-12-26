//! Finds ways for whoever walks: over ground made of triangles, around walls, over steps and past each other.
//!
//! A [`Ground`] is a box of the world cut into tiles. Each tile is made of the triangles around it by itself, so a door that
//! opens or a wall that breaks costs only the tiles it touches. A [`Finder`] asks one ground for ways, and a [`Throng`] lets
//! those who walk make way for each other.
//!
//! Everything here gives the same bits for the same input on every system, and nothing goes on for ever, whatever it is given.
//! A [`Ground`] shares its tiles with its clones and with the snapshots of a game until one of them changes.
//!
//! The work is done by `navmesh-rs`, a translation of Recast and Detour. None of its types is seen from outside, so that
//! another one could take its place.
mod finder;
mod ground;
#[cfg(test)]
mod tests;
mod throng;

pub use finder::{Finder, Spot, Step, Way};
pub use ground::{Figure, Flood, Ground, Made, Tile};
pub use throng::{Throng, Walker};

/// Why a ground or one of its tiles couldn't be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalkError {
    /// The box has no size, a size that is no number, or more tiles than a ground may have.
    Size,
    /// The one who walks has a size that nobody can have.
    Figure,
    /// So much lies in one tile that it isn't made.
    TooMuch,
    /// Something `navmesh-rs` says.
    Other(String),
}

impl std::fmt::Display for WalkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size => write!(f, "the box needs a size, of at most {} tiles", ground::MOST_TILES),
            Self::Figure => write!(f, "`radius` and `height` have to be larger than nothing"),
            Self::TooMuch => write!(f, "there is too much in one place"),
            Self::Other(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for WalkError {}

impl From<navmesh_rs::Error> for WalkError {
    fn from(error: navmesh_rs::Error) -> Self {
        match error {
            navmesh_rs::Error::LimitExceeded | navmesh_rs::Error::FormatLimit(_) => Self::TooMuch,
            error => Self::Other(error.to_string()),
        }
    }
}
