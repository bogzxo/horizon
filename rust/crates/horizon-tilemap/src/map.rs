use std::{collections::HashMap, sync::OnceLock};

use glam::{Vec2, Vec3, Vec4};
use horizon_core::shelf::Kept;
use roxmltree::Document;

use crate::properties::{
    TileMapProperties, attr_bool, attr_f32, attr_i32, attr_u32, parse_color, parse_properties,
    resolve_path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TileMapLayerKind {
    Tiles,
    Objects,
    Image,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileFlip(u8);

impl TileFlip {
    pub const NONE: Self = Self(0);
    pub const HORIZONTAL: Self = Self(1);
    pub const VERTICAL: Self = Self(2);
    pub const DIAGONAL: Self = Self(4);

    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
    pub fn bits(self) -> u8 {
        self.0
    }
    pub fn from_bits(bits: u8) -> Self {
        Self(bits & 7)
    }
}
impl std::ops::BitOr for TileFlip {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}
impl std::ops::BitOrAssign for TileFlip {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileAnimationFrame {
    pub tile_gid: u32,
    pub duration_seconds: f32,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileCollisionRect {
    pub min: Vec2,
    pub size: Vec2,
}

#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum TileCollisionShape {
    Rect { min: Vec2, size: Vec2 },
    Ellipse { min: Vec2, size: Vec2 },
    Polygon(Vec<Vec2>),
    Polyline(Vec<Vec2>),
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapCollider {
    pub shape: TileCollisionShape,
    pub one_way: bool,
    pub layer_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ObjectAlignment {
    #[default]
    Unspecified,
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl ObjectAlignment {
    fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "topleft" => Self::TopLeft,
            "top" => Self::Top,
            "topright" => Self::TopRight,
            "left" => Self::Left,
            "center" => Self::Center,
            "right" => Self::Right,
            "bottomleft" => Self::BottomLeft,
            "bottom" => Self::Bottom,
            "bottomright" => Self::BottomRight,
            _ => Self::Unspecified,
        }
    }
    pub fn anchor(self) -> Vec2 {
        match self {
            Self::TopLeft => Vec2::new(0.0, 0.0),
            Self::Top => Vec2::new(0.5, 0.0),
            Self::TopRight => Vec2::new(1.0, 0.0),
            Self::Left => Vec2::new(0.0, 0.5),
            Self::Center => Vec2::new(0.5, 0.5),
            Self::Right => Vec2::new(1.0, 0.5),
            Self::BottomLeft => Vec2::new(0.0, 1.0),
            Self::Bottom => Vec2::new(0.5, 1.0),
            Self::BottomRight => Vec2::new(1.0, 1.0),
            Self::Unspecified => Vec2::new(0.0, 1.0),
        }
    }
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapTile {
    pub gid: u32,
    pub id: u32,
    pub tileset_name: String,
    pub class: String,
    pub properties: TileMapProperties,
    pub image_path: String,
    /// left, top, right, bottom in pixels in source image
    pub source: Vec4,
    /// draw size in world/pixel units
    pub size: Vec2,
    /// tileset tile offset in world units (Y up)
    pub offset: Vec2,
    pub animation: Vec<TileAnimationFrame>,
    pub collision: Vec<TileCollisionRect>,
    pub collision_shapes: Vec<TileCollisionShape>,
    pub object_alignment: ObjectAlignment,
}

/// A tile borrowed from its tileset, what [`TileMap::tile_ref`] gives for a GID. It has the same
/// things as [`TileMapTile`] but copies none of them, which is what a loop over every cell of
/// every layer of every frame wants. [`to_owned`](Self::to_owned) makes the owned tile.
#[derive(Clone, Copy, Debug)]
pub struct TileMapTileRef<'a> {
    pub gid: u32,
    pub id: u32,
    pub tileset_name: &'a str,
    pub class: &'a str,
    pub image_path: &'a str,
    /// left, top, right, bottom in pixels in source image
    pub source: Vec4,
    /// draw size in world/pixel units
    pub size: Vec2,
    /// tileset tile offset in world units (Y up)
    pub offset: Vec2,
    pub collision: &'a [TileCollisionRect],
    pub collision_shapes: &'a [TileCollisionShape],
    pub object_alignment: ObjectAlignment,
    properties: Option<&'a TileMapProperties>,
    animation_first_gid: u32,
    animation_frames: &'a [TileAnimationFrame],
}

impl<'a> TileMapTileRef<'a> {
    /// The properties of the tile, none for a tile the tileset says nothing about.
    pub fn properties(&self) -> &'a TileMapProperties {
        static NONE: std::sync::OnceLock<TileMapProperties> = std::sync::OnceLock::new();
        self.properties
            .unwrap_or_else(|| NONE.get_or_init(TileMapProperties::empty))
    }

    pub fn is_animated(&self) -> bool {
        !self.animation_frames.is_empty()
    }

    /// The frames of its animation, each with the GID of the tile to show.
    pub fn animation(&self) -> impl Iterator<Item = TileAnimationFrame> + 'a {
        let first_gid = self.animation_first_gid;
        self.animation_frames
            .iter()
            .map(move |frame| TileAnimationFrame {
                tile_gid: first_gid + frame.tile_gid,
                duration_seconds: frame.duration_seconds,
            })
    }

    /// The GID of the tile its animation shows `elapsed_seconds` in, its own for one that is
    /// not animated. A frame lasts at least a millisecond.
    pub fn animation_gid_at(&self, elapsed_seconds: f32) -> u32 {
        if self.animation_frames.is_empty() {
            return self.gid;
        }
        let total: f32 = self
            .animation_frames
            .iter()
            .map(|f| f.duration_seconds.max(0.001))
            .sum();
        if total <= 0.0 {
            return self.gid;
        }
        let mut t = elapsed_seconds % total;
        if t < 0.0 {
            t += total;
        }
        for frame in self.animation_frames {
            let d = frame.duration_seconds.max(0.001);
            if t < d {
                return self.animation_first_gid + frame.tile_gid;
            }
            t -= d;
        }
        self.animation_frames
            .last()
            .map_or(self.gid, |f| self.animation_first_gid + f.tile_gid)
    }

    pub fn to_owned(&self) -> TileMapTile {
        TileMapTile {
            gid: self.gid,
            id: self.id,
            tileset_name: self.tileset_name.to_string(),
            class: self.class.to_string(),
            properties: self.properties().clone(),
            image_path: self.image_path.to_string(),
            source: self.source,
            size: self.size,
            offset: self.offset,
            animation: self.animation().collect(),
            collision: self.collision.to_vec(),
            collision_shapes: self.collision_shapes.to_vec(),
            object_alignment: self.object_alignment,
        }
    }
}

impl TileMapTile {
    /// This tile as a borrowing one, for code that takes either.
    pub fn as_ref_tile(&self) -> TileMapTileRef<'_> {
        TileMapTileRef {
            gid: self.gid,
            id: self.id,
            tileset_name: &self.tileset_name,
            class: &self.class,
            image_path: &self.image_path,
            source: self.source,
            size: self.size,
            offset: self.offset,
            collision: &self.collision,
            collision_shapes: &self.collision_shapes,
            object_alignment: self.object_alignment,
            properties: Some(&self.properties),
            animation_first_gid: 0,
            animation_frames: &self.animation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TileMapBox {
    pub min: Vec2,
    pub size: Vec2,
    pub one_way: bool,
}
impl TileMapBox {
    pub fn max(self) -> Vec2 {
        self.min + self.size
    }
    pub fn centre(self) -> Vec2 {
        self.min + self.size * 0.5
    }
}

#[derive(Clone, Debug)]
pub struct TileMapResolvedCell {
    pub x: i32,
    pub y: i32,
    pub gid: u32,
    pub flip: TileFlip,
    pub center: Vec2,
    pub tile: TileMapTile,
}

/// A cell of a layer with its tile borrowed, `TileMapResolvedCell` without the copies.
#[derive(Clone, Copy, Debug)]
pub struct TileMapCellRef<'a> {
    pub x: i32,
    pub y: i32,
    pub gid: u32,
    pub flip: TileFlip,
    pub center: Vec2,
    pub tile: TileMapTileRef<'a>,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapLayer {
    pub name: String,
    pub class: String,
    pub kind: TileMapLayerKind,
    pub group: String,
    pub properties: TileMapProperties,
    pub visible: bool,
    pub opacity: f32,
    pub tint: Vec3,
    pub parallax: Vec2,
    pub world_offset: Vec2,
    pub scroll: Vec2,
    pub drift: Vec2,
    pub emissive: f32,
    pub is_foreground: bool,
    pub is_collidable: bool,
    pub is_one_way: bool,
    pub casts_shadows: bool,
    pub blocks_light: bool,
    pub image_path: Option<String>,
    pub repeat_x: bool,
    pub repeat_y: bool,
    pub image_x: f32,
    pub image_y: f32,
    pub(crate) gids: Kept<Vec<u32>>,
    pub(crate) flips: Kept<Vec<TileFlip>>,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) left: i32,
    pub(crate) top: i32,
}

impl TileMapLayer {
    pub fn tiles(&self, map: &TileMap) -> Vec<TileMapResolvedCell> {
        if self.kind != TileMapLayerKind::Tiles || self.gids.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for row in 0..self.height {
            for col in 0..self.width {
                let x = col + self.left;
                let y = row + self.top;
                if let Some(cell) = self.get_tile_resolved(map, x, y) {
                    out.push(cell);
                }
            }
        }
        out
    }

    pub fn get_tile_gid(&self, x: i32, y: i32) -> Option<(u32, TileFlip)> {
        let idx = self.index_of(x, y)?;
        Some((
            *self.gids.get(idx)?,
            *self.flips.get(idx).unwrap_or(&TileFlip::NONE),
        ))
    }

    pub fn get_tile_resolved(&self, map: &TileMap, x: i32, y: i32) -> Option<TileMapResolvedCell> {
        let (gid, flip) = self.get_tile_gid(x, y)?;
        let tile = map.resolve_tile(gid)?;
        Some(TileMapResolvedCell {
            x,
            y,
            gid,
            flip,
            center: map.tile_to_world(x, y) + self.world_offset,
            tile,
        })
    }

    /// As [`get_tile_resolved`](Self::get_tile_resolved) with the tile borrowed from the map
    /// instead of copied.
    pub fn get_cell_ref<'a>(&self, map: &'a TileMap, x: i32, y: i32) -> Option<TileMapCellRef<'a>> {
        let (gid, flip) = self.get_tile_gid(x, y)?;
        let tile = map.tile_ref(gid)?;
        Some(TileMapCellRef {
            x,
            y,
            gid,
            flip,
            center: map.tile_to_world(x, y) + self.world_offset,
            tile,
        })
    }

    pub fn set_tile(&mut self, x: i32, y: i32, gid: u32, flip: TileFlip) -> bool {
        let Some(idx) = self.index_of(x, y) else {
            return false;
        };
        if idx >= self.gids.len() {
            return false;
        }
        self.gids[idx] = gid;
        if idx < self.flips.len() {
            self.flips[idx] = flip;
        }
        true
    }

    fn index_of(&self, x: i32, y: i32) -> Option<usize> {
        let col = x - self.left;
        let row = y - self.top;
        if col < 0 || row < 0 || col >= self.width || row >= self.height {
            return None;
        }
        Some((row * self.width + col) as usize)
    }
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct TileSetInfo {
    pub(crate) first_gid: u32,
    pub(crate) source_path: Option<String>,
    pub(crate) name: String,
    pub(crate) tile_width: f32,
    pub(crate) tile_height: f32,
    pub(crate) tile_count: u32,
    pub(crate) columns: u32,
    pub(crate) spacing: f32,
    pub(crate) margin: f32,
    pub(crate) image_path: Option<String>,
    pub(crate) image_width: i32,
    pub(crate) tile_offset: Vec2, // world units (Y up)
    pub(crate) object_alignment: ObjectAlignment,
    #[serde(serialize_with = "crate::properties::serialize_ordered")]
    pub(crate) tiles: HashMap<u32, TileDef>,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct TileDef {
    pub(crate) class: String,
    pub(crate) properties: TileMapProperties,
    pub(crate) image_path: Option<String>,
    pub(crate) image_width: i32,
    pub(crate) image_height: i32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) animation: Vec<TileAnimationFrame>,
    pub(crate) collision: Vec<TileCollisionRect>,
    pub(crate) collision_shapes: Vec<TileCollisionShape>,
}

#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMap {
    pub path: String,
    pub origin: Vec2,
    pub parallax_origin: Vec2,
    pub opacity: f32,
    pub time: f32,
    pub snap_parallax: bool,
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub top: i32,
    pub tile_size: Vec2,
    pub background_color: Option<Vec4>,
    pub properties: TileMapProperties,
    pub layers: Vec<TileMapLayer>,
    pub objects: Kept<Vec<crate::object::TileMapObject>>,
    pub(crate) tilesets: Kept<Vec<TileSetInfo>>,
    pub(crate) dependencies: Vec<String>,
    pub(crate) directory: String,
    /// Of a map that is from a `.tiles.hor`.
    pub(crate) painted: Option<Kept<crate::painted::Painted>>,
    /// See [`TileMap::reach`].
    #[serde(skip)]
    pub(crate) reach: OnceLock<TileReach>,
}

/// How many cells beyond its own the largest tiles of a map take on each side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TileReach {
    pub(crate) left: i32,
    pub(crate) right: i32,
    pub(crate) up: i32,
    pub(crate) down: i32,
}

impl TileMap {
    /// All declared image dependencies, including animation frames that are
    /// not visible at load time. Paths are relative to the content source.
    pub fn image_paths(&self) -> impl Iterator<Item = &str> {
        self.layers
            .iter()
            .filter_map(|layer| layer.image_path.as_deref())
            .chain(self.tilesets.iter().flat_map(|set| {
                set.image_path.as_deref().into_iter().chain(
                    set.tiles
                        .values()
                        .filter_map(|tile| tile.image_path.as_deref()),
                )
            }))
    }

    /// External tilesets and templates read by the content loader.
    pub fn dependencies(&self) -> impl Iterator<Item = &str> {
        self.dependencies.iter().map(String::as_str)
    }

    pub fn directory(&self) -> &str {
        &self.directory
    }

    /// Shifts map origin, parallax origin, and all loaded objects by `shift`.
    pub fn relocate(&mut self, shift: Vec2) {
        if shift == Vec2::ZERO {
            return;
        }
        self.origin += shift;
        self.parallax_origin += shift;
        for obj in &mut self.objects {
            obj.position += shift;
            for pt in &mut obj.points {
                *pt += shift;
            }
        }
    }

    /// Advances map animation clock and layer scroll drift by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        self.time += dt;
        for layer in &mut self.layers {
            layer.drift += layer.scroll * dt;
        }
    }

    /// Reads a TMX map and external TSX tilesets from any [`horizon_content::ContentSource`]
    /// (packed content, memory source, overlay, or disk) with WASM compatibility.
    #[cfg(feature = "content")]
    pub fn load_from_content(
        source: &dyn horizon_content::ContentSource,
        path: &str,
    ) -> Result<Self, TileMapError> {
        Self::load_from_content_with_origin(source, path, Vec2::ZERO)
    }

    /// Reads a TMX map and external TSX tilesets from [`horizon_content::ContentSource`] at `origin`.
    #[cfg(feature = "content")]
    pub fn load_from_content_with_origin(
        source: &dyn horizon_content::ContentSource,
        path: &str,
        origin: Vec2,
    ) -> Result<Self, TileMapError> {
        use horizon_content::ReadAll as _;
        let resolved = source.resolve_path(path);
        let xml = source
            .read_text(&resolved)
            .map_err(|e| TileMapError::Io(format!("{resolved}: {e}")))?;
        let dir = resolved
            .rsplit_once('/')
            .map(|(d, _)| d)
            .unwrap_or("")
            .to_owned();
        let mut dependencies = Vec::new();
        let mut map = Self::parse_xml_with(&xml, &dir, &resolved, &mut |tsx_path| {
            let tsx_resolved = source.resolve_path(tsx_path);
            dependencies.push(tsx_resolved.clone());
            source
                .read_text(&tsx_resolved)
                .map_err(|e| TileMapError::Io(format!("{tsx_resolved}: {e}")))
        })?;
        map.dependencies = dependencies;
        map.relocate(origin);
        Ok(map)
    }
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, TileMapError> {
        Self::load_with_origin(path, Vec2::ZERO)
    }

    pub fn load_with_origin(
        path: impl AsRef<std::path::Path>,
        origin: Vec2,
    ) -> Result<Self, TileMapError> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|e| TileMapError::Io(format!("{}: {e}", path.display())))?;
        let dir = path
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let mut map = Self::parse_xml(&text, &dir, &path.to_string_lossy().replace('\\', "/"))?;
        map.relocate(origin);
        Ok(map)
    }

    /// Parse from TMX XML string. `directory` is used to resolve external TSX/images.
    pub fn parse_xml(xml: &str, directory: &str, path: &str) -> Result<Self, TileMapError> {
        Self::parse_xml_with(xml, directory, path, &mut |tsx_path| {
            std::fs::read_to_string(tsx_path.replace('/', std::path::MAIN_SEPARATOR_STR))
                .or_else(|_| std::fs::read_to_string(tsx_path))
                .map_err(|e| TileMapError::Io(format!("{tsx_path}: {e}")))
        })
    }

    /// Parse from TMX XML string, resolving external `.tsx` tilesets via `read_tsx`.
    pub fn parse_xml_with<F>(
        xml: &str,
        directory: &str,
        path: &str,
        read_tsx: &mut F,
    ) -> Result<Self, TileMapError>
    where
        F: FnMut(&str) -> Result<String, TileMapError>,
    {
        let doc = Document::parse(xml).map_err(|e| TileMapError::Parse(e.to_string()))?;
        let root = doc.root_element();
        if !root.has_tag_name("map") {
            return Err(TileMapError::Parse("root is not <map>".into()));
        }
        let orientation = root.attribute("orientation").unwrap_or("orthogonal");
        if orientation != "orthogonal" {
            return Err(TileMapError::Unsupported(format!(
                "orientation '{orientation}' is not supported"
            )));
        }
        let tile_width = attr_f32(root, "tilewidth", 0.0);
        let tile_height = attr_f32(root, "tileheight", 0.0);
        let infinite = attr_i32(root, "infinite", 0) == 1;
        let map_width = attr_i32(root, "width", 0);
        let map_height = attr_i32(root, "height", 0);
        let properties =
            TileMapProperties::new(parse_properties(root, directory), directory.to_owned());
        let background_color = root.attribute("backgroundcolor").and_then(parse_color);
        let parallax_origin_x = attr_f32(root, "parallaxoriginx", 0.0);
        let parallax_origin_y = attr_f32(root, "parallaxoriginy", 0.0);
        let snap_parallax = properties.get_bool("SnapParallax", false);

        let mut tilesets: Vec<TileSetInfo> = Vec::new();
        for ts in root.children().filter(|n| n.has_tag_name("tileset")) {
            let first_gid = attr_u32(ts, "firstgid", 1);
            if let Some(source) = ts.attribute("source") {
                let tsx_path = resolve_path(directory, source);
                let tsx_text = read_tsx(&tsx_path)?;
                let tsx_dir = tsx_path
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_owned())
                    .unwrap_or_default();
                let tsx_doc =
                    Document::parse(&tsx_text).map_err(|e| TileMapError::Parse(e.to_string()))?;
                let tsx_root = tsx_doc.root_element();
                tilesets.push(parse_tileset(tsx_root, first_gid, &tsx_dir, Some(tsx_path)));
            } else {
                tilesets.push(parse_tileset(ts, first_gid, directory, None));
            }
        }
        tilesets.sort_by_key(|t| t.first_gid);

        let mut map = TileMap {
            path: path.to_owned(),
            origin: Vec2::ZERO,
            parallax_origin: Vec2::ZERO,
            opacity: 1.0,
            time: 0.0,
            snap_parallax,
            width: 0,
            height: 0,
            left: 0,
            top: 0,
            tile_size: Vec2::new(tile_width, tile_height),
            background_color,
            properties,
            layers: Vec::new(),
            objects: Kept::default(),
            tilesets: tilesets.into(),
            dependencies: Vec::new(),
            directory: directory.to_owned(),
            painted: None,
            reach: OnceLock::new(),
        };

        // measure
        let (left, top, width, height) = if infinite {
            measure_infinite(root)
        } else {
            (0, 0, map_width, map_height)
        };
        map.left = left;
        map.top = top;
        map.width = width;
        map.height = height;
        map.parallax_origin = map.tiled_to_world(Vec2::new(parallax_origin_x, parallax_origin_y));

        // layers
        let mut ctx = LayerBuildCtx {
            width,
            height,
            left,
            top,
            directory: directory.to_owned(),
        };
        let mut layers = Vec::new();
        let mut objects = Vec::new();
        let mut template_cache: HashMap<String, String> = HashMap::new();
        collect_layers(
            root,
            &mut ctx,
            &mut layers,
            &mut objects,
            "",
            true,
            1.0,
            Vec3::ONE,
            Vec2::ZERO,
            Vec2::ONE,
            &mut map,
            read_tsx,
            &mut template_cache,
        )?;
        map.layers = layers;
        map.objects = objects.into();

        Ok(map)
    }

    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32) * self.tile_size
    }
    pub fn min(&self) -> Vec2 {
        self.origin
    }
    pub fn max(&self) -> Vec2 {
        self.origin + self.size()
    }

    fn pixel_left(&self) -> f32 {
        self.left as f32 * self.tile_size.x
    }
    fn pixel_bottom(&self) -> f32 {
        (self.top + self.height) as f32 * self.tile_size.y
    }

    /// Tiled pixel point (top-left origin, Y down) -> world point (Y up).
    pub fn tiled_to_world(&self, pixel: Vec2) -> Vec2 {
        self.origin + Vec2::new(pixel.x - self.pixel_left(), self.pixel_bottom() - pixel.y)
    }

    /// World point -> Tiled pixel point (top-left origin, Y down).
    pub fn world_to_tiled(&self, world: Vec2) -> Vec2 {
        Vec2::new(
            world.x - self.origin.x + self.pixel_left(),
            self.pixel_bottom() - (world.y - self.origin.y),
        )
    }

    /// Cell centre in world for a Tiled column/row (from top-left).
    pub fn tile_to_world(&self, x: i32, y: i32) -> Vec2 {
        self.tiled_to_world(Vec2::new(
            (x as f32 + 0.5) * self.tile_size.x,
            (y as f32 + 0.5) * self.tile_size.y,
        ))
    }

    /// World point -> Tiled column/row (may be out of bounds).
    pub fn world_to_tile(&self, world: Vec2) -> (i32, i32) {
        let p = self.world_to_tiled(world) / self.tile_size;
        (p.x.floor() as i32, p.y.floor() as i32)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.index_of(x, y).is_some()
    }

    fn index_of(&self, x: i32, y: i32) -> Option<usize> {
        let col = x - self.left;
        let row = y - self.top;
        if col < 0 || row < 0 || col >= self.width || row >= self.height {
            return None;
        }
        Some((row * self.width + col) as usize)
    }

    pub fn find_layer(&self, name: &str) -> Option<&TileMapLayer> {
        self.layers
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(name))
    }
    pub fn find_layer_mut(&mut self, name: &str) -> Option<&mut TileMapLayer> {
        self.layers
            .iter_mut()
            .find(|l| l.name.eq_ignore_ascii_case(name))
    }

    pub fn tiles(&self) -> impl Iterator<Item = TileMapResolvedCell> + '_ {
        self.layers.iter().flat_map(|l| l.tiles(self))
    }

    pub fn tiles_at(&self, world: Vec2) -> Vec<TileMapResolvedCell> {
        let mut out = Vec::new();
        for layer in &self.layers {
            if layer.kind != TileMapLayerKind::Tiles {
                continue;
            }
            let (x, y) = self.world_to_tile(world - layer.world_offset);
            if let Some(cell) = layer.get_tile_resolved(self, x, y) {
                out.push(cell);
            }
        }
        out
    }

    /// Resolve an animated tile GID for elapsed time (seconds).
    pub fn resolve_animation_gid(&self, gid: u32, elapsed_seconds: f32) -> u32 {
        match self.tile_ref(gid) {
            Some(tile) if tile.is_animated() => tile.animation_gid_at(elapsed_seconds),
            _ => gid,
        }
    }

    pub fn resolve_tile_at_time(&self, gid: u32, elapsed_seconds: f32) -> Option<TileMapTile> {
        self.tile_ref_at_time(gid, elapsed_seconds)
            .map(|tile| tile.to_owned())
    }

    /// Detailed colliders including non-rect shapes (polygons/polylines/ellipses), rotated TMX objects,
    /// per-tile collision shapes with Tiled flip handling, and layer metadata for 2D physics integration.
    pub fn build_colliders_detailed(
        &self,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> Vec<TileMapCollider> {
        let mut out = Vec::new();
        let cell_len = (self.width.max(0) as usize) * (self.height.max(0) as usize);

        for (layer_idx, layer) in self.layers.iter().enumerate() {
            if layer.kind == TileMapLayerKind::Objects {
                for obj in &self.objects {
                    if obj.layer_index < self.layers.len() {
                        if obj.layer_index != layer_idx {
                            continue;
                        }
                    } else if obj.layer_name != layer.name {
                        continue;
                    }
                    // Only a collidable layer makes its objects solid (C# `TileMap.BuildColliders`).
                    // A tile object carries the properties of its tile, so the `collidable` of a
                    // tile set (the sign of the town) must not make the object a box as well: the
                    // tiles of that gid are solid where they are placed on a tile layer.
                    if !layer.is_collidable {
                        continue;
                    }
                    let one_way = layer.is_one_way || obj.properties.get_bool("OneWay", false);
                    let angle = obj.rotation_degrees_ccw.to_radians();
                    let is_rotated = angle.abs() > 1e-4;
                    match obj.shape {
                        crate::object::TileMapShape::Rectangle
                        | crate::object::TileMapShape::Tile
                            if obj.size.x > 0.0 && obj.size.y > 0.0 =>
                        {
                            let shape = if is_rotated {
                                TileCollisionShape::Polygon(rotated_rect_corners(
                                    obj.position,
                                    obj.size,
                                    angle,
                                ))
                            } else {
                                TileCollisionShape::Rect {
                                    min: obj.min(),
                                    size: obj.size,
                                }
                            };
                            out.push(TileMapCollider {
                                shape,
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                        crate::object::TileMapShape::Ellipse
                            if obj.size.x > 0.0 && obj.size.y > 0.0 =>
                        {
                            let shape = if is_rotated {
                                TileCollisionShape::Polygon(rotated_ellipse_vertices(
                                    obj.position,
                                    obj.size,
                                    angle,
                                    16,
                                ))
                            } else {
                                TileCollisionShape::Ellipse {
                                    min: obj.min(),
                                    size: obj.size,
                                }
                            };
                            out.push(TileMapCollider {
                                shape,
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                        crate::object::TileMapShape::Polygon if obj.points.len() >= 3 => {
                            out.push(TileMapCollider {
                                shape: TileCollisionShape::Polygon(obj.points.clone()),
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                        crate::object::TileMapShape::Polyline if obj.points.len() >= 2 => {
                            out.push(TileMapCollider {
                                shape: TileCollisionShape::Polyline(obj.points.clone()),
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                        _ => {}
                    }
                }
                continue;
            }
            if layer.kind != TileMapLayerKind::Tiles {
                continue;
            }

            let mut solid_grid = vec![false; cell_len];
            let mut has_solid = false;
            let one_way = layer.is_one_way;
            let mut merged_boxes = Vec::new();
            // Most cells hold nothing, or a tile that is a wall as a whole or none at all, which its number alone tells.
            let mut known: HashMap<u32, Wall> = HashMap::new();
            let mut last = (0, Wall::None);

            for row in 0..self.height {
                for col in 0..self.width {
                    let x = col + self.left;
                    let y = row + self.top;
                    if is_solid.is_none() {
                        let Some((gid, _)) = layer.get_tile_gid(x, y) else { continue };
                        if gid != last.0 {
                            last = (gid, *known.entry(gid).or_insert_with(|| self.wall_of(gid, layer)));
                        }
                        match last.1 {
                            Wall::None => continue,
                            Wall::Whole => {
                                if let Some(idx) = self.index_of(x, y) {
                                    solid_grid[idx] = true;
                                    has_solid = true;
                                }
                                continue;
                            }
                            Wall::Shapes => {}
                        }
                    }
                    let Some(cell) = layer.get_tile_resolved(self, x, y) else {
                        continue;
                    };
                    let has_tile_shapes =
                        !cell.tile.collision_shapes.is_empty() || !cell.tile.collision.is_empty();
                    let wanted = if let Some(f) = is_solid {
                        f(&cell, layer)
                    } else {
                        layer.is_collidable
                            || cell.tile.properties.get_bool("collidable", false)
                            || has_tile_shapes
                    };
                    if !wanted {
                        continue;
                    }

                    let corner = cell.center - self.tile_size * 0.5;
                    let flip_extent = if cell.tile.size.x > 0.0 && cell.tile.size.y > 0.0 {
                        cell.tile.size
                    } else {
                        self.tile_size
                    };
                    if !cell.tile.collision_shapes.is_empty() {
                        for local_shape in &cell.tile.collision_shapes {
                            let flipped = flip_collision_shape(local_shape, flip_extent, cell.flip);
                            out.push(TileMapCollider {
                                shape: offset_collision_shape(flipped, corner),
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                    } else if !cell.tile.collision.is_empty() {
                        for r in &cell.tile.collision {
                            let (fmin, fsize) =
                                flip_rect_in_tile(r.min, r.size, flip_extent, cell.flip);
                            out.push(TileMapCollider {
                                shape: TileCollisionShape::Rect {
                                    min: corner + fmin,
                                    size: fsize,
                                },
                                one_way,
                                layer_name: layer.name.clone(),
                            });
                        }
                    } else if layer.world_offset != Vec2::ZERO {
                        out.push(TileMapCollider {
                            shape: TileCollisionShape::Rect {
                                min: corner,
                                size: self.tile_size,
                            },
                            one_way,
                            layer_name: layer.name.clone(),
                        });
                    } else if let Some(idx) = self.index_of(x, y) {
                        solid_grid[idx] = true;
                        has_solid = true;
                    }
                }
            }

            if has_solid {
                merge_solid(
                    &solid_grid,
                    self.width,
                    self.height,
                    self.left,
                    self.top,
                    self.tile_size,
                    self.origin,
                    one_way,
                    &mut merged_boxes,
                );
                for b in merged_boxes {
                    out.push(TileMapCollider {
                        shape: TileCollisionShape::Rect {
                            min: b.min,
                            size: b.size,
                        },
                        one_way: b.one_way,
                        layer_name: layer.name.clone(),
                    });
                }
            }
        }
        out
    }

    /// What a tile is for the walls of a layer, wherever it lies in it.
    fn wall_of(&self, gid: u32, layer: &TileMapLayer) -> Wall {
        let Some(tile) = self.tile_ref(gid) else { return Wall::None };
        if !tile.collision_shapes.is_empty() || !tile.collision.is_empty() {
            Wall::Shapes
        } else if !layer.is_collidable && !tile.properties().get_bool("collidable", false) {
            Wall::None
        } else if layer.world_offset != Vec2::ZERO {
            Wall::Shapes
        } else {
            Wall::Whole
        }
    }

    #[cfg(feature = "physics2d")]
    pub fn attach_static_colliders_to_physics2d(
        &self,
        world: &mut horizon_physics2d::PhysicsWorld,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> Vec<horizon_physics2d::BodyHandle> {
        use horizon_physics2d::{BodyKind, ColliderRole};
        let mut ids = Vec::new();
        for c in self.build_colliders_detailed(is_solid) {
            if let Some((center, shape)) = tile_collider_to_physics_shape(&c.shape) {
                let body = world.create_body(BodyKind::Static, center);
                let _ = world.add_collider(
                    body,
                    shape,
                    ColliderRole::Solid,
                    c.layer_name.clone(),
                    c.one_way,
                );
                ids.push(body);
            }
        }
        ids
    }

    /// Exports static colliders directly into a `PhysicsParticleFeed2D` snapshot.
    #[cfg(feature = "physics2d")]
    pub fn attach_to_physics_particle_feed(
        &self,
        feed: &mut horizon_physics2d::PhysicsParticleFeed2D,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> usize {
        let mut shapes = Vec::new();
        for c in self.build_colliders_detailed(is_solid) {
            if let Some((center, shape)) = tile_collider_to_physics_shape(&c.shape) {
                shapes.push((shape, center));
            }
        }
        let count = shapes.len();
        feed.publish_static_shapes(shapes);
        count
    }

    /// Exports static AABB colliders compatible with `horizon_particles::CpuParticleSimulator::set_colliders`.
    #[cfg(feature = "particles")]
    pub fn build_particle_colliders(
        &self,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> Vec<horizon_particles::BoxCollider> {
        let mut out = Vec::new();
        for c in self.build_colliders_detailed(is_solid) {
            match c.shape {
                TileCollisionShape::Rect { min, size }
                | TileCollisionShape::Ellipse { min, size }
                    if size.x > 0.0 && size.y > 0.0 =>
                {
                    out.push(horizon_particles::BoxCollider::new(min, min + size));
                }
                TileCollisionShape::Polygon(ref pts) if pts.len() >= 3 => {
                    let (minp, maxp) = bounds_of(pts);
                    out.push(horizon_particles::BoxCollider::new(minp, maxp));
                }
                TileCollisionShape::Polyline(ref pts) if pts.len() >= 2 => {
                    for seg in pts.windows(2) {
                        out.push(horizon_particles::BoxCollider::new(
                            seg[0].min(seg[1]) - Vec2::splat(0.5),
                            seg[0].max(seg[1]) + Vec2::splat(0.5),
                        ));
                    }
                }
                _ => {}
            }
        }
        out
    }
    pub fn visible_layers(&self) -> impl Iterator<Item = &TileMapLayer> {
        self.layers.iter().filter(|l| l.visible && l.opacity > 0.0)
    }

    /// The tile of a GID with everything copied out of the tileset, so it can be kept. Draw
    /// loops that only look at it use [`tile_ref`](Self::tile_ref), which borrows the same.
    pub fn resolve_tile(&self, gid: u32) -> Option<TileMapTile> {
        self.tile_ref(gid).map(|tile| tile.to_owned())
    }

    /// How far tiles stand out of their cells. It is worked out once, as the tilesets of a map stay what they are.
    pub(crate) fn reach(&self) -> TileReach {
        *self.reach.get_or_init(|| {
            let mut reach = TileReach::default();
            for set in &self.tilesets {
                // All tiles of one picture have the same size.
                let first = set.image_path.is_some().then_some(0);
                let ids = first.into_iter().chain(set.tiles.keys().copied().filter(|_| first.is_none()));
                for tile in ids.filter_map(|id| self.tile_ref(set.first_gid + id)) {
                    // One that is turned has its sides the other way round.
                    let size = if self.is_painted() { Vec2::splat(tile.size.max_element()) } else { tile.size };
                    let least = (tile.offset / self.tile_size).floor();
                    let most = ((tile.offset + size) / self.tile_size).ceil() - 1.0;
                    // What is not a number becomes 0.
                    reach.left = reach.left.max((-least.x) as i32);
                    reach.down = reach.down.max((-least.y) as i32);
                    reach.right = reach.right.max(most.x as i32);
                    reach.up = reach.up.max(most.y as i32);
                }
            }
            reach
        })
    }

    /// The tile of a GID borrowed from the tileset: no strings, properties or collision are
    /// copied. It lives as long as the map. Flip bits in `gid` are ignored.
    pub fn tile_ref(&self, gid: u32) -> Option<TileMapTileRef<'_>> {
        let gid = gid & 0x0FFF_FFFF; // strip flip bits if passed accidentally
        if gid == 0 {
            return None;
        }
        // find tileset
        let mut found: Option<&TileSetInfo> = None;
        for ts in &self.tilesets {
            if gid >= ts.first_gid {
                found = Some(ts);
            } else {
                break;
            }
        }
        let ts = found?;
        let id = gid - ts.first_gid;
        let def = ts.tiles.get(&id);

        let (image_path, src_x, src_y, w, h): (&str, f32, f32, f32, f32) =
            if let Some(img) = &ts.image_path {
                if ts.tile_count > 0 && id >= ts.tile_count {
                    return None;
                }
                let cols = if ts.columns > 0 {
                    ts.columns as i32
                } else {
                    let iw = ts.image_width.max(0) as f32;
                    let tw = (ts.tile_width + ts.spacing).max(1.0);
                    (((iw - ts.margin * 2.0 + ts.spacing) / tw).floor() as i32).max(1)
                };
                let col = (id as i32) % cols;
                let row = (id as i32) / cols;
                let x = ts.margin + col as f32 * (ts.tile_width + ts.spacing);
                let y = ts.margin + row as f32 * (ts.tile_height + ts.spacing);
                (img.as_str(), x, y, ts.tile_width, ts.tile_height)
            } else if let Some(def) = def {
                let img = def.image_path.as_deref()?;
                let w = if def.width > 0.0 {
                    def.width
                } else if def.image_width > 0 {
                    def.image_width as f32
                } else {
                    ts.tile_width
                };
                let h = if def.height > 0.0 {
                    def.height
                } else if def.image_height > 0 {
                    def.image_height as f32
                } else {
                    ts.tile_height
                };
                (img, def.x, def.y, w, h)
            } else {
                return None;
            };

        Some(TileMapTileRef {
            gid,
            id,
            tileset_name: &ts.name,
            class: def.map_or("", |d| d.class.as_str()),
            properties: def.map(|d| &d.properties),
            image_path,
            source: Vec4::new(src_x, src_y, src_x + w, src_y + h),
            size: Vec2::new(w, h),
            offset: ts.tile_offset,
            animation_first_gid: ts.first_gid,
            animation_frames: def.map_or(&[][..], |d| d.animation.as_slice()),
            collision: def.map_or(&[][..], |d| d.collision.as_slice()),
            collision_shapes: def.map_or(&[][..], |d| d.collision_shapes.as_slice()),
            object_alignment: ts.object_alignment,
        })
    }

    /// As [`resolve_tile_at_time`](Self::resolve_tile_at_time), borrowed.
    pub fn tile_ref_at_time(&self, gid: u32, elapsed_seconds: f32) -> Option<TileMapTileRef<'_>> {
        let tile = self.tile_ref(gid)?;
        if !tile.is_animated() {
            return Some(tile);
        }
        let shown = tile.animation_gid_at(elapsed_seconds);
        self.tile_ref(shown)
    }

    pub fn find_object_by_id(&self, id: i32) -> Option<&crate::object::TileMapObject> {
        self.objects.iter().find(|o| o.id == id)
    }
    pub fn find_object(&self, name: &str) -> Option<&crate::object::TileMapObject> {
        self.objects
            .iter()
            .find(|o| o.name.eq_ignore_ascii_case(name))
    }
}

/// How a tile is part of the walls.
#[derive(Clone, Copy)]
enum Wall {
    None,
    /// The whole cell, which is joined with those beside it.
    Whole,
    /// Shapes of its own, or a cell that is moved, so its place counts.
    Shapes,
}

#[derive(Debug)]
pub enum TileMapError {
    Io(String),
    Parse(String),
    Unsupported(String),
}
impl std::fmt::Display for TileMapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(s) | Self::Parse(s) | Self::Unsupported(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for TileMapError {}

struct LayerBuildCtx {
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    directory: String,
}

fn parse_tileset(
    node: roxmltree::Node<'_, '_>,
    first_gid: u32,
    directory: &str,
    source_path: Option<String>,
) -> TileSetInfo {
    let name = node.attribute("name").unwrap_or("").to_owned();
    let tile_width = attr_f32(node, "tilewidth", 0.0);
    let tile_height = attr_f32(node, "tileheight", 0.0);
    let tile_count = attr_u32(node, "tilecount", 0);
    let columns = attr_u32(node, "columns", 0);
    let spacing = attr_f32(node, "spacing", 0.0);
    let margin = attr_f32(node, "margin", 0.0);
    let object_alignment =
        ObjectAlignment::parse(node.attribute("objectalignment").unwrap_or("unspecified"));

    let mut tile_offset = Vec2::ZERO;
    if let Some(off) = node.children().find(|n| n.has_tag_name("tileoffset")) {
        // Tiled tileoffset Y is down in pixels; world Y is up.
        tile_offset = Vec2::new(attr_f32(off, "x", 0.0), -attr_f32(off, "y", 0.0));
    }

    let (image_path, image_width) =
        if let Some(img) = node.children().find(|n| n.has_tag_name("image")) {
            let src = img.attribute("source").map(|s| resolve_path(directory, s));
            (src, attr_i32(img, "width", 0))
        } else {
            (None, 0)
        };

    let mut tiles: HashMap<u32, TileDef> = HashMap::new();
    for t in node.children().filter(|n| n.has_tag_name("tile")) {
        let id = attr_u32(t, "id", 0);
        let class = t
            .attribute("type")
            .or_else(|| t.attribute("class"))
            .unwrap_or("")
            .to_owned();
        let properties =
            TileMapProperties::new(parse_properties(t, directory), directory.to_owned());

        let mut image_path_t = None;
        let mut iw = 0;
        let mut ih = 0;
        if let Some(img) = t.children().find(|n| n.has_tag_name("image")) {
            image_path_t = img.attribute("source").map(|s| resolve_path(directory, s));
            iw = attr_i32(img, "width", 0);
            ih = attr_i32(img, "height", 0);
        }
        let x = attr_f32(t, "x", 0.0);
        let y = attr_f32(t, "y", 0.0);
        let tw = attr_f32(t, "width", 0.0);
        let th = attr_f32(t, "height", 0.0);

        let mut animation = Vec::new();
        if let Some(anim) = t.children().find(|n| n.has_tag_name("animation")) {
            for frame in anim.children().filter(|n| n.has_tag_name("frame")) {
                let tileid = attr_u32(frame, "tileid", 0);
                let duration_ms = attr_f32(frame, "duration", 0.0);
                animation.push(TileAnimationFrame {
                    tile_gid: tileid,
                    duration_seconds: (duration_ms / 1000.0).max(0.001),
                });
            }
        }

        let mut collision = Vec::new();
        let mut collision_shapes = Vec::new();
        if let Some(og) = t.children().find(|n| n.has_tag_name("objectgroup")) {
            for obj in og.children().filter(|n| n.has_tag_name("object")) {
                let ox = attr_f32(obj, "x", 0.0);
                let oy = attr_f32(obj, "y", 0.0);
                let ow = attr_f32(obj, "width", 0.0);
                let oh = attr_f32(obj, "height", 0.0);
                let rot = attr_f32(obj, "rotation", 0.0);
                let turn = rot * std::f32::consts::PI / 180.0;
                let (turn_sin, turn_cos) = turn.sin_cos();
                let is_rotated = rot.abs() > 1e-4;
                let is_ellipse = obj.children().any(|n| n.has_tag_name("ellipse"));
                let is_point = obj.children().any(|n| n.has_tag_name("point"));
                let poly = obj.children().find(|n| n.has_tag_name("polygon"));
                let polyline = obj.children().find(|n| n.has_tag_name("polyline"));
                let tile_h = if th > 0.0 { th } else { tile_height };
                let to_local_world = |dx: f32, dy: f32| -> Vec2 {
                    let rx = ox + dx * turn_cos - dy * turn_sin;
                    let ry = oy + dx * turn_sin + dy * turn_cos;
                    Vec2::new(rx, tile_h - ry)
                };
                if let Some(poly) = poly {
                    let pts = parse_points(poly.attribute("points").unwrap_or(""));
                    if !pts.is_empty() {
                        let world_pts: Vec<Vec2> =
                            pts.iter().map(|p| to_local_world(p.x, p.y)).collect();
                        let (bmin, maxp) = bounds_of(&world_pts);
                        let bsize = (maxp - bmin).max(Vec2::ZERO);
                        if bsize.x > 0.0 && bsize.y > 0.0 {
                            collision.push(TileCollisionRect {
                                min: bmin,
                                size: bsize,
                            });
                        }
                        collision_shapes.push(TileCollisionShape::Polygon(world_pts));
                    }
                } else if let Some(polyline) = polyline {
                    let pts = parse_points(polyline.attribute("points").unwrap_or(""));
                    if pts.len() >= 2 {
                        let world_pts: Vec<Vec2> =
                            pts.iter().map(|p| to_local_world(p.x, p.y)).collect();
                        collision_shapes.push(TileCollisionShape::Polyline(world_pts));
                    }
                } else if is_ellipse && ow > 0.0 && oh > 0.0 {
                    if is_rotated {
                        const N: usize = 12;
                        let cx = ow * 0.5;
                        let cy = oh * 0.5;
                        let mut world_pts = Vec::with_capacity(N);
                        for i in 0..N {
                            let a = (i as f32 / N as f32) * std::f32::consts::TAU;
                            world_pts.push(to_local_world(cx + a.cos() * cx, cy + a.sin() * cy));
                        }
                        let (bmin, maxp) = bounds_of(&world_pts);
                        collision.push(TileCollisionRect {
                            min: bmin,
                            size: (maxp - bmin).max(Vec2::ZERO),
                        });
                        collision_shapes.push(TileCollisionShape::Polygon(world_pts));
                    } else {
                        let min = Vec2::new(ox, tile_h - (oy + oh));
                        collision.push(TileCollisionRect {
                            min,
                            size: Vec2::new(ow, oh),
                        });
                        collision_shapes.push(TileCollisionShape::Ellipse {
                            min,
                            size: Vec2::new(ow, oh),
                        });
                    }
                } else if !is_point && ow > 0.0 && oh > 0.0 {
                    if is_rotated {
                        let world_pts = vec![
                            to_local_world(0.0, 0.0),
                            to_local_world(ow, 0.0),
                            to_local_world(ow, oh),
                            to_local_world(0.0, oh),
                        ];
                        let (bmin, maxp) = bounds_of(&world_pts);
                        collision.push(TileCollisionRect {
                            min: bmin,
                            size: (maxp - bmin).max(Vec2::ZERO),
                        });
                        collision_shapes.push(TileCollisionShape::Polygon(world_pts));
                    } else {
                        let min = Vec2::new(ox, tile_h - (oy + oh));
                        collision.push(TileCollisionRect {
                            min,
                            size: Vec2::new(ow, oh),
                        });
                        collision_shapes.push(TileCollisionShape::Rect {
                            min,
                            size: Vec2::new(ow, oh),
                        });
                    }
                }
            }
        }

        tiles.insert(
            id,
            TileDef {
                class,
                properties,
                image_path: image_path_t,
                image_width: iw,
                image_height: ih,
                x,
                y,
                width: tw,
                height: th,
                animation,
                collision,
                collision_shapes,
            },
        );
    }

    TileSetInfo {
        first_gid,
        source_path,
        name,
        tile_width,
        tile_height,
        tile_count,
        columns,
        spacing,
        margin,
        image_path,
        image_width,
        tile_offset,
        object_alignment,
        tiles,
    }
}

fn bounds_of(points: &[Vec2]) -> (Vec2, Vec2) {
    let mut min = points[0];
    let mut max = points[0];
    for p in &points[1..] {
        min = min.min(*p);
        max = max.max(*p);
    }
    (min, max)
}

fn parse_points(s: &str) -> Vec<Vec2> {
    let mut out = Vec::new();
    for part in s.split_whitespace() {
        let Some((x, y)) = part.split_once(',') else {
            continue;
        };
        if let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>()) {
            out.push(Vec2::new(x, y));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn collect_layers<F>(
    node: roxmltree::Node<'_, '_>,
    ctx: &mut LayerBuildCtx,
    out_layers: &mut Vec<TileMapLayer>,
    out_objects: &mut Vec<crate::object::TileMapObject>,
    group: &str,
    visible: bool,
    opacity: f32,
    tint: Vec3,
    offset: Vec2,
    parallax: Vec2,
    map: &mut TileMap,
    read_external: &mut F,
    template_cache: &mut HashMap<String, String>,
) -> Result<(), TileMapError>
where
    F: FnMut(&str) -> Result<String, TileMapError>,
{
    for child in node.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "layer" | "objectgroup" | "imagelayer" | "group" => {}
            _ => continue,
        }

        let own_visible = visible && attr_bool(child, "visible", true);
        let own_opacity = opacity * attr_f32(child, "opacity", 1.0);
        let own_offset = offset
            + Vec2::new(
                attr_f32(child, "offsetx", 0.0),
                attr_f32(child, "offsety", 0.0),
            );
        let own_parallax = parallax
            * Vec2::new(
                attr_f32(child, "parallaxx", 1.0),
                attr_f32(child, "parallaxy", 1.0),
            );
        let mut own_tint = tint;
        let mut own_opacity2 = own_opacity;
        if let Some(tc) = child.attribute("tintcolor").and_then(parse_color) {
            own_tint *= Vec3::new(tc.x, tc.y, tc.z);
            own_opacity2 *= tc.w;
        }

        if child.tag_name().name() == "group" {
            let name = child.attribute("name").unwrap_or("").to_owned();
            let next_group = if group.is_empty() {
                name
            } else {
                format!("{group}/{name}")
            };
            collect_layers(
                child,
                ctx,
                out_layers,
                out_objects,
                &next_group,
                own_visible,
                own_opacity2,
                own_tint,
                own_offset,
                own_parallax,
                map,
                read_external,
                template_cache,
            )?;
            continue;
        }

        let name = child.attribute("name").unwrap_or("").to_owned();
        let class = child
            .attribute("class")
            .or_else(|| child.attribute("type"))
            .unwrap_or("")
            .to_owned();
        let properties = TileMapProperties::new(
            parse_properties(child, &ctx.directory),
            ctx.directory.clone(),
        );
        let kind = match child.tag_name().name() {
            "layer" => TileMapLayerKind::Tiles,
            "objectgroup" => TileMapLayerKind::Objects,
            "imagelayer" => TileMapLayerKind::Image,
            _ => continue,
        };

        let is_collidable =
            properties.get_bool("IsCollidable", properties.get_bool("Collidable", false));
        let is_one_way = properties.get_bool("OneWay", false);
        let casts_shadows = properties.get_bool("CastsShadows", false);
        let blocks_light = properties.get_bool("BlocksLight", false);
        let emissive = properties.get_float("Emissive", 0.0).clamp(0.0, 1.0);
        let is_foreground =
            properties.get_bool("Foreground", properties.get_bool("IsAlwaysOnTop", false));
        let scroll = Vec2::new(
            properties.get_float("ScrollX", 0.0),
            -properties.get_float("ScrollY", 0.0),
        );

        let mut layer = TileMapLayer {
            name: name.clone(),
            class: class.clone(),
            kind,
            group: group.to_owned(),
            properties,
            visible: own_visible,
            opacity: own_opacity2,
            tint: own_tint,
            parallax: own_parallax,
            world_offset: Vec2::new(own_offset.x, -own_offset.y),
            scroll,
            drift: Vec2::ZERO,
            emissive,
            is_foreground,
            is_collidable,
            is_one_way,
            casts_shadows,
            blocks_light,
            image_path: None,
            repeat_x: false,
            repeat_y: false,
            image_x: 0.0,
            image_y: 0.0,
            gids: Kept::default(),
            flips: Kept::default(),
            width: ctx.width,
            height: ctx.height,
            left: ctx.left,
            top: ctx.top,
        };

        match kind {
            TileMapLayerKind::Tiles => {
                parse_tile_layer_data(child, &mut layer, ctx);
            }
            TileMapLayerKind::Objects => {
                // parse objects
                let layer_index = out_layers.len();
                for obj in child.children().filter(|n| n.has_tag_name("object")) {
                    if let Some(parsed) = parse_object(
                        obj,
                        map,
                        &layer,
                        layer_index,
                        ctx,
                        read_external,
                        template_cache,
                    )? {
                        out_objects.push(parsed);
                    }
                }
            }
            TileMapLayerKind::Image => {
                layer.image_x = attr_f32(child, "x", 0.0);
                layer.image_y = attr_f32(child, "y", 0.0);
                if let Some(img) = child.children().find(|n| n.has_tag_name("image")) {
                    layer.image_path = img
                        .attribute("source")
                        .map(|s| resolve_path(&ctx.directory, s));
                    // Tiled 1.10+ repeatx/repeaty on image layer
                    layer.repeat_x = attr_bool(child, "repeatx", false);
                    layer.repeat_y = attr_bool(child, "repeaty", false);
                }
            }
        }

        out_layers.push(layer);
    }
    Ok(())
}

fn parse_tile_layer_data(
    node: roxmltree::Node<'_, '_>,
    layer: &mut TileMapLayer,
    ctx: &LayerBuildCtx,
) {
    let width = ctx.width;
    let height = ctx.height;
    layer.width = width;
    layer.height = height;
    layer.left = ctx.left;
    layer.top = ctx.top;
    let total = (width.max(0) as usize) * (height.max(0) as usize);
    layer.gids = vec![0; total].into();
    layer.flips = vec![TileFlip::NONE; total].into();

    let Some(data) = node.children().find(|n| n.has_tag_name("data")) else {
        return;
    };
    let encoding = data.attribute("encoding").unwrap_or("");
    if encoding == "csv" {
        // finite or chunks
        let chunks: Vec<_> = data
            .children()
            .filter(|n| n.has_tag_name("chunk"))
            .collect();
        if !chunks.is_empty() {
            for chunk in chunks {
                let cx = attr_i32(chunk, "x", 0);
                let cy = attr_i32(chunk, "y", 0);
                let cw = attr_i32(chunk, "width", 0);
                let ch = attr_i32(chunk, "height", 0);
                let text = chunk.text().unwrap_or("");
                place_csv(text, cx, cy, cw, ch, layer, ctx);
            }
        } else {
            let text = data.text().unwrap_or("");
            let lw = attr_i32(node, "width", width);
            let lh = attr_i32(node, "height", height);
            place_csv(text, 0, 0, lw, lh, layer, ctx);
        }
    } else if encoding == "base64" {
        let compression = data.attribute("compression").unwrap_or("");
        let chunks: Vec<_> = data
            .children()
            .filter(|n| n.has_tag_name("chunk"))
            .collect();
        if !chunks.is_empty() {
            for chunk in chunks {
                let cx = attr_i32(chunk, "x", 0);
                let cy = attr_i32(chunk, "y", 0);
                let cw = attr_i32(chunk, "width", 0);
                let ch = attr_i32(chunk, "height", 0);
                let cbytes = decode_base64_bytes(chunk.text().unwrap_or(""));
                if let Some(decoded) = decode_compressed_bytes(&cbytes, compression) {
                    place_bytes(&decoded, cx, cy, cw, ch, layer, ctx);
                }
            }
        } else {
            let bytes = decode_base64_bytes(data.text().unwrap_or(""));
            if let Some(decoded) = decode_compressed_bytes(&bytes, compression) {
                place_bytes(
                    &decoded,
                    0,
                    0,
                    attr_i32(node, "width", width),
                    attr_i32(node, "height", height),
                    layer,
                    ctx,
                );
            }
        }
    } else if encoding.is_empty() {
        // <tile gid="..."/> list
        let mut i = 0usize;
        for t in data.children().filter(|n| n.has_tag_name("tile")) {
            let gid_raw = t
                .attribute("gid")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
            let (gid, flip) = decode_gid(gid_raw);
            if i < layer.gids.len() {
                layer.gids[i] = gid;
                layer.flips[i] = flip;
            }
            i += 1;
        }
    } else {
        // unsupported encoding
    }
}

fn place_csv(
    text: &str,
    start_x: i32,
    start_y: i32,
    w: i32,
    h: i32,
    layer: &mut TileMapLayer,
    ctx: &LayerBuildCtx,
) {
    let parts = text.split([',', '\n', '\r', ' ', '\t']);
    let vals = parts.filter_map(|part| part.parse::<u32>().ok());
    place_tiles(vals, start_x, start_y, w, h, layer, ctx);
}

/// Row after row. It goes by the tiles that are there and not by the size, which a damaged file can have any of.
fn place_tiles(
    vals: impl Iterator<Item = u32>,
    start_x: i32,
    start_y: i32,
    w: i32,
    h: i32,
    layer: &mut TileMapLayer,
    ctx: &LayerBuildCtx,
) {
    let (w, h) = (i64::from(w), i64::from(h));
    if w <= 0 {
        return;
    }
    let (gids, flips) = (&mut *layer.gids, &mut *layer.flips);
    for (from, raw) in (0i64..).zip(vals) {
        let (row, col) = (from / w, from % w);
        if row >= h {
            return;
        }
        let (gid, flip) = decode_gid(raw);
        let lx = i64::from(start_x) + col - i64::from(ctx.left);
        let ly = i64::from(start_y) + row - i64::from(ctx.top);
        if lx < 0 || ly < 0 || lx >= i64::from(ctx.width) || ly >= i64::from(ctx.height) {
            continue;
        }
        let to = (ly * i64::from(ctx.width) + lx) as usize;
        if to < gids.len() {
            gids[to] = gid;
            flips[to] = flip;
        }
    }
}

fn decode_gid(raw: u32) -> (u32, TileFlip) {
    const H: u32 = 0x8000_0000;
    const V: u32 = 0x4000_0000;
    const D: u32 = 0x2000_0000;
    let mut flip = TileFlip::NONE;
    if raw & H != 0 {
        flip |= TileFlip::HORIZONTAL;
    }
    if raw & V != 0 {
        flip |= TileFlip::VERTICAL;
    }
    if raw & D != 0 {
        flip |= TileFlip::DIAGONAL;
    }
    (raw & !(H | V | D), flip)
}

fn next_free_first_gid(tilesets: &[TileSetInfo]) -> u32 {
    tilesets
        .iter()
        .map(|ts| {
            let max_id = ts.tiles.keys().copied().max().map(|m| m + 1).unwrap_or(0);
            let span = ts.tile_count.max(max_id).max(1);
            ts.first_gid.saturating_add(span)
        })
        .max()
        .unwrap_or(1)
}

fn ensure_template_tileset<F>(
    tpl_ts: roxmltree::Node<'_, '_>,
    tx_dir: &str,
    map: &mut TileMap,
    read_external: &mut F,
) -> Result<(u32, u32), TileMapError>
where
    F: FnMut(&str) -> Result<String, TileMapError>,
{
    let tpl_first_gid = attr_u32(tpl_ts, "firstgid", 1);
    if let Some(source) = tpl_ts.attribute("source") {
        let tsx_path = resolve_path(tx_dir, source);
        if let Some(existing) = map
            .tilesets
            .iter()
            .find(|ts| ts.source_path.as_deref() == Some(tsx_path.as_str()))
        {
            return Ok((tpl_first_gid, existing.first_gid));
        }
        let tsx_text = read_external(&tsx_path)?;
        let tsx_dir = tsx_path
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let tsx_doc = Document::parse(&tsx_text).map_err(|e| TileMapError::Parse(e.to_string()))?;
        let tsx_root = tsx_doc.root_element();
        let mut parsed = parse_tileset(tsx_root, tpl_first_gid, &tsx_dir, Some(tsx_path));
        if !parsed.name.is_empty()
            && let Some(existing) = map.tilesets.iter().find(|ts| ts.name == parsed.name)
        {
            return Ok((tpl_first_gid, existing.first_gid));
        }
        let assigned_first_gid = next_free_first_gid(&map.tilesets);
        parsed.first_gid = assigned_first_gid;
        map.tilesets.push(parsed);
        map.tilesets.sort_by_key(|t| t.first_gid);
        Ok((tpl_first_gid, assigned_first_gid))
    } else {
        let mut parsed = parse_tileset(tpl_ts, tpl_first_gid, tx_dir, None);
        if !parsed.name.is_empty()
            && let Some(existing) = map.tilesets.iter().find(|ts| ts.name == parsed.name)
        {
            return Ok((tpl_first_gid, existing.first_gid));
        }
        let assigned_first_gid = next_free_first_gid(&map.tilesets);
        parsed.first_gid = assigned_first_gid;
        map.tilesets.push(parsed);
        map.tilesets.sort_by_key(|t| t.first_gid);
        Ok((tpl_first_gid, assigned_first_gid))
    }
}

fn parse_object<F>(
    node: roxmltree::Node<'_, '_>,
    map: &mut TileMap,
    layer: &TileMapLayer,
    layer_index: usize,
    ctx: &LayerBuildCtx,
    read_external: &mut F,
    template_cache: &mut HashMap<String, String>,
) -> Result<Option<crate::object::TileMapObject>, TileMapError>
where
    F: FnMut(&str) -> Result<String, TileMapError>,
{
    let tpl_doc_and_dir = if let Some(tpl_rel) = node.attribute("template") {
        let tpl_path = resolve_path(&ctx.directory, tpl_rel);
        let tpl_xml = if let Some(cached) = template_cache.get(&tpl_path) {
            cached.clone()
        } else {
            let loaded = read_external(&tpl_path)?;
            template_cache.insert(tpl_path.clone(), loaded.clone());
            loaded
        };
        let tpl_dir = tpl_path
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        Some((tpl_xml, tpl_dir))
    } else {
        None
    };

    let tpl_parsed = tpl_doc_and_dir
        .as_ref()
        .map(|(xml, _)| Document::parse(xml))
        .transpose()
        .map_err(|e| TileMapError::Parse(e.to_string()))?;
    let tpl_dir = tpl_doc_and_dir
        .as_ref()
        .map(|(_, d)| d.as_str())
        .unwrap_or(ctx.directory.as_str());
    let tpl_root = tpl_parsed.as_ref().map(|d| d.root_element());
    let tpl_obj = tpl_root.and_then(|r| r.children().find(|n| n.has_tag_name("object")));
    let tpl_tileset_remap = if let Some(tpl_ts) =
        tpl_root.and_then(|r| r.children().find(|n| n.has_tag_name("tileset")))
    {
        Some(ensure_template_tileset(
            tpl_ts,
            tpl_dir,
            map,
            read_external,
        )?)
    } else {
        None
    };

    let attr_str = |attr: &str| -> Option<&str> {
        node.attribute(attr)
            .or_else(|| tpl_obj.and_then(|t| t.attribute(attr)))
    };
    let attr_f32_ov = |attr: &str, default: f32| -> Option<f32> {
        attr_str(attr)
            .and_then(|v| v.parse::<f32>().ok())
            .or(Some(default))
    };

    let id = attr_str("id")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0);
    let name = attr_str("name").unwrap_or("").to_owned();
    let mut class = attr_str("type")
        .or_else(|| attr_str("class"))
        .unwrap_or("")
        .to_owned();
    let x = attr_f32_ov("x", 0.0).unwrap_or(0.0);
    let y = attr_f32_ov("y", 0.0).unwrap_or(0.0);
    let width_attr = attr_str("width").and_then(|v| v.parse::<f32>().ok());
    let height_attr = attr_str("height").and_then(|v| v.parse::<f32>().ok());
    let rotation = attr_f32_ov("rotation", 0.0).unwrap_or(0.0); // degrees clockwise in Tiled
    let visible = attr_str("visible")
        .map(crate::properties::parse_bool)
        .unwrap_or(true);

    let (gid_raw, gid_from_template) = if let Some(v) = node.attribute("gid") {
        (v.parse::<u32>().ok(), false)
    } else if let Some(v) = tpl_obj.and_then(|t| t.attribute("gid")) {
        (v.parse::<u32>().ok(), true)
    } else {
        (None, false)
    };
    let (mut tile_gid, flip) = gid_raw.map(decode_gid).unwrap_or((0, TileFlip::NONE));
    if gid_from_template
        && tile_gid != 0
        && let Some((tpl_first_gid, mapped_first_gid)) = tpl_tileset_remap
        && tile_gid >= tpl_first_gid
    {
        tile_gid = (tile_gid - tpl_first_gid) + mapped_first_gid;
    }
    let tile = if tile_gid != 0 {
        map.resolve_tile(tile_gid)
    } else {
        None
    };
    if class.is_empty()
        && let Some(t) = &tile
    {
        class = t.class.clone();
    }

    let width = width_attr
        .or_else(|| tile.as_ref().map(|t| t.size.x))
        .unwrap_or(0.0);
    let height = height_attr
        .or_else(|| tile.as_ref().map(|t| t.size.y))
        .unwrap_or(0.0);

    let instance_has_shape = node.attribute("gid").is_some()
        || node.children().any(|n| {
            n.has_tag_name("point")
                || n.has_tag_name("ellipse")
                || n.has_tag_name("polygon")
                || n.has_tag_name("polyline")
                || n.has_tag_name("text")
        });
    let shape_source = if instance_has_shape {
        Some(node)
    } else {
        tpl_obj.or(Some(node))
    };

    let is_point = shape_source.is_some_and(|s| s.children().any(|n| n.has_tag_name("point")));
    let is_ellipse = shape_source.is_some_and(|s| s.children().any(|n| n.has_tag_name("ellipse")));
    let poly = shape_source.and_then(|s| s.children().find(|n| n.has_tag_name("polygon")));
    let polyline = shape_source.and_then(|s| s.children().find(|n| n.has_tag_name("polyline")));
    let text_node = shape_source.and_then(|s| s.children().find(|n| n.has_tag_name("text")));

    let shape = if gid_raw.is_some() {
        crate::object::TileMapShape::Tile
    } else if is_point {
        crate::object::TileMapShape::Point
    } else if is_ellipse {
        crate::object::TileMapShape::Ellipse
    } else if poly.is_some() {
        crate::object::TileMapShape::Polygon
    } else if polyline.is_some() {
        crate::object::TileMapShape::Polyline
    } else if text_node.is_some() {
        crate::object::TileMapShape::Text
    } else {
        crate::object::TileMapShape::Rectangle
    };

    let position_tiled = Vec2::new(x, y);
    let size = Vec2::new(width, height);

    // rotation in Tiled is clockwise around (x,y) in Y-down space.
    let turn = rotation * std::f32::consts::PI / 180.0;
    let turn_point = |offset: Vec2| -> Vec2 {
        position_tiled
            + Vec2::new(
                offset.x * turn.cos() - offset.y * turn.sin(),
                offset.x * turn.sin() + offset.y * turn.cos(),
            )
    };

    let anchor = tile
        .as_ref()
        .map(|t| t.object_alignment.anchor())
        .unwrap_or(Vec2::new(0.0, 1.0));
    let centre_tiled = match shape {
        crate::object::TileMapShape::Point => position_tiled,
        crate::object::TileMapShape::Tile => turn_point((Vec2::new(0.5, 0.5) - anchor) * size),
        crate::object::TileMapShape::Polygon | crate::object::TileMapShape::Polyline => {
            position_tiled
        }
        _ => turn_point(size * 0.5),
    };

    let points_local: Vec<Vec2> = if let Some(p) = poly {
        parse_points(p.attribute("points").unwrap_or(""))
    } else if let Some(p) = polyline {
        parse_points(p.attribute("points").unwrap_or(""))
    } else {
        Vec::new()
    };
    let points_world: Vec<Vec2> = points_local
        .iter()
        .map(|pt| map.tiled_to_world(turn_point(*pt)) + layer.world_offset)
        .collect();

    let position_world = map.tiled_to_world(match shape {
        crate::object::TileMapShape::Polygon | crate::object::TileMapShape::Polyline => {
            position_tiled
        }
        _ => centre_tiled,
    }) + layer.world_offset;

    let text = text_node.and_then(|n| n.text()).unwrap_or("").to_owned();

    let empty = TileMapProperties::empty();
    let tile_fallback = tile.as_ref().map(|t| &t.properties).unwrap_or(&empty);
    let tpl_props;
    let fallback = if let Some(tpl_node) = tpl_obj {
        tpl_props = TileMapProperties::with_fallback(
            parse_properties(tpl_node, tpl_dir),
            tpl_dir.to_owned(),
            tile_fallback,
        );
        &tpl_props
    } else {
        tile_fallback
    };
    let obj_props = TileMapProperties::with_fallback(
        parse_properties(node, &ctx.directory),
        ctx.directory.clone(),
        fallback,
    );

    Ok(Some(crate::object::TileMapObject {
        id,
        name,
        class,
        shape,
        layer_index,
        layer_name: layer.name.clone(),
        position: position_world,
        size: if matches!(shape, crate::object::TileMapShape::Point) {
            Vec2::ZERO
        } else {
            size
        },
        rotation_degrees_ccw: -rotation,
        visible,
        points: points_world,
        text,
        tile_gid: if tile_gid != 0 { Some(tile_gid) } else { None },
        tile,
        flip,
        properties: obj_props,
    }))
}

fn measure_infinite(root: roxmltree::Node<'_, '_>) -> (i32, i32, i32, i32) {
    let mut left = i32::MAX;
    let mut top = i32::MAX;
    let mut right = i32::MIN;
    let mut bottom = i32::MIN;
    fn walk(
        node: roxmltree::Node<'_, '_>,
        left: &mut i32,
        top: &mut i32,
        right: &mut i32,
        bottom: &mut i32,
    ) {
        for child in node.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "group" => walk(child, left, top, right, bottom),
                "layer" => {
                    if let Some(data) = child.children().find(|n| n.has_tag_name("data")) {
                        for chunk in data.children().filter(|n| n.has_tag_name("chunk")) {
                            let x = attr_i32(chunk, "x", 0);
                            let y = attr_i32(chunk, "y", 0);
                            let w = attr_i32(chunk, "width", 0);
                            let h = attr_i32(chunk, "height", 0);
                            *left = (*left).min(x);
                            *top = (*top).min(y);
                            *right = (*right).max(x + w);
                            *bottom = (*bottom).max(y + h);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk(root, &mut left, &mut top, &mut right, &mut bottom);
    if left > right {
        (0, 0, 1, 1)
    } else {
        (left, top, right - left, bottom - top)
    }
}

/// A CPU-side quad for a tile/image to be rendered by a parent renderer.
#[derive(Clone, Debug)]
pub struct TileQuad {
    pub image_path: String,
    pub position: Vec2,
    pub size: Vec2,
    /// left, top, right, bottom in pixels
    pub source: Vec4,
    pub rotation_radians_ccw: f32,
    pub flip: TileFlip,
    pub tint: Vec4,
    pub emissive: f32,
    pub layer_name: String,
    pub is_foreground: bool,
}

impl TileMap {
    pub fn dispatch_objects(&self, f: impl FnOnce(crate::object::TileMapObjectDispatcher<'_>)) {
        let d = crate::object::TileMapObjectDispatcher::new(&self.objects);
        f(d);
    }

    /// Builds collider rectangles from tile layers/objects.
    /// `is_solid` overrides per-cell solidity when provided.
    pub fn build_colliders(
        &self,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> Vec<TileMapBox> {
        let mut boxes: Vec<TileMapBox> = Vec::new();
        let mut solid = vec![false; (self.width.max(0) as usize) * (self.height.max(0) as usize)];
        let mut platforms: Option<Vec<bool>> = None;

        for (layer_idx, layer) in self.layers.iter().enumerate() {
            if layer.kind == TileMapLayerKind::Objects {
                for obj in &self.objects {
                    if obj.layer_index < self.layers.len() {
                        if obj.layer_index != layer_idx {
                            continue;
                        }
                    } else if obj.layer_name != layer.name {
                        continue;
                    }
                    // Only a collidable layer makes its objects solid (C# `TileMap.BuildColliders`).
                    // A tile object carries the properties of its tile, so the `collidable` of a
                    // tile set (the sign of the town) must not make the object a box as well: the
                    // tiles of that gid are solid where they are placed on a tile layer.
                    if !layer.is_collidable {
                        continue;
                    }
                    if matches!(
                        obj.shape,
                        crate::object::TileMapShape::Rectangle | crate::object::TileMapShape::Tile
                    ) && obj.size.x > 0.0
                        && obj.size.y > 0.0
                    {
                        let one_way = layer.is_one_way || obj.properties.get_bool("OneWay", false);
                        let angle = obj.rotation_degrees_ccw.to_radians();
                        let (min, size) = if angle.abs() > 1e-4 {
                            let corners = rotated_rect_corners(obj.position, obj.size, angle);
                            let (bmin, bmax) = bounds_of(&corners);
                            (bmin, bmax - bmin)
                        } else {
                            (obj.min(), obj.size)
                        };
                        boxes.push(TileMapBox { min, size, one_way });
                    }
                }
                continue;
            }
            if layer.kind != TileMapLayerKind::Tiles {
                continue;
            }

            for row in 0..self.height {
                for col in 0..self.width {
                    let x = col + self.left;
                    let y = row + self.top;
                    let Some(cell) = layer.get_tile_resolved(self, x, y) else {
                        continue;
                    };
                    let has_tile_shapes =
                        !cell.tile.collision.is_empty() || !cell.tile.collision_shapes.is_empty();
                    let wanted = if let Some(f) = is_solid {
                        f(&cell, layer)
                    } else {
                        layer.is_collidable
                            || cell.tile.properties.get_bool("collidable", false)
                            || has_tile_shapes
                    };
                    if !wanted {
                        continue;
                    }

                    let corner = cell.center - self.tile_size * 0.5;
                    let flip_extent = if cell.tile.size.x > 0.0 && cell.tile.size.y > 0.0 {
                        cell.tile.size
                    } else {
                        self.tile_size
                    };
                    let one_way = layer.is_one_way;
                    if has_tile_shapes {
                        for r in &cell.tile.collision {
                            let (fmin, fsize) =
                                flip_rect_in_tile(r.min, r.size, flip_extent, cell.flip);
                            boxes.push(TileMapBox {
                                min: corner + fmin,
                                size: fsize,
                                one_way,
                            });
                        }
                    } else if layer.world_offset != Vec2::ZERO {
                        boxes.push(TileMapBox {
                            min: corner,
                            size: self.tile_size,
                            one_way,
                        });
                    } else if one_way {
                        let p = platforms.get_or_insert_with(|| vec![false; solid.len()]);
                        if let Some(idx) = self.index_of(x, y) {
                            p[idx] = true;
                        }
                    } else if let Some(idx) = self.index_of(x, y) {
                        solid[idx] = true;
                    }
                }
            }
        }

        merge_solid(
            &solid,
            self.width,
            self.height,
            self.left,
            self.top,
            self.tile_size,
            self.origin,
            false,
            &mut boxes,
        );
        if let Some(p) = platforms {
            merge_solid(
                &p,
                self.width,
                self.height,
                self.left,
                self.top,
                self.tile_size,
                self.origin,
                true,
                &mut boxes,
            );
        }
        boxes
    }

    /// Centres of cells that block light (tile layers with CastsShadows, and objects of layers with BlocksLight).
    pub fn shadow_casters(&self) -> Vec<Vec2> {
        let mut out = Vec::new();
        for layer in &self.layers {
            if layer.kind == TileMapLayerKind::Tiles && layer.casts_shadows {
                for cell in layer.tiles(self) {
                    out.push(cell.center);
                }
            }
        }
        out.extend(self.object_shadow_casters(None));
        out
    }

    fn object_shadow_casters(&self, only: Option<usize>) -> Vec<Vec2> {
        let mut out = Vec::new();
        for obj in &self.objects {
            let Some(layer) = self.layers.get(obj.layer_index) else {
                continue;
            };
            if only.is_some_and(|index| index != obj.layer_index) || !layer.blocks_light {
                continue;
            }
            if matches!(
                obj.shape,
                crate::object::TileMapShape::Point | crate::object::TileMapShape::Text
            ) {
                continue;
            }
            let (min, max) = if matches!(
                obj.shape,
                crate::object::TileMapShape::Polygon | crate::object::TileMapShape::Polyline
            ) {
                if obj.points.is_empty() {
                    continue;
                }
                let mut min = obj.points[0];
                let mut max = obj.points[0];
                for p in &obj.points[1..] {
                    min = min.min(*p);
                    max = max.max(*p);
                }
                (min, max)
            } else {
                let angle = obj.rotation_degrees_ccw * std::f32::consts::PI / 180.0;
                let (s, c) = angle.sin_cos();
                let half = obj.size * 0.5;
                let reach = Vec2::new(
                    (half.x * c).abs() + (half.y * s).abs(),
                    (half.x * s).abs() + (half.y * c).abs(),
                );
                (obj.position - reach, obj.position + reach)
            };
            let left = ((min.x - self.origin.x) / self.tile_size.x + 0.05).floor() as i32;
            let right = ((max.x - self.origin.x) / self.tile_size.x - 0.05).ceil() as i32;
            let bottom = ((min.y - self.origin.y) / self.tile_size.y + 0.05).floor() as i32;
            let top = ((max.y - self.origin.y) / self.tile_size.y - 0.05).ceil() as i32;
            for y in bottom..top {
                for x in left..right {
                    out.push(
                        self.origin
                            + Vec2::new(
                                (x as f32 + 0.5) * self.tile_size.x,
                                (y as f32 + 0.5) * self.tile_size.y,
                            ),
                    );
                }
            }
        }
        out
    }

    /// Generate CPU quads for visible tile layers (and tile objects).
    /// This is renderer-agnostic data.
    pub fn build_quads(&self) -> Vec<TileQuad> {
        let mut out = Vec::new();
        for (layer_idx, layer) in self.layers.iter().enumerate() {
            if !layer.visible || layer.opacity <= 0.0 {
                continue;
            }
            let moved = layer.world_offset + layer.drift;
            let tint = Vec4::new(
                layer.tint.x,
                layer.tint.y,
                layer.tint.z,
                layer.opacity * self.opacity,
            );
            match layer.kind {
                TileMapLayerKind::Tiles => {
                    for row in 0..self.height {
                        for col in 0..self.width {
                            let x = col + self.left;
                            let y = row + self.top;
                            let Some(cell) = layer.get_cell_ref(self, x, y) else {
                                continue;
                            };
                            let tile = if cell.tile.is_animated() {
                                self.tile_ref_at_time(cell.gid, self.time)
                                    .unwrap_or(cell.tile)
                            } else {
                                cell.tile
                            };
                            let corner = Vec2::new(
                                col as f32 * self.tile_size.x,
                                (self.height - 1 - row) as f32 * self.tile_size.y,
                            ) + tile.offset;
                            let pos = self.origin + moved + corner + tile.size * 0.5;
                            out.push(TileQuad {
                                image_path: tile.image_path.to_string(),
                                position: pos,
                                size: tile.size,
                                source: tile.source,
                                rotation_radians_ccw: 0.0,
                                flip: cell.flip,
                                tint,
                                emissive: layer.emissive,
                                layer_name: layer.name.clone(),
                                is_foreground: layer.is_foreground,
                            });
                        }
                    }
                }
                TileMapLayerKind::Objects => {
                    let extra_shift = moved - layer.world_offset;
                    for obj in &self.objects {
                        if obj.layer_index < self.layers.len() {
                            if obj.layer_index != layer_idx {
                                continue;
                            }
                        } else if obj.layer_name != layer.name {
                            continue;
                        }
                        if !obj.visible {
                            continue;
                        }
                        let Some(base_tile) = &obj.tile else {
                            continue;
                        };
                        let tile = if !base_tile.animation.is_empty() {
                            self.tile_ref_at_time(base_tile.gid, self.time)
                                .unwrap_or_else(|| base_tile.as_ref_tile())
                        } else {
                            base_tile.as_ref_tile()
                        };
                        out.push(TileQuad {
                            image_path: tile.image_path.to_string(),
                            position: obj.position + extra_shift,
                            size: obj.size,
                            source: tile.source,
                            rotation_radians_ccw: obj.rotation_degrees_ccw * std::f32::consts::PI
                                / 180.0,
                            flip: obj.flip,
                            tint,
                            emissive: layer.emissive,
                            layer_name: layer.name.clone(),
                            is_foreground: layer.is_foreground,
                        });
                    }
                }
                TileMapLayerKind::Image => {
                    if let Some(path) = &layer.image_path {
                        // One quad at image position; renderer can handle repeat.
                        let pos_tiled = Vec2::new(layer.image_x, layer.image_y);
                        let world = self.tiled_to_world(pos_tiled) + moved;
                        out.push(TileQuad {
                            image_path: path.clone(),
                            position: world, // bottom-left-ish reference; renderer may adjust
                            size: Vec2::ZERO, // unknown without image; renderer decides
                            source: Vec4::ZERO,
                            rotation_radians_ccw: 0.0,
                            flip: TileFlip::NONE,
                            tint,
                            emissive: layer.emissive,
                            layer_name: layer.name.clone(),
                            is_foreground: layer.is_foreground,
                        });
                    }
                }
            }
        }
        out
    }
}

fn rotated_rect_corners(center: Vec2, size: Vec2, angle_ccw: f32) -> Vec<Vec2> {
    let half = size * 0.5;
    let (s, c) = angle_ccw.sin_cos();
    let rot = |dx: f32, dy: f32| center + Vec2::new(dx * c - dy * s, dx * s + dy * c);
    vec![
        rot(-half.x, -half.y),
        rot(half.x, -half.y),
        rot(half.x, half.y),
        rot(-half.x, half.y),
    ]
}

fn rotated_ellipse_vertices(
    center: Vec2,
    size: Vec2,
    angle_ccw: f32,
    segments: usize,
) -> Vec<Vec2> {
    let rx = size.x * 0.5;
    let ry = size.y * 0.5;
    let (s, c) = angle_ccw.sin_cos();
    let mut verts = Vec::with_capacity(segments);
    for i in 0..segments {
        let a = (i as f32 / segments as f32) * std::f32::consts::TAU;
        let lx = a.cos() * rx;
        let ly = a.sin() * ry;
        verts.push(center + Vec2::new(lx * c - ly * s, lx * s + ly * c));
    }
    verts
}

fn flip_point_in_tile(p: Vec2, tile_size: Vec2, flip: TileFlip) -> Vec2 {
    if flip == TileFlip::NONE {
        return p;
    }
    let center = tile_size * 0.5;
    let mut d = p - center;
    if flip.contains(TileFlip::DIAGONAL) {
        d = Vec2::new(-d.y, -d.x);
    }
    if flip.contains(TileFlip::HORIZONTAL) {
        d.x = -d.x;
    }
    if flip.contains(TileFlip::VERTICAL) {
        d.y = -d.y;
    }
    center + d
}

fn flip_rect_in_tile(min: Vec2, size: Vec2, tile_size: Vec2, flip: TileFlip) -> (Vec2, Vec2) {
    if flip == TileFlip::NONE {
        return (min, size);
    }
    let p0 = flip_point_in_tile(min, tile_size, flip);
    let p1 = flip_point_in_tile(min + size, tile_size, flip);
    let new_min = p0.min(p1);
    let new_max = p0.max(p1);
    (new_min, (new_max - new_min).max(Vec2::ZERO))
}

fn flip_collision_shape(
    shape: &TileCollisionShape,
    tile_size: Vec2,
    flip: TileFlip,
) -> TileCollisionShape {
    if flip == TileFlip::NONE {
        return shape.clone();
    }
    match shape {
        TileCollisionShape::Rect { min, size } => {
            let (fmin, fsize) = flip_rect_in_tile(*min, *size, tile_size, flip);
            TileCollisionShape::Rect {
                min: fmin,
                size: fsize,
            }
        }
        TileCollisionShape::Ellipse { min, size } => {
            let (fmin, fsize) = flip_rect_in_tile(*min, *size, tile_size, flip);
            TileCollisionShape::Ellipse {
                min: fmin,
                size: fsize,
            }
        }
        TileCollisionShape::Polygon(pts) => TileCollisionShape::Polygon(
            pts.iter()
                .map(|p| flip_point_in_tile(*p, tile_size, flip))
                .collect(),
        ),
        TileCollisionShape::Polyline(pts) => TileCollisionShape::Polyline(
            pts.iter()
                .map(|p| flip_point_in_tile(*p, tile_size, flip))
                .collect(),
        ),
    }
}

fn offset_collision_shape(shape: TileCollisionShape, offset: Vec2) -> TileCollisionShape {
    match shape {
        TileCollisionShape::Rect { min, size } => TileCollisionShape::Rect {
            min: min + offset,
            size,
        },
        TileCollisionShape::Ellipse { min, size } => TileCollisionShape::Ellipse {
            min: min + offset,
            size,
        },
        TileCollisionShape::Polygon(pts) => {
            TileCollisionShape::Polygon(pts.into_iter().map(|p| p + offset).collect())
        }
        TileCollisionShape::Polyline(pts) => {
            TileCollisionShape::Polyline(pts.into_iter().map(|p| p + offset).collect())
        }
    }
}

#[cfg(feature = "physics2d")]
fn tile_collider_to_physics_shape(
    shape: &TileCollisionShape,
) -> Option<(Vec2, horizon_physics2d::ColliderShape)> {
    use horizon_physics2d::ColliderShape;
    match shape {
        TileCollisionShape::Rect { min, size } if size.x > 0.0 && size.y > 0.0 => {
            let center = *min + *size * 0.5;
            Some((center, ColliderShape::rectangle(-*size * 0.5, *size)))
        }
        TileCollisionShape::Ellipse { min, size } if size.x > 0.0 && size.y > 0.0 => {
            let center = *min + *size * 0.5;
            if (size.x - size.y).abs() <= 0.5 {
                Some((
                    center,
                    ColliderShape::circle(Vec2::ZERO, (size.x + size.y) * 0.25),
                ))
            } else {
                const N: usize = 12;
                let rx = size.x * 0.5;
                let ry = size.y * 0.5;
                let mut verts = Vec::with_capacity(N);
                for i in 0..N {
                    let a = (i as f32 / N as f32) * std::f32::consts::TAU;
                    verts.push(Vec2::new(a.cos() * rx, a.sin() * ry));
                }
                let shape = ColliderShape::polygon(verts)
                    .unwrap_or_else(|| ColliderShape::rectangle(-*size * 0.5, *size));
                Some((center, shape))
            }
        }
        TileCollisionShape::Polygon(pts) if pts.len() >= 3 => {
            let (minp, maxp) = bounds_of(pts);
            let center = (minp + maxp) * 0.5;
            let local: Vec<Vec2> = pts.iter().map(|p| *p - center).collect();
            let shape = ColliderShape::polygon(local).unwrap_or_else(|| {
                let size = (maxp - minp).max(Vec2::splat(0.001));
                ColliderShape::rectangle(-size * 0.5, size)
            });
            Some((center, shape))
        }
        TileCollisionShape::Polyline(pts) if pts.len() >= 2 => {
            let (minp, maxp) = bounds_of(pts);
            let center = (minp + maxp) * 0.5;
            let local: Vec<Vec2> = pts.iter().map(|p| *p - center).collect();
            Some((center, ColliderShape::edge(local, false, 1.0)))
        }
        _ => None,
    }
}

fn merge_solid(
    solid: &[bool],
    width: i32,
    height: i32,
    left: i32,
    top: i32,
    tile_size: Vec2,
    origin: Vec2,
    one_way: bool,
    boxes: &mut Vec<TileMapBox>,
) {
    let w = width.max(0) as usize;
    let h = height.max(0) as usize;
    // Both `open` and `runs` stay sorted by (start, len), avoiding per-row HashSet allocations.
    let mut open: Vec<((i32, i32), i32)> = Vec::new();
    let mut next_open: Vec<((i32, i32), i32)> = Vec::new();
    let mut runs: Vec<(i32, i32)> = Vec::new();

    for row in 0..=h as i32 {
        runs.clear();
        let mut column = 0i32;
        while row < h as i32 && column < w as i32 {
            let idx = row as usize * w + column as usize;
            if idx >= solid.len() || !solid[idx] {
                column += 1;
                continue;
            }
            let start = column;
            while column < w as i32 {
                let idx2 = row as usize * w + column as usize;
                if idx2 >= solid.len() || !solid[idx2] {
                    break;
                }
                column += 1;
            }
            runs.push((start, column - start));
        }

        next_open.clear();
        let mut oi = 0usize;
        let mut ri = 0usize;
        while oi < open.len() && ri < runs.len() {
            let (orun, first_row) = open[oi];
            let rrun = runs[ri];
            if orun == rrun {
                next_open.push((orun, first_row));
                oi += 1;
                ri += 1;
            } else if orun < rrun {
                let min_tiled = Vec2::new(
                    (orun.0 + left) as f32 * tile_size.x,
                    (row + top) as f32 * tile_size.y,
                );
                let min = tiled_to_world_static(origin, left, top, height, tile_size, min_tiled);
                boxes.push(TileMapBox {
                    min,
                    size: Vec2::new(
                        orun.1 as f32 * tile_size.x,
                        (row - first_row) as f32 * tile_size.y,
                    ),
                    one_way,
                });
                oi += 1;
            } else {
                next_open.push((rrun, row));
                ri += 1;
            }
        }
        while oi < open.len() {
            let (orun, first_row) = open[oi];
            let min_tiled = Vec2::new(
                (orun.0 + left) as f32 * tile_size.x,
                (row + top) as f32 * tile_size.y,
            );
            let min = tiled_to_world_static(origin, left, top, height, tile_size, min_tiled);
            boxes.push(TileMapBox {
                min,
                size: Vec2::new(
                    orun.1 as f32 * tile_size.x,
                    (row - first_row) as f32 * tile_size.y,
                ),
                one_way,
            });
            oi += 1;
        }
        while ri < runs.len() {
            next_open.push((runs[ri], row));
            ri += 1;
        }
        std::mem::swap(&mut open, &mut next_open);
    }
}

fn tiled_to_world_static(
    origin: Vec2,
    left: i32,
    top: i32,
    height: i32,
    tile_size: Vec2,
    pixel: Vec2,
) -> Vec2 {
    let pixel_left = left as f32 * tile_size.x;
    let pixel_bottom = (top + height) as f32 * tile_size.y;
    origin + Vec2::new(pixel.x - pixel_left, pixel_bottom - pixel.y)
}

use crate::silhouette::SilhouetteMask;

impl TileMap {
    /// Shadow caster texels sampled directly against loaded tile `SilhouetteMask`s.
    pub fn shadow_caster_texels_with_masks(
        &self,
        per_tile: i32,
        masks: &HashMap<String, SilhouetteMask>,
    ) -> Vec<(i32, i32)> {
        self.shadow_caster_texels_with(per_tile, |path, sx, sy| {
            masks.get(path).is_none_or(|m| m.filled_f(sx, sy))
        })
    }

    /// Exports [`Self::shadow_casters`] cells as `Occluder2D` rectangles for `horizon-lighting`.
    #[cfg(feature = "lighting")]
    pub fn build_occluders(&self) -> Vec<horizon_lighting::Occluder2D> {
        let size = self.tile_size.max(Vec2::splat(0.001));
        self.shadow_casters()
            .into_iter()
            .map(|centre| {
                horizon_lighting::Occluder2D::new(horizon_core::Rect::from_center_size(
                    centre, size,
                ))
            })
            .collect()
    }

    /// Registers all [`Self::shadow_casters`] tiles and light-blocking objects into `Lighting2D`.
    #[cfg(feature = "lighting")]
    pub fn apply_shadow_casters_to_lighting(
        &self,
        lighting: &mut horizon_lighting::Lighting2D,
    ) -> usize {
        let occluders = self.build_occluders();
        let count = occluders.len();
        for occ in occluders {
            lighting.add_occluder(occ.rect);
        }
        count
    }

    /// Rebuilds an [`horizon_lighting::OcclusionField2D`] from [`Self::shadow_casters`].
    #[cfg(feature = "lighting")]
    pub fn rebuild_occlusion_field(
        &self,
        field: &mut horizon_lighting::OcclusionField2D,
        viewport: horizon_core::Rect,
        max_dim: u32,
    ) -> usize {
        let occluders = self.build_occluders();
        field.rebuild(viewport, &occluders, max_dim);
        occluders.len()
    }
    /// Create a pathfinder over the current solid tiles.
    pub fn create_pathfinder(
        &self,
        is_solid: Option<&dyn Fn(&TileMapResolvedCell, &TileMapLayer) -> bool>,
    ) -> crate::pathfinding::TileMapPathfinder {
        crate::pathfinding::TileMapPathfinder::new(self, is_solid)
    }

    /// How many cells a tile is cut into each way for silhouette-based shadow casting.
    pub fn shadow_cells_per_tile(&self) -> i32 {
        let tile = self.tile_size.x.min(self.tile_size.y) as i32;
        let max_dim = self.width.max(self.height).max(1);
        (tile.max(1)).min((4096 / max_dim).max(1))
    }

    /// Shadow caster texels by tile silhouette. `sample` returns whether a texel in the image is filled.
    pub fn shadow_caster_texels_with<F>(&self, per_tile: i32, sample: F) -> Vec<(i32, i32)>
    where
        F: FnMut(&str, f32, f32) -> bool,
    {
        self.layer_shadow_texels(None, per_tile, sample)
    }

    /// Isolate a layer so moving and parallax casters follow its visible art.
    pub fn layer_shadow_texels<F>(
        &self,
        only: Option<usize>,
        per_tile: i32,
        mut sample: F,
    ) -> Vec<(i32, i32)>
    where
        F: FnMut(&str, f32, f32) -> bool,
    {
        let per_tile = per_tile.max(1);
        let mut out = Vec::new();
        for (index, layer) in self.layers.iter().enumerate() {
            if only.is_some_and(|i| i != index)
                || !layer.casts_shadows
                || layer.kind != crate::map::TileMapLayerKind::Tiles
            {
                continue;
            }
            for row in 0..self.height {
                for col in 0..self.width {
                    let x = col + self.left;
                    let y = row + self.top;
                    let Some(cell) = layer.get_cell_ref(self, x, y) else {
                        continue;
                    };
                    let tile_x =
                        ((cell.center.x - self.origin.x) / self.tile_size.x).floor() as i32;
                    let tile_y =
                        ((cell.center.y - self.origin.y) / self.tile_size.y).floor() as i32;
                    let tile = if !cell.tile.is_animated() {
                        cell.tile
                    } else {
                        self.tile_ref_at_time(cell.gid, self.time)
                            .unwrap_or(cell.tile)
                    };
                    let source = tile.source;
                    for v in 0..per_tile {
                        for u in 0..per_tile {
                            let mut at = Vec2::new(
                                (u as f32 + 0.5) / per_tile as f32,
                                (v as f32 + 0.5) / per_tile as f32,
                            );
                            if cell.flip.contains(crate::map::TileFlip::VERTICAL) {
                                at.y = 1.0 - at.y;
                            }
                            if cell.flip.contains(crate::map::TileFlip::HORIZONTAL) {
                                at.x = 1.0 - at.x;
                            }
                            if cell.flip.contains(crate::map::TileFlip::DIAGONAL) {
                                at = Vec2::new(at.y, at.x);
                            }
                            let sx = source.x + (source.z - source.x) * at.x;
                            let sy = source.y + (source.w - source.y) * at.y;
                            if sample(&tile.image_path, sx, sy) {
                                out.push((
                                    tile_x * per_tile + u,
                                    tile_y * per_tile + (per_tile - 1 - v),
                                ));
                            }
                        }
                    }
                }
            }
        }
        // Objects of layers that block light are the box around them: every cell of the map
        // grid they cover is filled whole, `per_tile` texels each way.
        for centre in self.object_shadow_casters(only) {
            let left = ((centre.x - self.origin.x) / self.tile_size.x).floor() as i32 * per_tile;
            let bottom = ((centre.y - self.origin.y) / self.tile_size.y).floor() as i32 * per_tile;
            for y in bottom..bottom + per_tile {
                for x in left..left + per_tile {
                    out.push((x, y));
                }
            }
        }
        out
    }
}

fn decode_base64_bytes(text: &str) -> Vec<u8> {
    use base64::Engine as _;
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(cleaned.as_bytes())
        .unwrap_or_default()
}

fn decode_compressed_bytes(bytes: &[u8], compression: &str) -> Option<Vec<u8>> {
    match compression {
        "" | "none" => Some(bytes.to_vec()),
        "gzip" => decompress_gzip(bytes),
        "zlib" => decompress_zlib(bytes),
        _ => None,
    }
}

fn decompress_gzip(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    let mut decoder = flate2::read::GzDecoder::new(bytes);
    decoder.read_to_end(&mut out).ok()?;
    Some(out)
}

fn decompress_zlib(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    let mut decoder = flate2::read::ZlibDecoder::new(bytes);
    decoder.read_to_end(&mut out).ok()?;
    Some(out)
}

fn place_bytes(
    bytes: &[u8],
    start_x: i32,
    start_y: i32,
    w: i32,
    h: i32,
    layer: &mut TileMapLayer,
    ctx: &LayerBuildCtx,
) {
    let vals = bytes.as_chunks::<4>().0.iter().map(|chunk| u32::from_le_bytes(*chunk));
    place_tiles(vals, start_x, start_y, w, h, layer, ctx);
}
