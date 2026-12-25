#![forbid(unsafe_code)]

pub mod image_range;
pub mod map;
pub mod object;
pub mod occlusion;
mod painted;
pub mod pathfinding;
pub mod properties;
pub mod rooms;
pub mod silhouette;

#[cfg(feature = "graphics")]
pub mod render;

pub use image_range::ImageRange;
pub use map::{
    ObjectAlignment, TileAnimationFrame, TileCollisionRect, TileCollisionShape, TileFlip, TileMap,
    TileMapBox, TileMapCellRef, TileMapCollider, TileMapError, TileMapLayer, TileMapLayerKind,
    TileMapResolvedCell, TileMapTile, TileMapTileRef, TileQuad,
};
pub use object::{TileMapObject, TileMapObjectDispatcher, TileMapShape};
pub use occlusion::GeometryOcclusion;
pub use pathfinding::{TileMapAgent, TileMapMove, TileMapPathStep, TileMapPathfinder};
pub use properties::TileMapProperties;
pub use rooms::{TileMapDoor, TileMapRoom, TileMapRooms};
pub use silhouette::SilhouetteMask;

#[cfg(feature = "graphics")]
pub use render::{TileDrawOptions, TileImageResolver};
